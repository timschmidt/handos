//! The screens with the real Rune behind them. It is built apart, with
//! `cargo build --profile rune` in `crates/hand-rune`; without it these tests
//! say so and do nothing.

use hand_apps::Id;
use hand_apps::fake::Fake;
use hand_apps::services::{Programs, RunState, Standing};
use hand_rune_abi::msg::Trouble;
use hand_sim::machine::Sim;
use hand_sim::rune::{Engine, built, install};
use hand_ui::Key;
use std::path::Path;

fn sim() -> Option<Sim<Fake>> {
    let Some(engine) = built() else {
        eprintln!("skipped: target/rune/hand-rune is not built");
        return None;
    };
    let mut s = Sim::fake();
    s.engine = Some(Engine::start(&engine, &mut s.stage.sys).unwrap());
    s.stage.home();
    Some(s)
}

/// Waits until `done`, some seconds at most.
fn until(s: &mut Sim<Fake>, what: &str, done: impl Fn(&Sim<Fake>) -> bool) {
    for _ in 0..200 {
        if done(s) {
            return;
        }
        s.wait(100);
    }
    let p = s.stage.sys.progress();
    let r = s.stage.sys.report().unwrap();
    panic!("{what}: at {:?} with {p:?}, {:?}, {:?}", s.stage.shell.screen(), r.flaws(), r.failure);
}

fn state(want: RunState) -> impl Fn(&Sim<Fake>) -> bool {
    move |s| s.stage.sys.progress().1 == want
}

fn new(s: &mut Sim<Fake>, name: &str, source: &str) -> u32 {
    s.stage.sys.create_program(name, source).unwrap()
}

#[test]
fn a_script_prints_and_the_console_answers() {
    let Some(mut s) = sim() else { return };
    // Week, with the fake's own calendar.
    s.stage.open(Id::Code, 6);
    s.stage.keys(&[Key::Command('R')]);
    until(&mut s, "the output", |s| s.stage.shell.screen() == Id::Output);
    until(&mut s, "the end", state(RunState::Ended));
    let r = s.stage.sys.report().unwrap();
    let lines: Vec<_> =
        (0..r.lines()).map(|i| (r.line(i).unwrap().line, r.line(i).unwrap().text.to_string())).collect();
    assert_eq!(lines.len(), 5, "{lines:?}");
    assert!(lines[0].0 == 8 && lines[0].1.starts_with("Thu 24 Dec: "), "{lines:?}");
    // The console: an answer, and Rune's own words for a mistake.
    s.stage.open(Id::Console, 6);
    for (line, wrong) in [("6 * 7", false), ("6 * 7.5", true)] {
        let count = s.stage.sys.report().unwrap().talks().len();
        s.stage.type_text(line);
        s.stage.keys(&[Key::Enter]);
        until(&mut s, line, |s| s.stage.sys.report().unwrap().talks().len() > count);
        let t = *s.stage.sys.report().unwrap().talks().last().unwrap();
        assert_eq!((&*t.line, t.wrong), (line, wrong), "{t:?}");
        assert!(wrong || &*t.answer == "42", "{t:?}");
    }
}

#[test]
fn an_app_keeps_its_state_and_comes_back() {
    let Some(mut s) = sim() else { return };
    s.stage.open(Id::NewProject, 0);
    s.stage.keys(&[Key::Enter, Key::Command('R')]);
    let id = s.stage.sys.program(0).unwrap().id;
    until(&mut s, "the app", |s| s.stage.shell.screen() == Id::RuneApp);
    let empty = *s.stage.frame();
    // Add asks for a name, over the page.
    s.stage.keys(&[Key::Enter]);
    s.wait(500);
    s.stage.type_text("Stretch");
    s.stage.keys(&[Key::Enter]);
    s.wait(500);
    let one = *s.stage.frame();
    assert!(one != empty);
    // Closed and opened again, by another way.
    s.stage.keys(&[Key::Backspace]);
    until(&mut s, "the end", state(RunState::Ended));
    s.wait(100);
    assert!(s.stage.sys.needs(id).saved > 0);
    s.stage.open(Id::RuneApp, id);
    until(&mut s, "the app again", state(RunState::Open));
    s.wait(300);
    assert!(*s.stage.frame() == one);
}

#[test]
fn mistakes_and_endless_loops_end_well() {
    let Some(mut s) = sim() else { return };
    let id = new(&mut s, "Bad", "pub fn main() {\n    let a = 1;\n    println!(\"{}\", b);\n}\n");
    s.stage.open(Id::Code, id);
    s.stage.keys(&[Key::Command('R')]);
    until(&mut s, "the error", state(RunState::Refused));
    s.wait(100);
    assert_eq!(s.stage.shell.screen(), Id::Code);
    assert_eq!(s.stage.sys.program_by(id).unwrap().standing, Standing::Wrong(3));

    let source = "pub fn start() { #{ n: 0 } }\npub fn view(s) {\n    ui::page(\"L\", [ui::text(s.n)]).button(\"Go\", go).button(\"Bad\", bad)\n}\n\
                  fn go(s) {\n    loop { s.n += 1; }\n}\nfn bad(s) {\n    let a = [1, 2];\n    s.n = a[2];\n}\n";
    let id = new(&mut s, "Loop", source);
    s.stage.open(Id::RuneApp, id);
    until(&mut s, "the page", state(RunState::Open));
    s.wait(200);
    s.stage.keys(&[Key::Enter]);
    until(&mut s, "the question", |s| s.stage.shell.sheet() == Some(Id::Busy));
    // Stop, by touch. The system was never held up.
    s.stage.tap(120, 233);
    until(&mut s, "the end", |s| !matches!(s.stage.sys.progress().1, RunState::Open | RunState::Starting));
    assert_eq!(s.stage.shell.screen(), Id::Launcher);

    s.stage.open(Id::RuneApp, id);
    until(&mut s, "the page", state(RunState::Open));
    s.wait(200);
    s.stage.tap(66, 303);
    until(&mut s, "the fault", |s| s.stage.shell.screen() == Id::Stopped);
    let f = s.stage.sys.report().unwrap().failure.unwrap();
    assert_eq!((f.trouble, f.line), (Trouble::Fault, 10), "{f:?}");
    assert_eq!(&*f.code[1], "    s.n = a[2];");
}

#[test]
fn the_apps_of_the_repository_open() {
    let Some(mut s) = sim() else { return };
    let apps = Path::new(env!("CARGO_MANIFEST_DIR")).join("../hand-rune/apps");
    for name in ["habits", "tip", "snake", "track", "weather"] {
        let id = install(&mut s.stage.sys, &apps.join(name), true).unwrap();
        s.stage.open(Id::RuneApp, id);
        until(&mut s, name, state(RunState::Open));
        s.stage.keys(&[Key::Home]);
        // They are from someone else, and do not stay behind other screens.
        until(&mut s, name, state(RunState::Ended));
    }
}

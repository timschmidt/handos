//! The screens with the real Rune behind them. It is built apart, with
//! `cargo build --profile rune` in `crates/hand-rune`; without it these tests
//! say so and do nothing.

use hand_apps::Id;
use hand_apps::fake::Fake;
use hand_apps::services::{Agenda, Permission, Programs, RunState, Standing, Tasks};
use hand_rune_abi::host::CANNOT;
use hand_rune_abi::msg::Trouble;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::pixels;
use hand_sim::rune::{built, install};
use hand_system::rune::Arrival;
use hand_ui::Key;
use std::path::Path;

fn sim() -> Option<Sim<Fake>> {
    let Some(engine) = built() else {
        eprintln!("skipped: target/rune/hand-rune is not built");
        return None;
    };
    let mut s = Sim::fake();
    s.use_rune(&engine).unwrap();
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
    // But for the title: the first time the editor had opened it, so it had the
    // arrow back.
    assert!(pixels(s.stage.frame()).skip(240 * 22).eq(pixels(&one).skip(240 * 22)));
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

/// Before it has a page, too: from the editor nobody was asked for 40 s.
#[test]
fn a_start_without_end_can_be_stopped_in_the_editor() {
    let Some(mut s) = sim() else { return };
    let id =
        new(&mut s, "Forever", "pub fn start() {\n    let n = 0;\n    loop { n += 1; }\n}\npub fn view(s) { () }\n");
    s.stage.open(Id::Code, id);
    s.stage.keys(&[Key::Command('R')]);
    until(&mut s, "the question", |s| s.stage.shell.sheet() == Some(Id::Busy));
    s.stage.tap(130, 233);
    until(&mut s, "the end", state(RunState::Ended));
    s.wait(100);
    assert_eq!((s.stage.shell.sheet(), s.stage.shell.screen()), (None, Id::Code));
    // It can be mended and started again at once.
    s.stage.sys.workshop(&mut |w| {
        w.ed.clear();
        w.ed.load("pub fn view(s) {\n    ui::page(\"Now\", [])\n}\n").unwrap();
    });
    s.stage.keys(&[Key::Command('R')]);
    until(&mut s, "the page", |s| s.stage.shell.screen() == Id::RuneApp);
}

/// `start` does not run while something is saved. Whoever has changed it finds
/// the way out beside what the program printed.
#[test]
fn a_changed_start_runs_when_the_data_is_cleared() {
    let Some(mut s) = sim() else { return };
    let source = |n| {
        format!(
            "pub fn start() {{ #{{ n: {n} }} }}\npub fn view(s) {{\n    println!(\"n {{}}\", s.n);\n    ui::page(\"N\", [])\n}}\n"
        )
    };
    let id = new(&mut s, "N", &source(1));
    let run = |s: &mut Sim<Fake>, from: Id, n: &str| {
        s.stage.open(from, id);
        s.stage.keys(&[Key::Command('R')]);
        until(s, "the page", |s| s.stage.shell.screen() == Id::RuneApp);
        until(s, "what it prints", |s| s.stage.sys.report().unwrap().lines() > 0);
        assert_eq!(&*s.stage.sys.report().unwrap().line(0).unwrap().text, n);
        s.stage.keys(&[Key::Backspace]);
        until(s, "the end", state(RunState::Ended));
        s.wait(100);
    };
    run(&mut s, Id::Code, "n 1");
    s.stage.open(Id::Code, id);
    s.stage.sys.workshop(&mut |w| {
        w.ed.clear();
        w.ed.load(&source(2)).unwrap();
    });
    run(&mut s, Id::Code, "n 1");
    s.stage.open(Id::Output, id);
    // It asks first.
    s.stage.keys(&[Key::Command('D')]);
    assert!(s.stage.sys.needs(id).saved > 0);
    s.stage.keys(&[Key::Right, Key::Enter]);
    assert_eq!(s.stage.sys.needs(id).saved, 0);
    run(&mut s, Id::Output, "n 2");
}

#[test]
fn the_apps_of_the_repository_open() {
    let Some(mut s) = sim() else { return };
    let apps = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    for name in ["habits", "tip", "mines", "track", "weather"] {
        let id = install(&mut s.stage.sys, &apps.join(name), true).unwrap();
        s.stage.open(Id::RuneApp, id);
        until(&mut s, name, state(RunState::Open));
        s.stage.keys(&[Key::Home]);
        // They are from someone else, and do not stay behind other screens.
        until(&mut s, name, state(RunState::Ended));
    }
}

/// A question of the program is answered at once, not at the next step of the
/// simulator, which was 50 ms for each and so 15 s for all.
#[test]
fn questions_are_answered_at_once() {
    let Some(mut s) = sim() else { return };
    let source = "pub fn main() {\n    for _ in 0..300 {\n        clock::date(clock::now());\n    }\n}\n";
    let id = new(&mut s, "Dates", source);
    s.stage.open(Id::Code, id);
    let start = std::time::Instant::now();
    s.stage.keys(&[Key::Command('R')]);
    until(&mut s, "the end", state(RunState::Ended));
    let took = start.elapsed().as_millis();
    assert!(took < 10_000, "{took} ms");
    println!("300 questions took {took} ms");
}

/// The same with the services that keep everything.
fn real(disk: &Disk) -> Option<Sim<Real>> {
    let engine = built()?;
    let mut s = Sim::new(start(disk.clone(), Vec::new()).unwrap());
    s.use_rune(&engine).unwrap();
    s.started();
    Some(s)
}

fn real_until(s: &mut Sim<Real>, what: &str, done: impl Fn(&Sim<Real>) -> bool) {
    for _ in 0..200 {
        if done(s) {
            return;
        }
        s.wait(100);
    }
    let r = s.stage.sys.report().unwrap();
    panic!("{what}: {:?}, {:?}, {:?}", s.stage.sys.progress(), r.flaws(), r.failure);
}

fn printed(s: &Sim<Real>) -> Vec<String> {
    let r = s.stage.sys.report().unwrap();
    (0..r.lines()).map(|i| r.line(i).unwrap().text.to_string()).collect()
}

const DIARY: &str = r#"pub async fn main() {
    if !ui::ask("Go on?", "Yes").await {
        return Ok(());
    }
    let id = tasks::add(#{ title: "Buy milk", due: clock::today() })?;
    let t = tasks::get(id)?.unwrap();
    t.done = true;
    tasks::change(t)?;
    for t in tasks::all()? {
        println!("{} {}", t.title, t.done);
    }
    let start = clock::now() + 3600;
    calendar::add(#{ title: "Tea", start: start, end: start + 600 })?;
    for e in calendar::day(clock::today())? {
        println!("{}", e.title);
    }
    store::write("log.txt", "kept");
    Ok(())
}
"#;

#[test]
fn a_real_program_works_on_the_real_organiser() {
    let disk = Disk::new();
    let Some(mut s) = real(&disk) else { return };
    let id = s.stage.sys.create_program("Diary", DIARY).unwrap();
    s.stage.open(Id::Code, id);
    s.stage.keys(&[Key::Command('R')]);
    // It asks, and the owner is asked for each permission.
    for _ in 0..200 {
        s.wait(100);
        s.stage.sys.stage(&mut |session, _, services, _| {
            if session.question().is_some() {
                session.agree(services, true);
            }
        });
        if s.stage.sys.progress().1 == RunState::Ended {
            break;
        }
    }
    let r = s.stage.sys.report().unwrap();
    assert!(r.failure.is_none() && r.flaws().is_empty(), "{:?} {:?}", r.failure, r.flaws());
    assert_eq!(printed(&s), ["Buy milk true", "Tea"]);
    drop(s);

    let Some(s) = real(&disk) else { return };
    let sys = &s.stage.sys;
    assert_eq!((&*sys.task_row(0).unwrap().title, sys.task_row(0).unwrap().done), ("Buy milk", true));
    let e = sys.event(20_811, 0).unwrap();
    assert_eq!((&*e.title, e.from, e.to), ("Tea", 701, 711));
    let p = sys.program_by(id).unwrap();
    assert!(p.script && p.standing == Standing::Runs && sys.version_of(id, 0).is_some());
    let rows: Vec<_> = (0..).map_while(|i| sys.access(id, i)).map(|a| (a.what, a.allowed)).collect();
    assert!(rows.contains(&(Permission::TasksChange, Some(true))), "{rows:?}");
    assert!(rows.contains(&(Permission::Private, None)), "{rows:?}");
    assert_eq!(sys.needs(id).saved, 4);
}

#[test]
fn a_rune_that_is_gone_is_replaced() {
    let disk = Disk::new();
    let Some(mut s) = real(&disk) else { return };
    let page = "pub fn start() { #{ n: 1 } }\npub fn view(s) { ui::page(\"P\", [ui::text(s.n)]) }\n";
    let tea = Arrival { name: "Tea", source: page, from: Some(("Sam", "by mesh")), ..Arrival::default() };
    let id = s.stage.sys.receive_program(&tea).unwrap();
    s.stage.sys.keep_parcel(true);
    s.stage.sys.run_program(id, false);
    real_until(&mut s, "the page", |s| s.stage.sys.progress().1 == RunState::Open);
    let old = s.engine.as_ref().unwrap().process();
    // The process of this test's own engine.
    assert!(std::process::Command::new("kill").args(["-9", &old.to_string()]).status().unwrap().success());
    real_until(&mut s, "the end", |s| s.stage.sys.progress().1 == RunState::Failed);
    assert_eq!(s.stage.sys.report().unwrap().failure.unwrap().trouble, Trouble::Defect);
    assert!(!s.stage.sys.stranger_runs() && !s.stage.sys.rune_is_dead());
    assert_ne!(s.engine.as_ref().unwrap().process(), old);
    // And everything works again.
    s.stage.sys.run_program(id, false);
    real_until(&mut s, "the page again", |s| s.stage.sys.progress().1 == RunState::Open);
}

#[test]
fn a_rune_that_hangs_is_replaced() {
    let disk = Disk::new();
    let Some(mut s) = real(&disk) else { return };
    let id = s.stage.sys.create_program("Tea", "pub fn view(s) { ui::page(\"P\", []) }\n").unwrap();
    s.stage.sys.run_program(id, false);
    real_until(&mut s, "the page", |s| s.stage.sys.progress().1 == RunState::Open);
    let old = s.engine.as_ref().unwrap().process();
    assert!(std::process::Command::new("kill").args(["-STOP", &old.to_string()]).status().unwrap().success());
    // Another start waits for the end of this one, which never comes.
    assert!(s.stage.sys.run_program(id, false));
    assert_eq!(s.stage.sys.progress(), (id, RunState::Starting));
    real_until(&mut s, "the page of another Rune", |s| {
        s.engine.as_ref().is_some_and(|e| e.process() != old) && s.stage.sys.progress().1 == RunState::Open
    });
}

/// What HandOS cannot do yet is an error for the app and never silence, and
/// nobody is asked to permit it.
#[test]
fn what_cannot_be_done_is_said() {
    let Some(mut s) = real(&Disk::new()) else { return };
    let source = r#"pub async fn main() {
    files::open().await;
    println!("not reached");
}
"#;
    let id = s.stage.sys.create_program("Wishes", source).unwrap();
    s.stage.open(Id::Code, id);
    s.stage.keys(&[Key::Command('R')]);
    real_until(&mut s, "the output", |s| s.stage.shell.screen() == Id::Output);
    real_until(&mut s, "the end", |s| s.stage.sys.progress().1 == RunState::Ended);
    s.wait(300);
    let r = s.stage.sys.report().unwrap();
    assert_eq!(printed(&s), [CANNOT], "{:?} {:?}", r.failure, r.flaws());
}

/// Day 0 is a day like any other: the first tick counts there too.
#[test]
fn a_habit_counts_without_a_clock() {
    let Some(mut s) = sim() else { return };
    s.set_clock(100);
    let id = new(&mut s, "Habits too", include_str!("../../../design/rune/habits.rn"));
    s.stage.open(Id::RuneApp, id);
    until(&mut s, "the app", state(RunState::Open));
    s.wait(300);
    s.stage.keys(&[Key::Enter]);
    s.wait(500);
    s.stage.type_text("Walk");
    s.stage.keys(&[Key::Enter]);
    s.wait(500);
    s.stage.keys(&[Key::Char(' ')]);
    s.wait(500);
    s.stage.keys(&[Key::Backspace]);
    until(&mut s, "the end", state(RunState::Ended));
    s.stage.open(Id::Console, id);
    s.stage.type_text("s.habits[0].days");
    s.stage.keys(&[Key::Enter]);
    until(&mut s, "the answer", |s| !s.stage.sys.report().unwrap().talks().is_empty());
    assert_eq!(&*s.stage.sys.report().unwrap().talks()[0].answer, "1");
}

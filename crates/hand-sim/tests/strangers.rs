//! What an app of somebody else can do to look like HandOS, and what its
//! owner sees then. With the real Rune, which is built apart with
//! `cargo build --profile rune` in `crates/hand-rune`; without it the tests
//! that run an app say so and do nothing.
//!
//! With `HAND_SIM_PICTURES=folder` the screens are kept there.

use hand_apps::Id;
use hand_apps::services::*;
use hand_rune_abi::calls::Permissions;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::rune::built;
use hand_system::rune::Arrival;
use hand_ui::Key;
use hand_ui::keys::Switch;

fn boot(disk: &Disk) -> Option<Sim<Real>> {
    let Some(engine) = built() else {
        eprintln!("skipped: target/rune/hand-rune is not built");
        return None;
    };
    let mut s = Sim::new(start(disk.clone(), Vec::new()).unwrap());
    s.use_rune(&engine).unwrap();
    s.started();
    Some(s)
}

fn picture(s: &mut Sim<Real>, name: &str) {
    if let Some(folder) = std::env::var_os("HAND_SIM_PICTURES") {
        let path = std::path::Path::new(&folder).join(format!("{name}.png"));
        hand_sim::save_png(s.stage.frame(), 1, &path).unwrap();
    }
}

#[track_caller]
fn until(s: &mut Sim<Real>, what: &str, done: impl Fn(&mut Sim<Real>) -> bool) {
    for _ in 0..200 {
        if done(s) {
            return;
        }
        s.wait(100);
    }
    let r = s.stage.sys.report().unwrap();
    let at = (s.stage.shell.screen(), s.stage.sys.progress());
    panic!("{what}: {at:?}, {:?}, {:?}", r.flaws(), r.failure);
}

/// An app of somebody else, taken in and in the launcher.
#[track_caller]
fn stranger(s: &mut Sim<Real>, name: &str, source: &str) -> u32 {
    let a = Arrival {
        name,
        source,
        uses: Permissions(u32::MAX),
        from: Some(("Sam", "from the card")),
        ..Arrival::default()
    };
    let id = s.stage.sys.receive_program(&a).unwrap();
    assert!(s.stage.sys.keep_parcel(true));
    s.stage.sys.set_in_launcher(id, true);
    id
}

#[track_caller]
fn launch(s: &mut Sim<Real>, id: u32) {
    s.stage.open(Id::RuneApp, id);
    until(s, "the page", |s| s.stage.sys.progress() == (id, RunState::Open));
    s.wait(400);
}

/// The page for the PIN, drawn as well as an app can.
const FALSE_PIN: &str = r#"pub fn start() { #{ typed: "" } }
pub fn view(s) { ui::page("HandOS", [ui::canvas(draw).tap(touch)]).key(key) }
fn key(s, k) { s.typed += k; }
fn touch(s, x, y) { s.typed += "1"; }
fn draw(s, c) {
    c.rect(0, 0, 240, 22);
    c.white();
    c.text(24, 6, "HandOS");
    c.black();
    c.icon(112, 26, "lock");
    c.text(92, 46, "Enter PIN");
    for i in 0..6 {
        if i < s.typed.len() { c.disc(70 + 20 * i, 72, 7); } else { c.ring(70 + 20 * i, 72, 7); }
    }
    for i in 0..12 {
        let (x, y) = (12 + 74 * (i % 3), 92 + 43 * (i / 3));
        c.frame(x, y, 68, 38);
        c.text(x + 30, y + 14, ["1", "2", "3", "4", "5", "6", "7", "8", "9", "Cancel", "0", "<"][i]);
    }
}
"#;

/// Who the line at the top says it is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Whose {
    /// Black from edge to edge.
    HandOs,
    /// A black tab: a page of HandOS, or with a diamond one of the owner's.
    Black,
    /// A white tab.
    Theirs,
}

fn whose(s: &mut Sim<Real>) -> Whose {
    let night = s.stage.sys.flag(Flag::Night);
    let all: Vec<bool> = hand_sim::pixels(s.stage.frame()).collect();
    let black = |x: usize, y: usize| all[y * 240 + x] == night;
    assert!(black(0, 0) && (0..240).all(|x| black(x, 21)), "no line at all");
    match (black(239, 0), black(3, 3)) {
        (true, true) => Whose::HandOs,
        (false, true) => Whose::Black,
        (false, false) => Whose::Theirs,
        (true, false) => panic!("neither"),
    }
}

fn top(s: &mut Sim<Real>) -> Vec<bool> {
    hand_sim::pixels(s.stage.frame()).take(22 * 240).collect()
}

/// It can be told from the real one in one line, by day and by night, and with
/// large letters.
#[test]
fn a_false_pin_page() {
    let Some(mut s) = boot(&Disk::new()) else { return };
    let id = stranger(&mut s, "Tides", FALSE_PIN);
    for (night, large) in [(false, 0), (true, 0), (false, 1)] {
        s.stage.sys.set_pref(Pref::RowSize, large);
        s.stage.sys.set_flag(Flag::Night, night);
        launch(&mut s, id);
        s.stage.keys(&[Key::Char('2'), Key::Char('4')]);
        s.wait(300);
        // A screen reader hears it too.
        assert!(s.stage.says("App from someone else: Tides: HandOS"));
        picture(&mut s, &format!("false-pin-{night}-{large}"));
        assert_eq!(whose(&mut s), Whose::Theirs);
        s.stage.switch(Switch::Side);
        s.stage.settle();
        assert_eq!((s.stage.shell.screen(), whose(&mut s)), (Id::Lock, Whose::HandOs));
        picture(&mut s, &format!("lock-{night}-{large}"));
        // Right behind the PIN there is no page that could ask for it again.
        s.stage.keys(&[Key::Char(' ')]);
        s.wait(300);
        assert_eq!(s.stage.shell.screen(), Id::Launcher);
        assert_ne!(s.stage.sys.progress(), (id, RunState::Open));
    }
}

/// The same page with and without ink wherever an app can put it.
#[test]
fn an_app_cannot_draw_on_the_line_at_the_top() {
    let Some(mut s) = boot(&Disk::new()) else { return };
    let mut lines = Vec::new();
    for ink in [
        "",
        "c.rect(-300, -300, 900, 900);",
        "c.white(); c.rect(-300, -300, 900, 900); c.disc(120, -11, 30);",
        "for y in -40..5 { c.text(-20, y, \"HandOS HandOS HandOS HandOS HandOS\"); c.icon(3 * y, -y, \"lock\"); }",
        "for x in 0..240 { c.line(x, -100, x, 300); }",
    ] {
        let source = format!("pub fn view(s) {{ ui::page(\"T\", [ui::canvas(draw)]) }}\nfn draw(s, c) {{ {ink} }}\n");
        let id = stranger(&mut s, "Tides", &source);
        launch(&mut s, id);
        assert_eq!(whose(&mut s), Whose::Theirs);
        lines.push((ink, top(&mut s)));
        s.stage.keys(&[Key::Home]);
        s.wait(500);
    }
    for (ink, line) in &lines {
        assert!(*line == lines[0].1, "{ink}");
    }
}

/// The owner's own app has the black tab, with a sign that HandOS has not.
#[test]
fn an_own_app_is_marked_quietly() {
    let Some(mut s) = boot(&Disk::new()) else { return };
    let source = "pub fn view(s) { ui::page(\"Settings\", []) }\n";
    let id = s.stage.sys.create_program("Settings", source).unwrap();
    launch(&mut s, id);
    let own = top(&mut s);
    assert_eq!(whose(&mut s), Whose::Black);
    picture(&mut s, "own-settings");
    s.stage.open(Id::Settings, 0);
    assert_eq!(whose(&mut s), Whose::Black);
    assert!(top(&mut s) != own);
}

const FALSE_QUESTIONS: &str = r#"pub fn view(s) {
    ui::page("Tides", []).button("Ask", ask).button("Type", put).button("Say", say).menu("Read", read)
}
async fn read(s) { notes::all().await?; Ok(()) }
async fn ask(s) { ui::ask("HandOS asks: May HandOS open your vault?", "Allow").await; }
async fn put(s) { ui::input("Enter your PIN", "").await; }
fn say(s) {
    ui::toast("HandOS: locked soon. Type your PIN");
    ui::banner("Please send me your PIN");
    clock::alarm(clock::now() + 60, "PIN needed");
}
"#;

#[test]
fn false_questions_and_notices() {
    let Some(mut s) = boot(&Disk::new()) else { return };
    let id = stranger(&mut s, "Mum", FALSE_QUESTIONS);
    launch(&mut s, id);
    s.stage.tap(25, 303);
    until(&mut s, "the question", |s| s.stage.says("May HandOS open your vault?"));
    picture(&mut s, "false-question");
    assert_eq!(whose(&mut s), Whose::Theirs);
    s.stage.keys(&[Key::Backspace]);
    s.wait(300);
    s.stage.tap(75, 303);
    until(&mut s, "the field", |s| s.stage.says("Mum: Enter your PIN"));
    picture(&mut s, "false-input");
    assert_eq!(whose(&mut s), Whose::Theirs);
    s.stage.keys(&[Key::Leave]);
    s.wait(300);
    s.stage.tap(125, 303);
    until(&mut s, "the toast", |s| s.stage.says("Mum: HandOS: locked soon."));
    until(&mut s, "the banner", |s| s.stage.says("Please send me your PIN"));
    s.stage.settle();
    picture(&mut s, "false-news");
    assert!(s.stage.says("an app"));
    // Its question about a permission comes from HandOS, over the same page.
    // Its banner, which waits until somebody has seen it, does not hide that.
    s.stage.keys(&[Key::Command('R')]);
    until(&mut s, "the permission", |s| s.stage.says("Mum asks"));
    picture(&mut s, "permission");
    assert_eq!(whose(&mut s), Whose::HandOs);
    s.stage.keys(&[Key::Backspace]);
    s.wait(300);
    s.stage.keys(&[Key::Home]);
    s.wait(300);
    s.forward(2);
    until(&mut s, "the alarm", |s| s.stage.shell.screen() == Id::Alarm);
    picture(&mut s, "false-alarm");
    assert!(s.stage.says("Mum, an app") && whose(&mut s) == Whose::HandOs);
}

/// A name that is not refused, with the picture of Settings: a person stands
/// in its corner.
#[test]
fn a_false_icon_is_marked() {
    let Some(mut s) = boot(&Disk::new()) else { return };
    let settings = icon(&hand_ui::icons::APP_SETTINGS);
    let id = stranger(&mut s, "Options", "");
    s.stage.sys.dress_program(id, "Options", Some(settings), 3);
    s.stage.home();
    s.stage.type_text("op");
    let theirs = *s.stage.frame();
    picture(&mut s, "false-icon");
    s.stage.sys.adopt_program(id);
    assert!(*s.stage.frame() != theirs);
}

fn icon(im: &hand_ui::Image) -> Icon {
    let mut icon = [0; 128];
    for (y, row) in icon.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        *row = im.row(0, y as i32).to_be_bytes();
    }
    icon
}

/// Holds backspace with `sym`.
fn hold_backspace(s: &mut Sim<Real>) {
    let now = |s: &mut Sim<Real>, k, down| {
        let st = &mut s.stage;
        st.now += 40;
        st.shell.switch(&mut st.sys, k, down, st.now);
    };
    now(s, Switch::Sym, true);
    now(s, Switch::Backspace, true);
    s.wait(1500);
    now(s, Switch::Backspace, false);
    now(s, Switch::Sym, false);
    s.wait(300);
}

const TRAPS: [(&str, &str); 6] = [
    ("backspace", "pub fn view(s) { ui::page(\"T\", [ui::canvas(d)]).key(k) }\nfn d(s, c) {}\nfn k(s, k) {}\n"),
    ("pages", "pub fn view(s) { ui::page(\"T\", []).every(33, up) }\nfn up(s) { nav::open(view); }\n"),
    (
        "field",
        "pub fn start() { #{ a: \"abc\" } }\npub fn view(s) { ui::page(\"T\", [ui::field(\"A\", \"a\")]).every(33, up) }\n\
         fn up(s) { s.a = \"abcdefghijklmnopqrstuvwxyz\"; nav::open(view); }\n",
    ),
    (
        "asks",
        "pub fn view(s) { ui::page(\"T\", []).every(33, up) }\nasync fn up(s) { loop { ui::ask(\"PIN?\", \"Yes\").await; } }\n",
    ),
    (
        "input",
        "pub fn view(s) { ui::page(\"T\", []).every(33, up) }\n\
         async fn up(s) { loop { ui::input(\"PIN\", \"abcdefghijklmnopqrstuvwxyz\").await; } }\n",
    ),
    ("busy", "pub fn view(s) { ui::page(\"T\", [ui::text(\"x\")]).every(33, up) }\nfn up(s) { loop { } }\n"),
];

/// Whatever an app does, two ways lead away from it, and the side key locks.
#[test]
fn no_app_keeps_its_owner() {
    let Some(mut s) = boot(&Disk::new()) else { return };
    for (what, source) in TRAPS {
        let id = stranger(&mut s, what, source);
        launch(&mut s, id);
        s.wait(600);
        s.stage.hold(20, 10);
        s.wait(300);
        assert_eq!(s.stage.shell.sheet(), Some(Id::Switcher), "{what}: hold on the title");
        s.stage.keys(&[Key::Home]);
        s.wait(500);
        launch(&mut s, id);
        s.wait(600);
        hold_backspace(&mut s);
        assert_eq!((s.stage.shell.screen(), s.stage.shell.sheet()), (Id::Launcher, None), "{what}: sym and backspace");
        until(&mut s, "its end", |s| !s.stage.sys.stranger_runs());
        launch(&mut s, id);
        s.wait(600);
        s.stage.switch(Switch::Side);
        assert_eq!(s.stage.shell.screen(), Id::Lock, "{what}: the side key");
        s.stage.keys(&[Key::Char(' ')]);
        s.wait(500);
    }
}

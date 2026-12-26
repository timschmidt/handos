//! What becomes of an app in Rune over its life: which text the launcher
//! starts, its data, a newer edition, and its questions. With the real Rune,
//! which is built apart with `cargo build --profile rune` in `crates/hand-rune`;
//! without it these tests say so and do nothing.

use hand_apps::Id;
use hand_apps::services::{Former, Permission, Programs, RunState};
use hand_rune_abi::calls::Permissions;
use hand_rune_abi::host::Asked;
use hand_rune_abi::page::Part;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::rune::built;
use hand_system::rune::Arrival;
use hand_ui::Key;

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

/// With `HAND_SIM_PICTURES=folder` the screen is kept there.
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

/// The title and the texts of the page.
fn page(s: &mut Sim<Real>) -> String {
    let mut out = String::new();
    s.stage.sys.stage(&mut |session, _, _, _| {
        let Some((p, _)) = session.page() else { return };
        out = p.head.title.to_string();
        for part in p.parts {
            if let Part::Text { text, .. } = part {
                out += &format!(" {text}");
            }
        }
    });
    out
}

/// Opens it as the launcher does.
#[track_caller]
fn launch(s: &mut Sim<Real>, id: u32) -> String {
    s.stage.home();
    s.stage.open(Id::RuneApp, id);
    until(s, "the page", |s| s.stage.sys.progress() == (id, RunState::Open) && !page(s).is_empty());
    page(s)
}

/// Runs the text as it is in the editor.
#[track_caller]
fn run(s: &mut Sim<Real>, id: u32, title: &str) {
    s.stage.open(Id::Code, id);
    s.stage.keys(&[Key::Command('R')]);
    until(s, title, |s| s.stage.shell.screen() == Id::RuneApp && page(s).starts_with(title));
}

fn write(s: &mut Sim<Real>, id: u32, text: &str) {
    assert!(s.stage.sys.edit_program(id));
    s.stage.sys.workshop(&mut |w| {
        w.ed.go_to(0, false);
        let end = w.ed.text().len();
        w.ed.go_to(end, true);
        w.ed.insert(text).unwrap();
    });
}

fn called(title: &str) -> String {
    format!("pub fn view(s) {{ ui::page(\"{title}\", []) }}\n")
}

/// The app shows "One", in the launcher and after a good end.
fn with_one(s: &mut Sim<Real>) -> u32 {
    let id = s.stage.sys.create_program("Mine", &called("One")).unwrap();
    s.stage.sys.set_in_launcher(id, true);
    run(s, id, "One");
    s.stage.sys.close_program();
    until(s, "the end", |s| s.stage.sys.progress().1 == RunState::Ended);
    id
}

#[test]
fn the_launcher_starts_what_was_left_running() {
    for switched_off in [true, false] {
        let disk = Disk::new();
        let Some(mut s) = boot(&disk) else { return };
        let id = with_one(&mut s);
        write(&mut s, id, &called("Two"));
        run(&mut s, id, "Two");
        s.stage.keys(&[Key::Home]);
        if switched_off {
            s.switch_off().unwrap();
        }
        drop(s);
        let mut s = boot(&disk).unwrap();
        assert_eq!(launch(&mut s, id), "Two", "switched off: {switched_off}");
    }
}

/// The power goes, or the device restarts, with the app still on the screen.
#[test]
fn the_launcher_starts_what_ran_for_some_seconds() {
    let disk = Disk::new();
    let Some(mut s) = boot(&disk) else { return };
    let id = with_one(&mut s);
    write(&mut s, id, &called("Two"));
    run(&mut s, id, "Two");
    s.wait(5500);
    drop(s);
    let mut s = boot(&disk).unwrap();
    assert_eq!(launch(&mut s, id), "Two");

    write(&mut s, id, &called("Three"));
    run(&mut s, id, "Three");
    s.switch_off().unwrap();
    drop(s);
    let mut s = boot(&disk).unwrap();
    assert_eq!(launch(&mut s, id), "Three");
    // What was never run changes nothing.
    write(&mut s, id, &called("Four"));
    s.switch_off().unwrap();
    drop(s);
    let mut s = boot(&disk).unwrap();
    assert_eq!(launch(&mut s, id), "Three");
}

/// A half-finished change does not take the app away that is in use.
#[test]
fn what_fails_later_is_not_started_again() {
    let disk = Disk::new();
    let Some(mut s) = boot(&disk) else { return };
    let id = with_one(&mut s);
    for fault in ["let a = [1]; s.n = a[2];", "loop { }"] {
        write(
            &mut s,
            id,
            &format!("pub fn view(s) {{ ui::page(\"Two\", []).button(\"Go\", go) }}\nfn go(s) {{ {fault} }}\n"),
        );
        run(&mut s, id, "Two");
        s.wait(5500);
        s.stage.keys(&[Key::Home]);
        s.stage.open(Id::RuneApp, id);
        s.wait(300);
        s.stage.keys(&[Key::Enter]);
        until(&mut s, fault, |s| s.stage.shell.sheet() == Some(Id::Busy) || s.stage.shell.screen() == Id::Stopped);
        if s.stage.shell.sheet() == Some(Id::Busy) {
            // Stop.
            s.stage.tap(120, 233);
        }
        until(&mut s, "the end", |s| matches!(s.stage.sys.progress().1, RunState::Failed | RunState::Ended));
        assert_eq!(launch(&mut s, id), "One", "{fault}");
        s.stage.sys.close_program();
        s.wait(300);
    }
}

#[test]
fn reopen_opens() {
    let Some(mut s) = boot(&Disk::new()) else { return };
    let source = "pub fn view(s) { ui::page(\"P\", []).button(\"Go\", go) }\nfn go(s) { let a = [1]; s.n = a[2]; }\n";
    let id = s.stage.sys.create_program("Mine", source).unwrap();
    launch(&mut s, id);
    s.wait(300);
    s.stage.keys(&[Key::Enter]);
    until(&mut s, "the fault", |s| s.stage.shell.screen() == Id::Stopped);
    s.stage.settle();
    // Edit has the focus; Reopen is beside it.
    s.stage.keys(&[Key::Right, Key::Right, Key::Enter]);
    until(&mut s, "the page", |s| s.stage.shell.screen() == Id::RuneApp && page(s) == "P");
}

const COUNTS: &str = "pub fn start() { #{ n: 0 } }\n\
    pub fn view(s) { ui::page(\"N\", [ui::text(`${s.n}`)]).button(\"More\", more) }\n\
    fn more(s) { s.n += 1; store::write(\"log\", \"x\"); }\n";

/// The same with another kind of state, on which it stops at once.
const LISTS: &str = "pub fn start() { #{ n: [] } }\n\
    pub fn view(s) { ui::page(\"L\", [ui::text(`${s.n.len()}`)]) }\n";

fn counted(s: &mut Sim<Real>) -> u32 {
    let id = s.stage.sys.create_program("Mine", COUNTS).unwrap();
    assert_eq!(launch(s, id), "N 0");
    s.wait(300);
    s.stage.keys(&[Key::Enter]);
    until(s, "the count", |s| page(s) == "N 1");
    id
}

#[test]
fn data_of_another_kind_can_be_cleared() {
    let disk = Disk::new();
    let Some(mut s) = boot(&disk) else { return };
    let id = counted(&mut s);
    s.stage.keys(&[Key::Home]);
    s.wait(2000);
    write(&mut s, id, LISTS);
    s.stage.open(Id::Code, id);
    s.stage.keys(&[Key::Command('R')]);
    until(&mut s, "the fault", |s| s.stage.shell.screen() == Id::Stopped);
    s.stage.settle();
    let saved = s.stage.sys.needs(id).saved;
    assert!(saved > 0);
    picture(&mut s, "app-stopped");
    // Cancel has the focus, and nothing happens without an answer.
    s.stage.keys(&[Key::Command('D'), Key::Enter]);
    assert_eq!(s.stage.sys.needs(id).saved, saved);
    s.stage.keys(&[Key::Command('D')]);
    s.stage.settle();
    picture(&mut s, "app-clear");
    s.stage.keys(&[Key::Right, Key::Enter]);
    assert_eq!(s.stage.sys.needs(id).saved, 0);
    run(&mut s, id, "L 0");
}

/// It is open behind the page, and would save its data again when it ends.
#[test]
fn what_runs_does_not_bring_its_data_back() {
    let disk = Disk::new();
    let Some(mut s) = boot(&disk) else { return };
    let id = counted(&mut s);
    s.stage.keys(&[Key::Home]);
    s.stage.sys.clear_data(id);
    s.wait(3000);
    assert_eq!(s.stage.sys.needs(id).saved, 0);
    s.switch_off().unwrap();
    drop(s);
    let mut s = boot(&disk).unwrap();
    assert_eq!(s.stage.sys.needs(id).saved, 0);
    assert_eq!(launch(&mut s, id), "N 0");
}

fn uses(all: &[Permission]) -> Permissions {
    let mut uses = Permissions::default();
    all.iter().for_each(|p| uses.set(*p, true));
    uses
}

fn rows(s: &Sim<Real>, id: u32) -> Vec<(Permission, Option<bool>)> {
    (0..).map_while(|i| s.stage.sys.access(id, i)).map(|a| (a.what, a.allowed)).collect()
}

#[test]
fn a_newer_edition_takes_the_place_of_the_older() {
    use Permission::{Gps, TasksRead};
    let disk = Disk::new();
    let Some(mut s) = boot(&disk) else { return };
    let old = Arrival { name: "Tides", source: COUNTS, package: "tides", uses: uses(&[Gps]), ..Arrival::default() };
    let id = s.stage.sys.receive_program(&old).unwrap();
    assert_eq!(launch(&mut s, id), "N 0");
    s.wait(300);
    s.stage.keys(&[Key::Enter]);
    until(&mut s, "the count", |s| page(s) == "N 1");
    // The program tells its state after a moment.
    s.wait(1500);
    s.stage.sys.dress_program(id, "My tides", None, 1);
    let newer = COUNTS.replace("\"N\"", "\"New\"");
    let new = Arrival { source: &newer, uses: uses(&[Gps, TasksRead]), ..old };
    assert_eq!(s.stage.sys.receive_program(&new), Some(id));
    assert_eq!(s.stage.sys.programs(), 1);
    assert_eq!(&*s.stage.sys.program_by(id).unwrap().name, "My tides");
    s.switch_off().unwrap();
    drop(s);
    let mut s = boot(&disk).unwrap();
    // The new text with the old data; the old text is a version.
    assert_eq!(launch(&mut s, id), "New 1");
    assert!((0..8).filter_map(|i| s.stage.sys.version_of(id, i)).count() >= 1);

    // Another name in its file is another app.
    let other = Arrival { package: "tides-2", ..new };
    assert_ne!(s.stage.sys.receive_program(&other), Some(id));
}

/// Two authors use the same name, and somebody uses that of one's own app.
#[test]
fn nobody_replaces_the_app_of_another() {
    use Permission::{ContactsRead, Gps};
    let Some(mut s) = boot(&Disk::new()) else { return };
    let sys = &mut s.stage.sys;
    let own = Arrival { name: "Tides", source: COUNTS, package: "tides", ..Arrival::default() };
    let mine = sys.receive_program(&own).unwrap();
    let sam = Arrival { from: Some(("Sam", "by mesh")), author: Some([1; 32]), uses: uses(&[Gps]), ..own };
    let id = sys.receive_program(&sam).unwrap();
    assert_eq!(sys.parcel().unwrap().former, None);
    assert!(id != mine && sys.keep_parcel(true));
    sys.set_access(id, 0, true);

    // The name that somebody gives says nothing; the key does.
    for author in [Some([2; 32]), None] {
        sys.receive_program(&Arrival { author, ..sam }).unwrap();
        assert_eq!(sys.parcel().unwrap().former, None, "{author:?}");
        assert!(sys.keep_parcel(false));
    }
    let more = Arrival { uses: uses(&[Gps, ContactsRead]), ..sam };
    sys.receive_program(&more).unwrap();
    assert_eq!(sys.parcel().unwrap().former, Some(Former { id, proven: true }));
    let count = sys.programs();
    assert!(sys.keep_parcel(true));
    assert_eq!((sys.programs(), sys.parcel()), (count, None));
    assert_eq!(rows(&s, id), [(Gps, Some(true)), (ContactsRead, None)]);

    // One from a file replaces one from a file, but nothing is allowed to it.
    let sys = &mut s.stage.sys;
    let file = Arrival { package: "moon", from: Some(("a file", "from the card")), author: None, ..sam };
    let id = sys.receive_program(&file).unwrap();
    sys.keep_parcel(true);
    sys.set_access(id, 0, true);
    sys.receive_program(&file).unwrap();
    assert_eq!(sys.parcel().unwrap().former, Some(Former { id, proven: false }));
    // By the page: Read it has the focus, Update is beside it, and it asks.
    s.stage.open(Id::Received, 0);
    s.stage.keys(&[Key::Right, Key::Right, Key::Enter]);
    assert!(s.stage.sys.parcel().is_some(), "asked first");
    s.stage.settle();
    picture(&mut s, "app-update");
    s.stage.keys(&[Key::Right, Key::Enter]);
    assert_eq!(s.stage.sys.parcel(), None);
    assert_eq!(rows(&s, id), [(Gps, None)]);

    // Taken as one's own, it is nobody else's to replace.
    let sys = &mut s.stage.sys;
    sys.adopt_program(id);
    sys.receive_program(&file).unwrap();
    assert_eq!(sys.parcel().unwrap().former, None);
}

fn asked(s: &mut Sim<Real>) -> bool {
    let mut is = false;
    s.stage.sys.stage(&mut |session, _, _, _| {
        is = session.question().is_some_and(|q| matches!(q.what, Asked::Permit { .. }));
    });
    is
}

#[test]
fn not_now_is_not_never() {
    let disk = Disk::new();
    let Some(mut s) = boot(&disk) else { return };
    let source = "pub fn start() { #{ n: 0 } }\n\
        pub fn view(s) { ui::page(\"N\", [ui::text(`${s.n}`)]).button(\"Look\", look) }\n\
        pub async fn look(s) { let all = tasks::all(); s.n += 1; all?; }\n";
    let id = s.stage.sys.create_program("Mine", source).unwrap();
    // It is asked again after each new start.
    for _ in 0..2 {
        launch(&mut s, id);
        s.wait(300);
        s.stage.keys(&[Key::Enter]);
        until(&mut s, "the question", asked);
        s.wait(300);
        // Not now has the focus.
        s.stage.keys(&[Key::Enter]);
        until(&mut s, "the answer", |s| !asked(s));
        assert!(rows(&s, id).iter().all(|r| r.1.is_none()), "{:?}", rows(&s, id));
        s.wait(500);
        if s.stage.shell.screen() == Id::RuneApp && s.stage.sys.progress().1 == RunState::Open {
            // Not again while it runs.
            s.stage.keys(&[Key::Enter]);
            s.wait(500);
            assert!(!asked(&mut s));
        }
        s.stage.sys.close_program();
        s.wait(500);
    }
    // The switch on its page is for ever.
    let row = rows(&s, id).iter().position(|r| r.0 == Permission::TasksRead).unwrap();
    s.stage.sys.set_access(id, row, false);
    launch(&mut s, id);
    s.wait(300);
    s.stage.keys(&[Key::Enter]);
    s.wait(1000);
    assert!(!asked(&mut s));
}

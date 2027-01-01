//! Programs in Rune over the real services: what is kept over a restart, what
//! an app sees of the owner's records, and what is closed while one from
//! somebody else runs. The invented Rune stands at the other end; `rune.rs`
//! has the tests with the real one.

use hand_apps::Id;
use hand_apps::services::*;
use hand_apps::strings::EN;
use hand_rune_abi::calls::Permissions;
use hand_rune_abi::host::{Kind as Sort, Pick, Record as Entry};
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_system::rune::Arrival;
use hand_ui::Key;

/// Thursday 24 December 2026, the day that the simulator starts on.
const TODAY: i64 = 20_811;
const DAY: i64 = 86_400;

fn boot(disk: &Disk) -> Sim<Real> {
    let mut s = Sim::new(start(disk.clone(), Vec::new()).unwrap());
    s.started();
    s
}

fn runs(s: &mut Sim<Real>, id: u32, edited: bool) {
    assert!(s.stage.sys.run_program(id, edited));
    s.wait(300);
    assert_eq!(s.stage.sys.progress(), (id, RunState::Open));
}

fn ends(s: &mut Sim<Real>) {
    s.stage.sys.close_program();
    s.wait(300);
    assert_eq!(s.stage.sys.progress().1, RunState::Ended);
}

/// Types at the end of the program in the editor.
fn types(s: &mut Sim<Real>, id: u32, text: &str) {
    assert!(s.stage.sys.edit_program(id));
    s.stage.sys.workshop(&mut |w| {
        let end = w.ed.text().len();
        w.ed.go_to(end, false);
        w.ed.insert(text).unwrap();
    });
}

fn text(s: &mut Sim<Real>, id: u32) -> String {
    assert!(s.stage.sys.edit_program(id));
    let mut all = String::new();
    s.stage.sys.workshop(&mut |w| all = w.ed.text().parts(0..w.ed.text().len()).concat());
    all
}

/// What the running program can ask of HandOS.
fn asks<T>(s: &mut Sim<Real>, f: impl FnOnce(&mut dyn Services) -> T) -> T {
    let (mut f, mut out) = (Some(f), None);
    s.stage.sys.stage(&mut |_, _, services, _| out = f.take().map(|f| f(services)));
    out.unwrap()
}

fn allow(s: &mut Sim<Real>, all: &[Permission]) {
    asks(s, |v| all.iter().for_each(|p| v.allow(*p, "", true)));
}

/// The titles of the records that it gets.
fn titles(v: &dyn Services, kind: Sort, pick: Pick<'_>, private: bool) -> Vec<String> {
    let mut all = Vec::new();
    v.records(kind, pick, private, 0, &mut |r| {
        all.push(match *r {
            Entry::Event { title, .. } | Entry::Task { title, .. } | Entry::Note { title, .. } => title.to_string(),
            Entry::Contact { name, .. } => name.to_string(),
        });
        true
    });
    all
}

fn note(sys: &mut Real, text: &str) -> u32 {
    let id = sys.add_note();
    assert!(sys.note_text(id).unwrap().splice(0..0, text));
    id
}

#[test]
fn a_program_is_there_after_a_restart() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let id = s.stage.sys.create_program("Tea", "pub fn view(s) {}\n").unwrap();
    types(&mut s, id, "// more");
    s.wait(1500);
    // Without switching off: this is lost.
    types(&mut s, id, " and lost");
    drop(s);

    let mut s = boot(&disk);
    let sys = &mut s.stage.sys;
    assert_eq!(sys.programs(), 1);
    let p = sys.program(0).unwrap();
    assert_eq!((p.id, &*p.name, p.lines, p.foreign, p.standing), (id, "Tea", 2, false, Standing::New));
    assert_eq!(p.changed, Moment { day: TODAY as i32, minute: 641 });
    assert_eq!(text(&mut s, id), "pub fn view(s) {}\n// more");
    // What the owner decides is stored at once, and the text when the device
    // is switched off.
    s.stage.sys.dress_program(id, "Tea timer", Some([0x55; 128]), 2);
    s.stage.sys.set_in_launcher(id, true);
    types(&mut s, id, " and kept");
    s.switch_off().unwrap();
    drop(s);

    let mut s = boot(&disk);
    let p = s.stage.sys.program_by(id).unwrap();
    assert_eq!((&*p.name, p.icon, p.category, p.in_launcher), ("Tea timer", Some([0x55; 128]), 2, true));
    assert_eq!(text(&mut s, id), "pub fn view(s) {}\n// more and kept");
}

#[test]
fn the_launcher_starts_the_last_good_version() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let id = s.stage.sys.create_program("App", "// one\n").unwrap();
    s.stage.sys.edit_program(id);
    runs(&mut s, id, true);
    assert_eq!(s.stage.sys.program_by(id).unwrap().standing, Standing::Runs);
    ends(&mut s);
    assert_eq!(s.stage.sys.version_of(id, 0).unwrap().1, 1);
    // The same text again is no new version.
    runs(&mut s, id, true);
    ends(&mut s);
    assert!(s.stage.sys.version_of(id, 1).is_none());

    // The words with which the invented Rune finds an error.
    types(&mut s, id, "fn tell(d) { in hours { } }\n");
    assert_eq!(s.stage.sys.program_by(id).unwrap().standing, Standing::Changed);
    s.stage.sys.run_program(id, true);
    s.wait(300);
    assert_eq!(s.stage.sys.progress().1, RunState::Refused);
    let wrong = s.stage.sys.program_by(id).unwrap().standing;
    assert_eq!(wrong, Standing::Wrong(2));
    s.switch_off().unwrap();
    drop(s);

    let mut s = boot(&disk);
    runs(&mut s, id, false);
    ends(&mut s);
    // That says nothing about the text in the editor.
    assert_eq!(s.stage.sys.program_by(id).unwrap().standing, wrong);
    // The good one comes back, and the other becomes a version.
    s.stage.sys.restore_version(id, 0);
    assert_eq!(text(&mut s, id), "// one\n");
    assert_eq!([0, 1].map(|i| s.stage.sys.version_of(id, i).unwrap().1), [2, 1]);
    s.stage.sys.restore_version(id, 0);
    assert!(text(&mut s, id).contains("hours"));
    // Its errors are not those of the one that takes its place.
    s.stage.sys.run_program(id, true);
    s.wait(300);
    assert_eq!(s.stage.sys.progress().1, RunState::Refused);
    s.stage.open(Id::Versions, id);
    s.stage.keys(&[Key::Down, Key::Enter]);
    assert_eq!((s.stage.shell.screen(), text(&mut s, id)), (Id::Code, "// one\n".into()));
    let mut flaws = 1;
    s.stage.sys.workshop(&mut |w| flaws = w.flaws().len());
    assert_eq!(flaws, 0);
    s.stage.sys.restore_version(id, 0);
    assert!(s.stage.sys.version_of(id, 2).is_none());
}

#[test]
fn old_versions_make_room_but_not_the_good_one() {
    let mut s = boot(&Disk::new());
    let id = s.stage.sys.create_program("App", "// 0\n").unwrap();
    for i in 1..12 {
        types(&mut s, id, &format!("// {i}\n"));
        runs(&mut s, id, true);
        ends(&mut s);
    }
    let lines: Vec<_> = (0..).map_while(|i| s.stage.sys.version_of(id, i)).map(|v| v.1).collect();
    assert_eq!(lines, [12, 11, 10, 9, 8, 7, 6, 5]);
}

#[test]
fn state_files_and_answers_are_kept() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let id = s.stage.sys.create_program("App", "").unwrap();
    let other = s.stage.sys.create_program("Other", "").unwrap();
    runs(&mut s, id, false);
    asks(&mut s, |v| {
        v.keep(b"\x01state");
        v.store("log.txt", b"One").unwrap();
        v.store("log.txt", b"Two").unwrap();
        v.store("old", b"gone").unwrap();
        v.forget("old");
        v.allow(Permission::Http, "wx.example.org", true);
        v.allow(Permission::Http, "tides.example.org", false);
        assert_eq!(v.allowed(Permission::Http, "tides.example.org"), Some(false));
    });
    s.wait(2000);
    assert_eq!(s.stage.sys.needs(id).saved, 6 + 3);
    drop(s);

    let mut s = boot(&disk);
    assert_eq!(s.stage.sys.needs(id).saved, 6 + 3);
    runs(&mut s, id, false);
    asks(&mut s, |v| {
        let (mut names, mut log) = (Vec::new(), Vec::new());
        v.names(&mut |n| names.push(n.to_string()));
        v.load("log.txt", &mut |b| log = b.to_vec());
        assert_eq!((names, log), (vec!["log.txt".to_string()], b"Two".to_vec()));
        assert_eq!(v.allowed(Permission::Http, "wx.example.org"), Some(true));
        // "Not now" was for that time only.
        assert_eq!(v.allowed(Permission::Http, "tides.example.org"), None);
        assert_eq!(v.allowed(Permission::Http, "else.example.org"), None);
        // Its folder has an end.
        let big = [b'x'; 30_000];
        let kept = (0..10).take_while(|i| v.store(&format!("f{i}"), &big).is_ok()).count();
        assert_eq!(kept, 4);
        assert!(v.store("huge", &[0; 40_000]).is_err());
    });
    ends(&mut s);
    // Nobody else gets at them.
    runs(&mut s, other, false);
    asks(&mut s, |v| {
        v.names(&mut |n| panic!("{n}"));
        v.load("log.txt", &mut |_| panic!());
        assert_eq!(v.allowed(Permission::Http, "wx.example.org"), None);
    });
}

#[test]
fn deleted_with_all_it_has_and_back_again() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let id = s.stage.sys.create_program("App", "// text\n").unwrap();
    runs(&mut s, id, false);
    asks(&mut s, |v| v.store("a", b"file").unwrap());
    ends(&mut s);
    s.stage.sys.trash_program(id);
    assert_eq!((s.stage.sys.programs(), s.stage.sys.needs(id).saved), (0, 0));
    assert!(s.stage.sys.restore_program(id));
    assert_eq!((s.stage.sys.programs(), s.stage.sys.needs(id).saved), (1, 4));
    assert_eq!(text(&mut s, id), "// text\n");
    assert!(s.stage.sys.version_of(id, 0).is_some());

    // One that is deleted while it runs leaves nothing behind.
    runs(&mut s, id, false);
    asks(&mut s, |v| v.keep(b"\x01late"));
    s.stage.sys.trash_program(id);
    s.wait(3000);
    drop(s);
    assert_eq!(boot(&disk).stage.sys.programs(), 0);
}

#[test]
fn a_power_cut_leaves_whole_programs() {
    for steps in 0..60 {
        let disk = Disk::new();
        let mut s = boot(&disk);
        let id = s.stage.sys.create_program("Old", "// old\n").unwrap();
        disk.store.cut_after(Some(steps));
        let made = s.stage.sys.create_program("New", &"// new\n".repeat(400));
        s.stage.sys.trash_program(id);
        drop(s);
        disk.store.cut_after(None);
        let mut s = boot(&disk);
        for p in (0..s.stage.sys.programs()).map(|i| s.stage.sys.program(i).unwrap()).collect::<Vec<_>>() {
            let want = if p.name == "Old" { 1 } else { 400 };
            assert_eq!(text(&mut s, p.id).lines().count(), want, "after {steps}");
        }
        if let Some(new) = made {
            assert!(s.stage.sys.program_by(new).is_some(), "after {steps}");
        }
    }
}

/// A copy without its text was there for good, and an app that the owner refused was in the list of theirs.
#[test]
fn a_power_cut_leaves_no_half_copy_and_nothing_refused() {
    for steps in 0..12 {
        let disk = Disk::new();
        let mut s = boot(&disk);
        let id = s.stage.sys.create_program("Mine", "// mine\n").unwrap();
        s.stage.sys.receive_program(&TIDES).unwrap();
        disk.store.cut_after(Some(steps));
        if steps % 2 == 0 {
            s.stage.sys.duplicate_program(id);
        } else {
            s.stage.sys.keep_parcel(false);
        }
        drop(s);
        disk.store.cut_after(None);
        let mut s = boot(&disk);
        let all: Vec<_> = (0..s.stage.sys.programs()).map(|i| s.stage.sys.program(i).unwrap()).collect();
        for p in all {
            assert!(p.name.starts_with("Mine"), "{} after {steps}", p.name);
            assert_eq!(text(&mut s, p.id), "// mine\n", "after {steps}");
        }
    }
}

/// It went to the trash while it waited, and comes back as one that was decided on.
#[test]
fn a_refused_app_comes_back_out_of_the_trash() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let id = s.stage.sys.receive_program(&TIDES).unwrap();
    s.stage.sys.keep_parcel(false);
    assert_eq!((s.stage.sys.programs(), s.stage.sys.parcel().is_none()), (0, true));
    assert!(s.stage.sys.restore_program(id));
    drop(s);
    let s = boot(&disk);
    assert_eq!((s.stage.sys.programs(), s.stage.sys.parcel().is_none()), (1, true));
}

const TIDES: Arrival<'_> = Arrival {
    name: "Tides",
    source: "// Tide clock\n",
    icon: None,
    category: 3,
    uses: Permissions(1 << Permission::NotesRead as u32 | 1 << Permission::NotesChange as u32),
    from: Some(("Sam Bright", "by mesh")),
    package: "",
    author: None,
};

#[test]
fn what_is_from_somebody_else_stays_marked() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let id = s.stage.sys.receive_program(&TIDES).unwrap();
    drop(s);
    let mut s = boot(&disk);
    let sys = &mut s.stage.sys;
    // It waits for an answer, and is in no list before.
    let parcel = sys.parcel().unwrap();
    assert_eq!((parcel.id, &*parcel.from, &*parcel.way, sys.programs()), (id, "Sam Bright", "by mesh", 0));
    let rows: Vec<_> = (0..).map_while(|i| sys.access(id, i)).map(|a| (a.what, a.allowed)).collect();
    assert_eq!(rows, [(Permission::NotesRead, None), (Permission::NotesChange, None)]);
    sys.keep_parcel(true);
    let copy = sys.duplicate_program(id).unwrap();
    drop(s);
    let mut s = boot(&disk);
    let sys = &mut s.stage.sys;
    assert!(sys.parcel().is_none() && sys.programs() == 2);
    assert!(sys.program_by(id).unwrap().foreign && sys.program_by(copy).unwrap().foreign);
    // Its list does not grow because it runs.
    runs(&mut s, id, false);
    ends(&mut s);
    assert!(s.stage.sys.access(id, 2).is_none());
    s.stage.sys.adopt_program(id);
    drop(s);
    let s = boot(&disk);
    assert!(!s.stage.sys.program_by(id).unwrap().foreign && s.stage.sys.program_by(copy).unwrap().foreign);
}

/// Where an app came from stays with it, whatever is done to it here.
#[test]
fn an_app_keeps_its_origin() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let own = s.stage.sys.create_program("Mine", "").unwrap();
    types(&mut s, own, "pub fn main() {}");
    let id = s.stage.sys.receive_program(&TIDES).unwrap();
    assert!(s.stage.sys.keep_parcel(true));
    let came = |s: &Sim<Real>, id| s.stage.sys.came(id).map(|c| (c.from.to_string(), c.changed, c.taken.is_some()));
    let sam = |changed, taken| Some(("Sam Bright".to_string(), changed, taken));
    assert_eq!((came(&s, own), came(&s, id)), (None, sam(false, false)));
    // Edited, it is still not the owner's.
    types(&mut s, id, "// more\n");
    s.switch_off().unwrap();
    drop(s);
    let mut s = boot(&disk);
    assert_eq!((came(&s, own), came(&s, id)), (None, sam(true, false)));
    assert!(s.stage.sys.program_by(id).unwrap().foreign);
    s.stage.open(Id::AppPage, id);
    assert!(s.stage.says("From Sam Bright, by mesh,") && s.stage.says("Changed here ·"));
    let copy = s.stage.sys.duplicate_program(id).unwrap();
    assert_eq!(came(&s, copy), sam(true, false));

    // Taking it asks first, and Cancel has the focus.
    let adopt = |s: &mut Sim<Real>, answer: &[Key]| {
        s.stage.open(Id::Code, id);
        s.stage.keys(&[Key::Command('M')]);
        assert!(s.stage.says(EN.mine_head));
        s.stage.keys(answer);
    };
    adopt(&mut s, &[Key::Enter]);
    assert!(s.stage.sys.program_by(id).unwrap().foreign);
    adopt(&mut s, &[Key::Right, Key::Enter]);
    assert!(!s.stage.sys.program_by(id).unwrap().foreign);
    drop(s);
    let mut s = boot(&disk);
    assert_eq!(came(&s, id), sam(true, true));
    s.stage.open(Id::AppPage, id);
    assert!(s.stage.says("From Sam Bright, by mesh,") && s.stage.says("Yours now ·"));
}

/// A newer edition is as unknown as a new app: nothing starts it but the owner.
#[test]
fn an_update_does_not_wake_by_itself() {
    let mut s = boot(&Disk::new());
    s.stage.sys.set_wake(0, &Wake::default());
    let new = Arrival { uses: Permissions(1 << Permission::Wake as u32), package: "tides", ..TIDES };
    let id = s.stage.sys.receive_program(&new).unwrap();
    assert!(s.stage.sys.keep_parcel(true));
    runs(&mut s, id, false);
    allow(&mut s, &[Permission::Wake]);
    let later = TODAY * DAY + 20 * 3600;
    asks(&mut s, |v| {
        v.wake(later).unwrap();
        v.alarm(later, "High water").unwrap();
    });
    ends(&mut s);
    assert!(s.stage.sys.next_alarm().is_some());
    // From a file nothing proves the author: nothing of the old one goes on.
    s.stage.sys.receive_program(&Arrival { source: "// Newer\n", ..new }).unwrap();
    assert!(s.stage.sys.parcel().unwrap().former.is_some_and(|f| f.id == id && !f.proven));
    assert!(s.stage.sys.keep_parcel(true));
    assert_eq!(s.stage.sys.next_alarm(), None);
    assert_eq!(s.stage.sys.access(id, 0).unwrap().allowed, None);
    s.forward(24 * 60);
    s.wait(500);
    assert!(!s.stage.sys.is_waking() && s.stage.shell.screen() != Id::Alarm);
}

/// What is removed does not ring, not even what was only put off.
#[test]
fn a_removed_app_is_silent() {
    let mut s = boot(&Disk::new());
    s.stage.sys.set_wake(0, &Wake::default());
    let id = s.stage.sys.receive_program(&TIDES).unwrap();
    assert!(s.stage.sys.keep_parcel(true));
    runs(&mut s, id, false);
    let soon = TODAY * DAY + (10 * 60 + 43) * 60;
    asks(&mut s, |v| v.alarm(soon, "High water").unwrap());
    ends(&mut s);
    s.stage.sys.close_program();
    s.forward(2);
    assert_eq!(s.stage.shell.screen(), Id::Alarm);
    s.wait(1500);
    s.stage.keys(&[Key::Char('x')]);
    assert!(s.stage.sys.next_alarm().is_some(), "put off");
    s.stage.sys.trash_program(id);
    assert_eq!(s.stage.sys.next_alarm(), None);
    s.forward(20);
    assert_ne!(s.stage.shell.screen(), Id::Alarm);
}

#[test]
fn the_list_says_whose_a_program_is() {
    let mut s = boot(&Disk::new());
    let id = s.stage.sys.receive_program(&TIDES).unwrap();
    s.stage.sys.keep_parcel(true);
    let look = |s: &mut Sim<Real>, id, arg| {
        s.stage.open(id, arg);
        *s.stage.frame()
    };
    let (list, editor) = (look(&mut s, Id::Projects, 0), look(&mut s, Id::Code, id));
    s.stage.sys.adopt_program(id);
    assert_ne!(look(&mut s, Id::Projects, 0), list);
    assert_ne!(look(&mut s, Id::Code, id), editor);
}

#[test]
fn an_app_reads_and_changes_the_organiser() {
    let mut s = boot(&Disk::new());
    let id = s.stage.sys.create_program("App", "").unwrap();
    runs(&mut s, id, false);
    let nine = TODAY * DAY + 9 * 3600;
    asks(&mut s, |v| {
        let event = v
            .add(&Entry::Event { id: 0, title: "Dentist", start: nine, end: nine + 1800, place: "Hill St", note: "" })
            .unwrap();
        let person = |id, name, phone| Entry::Contact { id, name, phone, email: "", mesh: "", note: "n" };
        let ada = v.add(&person(0, "Ada King Lovelace", "555 0100")).unwrap();
        let task = |id, title, done| Entry::Task { id, title, done, due: Some(TODAY + 1), priority: 2, note: "" };
        let milk = v.add(&task(0, "Buy milk", false)).unwrap();
        let note = v.add(&Entry::Note { id: 0, title: "Ideas", text: "A box for tea." }).unwrap();

        let one = |v: &dyn Services, kind, id, f: &mut dyn FnMut(&Entry<'_>)| {
            v.records(kind, Pick::Id(id), false, 0, &mut |r| {
                f(r);
                true
            });
        };
        let mut n = 0;
        one(v, Sort::Event, event, &mut |r| {
            let want =
                Entry::Event { id: event, title: "Dentist", start: nine, end: nine + 1800, place: "Hill St", note: "" };
            assert_eq!(*r, want);
            n += 1;
        });
        one(v, Sort::Contact, ada, &mut |r| {
            assert_eq!(*r, person(ada, "Ada King Lovelace", "555 0100"));
            n += 1;
        });
        one(v, Sort::Task, milk, &mut |r| {
            assert_eq!(*r, task(milk, "Buy milk", false));
            n += 1;
        });
        one(v, Sort::Note, note, &mut |r| {
            assert_eq!(*r, Entry::Note { id: note, title: "Ideas", text: "A box for tea." });
            n += 1;
        });
        // One of another kind is none.
        one(v, Sort::Note, milk, &mut |_| panic!());
        assert_eq!(n, 4);

        v.change(&task(milk, "Buy milk", true)).unwrap();
        v.change(&person(ada, "Ada King Lovelace", "555 0101")).unwrap();
        v.change(&Entry::Note { id: note, title: "Ideas", text: "Two boxes." }).unwrap();
        let moved =
            Entry::Event { id: event, title: "Dentist", start: nine + DAY, end: nine + DAY + 900, place: "", note: "" };
        v.change(&moved).unwrap();
        one(v, Sort::Event, event, &mut |r| assert_eq!(*r, moved));
        assert_eq!(titles(v, Sort::Event, Pick::Day(TODAY + 1), false), ["Dentist"]);
        assert!(titles(v, Sort::Event, Pick::Day(TODAY), false).is_empty());
        assert_eq!(titles(v, Sort::Contact, Pick::Find("love 0100"), false), [""; 0]);
        assert_eq!(titles(v, Sort::Contact, Pick::Find("love ada"), false), ["Ada King Lovelace"]);
        // Mistakes get a sentence.
        assert!(v.change(&task(milk + 99, "?", false)).is_err());
        assert!(v.add(&Entry::Event { id: 0, title: "?", start: 0, end: 0, place: "", note: "" }).is_err());
        v.remove(Sort::Task, milk).unwrap();
        assert!(v.remove(Sort::Task, milk).is_err() && v.remove(Sort::Task, note).is_err());
    });
    let sys = &mut s.stage.sys;
    assert_eq!((sys.tasks(), sys.contacts(), sys.notes()), (0, 1, 1));
    let n = sys.note(0).unwrap();
    assert_eq!(sys.note_text(n.id).unwrap().text(), "Ideas\nTwo boxes.");
    let who = sys.contact_row(0).unwrap();
    assert_eq!((&*who.name, &*who.reach), ("Lovelace, Ada King", "555 0101"));
}

#[test]
fn what_an_app_does_not_know_stays() {
    let mut s = boot(&Disk::new());
    let id = s.stage.sys.create_program("App", "").unwrap();
    let sys = &mut s.stage.sys;
    // Every week, with an alarm.
    let e = sys.add(Record::Event, Moment { day: TODAY as i32, minute: 540 });
    let t = sys.times(e).unwrap();
    let t = Times { repeat: Repeat::Weekly, alarms: [10].into_iter().collect(), ..t };
    sys.set_times(e, t);
    let long = note(sys, "\n## Plan\n\nFirst line\nSecond");
    runs(&mut s, id, false);
    let id = i64::from(e);
    let at = (TODAY + 7) * DAY + 540 * 60;
    asks(&mut s, |v| {
        // As `calendar::day` gives it, a week later: only the title is new.
        let mut n = 0;
        v.records(Sort::Event, Pick::Day(TODAY + 7), false, 0, &mut |r| {
            assert!(matches!(*r, Entry::Event { start, .. } if start == at), "{r:?}");
            n += 1;
            true
        });
        assert_eq!(n, 1);
        v.change(&Entry::Event { id, title: "Choir", start: at, end: at + 3600, place: "", note: "" }).unwrap();
        v.records(Sort::Note, Pick::Id(long.into()), false, 0, &mut |r| {
            assert_eq!(*r, Entry::Note { id: long.into(), title: "Plan", text: "\nFirst line\nSecond" });
            true
        });
        v.change(&Entry::Note { id: long.into(), title: "Plan", text: "\nOnly line" }).unwrap();
    });
    let now = s.stage.sys.times(e).unwrap();
    assert_eq!((now.day, now.from, now.to, now.repeat), (TODAY as i32, 540, 600, Repeat::Weekly));
    assert_eq!(now.alarms.as_slice(), [10]);
    assert_eq!(s.stage.sys.note_text(long).unwrap().text(), "\n## Plan\n\nOnly line");
    // At another time of the day: the whole series.
    asks(&mut s, |v| {
        v.change(&Entry::Event { id, title: "Choir", start: at + 1800, end: at + 5400, place: "", note: "" }).unwrap();
    });
    let now = s.stage.sys.times(e).unwrap();
    assert_eq!((now.day, now.from, now.to, now.repeat), (TODAY as i32, 570, 630, Repeat::Weekly));
}

#[test]
fn a_long_list_comes_in_parts() {
    let mut s = boot(&Disk::new());
    let id = s.stage.sys.create_program("App", "").unwrap();
    for i in 0..50 {
        note(&mut s.stage.sys, &format!("Note {i}"));
    }
    runs(&mut s, id, false);
    let parts = |v: &dyn Services, pick| {
        let mut all = Vec::new();
        loop {
            let (from, mut n) = (all.len(), 0);
            v.records(Sort::Note, pick, false, from, &mut |r| {
                let Entry::Note { id, .. } = *r else { panic!() };
                n += 1;
                if n <= 7 {
                    all.push(id);
                }
                n <= 7
            });
            if n <= 7 {
                break;
            }
        }
        all.sort_unstable();
        all.dedup();
        all.len()
    };
    asks(&mut s, |v| {
        assert_eq!(parts(v, Pick::All), 50);
        assert_eq!(parts(v, Pick::Find("note 1")), 11);
    });
}

#[test]
fn private_records_are_for_ones_own_apps_only() {
    let mut s = boot(&Disk::new());
    let sys = &mut s.stage.sys;
    let own = sys.create_program("Own", "").unwrap();
    let foreign = sys.receive_program(&TIDES).unwrap();
    sys.keep_parcel(true);
    note(sys, "Open");
    let hidden = note(sys, "Hidden");
    sys.set_code("", LockStyle::Pin, "2468", false);
    s.wait(300);
    assert!(s.stage.sys.set_private(Record::Note, hidden, true));
    let hidden = i64::from(hidden);
    let change = Entry::Note { id: hidden, title: "Mine", text: "" };

    runs(&mut s, own, false);
    allow(&mut s, &[Permission::NotesRead]);
    asks(&mut s, |v| {
        // Even if somebody asked for them by mistake.
        assert_eq!(titles(v, Sort::Note, Pick::All, true), ["Open"]);
        assert!(v.change(&change).is_err() && v.remove(Sort::Note, hidden).is_err());
        v.allow(Permission::Private, "", true);
        assert_eq!(titles(v, Sort::Note, Pick::All, false), ["Open"]);
        assert_eq!(titles(v, Sort::Note, Pick::All, true).len(), 2);
        v.change(&change).unwrap();
    });
    // Locked, they are gone for it too.
    s.stage.sys.close(Lock::Notes);
    asks(&mut s, |v| {
        assert_eq!(titles(v, Sort::Note, Pick::All, true), ["Open"]);
        assert!(v.change(&change).is_err() && v.remove(Sort::Note, hidden).is_err());
    });
    ends(&mut s);
    s.stage.sys.try_code(Lock::Notes, "2468");
    s.wait(300);
    assert!(s.stage.sys.is_open(Lock::Notes));

    runs(&mut s, foreign, false);
    asks(&mut s, |v| {
        v.allow(Permission::Private, "", true);
        assert_eq!(v.allowed(Permission::Private, ""), Some(false));
        assert_eq!(titles(v, Sort::Note, Pick::All, true), ["Open"]);
        assert!(v.remove(Sort::Note, hidden).is_err());
    });
}

#[test]
fn everything_is_shut_while_a_stranger_runs() {
    let mut s = boot(&Disk::new());
    let sys = &mut s.stage.sys;
    let id = sys.receive_program(&TIDES).unwrap();
    sys.keep_parcel(true);
    sys.set_code("", LockStyle::Pin, "2468", false);
    s.wait(300);
    assert!(s.stage.sys.is_open(Lock::Vault) && s.stage.sys.is_open(Lock::Notes));
    // Something on the clipboard.
    s.stage.open(Id::Find, 0);
    s.stage.type_text("Quokka");
    s.stage.keys(&[Key::Command('A'), Key::Command('C')]);

    s.stage.open(Id::RuneApp, id);
    s.wait(300);
    assert_eq!(s.stage.sys.progress(), (id, RunState::Open));
    let sys = &mut s.stage.sys;
    assert!(sys.stranger_runs() && !sys.is_open(Lock::Vault) && !sys.is_open(Lock::Notes));
    asks(&mut s, |v| v.clip(&mut |t| panic!("{t}")));
    // A code is not even looked at.
    s.stage.sys.try_code(Lock::Vault, "2468");
    s.wait(300);
    assert!(!s.stage.sys.is_open(Lock::Vault));
    // Nor is another one set.
    s.stage.sys.set_code("2468", LockStyle::Pin, "1111", true);
    assert!(!s.stage.sys.code_waits());
    s.stage.sys.make_recovery("2468");
    assert!(!s.stage.sys.code_waits());
    s.stage.sys.recover("ABCD-EFGH-IJKL-MNOP-QRST-UVWX-YZ23", LockStyle::Pin, "1111");
    assert!(!s.stage.sys.code_waits());
    asks(&mut s, |v| v.set_clip("left behind"));

    // The PIN is asked for once the program is gone, not before.
    s.stage.keys(&[Key::Home]);
    s.stage.shell.go(&mut s.stage.sys, Id::Pin, 1, s.stage.now);
    assert!(s.stage.sys.stranger_runs());
    s.stage.type_text("2468");
    s.stage.keys(&[Key::Enter]);
    s.wait(1000);
    let sys = &mut s.stage.sys;
    assert!(!sys.stranger_runs() && !sys.is_open(Lock::Vault));
    assert_eq!(s.stage.shell.screen(), Id::Pin);
    s.stage.type_text("2468");
    s.stage.keys(&[Key::Enter]);
    s.wait(300);
    assert!(s.stage.sys.is_open(Lock::Vault));

    // Neither the owner's copy nor the program's is there any more.
    s.stage.open(Id::Find, 0);
    s.stage.keys(&[Key::Command('V')]);
    s.stage.type_text("x");
    let own = s.stage.sys.create_program("Own", "").unwrap();
    runs(&mut s, own, false);
    asks(&mut s, |v| v.clip(&mut |t| panic!("{t}")));
}

#[test]
fn one_s_own_app_and_the_screens_share_the_clipboard() {
    let mut s = boot(&Disk::new());
    let id = s.stage.sys.create_program("Own", "").unwrap();
    s.stage.open(Id::Find, 0);
    s.stage.type_text("Quokka");
    s.stage.keys(&[Key::Command('A'), Key::Command('C')]);
    s.stage.open(Id::RuneApp, id);
    s.wait(300);
    asks(&mut s, |v| {
        let mut n = 0;
        v.clip(&mut |t| {
            assert_eq!(t, "Quokka");
            n += 1;
        });
        assert_eq!(n, 1);
        v.set_clip("from the app");
    });
    let e = s.stage.sys.add_note();
    s.stage.open(Id::NoteEdit, e);
    s.stage.keys(&[Key::Command('V')]);
    assert_eq!(s.stage.sys.note_text(e).unwrap().text(), "from the app");
}

/// Without an image an app ends at once, with the reason, and the next start
/// after the burial is a new try.
#[test]
fn an_app_without_rune_ends_with_the_reason() {
    let mut s = boot(&Disk::new());
    let id = s.stage.sys.create_program("Tea", "pub fn view(s) {}\n").unwrap();
    s.stage.sys.refuse_rune("Rune is not installed");
    assert!(!s.stage.sys.rune_is_dead(), "nothing waits to be started");
    for _ in 0..2 {
        assert!(s.stage.sys.run_program(id, true));
        s.stage.sys.refuse_rune("Rune is not installed");
        assert_eq!(s.stage.sys.progress(), (id, RunState::Failed));
        assert!(s.stage.sys.rune_is_dead());
        assert_eq!(&*s.stage.sys.report().unwrap().failure.unwrap().text, "Rune is not installed");
        s.stage.sys.bury_rune();
        assert!(!s.stage.sys.rune_is_dead());
    }
}

/// What a program sets for seven in the evening rings at seven, wherever the
/// owner is by then.
#[test]
fn an_alarm_of_a_program_keeps_its_time_of_day() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let id = s.stage.sys.create_program("Tea", "pub fn view(s) {}\n").unwrap();
    let zone = |name| hand_apps::zones::by_name(name).unwrap();
    s.stage.sys.set_pref(Pref::Zone, zone("Europe/London"));
    s.wait(1000);
    runs(&mut s, id, true);
    let evening = TODAY * DAY + 19 * 3600;
    asks(&mut s, |v| v.alarm(evening, "Tea").unwrap());
    assert_eq!(s.stage.sys.next_alarm(), Some(evening));
    s.stage.sys.set_pref(Pref::Zone, zone("Europe/Oslo"));
    s.wait(1000);
    assert_eq!(s.stage.sys.next_alarm(), Some(evening - 3600));
}

/// What was changed and changed back is the text that ran.
#[test]
fn a_change_that_is_undone_still_runs() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let id = s.stage.sys.create_program("App", "// one\n").unwrap();
    s.stage.sys.edit_program(id);
    runs(&mut s, id, true);
    ends(&mut s);
    let standing = |s: &Sim<Real>| s.stage.sys.program_by(id).unwrap().standing;
    for _ in 0..2 {
        types(&mut s, id, "// two\n");
        s.wait(1500);
        assert_eq!(standing(&s), Standing::Changed);
        s.stage.sys.workshop(&mut |w| {
            let end = w.ed.text().len();
            w.ed.go_to(end - 7, false);
            w.ed.go_to(end, true);
            w.ed.insert("").unwrap();
        });
        assert_eq!(text(&mut s, id), "// one\n");
        s.wait(1500);
        assert_eq!(standing(&s), Standing::Runs);
    }
    s.switch_off().unwrap();
    drop(s);
    assert_eq!(standing(&boot(&disk)), Standing::Runs);
}

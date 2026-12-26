//! What the owner deletes for good is not in the flash any more.

use hand_apps::services::*;
use hand_sim::flash::Flash;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::{script, village};

fn boot(disk: &Disk) -> Sim<Real> {
    let mut s = Sim::new(start(disk.clone(), vec![village::build()]).unwrap());
    s.started();
    s
}

fn play(s: &mut Sim<Real>, script: &str) {
    script::run(s, script, 1).unwrap();
}

fn copies(flash: &Flash, text: &str) -> usize {
    flash.bytes().windows(text.len()).filter(|w| *w == text.as_bytes()).count()
}

const TEXT: &str = "Throw me away";
const EMPTY: &str = "open trash; wait 100; tap 205 303; key right; key enter";

/// A note with several versions, in the trash. The search for old copies
/// after the start has gone on for `rest` before, and stands anywhere.
fn thrown_away(disk: &Disk, rest: u64) -> Sim<Real> {
    let mut s = boot(disk);
    s.wait(rest);
    play(&mut s, &format!("open notes; tap 30 303; type {TEXT}; wait 1500"));
    for more in [" now", " or later", " but soon"] {
        play(&mut s, &format!("type {more}; wait 1500"));
    }
    let id = s.stage.sys.note(0).unwrap().id;
    play(&mut s, "key home");
    s.stage.sys.trash_note(id);
    assert!(copies(&disk.store, TEXT) > 3);
    s
}

#[test]
fn an_emptied_trash_leaves_no_text() {
    for rest in [0, 4000, 7000, 9000, 30_000] {
        let disk = Disk::new();
        let mut s = thrown_away(&disk, rest);
        play(&mut s, EMPTY);
        s.wait(3000);
        assert_eq!((copies(&disk.store, TEXT), s.stage.sys.thrown()), (0, 0), "after {rest} ms");
    }
}

#[test]
fn deleted_and_too_old_leaves_no_text() {
    let disk = Disk::new();
    let mut s = thrown_away(&disk, 7000);
    let t = s.stage.sys.thrown_at(0).unwrap();
    s.stage.sys.drop_thrown(t.what, t.id);
    s.wait(3000);
    assert_eq!(copies(&disk.store, TEXT), 0);

    let disk = Disk::new();
    let mut s = thrown_away(&disk, 7000);
    s.forward(29 * 1440);
    s.wait(8000);
    assert_eq!(s.stage.sys.thrown(), 1);
    s.forward(2 * 1440);
    s.wait(8000);
    assert_eq!((copies(&disk.store, TEXT), s.stage.sys.thrown()), (0, 0));
}

/// The power goes at any moment after "Empty". Nobody has to say it again.
#[test]
fn emptying_survives_a_power_cut() {
    let mut early = 0;
    for steps in (0..40).chain((40..200).step_by(17)) {
        let disk = Disk::new();
        let mut s = thrown_away(&disk, 100);
        disk.store.cut_after(Some(steps));
        s.stage.sys.empty_trash();
        s.wait(2000);
        drop(s);
        disk.store.cut_after(None);
        let mut s = boot(&disk);
        if s.stage.sys.thrown() > 0 {
            // It was never written down.
            early += 1;
            continue;
        }
        s.wait(8000);
        assert_eq!((copies(&disk.store, TEXT), s.stage.sys.notes()), (0, 0), "after {steps} steps");
    }
    assert!((1..10).contains(&early), "{early}");
}

#[test]
fn a_program_comes_back_from_the_trash_or_goes_with_all_it_has() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let sys = &mut s.stage.sys;
    let ids =
        [0, 1].map(|i| sys.create_program(["Tea", "Egg"][i], "// Boil water first\npub fn view(s) {}\n").unwrap());
    sys.set_in_launcher(ids[0], true);
    ids.iter().for_each(|id| sys.trash_program(*id));
    drop(s);

    let mut s = boot(&disk);
    let of = |s: &Sim<Real>| {
        let t = (0..).map_while(|i| s.stage.sys.thrown_at(i));
        t.map(|t| (t.what, t.title.as_str().to_string(), t.id)).collect::<Vec<_>>()
    };
    let mut all = of(&s);
    all.sort_by_key(|t| t.2);
    assert_eq!(all, [(Waste::Program, "Tea".into(), ids[0]), (Waste::Program, "Egg".into(), ids[1])]);
    assert!(s.stage.sys.bring_back(Waste::Program, ids[0]));
    let p = s.stage.sys.program_by(ids[0]).unwrap();
    assert_eq!((&*p.name, p.in_launcher, p.lines, s.stage.sys.programs()), ("Tea", true, 2, 1));
    assert_eq!((of(&s).len(), copies(&disk.store, "Boil water first")), (1, 2));
    play(&mut s, EMPTY);
    s.wait(3000);
    assert_eq!((of(&s).len(), s.stage.sys.programs(), copies(&disk.store, "Boil water first")), (0, 1, 1));

    // With too many of them it stays where it is.
    s.stage.sys.trash_program(ids[0]);
    while s.stage.sys.create_program("One more", "").is_some() {}
    assert!(!s.stage.sys.bring_back(Waste::Program, ids[0]));
    assert_eq!(of(&s).len(), 1);
}

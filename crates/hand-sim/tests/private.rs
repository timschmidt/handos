//! Private events, contacts and tasks, as their owner makes them: what is seen
//! while the device is open, and that nothing of it is while it is locked.

use hand_apps::Id;
use hand_apps::services::*;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::script;
use hand_ui::{Key, Switch};

/// Thursday 24 December 2026, the day that the simulator starts on.
const TODAY: i32 = 20_811;

fn boot(disk: &Disk) -> Sim<Real> {
    let mut s = Sim::new(start(disk.clone(), Vec::new()).unwrap());
    s.started();
    s
}

fn play(s: &mut Sim<Real>, script: &str) {
    script::run(s, script, 1).unwrap();
}

const KINDS: [(Record, Id, Id, &str); 3] = [
    (Record::Event, Id::Calendar, Id::EventEdit, "calendar"),
    (Record::Contact, Id::Contacts, Id::ContactCard, "contacts"),
    (Record::Task, Id::Tasks, Id::TaskEdit, "tasks"),
];

/// One of each, named Quokka0 and so on, and its id.
fn fill(s: &mut Sim<Real>) -> [u32; 3] {
    for (i, (.., app)) in KINDS.into_iter().enumerate() {
        play(s, &format!("open {app}; tap 30 303; type Quokka{i}; wait 1500; key home"));
    }
    let sys = &s.stage.sys;
    [sys.event(TODAY, 0).unwrap().id, sys.contact_row(0).unwrap().id, sys.task_row(0).unwrap().id]
}

fn lock_up(s: &mut Sim<Real>) {
    s.stage.switch(Switch::Side);
    s.stage.settle();
}

fn unlock(s: &mut Sim<Real>) {
    play(s, "press space; type 2468; key enter; wait 300");
}

fn found(s: &mut Sim<Real>) -> usize {
    // It goes on looking while nothing else happens.
    s.stage.sys.find("quokka", &mut |_| {});
    s.wait(300);
    let mut n = 0;
    s.stage.sys.find("quokka", &mut |_| n += 1);
    n
}

/// Nothing says the name or the day of any of them.
fn nothing_shows(s: &mut Sim<Real>, ids: [u32; 3]) {
    s.wait(300);
    let sys = &mut s.stage.sys;
    assert!(sys.event(TODAY, 0).is_none() && sys.next_busy(TODAY).is_none() && sys.last_busy(TODAY + 9).is_none());
    assert_eq!((sys.parts(TODAY), sys.times(ids[0])), (0, None));
    let (c, t) = (sys.contact_row(0).unwrap(), sys.task_row(0).unwrap());
    assert_eq!(c, ContactRow { id: ids[1], private: true, ..ContactRow::default() });
    assert_eq!(t, Task { id: ids[2], private: true, ..Task::default() });
    assert!(sys.contact(ids[1]).is_none() && sys.task(ids[2]).is_none());
    for (f, id) in [(Field::EventTitle, ids[0]), (Field::Given, ids[1]), (Field::TaskTitle, ids[2])] {
        assert!(sys.text(f, id).is_none());
    }
    assert_eq!(found(s), 0);
}

#[test]
fn private_ones_are_shut_with_the_device_and_open_with_the_pin() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let ids = fill(&mut s);
    s.stage.sys.set_code("", LockStyle::Pin, "2468", false);
    s.wait(300);
    assert_eq!(found(&mut s), 3);
    for ((kind, _, page, _), id) in KINDS.into_iter().zip(ids) {
        s.stage.open(page, id);
        s.stage.keys(&[Key::Command('P')]);
        assert_eq!(s.stage.sys.is_private(kind, id), Some(true), "{kind:?}");
        assert!(s.stage.says("Private from now on"), "{kind:?}");
        // The same page still shows it, and says what it is.
        assert_eq!(s.stage.shell.screen(), page);
        s.wait(4000);
        assert!(s.stage.says("· Private"), "{kind:?}");
    }
    s.stage.open(Id::Launcher, 0);
    assert!(s.stage.sys.event(TODAY, 0).is_some_and(|e| e.private && e.title == "Quokka0"));
    assert_eq!(found(&mut s), 3);
    lock_up(&mut s);
    nothing_shows(&mut s, ids);
    drop(s);
    // Nor after a restart, when nobody has typed the PIN yet.
    let mut s = boot(&disk);
    nothing_shows(&mut s, ids);
    unlock(&mut s);
    assert_eq!(found(&mut s), 3);
    // And back: what is public again is read by all.
    for ((kind, _, page, _), id) in KINDS.into_iter().zip(ids) {
        s.stage.open(page, id);
        s.stage.keys(&[Key::Command('P')]);
        assert_eq!(s.stage.sys.is_private(kind, id), Some(false), "{kind:?}");
    }
    lock_up(&mut s);
    assert_eq!(found(&mut s), 3);
}

/// While the device is open and the private ones are not, as after some time
/// without a touch: each list leads to the PIN, by a key and by a finger.
#[test]
fn each_list_leads_to_the_pin() {
    let mut s = boot(&Disk::new());
    let ids = fill(&mut s);
    s.stage.sys.set_code("", LockStyle::Pin, "2468", false);
    s.wait(300);
    for ((kind, ..), id) in KINDS.into_iter().zip(ids) {
        assert!(s.stage.sys.set_private(kind, id, true));
    }
    for (kind, list, page, _) in KINDS {
        let which = KINDS.iter().position(|k| k.0 == kind).unwrap();
        let (id, name) = (ids[which], format!("Quokka{which}"));
        s.stage.sys.close(Lock::Notes);
        s.stage.open(list, 0);
        assert!(!s.stage.says(&name), "{kind:?}");
        if kind != Record::Event {
            assert!(s.stage.says("Unlock to read"), "{kind:?}");
            s.stage.keys(&[Key::Enter]);
            assert_eq!(s.stage.shell.screen(), Id::Pin, "{kind:?}");
            s.stage.keys(&[Key::Leave]);
            s.stage.tap(120, 34);
            assert_eq!(s.stage.shell.screen(), Id::Pin, "{kind:?}");
            s.stage.keys(&[Key::Leave]);
        }
        s.stage.keys(&[Key::Command('P')]);
        assert_eq!(s.stage.shell.screen(), Id::Pin, "{kind:?}");
        play(&mut s, "type 2468; key enter; wait 300");
        assert_eq!(s.stage.shell.screen(), list, "{kind:?}");
        assert!(s.stage.says(&name), "{kind:?}");
        // The page that was open when they were locked says so, and keeps its
        // place.
        s.stage.open(page, id);
        s.stage.sys.close(Lock::Notes);
        s.stage.settle();
        assert!(!s.stage.says(&name) && s.stage.says("Unlock to read"), "{kind:?}");
        for letter in ['P', 'T', 'K'] {
            s.stage.keys(&[Key::Command(letter)]);
            assert_eq!(s.stage.shell.screen(), Id::Pin, "{kind:?} {letter}");
            s.stage.keys(&[Key::Leave]);
            assert_eq!(s.stage.shell.screen(), page, "{kind:?} {letter}");
        }
        s.stage.keys(&[Key::Enter]);
        play(&mut s, "type 2468; key enter; wait 300");
        assert_eq!(s.stage.shell.screen(), page, "{kind:?}");
        assert!(s.stage.says(&name), "{kind:?}");
    }
    // Done ones are hidden: then a private one is not in the list, but the menu
    // still leads to it.
    s.stage.sys.close(Lock::Notes);
    s.stage.sys.show_done(false);
    assert_eq!(s.stage.sys.tasks(), 0);
    assert!(s.stage.sys.hides(Record::Task) && !s.stage.sys.hides(Record::Contact));
    s.stage.open(Id::Tasks, 0);
    s.stage.keys(&[Key::Command('P')]);
    assert_eq!(s.stage.shell.screen(), Id::Pin);
}

/// A locked task cannot be ticked, and nothing says that it was.
#[test]
fn a_locked_task_is_not_ticked() {
    let mut s = boot(&Disk::new());
    let [.., task] = fill(&mut s);
    s.stage.sys.set_code("", LockStyle::Pin, "2468", false);
    s.wait(300);
    assert!(s.stage.sys.set_private(Record::Task, task, true));
    s.stage.sys.close(Lock::Notes);
    s.stage.open(Id::Tasks, 0);
    s.stage.keys(&[Key::Char(' ')]);
    assert_eq!(s.stage.shell.screen(), Id::Pin);
    play(&mut s, "type 2468; key enter; wait 300");
    assert!(!s.stage.sys.task(task).unwrap().done);
    s.stage.keys(&[Key::Char(' ')]);
    assert!(s.stage.sys.task(task).unwrap().done);
}

/// It rings in time, but the lock screen does not say what for.
#[test]
fn a_private_alarm_says_no_more_than_that() {
    for (kind, which) in [(Record::Event, 0), (Record::Task, 2)] {
        let mut s = boot(&Disk::new());
        let (id, name) = (fill(&mut s)[which], format!("Quokka{which}"));
        s.stage.sys.set_code("", LockStyle::Pin, "2468", false);
        s.wait(300);
        // It is 10:41.
        if kind == Record::Event {
            let t = s.stage.sys.times(id).unwrap();
            s.stage.sys.set_times(id, Times { alarms: [10].into_iter().collect(), ..t });
        } else {
            let t = s.stage.sys.task(id).unwrap();
            s.stage.sys.set_task(id, &Task { due: Some(TODAY), remind: Some(650), ..t });
        }
        assert!(s.stage.sys.set_private(kind, id, true));
        lock_up(&mut s);
        s.forward(8);
        assert_eq!(s.stage.shell.screen(), Id::Lock);
        s.forward(1);
        assert_eq!(s.stage.shell.screen(), Id::Alarm, "{kind:?}");
        assert!(s.stage.says("Private") && !s.stage.says(&name), "{kind:?}");
    }
}

/// The trash keeps them as shut as the lists do, and they come back private.
#[test]
fn in_the_trash_they_stay_private() {
    let mut s = boot(&Disk::new());
    let ids = fill(&mut s);
    s.stage.sys.set_code("", LockStyle::Pin, "2468", false);
    s.wait(300);
    for ((kind, _, page, _), id) in KINDS.into_iter().zip(ids) {
        assert!(s.stage.sys.set_private(kind, id, true));
        s.stage.open(page, id);
        s.stage.keys(&[Key::Command('T'), Key::Right, Key::Enter]);
        assert_eq!(s.stage.sys.is_private(kind, id), None, "{kind:?}");
    }
    assert!((0..3).all(|i| s.stage.sys.thrown_at(i).is_some_and(|t| t.private && t.title.starts_with("Quokka"))));
    lock_up(&mut s);
    assert!((0..3).all(|i| s.stage.sys.thrown_at(i).is_some_and(|t| t.private && t.title.is_empty())));
    unlock(&mut s);
    s.stage.sys.close(Lock::Notes);
    for left in [2, 1, 0] {
        s.stage.open(Id::Trash, 0);
        s.stage.tap(30, 303);
        // An event may belong to a series, which has to be read first.
        if s.stage.shell.screen() == Id::Pin {
            play(&mut s, "type 2468; key enter; wait 300");
            s.stage.sys.close(Lock::Notes);
        }
        assert_eq!(s.stage.sys.thrown(), left);
    }
    nothing_shows(&mut s, ids);
}

/// The switcher names the open page of each app, but never that of a private
/// one, and leads back to it through the PIN.
#[test]
fn the_switcher_does_not_name_them() {
    for (which, (kind, _, page, _)) in KINDS.into_iter().enumerate() {
        let mut s = boot(&Disk::new());
        let (id, name) = (fill(&mut s)[which], format!("Quokka{which}"));
        s.stage.sys.set_code("", LockStyle::Pin, "2468", false);
        s.wait(300);
        s.stage.open(page, id);
        // Home would show the next event itself.
        s.stage.open(Id::Calculator, 0);
        s.stage.shell.go(&mut s.stage.sys, Id::Switcher, 0, s.stage.now);
        assert!(s.stage.says(&name), "{kind:?}: a public one has its name");
        s.stage.keys(&[Key::Leave]);
        assert!(s.stage.sys.set_private(kind, id, true));
        for locks in [false, true] {
            if locks {
                lock_up(&mut s);
                unlock(&mut s);
            } else {
                s.stage.open(page, id);
            }
            s.stage.open(Id::Calculator, 0);
            s.stage.shell.go(&mut s.stage.sys, Id::Switcher, 0, s.stage.now);
            assert!(!s.stage.says(&name), "{kind:?} {locks}");
            s.stage.keys(&[Key::Leave]);
        }
    }
}

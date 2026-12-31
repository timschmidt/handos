//! Calls, and the SIM card's PIN, on the 4G model.

use hand_apps::scenes::Stage;
use hand_apps::services::*;
use hand_apps::{Id, Notice};
use hand_ui::Key;

fn stage() -> Stage {
    let mut s = Stage::new();
    s.sys.modem = true;
    s
}

fn ring(s: &mut Stage) {
    s.sys.comms.ring();
    s.shell.notify(&mut s.sys, Notice::Call, s.now);
    s.settle();
}

/// The device is closed, and nothing is seen but the lock and the call.
fn is_closed(s: &Stage) -> bool {
    !s.sys.is_open(Lock::Device) && matches!(s.shell.screen(), Id::InCall | Id::Lock) && s.shell.sheet().is_none()
}

#[test]
fn a_call_is_taken_from_the_lock_and_shows_nothing_else() {
    let mut s = stage();
    s.open(Id::Notes, 0);
    s.keys(&[Key::Lock]);
    ring(&mut s);
    assert_eq!(s.shell.screen(), Id::InCall);
    // A finger that was on its way does not answer.
    s.sys.comms.call = s.sys.comms.call.map(|c| Call { seconds: None, ..c });
    s.now += 1200;
    let elsewhere =
        [Key::QuickPanel, Key::Home, Key::Symbols, Key::Menu, Key::Escape, Key::Char('n'), Key::Command('F')];
    for k in elsewhere {
        s.keys(&[k]);
        assert!(is_closed(&s), "{k:?}: {:?}", (s.shell.screen(), s.shell.sheet()));
        assert!(s.sys.call().is_some_and(|c| c.seconds.is_none()), "{k:?} neither takes nor ends it");
        if s.shell.screen() == Id::Lock {
            s.tap(60, 160);
        }
    }
    s.tap(178, 256);
    assert_eq!(s.sys.call().and_then(|c| c.seconds), Some(0));
    // Where Note and Home are on an open device.
    for x in [20, 70, 120, 220] {
        s.tap(x, 304);
        assert!(is_closed(&s), "{x}");
    }
    for k in elsewhere {
        s.keys(&[k]);
        assert!(is_closed(&s), "{k:?}");
    }
    // The side key leaves the page and not the call, and the lock leads back to it.
    s.keys(&[Key::Lock]);
    assert_eq!((s.shell.screen(), s.sys.call().is_some()), (Id::Lock, true));
    s.tap(60, 160);
    assert_eq!(s.shell.screen(), Id::InCall);
    s.tap(120, 264);
    assert_eq!((s.shell.screen(), s.sys.call()), (Id::Lock, None));
    assert!(!s.sys.is_open(Lock::Device));
}

#[test]
fn a_call_that_ends_by_itself_leaves_the_lock() {
    let mut s = stage();
    s.open(Id::Notes, 0);
    s.keys(&[Key::Lock]);
    ring(&mut s);
    (s.sys.comms.call, s.sys.comms.missed) = (None, 1);
    s.shell.notify(&mut s.sys, Notice::MissedCall { from: "Priya Devi".into() }, s.now);
    s.settle();
    assert_eq!(s.shell.screen(), Id::Lock);
    assert!(!s.sys.is_open(Lock::Device));
}

#[test]
fn a_call_comes_over_what_the_owner_does_and_gives_it_back() {
    let mut s = stage();
    s.open(Id::NoteEdit, 0);
    ring(&mut s);
    assert_eq!(s.shell.screen(), Id::InCall);
    // Whoever was typing does not answer or decline with it.
    s.type_text("abc");
    s.keys(&[Key::Enter]);
    assert!(s.sys.call().is_some_and(|c| c.seconds.is_none()));
    s.now += 1200;
    s.tap(62, 256);
    assert_eq!((s.sys.call(), s.shell.screen()), (None, Id::NoteEdit));
}

#[test]
fn a_call_goes_on_while_something_else_is_open() {
    let mut s = stage();
    s.sys.comms.talk();
    s.open(Id::Notes, 0);
    s.open(Id::Phone, 0);
    assert_eq!(s.shell.screen(), Id::InCall);
}

#[test]
fn a_wrong_pin_is_tried_once_and_the_tries_are_shown() {
    let mut s = stage();
    s.sys.comms.modem = Modem::Pin(Some(3));
    s.open(Id::Phone, 0);
    // A call says what is missing.
    s.type_text("5550163");
    s.keys(&[Key::Enter]);
    assert_eq!((s.shell.screen(), s.sys.call()), (Id::Phone, None));
    s.tap(36, 303);
    assert_eq!(s.shell.sheet(), Some(Id::SimPin));
    s.type_text("999");
    s.keys(&[Key::Enter]);
    assert_eq!(s.sys.comms.modem, Modem::Pin(Some(3)), "three digits are no PIN");
    s.type_text("9");
    s.keys(&[Key::Enter]);
    assert_eq!((s.sys.comms.modem, s.shell.sheet()), (Modem::Pin(Some(2)), None));
    s.tap(36, 303);
    s.type_text("1234");
    s.keys(&[Key::Enter]);
    assert_eq!(s.sys.comms.modem, Modem::Ready);
}

#[test]
fn cellular_goes_on_only_after_a_question() {
    let mut s = stage();
    s.sys.comms.modem = Modem::Off;
    s.open(Id::Radios, 0);
    s.tap(214, 172);
    assert_eq!(s.sys.comms.modem, Modem::Off);
    // The safe answer has the focus.
    s.keys(&[Key::Enter]);
    assert_eq!(s.sys.comms.modem, Modem::Off);
    s.tap(214, 172);
    s.keys(&[Key::Right, Key::Enter]);
    assert_eq!(s.sys.comms.modem, Modem::Ready);
    s.tap(214, 172);
    assert_eq!(s.sys.comms.modem, Modem::Off, "off needs none");
}

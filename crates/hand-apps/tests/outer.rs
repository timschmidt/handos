//! Keyboards over Bluetooth: the page, pairing, and what their keys do.

use hand_apps::scenes::Stage;
use hand_apps::services::*;
use hand_apps::{Id, Notice};
use hand_hid::Change;
use hand_ui::Key;

const ENTER: u8 = 0x28;
const ESCAPE: u8 = 0x29;
const LEFT_CTRL: u8 = 0xe0;
const LEFT_SHIFT: u8 = 0xe1;
const WINDOWS: u8 = 0xe3;

/// The key of a letter on the American layout.
fn letter(c: char) -> u8 {
    c as u8 - b'a' + 4
}

/// The key of a digit.
fn digit(c: char) -> u8 {
    if c == '0' { 0x27 } else { c as u8 - b'1' + 0x1e }
}

fn key(s: &mut Stage, key: u8, down: bool) {
    s.now += 20;
    s.shell.outer_key(&mut s.sys, Some(Change { key, down }), s.now);
}

fn hit(s: &mut Stage, k: u8) {
    key(s, k, true);
    key(s, k, false);
}

fn come_to(s: &mut Stage, step: KeyboardStep) {
    s.sys.outer.step.as_mut().unwrap().1 = step;
    s.shell.notify(&mut s.sys, Notice::Changed, s.now);
    s.settle();
}

fn with_page() -> Stage {
    let mut s = Stage::new();
    s.sys.bluetooth = true;
    s.open(Id::Bluetooth, 0);
    s
}

/// Up to the sheet, for the first one that was found.
fn calling() -> Stage {
    let mut s = with_page();
    s.tap(60, 304);
    assert_eq!(s.sys.outer.search, Search::Looks);
    s.settle();
    s.tap(80, 70);
    s.settle();
    assert_eq!(s.shell.sheet(), Some(Id::KeyboardPair));
    s
}

#[test]
fn the_number_is_shown_and_then_it_is_paired() {
    let mut s = calling();
    come_to(&mut s, KeyboardStep::Passkey(47_110));
    // Enter is pressed over there. Here it must not do anything.
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.sheet(), Some(Id::KeyboardPair));
    come_to(&mut s, KeyboardStep::Done);
    assert_eq!((s.shell.sheet(), s.shell.screen()), (None, Id::Bluetooth));
    assert_eq!(s.sys.outer.step, None);
}

/// Whoever goes on tapping or pressing Enter must not have agreed.
#[test]
fn a_keyboard_that_cannot_be_checked_is_a_question() {
    let mut s = calling();
    come_to(&mut s, KeyboardStep::Unchecked);
    s.keys(&[Key::Enter]);
    s.tap(195, 222);
    assert!(!s.sys.outer.trusted && s.sys.outer.step.is_some(), "too soon to have read it");
    s.now += 2000;
    s.keys(&[Key::Enter]);
    assert!(!s.sys.outer.trusted, "Cancel has the focus");
    assert_eq!((s.shell.sheet(), s.sys.outer.step), (None, None));

    let mut s = calling();
    come_to(&mut s, KeyboardStep::Unchecked);
    s.now += 2000;
    s.tap(195, 222);
    assert!(s.sys.outer.trusted);
}

#[test]
fn what_went_wrong_is_said_and_forgotten() {
    for why in [KeyboardTrouble::Gone, KeyboardTrouble::TooOld, KeyboardTrouble::Full] {
        let mut s = calling();
        come_to(&mut s, KeyboardStep::Failed(why));
        s.keys(&[Key::Enter]);
        assert_eq!((s.shell.sheet(), s.sys.outer.step), (None, None));
    }
}

#[test]
fn one_is_forgotten_after_a_question() {
    let mut s = with_page();
    s.sys.outer.paired();
    s.settle();
    s.keys(&[Key::Command('T')]);
    assert_eq!(s.sys.keyboards(), 2);
    s.keys(&[Key::Right, Key::Enter]);
    assert_eq!(s.sys.keyboards(), 1);
    assert_eq!(s.sys.keyboard(0).unwrap().id, 2);
}

#[test]
fn what_is_printed_on_the_keys_is_chosen_there() {
    let mut s = with_page();
    s.tap(222, 304);
    s.keys(&[Key::Down, Key::Down, Key::Enter]);
    assert_eq!(s.sys.pref(Pref::KeyLayout), 2);
    // Where an American keyboard has Y, a German one has Z.
    s.open(Id::Find, 0);
    hit(&mut s, letter('y'));
    assert!(s.says("z") && !s.says("y"));
}

/// The code by the outer keyboard, as by the built-in one.
fn code(s: &mut Stage, digits: &str) {
    digits.chars().for_each(|c| hit(s, digit(c)));
    hit(s, ENTER);
    s.settle();
}

/// It may bring the lock page up and answer it, but a wrong code counts as one
/// from the built-in keys.
#[test]
fn the_lock_takes_its_keys_and_counts_its_tries() {
    let mut s = Stage::new();
    s.home();
    s.keys(&[Key::Lock]);
    assert_eq!(s.shell.screen(), Id::Lock);
    // None of these leads past it.
    for k in [ESCAPE, WINDOWS, 0x65, 0x2a] {
        hit(&mut s, k);
        assert!(!s.sys.is_open(Lock::Device) && matches!(s.shell.screen(), Id::Lock | Id::Pin), "{k:#x}");
    }
    let before = s.sys.tries().wrong;
    if s.shell.screen() == Id::Lock {
        hit(&mut s, 0x2c);
    }
    assert_eq!(s.shell.screen(), Id::Pin);
    code(&mut s, "111111");
    assert_eq!(s.sys.tries().wrong, before + 1);
    assert!(!s.sys.is_open(Lock::Device));
}

/// None of its keys can lock the device, switch it off or make it speak.
#[test]
fn it_has_no_keys_that_only_the_device_has() {
    for k in 0..=255 {
        for with in [None, Some(LEFT_CTRL), Some(LEFT_SHIFT), Some(0xe2), Some(0xe6)] {
            let mut s = Stage::new();
            s.open(Id::Settings, 0);
            if let Some(w) = with {
                key(&mut s, w, true);
            }
            key(&mut s, k, true);
            assert!(!matches!(s.shell.screen(), Id::Lock) && s.sys.is_open(Lock::Device), "{k:#x} {with:x?}");
            assert_ne!(s.shell.sheet(), Some(Id::PowerMenu));
            assert!(!s.sys.flag(Flag::Silent));
        }
    }
}

/// A key is down as the connection ends: it neither repeats nor stays down.
#[test]
fn nothing_is_held_when_it_goes() {
    let mut s = Stage::new();
    s.open(Id::Find, 0);
    key(&mut s, letter('x'), true);
    let wait = |s: &mut Stage| {
        for _ in 0..5 {
            s.now += 100;
            s.shell.tick(&mut s.sys, s.now);
        }
        s.settle();
        (1..20).rev().find(|n| s.says(&"x".repeat(*n))).unwrap()
    };
    let many = wait(&mut s);
    assert!(many > 1);
    s.shell.outer_key(&mut s.sys, None, s.now);
    assert_eq!(wait(&mut s), many);
}

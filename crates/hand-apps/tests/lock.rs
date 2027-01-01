//! Nothing leads past the lock but the code.

use hand_apps::scenes::Stage;
use hand_apps::services::*;
use hand_apps::{Id, Notice};
use hand_ui::{Key, Point, Switch};

const PIN: &str = "270924";

/// What an owner can set, but for the alarms: one that rings once is off
/// afterwards.
fn settings(s: &Stage) -> String {
    let flags = [Flag::Aeroplane, Flag::Night, Flag::Silent, Flag::Saver].map(|f| s.sys.flag(f));
    let levels = [Level::ScreenLight, Level::Volume].map(|l| s.sys.level(l));
    let radios = Radio::ALL.map(|r| s.sys.radio(r).on);
    let prefs = Pref::ALL.map(|p| s.sys.pref(p));
    format!("{flags:?} {levels:?} {radios:?} {prefs:?} {} {:?}", s.sys.mesh_name(), s.sys.usb)
}

/// The screen is one that a locked device may show.
fn is_locked(s: &Stage) -> bool {
    let sheet = matches!(s.shell.sheet(), None | Some(Id::PowerMenu));
    sheet && matches!(s.shell.screen(), Id::Lock | Id::Pin | Id::Recover | Id::Alarm)
}

fn message(s: &mut Stage) {
    let n = Notice::Message { from: "Ridge group".into(), text: "at the hut".into(), chat: 0, stranger: false };
    s.shell.notify(&mut s.sys, n, s.now);
    s.settle();
}

/// Nobody touches anything for so long.
fn wait(s: &mut Stage, ms: u64) {
    let end = s.now + ms;
    while s.now < end {
        s.now = s.shell.due().filter(|d| (s.now..end).contains(d)).unwrap_or(end).max(s.now + 1);
        s.shell.tick(&mut s.sys, s.now);
    }
    s.frame();
}

/// The banner of a program waits for somebody, for as long as it takes.
#[test]
fn a_banner_does_not_lead_past_the_lock() {
    for touched in [false, true] {
        let mut s = Stage::new();
        s.open(Id::Notes, 0);
        s.sys.banner = Some((1, "Tea is ready".into()));
        s.settle();
        assert_eq!(s.sys.banner, None, "it is shown");
        wait(&mut s, 6 * 60_000);
        assert_eq!((s.shell.screen(), s.sys.is_open(Lock::Device)), (Id::Lock, false));
        let quiet = *s.frame();
        if touched {
            s.tap(100, 20);
            s.keys(&[Key::Home]);
            assert_eq!(s.shell.screen(), Id::Lock);
        }
        // It says nothing on the lock screen, and comes afterwards.
        let mut other = Stage::new();
        other.open(Id::Notes, 0);
        other.now = s.now;
        other.keys(&[Key::Lock]);
        assert!(quiet == *other.frame(), "the banner is on the lock screen");
        s.keys(&[Key::Char(' ')]);
        s.type_text(PIN);
        s.keys(&[Key::Enter]);
        s.settle();
        assert_eq!(s.shell.screen(), Id::Notes);
        s.tap(100, 20);
        assert_eq!(s.shell.screen(), Id::RuneApp);
    }
}

/// An alarm that nobody hears does not keep the device open, and the lock
/// does not keep anybody from ending the alarm.
#[test]
fn a_device_locks_behind_an_alarm() {
    let mut s = Stage::new();
    s.open(Id::Notes, 0);
    s.shell.notify(&mut s.sys, Notice::Alarm, s.now);
    wait(&mut s, 6 * 60_000);
    assert!(!s.sys.is_open(Lock::Device) && !s.sys.is_open(Lock::Notes));
    assert_eq!(s.shell.screen(), Id::Alarm);
    assert!(s.shell.due().is_none_or(|d| d > s.now), "it locks once");
    s.keys(&[Key::Char('s')]);
    assert_eq!(s.shell.screen(), Id::Lock);
    s.keys(&[Key::Char(' ')]);
    s.type_text(PIN);
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Notes);
}

/// As when it was switched off with a PIN and something rings at the start.
#[test]
fn an_alarm_during_the_start_ends_at_the_lock() {
    let mut s = Stage::new();
    assert_eq!(s.shell.screen(), Id::Boot);
    s.sys.close(Lock::Device);
    s.shell.notify(&mut s.sys, Notice::Alarm, s.now);
    s.shell.notify(&mut s.sys, Notice::Started, s.now);
    s.now += 1500;
    s.keys(&[Key::Char('s')]);
    assert_eq!(s.shell.screen(), Id::Lock);
}

/// The side key ends the noise and locks.
#[test]
fn the_side_key_snoozes_and_locks() {
    let mut s = Stage::new();
    s.open(Id::Notes, 0);
    s.shell.notify(&mut s.sys, Notice::Alarm, s.now);
    s.keys(&[Key::Lock]);
    assert_eq!((s.shell.screen(), s.sys.is_open(Lock::Device), s.sys.snoozed), (Id::Lock, false, 9));
}

#[test]
fn the_power_menu_opens_nothing_else() {
    for key in [Key::QuickPanel, Key::Volume, Key::Home, Key::Symbols, Key::Menu, Key::Silent] {
        let mut s = Stage::new();
        s.open(Id::Notes, 0);
        s.keys(&[Key::Lock]);
        let before = settings(&s);
        s.keys(&[Key::PowerMenu]);
        assert_eq!(s.shell.sheet(), Some(Id::PowerMenu));
        s.keys(&[key]);
        assert!(is_locked(&s), "{key:?}: {:?}", (s.shell.screen(), s.shell.sheet()));
        assert_eq!(settings(&s), before, "{key:?}");
    }
}

/// Whoever asks for a screen, from inside or outside.
#[test]
fn only_a_few_screens_open_while_locked() {
    for id in Id::ALL {
        let mut s = Stage::new();
        s.open(Id::Notes, 0);
        s.keys(&[Key::Lock]);
        s.shell.go(&mut s.sys, *id, 0, s.now);
        s.settle();
        assert!(is_locked(&s) || s.shell.screen() == Id::Boot, "{id:?}");
        s.shell.go(&mut s.sys, Id::Pin, 1, s.now);
        assert!(is_locked(&s) || s.shell.screen() == Id::Boot, "{id:?}");
    }
}

/// What was copied cannot be read by pasting it where letters are shown.
#[test]
fn nothing_can_be_pasted_while_locked() {
    let mut s = Stage::new();
    s.sys.make_recovery(PIN);
    s.sys.end_check();
    assert!(s.sys.confirm_recovery());
    s.open(Id::NoteEdit, 0);
    s.keys(&[Key::Command('A'), Key::Command('C'), Key::Lock, Key::Char(' ')]);
    s.type_text("0000");
    s.keys(&[Key::Enter, Key::Command('R')]);
    assert_eq!(s.shell.screen(), Id::Recover);
    s.settle();
    let empty = *s.frame();
    s.keys(&[Key::Command('V')]);
    s.settle();
    assert!(empty == *s.frame());
}

/// The switcher names the place in each app: never the first line of a note
/// that is private, or was made so later.
#[test]
fn the_switcher_does_not_know_private_notes() {
    let shown = |line: &str, later: bool| {
        let mut s = Stage::new();
        s.sys.vault.open = [true; 3];
        let id = s.sys.add_note();
        s.sys.note_text(id).unwrap().splice(0..0, line);
        assert!(later || s.sys.set_private(Record::Note, id, true));
        s.open(Id::NoteEdit, id);
        s.keys(&[Key::Home]);
        assert!(!later || s.sys.set_private(Record::Note, id, true));
        s.keys(&[Key::Lock, Key::Char(' ')]);
        s.type_text(PIN);
        s.keys(&[Key::Enter]);
        s.shell.go(&mut s.sys, Id::Switcher, 0, s.now);
        assert_eq!(s.shell.sheet(), Some(Id::Switcher));
        s.settle();
        *s.frame()
    };
    for later in [false, true] {
        assert!(shown("Where the key is", later) == shown("Something else", later), "{later}");
    }
}

/// Without a code the lock still keeps a pocket from pressing keys, and one
/// key opens it.
#[test]
fn a_lock_without_a_code_opens_with_space() {
    let mut s = Stage::new();
    s.sys.vault.style = LockStyle::Off;
    s.open(Id::Notes, 0);
    wait(&mut s, 6 * 60_000);
    assert_eq!(s.shell.screen(), Id::Lock);
    assert!(s.shell.due().is_none_or(|d| d > s.now), "it locks once");
    s.keys(&[Key::PowerMenu, Key::QuickPanel, Key::Silent, Key::Home]);
    assert!(is_locked(&s), "{:?}", (s.shell.screen(), s.shell.sheet()));
    if s.shell.sheet().is_some() {
        s.keys(&[Key::Backspace]);
    }
    s.keys(&[Key::Char(' ')]);
    assert_eq!(s.shell.screen(), Id::Notes);
}

/// Whatever somebody does to a locked device for a while.
#[test]
fn random_input_stays_at_the_lock() {
    for seed in 1..=60_u64 {
        let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut dice = move |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % n
        };
        let mut s = Stage::new();
        s.sys.make_recovery(PIN);
        s.sys.end_check();
        s.sys.modem = dice(2) == 0;
        let apps = [Id::Notes, Id::Launcher, Id::Vault, Id::Maps, Id::Music, Id::Conversation, Id::RuneApp];
        s.open(apps[dice(7) as usize], 1);
        match dice(3) {
            0 => message(&mut s),
            1 => s.sys.banner = Some((1, "Tea".into())),
            _ => {}
        }
        s.settle();
        match dice(3) {
            0 => wait(&mut s, 6 * 60_000),
            1 => s.keys(&[Key::Lock]),
            _ => {
                s.keys(&[Key::PowerMenu]);
                s.tap(100, 120);
                if s.shell.screen() != Id::Lock {
                    s.keys(&[Key::Lock]);
                }
            }
        }
        assert_eq!(s.shell.screen(), Id::Lock, "seed {seed}");
        let before = settings(&s);
        let mut log = Vec::new();
        let mut held = Vec::new();
        for _ in 0..400 {
            let what = dice(16);
            log.push(what);
            match what {
                0..=4 => {
                    let all = [
                        Switch::Side,
                        Switch::Sym,
                        Switch::Alt,
                        Switch::Shift,
                        Switch::Mic,
                        Switch::Space,
                        Switch::Enter,
                        Switch::Backspace,
                        Switch::Letter(b'a' + dice(26) as u8),
                    ];
                    let k = all[dice(9) as usize];
                    s.shell.switch(&mut s.sys, k, true, s.now);
                    held.push(k);
                }
                5..=7 => {
                    if let Some(k) = held.pop() {
                        s.shell.switch(&mut s.sys, k, false, s.now);
                    }
                }
                8 | 9 => {
                    let ms = [30, 200, 600, 1500][dice(4) as usize];
                    s.now += ms;
                    s.shell.tick(&mut s.sys, s.now);
                }
                10 => s.tap(dice(240) as i32, dice(320) as i32),
                11 => {
                    let (a, b) = (dice(240) as i32, dice(320) as i32);
                    s.swipe(Point::new(a, dice(30) as i32), Point::new(a, b));
                }
                12 => {
                    let all = [
                        Notice::Alarm,
                        Notice::Crashed,
                        Notice::UsbConnected,
                        Notice::UsbGone,
                        Notice::Changed,
                        Notice::Started,
                        Notice::NotSaved { full: true },
                    ];
                    s.shell.notify(&mut s.sys, all[dice(7) as usize], s.now);
                }
                13 => message(&mut s),
                14 => s.sys.banner = Some((1, "Tea".into())),
                _ => {
                    let keys = [
                        Key::Home,
                        Key::Menu,
                        Key::QuickPanel,
                        Key::Volume,
                        Key::Silent,
                        Key::Symbols,
                        Key::PowerMenu,
                        Key::Lock,
                        Key::Command((b'A' + dice(26) as u8) as char),
                        Key::Voice(true),
                        Key::Char(' '),
                        Key::Enter,
                    ];
                    s.keys(&[keys[dice(12) as usize]]);
                }
            }
            s.frame();
            assert!(!s.sys.is_open(Lock::Device), "seed {seed}: open");
            assert!(is_locked(&s), "seed {seed}: {:?} after {log:?}", (s.shell.screen(), s.shell.sheet()));
            assert_eq!(settings(&s), before, "seed {seed} after {log:?}");
        }
    }
}

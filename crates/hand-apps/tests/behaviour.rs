//! What the screens do, driven through the same entry points as on the
//! device: key switches, finger positions, notices and time.

use hand_apps::fake::Fake;
use hand_apps::scenes::Stage;
use hand_apps::services::{
    Action, CardFault, Change, Changes, Console, Contacts, Device, Drawer, Incoming, Link, LockStyle, Notes, Outgoing,
    Power, Pref, Radio, Radios, Receiving, Settings, SyncNews, Tasks, UsbUse, Vault, Wants,
};
use hand_apps::{Id, Notice, Shell};
use hand_ui::{Key, Panel, Point, Str, Switch, WORDS};

fn letters(s: &mut Stage, text: &str) {
    for b in text.bytes() {
        s.switch(if b == b' ' { Switch::Space } else { Switch::Letter(b) });
    }
}

#[test]
fn an_app_opens_by_letters_and_back_returns_to_it() {
    let mut s = Stage::new();
    s.home();
    letters(&mut s, "n");
    s.switch(Switch::Enter);
    assert_eq!(s.shell.screen(), Id::Notes);
    s.keys(&[Key::Down, Key::Down, Key::Down, Key::Enter]);
    assert_eq!(s.shell.screen(), Id::NoteEdit);
    s.switch(Switch::Enter);
    letters(&mut s, "ok");
    assert!(s.sys.text_of(3).ends_with("gas\nok"));
    s.tap(12, 10);
    assert_eq!(s.shell.screen(), Id::Notes);
    let notes = *s.frame();
    s.keys(&[Key::Enter]);
    s.tap(12, 10);
    assert!(*s.frame() == notes);
    // The list is where it was: Enter opens the same note, with the caret
    // where it was left.
    s.keys(&[Key::Enter, Key::Backspace, Key::Backspace]);
    assert!(s.sys.text_of(3).ends_with("gas\n"));
    s.tap(12, 10);
    s.keys(&[Key::Backspace]);
    assert_eq!(s.shell.screen(), Id::Launcher);
    // Home is the end of the way.
    s.keys(&[Key::Backspace]);
    assert_eq!(s.shell.screen(), Id::Launcher);
}

#[test]
fn a_deleted_note_comes_back_by_tap_and_by_key() {
    for by_key in [false, true] {
        let mut s = Stage::new();
        s.open(Id::Notes, 0);
        // Enter takes the safe answer.
        s.keys(&[Key::Command('T'), Key::Enter]);
        assert_eq!(s.sys.notes(), 7);
        s.keys(&[Key::Menu, Key::Char('t'), Key::Right, Key::Enter]);
        assert_eq!(s.sys.notes(), 6);
        if by_key {
            s.switch(Switch::Sym);
            s.switch(Switch::Letter(b'z'));
        } else {
            s.tap(120, 266);
        }
        assert_eq!(s.sys.notes(), 7);
        assert_eq!(s.shell.screen(), Id::Notes);
    }
}

#[test]
fn deleting_an_open_note_leaves_it() {
    let mut s = Stage::new();
    s.open(Id::Notes, 0);
    s.keys(&[Key::Enter, Key::Command('T'), Key::Right, Key::Enter]);
    assert_eq!((s.sys.notes(), s.shell.screen()), (6, Id::Notes));
}

/// Delete in an editor leads to the list, also where the entry's own page
/// lies between them.
#[test]
fn deleting_an_open_entry_leads_to_its_list() {
    // By the bin of the editor, and by the menu of what is open.
    let bin = |s: &mut Stage| s.tap(77, 304);
    let menu = |s: &mut Stage| s.keys(&[Key::Command('T')]);
    let sure = |s: &mut Stage| s.keys(&[Key::Right, Key::Enter]);

    let mut s = Stage::new();
    s.open(Id::Contacts, 0);
    let all = s.sys.contacts();
    s.keys(&[Key::Enter, Key::Command('E')]);
    assert_eq!(s.shell.screen(), Id::ContactEdit);
    bin(&mut s);
    sure(&mut s);
    assert_eq!((s.sys.contacts(), s.shell.screen()), (all - 1, Id::Contacts));
    // Undo is still there, and the way back is as short as before.
    s.tap(120, 266);
    assert_eq!((s.sys.contacts(), s.shell.screen()), (all, Id::Contacts));
    s.keys(&[Key::Enter]);
    menu(&mut s);
    sure(&mut s);
    assert_eq!((s.sys.contacts(), s.shell.screen()), (all - 1, Id::Contacts));
    s.keys(&[Key::Backspace]);
    assert_eq!(s.shell.screen(), Id::Launcher);

    s.open(Id::Tasks, 0);
    let all = s.sys.tasks();
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::TaskEdit);
    bin(&mut s);
    sure(&mut s);
    assert_eq!((s.sys.tasks(), s.shell.screen()), (all - 1, Id::Tasks));

    s.open(Id::Calendar, 0);
    s.keys(&[Key::Command('N'), Key::Char('x')]);
    assert_eq!(s.shell.screen(), Id::EventEdit);
    bin(&mut s);
    sure(&mut s);
    assert_eq!(s.shell.screen(), Id::Calendar);

    s.open(Id::Pin, 1);
    s.type_text("270924");
    s.keys(&[Key::Enter]);
    s.shell.go(&mut s.sys, Id::Vault, 0, s.now);
    s.settle();
    // A code is copied by a tap; what is on the other tabs has a page.
    s.tap(120, 34);
    let all = s.sys.secrets(1);
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Secret);
    menu(&mut s);
    sure(&mut s);
    assert_eq!((s.sys.secrets(1), s.shell.screen()), (all - 1, Id::Vault));
}

/// The line under the title is black on every page, so nothing ever draws it
/// anew. Paper that something sliding shows there, for one picture, leaves it
/// grey until the panel is cleaned: black comes back slower than it goes.
#[test]
fn nothing_that_slides_wipes_the_line_under_the_title() {
    // Rows 20 and 21.
    const LINE: std::ops::Range<usize> = 20 * 240 / 32..22 * 240 / 32;
    let watch = |s: &mut Stage, what: &str| {
        for _ in 0..300 {
            s.now += 1;
            s.shell.tick(&mut s.sys, s.now);
            assert!(s.frame()[LINE].iter().all(|w| *w == 0), "{what} after {} ms", s.now);
        }
    };
    let mut menus = 0;
    for id in Id::ALL {
        let mut s = Stage::new();
        s.open(*id, 0);
        if s.frame()[LINE].iter().any(|w| *w != 0) {
            continue;
        }
        let plain = *s.frame();
        s.shell.press(&mut s.sys, Key::Menu.into(), s.now);
        menus += u32::from(*s.frame() != plain);
        watch(&mut s, &format!("the menu of {id:?}"));
    }
    assert!(menus > 20, "{menus}");
    let mut s = Stage::new();
    s.open(Id::Notes, 0);
    s.shell.go(&mut s.sys, Id::QuickPanel, 0, s.now);
    watch(&mut s, "the quick panel");
    let mut s = Stage::new();
    s.open(Id::Notes, 0);
    let n = Notice::Message { from: "Sam".into(), text: "Hello".into(), chat: 1, stranger: false };
    s.shell.notify(&mut s.sys, n, s.now);
    watch(&mut s, "a banner");
}

#[test]
fn quick_panel_switches_radios_and_closes() {
    let mut s = Stage::new();
    s.home();
    s.swipe(Point::new(100, 10), Point::new(100, 150));
    assert_eq!(s.shell.sheet(), Some(Id::QuickPanel));
    s.tap(40, 50);
    assert_eq!(s.sys.radio(Radio::Wifi).on, Some(false));
    // The volume slider jumps to a tap and follows a drag.
    s.tap(105, 184);
    assert_eq!(s.sys.volume, 0);
    s.swipe(Point::new(110, 184), Point::new(230, 184));
    assert_eq!(s.sys.volume, 100);
    assert_eq!(s.shell.sheet(), Some(Id::QuickPanel));
    s.tap(120, 218);
    assert_eq!((s.sys.action, s.shell.sheet()), (Some(Action::Clean), None));
    // From the keyboard: hold sym, walk to Night, switch it on.
    s.keys(&[Key::QuickPanel, Key::Down, Key::Down, Key::Enter, Key::QuickPanel]);
    assert_eq!(s.shell.sheet(), None);
    assert!(s.sys.flags.iter().filter(|f| **f).count() + usize::from(s.sys.gps) >= 2);
}

#[test]
fn wifi_password_is_typed_in_a_sheet() {
    let mut s = Stage::new();
    s.open(Id::Wifi, 0);
    s.tap(80, 238);
    assert_eq!(s.shell.sheet(), Some(Id::WifiJoin));
    // Too short for any network.
    letters(&mut s, "boots");
    s.switch(Switch::Enter);
    assert_eq!((s.sys.joined.0, s.shell.sheet()), (0, Some(Id::WifiJoin)));
    letters(&mut s, "x");
    for k in [Switch::Alt, Switch::Letter(b'i'), Switch::Alt, Switch::Letter(b'z'), Switch::Enter] {
        s.switch(k);
    }
    assert_eq!((s.sys.joined.0, s.sys.joined.1.as_str()), (4, "bootsx-7"));
    assert_eq!((s.shell.sheet(), s.shell.screen()), (None, Id::Wifi));
    // Backspace on the empty field cancels.
    s.tap(80, 203);
    assert_eq!(s.shell.sheet(), Some(Id::WifiJoin));
    s.switch(Switch::Backspace);
    assert_eq!(s.shell.sheet(), None);
}

#[test]
fn a_saved_network_is_forgotten_after_a_question() {
    let mut s = Stage::new();
    s.open(Id::Wifi, 0);
    // The one in use, which is the first.
    s.keys(&[Key::Command('T'), Key::Enter]);
    assert_eq!(s.sys.forgotten, [false; 5]);
    s.keys(&[Key::Command('T'), Key::Right, Key::Enter]);
    assert_eq!((s.sys.forgotten, s.sys.joined.0), ([true, false, false, false, false], usize::MAX));
    // One that is not saved has nothing to forget; it asks for a password.
    s.keys(&[Key::Command('T'), Key::Right, Key::Enter]);
    assert_eq!(s.sys.forgotten, [true, false, false, false, false]);
    assert_eq!(s.shell.sheet(), Some(Id::WifiJoin));
}

#[test]
fn symbols_type_into_the_field_below() {
    let mut s = Stage::new();
    s.open(Id::Terminal, 0);
    letters(&mut s, "ls ");
    s.switch(Switch::Sym);
    s.switch(Switch::Sym);
    letters(&mut s, "p");
    letters(&mut s, " wc");
    assert_eq!(s.sys.typed.as_str(), "ls | wc");
    s.switch(Switch::Sym);
    s.switch(Switch::Sym);
    s.tap(12, 230);
    assert_eq!(s.sys.typed.as_str(), "ls | wc~");
}

#[test]
fn the_lock_screen_only_opens_with_space() {
    let mut s = Stage::new();
    s.open(Id::Settings, 0);
    s.switch(Switch::Side);
    for k in [Key::Home, Key::Menu, Key::QuickPanel, Key::Backspace, Key::Enter, Key::Command('S')] {
        s.keys(&[k]);
        assert_eq!((s.shell.screen(), s.shell.sheet()), (Id::Lock, None));
    }
    s.swipe(Point::new(100, 10), Point::new(100, 150));
    assert_eq!((s.shell.screen(), s.shell.sheet()), (Id::Lock, None));
    s.switch(Switch::Space);
    assert_eq!(s.shell.screen(), Id::Pin);
    // Neither do Home, the menu or the panel lead past the PIN, nor does a
    // wrong one.
    for k in [Key::Home, Key::Menu, Key::QuickPanel, Key::Command('S')] {
        s.keys(&[k]);
        assert_eq!((s.shell.screen(), s.shell.sheet()), (Id::Pin, None));
    }
    s.type_text("1234");
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Pin);
    s.keys(&[Key::Backspace]);
    assert_eq!(s.shell.screen(), Id::Lock);
    s.switch(Switch::Space);
    s.type_text("270924");
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Settings);
}

#[test]
fn alarm_snoozes_on_any_key_and_stops_on_s() {
    for (key, want) in [(Switch::Space, 9), (Switch::Letter(b's'), 0)] {
        let mut s = Stage::new();
        s.open(Id::Notes, 0);
        s.sys.snoozed = 1;
        s.shell.notify(&mut s.sys, Notice::Alarm, s.now);
        assert_eq!(s.shell.screen(), Id::Alarm);
        // Whoever was typing has not seen it yet.
        s.switch(key);
        assert_eq!((s.sys.snoozed, s.shell.screen()), (1, Id::Alarm));
        s.now += 1000;
        s.switch(key);
        assert_eq!((s.sys.snoozed, s.shell.screen()), (want, Id::Notes));
    }
}

#[test]
fn a_banner_leaves_keys_alone_and_goes_after_five_seconds() {
    let mut s = Stage::new();
    s.open(Id::NoteEdit, 1);
    let plain = *s.frame();
    let n = Notice::Message { from: "Sam".into(), text: "Hello".into(), chat: 1, stranger: false };
    s.shell.notify(&mut s.sys, n, s.now);
    assert!(*s.frame() != plain);
    letters(&mut s, "x");
    assert!(s.sys.text_of(1).ends_with("solderx"));
    s.switch(Switch::Backspace);
    s.now += 5000;
    s.shell.tick(&mut s.sys, s.now);
    s.now += 5000;
    assert!(*s.frame() == plain);
    // The panel can sleep now: nothing asks for time.
    assert!(s.shell.due().is_none_or(|d| d > s.now + 60_000));
}

#[test]
fn usb_use_is_chosen_with_keys() {
    let mut s = Stage::new();
    s.home();
    s.shell.notify(&mut s.sys, Notice::UsbConnected, s.now);
    s.keys(&[Key::Down, Key::Enter]);
    assert_eq!((s.sys.usb, s.shell.sheet()), (UsbUse::CardReader, None));
}

#[test]
fn the_usb_question_waits_for_an_open_sheet() {
    let mut s = Stage::new();
    s.open(Id::Wifi, 0);
    s.tap(80, 205);
    letters(&mut s, "coldboots");
    s.shell.notify(&mut s.sys, Notice::UsbConnected, s.now);
    s.settle();
    assert_eq!(s.shell.sheet(), Some(Id::WifiJoin));
    s.switch(Switch::Enter);
    assert_eq!(s.sys.joined.1.as_str(), "coldboots");
    assert!(s.shell.due().is_some_and(|t| t <= s.now));
    s.settle();
    assert_eq!(s.shell.sheet(), Some(Id::Usb));
    s.shell.notify(&mut s.sys, Notice::UsbGone, s.now);
    assert_eq!(s.shell.sheet(), None);
    // Unplugged in time: no question.
    s.keys(&[Key::Menu]);
    s.shell.notify(&mut s.sys, Notice::UsbConnected, s.now);
    s.shell.notify(&mut s.sys, Notice::UsbGone, s.now);
    s.keys(&[Key::Menu]);
    s.settle();
    assert_eq!(s.shell.sheet(), None);
}

#[test]
fn a_banner_waits_until_nothing_is_open() {
    let mut s = Stage::new();
    s.open(Id::Notes, 0);
    let news = |t: &str| Notice::Message { from: "Sam".into(), text: t.into(), chat: 1, stranger: false };
    s.keys(&[Key::Menu]);
    s.settle();
    let menu = *s.frame();
    s.shell.notify(&mut s.sys, news("one"), s.now);
    s.shell.notify(&mut s.sys, news("two"), s.now);
    s.settle();
    assert!(*s.frame() == menu);
    s.keys(&[Key::Menu]);
    s.settle();
    let mut t = Stage::new();
    t.open(Id::Notes, 0);
    t.shell.notify(&mut t.sys, news("two"), t.now);
    t.settle();
    assert!(s.frame() == t.frame(), "the last news shows");
}

#[test]
fn text_is_copied_cut_pasted_and_undone() {
    let mut s = Stage::new();
    s.open(Id::NoteEdit, 1);
    // Touch: hold a word, lift, choose Cut.
    s.shell.touch(&mut s.sys, &[Point::new(20, 34)], s.now);
    s.now += 600;
    s.shell.tick(&mut s.sys, s.now);
    s.shell.touch(&mut s.sys, &[], s.now);
    s.settle();
    s.tap(60, 60);
    assert!(s.sys.text_of(1).starts_with("\nRice"), "{}", s.sys.text_of(1));
    // Keys: the letters after sym.
    for l in *b"vv" {
        s.switch(Switch::Sym);
        s.switch(Switch::Letter(l));
    }
    assert!(s.sys.text_of(1).starts_with("ShoppingShopping\n"));
    for want in ["Shopping\n", "\nRice", "Shopping\n"] {
        s.switch(Switch::Sym);
        s.switch(Switch::Letter(b'z'));
        assert!(s.sys.text_of(1).starts_with(want));
    }
    // The clipboard reaches other screens.
    s.open(Id::Terminal, 0);
    s.open(Id::Find, 0);
    s.keys(&[Key::Command('V')]);
    s.keys(&[Key::Command('A'), Key::Command('X'), Key::Command('V'), Key::Command('V')]);
    s.open(Id::NoteEdit, 4);
    s.keys(&[Key::Command('A'), Key::Command('V')]);
    assert_eq!(s.sys.text_of(4), "Shopping");
}

#[test]
fn signs_answer_a_modifier_at_once() {
    let mut s = Stage::new();
    s.open(Id::Notes, 0);
    let plain = *s.frame();
    s.shell.switch(&mut s.sys, Switch::Sym, true, s.now);
    assert!(s.shell.take_dirty());
    assert!(*s.frame() != plain);
}

#[test]
fn an_alarm_and_a_jump_close_an_open_menu() {
    let mut s = Stage::new();
    s.open(Id::Notes, 0);
    s.keys(&[Key::Menu]);
    s.sys.snoozed = 1;
    s.shell.notify(&mut s.sys, Notice::Alarm, s.now);
    s.now += 1000;
    s.switch(Switch::Letter(b's'));
    assert_eq!((s.sys.snoozed, s.shell.screen()), (0, Id::Notes));
    let plain = *s.frame();
    s.keys(&[Key::Menu]);
    s.shell.go(&mut s.sys, Id::Settings, 0, s.now);
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Radios, "Enter reaches the new screen, not the menu");
    s.keys(&[Key::Backspace, Key::Backspace]);
    assert!(*s.frame() == plain);
}

#[test]
fn a_list_follows_the_finger_and_settles_on_a_row() {
    let mut s = Stage::new();
    s.open(Id::Settings, 0);
    let mut y = 250;
    while y > 200 {
        s.now += 40;
        s.shell.touch(&mut s.sys, &[Point::new(100, y)], s.now);
        s.frame();
        y -= 5;
    }
    let moving = *s.frame();
    s.now += 400;
    s.shell.touch(&mut s.sys, &[Point::new(100, y + 5)], s.now);
    s.shell.touch(&mut s.sys, &[], s.now);
    s.frame();
    assert!(s.shell.due().is_some(), "it slides into place");
    s.now += 400;
    s.shell.tick(&mut s.sys, s.now);
    let settled = *s.frame();
    assert!(settled != moving);
    // 45 px of movement are one row; the second page row is on top now.
    s.tap(100, 40);
    assert_eq!(s.shell.screen(), Id::Vpn);
    s.keys(&[Key::Backspace, Key::Up, Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Radios);
}

/// A finger that goes up or down by so many pixels, slowly or quickly.
fn pull(s: &mut Stage, from: i32, by: i32, step: i32, ms: u64) {
    let mut y = from;
    while y != from + by {
        s.now += ms;
        s.shell.touch(&mut s.sys, &[Point::new(100, y)], s.now);
        s.frame();
        y += step.min((from + by - y).abs()) * by.signum();
    }
    s.now += ms;
    s.shell.touch(&mut s.sys, &[Point::new(100, y)], s.now);
    s.frame();
}

fn lift(s: &mut Stage, ms: u64) {
    s.now += ms;
    s.shell.touch(&mut s.sys, &[], s.now);
    s.settle();
}

/// Home as it looks when it was touched: without the frame of the keys.
fn touched_home() -> Stage {
    let mut s = Stage::new();
    s.home();
    pull(&mut s, 250, -12, 4, 40);
    lift(&mut s, 400);
    s
}

#[test]
fn home_follows_a_slow_finger_row_by_row_and_back() {
    let mut s = touched_home();
    let first = *s.frame();
    // Less than half a row is nothing.
    pull(&mut s, 250, -25, 5, 40);
    lift(&mut s, 400);
    assert!(first == *s.frame());
    pull(&mut s, 250, -70, 5, 40);
    let second = *s.frame();
    assert!(first != second, "it moves while the finger is down");
    lift(&mut s, 400);
    assert!(second == *s.frame(), "and stays there");
    pull(&mut s, 150, 70, 5, 40);
    lift(&mut s, 400);
    assert!(first == *s.frame());
    assert_eq!(s.shell.screen(), Id::Launcher);
}

#[test]
fn home_turns_round_at_its_end_without_delay() {
    let mut s = touched_home();
    let first = *s.frame();
    pull(&mut s, 270, -240, 5, 40);
    let end = *s.frame();
    assert!(first != end);
    // The same finger goes back by one row, and no further.
    for y in (30..=100).step_by(5) {
        s.now += 40;
        s.shell.touch(&mut s.sys, &[Point::new(100, y)], s.now);
    }
    assert!(end != *s.frame());
    lift(&mut s, 400);
    // A quick one leads on by more than it has moved.
    pull(&mut s, 200, 60, 20, 16);
    lift(&mut s, 16);
    pull(&mut s, 200, 60, 20, 16);
    lift(&mut s, 16);
    assert!(first == *s.frame());
}

/// Where nothing follows the finger, the rows move when it lifts.
#[test]
fn home_without_movement_waits_for_the_finger() {
    let mut s = touched_home();
    s.sys.set_pref(Pref::LessMovement, 1);
    let first = *s.frame();
    pull(&mut s, 250, -70, 5, 40);
    assert!(first == *s.frame());
    lift(&mut s, 400);
    assert!(first != *s.frame());
}

/// Something rang before the device had started: the page of the start must
/// not come back, as no key leads on from there.
#[test]
fn an_alarm_during_the_start_ends_in_home() {
    for (started, key) in [(true, Key::Enter), (true, Key::Char('s')), (false, Key::Enter)] {
        let mut s = Stage::new();
        assert_eq!(s.shell.screen(), Id::Boot);
        s.shell.notify(&mut s.sys, Notice::Alarm, s.now);
        if started {
            s.shell.notify(&mut s.sys, Notice::Started, s.now);
        }
        assert_eq!(s.shell.screen(), Id::Alarm);
        s.now += 1500;
        s.keys(&[key]);
        if !started {
            s.shell.notify(&mut s.sys, Notice::Started, s.now);
        }
        assert_eq!(s.shell.screen(), Id::Launcher, "{started} {key:?}");
    }
}

/// Switched on and put down: nobody has touched it since.
#[test]
fn a_device_that_nobody_touched_since_the_start_locks_itself() {
    let mut s = Stage::new();
    s.shell.notify(&mut s.sys, Notice::Started, s.now);
    assert_eq!(s.shell.screen(), Id::Launcher);
    let mut rounds = 0;
    while s.shell.screen() != Id::Lock {
        s.frame();
        s.now = s.shell.due().expect("it has to lock itself some time").max(s.now);
        s.shell.tick(&mut s.sys, s.now);
        rounds += 1;
        assert!(rounds < 100 && s.now < 3_600_000, "{rounds} {}", s.now);
    }
}

/// Random input of every kind must never panic, and Home must always work.
#[test]
fn random_input_does_no_harm() {
    let mut sys = Fake::new();
    let mut shell = Shell::new(&mut sys, 0);
    let mut words = [0; WORDS];
    let (mut seed, mut now) = (12345u32, 0u64);
    let mut rnd = |n: u32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 10) % n
    };
    let point = |a: u32, b: u32| Point::new(a as i32 - 10, b as i32 - 10);
    let mut at = Point::new(0, 0);
    let steps = if cfg!(debug_assertions) { 30_000 } else { 300_000 };
    for i in 0..steps {
        now += u64::from(rnd(120));
        match rnd(12) {
            0..=4 => {
                let k = match rnd(34) {
                    l @ 0..26 => Switch::Letter(b'a' + l as u8),
                    26 => Switch::Space,
                    27 => Switch::Enter,
                    28 => Switch::Backspace,
                    29 => Switch::Dollar,
                    30 => Switch::Shift,
                    31 => Switch::Alt,
                    32 => Switch::Sym,
                    _ => [Switch::Mic, Switch::Side][rnd(2) as usize],
                };
                shell.switch(&mut sys, k, rnd(2) == 0, now);
            }
            5 | 6 => {
                at = point(rnd(260), rnd(340));
                shell.touch(&mut sys, &[at], now);
            }
            7 => {
                at = Point::new(at.x + rnd(41) as i32 - 20, at.y + rnd(41) as i32 - 20);
                shell.touch(&mut sys, &[at], now);
            }
            8 => shell.touch(&mut sys, &[], now),
            9 if rnd(4) == 0 => shell.touch(&mut sys, &[at, point(rnd(260), rnd(340))], now),
            10 if rnd(30) == 0 => {
                let message = Notice::Message { from: "A".into(), text: "b".into(), chat: 0, stranger: false };
                let all = [
                    Notice::Minute,
                    Notice::Started,
                    Notice::UsbConnected,
                    Notice::UsbGone,
                    Notice::Alarm,
                    message,
                    Notice::Crashed,
                ];
                shell.notify(&mut sys, all[rnd(7) as usize], now);
            }
            _ => shell.tick(&mut sys, now),
        }
        // Input alone reaches the deeper screens too seldom.
        if rnd(400) == 0 && !matches!(shell.screen(), Id::Lock | Id::Pin) {
            shell.go(&mut sys, Id::ALL[rnd(Id::ALL.len() as u32) as usize], rnd(14), now);
            (sys.modem, sys.card) = (rnd(2) == 0, rnd(4) != 0);
            match rnd(8) {
                0 => sys.media.play(),
                1 => sys.media.record(),
                2 => sys.comms.talk(),
                _ => {}
            }
        }
        if shell.take_dirty() && i % 3 == 0 {
            shell.draw(&mut sys, &mut Panel(&mut words), now);
        }
    }
    // Out of a ringing alarm, the PIN, any sheet, and the lock screen.
    sys.vault.style = LockStyle::Off;
    for _ in 0..3 {
        // An alarm that has just come leaves keys alone.
        now += 2000;
        shell.press(&mut sys, Key::Char('s').into(), now);
        for _ in 0..30 {
            shell.press(&mut sys, Key::Backspace.into(), now);
        }
        shell.press(&mut sys, Key::Char(' ').into(), now);
    }
    // The page of the start may lie behind it.
    shell.notify(&mut sys, Notice::Started, now);
    shell.press(&mut sys, Key::Home.into(), now);
    assert_eq!(shell.screen(), Id::Launcher);
}

/// Somebody may be in between: neither Enter nor a tap goes on, only the new
/// key itself does.
#[test]
fn a_changed_host_key_must_be_typed() {
    let asked = || {
        let mut s = Stage::new();
        s.open(Id::Hosts, 0);
        s.keys(&[Key::Down, Key::Down, Key::Down, Key::Enter]);
        assert_eq!(s.shell.sheet(), Some(Id::HostAsks));
        let print = "q7Yw2mXc0PZ5tB9dLkVhR1sGf8uNa3JeTi6WoQx4EbK".into();
        s.sys.link = Link::ChangedKey { kind: "ED25519".into(), print };
        s.shell.notify(&mut s.sys, Notice::Changed, s.now);
        s
    };
    let changed = |s: &Stage| matches!(s.sys.link, Link::ChangedKey { .. });
    let replace = (180, 235);
    let mut s = asked();
    s.keys(&[Key::Enter]);
    s.tap(replace.0, replace.1);
    assert!(changed(&s) && s.shell.sheet().is_some());
    s.type_text("Qx4EbX");
    s.tap(replace.0, replace.1);
    assert!(changed(&s));
    s.keys(&[Key::Backspace]);
    s.type_text("K");
    s.tap(replace.0, replace.1);
    assert_eq!((s.sys.link, s.shell.screen(), s.shell.sheet()), (Link::Open, Id::Terminal, None));
    // Cancel ends it.
    let mut s = asked();
    s.tap(100, replace.1);
    assert_eq!((s.sys.link, s.shell.screen(), s.shell.sheet()), (Link::Closed(Str::new()), Id::Hosts, None));
}

#[test]
fn a_new_host_needs_a_choice_and_enter_is_the_safe_one() {
    let mut s = Stage::new();
    s.open(Id::Hosts, 0);
    s.keys(&[Key::Down, Key::Down, Key::Down, Key::Enter, Key::Enter]);
    assert_eq!((s.sys.link, s.shell.screen()), (Link::Closed(Str::new()), Id::Hosts));
    s.keys(&[Key::Enter, Key::Right, Key::Enter]);
    assert_eq!((s.sys.link, s.shell.screen()), (Link::Open, Id::Terminal));
}

/// The host is known, but what goes there now could be read one day.
#[test]
fn an_old_exchange_needs_a_choice_and_enter_is_the_safe_one() {
    let asked = || {
        let mut s = Stage::new();
        s.open(Id::Hosts, 0);
        s.keys(&[Key::Down, Key::Enter]);
        assert_eq!((s.sys.link, s.shell.sheet()), (Link::OldExchange, Some(Id::HostAsks)));
        s
    };
    let is_fine = |s: &Stage| s.sys.host_form(1).unwrap().old_is_fine;
    let (cancel, connect, never) = ((85, 224), (180, 224), (120, 186));
    let mut s = asked();
    s.keys(&[Key::Enter]);
    assert_eq!((s.sys.link, s.shell.screen(), is_fine(&s)), (Link::Closed(Str::new()), Id::Hosts, false));
    // A box that was ticked says nothing if the answer is no.
    let mut s = asked();
    s.tap(never.0, never.1);
    assert_eq!(s.sys.link, Link::OldExchange);
    s.tap(cancel.0, cancel.1);
    assert_eq!((s.sys.link, is_fine(&s)), (Link::Closed(Str::new()), false));
    let mut s = asked();
    s.tap(connect.0, connect.1);
    assert_eq!((s.sys.link, s.shell.screen(), is_fine(&s)), (Link::Open, Id::Terminal, false));
    let mut s = asked();
    s.tap(never.0, never.1);
    s.tap(connect.0, connect.1);
    assert_eq!((s.sys.link, is_fine(&s)), (Link::Open, true));
    // The page of the host shows it, and takes it back.
    s.open(Id::HostEdit, 2);
    s.tap(120, 270);
    assert!(!is_fine(&s));
}

#[test]
fn a_dragged_terminal_scrolls_by_rows() {
    let mut s = Stage::new();
    s.open(Id::Terminal, 0);
    s.swipe(Point::new(100, 80), Point::new(102, 142));
    assert_eq!((s.sys.scrolled, s.shell.screen()), (5, Id::Terminal));
    s.keys(&[Key::Command('W')]);
    s.swipe(Point::new(120, 80), Point::new(83, 81));
    assert_eq!(s.sys.scrolled, 2);
}

/// Without a clock no screen shows a time that is not true, and setting it by
/// hand brings it back.
#[test]
fn an_unknown_time_is_not_shown() {
    let frame = |id: Id, known: bool, minute: u8| {
        let mut s = Stage::new();
        s.sys.knows_time = known;
        s.sys.now.minute = minute;
        s.open(id, 0);
        *s.frame()
    };
    for id in [Id::Launcher, Id::Lock, Id::Clock] {
        assert!(frame(id, true, 41) != frame(id, true, 42), "{id:?}");
        assert!(frame(id, false, 41) == frame(id, false, 42), "{id:?}");
        assert!(frame(id, false, 41) != frame(id, true, 41), "{id:?}");
    }
    let mut s = Stage::new();
    s.sys.knows_time = false;
    let now = s.sys.now;
    s.sys.set_clock(now);
    assert!(s.sys.knows_time());
}

#[test]
fn a_full_battery_on_usb_is_not_charging() {
    let mut s = Stage::new();
    s.sys.plugged = true;
    assert!(s.sys.on_usb() && !s.sys.battery().charging);
    s.open(Id::Power, 0);
    let plugged = *s.frame();
    s.sys.battery.charging = true;
    s.shell.notify(&mut s.sys, Notice::Changed, s.now);
    let charging = *s.frame();
    assert!(plugged != charging);
    s.sys.battery.charging = false;
    s.sys.plugged = false;
    s.shell.notify(&mut s.sys, Notice::Changed, s.now);
    assert!(*s.frame() != plugged);
}

/// A computer that syncs asks only where nothing is covered by it, and what
/// was meant for the screen before answers nothing.
#[test]
fn a_computer_waits_for_its_turn() {
    let mut s = Stage::new();
    s.sys.vault.open = [true; 3];
    s.open(Id::Notes, 0);
    s.keys(&[Key::Command('T')]);
    s.sys.sync.ask(Wants::ToSync);
    s.shell.notify(&mut s.sys, Notice::Changed, s.now);
    assert_eq!(s.shell.sheet(), None);
    s.keys(&[Key::Backspace]);
    s.shell.tick(&mut s.sys, s.now);
    assert_eq!(s.shell.sheet(), Some(Id::ComputerAsks));
    // Too early, by a key and by a finger that was down before.
    s.keys(&[Key::Right, Key::Enter, Key::Backspace]);
    s.tap(60, 230);
    let button = [Point::new(60, 230)];
    s.shell.touch(&mut s.sys, &button, s.now);
    s.now += 1500;
    s.shell.touch(&mut s.sys, &[], s.now);
    assert!(s.sys.sync.asked.is_some() && s.sys.sync.answer.is_none());
    s.sys.sync.ask(Wants::ToRestore);
    // Another question starts anew.
    s.frame();
    s.keys(&[Key::Right, Key::Enter]);
    assert!(s.sys.sync.answer.is_none());
    s.now += 1500;
    s.keys(&[Key::Right, Key::Enter]);
    assert_eq!((s.sys.sync.answer, s.shell.sheet()), (Some((true, false)), None));
    // Home does not answer, and the question comes back.
    s.sys.sync.ask(Wants::ToSync);
    s.shell.notify(&mut s.sys, Notice::Changed, s.now);
    s.keys(&[Key::Home]);
    s.shell.tick(&mut s.sys, s.now);
    assert_eq!((s.shell.screen(), s.shell.sheet()), (Id::Launcher, Some(Id::ComputerAsks)));
    // Nothing of it comes over the lock.
    s.keys(&[Key::Lock]);
    s.shell.notify(&mut s.sys, Notice::Changed, s.now);
    s.sys.sync.news = Some(SyncNews::BrokeOff("workbench".into()));
    s.shell.tick(&mut s.sys, s.now);
    assert_eq!((s.shell.screen(), s.shell.sheet()), (Id::Lock, None));
    assert!(s.sys.sync.news.is_some());
}

/// Any numbers and names fit onto the screen.
#[test]
fn hostile_numbers_and_names_fit() {
    let most = Change { new: u32::MAX, changed: u32::MAX, deleted: u32::MAX, made_public: u32::MAX };
    let mut s = Stage::new();
    s.sys.vault.open = [true; 3];
    s.home();
    s.sys.sync.ask(Wants::ToChange {
        restore: true,
        changes: Changes { kinds: [most; 5], sent: u32::MAX, keeps_old: false },
    });
    s.sys.sync.asked.as_mut().unwrap().name = "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW".into();
    s.shell.notify(&mut s.sys, Notice::Changed, s.now);
    s.frame();
    s.now += 1500;
    // The safe answer is still on the screen.
    s.keys(&[Key::Enter]);
    assert_eq!(s.sys.sync.answer, Some((false, false)));
}

/// Whatever the device cannot do yet has no button that a finger could find.
#[test]
fn what_is_not_built_is_not_offered() {
    let mut s = Stage::new();
    s.sys.bare = true;
    // The light of the screen is all that is left there.
    s.open(Id::SettingsPage, 1);
    s.keys(&[Key::Down]);
    let before = s.sys.tools.prefs;
    s.keys(&[Key::Enter]);
    assert_eq!((s.shell.sheet(), s.sys.tools.prefs), (None, before));
    for y in (30..300).step_by(9) {
        for x in (20..240).step_by(20) {
            s.sys.action = None;
            s.shell.go(&mut s.sys, Id::PowerMenu, 0, s.now);
            s.tap(x, y);
            assert!(matches!(s.sys.action, None | Some(Action::Restart)), "{x}, {y}: {:?}", s.sys.action);
            s.keys(&[Key::Home]);
        }
    }
}

/// Without a card there is no map, but there is a position.
#[test]
fn without_a_card_maps_leads_to_the_position() {
    let mut s = Stage::new();
    (s.sys.card, s.sys.gps) = (false, false);
    s.open(Id::Maps, 0);
    s.keys(&[Key::Enter]);
    assert_eq!((s.shell.screen(), s.sys.gps), (Id::Gps, true));
}

/// A tap on the words opens the radio's page, whether it is on or off; only
/// the switch switches. By keys it is Enter and the space bar.
#[test]
fn a_radio_has_a_page_and_a_switch() {
    let y = |r: usize| 22 + 35 + 33 * r as i32 + 16;
    for (i, r, page) in [
        (0, Radio::Wifi, Id::Wifi),
        (1, Radio::Bluetooth, Id::Bluetooth),
        (2, Radio::Mesh, Id::Nodes),
        (4, Radio::Gps, Id::Gps),
    ] {
        for on in [true, false] {
            let mut s = Stage::new();
            s.sys.set_radio(r, on);
            s.open(Id::Radios, 0);
            s.tap(60, y(i));
            assert_eq!((s.shell.screen(), s.sys.radio(r).on), (page, Some(on)));
            s.keys(&[Key::Backspace]);
            s.tap(218, y(i));
            assert_eq!((s.shell.screen(), s.sys.radio(r).on), (Id::Radios, Some(!on)));

            let mut s = Stage::new();
            s.sys.set_radio(r, on);
            s.open(Id::Radios, 0);
            s.keys(&vec![Key::Down; i + 1]);
            s.keys(&[Key::Char(' ')]);
            assert_eq!((s.shell.screen(), s.sys.radio(r).on), (Id::Radios, Some(!on)));
            s.keys(&[Key::Enter]);
            assert_eq!((s.shell.screen(), s.sys.radio(r).on), (page, Some(!on)));
        }
    }
    // What is not there does nothing.
    let mut s = Stage::new();
    s.open(Id::Radios, 0);
    s.tap(60, y(3));
    assert_eq!((s.shell.screen(), s.sys.radio(Radio::Cellular).on), (Id::Radios, None));
}

/// The page of a receiver that is off can switch it on.
#[test]
fn the_gps_page_switches_it_on() {
    let mut s = Stage::new();
    s.sys.gps = false;
    s.open(Id::Gps, 0);
    s.tap(200, 303);
    assert_eq!(s.sys.radio(Radio::Gps).on, Some(true));
}

/// `sym` with a letter is that of a menu, on every screen. There is no letter
/// for Home: that is `⌫`, held where nothing is typed.
#[test]
fn home_is_a_held_key_and_not_a_letter() {
    let press = |s: &mut Stage, k, down| {
        s.now += 40;
        s.shell.switch(&mut s.sys, k, down, s.now);
    };
    for (id, wait) in [(Id::Calculator, 0), (Id::Calculator, 400), (Id::Maps, 0), (Id::Files, 0)] {
        let mut s = Stage::new();
        s.open(id, 0);
        for (k, down) in [(Switch::Sym, true), (Switch::Letter(b'h'), true), (Switch::Letter(b'h'), false)] {
            press(&mut s, k, down);
        }
        press(&mut s, Switch::Sym, false);
        s.settle();
        assert_eq!((s.shell.screen(), s.shell.sheet()), (id, None));
        press(&mut s, Switch::Backspace, true);
        s.now += 100 + wait;
        s.settle();
        s.now += 1000;
        s.settle();
        press(&mut s, Switch::Backspace, false);
        s.settle();
        assert_eq!(s.shell.screen(), Id::Launcher, "{id:?}");
    }
}

/// Where the screen has no light, the slider is that of the keys: it makes
/// them shine even if they never did, and there is none if nothing shines.
#[test]
fn the_light_of_the_keys_has_the_slider_alone() {
    let mut s = Stage::new();
    s.sys.set_pref(Pref::KeyLight, 0);
    let slide = |s: &mut Stage| {
        s.home();
        s.swipe(Point::new(100, 10), Point::new(100, 150));
        s.tap(210, 160);
        (s.sys.light, s.sys.pref(Pref::KeyLight))
    };
    let (light, keys) = slide(&mut s);
    assert!(light > 70 && keys == 0, "{light} {keys}: the screen's");
    s.sys.light = 0;
    s.sys.screen_light = false;
    let (light, keys) = slide(&mut s);
    assert!(light > 70 && keys == 1, "{light} {keys}: that of the keys");
}

/// The trash needs a little room for each thing. Without any the owner is
/// asked, over whatever screen, and nothing goes by a key pressed too often.
#[test]
fn what_the_trash_has_no_room_for_goes_only_after_a_question() {
    let mut s = Stage::new();
    s.open(Id::Pictures, 0);
    let fail = |s: &mut Stage| {
        s.sys.tools.fault = Some(CardFault::NoTrash("Pier.bmp".into()));
        s.shell.notify(&mut s.sys, Notice::CardNotWritten { full: true }, s.now);
        s.settle();
    };
    fail(&mut s);
    s.keys(&[Key::Enter; 2]);
    assert!(s.sys.tools.fault.is_some(), "the safe answer has the focus");
    fail(&mut s);
    s.keys(&[Key::Right, Key::Enter]);
    assert_eq!(s.sys.tools.fault, None);
    // A locked device asks nothing.
    s.switch(Switch::Side);
    fail(&mut s);
    s.keys(&[Key::Right, Key::Enter]);
    assert!(s.sys.tools.fault.is_some());
}

/// Files for the card: any question fits, and the owner can stop them also
/// while the private notes are locked.
#[test]
fn files_from_a_computer() {
    let mut s = Stage::new();
    s.sys.vault.open = [true; 3];
    s.home();
    for folder in ["", "W".repeat(48).as_str()] {
        s.sys.sync.ask(Wants::ToSend(Incoming {
            files: u32::MAX,
            bytes: u64::MAX,
            folder: folder.into(),
            replaces: u32::MAX,
        }));
        s.sys.sync.asked.as_mut().unwrap().name = "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW".into();
        s.shell.notify(&mut s.sys, Notice::Changed, s.now);
        s.frame();
        s.now += 1500;
        s.keys(&[Key::Enter]);
        assert_eq!(s.sys.sync.answer.take(), Some((false, false)));
    }
    s.sys.sync.ask(Wants::ToSend(Incoming { files: 1, bytes: 1, folder: "Music".into(), replaces: 0 }));
    s.shell.notify(&mut s.sys, Notice::Changed, s.now);
    s.frame();
    s.now += 1500;
    s.keys(&[Key::Right, Key::Enter]);
    assert_eq!(s.sys.sync.answer.take(), Some((true, false)));

    // The same for the way back, with the longest words for each sort.
    for drawer in [Drawer::Other, Drawer::Recordings, Drawer::Tracks] {
        for folder in ["", "W".repeat(48).as_str()] {
            let all = Outgoing { files: u32::MAX, bytes: u64::MAX, folder: folder.into(), drawer };
            for wants in [Wants::ToFetch(all), Wants::ToList { folder: folder.into(), drawer }] {
                s.sys.sync.ask(wants);
                s.sys.sync.asked.as_mut().unwrap().name = "W".repeat(32).as_str().into();
                s.shell.notify(&mut s.sys, Notice::Changed, s.now);
                s.frame();
                s.now += 1500;
                s.keys(&[Key::Enter]);
                assert_eq!(s.sys.sync.answer.take(), Some((false, false)));
            }
        }
    }

    for (open, done, all) in
        [(true, 1, 2), (false, 1, 2), (true, 0, 0), (true, u64::MAX, 1), (true, u64::MAX, u64::MAX)]
    {
        s.sys.vault.open = [true, open, open];
        s.sys.sync.receiving = Some(Receiving { name: "W".repeat(32).as_str().into(), done, all, out: open });
        s.open(Id::Computers, 0);
        s.frame();
        s.tap(30, 303);
        assert_eq!(s.sys.sync.receiving, None, "{open} {done} {all}");
        s.keys(&[Key::Home]);
    }
}

#[test]
fn whoever_shares_a_name_is_told_apart_in_the_conversation() {
    use hand_apps::services::Messages as _;
    let mut s = Stage::new();
    s.sys.comms.deceive();
    let key = |s: &Stage, i| s.sys.chat(i).unwrap().key_end().map(String::from);
    assert_eq!((key(&s, 1).as_deref(), key(&s, 2).as_deref()), (Some("…07c1e4"), Some("…5a90d2")));
    // Everybody else has a name of their own, also one with dots in it.
    assert_eq!(key(&s, 0), None);
    let mut c = s.sys.chat(1).unwrap();
    for name in ["Sam", "Sam …", "Sam … at the hut", "Sam …07c1e", "Sam …07c1eé"] {
        c.name = name.into();
        assert_eq!(c.key_end(), None, "{name}");
    }
}

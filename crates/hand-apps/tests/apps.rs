//! What each app does, driven by keys, touches and time as on the device.

use hand_apps::scenes::Stage;
use hand_apps::services::*;
use hand_apps::{Id, Notice};
use hand_ui::{Key, Point, Switch};

const TODAY: Day = 20_811;

/// Opens an app from the launcher by typing its name.
fn launch(s: &mut Stage, name: &str) {
    s.open(Id::Launcher, 0);
    for b in name.bytes() {
        s.switch(Switch::Letter(b));
    }
    s.keys(&[Key::Enter]);
    s.settle();
}

fn lines_of(s: &Stage, chat: u32) -> usize {
    (0..).take_while(|i| s.sys.message(chat, *i).is_some()).count()
}

#[test]
fn every_app_opens_from_the_launcher_and_back_leads_home() {
    for (name, id) in [
        ("cale", Id::Calendar),
        ("con", Id::Contacts),
        ("ta", Id::Tasks),
        ("no", Id::Notes),
        ("me", Id::Messages),
        ("pi", Id::Pictures),
        ("ma", Id::Maps),
        ("fi", Id::Files),
        ("mu", Id::Music),
        ("reco", Id::Recorder),
        ("rea", Id::Books),
        ("calc", Id::Calculator),
        ("cl", Id::Clock),
        ("va", Id::Vault),
        ("set", Id::Settings),
        ("sen", Id::Sensors),
    ] {
        let mut s = Stage::new();
        launch(&mut s, name);
        assert_eq!(s.shell.screen(), id, "{name}");
        // Files goes up a folder first.
        s.keys(&[Key::Backspace, Key::Backspace]);
        assert_eq!(s.shell.screen(), Id::Launcher, "{name}");
    }
}

#[test]
fn apps_for_missing_hardware_are_absent() {
    let mut s = Stage::new();
    launch(&mut s, "ph");
    assert_ne!(s.shell.screen(), Id::Phone);
    s.sys.modem = true;
    launch(&mut s, "ph");
    assert_eq!(s.shell.screen(), Id::Phone);
    launch(&mut s, "mu");
    assert_ne!(s.shell.screen(), Id::Music);
}

#[test]
fn the_launcher_reaches_its_last_row_with_arrows() {
    let mut s = Stage::new();
    s.home();
    let first = *s.frame();
    s.keys(&[Key::Down; 4]);
    assert!(*s.frame() != first);
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Sensors);
    s.keys(&[Key::Backspace]);
    s.keys(&[Key::Up; 4]);
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Calendar);
}

#[test]
fn private_notes_and_the_vault_ask_and_close_with_the_screen() {
    let mut s = Stage::new();
    s.open(Id::Vault, 0);
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Pin);
    s.type_text("270924");
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Vault);
    assert!(s.sys.is_open(Lock::Vault) && !s.sys.is_open(Lock::Notes));
    s.switch(Switch::Side);
    assert!(!s.sys.is_open(Lock::Vault));

    let mut s = Stage::new();
    let i = (0..s.sys.notes()).find(|i| s.sys.note(*i).is_some_and(|n| n.private)).unwrap();
    assert!(s.sys.note(i).unwrap().title.is_empty());
    s.open(Id::Notes, 0);
    s.keys(&vec![Key::Down; i]);
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Pin);
    s.type_text("270924");
    s.keys(&[Key::Enter]);
    assert!(!s.sys.note(i).unwrap().title.is_empty());
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::NoteEdit);
}

#[test]
fn a_new_pin_is_typed_twice_and_wrong_ones_make_it_wait() {
    let mut s = Stage::new();
    s.open(Id::Pin, 3);
    for pin in ["1111", "1112", "2222", "2222"] {
        s.type_text(pin);
        s.keys(&[Key::Enter]);
    }
    assert_eq!(s.sys.tools.pin, "2222");
    s.sys.close(Lock::Vault);
    s.open(Id::Pin, 1);
    for wrong in 1..=4 {
        assert_eq!(s.sys.tries(), Tries { wrong: wrong - 1, wait: 0 });
        s.type_text("1111");
        s.keys(&[Key::Enter]);
    }
    assert_eq!(s.sys.tries(), Tries { wrong: 4, wait: 30 });
    // While it waits, the right one does not help either, and is no try.
    s.type_text("2222");
    s.keys(&[Key::Enter]);
    assert!(!s.sys.is_open(Lock::Vault));
    assert_eq!(s.sys.tries().wrong, 4);
    s.sys.pass(300);
    s.keys(&[Key::Enter]);
    assert!(s.sys.is_open(Lock::Vault));
    assert_eq!(s.sys.tries(), Tries::default());
}

/// Ten wrong tries erase the vault only where its owner asked for that.
#[test]
fn tries_run_out_only_with_the_setting() {
    for on in [0, 1] {
        let mut s = Stage::new();
        s.sys.set_pref(Pref::EraseVault, on);
        s.open(Id::Pin, 1);
        for _ in 0..10 {
            s.type_text("1111");
            s.keys(&[Key::Enter]);
            s.sys.pass(3600 * 10);
        }
        s.type_text("270924");
        s.keys(&[Key::Enter]);
        assert!(s.sys.is_open(Lock::Vault));
        assert_eq!(s.sys.code(0).is_none(), on != 0);
    }
}

#[test]
fn a_copied_password_is_forgotten_after_a_minute() {
    for other in [false, true] {
        let mut s = Stage::new();
        s.sys.tools.open = [true; 3];
        s.open(Id::Vault, 0);
        // A row's Enter copies its code.
        s.keys(&[Key::Enter]);
        s.open(Id::NoteEdit, 0);
        let before = s.sys.text_of(0).to_string();
        s.keys(&[Key::Command('V')]);
        assert!(s.sys.text_of(0).len() == before.len() + 6);
        s.keys(&[Key::Command('Z')]);
        assert_eq!(s.sys.text_of(0), before);
        if other {
            s.keys(&[Key::Command('A'), Key::Command('C'), Key::Right]);
        }
        s.now += 61_000;
        s.shell.tick(&mut s.sys, s.now);
        s.keys(&[Key::Command('V')]);
        assert_eq!(s.sys.text_of(0) != before, other, "what was copied later stays");
    }
}

#[test]
fn the_switcher_returns_to_where_an_app_was() {
    let mut s = Stage::new();
    s.open(Id::NoteEdit, 3);
    s.open(Id::Calculator, 0);
    s.type_text("12+");
    s.open(Id::Clock, 2);
    s.hold(30, 10);
    assert_eq!(s.shell.sheet(), Some(Id::Switcher));
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Calculator);
    s.hold(30, 10);
    s.keys(&[Key::Down, Key::Enter]);
    assert_eq!(s.shell.screen(), Id::NoteEdit);
    s.type_text("Q");
    assert!(s.sys.text_of(3).contains('Q'));
}

#[test]
fn the_power_menu_restarts_and_a_slip_does_nothing() {
    let mut s = Stage::new();
    s.home();
    s.keys(&[Key::PowerMenu]);
    assert_eq!(s.shell.sheet(), Some(Id::PowerMenu));
    // Cancel has the focus.
    s.keys(&[Key::Enter]);
    assert_eq!((s.shell.sheet(), s.sys.action), (None, None));
    s.keys(&[Key::PowerMenu]);
    s.settle();
    s.tap(120, 150);
    assert_eq!(s.sys.action, Some(Action::Restart));
}

#[test]
fn setup_never_chooses_a_region_by_itself() {
    let mut s = Stage::new();
    s.sys.tools.pin.clear();
    s.sys.set_pref(Pref::Region, -1);
    s.open(Id::Setup, 0);
    // Units, time zone, and then the region holds.
    for _ in 0..2 {
        s.keys(&[Key::Enter]);
    }
    let region = *s.frame();
    s.tap(205, 303);
    s.settle();
    assert_eq!(s.sys.pref(Pref::Region), -1);
    s.keys(&[Key::Down, Key::Enter]);
    assert!(*s.frame() != region);
    s.keys(&[Key::Enter]);
    assert_eq!(s.sys.pref(Pref::Region), 1);
    // The name, then the PIN.
    s.type_text("2");
    s.keys(&[Key::Enter]);
    assert_eq!(s.sys.mesh_name(), "Heron2");
    s.type_text("4711");
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Launcher);
    assert_eq!(s.sys.tools.pin, "4711");
}

#[test]
fn a_failed_app_can_be_opened_again() {
    let mut s = Stage::new();
    s.open(Id::Maps, 0);
    s.sys.fail();
    s.shell.notify(&mut s.sys, Notice::Crashed, s.now);
    assert_eq!(s.shell.screen(), Id::Crash);
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Maps);
}

#[test]
fn an_event_is_made_moved_deleted_and_restored() {
    let mut s = Stage::new();
    s.open(Id::Calendar, 0);
    let count = |s: &Stage, day| (0..).take_while(|i| s.sys.event(day, *i).is_some()).count();
    let (today, tomorrow) = (count(&s, TODAY), count(&s, TODAY + 1));
    s.keys(&[Key::Command('N')]);
    assert_eq!(s.shell.screen(), Id::EventEdit);
    s.type_text("Swim");
    assert_eq!(count(&s, TODAY), today + 1);
    let e = (0..).map_while(|i| s.sys.event(TODAY, i)).find(|e| e.title == "Swim").unwrap();
    let long = e.to - e.from;
    // The day, with the arrows.
    s.tap(100, 76);
    assert_eq!(s.shell.sheet(), Some(Id::PickDay));
    s.keys(&[Key::Right, Key::Enter]);
    assert_eq!((count(&s, TODAY), count(&s, TODAY + 1)), (today, tomorrow + 1));
    // The time: the end moves along.
    s.tap(100, 104);
    assert_eq!(s.shell.sheet(), Some(Id::PickTime));
    s.type_text("1815");
    s.keys(&[Key::Enter]);
    let t = s.sys.times(e.id).unwrap();
    assert_eq!((t.day, t.from, t.to), (TODAY + 1, 18 * 60 + 15, 18 * 60 + 15 + long));
    s.keys(&[Key::Command('T'), Key::Right, Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Calendar);
    assert_eq!(count(&s, TODAY + 1), tomorrow);
    s.keys(&[Key::Command('Z')]);
    assert_eq!(count(&s, TODAY + 1), tomorrow + 1);
}

#[test]
fn contacts_are_looked_up_even_after_a_touch() {
    let mut s = Stage::new();
    s.open(Id::Contacts, 0);
    let all = s.sys.contacts();
    s.swipe(Point::new(100, 180), Point::new(100, 80));
    s.type_text("sam");
    assert!(s.sys.contacts() < all);
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::ContactCard);
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Conversation);
}

#[test]
fn space_ticks_a_task_and_enter_opens_it() {
    let mut s = Stage::new();
    s.open(Id::Tasks, 0);
    let first = s.sys.task_row(0).unwrap();
    s.keys(&[Key::Char(' ')]);
    assert_eq!(s.sys.task(first.id).unwrap().done, !first.done);
    s.keys(&[Key::Char(' '), Key::Enter]);
    assert_eq!(s.shell.screen(), Id::TaskEdit);
    s.keys(&[Key::Command('T'), Key::Right, Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Tasks);
    assert_ne!(s.sys.task_row(0).unwrap().id, first.id);
    s.keys(&[Key::Command('Z')]);
    assert_eq!(s.sys.task_row(0).unwrap().id, first.id);
}

#[test]
fn a_message_is_sent_on_purpose_and_a_draft_stays() {
    let mut s = Stage::new();
    let unread = s.sys.unread();
    s.open(Id::Conversation, 1);
    assert_eq!(s.sys.unread(), unread - 1);
    let before = lines_of(&s, 1);
    s.type_text("On my way");
    // Enter alone makes a new line, and the arrows move between the lines.
    s.keys(&[Key::Enter]);
    s.type_text("Bring rope");
    s.keys(&[Key::Up, Key::Char('!'), Key::Down]);
    assert_eq!(lines_of(&s, 1), before);
    let draft = s.sys.draft(1).unwrap();
    assert_eq!(draft.text(), "On my way!\nBring rope");
    draft.splice(0..21, "");
    s.type_text("Later");
    s.keys(&[Key::Home]);
    s.open(Id::Conversation, 1);
    s.switch(Switch::Shift);
    s.switch(Switch::Enter);
    assert_eq!(lines_of(&s, 1), before + 1);
    assert_eq!(s.sys.message(1, 0).unwrap().text, "Later");
    // Nothing left: nothing is sent.
    s.switch(Switch::Shift);
    s.switch(Switch::Enter);
    assert_eq!(lines_of(&s, 1), before + 1);
    // With the setting, Enter does it.
    s.sys.set_pref(Pref::EnterSends, 1);
    s.type_text("ok");
    s.switch(Switch::Shift);
    s.switch(Switch::Enter);
    assert_eq!(lines_of(&s, 1), before + 1);
    s.type_text("then");
    s.keys(&[Key::Enter]);
    assert_eq!(lines_of(&s, 1), before + 2);
    assert_eq!(s.sys.message(1, 0).unwrap().text, "ok\nthen");
}

#[test]
fn a_message_that_is_too_long_waits() {
    let mut s = Stage::new();
    s.open(Id::Conversation, 1);
    let (before, limit) = (lines_of(&s, 1), s.sys.limit(1));
    // Two bytes each: the network counts bytes.
    s.type_text(&"é".repeat(limit / 2 + 1));
    s.tap(218, 268);
    assert_eq!(lines_of(&s, 1), before);
    s.keys(&[Key::Backspace]);
    s.tap(218, 268);
    assert_eq!(lines_of(&s, 1), before + 1);
}

#[test]
fn a_position_leaves_only_after_a_question() {
    let mut s = Stage::new();
    s.sys.gps = true;
    s.open(Id::Conversation, 1);
    let before = lines_of(&s, 1);
    s.tap(45, 303);
    s.keys(&[Key::Enter]);
    assert_eq!(lines_of(&s, 1), before, "the safe answer has the focus");
    s.tap(45, 303);
    s.keys(&[Key::Right, Key::Enter]);
    assert_eq!(lines_of(&s, 1), before + 1);
    // Without a position there is nothing to send.
    s.sys.gps = false;
    s.tap(45, 303);
    s.keys(&[Key::Right, Key::Enter]);
    assert_eq!(lines_of(&s, 1), before + 1);
}

#[test]
fn a_channel_is_left_after_a_question() {
    let mut s = Stage::new();
    s.open(Id::Nodes, 2);
    let count = s.sys.channels();
    s.keys(&[Key::Down, Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Channel);
    s.tap(212, 303);
    s.keys(&[Key::Right, Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Nodes);
    assert_eq!(s.sys.channels(), count - 1);
}

#[test]
fn a_number_is_typed_and_called() {
    let mut s = Stage::new();
    s.sys.modem = true;
    s.open(Id::Phone, 0);
    s.type_text("+44 555 016");
    // The last digit with the finger.
    s.tap(195, 125);
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::InCall);
    assert_eq!(s.sys.call().unwrap().number, "+44 555 0163");
    s.tap(120, 265);
    assert!(s.sys.call().is_none());
    assert_eq!(s.shell.screen(), Id::Phone);
}

#[test]
fn files_go_down_and_up_and_come_back_from_the_trash() {
    let mut s = Stage::new();
    s.open(Id::Files, 0);
    let count = s.sys.files();
    s.keys(&[Key::Down, Key::Down, Key::Command('T')]);
    assert_eq!(s.sys.files(), count - 1);
    s.keys(&[Key::Command('Z')]);
    assert_eq!(s.sys.files(), count);
    s.keys(&[Key::Backspace]);
    assert_eq!((s.shell.screen(), s.sys.folder().is_empty()), (Id::Files, true));
    s.keys(&[Key::Enter]);
    assert_eq!(s.sys.folder(), "Books");
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Books);
}

#[test]
fn the_calculator_goes_on_with_its_result() {
    let mut s = Stage::new();
    s.open(Id::Calculator, 0);
    let top = |s: &Stage| s.sys.tape(0).unwrap().1;
    s.type_text("6*7");
    s.keys(&[Key::Enter]);
    assert!((top(&s) - 42.0).abs() < 1e-9);
    s.type_text("/4=");
    assert!((top(&s) - 10.5).abs() < 1e-9);
    // A mistake stays in the line, and one key takes back one key.
    s.type_text("2*");
    s.keys(&[Key::Enter, Key::Backspace]);
    s.type_text("+1=");
    assert!((top(&s) - 3.0).abs() < 1e-9);
    // M+ on the screen, then MR.
    s.tap(214, 228);
    assert!((s.sys.calc().memory - 3.0).abs() < 1e-9);
    s.tap(214, 250);
    s.type_text("*3=");
    assert!((top(&s) - 9.0).abs() < 1e-9);
}

#[test]
fn alarms_are_switched_by_key_and_finger_and_moved() {
    let mut s = Stage::new();
    s.open(Id::Clock, 1);
    let on = s.sys.wake(0).unwrap().on;
    s.keys(&[Key::Down, Key::Up, Key::Char(' ')]);
    assert_eq!(s.sys.wake(0).unwrap().on, !on);
    s.tap(218, 48 + 22);
    assert_eq!(s.sys.wake(0).unwrap().on, on);
    assert_eq!(s.shell.sheet(), None, "the switch does not open the alarm");
    s.tap(100, 48 + 22);
    assert_eq!(s.shell.sheet(), Some(Id::PickTime));
    s.type_text("0615");
    s.keys(&[Key::Enter]);
    assert_eq!(s.sys.wake(0).unwrap().minute, 375);
    // A new one goes to the end and rings tomorrow, for six has passed.
    let count = (0..).take_while(|i| s.sys.wake(*i).is_some()).count();
    s.tap(25, 303);
    s.type_text("600");
    s.keys(&[Key::Enter]);
    let w = s.sys.wake(count).unwrap();
    assert_eq!((w.minute, w.day, w.on), (360, TODAY + 1, true));
}

#[test]
fn timer_and_stopwatch_run_and_stop() {
    let mut s = Stage::new();
    s.open(Id::Clock, 2);
    s.tap(120, 205);
    assert_eq!((s.sys.timer().all, s.sys.timer().running), (180, true));
    assert!(s.shell.due().is_some_and(|d| d <= s.now + 1000));
    s.tap(40, 303);
    assert!(!s.sys.timer().running);
    s.open(Id::Clock, 3);
    let laps = s.sys.stopwatch().laps;
    s.keys(&[Key::Enter]);
    assert!(s.sys.stopwatch().running);
    s.tap(95, 303);
    assert_eq!(s.sys.stopwatch().laps, laps + 1);
}

#[test]
fn music_and_recorder_obey_their_keys() {
    let mut s = Stage::new();
    s.open(Id::Music, 0);
    s.keys(&[Key::Enter, Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Music);
    let paused = s.sys.track().unwrap().paused;
    s.keys(&[Key::Char(' ')]);
    assert_eq!(s.sys.track().unwrap().paused, !paused);
    s.tap(120, 228);
    let t = s.sys.track().unwrap();
    assert!(t.at.abs_diff(t.length / 2) <= 2);
    s.open(Id::Recorder, 0);
    s.tap(40, 303);
    let marks = s.sys.recording().unwrap().marks;
    s.keys(&[Key::Char(' ')]);
    assert_eq!(s.sys.recording().unwrap().marks, marks + 1);
    // It goes on while another app is open.
    s.open(Id::Notes, 0);
    s.open(Id::Recorder, 0);
    s.tap(40, 303);
    assert!(s.sys.recording().is_none());
}

#[test]
fn pages_turn_by_key_and_by_side() {
    let mut s = Stage::new();
    s.open(Id::Books, 0);
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Page);
    let at = s.sys.book_place().page;
    s.keys(&[Key::Char(' ')]);
    s.tap(200, 150);
    assert_eq!(s.sys.book_place().page, at + 2);
    s.tap(30, 150);
    assert_eq!(s.sys.book_place().page, at + 1);
}

#[test]
fn a_picture_is_deleted_and_restored() {
    let mut s = Stage::new();
    s.open(Id::Pictures, 0);
    let count = s.sys.pictures();
    s.keys(&[Key::Down, Key::Right, Key::Enter]);
    assert_eq!(s.shell.grey_area().map(|g| g.1), Some(4));
    s.keys(&[Key::Right]);
    assert_eq!(s.shell.grey_area().map(|g| g.1), Some(5));
    s.keys(&[Key::Backspace]);
    s.tap(80, 303);
    assert_eq!(s.sys.pictures(), count - 1);
    s.keys(&[Key::Command('Z')]);
    assert_eq!(s.sys.pictures(), count);
}

#[test]
fn settings_keep_what_is_chosen_and_security_asks() {
    let mut s = Stage::new();
    s.open(Id::Settings, 0);
    s.tap(100, 40 + 5 * 33);
    assert_eq!(s.shell.screen(), Id::Pin);
    s.type_text("270924");
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::SettingsPage);
    let news = s.sys.pref(Pref::LockNews);
    s.tap(100, 22 + 2 * 33 + 16);
    assert_ne!(s.sys.pref(Pref::LockNews), news);
    // A row with a value opens its choices.
    s.keys(&[Key::Up, Key::Enter, Key::Down, Key::Enter]);
    assert_ne!(s.sys.pref(Pref::LockAfter), 1);
}

#[test]
fn what_nobody_uses_locks_itself() {
    let mut s = Stage::new();
    s.sys.tools.open = [true; 3];
    // The vault after one minute, the screen after five.
    s.open(Id::Clock, 0);
    for (wait, vault, screen) in [(59, true, Id::Clock), (2, false, Id::Clock), (240, false, Id::Lock)] {
        s.now += wait * 1000;
        assert_eq!(s.shell.due().is_some_and(|d| d <= s.now), wait != 59);
        s.shell.tick(&mut s.sys, s.now);
        assert_eq!((s.sys.is_open(Lock::Vault), s.shell.screen()), (vault, screen), "{wait}");
        s.frame();
    }
    let mut s = Stage::new();
    s.sys.set_pref(Pref::LockAfter, 3);
    s.open(Id::Clock, 0);
    s.now += 86_400_000;
    s.shell.tick(&mut s.sys, s.now);
    assert_eq!(s.shell.screen(), Id::Clock);
}

#[test]
fn less_movement_moves_lists_by_pages() {
    let mut s = Stage::new();
    s.sys.set_pref(Pref::LessMovement, 1);
    s.open(Id::Settings, 0);
    let first = *s.frame();
    for y in (150..=250).rev().step_by(10) {
        s.now += 12;
        s.shell.touch(&mut s.sys, &[Point::new(100, y)], s.now);
    }
    s.settle();
    s.now += 1;
    s.shell.touch(&mut s.sys, &[Point::new(100, 150)], s.now);
    // Under the finger the rows stay where they were; only the pressed one
    // is marked.
    let same = first.iter().zip(s.frame().iter()).filter(|(a, b)| a == b).count();
    assert!(same > first.len() * 7 / 8, "{same}");
    s.shell.touch(&mut s.sys, &[], s.now);
    let after = *s.frame();
    s.settle();
    assert!(*s.frame() == after, "nothing slides");
}

#[test]
fn twelve_hours_are_shown_and_typed() {
    use hand_apps::strings::{figures, time};
    for (m, want) in [(0, "12:00a"), (59, "12:59a"), (60, "1:00a"), (720, "12:00p"), (785, "1:05p"), (1439, "11:59p")] {
        assert_eq!(time(m, false), want);
    }
    assert_eq!((figures(785, false).as_str(), time(785, true).as_str()), ("1:05", "13:05"));
}

/// The field grows by a line at the very key that needs it; the first line
/// must not slip out of it then.
#[test]
fn a_growing_message_shows_its_first_line() {
    let mut s = Stage::new();
    s.open(Id::Conversation, 1);
    s.type_text("hello there this is a longer message that needs more than one line");
    // Three lines of 15 pixels, away from the caret.
    let first = |s: &mut Stage| -> Vec<u32> {
        let f = *s.frame();
        (225..245).map(|y| hand_ui::Surface::read(&hand_ui::Panel(&mut { f }), 24, y)).collect()
    };
    let typed = first(&mut s);
    // Opened again, it is shown from its beginning.
    s.keys(&[Key::Home]);
    s.open(Id::Conversation, 1);
    assert_eq!(typed, first(&mut s));
    assert!(typed.iter().any(|r| *r != 0));
}

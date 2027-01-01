//! What each app does, driven by keys, touches and time as on the device.

use hand_apps::scenes::Stage;
use hand_apps::services::*;
use hand_apps::{Id, Notice};
use hand_ui::{Key, Movement, Point, Switch};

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
    s.open(Id::LockSetup, 0);
    s.keys(&[Key::Enter]);
    for pin in ["270924", "1111", "1112", "2222", "2222"] {
        s.type_text(pin);
        s.keys(&[Key::Enter]);
    }
    // Whoever wants no recovery code says so, and then it counts.
    assert_eq!(s.sys.vault.pin, "270924");
    s.keys(&[Key::Down, Key::Right, Key::Enter]);
    assert_eq!((s.sys.vault.pin.as_str(), s.sys.has_recovery()), ("2222", false));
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
        assert_eq!(s.sys.code(1).is_none(), on != 0);
    }
}

#[test]
fn a_copied_password_is_forgotten_after_a_minute() {
    for other in [false, true] {
        let mut s = Stage::new();
        s.sys.vault.open = [true; 3];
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
fn the_switcher_forgets_a_program_that_is_deleted() {
    let mut s = Stage::new();
    let id = s.sys.program(0).unwrap().id;
    s.open(Id::Calculator, 0);
    s.open(Id::RuneApp, id);
    s.open(Id::Clock, 2);
    let last_two = |s: &mut Stage| {
        s.hold(30, 10);
        s.keys(&[Key::Enter]);
        s.shell.screen()
    };
    assert_eq!(last_two(&mut s), Id::RuneApp);
    s.open(Id::Clock, 2);
    s.sys.trash_program(id);
    assert_eq!(last_two(&mut s), Id::Calculator);
}

/// A computer, or another page, may have deleted what an app was left with.
#[test]
fn the_switcher_opens_the_app_when_its_entry_is_gone() {
    type Take = fn(&mut Stage);
    let cases: [(Id, u32, Id, Take); 6] = [
        (Id::NoteEdit, 3, Id::Notes, |s| s.sys.trash(Record::Note, 3)),
        (Id::TaskEdit, 1, Id::Tasks, |s| s.sys.trash(Record::Task, 1)),
        (Id::ContactCard, 4, Id::Contacts, |s| s.sys.trash(Record::Contact, 4)),
        (Id::EventRepeat, 2, Id::Calendar, |s| s.sys.trash(Record::Event, 2)),
        (Id::Code, 1, Id::Projects, |s| s.sys.trash_program(1)),
        (Id::HostEdit, 4, Id::Hosts, |s| {
            s.sys.trash_host(0);
        }),
    ];
    for (id, arg, first, take) in cases {
        // Deleted before the switcher is opened, and while it is.
        for meanwhile in [false, true] {
            let mut s = Stage::new();
            s.open(id, arg);
            s.open(Id::Calculator, 0);
            if !meanwhile {
                take(&mut s);
            }
            s.hold(30, 10);
            assert_eq!(s.shell.sheet(), Some(Id::Switcher));
            if meanwhile {
                take(&mut s);
            }
            s.keys(&[Key::Enter]);
            assert_eq!(s.shell.screen(), first, "{id:?} {meanwhile}");
            s.keys(&[Key::Backspace]);
            assert_eq!(s.shell.screen(), Id::Launcher, "{id:?}");
        }
    }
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
fn installing_is_offered_only_with_a_computer() {
    let picked = |plugged: bool| {
        let mut all = Vec::new();
        for y in (60..260).step_by(12) {
            let mut s = Stage::new();
            s.home();
            (s.sys.plugged, s.sys.battery.charging) = (plugged, false);
            s.keys(&[Key::PowerMenu]);
            s.settle();
            s.tap(120, y);
            all.extend(s.sys.action);
        }
        all.dedup();
        all
    };
    // Switching off asks first.
    assert_eq!(picked(false), [Action::Sleep, Action::Restart]);
    assert_eq!(picked(true), [Action::Sleep, Action::Restart, Action::Install]);
}

#[test]
fn switching_off_asks_first_and_not_on_usb() {
    let asked = |plugged: bool, locked: bool| {
        let mut s = Stage::new();
        s.home();
        if locked {
            s.keys(&[Key::Lock]);
        }
        (s.sys.plugged, s.sys.battery.charging) = (plugged, false);
        s.keys(&[Key::PowerMenu]);
        s.settle();
        let menu = *s.frame();
        // Cancel has the focus; the third line is above it.
        s.keys(&[Key::Up; 2][..if plugged { 2 } else { 1 }]);
        s.keys(&[Key::Enter]);
        s.settle();
        (s, menu)
    };
    let (mut s, menu) = asked(false, false);
    assert!(*s.frame() != menu && s.sys.action.is_none());
    // The safe answer has the focus, and the menu is there again.
    s.keys(&[Key::Enter]);
    assert_eq!((s.shell.sheet(), s.sys.action), (Some(Id::PowerMenu), None));

    // Whoever may restart it may switch it off, so without the PIN too.
    for locked in [false, true] {
        let (mut s, _) = asked(false, locked);
        s.keys(&[Key::Right, Key::Enter]);
        assert_eq!((s.shell.sheet(), s.sys.action), (None, Some(Action::SwitchOff)));
    }

    // Its line does nothing then.
    let (s, _) = asked(true, false);
    assert_eq!((s.shell.sheet(), s.sys.action), (Some(Id::PowerMenu), None));
}

/// Everybody can read it.
#[test]
fn the_page_of_a_device_that_is_off_is_always_the_same() {
    let page = |open: Id| {
        let mut s = Stage::new();
        s.home();
        s.open(open, 0);
        let mut words = *s.frame();
        s.shell.draw_off(&mut hand_ui::Panel(&mut words));
        words
    };
    assert!(page(Id::Notes) == page(Id::Calendar) && page(Id::Notes).iter().any(|w| *w != u32::MAX));
}

/// Nothing happens, and the owner reads why.
#[test]
fn a_refusal_is_shown() {
    let mut s = Stage::new();
    s.home();
    let before = s.frame().to_vec();
    s.shell.notify(&mut s.sys, Notice::Refused("Charger not in a safe state"), s.now);
    assert_ne!(s.frame().to_vec(), before);
}

#[test]
fn setup_never_chooses_a_region_by_itself() {
    let mut s = Stage::new();
    s.sys.vault.style = LockStyle::Off;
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
    // The name, the model, then the PIN.
    s.type_text("2");
    s.keys(&[Key::Enter]);
    assert_eq!(s.sys.mesh_name(), "Heron2");
    s.keys(&[Key::Enter; 2]);
    assert_eq!(s.sys.pref(Pref::Model), 0, "it stays silent unless somebody has read the question");
    s.type_text("4711");
    s.keys(&[Key::Enter]);
    // Its recovery code must be on paper before it counts. No key leads away,
    // and after a rest the same code is there again.
    assert_eq!(s.shell.screen(), Id::Recovery);
    let shown = s.sys.recovery().to_string();
    s.keys(&[Key::Enter, Key::Home]);
    s.switch(Switch::Side);
    s.settle();
    s.keys(&[Key::Char(' ')]);
    s.now += 5_000;
    s.shell.tick(&mut s.sys, s.now);
    s.settle();
    assert_eq!(s.shell.screen(), Id::Recovery);
    assert_eq!(s.sys.recovery().to_string(), shown);
    assert_eq!(s.sys.lock_style(), LockStyle::Off);
    // Back and forth makes a new one.
    s.tap(20, 303);
    assert_eq!((s.shell.screen(), s.sys.recovery().len()), (Id::Setup, 0));
    s.type_text("4711");
    s.keys(&[Key::Enter]);
    s.type_text("a5ge");
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Launcher);
    assert!(s.sys.recovery().is_empty() && s.sys.has_recovery());
    assert_eq!((s.sys.lock_style(), s.sys.vault.pin.as_str()), (LockStyle::Pin, "4711"));
}

/// A new recovery code that nobody has on paper replaces none.
#[test]
fn an_unproven_recovery_code_does_not_count() {
    let mut s = Stage::new();
    for proven in [false, true] {
        s.open(Id::Recovery, 1);
        s.type_text("270924");
        s.keys(&[Key::Enter]);
        assert_eq!(s.sys.recovery().len(), 34);
        if proven {
            s.type_text("a5ge");
            s.keys(&[Key::Enter]);
        } else {
            s.keys(&[Key::Home]);
        }
        assert_ne!(s.shell.screen(), Id::Recovery);
        assert_eq!((s.sys.has_recovery(), s.sys.recovery().len()), (proven, 0));
    }
}

#[test]
fn setup_asks_which_model_it_is() {
    for (ups, model) in [(2, MODEL_AUDIO), (1, MODEL_4G), (0, 0)] {
        let mut s = Stage::new();
        s.open(Id::Setup, 3);
        s.keys(&[Key::Enter]);
        s.keys(&[Key::Up; 2][..ups]);
        s.keys(&[Key::Enter; 2]);
        assert_eq!(s.sys.pref(Pref::Model), model);
    }
    // The settings say the same with the same numbers.
    let rows = &hand_apps::strings::EN.sound;
    let of = |i: i32| rows[6].options()[i as usize];
    assert_eq!([0, MODEL_AUDIO, MODEL_4G].map(of), ["Not known", "Audio", "4G"]);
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
fn the_side_key_on_the_pin_page_does_not_ask_twice() {
    let mut s = Stage::new();
    s.open(Id::Notes, 0);
    for _ in 0..3 {
        s.keys(&[Key::Lock]);
        assert_eq!(s.shell.screen(), Id::Lock);
        s.keys(&[Key::Char(' ')]);
        assert_eq!(s.shell.screen(), Id::Pin);
    }
    s.type_text("270924");
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Notes);
}

/// Rune takes the whole device along: after the start there is the lock, and
/// the page about it must not lead past that.
#[test]
fn a_crash_waits_for_the_lock() {
    let mut s = Stage::new();
    s.home();
    s.keys(&[Key::Lock]);
    s.sys.fail();
    s.shell.notify(&mut s.sys, Notice::Crashed, s.now);
    s.settle();
    assert_eq!(s.shell.screen(), Id::Lock);
    s.keys(&[Key::Char(' ')]);
    s.settle();
    assert_eq!(s.shell.screen(), Id::Pin);
    s.type_text("270924");
    s.keys(&[Key::Enter]);
    s.settle();
    assert_eq!(s.shell.screen(), Id::Crash);
}

#[test]
fn a_store_that_cannot_be_read_is_told() {
    let mut s = Stage::new();
    s.home();
    s.sys.fail();
    let app = {
        s.open(Id::Crash, 0);
        *s.frame()
    };
    s.sys.tools.crash.as_mut().unwrap().damage = Damage::NoStore;
    s.open(Id::Crash, 0);
    assert!(*s.frame() != app);
    // There is nothing to open again.
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Launcher);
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
fn how_much_room_is_left_is_said_when_it_gets_short() {
    let mut s = Stage::new();
    let post = s.sys.write_to("", "Nora Finch").unwrap();
    // One of the mesh, and one by Reticulum.
    for (chat, soon) in [(1, 100), (post, 3896)] {
        s.open(Id::Conversation, chat);
        let room = s.sys.limit(chat);
        let d = s.sys.draft(chat).unwrap();
        d.splice(0..0, &"x".repeat(soon - 1));
        s.open(Id::Conversation, chat);
        assert!(!s.says("left"), "{room}");
        s.type_text("y");
        assert!(s.says("left"), "{room}");
    }
}

#[test]
fn a_long_message_is_read_like_a_note() {
    let mut s = Stage::new();
    let chat = s.sys.write_to("", "Nora Finch").unwrap();
    let text: String = (0..500).map(|i| format!("word{i} ")).collect();
    let now = s.sys.now.moment();
    s.sys.comms.write_long(chat, &text, now, None);
    s.open(Id::Conversation, chat);
    s.tap(60, 120);
    assert_eq!(s.shell.screen(), Id::Letter);
    let top = *s.frame();
    s.swipe(Point::new(120, 250), Point::new(120, 60));
    assert!(*s.frame() != top, "it scrolls");
    // Nothing that is typed or pasted changes it, and all of it can be marked.
    for k in [Key::Char('x'), Key::Enter, Key::Command('X'), Key::Command('V'), Key::Command('Z')] {
        s.keys(&[k]);
        assert_eq!((s.shell.screen(), s.sys.letter(1).unwrap().text()), (Id::Letter, text.as_str()), "{k:?}");
    }
    s.keys(&[Key::Backspace]);
    assert_eq!(s.shell.screen(), Id::Conversation);
    // With keys alone. A page of it at once is too much to copy, as in a note.
    s.keys(&[Key::Command('O'), Key::Command('A'), Key::Command('C')]);
    assert!(s.shell.screen() == Id::Letter && s.says("Too long at once"));
    let text = &text[..1500];
    s.sys.comms.write_long(chat, text, now, None);
    s.open(Id::Letter, 1);
    s.keys(&[Key::Command('A'), Key::Command('C')]);
    s.open(Id::Conversation, chat);
    s.keys(&[Key::Command('V')]);
    assert_eq!(s.sys.draft(chat).unwrap().text(), text);
    // Gone with its conversation, also while somebody reads it.
    s.open(Id::Letter, 1);
    assert_eq!(s.shell.screen(), Id::Letter);
    s.sys.delete_chat(chat);
    s.shell.notify(&mut s.sys, Notice::Changed, s.now);
    assert_ne!(s.shell.screen(), Id::Letter);
}

#[test]
fn what_did_not_arrive_goes_again_by_the_owners_word() {
    let mut s = Stage::new();
    let chat = s.sys.write_to("", "Nora Finch").unwrap();
    let at = s.sys.now.moment();
    let words = [
        (Delivery::Failed, "Not delivered"),
        (Delivery::Refused, "Not accepted there"),
        (Delivery::Demanding, "They ask for too much work"),
        (Delivery::Unanswered, "No answer for a day"),
    ];
    for (n, (why, says)) in words.into_iter().enumerate() {
        s.sys.comms.say(chat, "Is the hut open?", at, why);
        s.open(Id::Conversation, chat);
        assert!(s.says(says), "{says}");
        s.keys(&[Key::Command('R')]);
        assert_eq!(s.sys.message(chat, 0).unwrap().delivery, Some(Delivery::Waiting));
        assert_eq!((lines_of(&s, chat), s.sys.draft(chat).unwrap().text()), (n + 1, ""), "the same one, not another");
        // Nothing more to send.
        s.keys(&[Key::Command('R')]);
        assert_eq!(lines_of(&s, chat), n + 1);
    }
}

/// The radio only listens, and messages go over the Wi-Fi.
#[test]
fn nothing_is_written_to_a_mesh_that_only_listens() {
    let mut s = Stage::new();
    s.sys.comms.listens = true;
    s.sys.gps = true;
    s.open(Id::Conversation, 1);
    let before = lines_of(&s, 1);
    s.type_text("On my way");
    s.switch(Switch::Shift);
    s.switch(Switch::Enter);
    // Where the button to send is, and that for the position.
    s.tap(218, 268);
    s.tap(45, 303);
    s.keys(&[Key::Right, Key::Enter]);
    assert_eq!((lines_of(&s, 1), s.sys.draft(1).is_none()), (before, true));
}

#[test]
fn a_server_is_entered_and_somebody_written_to() {
    let mut s = Stage::new();
    s.sys.comms.listens = true;
    s.open(Id::Post, 0);
    s.type_text("rns.example.org");
    assert!(s.sys.post().server.is_empty(), "half a name is nobody's server");
    // The switch asks for an address of our own first.
    s.tap(210, 38);
    assert!(!s.sys.post().on);
    s.sys.make_identity();
    s.tap(210, 38);
    let p = s.sys.post();
    assert_eq!((p.on, p.server.as_str(), p.port), (true, "rns.example.org", 4242));
    s.keys(&[Key::Command('N')]);
    s.type_text("9f3a21c4 d0010203 04050607 0809abc");
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::WriteTo, "a digit is missing");
    s.type_text("d");
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Conversation);
    s.type_text("Hello");
    s.tap(218, 268);
    assert_eq!((lines_of(&s, 6), s.sys.message(6, 0).unwrap().text.as_str()), (1, "Hello"));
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
    // The second book in it, not a list of books; and back to the files.
    s.keys(&[Key::Down, Key::Enter]);
    assert_eq!((s.shell.screen(), s.sys.book_title().as_str()), (Id::Page, "Knots for Cold Hands"));
    s.keys(&[Key::Command('C'), Key::Enter]);
    assert_eq!((s.shell.screen(), s.sys.book_title().as_str()), (Id::Page, "Knots for Cold Hands"));
    s.keys(&[Key::Backspace]);
    assert_eq!((s.shell.screen(), &*s.sys.folder()), (Id::Files, "Books"));
}

#[test]
fn files_are_copied_moved_and_renamed() {
    let names = |s: &Stage| (0..).map_while(|i| s.sys.file(i)).map(|f| f.name.to_string()).collect::<Vec<_>>();
    let mut s = Stage::new();
    s.open(Id::Files, 0);
    // A copy, by keys, to the folder above.
    s.keys(&[Key::Down, Key::Down, Key::Command('C'), Key::Backspace, Key::Command('V')]);
    assert!(names(&s).contains(&"ferrow.hmap".into()) && s.sys.carried().is_none());
    // A move, by touch: the menu of a row, a folder, the button.
    let last = names(&s).len() as i32 - 1;
    s.hold(100, 60 + 30 * last);
    s.keys(&[Key::Backspace, Key::Command('X')]);
    assert!(s.sys.carried().is_some_and(|c| !c.copy));
    s.tap(100, 60);
    assert_eq!(&*s.sys.folder(), "Books");
    s.tap(40, 303);
    assert_eq!((names(&s).len(), s.sys.carried()), (3, None));
    // Thought better of it.
    s.keys(&[Key::Command('X'), Key::Command('X')]);
    assert_eq!((s.sys.carried(), names(&s).len()), (None, 3));

    // A folder does not go into itself.
    s.keys(&[Key::Backspace, Key::Command('X'), Key::Enter, Key::Command('V')]);
    assert!(s.sys.carried().is_some());
    s.keys(&[Key::Command('X')]);

    // Names: one that is taken, one with a stroke, a good one.
    s.keys(&[Key::Down, Key::Command('E')]);
    assert_eq!(s.shell.sheet(), Some(Id::Rename));
    s.keys(&[Key::Backspace; 5]);
    s.type_text("a/b");
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.sheet(), Some(Id::Rename));
    s.keys(&[Key::Backspace; 3]);
    s.type_text("ferrow.hmap");
    s.keys(&[Key::Enter]);
    assert!(names(&s).contains(&"ferrow.hmap.txt".into()), "{:?}", names(&s));
    s.keys(&[Key::Command('N')]);
    s.type_text("ferrow.hmap");
    s.keys(&[Key::Enter]);
    assert_eq!((s.shell.sheet(), names(&s).len()), (Some(Id::Rename), 3));
    s.type_text("s");
    s.keys(&[Key::Enter]);
    assert_eq!((s.shell.sheet(), names(&s).len()), (None, 4));
}

/// Into the store inside goes nothing, and nothing there is changed.
#[test]
fn the_store_inside_stays_as_it_is() {
    let mut s = Stage::new();
    s.open(Id::Files, 0);
    s.keys(&[Key::Command('X')]);
    s.sys.use_card(false);
    let before = (0..).map_while(|i| s.sys.file(i)).count();
    s.keys(&[Key::Command('V')]);
    for c in ['C', 'X', 'E', 'T', 'N', 'V'] {
        s.keys(&[Key::Command(c)]);
        assert_eq!((s.shell.sheet(), (0..).map_while(|i| s.sys.file(i)).count()), (None, before), "{c}");
    }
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
    assert_eq!(s.shell.screen(), Id::WakeEdit);
    s.tap(100, 76);
    assert_eq!(s.shell.sheet(), Some(Id::PickTime));
    s.type_text("0615");
    s.keys(&[Key::Enter]);
    assert_eq!(s.sys.wake(0).unwrap().minute, 375);
    s.tap(30, 303);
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

fn row_of(s: &Stage, shelf: Shelf, i: usize) -> String {
    s.sys.shelf_row(shelf, i).unwrap().title.to_string()
}

#[test]
fn music_is_found_by_keys_and_by_touch() {
    // An album from its row, by key and by touch.
    let mut s = Stage::new();
    s.open(Id::Library, 0);
    s.keys(&[Key::Down, Key::Enter]);
    assert_eq!(s.sys.track().unwrap().album.as_str(), "Night Ferry");
    s.open(Id::Library, 0);
    s.tap(80, 22 + 33 * 2 + 16);
    assert_eq!(s.sys.track().unwrap().album.as_str(), "Peat and Salt");
    // The songs of the album that is chosen, and one of them.
    s.open(Id::Library, 0);
    s.keys(&[Key::Down, Key::Command('O')]);
    assert_eq!(s.shell.screen(), Id::Shelf);
    s.keys(&[Key::Down, Key::Down, Key::Enter]);
    let t = s.sys.track().unwrap();
    assert_eq!((s.shell.screen(), t.album.as_str(), t.place), (Id::Music, "Night Ferry", 3));
    // Back from there is the library.
    s.keys(&[Key::Backspace]);
    assert_eq!(s.shell.screen(), Id::Library);

    // By artist: albums, then an album's songs, all by touch.
    s.open(Id::Library, 0);
    s.tap(200, 303);
    s.tap(160, 220);
    s.tap(80, 22 + 33 + 16);
    assert_eq!(s.shell.screen(), Id::Shelf);
    assert_eq!(row_of(&s, Shelf::AlbumsOf(1), 1), "Peat and Salt");
    s.tap(80, 22 + 33 + 16);
    assert_eq!(s.sys.track().unwrap().album.as_str(), "Peat and Salt");

    // Shuffle from the bar, and back in order from the menu of the player.
    s.open(Id::Library, 0);
    s.tap(100, 303);
    assert!(s.sys.shuffled());
    s.open(Id::Music, 0);
    s.keys(&[Key::Command('S')]);
    assert!(!s.sys.shuffled());
    // Repeat has three ways.
    for again in [Again::All, Again::One, Again::Off] {
        s.tap(220, 303);
        assert_eq!(s.sys.track().unwrap().again, again);
    }
}

#[test]
fn the_library_says_how_far_it_is() {
    let mut s = Stage::new();
    s.sys.media.collection = Collection::Looking(214);
    s.open(Id::Library, 0);
    s.keys(&[Key::Enter]);
    assert_eq!(s.sys.media.collection, Collection::Stopped);
    s.keys(&[Key::Enter]);
    assert_eq!(s.sys.media.collection, Collection::Looking(214));
    s.sys.media.collection = Collection::Sorting(3);
    s.tap(120, 227);
    assert_eq!(s.sys.media.collection, Collection::Stopped);
    s.tap(120, 218);
    assert_eq!(s.sys.media.collection, Collection::Looking(214));
    // Nothing can be played by then, and the bar says so instead of doing it.
    s.tap(30, 303);
    assert_eq!((s.shell.screen(), s.sys.track()), (Id::Library, None));
    // Again, with a library there: from the menu.
    s.sys.media.collection = Collection::Ready;
    s.keys(&[Key::Command('R')]);
    assert_eq!(s.sys.media.collection, Collection::Looking(214));
    s.sys.card = false;
    s.keys(&[Key::Command('R'), Key::Enter]);
    assert_eq!(s.sys.media.collection, Collection::Looking(214), "there is no card to look at");
}

/// What the packet's picture of a toast shows cannot be read back, so this
/// compares with the same screen without one.
#[test]
fn the_player_says_what_went_wrong_once() {
    let mut s = Stage::new();
    s.sys.media.play();
    s.open(Id::Music, 0);
    let before = *s.frame();
    s.sys.media.trouble = Some((MusicFault::Damaged, "Reeds"));
    s.shell.notify(&mut s.sys, Notice::Changed, s.now);
    assert!(*s.frame() != before);
    assert_eq!(s.sys.media.trouble, None);
    s.now += 5000;
    s.settle();
    assert!(*s.frame() == before);
}

#[test]
fn files_and_recordings_are_played() {
    let mut s = Stage::new();
    s.open(Id::Recorder, 0);
    s.keys(&[Key::Command('P')]);
    assert_eq!((s.shell.screen(), s.sys.track().unwrap().title.as_str()), (Id::Music, "Gate antenna"));

    // Where nothing makes sound, no empty player opens.
    let mut s = Stage::new();
    s.sys.modem = true;
    s.open(Id::Recorder, 0);
    s.keys(&[Key::Command('P')]);
    assert_eq!((s.shell.screen(), s.sys.track().is_none()), (Id::Recorder, true));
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
    s.tap(100, 40 + 6 * 33);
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
    s.sys.vault.open = [true; 3];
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

/// The interface as the firmware runs it, at a finger's pace: a report every
/// 12 ms and a panel that takes a picture every 33 ms. How many pictures a
/// finger's way costs, down to rest; the last one shows how things are.
fn pictures(s: &mut Stage, way: &[Point]) -> usize {
    s.settle();
    s.now += 1000;
    let (mut count, mut last, mut shown) = (0, 0, *s.frame());
    s.shell.take_dirty();
    let mut reports = way.iter().map(|p| vec![*p]).chain([vec![]]);
    let end = s.now + 3000;
    let mut next = s.now;
    while s.now < end {
        if s.now >= next
            && let Some(r) = reports.next()
        {
            s.shell.touch(&mut s.sys, &r, s.now);
            next = s.now + 12;
        }
        if s.shell.due().is_some_and(|d| d <= s.now) {
            s.shell.tick(&mut s.sys, s.now);
        }
        // The panel may be busy; what is asked for waits.
        if s.now >= last + 33 && s.now >= s.shell.next_picture(false, last) && s.shell.take_dirty() {
            // The panel does nothing for a picture like the one before.
            count += usize::from(*s.frame() != shown);
            shown = *s.frame();
            last = s.now;
        }
        s.now += 1;
    }
    assert!(!s.shell.take_dirty());
    assert!(shown == *s.frame(), "the last picture is an old one");
    count
}

/// One setting with two rows.
#[test]
fn movement_and_less_movement_are_one_setting() {
    const DISPLAY: u32 = 1;
    const ACCESS: u32 = 9;
    let mut s = Stage::new();
    let choose = |s: &mut Stage, down: usize| {
        s.open(Id::SettingsPage, DISPLAY);
        s.keys(&[Key::Down, Key::Down, Key::Down, Key::Enter]);
        s.keys(&[Key::Up, Key::Up]);
        s.keys(&vec![Key::Down; down]);
        s.keys(&[Key::Enter]);
        movement(&s.sys)
    };
    let turn = |s: &mut Stage| {
        s.open(Id::SettingsPage, ACCESS);
        s.keys(&[Key::Down, Key::Enter]);
        movement(&s.sys)
    };
    assert_eq!(movement(&s.sys), Movement::Full);
    assert_eq!(choose(&mut s, 1), Movement::Half);
    assert_eq!(choose(&mut s, 2), Movement::Pages);
    // The switch shows it, and leads back to the pace from before.
    assert_eq!(turn(&mut s), Movement::Half);
    assert_eq!(turn(&mut s), Movement::Pages);
    assert_eq!(choose(&mut s, 0), Movement::Full);
    assert_eq!(turn(&mut s), Movement::Pages);
    assert_eq!(turn(&mut s), Movement::Full);
}

#[test]
fn less_movement_takes_fewer_pictures() {
    let mut all = Vec::new();
    for (less, pace) in [(0, 0), (0, 1), (1, 0)] {
        let mut s = Stage::new();
        s.sys.set_pref(Pref::LessMovement, less);
        s.sys.set_pref(Pref::Movement, pace);
        // Half a second up the list, a slow way that ends without a swing, and
        // one that comes back to where it began.
        s.open(Id::Licences, 0);
        let up: Vec<_> = (0..42).map(|i| Point::new(100, 250 - 4 * i)).collect();
        let swipe = pictures(&mut s, &up);
        let slow: Vec<_> = (0..42).map(|i| Point::new(100, 200 - (2 * i).min(50))).collect();
        let slow = pictures(&mut s, &slow);
        let turned = s.shell.screen();
        let before = *s.frame();
        let back: Vec<_> = (0..40).map(|i: i32| Point::new(100, 150 + 3 * (20 - (i - 20).abs()))).collect();
        pictures(&mut s, &back);
        assert!(less == 0 || before == *s.frame(), "a finger that came back turned a page");
        assert_eq!(turned, Id::Licences);
        // A menu.
        s.open(Id::Notes, 0);
        let menu = pictures(&mut s, &[Point::new(20, 10)]);
        all.push([swipe, slow, menu]);
    }
    println!("pictures for a swipe, a slow pull, a menu: {all:?}");
    let [full, half, pages] = all[..] else { panic!() };
    assert!(half[0] * 5 <= full[0] * 3 && pages[0] <= 4, "{all:?}");
    assert!(half[1] < full[1] && pages[1] <= 4);
    assert!(pages[2] < full[2] && half[2] < full[2]);
}

/// Whatever is longer than the screen turns by a page, once the finger lifts.
#[test]
fn less_movement_turns_pages_everywhere() {
    for (id, arg) in [(Id::Licences, 0), (Id::Conversation, 0), (Id::Licence, 1), (Id::RefPage, 0), (Id::Maps, 0)] {
        let mut s = Stage::new();
        s.sys.set_pref(Pref::LessMovement, 1);
        if id == Id::RefPage {
            // A page of the reference is laid out where programs are.
            let memory = Box::leak(Box::new(hand_apps::bench::Memory::new()));
            s.sys.rune.desk = hand_apps::fake::rune::Desk::new(memory).map(|d| Box::leak(Box::new(d)));
        }
        let is_long = |s: &mut Stage, arg| {
            s.open(id, arg);
            let top = *s.frame();
            s.keys(&[Key::PageDown]);
            *s.frame() != top
        };
        // Most pages of the reference are short.
        let arg = if id == Id::RefPage { (0..300).find(|a| is_long(&mut s, *a)).unwrap() } else { arg };
        s.open(id, arg);
        for _ in 0..if id == Id::Conversation { 9 } else { 0 } {
            s.type_text("one more");
            s.switch(Switch::Shift);
            s.switch(Switch::Enter);
        }
        s.settle();
        // The newest message is at the bottom, so there the way is down.
        let sign = if id == Id::Conversation { -1 } else { 1 };
        let y = |i: i32| 150 + sign * (40 - 5 * i);
        s.shell.touch(&mut s.sys, &[Point::new(120, y(0))], s.now);
        s.now += 12;
        s.shell.touch(&mut s.sys, &[Point::new(120, y(3))], s.now);
        s.now += 100;
        let first = *s.frame();
        for i in 4..=16 {
            s.now += 20;
            s.shell.touch(&mut s.sys, &[Point::new(120, y(i))], s.now);
            assert!(*s.frame() == first, "{id:?} follows the finger");
        }
        s.shell.touch(&mut s.sys, &[], s.now);
        let after = *s.frame();
        assert!(after != first, "{id:?} does not move");
        s.settle();
        assert!(*s.frame() == after, "{id:?} slides");
    }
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

/// Whoever forgot the PIN gets back in from the locked device with the
/// paper alone, at once, and without passing the launcher before.
#[test]
fn the_recovery_code_opens_the_locked_device() {
    let mut s = Stage::new();
    s.sys.make_recovery("270924");
    s.sys.end_check();
    assert!(s.sys.confirm_recovery());
    s.sys.forget_recovery();
    s.home();
    s.switch(Switch::Side);
    s.keys(&[Key::Char(' ')]);
    assert_eq!(s.shell.screen(), Id::Pin);
    s.keys(&[Key::Command('R')]);
    assert_eq!(s.shell.screen(), Id::Pin, "it is offered after a wrong try only");
    for _ in 0..4 {
        s.type_text("0000");
        s.keys(&[Key::Enter]);
    }
    s.keys(&[Key::Command('R')]);
    assert_eq!(s.shell.screen(), Id::Recover);
    s.keys(&[Key::Home]);
    assert_eq!(s.shell.screen(), Id::Recover);
    s.type_text("k7qm 2xrb v4tn h3wd 9pzc l6fj a5gf");
    for right in [false, true] {
        s.keys(&[Key::Enter]);
        for _ in 0..2 {
            s.type_text("8642");
            s.keys(&[Key::Enter]);
        }
        assert_eq!(s.sys.is_open(Lock::Device), right);
        s.keys(&[Key::Backspace]);
        s.type_text("e");
    }
    assert_eq!(s.shell.screen(), Id::Launcher);
    assert_eq!(s.sys.vault.pin, "8642");
}

/// The comparison takes a second on the device. Nothing may be answered
/// before, and nothing twice.
#[test]
fn a_slow_answer_opens_later() {
    let mut s = Stage::new();
    s.open(Id::Vault, 0);
    s.keys(&[Key::Enter]);
    s.sys.vault.slow = true;
    s.type_text("270924");
    s.keys(&[Key::Enter]);
    assert_eq!((s.shell.screen(), s.sys.check()), (Id::Pin, Check::Busy));
    s.keys(&[Key::Enter]);
    s.shell.notify(&mut s.sys, Notice::Changed, s.now);
    assert_eq!(s.shell.screen(), Id::Pin);
    s.sys.vault.check = Check::Right;
    s.shell.notify(&mut s.sys, Notice::Changed, s.now);
    assert_eq!((s.shell.screen(), s.sys.check()), (Id::Vault, Check::None));
}

/// The passphrase that the device made must be typed off the screen; one of
/// one's own twice.
#[test]
fn a_passphrase_replaces_the_pin() {
    let mut s = Stage::new();
    s.open(Id::LockSetup, 0);
    s.keys(&[Key::Down, Key::Enter]);
    s.type_text("270924");
    s.keys(&[Key::Enter]);
    s.type_text("harbour lantern copper");
    s.keys(&[Key::Enter]);
    assert_eq!(s.sys.lock_style(), LockStyle::Pin);
    s.type_text(" meadow violin thunder");
    s.keys(&[Key::Enter]);
    // Without a recovery code there is an offer of one, and the phrase waits
    // for it.
    s.keys(&[Key::Enter]);
    assert_eq!((s.shell.screen(), s.sys.lock_style()), (Id::Recovery, LockStyle::Pin));
    s.type_text("a5ge");
    s.keys(&[Key::Enter]);
    assert_eq!((s.sys.lock_style(), s.sys.has_recovery()), (LockStyle::Phrase, true));
    // The field takes the phrase like the pad took the digits.
    s.sys.close(Lock::Vault);
    s.open(Id::Pin, 1);
    s.type_text("harbour lantern copper meadow violin thunder");
    s.keys(&[Key::Enter]);
    assert!(s.sys.is_open(Lock::Vault));
}

/// A new login by keys alone, with a made password; the lock comes while a
/// second one is being typed.
#[test]
fn a_login_is_kept_even_if_the_vault_locks() {
    let mut s = Stage::new();
    s.sys.vault.open = [true; 3];
    s.open(Id::Vault, 1);
    let before = s.sys.secrets(1);
    s.keys(&[Key::Command('N')]);
    s.type_text("Library");
    s.keys(&[Key::Down]);
    s.type_text("heron");
    s.keys(&[Key::Down, Key::Right, Key::Enter]);
    assert_eq!(s.shell.sheet(), Some(Id::Generate));
    s.settle();
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.sheet(), None);
    s.switch(Switch::Side);
    assert!(!s.sys.is_open(Lock::Vault));
    s.sys.vault.open = [true; 3];
    assert_eq!(s.sys.secrets(1), before + 1);
    let new = (0..).map_while(|i| s.sys.secret(1, i)).find(|e| e.title == "Library").unwrap();
    let mut password: hand_ui::Str<64> = hand_ui::Str::new();
    s.sys.reveal(new.id, Piece::Password, &mut password);
    assert_eq!((new.sub.as_str(), password.len()), ("heron", 20));
}

/// An empty new entry leaves nothing behind, and a password that was copied
/// or typed is gone with the lock.
#[test]
fn the_lock_forgets_what_was_copied() {
    let mut s = Stage::new();
    s.sys.vault.open = [true; 3];
    s.open(Id::Vault, 1);
    let before = s.sys.secrets(1);
    s.keys(&[Key::Command('N'), Key::Home]);
    assert_eq!(s.sys.secrets(1), before);
    s.open(Id::Vault, 0);
    s.keys(&[Key::Enter]);
    s.switch(Switch::Side);
    s.sys.vault.open = [true; 3];
    s.keys(&[Key::Char(' ')]);
    s.open(Id::NoteEdit, 0);
    let text = s.sys.text_of(0).to_string();
    s.keys(&[Key::Command('V')]);
    assert_eq!(s.sys.text_of(0), text);
}

#[test]
fn a_host_is_added_changed_and_deleted() {
    let mut s = Stage::new();
    s.sys.vault.open = [true; 3];
    s.open(Id::Hosts, 0);
    s.keys(&[Key::Command('N')]);
    s.type_text("shed");
    s.keys(&[Key::Down]);
    s.type_text("shed.example.org");
    s.keys(&[Key::Down, Key::Down]);
    s.type_text("sam");
    s.keys(&[Key::Home]);
    let h = s.sys.host_form(4).unwrap();
    assert_eq!((h.name.as_str(), h.address.as_str(), h.port, h.user.as_str()), ("shed", "shed.example.org", 22, "sam"));
    s.open(Id::Hosts, 0);
    s.keys(&[Key::Down; 4]);
    s.keys(&[Key::Command('E'), Key::Command('T')]);
    // There is no trash for the key that it had, so this is asked.
    assert_eq!((s.shell.screen(), s.sys.host_form(4)), (Id::HostEdit, Some(h)));
    s.keys(&[Key::Right, Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Hosts);
    assert!(s.sys.host_form(4).is_none());
    s.keys(&[Key::Command('Z')]);
    assert_eq!(s.sys.host_form(4), Some(h));
}

/// A host whose address is not known yet is kept and says what it lacks; one
/// without a word is not.
#[test]
fn a_host_without_an_address_is_kept() {
    let mut s = Stage::new();
    let hosts = |s: &Stage| (0..).take_while(|i| s.sys.host_form(*i).is_some()).count();
    let all = hosts(&s);
    s.open(Id::Hosts, 0);
    s.keys(&[Key::Command('N')]);
    s.type_text("shed");
    s.keys(&[Key::Home]);
    assert_eq!(hosts(&s), all + 1);
    s.open(Id::Hosts, 0);
    s.keys(&[Key::Down; 4]);
    s.keys(&[Key::Enter]);
    // Not to nowhere, but to where the address is typed.
    assert_eq!((s.shell.screen(), s.sys.host_in_use()), (Id::HostEdit, Stage::new().sys.host_in_use()));
    s.keys(&[Key::Backspace; 4]);
    s.now += 1_000;
    s.keys(&[Key::Home]);
    assert_eq!(hosts(&s), all);
}

/// An open shell is one step from the launcher, and a lost one is one key
/// from being open again.
#[test]
fn the_way_back_to_a_shell_is_short() {
    let mut s = Stage::new();
    s.sys.connect(1);
    s.sys.link = Link::Open;
    launch(&mut s, "te");
    assert_eq!(s.shell.screen(), Id::Terminal);
    s.sys.link = Link::Closed("The line broke".into());
    s.shell.notify(&mut s.sys, Notice::Changed, s.now);
    s.type_text("x");
    assert!(matches!(s.sys.link, Link::Closed(_)) && s.sys.typed.is_empty());
    s.keys(&[Key::Enter]);
    assert_eq!((s.shell.screen(), s.sys.link), (Id::Terminal, Link::Open));
}

/// Menus and questions stand upright for whoever holds the device sideways,
/// and a finger finds them there.
#[test]
fn what_lies_over_the_sideways_terminal_is_sideways_too() {
    let mut s = Stage::new();
    s.sys.connect(1);
    s.sys.link = Link::Open;
    s.open(Id::Terminal, 0);
    s.keys(&[Key::Command('W')]);
    s.keys(&[Key::Menu]);
    s.settle();
    assert!(s.sys.console_size().0 > 50);
    // It stands in the lower left corner, seen sideways; its first item turns
    // the picture back.
    s.tap(35, 290);
    assert!(s.sys.console_size().0 < 50);
}

#[test]
fn a_finger_marks_text_and_copies_it() {
    let mut s = Stage::new();
    s.sys.connect(1);
    s.sys.link = Link::Open;
    s.open(Id::Terminal, 0);
    s.hold(60, 120);
    assert!(s.sys.marked.is_some());
    s.open(Id::NoteEdit, 0);
    let text = s.sys.text_of(0).len();
    s.keys(&[Key::Command('V')]);
    assert_eq!(s.sys.text_of(0).len(), text + "marked".len());
}

/// From one day on it is another event.
#[test]
fn a_series_is_changed_from_one_day_on() {
    let mut s = Stage::new();
    let day = TODAY + 7;
    s.open(Id::Calendar, day.cast_unsigned());
    s.tap(130, 90);
    assert!(s.says("From Thu 31 Dec on"));
    s.keys(&[Key::Down, Key::Down, Key::Enter]);
    assert_eq!(s.shell.screen(), Id::EventEdit);
    s.type_text(" by phone");
    for (at, name) in [(0, "Stand-up call"), (7, "Stand-up call by phone"), (14, "Stand-up call by phone")] {
        assert_eq!(titles_on(&s, TODAY + at)[0], name);
    }
    // One from elsewhere, by a rule that nobody here can follow.
    let id = s.sys.event(day, 0).unwrap().id;
    let t = s.sys.times(id).unwrap();
    s.sys.set_times(id, Times { repeat: Repeat::Other, ..t });
    s.open(Id::Calendar, day.cast_unsigned());
    s.tap(130, 90);
    s.keys(&[Key::Down, Key::Down, Key::Enter]);
    assert!(s.shell.screen() == Id::Calendar && s.says("It could not be stored"));
}

/// Their places are what is kept in flash.
#[test]
fn settings_are_numbered_in_order() {
    assert!(Pref::ALL.iter().enumerate().all(|(i, p)| *p as usize == i));
}

/// An event that repeats asks which one is meant, and leaves the others.
#[test]
fn one_of_a_series_is_changed_or_left_out() {
    let mut s = Stage::new();
    // "Stand-up call", each Thursday.
    let day = TODAY + 7;
    let names = |s: &Stage, d: i32| (0..).map_while(|i| s.sys.event(d, i)).map(|e| e.title).collect::<Vec<_>>();
    assert_eq!(names(&s, day), ["Stand-up call"]);
    s.open(Id::Calendar, day.cast_unsigned());
    let open = |s: &mut Stage, choice: usize| {
        s.tap(130, 90);
        assert_eq!(s.shell.screen(), Id::Calendar);
        s.keys(&[Key::Down; 4][..choice]);
        s.keys(&[Key::Enter]);
    };
    open(&mut s, 1);
    assert_eq!(s.shell.screen(), Id::EventEdit);
    s.type_text(" by phone");
    assert_eq!(names(&s, day), ["Stand-up call by phone"]);
    assert_eq!(names(&s, day + 7), ["Stand-up call"]);
    s.open(Id::Calendar, (day + 7).cast_unsigned());
    open(&mut s, 3);
    assert!(names(&s, day + 7).is_empty());
    assert_eq!(names(&s, day + 14).len(), 1);
    s.keys(&[Key::Command('Z')]);
    assert_eq!(names(&s, day + 7).len(), 1);
    open(&mut s, 0);
    assert_eq!(s.shell.screen(), Id::EventEdit);
    s.type_text("s");
    assert_eq!(names(&s, day + 14), ["Stand-up calls"]);
}

#[test]
fn an_event_has_up_to_four_alarms() {
    let mut s = Stage::new();
    let id = s.sys.add(Record::Event, Moment { day: TODAY, minute: 600 });
    s.open(Id::EventEdit, id);
    let choose = |s: &mut Stage, line: usize| {
        s.tap(100, 160);
        // From the top of the list, wherever the mark was.
        s.keys(&[Key::Up; 9]);
        s.keys(&[Key::Down; 9][..line]);
        s.keys(&[Key::Enter]);
        s.sys.times(id).unwrap().alarms
    };
    assert_eq!(choose(&mut s, 6).as_slice(), [1440]);
    assert_eq!(choose(&mut s, 3).as_slice(), [15, 1440]);
    assert_eq!(hand_apps::strings::EN.alarm_text(&[15, 1440]), "15 min, 1 day before");
    choose(&mut s, 1);
    choose(&mut s, 2);
    assert_eq!(choose(&mut s, 4).as_slice(), [0, 5, 15, 1440]);
    assert_eq!(choose(&mut s, 3).as_slice(), [0, 5, 1440]);
    assert!(choose(&mut s, 0).as_slice().is_empty());
    // One from elsewhere stands in the list too, in its place.
    let mut t = s.sys.times(id).unwrap();
    t.alarms.toggle(45);
    s.sys.set_times(id, t);
    assert_eq!(choose(&mut s, 5).as_slice(), []);
}

#[test]
fn chapters_and_bookmarks_lead_back_to_the_page() {
    let mut s = Stage::new();
    s.open(Id::Books, 0);
    s.keys(&[Key::Enter]);
    let at = s.sys.book_place().page;
    s.keys(&[Key::Command('M'), Key::Command('C')]);
    assert_eq!(s.shell.screen(), Id::Contents);
    s.keys(&[Key::Down, Key::Down, Key::Enter]);
    assert_eq!((s.shell.screen(), s.sys.book_place().page), (Id::Page, 37));
    s.keys(&[Key::Command('B'), Key::Enter]);
    assert_eq!((s.shell.screen(), s.sys.book_place().page), (Id::Page, at));
    s.keys(&[Key::Command('B')]);
    s.tap(90, 303);
    assert_eq!(s.sys.bookmark(0), None);
    s.keys(&[Key::Command('Z')]);
    assert!(s.sys.bookmark(0).is_some());
    // From the menu too, and where nothing is left there is no Delete.
    s.keys(&[Key::Command('T'), Key::Command('T')]);
    assert_eq!(s.sys.bookmark(0), None);
    s.keys(&[Key::Command('Z')]);
    assert!(s.sys.bookmark(0).is_some());
}

#[test]
fn the_trash_gives_back_and_forgets_only_when_told() {
    let mut s = Stage::new();
    // Settings, storage: the button at the right.
    s.open(Id::SettingsPage, 6);
    s.tap(205, 303);
    s.settle();
    assert_eq!((s.shell.screen(), s.sys.thrown()), (Id::Trash, 5));
    let first = |s: &Stage| s.sys.thrown_at(0).unwrap();
    // The button acts at once, and the note is where it was.
    let (note, notes) = (first(&s).id, s.sys.notes());
    s.tap(30, 303);
    assert_eq!((s.sys.thrown(), s.sys.notes()), (4, notes + 1));
    assert_eq!(s.sys.note_head(note).unwrap().title, "Old shopping list");
    // A row asks; backspace says no.
    let people = s.sys.contacts();
    s.keys(&[Key::Enter, Key::Backspace]);
    assert_eq!((s.sys.thrown(), s.shell.screen()), (4, Id::Trash));
    s.keys(&[Key::Enter, Key::Right, Key::Enter]);
    assert_eq!((s.sys.thrown(), s.sys.contacts()), (3, people + 1));
    // For good is asked every time.
    s.tap(92, 303);
    assert_eq!(s.sys.thrown(), 3);
    s.keys(&[Key::Right, Key::Enter]);
    assert_eq!((s.sys.thrown(), &*first(&s).title), (2, ""));
    s.tap(205, 303);
    assert_eq!(s.sys.thrown(), 2);
    s.keys(&[Key::Right, Key::Enter]);
    assert_eq!(s.sys.thrown(), 0);
    s.settle();
    // The buttons are gone with the last row.
    s.tap(30, 303);
    s.tap(205, 303);
    assert_eq!((s.shell.screen(), s.sys.notes(), s.sys.contacts()), (Id::Trash, notes + 1, people + 1));
    s.keys(&[Key::Backspace]);
    assert_eq!(s.shell.screen(), Id::SettingsPage);
}

fn titles_on(s: &Stage, day: Day) -> Vec<String> {
    (0..).map_while(|i| s.sys.event(day, i)).map(|e| e.title.to_string()).collect()
}

/// Chooses line `i` of the list at the right of the command bar.
fn pick(s: &mut Stage, i: usize) {
    s.tap(205, 303);
    s.keys(&[Key::Up; 9]);
    s.keys(&vec![Key::Down; i]);
    s.keys(&[Key::Enter]);
    s.settle();
}

/// Delete works in each view, on the event that is chosen there.
#[test]
fn an_event_is_deleted_from_every_view() {
    let lunch = |s: &Stage| titles_on(s, TODAY).iter().any(|t| t == "Lunch with Priya");
    let ways: [(&str, usize, &[Key]); 4] = [
        ("day", 0, &[Key::Down, Key::Down]),
        ("week", 1, &[Key::Down]),
        ("month", 2, &[Key::Enter, Key::Down]),
        ("agenda", 3, &[Key::Down]),
    ];
    for (name, view, keys) in ways {
        let mut s = Stage::new();
        s.open(Id::Calendar, 0);
        pick(&mut s, view);
        s.keys(keys);
        s.keys(&[Key::Command('T')]);
        assert!(lunch(&s), "{name}: it asks first");
        s.keys(&[Key::Right, Key::Enter]);
        assert!(!lunch(&s), "{name}");
        assert_eq!((titles_on(&s, TODAY).len(), s.shell.screen()), (2, Id::Calendar), "{name}");
        s.keys(&[Key::Command('Z')]);
        assert!(lunch(&s), "{name}: Undo");
    }
    // By touch: a hold on the row opens the menu, whose second line it is.
    let mut s = Stage::new();
    s.open(Id::Calendar, 0);
    pick(&mut s, 2);
    s.hold(120, 232);
    s.keys(&[Key::Down, Key::Enter, Key::Right, Key::Enter]);
    assert!(!lunch(&s));
}

#[test]
fn a_series_is_deleted_as_a_whole_or_for_a_day() {
    let mut s = Stage::new();
    let day = TODAY + 7;
    s.open(Id::Calendar, day.cast_unsigned());
    let last = |s: &mut Stage| s.keys(&[Key::Down, Key::Down, Key::Down, Key::Down, Key::Enter]);
    // From the list that opening it shows.
    s.tap(130, 90);
    last(&mut s);
    s.keys(&[Key::Right, Key::Enter]);
    assert!(titles_on(&s, day).is_empty() && titles_on(&s, day + 7).is_empty());
    s.keys(&[Key::Command('Z')]);
    assert_eq!(titles_on(&s, day + 7), ["Stand-up call"]);
    // From the menu: only this day comes first.
    s.keys(&[Key::Command('T'), Key::Enter]);
    assert!(titles_on(&s, day).is_empty() && !titles_on(&s, day + 7).is_empty());
    s.keys(&[Key::Command('Z')]);
    assert_eq!(titles_on(&s, day).len(), 1);
}

/// It used to say 38:00, and a second look at the time made it all-day.
#[test]
fn an_end_before_the_start_is_on_the_next_day() {
    let mut s = Stage::new();
    let id = s.sys.add(Record::Event, Moment { day: TODAY, minute: 600 });
    s.open(Id::EventEdit, id);
    let times = |s: &mut Stage, from: &str, to: &str| {
        s.tap(100, 104);
        s.type_text(from);
        s.keys(&[Key::Down]);
        s.type_text(to);
        s.keys(&[Key::Enter]);
        let t = s.sys.times(id).unwrap();
        (t.from, t.to, t.all_day)
    };
    assert_eq!(times(&mut s, "1500", "1400"), (900, 1440 + 840, false));
    // Looked at again, it stays.
    s.tap(100, 104);
    assert_eq!(s.shell.sheet(), Some(Id::PickTime));
    s.keys(&[Key::Enter]);
    let t = s.sys.times(id).unwrap();
    assert_eq!((t.from, t.to, t.all_day), (900, 1440 + 840, false));
    assert_eq!(times(&mut s, "1300", "1400"), (780, 840, false));
    // Three days from elsewhere keep their length.
    s.sys.set_times(id, Times { from: 600, to: 600 + 3 * 1440, ..t });
    assert_eq!(times(&mut s, "0900", "0900"), (540, 540 + 3 * 1440, false));
}

/// A holiday: in place of hours it has a number of days.
#[test]
fn an_event_of_whole_days_can_have_several() {
    let mut s = Stage::new();
    let id = s.sys.add(Record::Event, Moment { day: TODAY, minute: 600 });
    s.open(Id::EventEdit, id);
    let times = |s: &Stage| s.sys.times(id).map(|t| (t.from, t.to, t.all_day, t.days())).unwrap();
    s.tap(100, 104);
    s.keys(&[Key::Down, Key::Down, Key::Char(' '), Key::Enter]);
    assert_eq!(times(&s), (600, 660, true, 1));
    let days = |s: &mut Stage, n: &str| {
        s.tap(100, 104);
        s.type_text(n);
        s.keys(&[Key::Enter]);
    };
    days(&mut s, "14");
    assert_eq!(times(&s), (600, 660 + 13 * 1440, true, 14));
    // Looked at again, it stays. Nonsense is refused, and the sheet stays open.
    days(&mut s, "");
    assert_eq!(times(&s).3, 14);
    for wrong in ["0", "46", "99999999"] {
        days(&mut s, wrong);
        assert_eq!(s.shell.sheet(), Some(Id::PickTime), "{wrong}");
        s.keys(&[Key::Leave]);
        s.open(Id::EventEdit, id);
        assert_eq!(times(&s).3, 14, "{wrong}");
    }
    days(&mut s, "45");
    assert_eq!(times(&s).3, 45);
    // With hours again it is as short as before.
    s.tap(100, 104);
    s.keys(&[Key::Down, Key::Char(' '), Key::Enter]);
    assert_eq!(times(&s), (600, 660, false, 1));
}

/// Down and Up go through every line, however many a day has, and stop at
/// the last one.
#[test]
fn the_agenda_reaches_every_event() {
    let mut s = Stage::new();
    for (i, minute) in (0..6).map(|i| (i, 1000 + 10 * i)) {
        let id = s.sys.add(Record::Event, Moment { day: TODAY + 1, minute });
        s.sys.text(Field::EventTitle, id).unwrap().splice(0..0, &format!("Friday {i}"));
    }
    s.open(Id::Calendar, 0);
    pick(&mut s, 3);
    let marked = |s: &Stage| (0..5).flat_map(|d| titles_on(s, TODAY + d)).filter(|t| t.ends_with('#')).count();
    for n in 1..=10 {
        s.keys(&[Key::Enter]);
        if s.shell.screen() == Id::Calendar {
            // One that repeats asks; the first answer is all of them.
            s.keys(&[Key::Enter]);
        }
        assert_eq!(s.shell.screen(), Id::EventEdit);
        s.type_text("#");
        s.tap(30, 303);
        assert_eq!((s.shell.screen(), marked(&s)), (Id::Calendar, n));
        s.keys(&[Key::Down]);
    }
    s.keys(&[Key::Up; 9]);
    // Back at the top it looks as before, but for the marks.
    assert_eq!(marked(&s), 10);
}

#[test]
fn a_category_is_made_named_used_and_deleted() {
    let mut s = Stage::new();
    s.open(Id::Contacts, 0);
    // The last line of the list leads to the page.
    pick(&mut s, 4);
    assert_eq!(s.shell.screen(), Id::Categories);
    s.keys(&[Key::Command('N')]);
    assert_eq!(s.shell.sheet(), Some(Id::Rename));
    // An empty name and one that is there are none.
    s.keys(&[Key::Enter]);
    s.type_text("family");
    s.keys(&[Key::Enter]);
    assert_eq!((s.shell.sheet(), s.sys.category(Record::Contact, 3)), (Some(Id::Rename), None));
    s.keys(&[Key::Backspace; 6]);
    s.type_text("Club");
    s.keys(&[Key::Enter]);
    assert_eq!((s.shell.sheet(), &*s.sys.category(Record::Contact, 3).unwrap()), (None, "Club"));
    // Enter takes it, as the list would have.
    s.keys(&[Key::Down, Key::Down, Key::Down, Key::Enter]);
    assert_eq!((s.shell.screen(), s.sys.shown_category(Record::Contact)), (Id::Contacts, Some(3)));
    assert_eq!(s.sys.contacts(), 0);
    pick(&mut s, 0);
    // For the contact in focus, from the menu.
    s.keys(&[Key::Command('K'), Key::Down, Key::Down, Key::Down, Key::Down, Key::Enter]);
    let first = s.sys.contact_row(0).unwrap().id;
    assert_eq!(s.sys.category_of(Record::Contact, first), Some(3));
    // Another name, then away with it, and back.
    pick(&mut s, 5);
    s.keys(&[Key::Down, Key::Down, Key::Down, Key::Command('E')]);
    s.type_text("s");
    s.keys(&[Key::Enter]);
    assert_eq!(&*s.sys.category(Record::Contact, 3).unwrap(), "Clubs");
    s.keys(&[Key::Command('T')]);
    assert_eq!((s.sys.category(Record::Contact, 3), s.sys.category_of(Record::Contact, first)), (None, None));
    s.keys(&[Key::Command('Z')]);
    assert_eq!(s.sys.category_of(Record::Contact, first), Some(3));
    // Of a deleted one nothing turns up in the next.
    s.keys(&[Key::Down, Key::Command('T'), Key::Command('N')]);
    s.type_text("Choir");
    s.keys(&[Key::Enter]);
    assert_eq!(&*s.sys.category(Record::Contact, 3).unwrap(), "Choir");
    assert_eq!(s.sys.category_of(Record::Contact, first), None);
}

/// A category in the middle that is gone does not shift the others.
#[test]
fn a_gap_among_the_categories_is_no_trouble() {
    let mut s = Stage::new();
    s.sys.name_category(Record::Contact, 0, "");
    s.open(Id::Contacts, 0);
    pick(&mut s, 2);
    assert_eq!(s.sys.shown_category(Record::Contact), Some(2));
}

#[test]
fn events_have_categories_too() {
    let mut s = Stage::new();
    s.open(Id::EventEdit, 9);
    s.keys(&[Key::Command('K'), Key::Down, Key::Enter]);
    assert_eq!(s.sys.category_of(Record::Event, 9), Some(0));
    s.open(Id::Calendar, 0);
    s.keys(&[Key::Command('L'), Key::Down, Key::Enter]);
    assert_eq!(titles_on(&s, TODAY), ["Lunch with Priya"]);
}

#[test]
fn a_picture_is_deleted_where_it_is_seen() {
    let mut s = Stage::new();
    let count = s.sys.pictures();
    s.open(Id::Pictures, 0);
    s.keys(&[Key::Down, Key::Enter, Key::Command('T')]);
    // The next one takes its place.
    assert_eq!((s.shell.screen(), s.sys.pictures()), (Id::Picture, count - 1));
    s.keys(&[Key::Command('Z')]);
    assert_eq!(s.sys.pictures(), count);
    s.tap(100, 303);
    assert_eq!(s.sys.pictures(), count - 1);
}

/// What is sealed comes back after the PIN, by Undo and from the list, and
/// says so; without the PIN it stays.
#[test]
fn a_sealed_record_asks_for_the_pin() {
    let mut s = Stage::new();
    s.sys.close(Lock::Notes);
    let pin = |s: &mut Stage| {
        assert_eq!(s.shell.screen(), Id::Pin);
        s.type_text("270924");
        s.keys(&[Key::Enter]);
    };
    s.open(Id::Trash, 0);
    let t = s.sys.thrown_at(0).unwrap();
    s.sys.pim.sealed = Some(t.id);
    s.tap(30, 303);
    s.keys(&[Key::Backspace]);
    assert_eq!((s.shell.screen(), s.sys.thrown()), (Id::Trash, 5));
    s.tap(30, 303);
    pin(&mut s);
    assert_eq!((s.shell.screen(), s.sys.thrown()), (Id::Trash, 4));

    let (id, all) = (s.sys.contact_row(0).unwrap().id, s.sys.contacts());
    s.open(Id::ContactCard, id);
    s.keys(&[Key::Command('T'), Key::Right, Key::Enter]);
    assert_eq!(s.sys.contacts(), all - 1);
    s.sys.pim.sealed = Some(id);
    s.sys.close(Lock::Notes);
    s.keys(&[Key::Command('Z')]);
    assert_eq!(s.sys.contacts(), all - 1);
    pin(&mut s);
    assert_eq!(s.sys.contacts(), all);
}

/// The tab and the key answer on every page, and a hold is the menu of the row.
#[test]
fn menus_are_the_same_everywhere() {
    let mut s = Stage::new();
    s.open(Id::Settings, 0);
    let before = *s.frame();
    s.keys(&[Key::Menu]);
    assert!(*s.frame() != before, "a page without a menu says so");
    // Back closes the menu and not the page.
    for (id, arg) in [
        (Id::Recorder, 0),
        (Id::Trash, 0),
        (Id::Tasks, 0),
        (Id::Notes, 0),
        (Id::Contacts, 0),
        (Id::Hosts, 0),
        (Id::Reference, 0),
        (Id::Contents, 0),
        (Id::Projects, 0),
    ] {
        s.open(id, arg);
        s.hold(100, 110);
        s.keys(&[Key::Backspace]);
        assert_eq!(s.shell.screen(), id);
        s.keys(&[Key::Backspace]);
        assert_ne!(s.shell.screen(), id, "nothing else was open");
    }
}

#[test]
fn the_calculator_keeps_what_was_typed() {
    let mut s = Stage::new();
    s.open(Id::Calculator, 0);
    s.type_text("12+3");
    s.keys(&[Key::Home]);
    s.open(Id::Calculator, 0);
    s.type_text("0=");
    assert!((s.sys.tape(0).unwrap().1 - 42.0).abs() < 1e-9);
    // The tape comes back below what was calculated since.
    let before = s.sys.tape(1);
    let clear = |s: &mut Stage| s.tap(100, 303);
    clear(&mut s);
    assert_eq!(s.sys.tape(0), None);
    s.type_text("5=");
    s.keys(&[Key::Command('Z')]);
    let results: Vec<_> = (0..2).map(|i| s.sys.tape(i).unwrap().1).collect();
    assert_eq!((results, s.sys.tape(2)), (vec![5.0, 42.0], before));
}

#[test]
fn whole_numbers_show_in_every_base() {
    let mut s = Stage::new();
    s.open(Id::Calculator, 0);
    // From the page's own list, by touch.
    s.tap(210, 303);
    s.keys(&[Key::Down, Key::Enter]);
    assert_eq!(s.sys.calc().page, 1);
    s.type_text("ff<<4=");
    assert_eq!(s.sys.calc().bits, 0xff0);
    // Its keys on the glass: A, then =.
    s.tap(20, 160);
    s.tap(210, 272);
    assert_eq!(s.sys.calc().bits, 0xa);
    // A base chosen in the middle of a line takes its value along.
    s.type_text("10+");
    s.keys(&[Key::Backspace]);
    s.tap(100, 54);
    assert_eq!((s.sys.calc().base, s.sys.calc().bits, s.sys.calc_line(1).len()), (1, 0x10, 0));
    // In that base there is no A.
    s.tap(20, 160);
    assert_eq!(s.sys.calc_line(1), "");
    s.type_text("-100=");
    assert_eq!(s.sys.calc().bits, u64::from((16 - 100_i32) as u32));
    s.keys(&[Key::Command('U')]);
    assert!(!s.sys.calc().signed);
    s.type_text("300");
    s.keys(&[Key::Home]);
    s.open(Id::Calculator, 0);
    assert_eq!(s.sys.calc_line(1), "300", "it is still there");
}

#[test]
fn a_value_shows_in_every_unit() {
    let mut s = Stage::new();
    s.sys.set_calc(CalcState { page: 2, ..CalcState::START });
    s.open(Id::Calculator, 0);
    s.type_text("5*2");
    assert_eq!(s.sys.calc_line(2), "5 × 2");
    s.tap(100, 78 + 22 * 4 + 10);
    assert_eq!((s.sys.calc().quantity, s.sys.calc().unit), (0, 4));
    s.keys(&[Key::Down]);
    assert_eq!(s.sys.calc().unit, 5);
    // The next kind and the one before, by touch and by key.
    s.tap(225, 40);
    assert_eq!((s.sys.calc().quantity, s.sys.calc().unit), (1, 0));
    s.tap(12, 40);
    s.keys(&[Key::Left]);
    assert_eq!(s.sys.calc().quantity, 11);
    s.keys(&[Key::Right]);
    assert_eq!(s.sys.calc().quantity, 0);
}

#[test]
fn a_map_stops_at_its_edge() {
    let mut s = Stage::new();
    s.open(Id::Maps, 0);
    let (middle, zoom) = s.sys.map_place();
    let (x, y) = middle.pixel(zoom);
    let at = |dx: i32, dy: i32| World::from_pixel(x + dx, y + dy, zoom);
    let off = |s: &Stage| {
        let (a, b) = s.sys.map_place().0.pixel(zoom);
        (a - x, b - y)
    };
    let drag = |s: &mut Stage, dx: i32, dy: i32| {
        s.swipe(Point::new(100, 150), Point::new(100 + dx, 150 + dy));
        s.settle();
    };
    // 400 pixels wide and 80 high; 60 more may be seen on each side of the
    // width, and all of the height is on the screen as it is.
    s.sys.nav.edges = Some((at(-200, -40), at(200, 40)));
    drag(&mut s, -50, 0);
    assert_eq!(off(&s).0, 50, "with the finger, and no further");
    for _ in 0..3 {
        drag(&mut s, -80, -60);
    }
    let (dx, dy) = off(&s);
    assert!((139..=141).contains(&dx) && dy.abs() <= 1, "{dx} {dy}");
    s.keys(&[Key::Right, Key::Up]);
    assert_eq!(off(&s), (dx, dy));
    // Who stands outside gets back, and does not jump.
    s.sys.nav.edges = Some((at(1000, -40), at(1400, 40)));
    drag(&mut s, 60, 0);
    assert_eq!(off(&s).0, dx);
    drag(&mut s, -60, 0);
    assert_eq!(off(&s).0, dx + 60);
}

/// The second time two fingers come down, the map goes on from where the first
/// have left it.
#[test]
fn two_fingers_zoom_a_map_again_and_again() {
    let mut s = Stage::new();
    s.open(Id::Maps, 0);
    let pinch = |s: &mut Stage, from: i32, to: i32| {
        for r in [from, (from + to) / 2, to] {
            s.now += 12;
            s.shell.touch(&mut s.sys, &[Point::new(120 - r, 140), Point::new(120 + r, 140)], s.now);
        }
        s.now += 12;
        s.shell.touch(&mut s.sys, &[], s.now);
        // A hold in the middle keeps the place, and asks for a name.
        s.hold(120, 154);
        let zoom = s.sys.map_place().1;
        s.keys(&[Key::Leave]);
        zoom
    };
    let first = s.sys.map_place().1;
    assert_eq!(pinch(&mut s, 30, 60), first + 1);
    assert_eq!(pinch(&mut s, 30, 60), first + 2);
    assert_eq!(pinch(&mut s, 60, 30), first + 1);
}

#[test]
fn places_and_tracks_are_shown_and_deleted() {
    let mut s = Stage::new();
    s.open(Id::Maps, 0);
    s.keys(&[Key::Command('L')]);
    assert_eq!(s.shell.screen(), Id::MapPlaces);
    s.keys(&[Key::Down, Key::Command('T')]);
    assert_eq!(s.sys.my_place(1).unwrap().name, "Harbour steps");
    s.keys(&[Key::Command('Z')]);
    assert!((0..3).any(|i| s.sys.my_place(i).unwrap().name == "Where the car is"));
    let at = s.sys.my_place(1).unwrap().at;
    s.tap(100, 48 + 36 + 18);
    assert_eq!((s.shell.screen(), s.sys.map_place()), (Id::Maps, (at, 15)));
    // The tracks: by tab, and in the page of one.
    s.open(Id::MapPlaces, 0);
    s.tap(180, 35);
    s.keys(&[Key::Enter]);
    assert_eq!((s.shell.screen(), s.sys.track_shown().unwrap().name.as_str()), (Id::TrackShow, "2026-12-24 10.41"));
    s.keys(&[Key::Command('T')]);
    assert_eq!((s.shell.screen(), s.sys.track_file(0).unwrap().name.as_str()), (Id::MapPlaces, "2026-12-19 14.05"));
}

/// A tap whose finger bounces: down and up again after a few milliseconds.
fn bounce(s: &mut Stage, x: i32, y: i32, apart: u64) {
    for fingers in [&[Point::new(x, y)][..], &[], &[Point::new(x, y)], &[]] {
        s.now += apart;
        s.shell.touch(&mut s.sys, fingers, s.now);
        s.shell.tick(&mut s.sys, s.now);
        s.frame();
    }
}

#[test]
fn a_bouncing_finger_opens_a_menu_and_chooses_nothing() {
    for (x, y) in (8..100).step_by(6).flat_map(|x| (2..18).step_by(3).map(move |y| (x, y))) {
        for apart in [5, 20, 40, 60] {
            let mut s = Stage::new();
            s.open(Id::Tasks, 0);
            let before = s.sys.tasks();
            bounce(&mut s, x, y, apart);
            assert_eq!((s.shell.screen(), s.sys.tasks()), (Id::Tasks, before), "{x}, {y}, {apart} ms");
        }
    }
    // A second tap at the same place, when the menu is there, closes it. No
    // line of it lies under the title, not even the last one, "Delete".
    for id in [Id::Projects, Id::Tasks, Id::Notes, Id::Messages, Id::Files] {
        for (x, y) in (8..100).step_by(12).flat_map(|x| (2..20).step_by(4).map(move |y| (x, y))) {
            let mut s = Stage::new();
            s.open(id, 0);
            s.tap(8, 310);
            s.open(id, 0);
            let before = *s.frame();
            s.tap(x, y);
            s.tap(x, y);
            assert_eq!(s.shell.screen(), id, "{x}, {y}");
            assert!(*s.frame() == before, "{id:?}: {x}, {y}");
        }
    }
    // The menu is open, and the next key chooses.
    let mut s = Stage::new();
    s.open(Id::Tasks, 0);
    bounce(&mut s, 30, 8, 20);
    s.settle();
    s.keys(&[Key::Char('n')]);
    assert_eq!(s.shell.screen(), Id::TaskEdit);
}

/// Without a time: a unit whose clock was never set.
fn timeless() -> Stage {
    let mut s = Stage::new();
    s.sys.knows_time = false;
    s
}

#[test]
fn without_a_time_no_day_is_today() {
    let first = day_number(2027, 1, 1);
    for view in ['D', 'W', 'M', 'G'] {
        let mut s = timeless();
        s.open(Id::Calendar, 0);
        // "Today" says why not, and leads to the page where the time is set.
        s.keys(&[Key::Command(view), Key::Command('H')]);
        assert_eq!(s.shell.screen(), Id::SettingsPage, "{view}");
    }
    // A new event needs a day first.
    let mut s = timeless();
    s.open(Id::Calendar, 0);
    s.keys(&[Key::Command('N')]);
    assert_eq!(s.shell.sheet(), Some(Id::PickDay));
    s.keys(&[Key::Right, Key::Enter]);
    assert_eq!(s.shell.screen(), Id::EventEdit);
    assert!((0..).map_while(|i| s.sys.event(first + 1, i)).any(|e| e.from == 540));
    // The time comes while the calendar is open: it goes to today, but not
    // away from a day that the owner has chosen.
    for (keys, day) in [(&[][..], TODAY), (&[Key::Right], first + 1)] {
        let mut s = timeless();
        s.open(Id::Calendar, 0);
        s.keys(keys);
        s.sys.knows_time = true;
        s.settle();
        s.keys(&[Key::Command('N')]);
        assert!((0..).map_while(|i| s.sys.event(day, i)).any(|e| e.title.is_empty()));
    }
    // One that the owner has chosen is as good.
    let mut s = timeless();
    s.open(Id::Calendar, 0);
    s.keys(&[Key::Right, Key::Command('N')]);
    assert_eq!(s.shell.screen(), Id::EventEdit);
}

/// Whatever the clock says that was never set, nothing on any page may depend
/// on it.
#[test]
fn without_a_time_nothing_depends_on_the_clock() {
    let clocks = [(1970, 1, 1), (2026, 12, 24), (2027, 1, 1), (2027, 1, 2)];
    let mut wrong = Vec::new();
    for id in Id::ALL.iter().copied() {
        for view in ['D', 'W', 'M', 'G'] {
            // The samples in the trash were thrown away "yesterday".
            if id == Id::Trash || id != Id::Calendar && view != 'D' {
                continue;
            }
            let picture = |(year, month, day)| {
                let mut s = timeless();
                s.sys.now = DateTime { year, month, day, ..s.sys.now };
                s.open(id, 0);
                if id == Id::Calendar {
                    s.keys(&[Key::Command(view)]);
                }
                *s.frame()
            };
            let first = picture(clocks[0]);
            if clocks.iter().any(|c| picture(*c) != first) {
                wrong.push((id, view));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn a_birthday_is_chosen_without_a_year_and_removed() {
    let mut s = Stage::new();
    let id = 4;
    s.open(Id::ContactEdit, id);
    let day = |s: &Stage| s.sys.contact(id).unwrap().birthday;
    s.tap(100, 266);
    s.keys(&[Key::Right, Key::Enter]);
    assert_eq!(day(&s), Some((3, 4)));
    // None, and again: then it begins today, and not in 1970.
    s.tap(100, 266);
    s.tap(40, 262);
    assert_eq!((s.shell.sheet(), day(&s)), (None, None));
    s.tap(100, 266);
    s.keys(&[Key::Right, Key::Enter]);
    assert_eq!(day(&s), Some((12, 25)));
}

#[test]
fn words_are_found_in_a_note_and_an_app_among_all() {
    let mut s = Stage::new();
    s.open(Id::NoteEdit, 0);
    let before = s.sys.note_text(0).unwrap().text().to_owned();
    s.keys(&[Key::Command('F')]);
    s.type_text("mhz");
    // Enter goes on and round; what is found is chosen, and nothing changes.
    let mut seen = Vec::new();
    for _ in 0..4 {
        s.keys(&[Key::Enter]);
        seen.push(*s.frame());
    }
    assert!(seen[0] != seen[1] && seen[1] != seen[2] && seen[0] == seen[3]);
    assert_eq!(s.sys.note_text(0).unwrap().text(), before);
    // Backspace in the empty line ends it, and the place is still chosen.
    s.keys(&[Key::Backspace; 3]);
    s.now += 2000;
    s.keys(&[Key::Backspace]);
    assert_eq!(s.shell.screen(), Id::NoteEdit);
    s.type_text("X");
    assert_eq!(s.sys.note_text(0).unwrap().text(), before.replacen("MHz", "X", 1));
}

#[test]
fn every_licence_can_be_read_to_its_end() {
    let mut s = Stage::new();
    s.open(Id::SettingsPage, 11);
    s.tap(40, 300);
    assert_eq!(s.shell.screen(), Id::Licences);
    s.keys(&[Key::Down, Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Licence);
    // By finger and by key, and no further than the last page.
    let mut seen = vec![*s.frame()];
    for i in 0..60 {
        if i % 2 == 0 {
            s.tap(160, 200)
        } else {
            s.keys(&[Key::Char(' ')])
        }
        s.now += 10_000;
        s.settle();
        seen.push(*s.frame());
    }
    seen.dedup();
    assert!((5..40).contains(&seen.len()), "{}", seen.len());
    s.tap(20, 200);
    assert_eq!(*s.frame(), seen[seen.len() - 2]);
    s.keys(&[Key::Backspace]);
    assert_eq!(s.shell.screen(), Id::Licences);
}

#[test]
fn use_by_app_begins_without_usb() {
    let mut s = Stage::new();
    s.sys.plugged = true;
    s.open(Id::Maps, 0);
    s.now += 3_600_000;
    // Somebody is there, or it would lock.
    s.keys(&[Key::Down]);
    s.open(Id::Power, 0);
    let empty = |s: &mut Stage| {
        s.tap(40, 300);
        assert_eq!(s.shell.screen(), Id::PowerUse);
        let shown = *s.frame();
        s.keys(&[Key::Down, Key::Backspace]);
        assert_eq!(s.shell.screen(), Id::Power);
        shown
    };
    let before = empty(&mut s);
    s.sys.plugged = false;
    s.open(Id::Maps, 0);
    s.now += 3_600_000;
    // Somebody is there, or it would lock.
    s.keys(&[Key::Down]);
    s.open(Id::Power, 0);
    assert_ne!(empty(&mut s), before);
}

#[test]
fn find_can_look_in_one_app_alone() {
    let mut s = Stage::new();
    s.open(Id::Find, 0);
    s.type_text("priya");
    let all = *s.frame();
    // The list of kinds is at the right of the bar; the calendar is
    // the fourth app, behind the settings.
    s.tap(200, 300);
    s.keys(&[Key::Down; 5]);
    s.keys(&[Key::Enter]);
    let one = *s.frame();
    assert_ne!(all, one);
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::EventEdit);
    // The choice is still there on return.
    s.tap(20, 8);
    assert_eq!(s.shell.screen(), Id::Find);
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::EventEdit);
}

#[test]
fn find_leads_to_the_pages_of_settings() {
    for (typed, shows, id) in [
        ("volume", "Sound & haptics", Id::SettingsPage),
        ("wifi", "Radios", Id::Wifi),
        ("Wi-Fi", "Radios", Id::Wifi),
        ("blue", "Radios", Id::Bluetooth),
        ("night", "White on black", Id::SettingsPage),
        ("battery", "Power", Id::Power),
        ("brightness", "Display", Id::SettingsPage),
        ("24", "24 hours", Id::SettingsPage),
        ("airplane", "Radios", Id::Radios),
        ("licences", "About", Id::SettingsPage),
        ("lock af", "Lock after", Id::Pin),
    ] {
        let mut s = Stage::new();
        s.open(Id::Find, 0);
        // Only settings.
        s.tap(200, 300);
        s.keys(&[Key::Down, Key::Down, Key::Enter]);
        s.type_text(typed);
        s.settle();
        assert!(typed == "night" || s.says(shows), "{typed}");
        s.keys(&[Key::Enter]);
        s.settle();
        assert_eq!(s.shell.screen(), id, "{typed}");
        assert!(typed != "night" || s.says(shows), "{typed}");
        s.keys(&[Key::Backspace]);
        assert_eq!(s.shell.screen(), Id::Find, "{typed}");
    }
    // Beside everything else, and not for a single letter or a sign.
    let mut s = Stage::new();
    s.open(Id::Find, 0);
    s.type_text("s");
    s.settle();
    assert!(!s.says("Screen light"));
    s.type_text("c");
    s.settle();
    assert!(s.says("Screen light"));
    s.keys(&[Key::Backspace, Key::Backspace]);
    s.type_text("--");
    s.settle();
    assert!(s.says("Nothing"));
}

/// What the page says of this device, and the way to its parts.
#[test]
fn about_says_what_runs_and_since_when() {
    let mut s = Stage::new();
    s.open(Id::SettingsPage, 11);
    s.settle();
    for says in ["HandOS 0.1.0", "Build", "Rune", "3 days 4 h", "free of", "timschmidt.github.io/handos"] {
        assert!(s.says(says), "{says}");
    }
    s.keys(&[Key::Enter]);
    s.settle();
    assert!(s.says("SX1262"));
    s.keys(&[Key::Backspace]);
    s.settle();
    assert!(s.says("Build"));
}

/// What the first page calculated is there on the page of the bits, and
/// nothing is named there that is not.
#[test]
fn the_page_of_the_bits_goes_on_with_a_whole_result() {
    let mut s = Stage::new();
    s.sys.set_calc(CalcState { page: 1, ..CalcState::START });
    s.open(Id::Calculator, 0);
    // Whether the line has anything in it.
    let line = |s: &mut Stage| {
        let words = s.frame();
        let black = |i: usize| words[i / 32] >> (8 * (i / 8 % 4) + 7 - i % 8) & 1 == 0;
        (120..146).any(|y| (150..232).any(|x| black(y * 240 + x)))
    };
    assert!(!line(&mut s), "no result yet, and no name for it");
    let page = |s: &mut Stage, page| s.sys.set_calc(CalcState { page, ..s.sys.calc() });
    page(&mut s, 0);
    s.type_text("12*(3+4)=");
    page(&mut s, 1);
    assert!(line(&mut s));
    assert_eq!(s.sys.calc().bits, 84);
    s.type_text("+1");
    s.keys(&[Key::Enter]);
    assert_eq!(s.sys.calc().bits, 85);
    // Half a number has no bits: the last ones stay. M+ keeps them too.
    page(&mut s, 0);
    s.type_text("1/2=6*7");
    assert_eq!(s.sys.calc().bits, 85);
    s.tap(214, 228);
    assert_eq!((s.sys.calc().bits, s.sys.calc().memory), (42, 42.0));
}

/// A file whose name tells nothing opens as text, and so does any other if
/// one wants it.
#[test]
fn a_file_opens_with_what_the_owner_chooses() {
    let mut s = Stage::new();
    s.open(Id::Files, 0);
    // "style.toml": Enter asks, and the first answer is as text.
    s.keys(&[Key::Down; 6]);
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Files);
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Page);
    // A map: with Maps, or as text.
    for (downs, to) in [(0, Id::Maps), (1, Id::Page)] {
        s.open(Id::Files, 0);
        s.keys(&[Key::Down, Key::Down, Key::Command('W')]);
        s.keys(&[Key::Down; 1][..downs]);
        s.keys(&[Key::Enter]);
        assert_eq!(s.shell.screen(), to);
    }
    // A folder has no such choice.
    s.open(Id::Files, 0);
    s.keys(&[Key::Command('W'), Key::Enter]);
    assert_eq!((s.shell.screen(), s.shell.sheet()), (Id::Files, None));
}

/// Without a radio that sends, nobody is asked for a region or a name, and
/// the count of the steps knows that.
#[test]
fn setup_leaves_out_what_is_for_a_radio() {
    for (there, enters) in [(false, 3), (true, 5)] {
        let mut s = Stage::new();
        s.sys.no_mesh = !there;
        s.sys.vault.style = LockStyle::Off;
        s.sys.set_pref(Pref::Region, -1);
        s.open(Id::Setup, 0);
        s.keys(&[Key::Enter]);
        s.keys(&[Key::Enter]);
        if there {
            s.keys(&[Key::Down, Key::Enter, Key::Enter, Key::Enter]);
        }
        // The model, and then the PIN, which goes back the same way.
        s.keys(&[Key::Enter; 2]);
        s.type_text("4711");
        for _ in 0..enters {
            assert_eq!(s.shell.screen(), Id::Setup);
            s.tap(20, 303);
        }
        let first = *s.frame();
        s.open(Id::Setup, 0);
        assert!(*s.frame() == first, "back at the first step");
        assert_eq!(s.sys.pref(Pref::Region), if there { 1 } else { -1 });
    }
}

/// Each says what was seen, and nothing that was not.
#[test]
fn the_hardware_test_goes_from_part_to_part() {
    let mut s = Stage::new();
    s.open(Id::SettingsPage, 11);
    s.tap(200, 303);
    assert_eq!(s.shell.screen(), Id::HardwareTest);
    s.tap(40, 303);
    assert_eq!((s.shell.screen(), s.sys.tools.testing), (Id::HardwareStep, Some(Test::Keys)));
    let verdict = |s: &Stage, t: Test| s.sys.tested().found[t as usize];
    let wait = |s: &mut Stage| {
        s.frame();
        s.now += 2000;
        s.shell.tick(&mut s.sys, s.now);
    };
    // Every key, Enter and Backspace too, and the last one does not go on.
    let mut keys: Vec<_> = (b'a'..=b'z').map(Switch::Letter).collect();
    keys.extend([Switch::Shift, Switch::Alt, Switch::Sym, Switch::Mic, Switch::Space, Switch::Dollar]);
    keys.extend([Switch::Backspace, Switch::Enter]);
    for k in keys {
        assert_eq!(verdict(&s, Test::Keys), Verdict::NotTried, "{k:?}");
        s.switch(k);
        assert_eq!(s.sys.tools.testing, Some(Test::Keys), "{k:?}");
    }
    assert_eq!(verdict(&s, Test::Keys), Verdict::Passed);
    s.keys(&[Key::Enter]);
    assert_eq!(s.sys.tools.testing, Some(Test::Touch));
    for y in (95..300).step_by(42) {
        assert_eq!(verdict(&s, Test::Touch), Verdict::NotTried);
        s.swipe(Point::new(24, y), Point::new(216, y));
    }
    assert_eq!(verdict(&s, Test::Touch), Verdict::Passed);
    // Four pictures, and then the question.
    s.keys(&[Key::Enter, Key::Enter, Key::Enter, Key::Enter, Key::Enter, Key::Enter]);
    assert_eq!((s.sys.tools.testing, verdict(&s, Test::Display)), (Some(Test::Display), Verdict::NotTried));
    s.tap(70, 303);
    assert_eq!((s.sys.tools.testing, verdict(&s, Test::Display)), (Some(Test::Lights), Verdict::Failed));
    s.tap(20, 303);
    assert_eq!((s.sys.tools.testing, verdict(&s, Test::Lights)), (Some(Test::Sound), Verdict::Passed));
    // Without a tone nobody can have heard it.
    s.keys(&[Key::Enter]);
    assert_eq!(s.sys.tools.request, Some(Request::TrySound));
    s.tap(220, 303);
    // This part says nothing, and later that it is broken.
    assert_eq!((s.sys.tools.testing, verdict(&s, Test::Sound)), (Some(Test::Microphone), Verdict::NotTried));
    wait(&mut s);
    assert_eq!(verdict(&s, Test::Microphone), Verdict::NotTried);
    s.sys.tools.finding.works = Some(false);
    wait(&mut s);
    assert_eq!(verdict(&s, Test::Microphone), Verdict::Failed);
    s.keys(&[Key::Home]);
    assert_eq!((s.sys.tools.testing, s.sys.tested().day), (None, Some(TODAY)));
    // Old numbers of the motion sensor are no movement, a turned device is one.
    s.open(Id::HardwareStep, Test::Motion as u32);
    for (gravity, want) in
        [([0, 0, -99], Verdict::NotTried), ([5, -31, -94], Verdict::NotTried), ([0, 90, 9], Verdict::Passed)]
    {
        for _ in 0..3 {
            wait(&mut s);
        }
        assert_eq!(verdict(&s, Test::Motion), Verdict::NotTried);
        s.sys.tools.gravity = gravity;
        wait(&mut s);
        assert_eq!(verdict(&s, Test::Motion), want, "{gravity:?}");
    }
    // Nobody can have felt what did not shake, and only the owner knows.
    s.open(Id::HardwareStep, Test::Vibration as u32);
    s.keys(&[Key::Enter]);
    assert_eq!((s.sys.tools.request, verdict(&s, Test::Vibration)), (Some(Request::TryShake), Verdict::NotTried));
    wait(&mut s);
    assert_eq!(verdict(&s, Test::Vibration), Verdict::NotTried);
    s.tap(75, 303);
    assert_eq!(verdict(&s, Test::Vibration), Verdict::Passed);
    // A cable that was in all the time proves nothing.
    for before in [true, false] {
        s.sys.set_tested(Tested::default());
        s.sys.plugged = before;
        s.open(Id::HardwareStep, Test::Usb as u32);
        wait(&mut s);
        assert_eq!(verdict(&s, Test::Usb), Verdict::NotTried);
        s.sys.plugged = !before;
        wait(&mut s);
        assert_eq!(verdict(&s, Test::Usb), Verdict::Passed);
    }
    // A part that is switched off, or not there, has not failed.
    s.sys.bluetooth = false;
    s.open(Id::HardwareStep, Test::Bluetooth as u32);
    wait(&mut s);
    assert_eq!(verdict(&s, Test::Bluetooth), Verdict::NotTried);
    s.sys.wifi = false;
    s.open(Id::HardwareStep, Test::Wifi as u32);
    wait(&mut s);
    assert_eq!(verdict(&s, Test::Wifi), Verdict::NotTried);
}

/// The calendar comes back to the event that was just made or moved, so that
/// Delete means that one.
#[test]
fn a_saved_event_is_the_chosen_one() {
    for (view, repeat) in [('D', false), ('W', false), ('M', false), ('G', false), ('D', true)] {
        let mut s = Stage::new();
        s.open(Id::Calendar, 0);
        s.keys(&[Key::Command(view), Key::Command('N')]);
        s.type_text("Choir");
        assert_eq!(s.shell.screen(), Id::EventEdit);
        let new = (0..64).find(|id| s.sys.text(Field::EventTitle, *id).is_some_and(|t| t.text() == "Choir"));
        let new = new.expect("it has its title");
        let t = s.sys.times(new).unwrap();
        // In the evening of the next day; one that repeats began a week ago.
        let day = TODAY + i32::from(!repeat);
        let (from, to) = (1140, 1200);
        let series = Times { day: TODAY - 7, from, to, repeat: Repeat::Weekly, ..t };
        s.sys.set_times(new, if repeat { series } else { Times { day, from, to, ..t } });
        let before = (0..).map_while(|i| s.sys.event(day, i)).count();
        s.tap(10, 10);
        assert_eq!(s.shell.screen(), Id::Calendar, "{view}");
        s.settle();
        s.keys(&[Key::Command('T')]);
        // Of a series only this day, the first answer; else the question.
        s.keys(if repeat { &[Key::Enter] } else { &[Key::Right, Key::Enter] });
        assert_eq!((0..).map_while(|i| s.sys.event(day, i)).count(), before - 1, "{view}");
        assert!((0..).map_while(|i| s.sys.event(day, i)).all(|e| e.id != new), "{view}: another one is gone");
    }
}

/// Letters look for a file, as in every list with names.
#[test]
fn letters_find_a_file() {
    let mut s = Stage::new();
    s.open(Id::Files, 0);
    s.type_text("no");
    s.keys(&[Key::Command('C')]);
    assert_eq!(s.sys.carried().unwrap().name, *"north-coast.hmap");
}

/// Changing the PIN in the settings, up to the offer of a recovery code.
fn new_pin(s: &mut Stage) {
    s.open(Id::LockSetup, 0);
    s.keys(&[Key::Enter]);
    for pin in ["270924", "2222", "2222"] {
        s.type_text(pin);
        s.keys(&[Key::Enter]);
    }
}

/// As at the first start: until the end of the code was typed, the device
/// keeps its old lock. `narrator.rs` hears what it says then.
#[test]
fn a_new_pin_counts_with_its_recovery_code() {
    for (steps, counts) in [(0, false), (1, false), (2, false), (3, true)] {
        let mut s = Stage::new();
        new_pin(&mut s);
        assert_eq!(s.sys.vault.pin, "270924");
        if steps > 0 {
            s.keys(&[Key::Enter]);
            assert_eq!(s.shell.screen(), Id::Recovery);
        }
        if steps > 1 {
            s.type_text(if steps == 2 { "0000" } else { "a5ge" });
            s.keys(&[Key::Enter]);
        }
        if counts {
            assert_ne!(s.shell.screen(), Id::Recovery);
        } else {
            s.keys(&[Key::Leave]);
        }
        let pin = if counts { "2222" } else { "270924" };
        assert_eq!((s.sys.vault.pin.as_str(), s.sys.has_recovery()), (pin, counts), "{steps}");
        assert!(s.sys.recovery().is_empty());
    }
    // With a code on paper already the next PIN counts at once.
    let mut s = Stage::new();
    s.sys.make_recovery("270924");
    s.sys.end_check();
    assert!(s.sys.confirm_recovery());
    new_pin(&mut s);
    assert_eq!(s.sys.vault.pin, "2222");
}

/// "Private" without a lock would only look like one.
#[test]
fn private_without_a_pin_offers_to_set_one() {
    for page in [Id::Notes, Id::NoteEdit] {
        let mut s = Stage::new();
        s.sys.vault.style = LockStyle::Off;
        let id = s.sys.note(0).unwrap().id;
        s.open(page, if page == Id::Notes { 0 } else { id });
        s.keys(&[Key::Command('P')]);
        assert!(!s.sys.note_head(id).unwrap().private);
        assert_eq!(s.shell.screen(), page);
        // Cancel has the focus, and stays on the page.
        s.keys(&[Key::Enter]);
        assert_eq!((s.shell.screen(), s.sys.lock_style()), (page, LockStyle::Off));
        s.keys(&[Key::Command('P'), Key::Right, Key::Enter]);
        assert_eq!(s.shell.screen(), Id::LockSetup);
        // Back from there it is still the same note, and not in the trash.
        s.keys(&[Key::Leave]);
        assert_eq!(s.shell.screen(), page);
        assert!(s.sys.note_head(id).is_some_and(|n| !n.private));
        // The whole way by keys: the PIN has the focus there.
        s.keys(&[Key::Command('P'), Key::Right, Key::Enter, Key::Enter]);
        for _ in 0..2 {
            s.type_text("2222");
            s.keys(&[Key::Enter]);
        }
        s.keys(&[Key::Enter]);
        s.type_text("a5ge");
        s.keys(&[Key::Enter]);
        assert_eq!((s.shell.screen(), s.sys.lock_style()), (page, LockStyle::Pin));
        s.sys.vault.open = [true; 3];
        s.keys(&[Key::Command('P')]);
        assert!(s.sys.note_head(id).unwrap().private);
    }
}

/// The same for the other three, in the list and on the page of one.
#[test]
fn nothing_is_private_without_a_pin() {
    let pages = [
        (Record::Event, Id::Calendar, Id::EventEdit),
        (Record::Contact, Id::Contacts, Id::ContactCard),
        (Record::Contact, Id::Contacts, Id::ContactEdit),
        (Record::Task, Id::Tasks, Id::TaskEdit),
    ];
    for (kind, list, page) in pages {
        for on_page in [false, true] {
            let mut s = Stage::new();
            s.sys.vault.style = LockStyle::Off;
            let day = s.sys.now().moment().day;
            let id = match kind {
                Record::Event => s.sys.event(day, 0).unwrap().id,
                Record::Contact => s.sys.contact_row(0).unwrap().id,
                _ => s.sys.task_row(0).unwrap().id,
            };
            let at = if on_page { page } else { list };
            s.open(at, if on_page { id } else { 0 });
            s.keys(&[Key::Command('P')]);
            assert!(s.says("No PIN is set"), "{at:?}");
            s.keys(&[Key::Enter]);
            assert_eq!((s.shell.screen(), s.sys.is_private(kind, id)), (at, Some(false)));
            s.keys(&[Key::Command('P'), Key::Right, Key::Enter]);
            assert_eq!(s.shell.screen(), Id::LockSetup, "{at:?}");
            s.keys(&[Key::Leave]);
            // It is there still: the question was not the one about deleting.
            assert_eq!((s.shell.screen(), s.sys.is_private(kind, id)), (at, Some(false)));
            s.sys.vault.style = LockStyle::Pin;
            s.sys.vault.open = [true; 3];
            s.keys(&[Key::Command('P')]);
            assert_eq!(s.sys.is_private(kind, id), Some(true), "{at:?}");
            s.keys(&[Key::Command('P')]);
            assert_eq!(s.sys.is_private(kind, id), Some(false), "{at:?}");
        }
    }
}

#[test]
fn notes_show_one_category_by_a_key() {
    let mut s = Stage::new();
    s.open(Id::Notes, 0);
    let all = s.sys.notes();
    // The first line is all of them.
    s.keys(&[Key::Command('L'), Key::Down, Key::Enter]);
    assert_eq!(s.sys.shown_category(Record::Note), Some(0));
    assert!(s.sys.notes() < all);
    s.keys(&[Key::Command('L'), Key::Up, Key::Enter]);
    assert_eq!((s.sys.shown_category(Record::Note), s.sys.notes()), (None, all));
}

/// From anywhere on a page of the clock to the one beside it, without the way
/// up to their names.
#[test]
fn arrows_turn_the_tabs_of_the_clock() {
    use Key::{Down, Left, Right};
    let steps: [(u32, &[Key], u32); 6] = [
        // Down to the lengths, and past the end of their row.
        (2, &[Down, Left, Left], 1),
        (2, &[Down, Right, Right], 3),
        // Twice, since the names have the focus then.
        (2, &[Down, Left, Left, Left], 0),
        (1, &[Right], 2),
        (0, &[Down, Right], 1),
        // The last one stays.
        (3, &[Right], 3),
    ];
    for (from, keys, to) in steps {
        let mut s = Stage::new();
        s.open(Id::Clock, from);
        s.keys(keys);
        s.settle();
        let mut same = Stage::new();
        same.open(Id::Clock, to);
        // The list of alarms has the focus at first.
        same.keys(if to == 1 { &[Key::Up] } else { &[] });
        same.settle();
        assert!(*s.frame() == *same.frame(), "{from} {keys:?}");
    }
    // Among the lengths an arrow still goes from one to the next.
    let mut s = Stage::new();
    s.open(Id::Clock, 2);
    s.keys(&[Down, Left, Right, Key::Enter]);
    assert_eq!(s.sys.timer().all, 180);
}

/// `sym` and Backspace: out of a text that is not empty, and what was typed
/// stays typed.
#[test]
fn one_key_leaves_any_text() {
    let mut s = Stage::new();
    let id = s.sys.note(0).unwrap().id;
    // From the list, which is where the way back leads.
    let from_notes = |s: &mut Stage, page, arg| {
        s.open(Id::Notes, 0);
        s.shell.go(&mut s.sys, page, arg, s.now);
        s.settle();
    };
    from_notes(&mut s, Id::NoteEdit, id);
    s.type_text("Quince");
    s.keys(&[Key::Backspace]);
    s.switch(Switch::Sym);
    s.switch(Switch::Backspace);
    assert_eq!(s.shell.screen(), Id::Notes);
    assert!(s.sys.note_text(id).unwrap().text().contains("Quinc"));
    // Out of the search in a note, which is still the note.
    from_notes(&mut s, Id::NoteEdit, id);
    s.keys(&[Key::Command('F')]);
    s.type_text("Qui");
    s.keys(&[Key::Leave]);
    assert_eq!(s.shell.screen(), Id::NoteEdit);
    s.keys(&[Key::Leave]);
    assert_eq!(s.shell.screen(), Id::Notes);
    for (page, arg) in
        [(Id::ContactEdit, 1), (Id::Find, 0), (Id::Zone, 0), (Id::Code, 1), (Id::Terminal, 0), (Id::Calculator, 0)]
    {
        from_notes(&mut s, page, arg);
        assert_eq!(s.shell.screen(), page);
        s.type_text("12");
        s.keys(&[Key::Leave]);
        assert_eq!(s.shell.screen(), Id::Notes, "{page:?}");
    }
    // On a sheet of signs it closes the sheet, and no more.
    s.open(Id::NoteEdit, id);
    s.keys(&[Key::Symbols, Key::Leave]);
    assert_eq!(s.shell.screen(), Id::NoteEdit);
    s.type_text("s");
    assert!(s.sys.note_text(id).unwrap().text().contains('s'));
}

#[test]
fn a_tunnel_is_entered_switched_and_forgotten() {
    let mut s = Stage::new();
    s.open(Id::Wifi, 0);
    s.tap(80, 70);
    assert_eq!(s.shell.screen(), Id::Vpn, "from the row below the switch");
    // By hand; without a server it is not taken.
    s.tap(40, 303);
    assert_eq!(s.shell.screen(), Id::VpnEdit);
    s.tap(30, 303);
    assert_eq!((s.shell.screen(), s.sys.vpn()), (Id::VpnEdit, None));
    // The tab that has the missing field is open now.
    s.tap(150, 162);
    s.type_text("vpn.example.org");
    s.tap(30, 303);
    assert_eq!(s.shell.screen(), Id::Vpn);
    assert_eq!(s.sys.vpn().unwrap().way, VpnWay::Off);
    s.tap(214, 38);
    assert!(s.sys.vpn().unwrap().on);
    // Its key goes to the clipboard.
    s.tap(60, 200);
    s.open(Id::NoteEdit, 0);
    s.keys(&[Key::Command('V')]);
    assert!(s.sys.text_of(0).contains("HIgo9xNzJMWLKASShiTqIybxZ0U3wGLiUeJ1PKf8ykw="));
    s.open(Id::Vpn, 0);
    s.keys(&[Key::Command('T'), Key::Enter]);
    assert!(s.sys.vpn().is_some(), "Enter means no");
    s.keys(&[Key::Command('T'), Key::Right, Key::Enter]);
    assert_eq!(s.sys.vpn(), None);
}

#[test]
fn a_tunnel_is_set_up_from_settings() {
    let mut s = Stage::new();
    s.open(Id::Settings, 0);
    s.tap(100, 73);
    assert_eq!(s.shell.screen(), Id::Vpn);
    s.tap(200, 303);
    assert_eq!(s.shell.screen(), Id::VpnFiles);
    s.tap(100, 73);
    assert_eq!(s.shell.screen(), Id::VpnOpened);
    s.keys(&[Key::Enter, Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Vpn);
    assert!(s.sys.vpn().unwrap().on);
    // Another file in place of it.
    s.keys(&[Key::Command('O')]);
    assert_eq!(s.shell.screen(), Id::VpnFiles);
    s.tap(9, 9);
    assert_eq!(s.shell.screen(), Id::Vpn);
    s.tap(9, 9);
    assert_eq!(s.shell.screen(), Id::Settings);
}

#[test]
fn a_tunnel_from_the_card() {
    let mut s = Stage::new();
    assert!(s.sys.open_vpn_file(0));
    s.open(Id::VpnOpened, 0);
    s.keys(&[Key::Enter]);
    assert!(s.sys.vpn().unwrap().on);
    assert_eq!(s.shell.screen(), Id::VpnOpened, "it asks what to do with the file");
    s.keys(&[Key::Enter]);
    assert_eq!((s.shell.screen(), s.sys.vpn_file()), (Id::Vpn, VpnFile::Nothing));
}

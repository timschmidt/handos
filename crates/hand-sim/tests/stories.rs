//! Whole stories through the real services: only keys, touches, time and the
//! power switch, and what the screens then show.

use hand_apps::Id;
use hand_apps::services::*;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::{script, village};
use hand_ui::{Key, Switch};

/// Thursday 24 December 2026, the day that the simulator starts on.
const TODAY: i32 = 20_811;

fn boot(disk: &Disk) -> Sim<Real> {
    let mut s = Sim::new(start(disk.clone(), vec![village::build()]).unwrap());
    s.started();
    s
}

fn play(s: &mut Sim<Real>, script: &str) {
    script::run(s, script, 1).unwrap();
}

#[test]
fn make_an_event_restart_and_find_it() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    // The calendar's New makes an event at the next hour; its title is typed.
    play(&mut s, "open calendar; tap 30 303");
    assert_eq!(s.stage.shell.screen(), Id::EventEdit);
    s.stage.type_text("Dentist, bring the X-ray");
    s.wait(1500);
    drop(s);

    let mut s = boot(&disk);
    play(&mut s, "open find; type dent");
    s.wait(200);
    s.stage.keys(&[Key::Down, Key::Enter]);
    s.stage.settle();
    assert_eq!(s.stage.shell.screen(), Id::EventEdit);
    let e = s.stage.sys.event(TODAY, 0).unwrap();
    assert_eq!(e.title, "Dentist, bring the X-ray");
    assert_eq!((e.from, e.to), (660, 720));
}

#[test]
fn write_a_note_pull_the_power_and_read_it() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    play(&mut s, "open notes; tap 30 303");
    assert_eq!(s.stage.shell.screen(), Id::NoteEdit);
    s.stage.type_text("Hut rules");
    s.stage.keys(&[Key::Enter]);
    s.stage.type_text("Boots off");
    s.wait(1500);
    // More is typed, and the power goes in the middle of storing it.
    s.stage.type_text(", last out closes the gas");
    disk.store.cut_after(Some(3));
    s.wait(1500);
    drop(s);
    disk.store.cut_after(None);

    let mut s = boot(&disk);
    play(&mut s, "open notes; key enter");
    assert_eq!(s.stage.shell.screen(), Id::NoteEdit);
    let id = s.stage.sys.note(0).unwrap().id;
    assert_eq!(s.stage.sys.note_text(id).unwrap().text(), "Hut rules\nBoots off");
}

#[test]
fn an_alarm_rings_from_the_real_calendar() {
    let mut s = boot(&Disk::new());
    play(&mut s, "open calendar; tap 30 303; type Lunch");
    let id = s.stage.sys.event(TODAY, 0).unwrap().id;
    let t = s.stage.sys.times(id).unwrap();
    s.stage.sys.set_times(id, hand_apps::services::Times { alarms: [10].into_iter().collect(), ..t });
    s.forward(8);
    assert_eq!(s.stage.shell.screen(), Id::EventEdit);
    s.forward(1);
    assert_eq!(s.stage.shell.screen(), Id::Alarm);
}

#[test]
fn a_private_note_needs_the_pin_after_locking() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    // The first PIN, with the recovery code that comes with it.
    play(
        &mut s,
        "open setup; key enter; key enter; key enter; key enter; key enter; key enter; key enter; type 2468; key enter; \
         wait 300",
    );
    assert_eq!(s.stage.shell.screen(), Id::Recovery);
    let code = s.stage.sys.recovery();
    assert_eq!(code.len(), 34);
    s.stage.type_text(&code[30..]);
    s.stage.keys(&[Key::Enter]);
    play(&mut s, "open notes; tap 30 303; type The gate code is 2491");
    let id = s.stage.sys.note(0).unwrap().id;
    assert!(s.stage.sys.set_private(Record::Note, id, true));
    // The side key locks the device, and with it the notes.
    s.stage.switch(Switch::Side);
    s.stage.settle();
    assert!(s.stage.sys.note(0).unwrap().title.is_empty());
    assert!(s.stage.sys.note_text(id).is_none());
    drop(s);

    // After a restart there is the lock before everything else.
    let mut s = boot(&disk);
    assert_eq!(s.stage.shell.screen(), Id::Lock);
    assert!(s.stage.sys.note(0).unwrap().title.is_empty());
    play(&mut s, "press space; type 1111; key enter; wait 300");
    assert_eq!((s.stage.shell.screen(), s.stage.sys.tries().wrong), (Id::Pin, 1));
    play(&mut s, "type 2468; key enter; wait 300");
    assert_eq!(s.stage.shell.screen(), Id::Launcher);
    assert_eq!(s.stage.sys.note_text(id).unwrap().text(), "The gate code is 2491");
    // The recovery code of the first day still opens it.
    s.stage.switch(Switch::Side);
    s.stage.settle();
    play(&mut s, "press space; type 1111; key enter; wait 300; open recover 0");
    s.stage.type_text(&code.to_lowercase());
    play(&mut s, "key enter; type 97531; key enter; type 97531; key enter; wait 300");
    assert_eq!(s.stage.shell.screen(), Id::Launcher);
    assert_eq!(s.stage.sys.note_text(id).unwrap().text(), "The gate code is 2491");
}

/// What stands in the vault is in no file as it was typed, opens after a
/// restart, and its codes are those of RFC 6238.
#[test]
fn the_vault_keeps_its_secrets_to_itself() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let sys = &mut s.stage.sys;
    sys.set_code("", LockStyle::Pin, "2468", false);
    s.wait(300);
    play(&mut s, "open vault 0; tap 95 303");
    assert_eq!(s.stage.shell.screen(), Id::SecretEdit);
    // The secret of the RFC's examples, with eight digits.
    let secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
    s.stage.keys(&[Key::Down, Key::Down]);
    s.stage.type_text(&format!("otpauth://totp/Quokka:sam?secret={secret}&issuer=Quokka&digits=8"));
    s.stage.keys(&[Key::Enter]);
    assert_eq!(s.stage.shell.screen(), Id::Vault);
    let e = s.stage.sys.secret(0, 0).unwrap();
    assert_eq!((e.title.as_str(), e.sub.as_str()), ("Quokka", "sam"));
    let mut code = |unix| {
        s.stage.sys.set_time(unix, hand_pim::zone::Zone::Floating, 0);
        s.stage.sys.code(e.id).unwrap()
    };
    assert_eq!(code(1_111_111_109).digits, "0708 1804");
    assert_eq!((code(1_111_111_111).digits.as_str(), code(1_111_111_111).left), ("1405 0471", 29));

    play(&mut s, "open vault 1; tap 95 303; type Wombat; key down; type sam; key down; type numbat-7; key enter");
    let id = s.stage.sys.secret(1, 0).unwrap().id;
    // What this version does not show must live through a change.
    play(&mut s, "open vault 1; key enter; tap 205 303; type s; key enter; wait 500");
    assert_eq!(s.stage.sys.secret(1, 0).unwrap().title, "Wombats");
    assert_eq!(s.stage.sys.secret(1, 0).unwrap().id, id);
    s.stage.switch(Switch::Side);
    assert_eq!((s.stage.sys.secrets(0), s.stage.sys.secrets(1)), (0, 0));
    s.wait(3000);
    drop(s);
    for part in [&disk.store, &disk.lock, &disk.settings, &disk.hosts] {
        let bytes = part.bytes();
        for word in ["Quokka", "GEZDGNBV", "12345678901234567890", "Wombat", "numbat", "2468"] {
            assert!(!bytes.windows(word.len()).any(|w| w == word.as_bytes()), "{word}");
        }
    }

    let mut s = boot(&disk);
    play(&mut s, "press space; type 2468; key enter; wait 300; open vault 1");
    let mut password: hand_ui::Str<64> = hand_ui::Str::new();
    s.stage.sys.reveal(id, Piece::Password, &mut password);
    assert_eq!(password, "numbat-7");
    // Undo brings back what was deleted, and only a real delete is one.
    play(&mut s, "key menu; wait 200; tap 60 250");
    s.stage.sys.trash_secret(id);
    assert_eq!(s.stage.sys.secrets(1), 0);
    s.stage.sys.restore_secret(id);
    assert_eq!(s.stage.sys.secret(1, 0).unwrap().title, "Wombats");
}

/// Ten wrong tries, with the setting that erases: the vault and private
/// notes are gone, also those in the trash, and the PIN and everything else
/// stay.
#[test]
fn ten_wrong_tries_erase_what_is_locked() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let sys = &mut s.stage.sys;
    sys.set_pref(Pref::EraseVault, 1);
    let (open, private, thrown) = (sys.add_note(), sys.add_note(), sys.add_note());
    for (id, text) in [(open, "Rice"), (private, "Secret"), (thrown, "Hidden")] {
        sys.note_text(id).unwrap().splice(0..0, text);
        sys.organiser.save().unwrap();
    }
    assert!(sys.set_private(Record::Note, private, true) && sys.set_private(Record::Note, thrown, true));
    sys.trash_note(thrown);
    sys.make_key("handos").unwrap();
    sys.set_code("", LockStyle::Pin, "2468", false);
    s.wait(300);
    s.stage.switch(Switch::Side);
    for wrong in 1..=10 {
        s.stage.sys.try_code(Lock::Device, "1111");
        s.wait(300);
        assert_eq!(s.stage.sys.tries().wrong, wrong);
        let wait = u64::from(s.stage.sys.tries().wait) * 1000;
        s.stage.now += wait;
        s.beat();
    }
    s.stage.sys.try_code(Lock::Device, "2468");
    s.wait(300);
    assert!(s.stage.sys.is_open(Lock::Device));
    assert_eq!((s.stage.sys.secrets(2), s.stage.sys.notes()), (0, 1));
    assert_eq!(s.stage.sys.note(0).unwrap().title, "Rice");
    s.stage.sys.restore_note(thrown);
    assert_eq!(s.stage.sys.notes(), 1);
    // The old copies go without waiting for a quiet moment.
    while s.stage.sys.organiser.has_remains() {
        s.stage.sys.work();
    }
    let bytes = disk.store.bytes();
    for word in ["Secret", "Hidden"] {
        assert!(!bytes.windows(word.len()).any(|w| w == word.as_bytes()), "{word}");
    }
}

#[test]
fn settings_outlive_a_restart() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    s.stage.sys.set_pref(Pref::Hours24, 0);
    s.stage.sys.set_pref(Pref::Region, -1);
    s.stage.sys.set_level(Level::Volume, 35);
    s.stage.sys.set_flag(Flag::Silent, true);
    s.stage.sys.set_radio(Radio::Gps, false);
    s.stage.sys.set_mesh_name("Kestrel");
    let w = Wake { minute: 405, name: "Early bus".into(), days: 31, day: 0, on: true, ..Wake::default() };
    s.stage.sys.set_wake(0, &w);
    let steps = disk.settings.steps();
    s.wait(3000);
    let first = disk.settings.steps() - steps;
    // Another change writes no more than itself.
    s.stage.sys.set_level(Level::Volume, 40);
    s.wait(3000);
    assert!(disk.settings.steps() - steps - first < 5, "{first}");
    drop(s);
    let s = boot(&disk);
    let sys = &s.stage.sys;
    assert_eq!((sys.pref(Pref::Hours24), sys.pref(Pref::Region)), (0, -1));
    assert_eq!((sys.level(Level::Volume), sys.flag(Flag::Silent)), (40, true));
    assert_eq!((sys.radio(Radio::Gps).on, sys.mesh_name().as_str()), (Some(false), "Kestrel"));
    let kept = sys.wake(0).unwrap();
    assert_eq!(Wake { id: 0, ..kept }, w);
}

#[test]
fn a_contact_is_made_and_looked_up() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    for name in ["Sam", "Priya", "Fox"] {
        play(&mut s, "open contacts; tap 30 303");
        assert_eq!(s.stage.shell.screen(), Id::ContactEdit);
        s.stage.type_text(name);
    }
    drop(s);
    // The last one was typed less than a second ago: that much is lost.
    let mut s = boot(&disk);
    play(&mut s, "open contacts; type pri");
    assert_eq!(s.stage.sys.contacts(), 1);
    assert_eq!(s.stage.sys.contact_row(0).unwrap().name, "Priya");
}

/// False in what a script starts with `&`: that ignores SIGINT, and so does
/// every program below it, a shell and what runs in it too.
fn heeds_ctrl_c() -> bool {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let ignored = status.lines().find_map(|l| l.strip_prefix("SigIgn:"));
    ignored.and_then(|l| u64::from_str_radix(l.trim(), 16).ok()).is_none_or(|bits| bits & 2 == 0)
}

/// Only a test that says so starts a program.
#[test]
fn a_shell_answers_and_its_end_is_told() {
    let mut all = start(Disk::new(), Vec::new()).unwrap();
    all.1.allow_shell(&mut all.0, "/bin/sh".into());
    let mut s = Sim::new(all);
    s.started();
    let rows =
        |s: &Sim<Real>| (0..28).map(|y| s.stage.sys.console.row_text(y).trim_end().to_string()).collect::<Vec<_>>();
    // Real time passes for the other process, so this waits for it: up to a
    // minute, as the PC may have much else to do. The device's clock keeps pace,
    // or it would lock itself meanwhile.
    let until = |s: &mut Sim<Real>, what: &str| {
        for _ in 0..6000 {
            s.wait(10);
            if rows(s).iter().any(|r| r == what) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("no {what:?} in {:#?}", rows(s));
    };
    script::run(&mut s, "open hosts; key enter; wait 200", 1).unwrap();
    assert_eq!(s.stage.shell.screen(), Id::Terminal);
    s.stage.type_text("PS1='> '; echo $((6*7)); stty size");
    s.stage.keys(&[Key::Enter]);
    until(&mut s, "42");
    until(&mut s, "21 40");
    // On its side there is more room, and the program hears of it.
    s.stage.keys(&[Key::Command('W')]);
    s.wait(200);
    s.stage.type_text("stty size");
    s.stage.keys(&[Key::Enter]);
    until(&mut s, "28 80");
    // Large letters are fewer, either way.
    for (turn, size) in [(false, "18 53"), (true, "15 30")] {
        s.stage.sys.set_pref(Pref::RowSize, 1);
        if turn {
            s.stage.keys(&[Key::Command('W')]);
        }
        s.wait(200);
        s.stage.type_text("stty size");
        s.stage.keys(&[Key::Enter]);
        until(&mut s, size);
    }
    // Ctrl-C stops what runs. The shell throws away what it has read by then,
    // so the next line has to wait for its prompt, as anybody would.
    until(&mut s, ">");
    if heeds_ctrl_c() {
        // Once it has said something, it is what Ctrl-C reaches.
        s.stage.type_text("sh -c 'echo runs; exec sleep 1000'");
        s.stage.keys(&[Key::Enter]);
        until(&mut s, "runs");
        s.stage.keys(&[Key::Ctrl('c')]);
        until(&mut s, ">");
    } else {
        eprintln!("Ctrl-C was not tried: whoever started this test has it ignored");
    }
    s.stage.type_text("echo back");
    s.stage.keys(&[Key::Enter]);
    until(&mut s, "back");
    s.stage.type_text("exit");
    s.stage.keys(&[Key::Enter]);
    for _ in 0..6000 {
        s.wait(10);
        if matches!(s.stage.sys.console.link(), Link::Closed(_)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    s.stage.keys(&[Key::Command('H')]);
    assert_eq!(s.stage.shell.screen(), Id::Hosts);
}

/// Messages with somebody who answers, through the mesh's own protocol.
#[test]
fn a_message_is_relayed_delivered_and_answered() {
    let mut s = boot(&Disk::new());
    // Sam's advert comes over the ridge.
    s.wait(10_000);
    let sam = (0..).map_while(|i| s.stage.sys.node(i)).find(|n| n.name == "Sam Bright").unwrap();
    assert!(sam.heard == Some(0) && sam.chat.is_some());
    let chat = sam.chat.unwrap();
    s.stage.open(Id::Conversation, chat);
    s.stage.type_text("Are you up yet?");
    // What the button does; a tap here would let seconds pass unseen, and
    // what passed while typing has to reach the air first.
    s.wait(100);
    s.stage.sys.send(chat);
    let state = |s: &Sim<Real>| s.stage.sys.message(chat, 0).and_then(|m| m.delivery);
    let mut seen = Vec::new();
    for _ in 0..80 {
        if let Some(d) = state(&s)
            && seen.last() != Some(&d)
        {
            seen.push(d);
        }
        s.wait(100);
    }
    let ridge = Delivery::Relayed("Ridge Repeater".into());
    assert_eq!(seen, [Delivery::Waiting, Delivery::Sent, ridge, Delivery::Delivered]);
    // Meanwhile we are elsewhere, and a banner tells of the answer.
    s.stage.open(Id::Launcher, 0);
    s.wait(20_000);
    assert_eq!((s.stage.sys.unread(), s.stage.sys.unread_from().as_str()), (1, "Sam"));
    let answer = s.stage.sys.message(chat, 0).unwrap();
    assert_eq!((answer.text.as_str(), answer.hops, answer.delivery), ("Leaving in ten minutes", Some(1), None));
    s.stage.open(Id::Conversation, chat);
    assert_eq!(s.stage.sys.unread(), 0);
}

#[test]
fn a_message_to_somebody_out_of_reach_fails_in_the_end() {
    let mut s = boot(&Disk::new());
    s.wait(10_000);
    let kestrel = (0..).map_while(|i| s.stage.sys.node(i)).find(|n| n.name == "Kestrel").unwrap();
    let chat = kestrel.chat.unwrap();
    s.stage.open(Id::Conversation, chat);
    s.stage.type_text("Hello?");
    s.stage.tap(218, 267);
    s.wait(120_000);
    assert_eq!(s.stage.sys.message(chat, 0).unwrap().delivery, Some(Delivery::Failed));
    assert_eq!(s.stage.sys.message(chat, 1), None);
}

#[test]
fn a_group_hears_and_the_mesh_stays_silent_when_off() {
    let mut s = boot(&Disk::new());
    s.wait(10_000);
    let group = s.stage.sys.channel(1).unwrap();
    assert_eq!((group.name.as_str(), group.public), ("Ridge group", false));
    s.stage.sys.draft(group.chat).unwrap().splice(0..0, "On my way");
    s.stage.sys.send(group.chat);
    s.wait(30_000);
    let last = s.stage.sys.message(group.chat, 0).unwrap();
    assert_eq!((last.author.as_str(), last.delivery), ("Sam Bright", None));
    assert!(matches!(s.stage.sys.message(group.chat, 1).unwrap().delivery, Some(Delivery::Relayed(_))));
    // Without the radio nothing goes out, and what was written waits for it.
    s.stage.sys.rest.mesh = false;
    s.wait(1000);
    let sent = s.helpers.air.sent;
    s.stage.sys.draft(group.chat).unwrap().splice(0..0, "Unheard");
    s.stage.sys.send(group.chat);
    s.wait(60_000);
    assert_eq!(s.stage.sys.message(group.chat, 0).unwrap().delivery, Some(Delivery::Waiting));
    assert_eq!(s.helpers.air.sent, sent);
    s.stage.sys.rest.mesh = true;
    s.wait(30_000);
    assert!(s.helpers.air.sent > sent);
    let m = (0..3).filter_map(|i| s.stage.sys.message(group.chat, i)).find(|m| m.text.as_str() == "Unheard");
    assert!(matches!(m.unwrap().delivery, Some(Delivery::Sent | Delivery::Relayed(_))));
}

/// Deleted by hand, brought back days and a restart later; and programs,
/// which have their own way back, are not touched by emptying.
#[test]
fn a_note_comes_back_from_the_trash() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    play(&mut s, "open notes; tap 30 303; type Hut rules");
    s.wait(1500);
    let id = s.stage.sys.note(0).unwrap().id;
    let program = s.stage.sys.create_program("Tea", "pub fn view(s) {}\n").unwrap();
    s.stage.sys.trash_program(program);
    s.stage.sys.trash_note(id);
    drop(s);

    let mut s = boot(&disk);
    s.forward(3 * 1440);
    play(&mut s, "open trash");
    let t = s.stage.sys.thrown_at(0).unwrap();
    assert_eq!((s.stage.sys.thrown(), t.what, &*t.title, t.since.unwrap().1), (2, Waste::Note, "Hut rules", 27));
    play(&mut s, "tap 30 303");
    assert_eq!((s.stage.sys.thrown(), &*s.stage.sys.note(0).unwrap().title), (1, "Hut rules"));

    s.stage.sys.trash_note(id);
    play(&mut s, "open trash; tap 205 303; key right; key enter; wait 100");
    assert_eq!(s.stage.shell.screen(), Id::Trash);
    s.stage.sys.restore_note(id);
    assert_eq!((s.stage.sys.thrown(), s.stage.sys.notes()), (0, 0));
    // By its id, also after a restart; but not after the trash was emptied.
    assert!(!s.stage.sys.bring_back(Waste::Program, program));
    assert_eq!(s.stage.sys.programs(), 0);
}

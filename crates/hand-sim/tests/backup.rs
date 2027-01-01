//! Backups and going back to one, as the owner does it: by keys and by
//! fingers, over the real services. The format and every single step of it are
//! tried in `hand-system`, `tests/backup.rs`.

use hand_apps::Id;
use hand_apps::services::*;
use hand_sim::card::Card;
use hand_sim::flash::Flash;
use hand_sim::machine::{Disk, Sim, Unit, audio_model, start_unit_with};
use hand_sim::script;
use hand_ui::{Key, Switch};

const PIN: &str = "2468";
/// 24 December 2026, 10:41.
const START: i64 = 20_811 * 86_400 + 38_460;
const FOLDER: &str = "/HandOS/Backups";

type Device = Sim<Unit>;

fn boot_at(disk: &Disk, card: Card, start: i64) -> Device {
    let all = start_unit_with(disk.clone(), Vec::new(), card, audio_model).unwrap();
    let mut s = Sim::at(all, start);
    s.started();
    s.wait(1500);
    s
}

fn boot(disk: &Disk, card: Card) -> Device {
    boot_at(disk, card, START)
}

/// It lies there untouched for so many minutes.
fn lie(s: &mut Device, minutes: u32) {
    for _ in 0..minutes / 10 {
        s.stage.now += 600_000;
        s.beat();
        s.wait(300);
    }
}

fn play(s: &mut Device, script: &str) {
    script::run(s, script, 1).unwrap();
}

/// The power goes, or the system restarts: the card stays in its slot.
fn restart(mut s: Device, disk: &Disk) -> Device {
    let now = START + (s.stage.now / 1000) as i64;
    let card = s.helpers.eject(&mut s.stage.sys).unwrap();
    drop(s);
    boot_at(disk, card, now)
}

fn unlock(s: &mut Device) {
    assert_eq!(s.stage.shell.screen(), Id::Lock);
    play(s, &format!("press space; type {PIN}; key enter; wait 300"));
    assert!(s.stage.sys.is_open(Lock::Device), "{:?}", s.stage.sys.check());
}

/// The first PIN, and the recovery code that comes with it.
fn set_pin(s: &mut Device, pin: &str) -> String {
    s.stage.sys.set_code("", LockStyle::Pin, pin, true);
    s.wait(300);
    let code = s.stage.sys.recovery().to_string();
    assert!(s.stage.sys.confirm_recovery(), "{code}");
    s.stage.sys.end_check();
    s.wait(300);
    code
}

fn note(s: &mut Device, text: &str, private: bool) -> u32 {
    let sys = &mut s.stage.sys;
    let id = sys.add_note();
    sys.note_text(id).unwrap().splice(0..0, text);
    assert!(!private || sys.set_private(Record::Note, id, true));
    s.wait(1500);
    id
}

/// The titles of all notes, in their order.
fn notes(s: &mut Device) -> Vec<String> {
    let sys = &mut s.stage.sys;
    let mut all: Vec<_> = (0..).map_while(|i| sys.note(i)).map(|n| n.title.to_string()).collect();
    all.sort();
    all
}

fn secrets(s: &Device) -> Vec<String> {
    (0..s.stage.sys.secrets(1)).map(|i| s.stage.sys.secret(1, i).unwrap().title.to_string()).collect()
}

fn add_secret(s: &mut Device, title: &str) {
    play(
        s,
        &format!("open vault 1; tap 95 303; type {title}; key down; type sam; key down; type x-7; key enter; wait 500"),
    );
    assert!(secrets(s).iter().any(|t| t == title));
}

/// By fingers, from the settings on.
fn back_up(s: &mut Device) {
    let before = s.helpers.names(FOLDER).len();
    play(s, "open backup; wait 500; tap 50 303; wait 800");
    assert_eq!(s.stage.sys.backup_state(), BackupState::Rest);
    assert_eq!(s.helpers.names(FOLDER).len(), before + 1);
    s.wait(300);
}

/// The row of the page that says this, chosen by keys alone.
fn choose(s: &mut Device, i: usize) {
    play(s, "open backup; wait 500");
    let on = s.stage.sys.pref(Pref::NightBackup);
    s.stage.keys(&vec![Key::Down; i]);
    s.stage.keys(&[Key::Enter]);
    assert_eq!(s.stage.sys.pref(Pref::NightBackup), on, "the switch was pressed");
    s.wait(100);
    assert_eq!(s.stage.shell.screen(), Id::BackupOpened);
}

/// Yes, and everything until the system restarts.
fn agree(s: &mut Device) {
    play(s, "key enter; wait 800");
    assert_eq!(s.stage.sys.backup_state(), BackupState::Checked);
    assert!(s.stage.says("Go back to this backup?"));
    play(s, "key right; key enter; wait 800");
    assert_eq!(s.stage.sys.backup_state(), BackupState::Restarting);
    assert!(s.helpers.restarts && s.stage.says("The device starts again now"));
    // Nothing leads away from that.
    play(s, "key back; key home; key menu; wait 300");
    assert_eq!(s.stage.shell.screen(), Id::BackupOpened);
}

/// A device with something of everything, and a backup of it on the card. Then
/// things are changed.
fn lived_in(disk: &Disk) -> (Device, String) {
    let mut s = boot(disk, Card::sample());
    let code = set_pin(&mut s, PIN);
    note(&mut s, "Rice", false);
    note(&mut s, "Where the key is", true);
    add_secret(&mut s, "Wombat");
    s.stage.sys.set_pref(Pref::SpeechVolume, 30);
    s.wait(1500);
    back_up(&mut s);
    note(&mut s, "Later", false);
    add_secret(&mut s, "Numbat");
    s.stage.sys.set_pref(Pref::SpeechVolume, 90);
    s.wait(1500);
    (s, code)
}

fn is_as_saved(s: &mut Device) {
    assert_eq!(notes(s), ["Rice", "Where the key is"]);
    assert_eq!(secrets(s), ["Wombat"]);
    assert_eq!(s.stage.sys.pref(Pref::SpeechVolume), 30);
}

#[test]
fn going_back_by_keys_and_back_again() {
    let disk = Disk::new();
    let (mut s, _) = lived_in(&disk);
    let id = (0..).map_while(|i| s.stage.sys.note(i)).find(|n| n.title == "Rice").unwrap().id;
    s.stage.sys.note_text(id).unwrap().splice(0..4, "Salt");
    s.wait(1500);
    choose(&mut s, 0);
    assert!(s.stage.says("1 note") && s.stage.says("under the lock of this device."));
    agree(&mut s);
    let mut s = restart(s, &disk);
    unlock(&mut s);
    is_as_saved(&mut s);
    // What was there before is on the card as well.
    play(&mut s, "open backup; wait 800");
    let all: Vec<_> = (0..).map_while(|i| s.stage.sys.backup(i)).map(|b| b.kind).collect();
    assert_eq!(all, [BackupKind::Before, BackupKind::ByHand]);
    assert!(s.stage.says("Before a restore"));
    choose(&mut s, 0);
    agree(&mut s);
    let mut s = restart(s, &disk);
    unlock(&mut s);
    assert_eq!(notes(&mut s), ["Later", "Salt", "Where the key is"]);
    assert_eq!(secrets(&s), ["Numbat", "Wombat"]);
    assert_eq!(s.stage.sys.pref(Pref::SpeechVolume), 90);
}

/// Nobody can read in the file what is sealed, and it says what it is without
/// a PIN.
#[test]
fn what_is_sealed_is_sealed_in_the_file() {
    let (mut s, code) = lived_in(&Disk::new());
    let name = s.helpers.names(FOLDER).remove(0);
    assert_eq!(name, "2026-12-24 10.41.hbk");
    let file = s.helpers.contents(&format!("{FOLDER}/{name}")).unwrap();
    let has = |word: &str| file.windows(word.len()).any(|w| w == word.as_bytes());
    assert!(has("Rice"));
    for word in ["Where the key", "Wombat", "x-7", PIN, &code, &code.replace(' ', "")] {
        assert!(!has(word), "{word}");
    }
}

/// The same bytes in other chips.
fn copy(d: &Disk) -> Disk {
    let new = Disk::new();
    let pairs = |d: &Disk| {
        [&d.store, &d.messages, &d.lock, &d.settings, &d.hosts, &d.games, &d.keyboards, &d.networks, &d.slot]
            .map(Flash::clone)
    };
    for (to, from) in pairs(&new).iter().zip(pairs(d)) {
        assert!(to.restore(0, &from.bytes()));
    }
    new
}

/// The power goes while the backup is put in place, in each of the stores and
/// as often as it takes.
#[test]
fn the_power_goes_at_the_start_after_it() {
    let disk = Disk::new();
    let (mut s, _) = lived_in(&disk);
    choose(&mut s, 0);
    agree(&mut s);
    let Card::Memory(card) = s.helpers.eject(&mut s.stage.sys).unwrap() else { unreachable!() };
    drop(s);
    let mut failed = 0;
    for chip in 0..5 {
        for cut in [0, 1, 2, 5, 17, 60, 150, 260, 300, 520, 900] {
            let disk = copy(&disk);
            let chip = [&disk.store, &disk.settings, &disk.messages, &disk.slot, &disk.lock][chip];
            chip.cut_after(Some(cut));
            failed += u32::from(start_unit_with(disk.clone(), Vec::new(), Card::sample(), audio_model).is_err());
            chip.cut_after(None);
            let mut s = boot(&disk, Card::Memory(card.clone()));
            unlock(&mut s);
            is_as_saved(&mut s);
        }
    }
    assert!(failed > 10, "{failed}");
    let mut s = boot(&disk, Card::Memory(card));
    unlock(&mut s);
    is_as_saved(&mut s);
    // And nothing of it is left to do.
    s.wait(3000);
    let mut s = restart(s, &disk);
    unlock(&mut s);
    note(&mut s, "New", false);
    let mut s = restart(s, &disk);
    unlock(&mut s);
    assert_eq!(notes(&mut s), ["New", "Rice", "Where the key is"]);
}

/// The old device is lost, and nobody has written down the code.
#[test]
fn another_device_without_the_code() {
    let old = Disk::new();
    let (mut s, _) = lived_in(&old);
    let card = s.helpers.eject(&mut s.stage.sys).unwrap();
    let disk = Disk::new();
    let mut s = boot(&disk, card);
    note(&mut s, "Of the new one", false);
    choose(&mut s, 0);
    assert!(s.stage.says("It was made under another lock. With the recovery code"));
    agree(&mut s);
    let mut s = restart(s, &disk);
    // It has no PIN, as before.
    assert!(s.stage.sys.is_open(Lock::Device) && s.stage.sys.lock_style() == LockStyle::Off);
    assert_eq!(notes(&mut s), ["Rice"]);
    assert!(secrets(&s).is_empty());
    assert_eq!(s.stage.sys.pref(Pref::SpeechVolume), 30);
    // Its own vault works.
    set_pin(&mut s, PIN);
    add_secret(&mut s, "Quoll");
    note(&mut s, "Hidden", true);
    let mut s = restart(s, &disk);
    unlock(&mut s);
    assert_eq!((notes(&mut s), secrets(&s)), (vec!["Hidden".into(), "Rice".into()], vec!["Quoll".into()]));
}

/// With the code everything opens, under the PIN of the new device.
#[test]
fn another_device_with_the_code() {
    let old = Disk::new();
    let (mut s, code) = lived_in(&old);
    let card = s.helpers.eject(&mut s.stage.sys).unwrap();
    for pin in ["", "97531"] {
        let disk = Disk::new();
        let Card::Memory(copy) = &card else { unreachable!() };
        let mut s = boot(&disk, Card::Memory(copy.clone()));
        if !pin.is_empty() {
            set_pin(&mut s, pin);
        }
        choose(&mut s, 0);
        play(&mut s, "tap 190 303; wait 300");
        assert_eq!(s.stage.shell.screen(), Id::Recover);
        assert!(s.stage.says("that belong to this backup."));
        // First one that is wrong.
        let wrong: String = code.chars().map(|c| if c == 'A' { 'B' } else { 'A' }).collect();
        for (typed, ok) in [(&wrong, false), (&code, true)] {
            s.stage.type_text(typed);
            play(&mut s, "key enter; wait 300");
            if !pin.is_empty() && s.stage.says("PIN") {
                play(&mut s, &format!("type {pin}; key enter; wait 1000"));
            }
            s.wait(1000);
            assert_eq!(s.stage.shell.screen() == Id::BackupOpened, ok, "{pin}");
            if !ok {
                play(&mut s, "key back; wait 200; open backup; wait 300; open backupopened 0; tap 190 303; wait 300");
            }
        }
        assert!(s.stage.says("Go back to this backup?"), "{:?} {pin:?}", s.stage.sys.backup_state());
        play(&mut s, "key right; key enter; wait 800");
        assert!(s.helpers.restarts);
        let mut s = restart(s, &disk);
        if !pin.is_empty() {
            assert_eq!(s.stage.shell.screen(), Id::Lock);
            play(&mut s, &format!("press space; type {pin}; key enter; wait 300"));
        }
        assert!(s.stage.sys.is_open(Lock::Device));
        s.stage.sys.try_code(Lock::Vault, pin);
        s.wait(500);
        is_as_saved(&mut s);
        // The recovery code is that of the backup now.
        assert!(s.stage.sys.has_recovery());
    }
}

/// Files that somebody has damaged, and some that are none.
#[test]
fn damaged_files_are_shown_and_left_alone() {
    let disk = Disk::new();
    let (mut s, _) = lived_in(&disk);
    let name = s.helpers.names(FOLDER).remove(0);
    let good = s.helpers.contents(&format!("{FOLDER}/{name}")).unwrap();
    let mut bad = good.clone();
    bad[9000] ^= 1;
    assert!(s.helpers.lay(&format!("{FOLDER}/2026-12-25 00.00.hbk"), &bad));
    assert!(s.helpers.lay(&format!("{FOLDER}/short.hbk"), &good[..5000]));
    assert!(s.helpers.lay(&format!("{FOLDER}/note.hbk"), b"hello"));
    let card = s.helpers.eject(&mut s.stage.sys).unwrap();
    s.helpers.insert(&mut s.stage.sys, Some(card)).unwrap();
    play(&mut s, "open backup; wait 800");
    let fits: Vec<_> = (0..).map_while(|i| s.stage.sys.backup(i)).map(|b| b.fit).collect();
    // That one byte is found only when all is read.
    assert_eq!(fits.iter().filter(|f| **f == BackupFit::Good).count(), 2, "{fits:?}");
    assert_eq!(fits.iter().filter(|f| **f == BackupFit::Damaged).count(), 2, "{fits:?}");
    for (i, fit) in fits.iter().enumerate() {
        play(&mut s, &format!("open backup; wait 300; open backupopened {i}; key enter; wait 800"));
        let state = s.stage.sys.backup_state();
        match fit {
            BackupFit::Good => assert!(matches!(state, BackupState::Checked | BackupState::Failed(_)), "{state:?}"),
            _ => {
                assert_eq!(state, BackupState::Rest);
                s.stage.frame();
                assert!(s.stage.says("This file is damaged or not whole."));
            }
        }
        play(&mut s, "key back; key back; wait 200");
    }
    let mut s = restart(s, &disk);
    unlock(&mut s);
    assert_eq!(notes(&mut s), ["Later", "Rice", "Where the key is"]);
}

/// Every night one, if it lies there with power; and never more than wanted.
#[test]
fn every_night_one() {
    let disk = Disk::new();
    let mut s = boot(&disk, Card::sample());
    s.stage.sys.rest.plugged = true;
    note(&mut s, "Rice", false);
    // Until the afternoon of the same day there is one that nobody had made.
    lie(&mut s, 60);
    assert_eq!(s.helpers.names(FOLDER).len(), 1);
    lie(&mut s, 10 * 60);
    assert_eq!(s.helpers.names(FOLDER).len(), 1);
    // Midnight and three o'clock.
    for night in 2..=9 {
        lie(&mut s, 1440);
        assert_eq!(s.helpers.names(FOLDER).len(), night.min(7), "night {night}");
    }
    // On the battery alone, and with the switch off.
    let last = |s: &mut Device| s.helpers.names(FOLDER).into_iter().max().unwrap();
    let before = last(&mut s);
    s.stage.sys.set_pref(Pref::NightBackup, 0);
    lie(&mut s, 1440);
    assert_eq!(last(&mut s), before);
    s.stage.sys.set_pref(Pref::NightBackup, 1);
    s.stage.sys.rest.plugged = false;
    s.stage.sys.rest.battery = Battery { percent: 29, ..s.stage.sys.rest.battery };
    lie(&mut s, 1440);
    assert_eq!(last(&mut s), before);
    s.stage.sys.rest.plugged = true;
    lie(&mut s, 10);
    assert!(last(&mut s) > before);
}

/// That of the night gives way to somebody who wants the card, one that was
/// asked for does not.
#[test]
fn the_night_gives_way() {
    let mut s = boot(&Disk::new(), Card::sample());
    s.stage.sys.rest.plugged = true;
    play(&mut s, "open files; wait 300");
    let sys = &mut s.stage.sys;
    // First it looks at what there is.
    assert!(sys.night(30));
    assert_eq!(sys.backup_state(), BackupState::Looking);
    s.wait(1000);
    let sys = &mut s.stage.sys;
    assert!(sys.night(30), "it is due");
    assert!(matches!(sys.backup_state(), BackupState::Making(_)));
    // The page was open all evening.
    assert!(!sys.backup_stops(0));
    assert!(sys.backup_stops(u64::MAX));
    sys.look_at(Id::Launcher);
    assert!(!sys.backup_stops(u64::MAX));
    s.wait(1000);
    play(&mut s, "open backup; wait 300");
    s.stage.tap(50, 303);
    let sys = &mut s.stage.sys;
    sys.look_at(Id::Files);
    assert!(matches!(sys.backup_state(), BackupState::Making(_)) && !sys.backup_stops(u64::MAX));
}

/// The card stays in while it is written to.
#[test]
fn the_card_is_not_ejected_while_a_backup_is_made() {
    let mut s = boot(&Disk::new(), Card::sample());
    play(&mut s, "open backup; wait 500");
    s.stage.tap(50, 303);
    assert!(matches!(s.stage.sys.backup_state(), BackupState::Making(_)));
    assert!(s.stage.says("Everything inside is being copied"));
    s.stage.sys.request(Request::EjectCard);
    assert!(matches!(s.stage.sys.card_use(), CardUse::Held(_)));
    s.wait(1000);
    assert_eq!((s.stage.sys.backup_state(), s.helpers.names(FOLDER).len()), (BackupState::Rest, 1));
}

/// A locked device that was started anew cannot prove that a backup is its
/// own, so it says what to do.
#[test]
fn after_a_start_it_waits_for_the_pin() {
    let disk = Disk::new();
    let (s, _) = lived_in(&disk);
    let mut s = restart(s, &disk);
    s.stage.sys.rest.plugged = true;
    lie(&mut s, 20 * 60);
    assert_eq!(s.helpers.names(FOLDER).len(), 1);
    play(&mut s, "press space");
    play(&mut s, &format!("type {PIN}; key enter; wait 300"));
    s.stage.switch(Switch::Side);
    // It was opened once: that is enough for all nights.
    lie(&mut s, 90);
    assert_eq!(s.helpers.names(FOLDER).len(), 2);
}

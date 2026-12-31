//! What a page promises happens, on a device with nothing invented: each test
//! goes through the screens, as its owner does.

use hand_apps::Id;
use hand_apps::services::*;
use hand_sim::machine::{Disk, Sim, Unit, audio_model, start_unit};
use hand_sim::script;

/// Thursday 24 December 2026, the day that the simulator starts on.
const TODAY: i32 = 20_811;

fn boot(disk: &Disk) -> Sim<Unit> {
    let mut s = Sim::new(start_unit(disk.clone(), Vec::new(), audio_model).unwrap());
    s.started();
    // The first page of a new device asks where it is.
    s.stage.open(Id::Launcher, 0);
    s
}

fn play(s: &mut Sim<Unit>, script: &str) {
    script::run(s, script, 1).unwrap();
}

#[test]
fn a_row_opens_its_choice_wherever_it_is_touched() {
    let mut s = boot(&Disk::new());
    for x in [20, 90, 225] {
        play(&mut s, &format!("open calendar; tap 30 303; type Run; tap {x} 133; wait 300; key down; key enter"));
        let id = s.stage.sys.event(TODAY, 0).unwrap().id;
        assert_eq!(s.stage.sys.times(id).unwrap().repeat, Repeat::Daily, "{x}");
        s.stage.sys.trash(Record::Event, id);
    }
}

/// In the command bar others stand beside a choice, or nothing does.
#[test]
fn a_choice_in_the_bar_leaves_its_neighbours_alone() {
    let mut s = boot(&Disk::new());
    play(&mut s, "open contacts; tap 30 303; type Zoe; tap 30 303; tap 100 37; wait 300; tap 100 303; wait 300");
    assert!(!s.stage.says("Categories…"));
    let id = s.stage.sys.contact_row(0).unwrap().id;
    assert!(!s.stage.sys.contact(id).unwrap().star);
    play(&mut s, "tap 167 303; wait 300");
    assert!(s.stage.sys.contact(id).unwrap().star);
    play(&mut s, "tap 215 303; wait 300");
    assert!(s.stage.says("Categories…"));
}

/// The pictures of the design show a count, a chart and shares that nothing on
/// the device finds out.
#[test]
fn no_page_waits_for_numbers_that_nobody_counts() {
    let mut s = boot(&Disk::new());
    play(&mut s, "open settingspage 6; wait 5000");
    assert!(s.stage.says("Eject") && !s.stage.says("Recordings"));
    play(&mut s, "open power; wait 5000");
    assert!(s.stage.says("Battery saver") && !s.stage.says("Last 48 hours"));
    // The row is where it is seen.
    play(&mut s, "tap 215 110");
    assert!(s.stage.sys.flag(Flag::Saver));
    play(&mut s, "open radios; wait 5000");
    assert!(s.stage.says("GPS") && !s.stage.says("Not measured yet"));
}

#[test]
fn a_radio_that_aeroplane_mode_keeps_off_says_so() {
    let mut s = boot(&Disk::new());
    let on = |s: &Sim<Unit>, r| s.stage.sys.radio(r).on == Some(true);
    play(&mut s, "open radios; tap 215 75");
    assert!(on(&s, Radio::Wifi));
    play(&mut s, "tap 215 42; tap 215 141");
    assert!(!on(&s, Radio::Wifi) && s.stage.says("Aeroplane mode keeps it off."));
    play(&mut s, "wait 9000; key panel; tap 40 60");
    assert!(!on(&s, Radio::Wifi) && s.stage.says("Aeroplane mode keeps it off."));
    // What was on comes back, and what was tapped meanwhile does not.
    play(&mut s, "open radios; tap 215 42");
    assert!(on(&s, Radio::Wifi) && !on(&s, Radio::Mesh));
}

#[test]
fn a_reminder_that_cannot_ring_is_not_taken_silently() {
    let mut s = boot(&Disk::new());
    let over = "That time is over: this does not ring";
    let due = |s: &Sim<Unit>| {
        let id = s.stage.sys.task_row(0).unwrap().id;
        let t = s.stage.sys.task(id).unwrap();
        (t.due, t.remind)
    };
    // It is 10:41. Nine o'clock, which the page offers, is tomorrow's.
    play(&mut s, "open tasks; tap 30 303; type Call; tap 100 160; key enter");
    assert_eq!(due(&s), (Some(TODAY + 1), Some(540)));
    assert!(!s.stage.says(over));
    // Today it would not ring, and without a day it has none.
    play(&mut s, "tap 100 76; key down; key enter");
    assert_eq!(due(&s), (Some(TODAY), Some(540)));
    assert!(s.stage.says(over));
    play(&mut s, "tap 100 76; key enter");
    assert_eq!(due(&s), (None, None));

    // The event starts at eleven; an hour before that is over, five minutes are not.
    play(&mut s, "wait 9000; open calendar; tap 30 303; type Lunch; tap 100 163; key down; key down; key enter");
    assert!(!s.stage.says(over));
    play(&mut s, "tap 100 163; key down; key down; key down; key down; key enter");
    assert!(s.stage.says(over));
}

#[test]
fn a_secret_note_is_seen_and_copied() {
    let mut s = boot(&Disk::new());
    play(&mut s, "open vault; tap 30 303; wait 300");
    assert!(s.stage.says("Nothing to copy"));
    // Written from the codes, it is listed with the logins.
    play(&mut s, "wait 9000; press sym o; type Shed; tap 150 80; type third brick; tap 30 303; wait 300");
    assert!(s.stage.says("Shed"));
    play(&mut s, "tap 30 303; wait 300");
    assert!(s.stage.says("Copied for one minute"));
    play(&mut s, "open notes; tap 30 303; press sym v; wait 300; tap 30 303; wait 300");
    assert!(s.stage.says("third brick"));
}

/// Locks the device with 2468, and goes past the offer of recovery words.
fn set_pin(s: &mut Sim<Unit>) {
    play(s, "open locksetup; key enter; type 2468; key enter; type 2468; key enter; wait 3000; tap 200 303; wait 3000");
}

#[test]
fn a_locked_note_asks_for_the_pin_before_it_is_copied() {
    let mut s = boot(&Disk::new());
    set_pin(&mut s);
    play(&mut s, "open notes; tap 30 303; type Gate code; key enter; type 2491; press sym p; tap 30 303; wait 9000");
    for letter in ['c', 'd'] {
        play(&mut s, "open vault; wait 300; tap 210 303; wait 300; open notes; wait 300");
        assert!(s.stage.says("Unlock to read"));
        play(&mut s, &format!("press sym {letter}; wait 300"));
        assert!(s.stage.says("Enter PIN") && !s.stage.says("Copied"), "{letter}");
        play(&mut s, "type 2468; key enter; wait 3000");
        assert!(s.stage.says("2491"));
    }
    play(&mut s, "open vault; wait 300; tap 210 303; wait 300; open notes; press sym t; wait 300");
    assert!(s.stage.says("Delete “Private”? It stays in Trash for 30 days."));
}

/// The buttons over a list do something with its rows: without any they say so.
#[test]
fn a_button_over_an_empty_list_says_why_nothing_happens() {
    let mut s = boot(&Disk::new());
    // Eject: then there are neither files nor books nor pictures.
    play(&mut s, "open settingspage 6; wait 1500; tap 40 303; wait 2500");
    for (page, x) in [("recorder", 108), ("pictures", 30), ("pictures", 80), ("books", 30), ("files", 30)] {
        play(&mut s, &format!("wait 9000; open {page}; wait 1500; tap {x} 303; wait 300"));
        assert!(s.stage.says("There is nothing in this list"), "{page} {x}");
    }
}

#[test]
fn an_announce_that_goes_nowhere_says_so() {
    let mut s = boot(&Disk::new());
    play(&mut s, "open messages; press sym r; wait 500; tap 210 163; wait 3000; tap 45 303; wait 300");
    assert!(s.stage.says("Connect over Wi-Fi is off"));
}

/// Its marks are renamed and moved with it. The bar went to them, and Delete
/// took them instead.
#[test]
fn the_bar_stays_on_a_recording_with_marks() {
    let mut s = boot(&Disk::new());
    let files = |s: &Sim<Unit>| (0..s.stage.sys.files()).map(|i| s.stage.sys.file(i).unwrap().name).collect::<Vec<_>>();
    let is_there = |s: &Sim<Unit>, name: &str| files(s).iter().any(|f| f.as_str() == name);
    for then in ["", "press sym x; wait 300; key back; wait 1500; press sym v; wait 2000"] {
        play(&mut s, "open recorder; wait 500; tap 30 303; wait 2500; tap 210 303; wait 1500; tap 30 303; wait 1500");
        play(&mut s, "open files; wait 2000; type r; wait 500; key enter; wait 1500; key up; key up");
        play(&mut s, "press sym e; wait 300; press sym a; key back; type Talk.flac; key enter; wait 2000");
        play(&mut s, then);
        assert!(is_there(&s, "Talk.flac") && is_there(&s, "Talk.marks.txt"), "{then} {:?}", files(&s));
        play(&mut s, "press sym t; wait 2000");
        assert!(!is_there(&s, "Talk.flac"), "{then} {:?}", files(&s));
        play(&mut s, "key back; wait 1500");
    }
}

/// The first start went on with a PIN of two digits, and set none.
#[test]
fn a_pin_that_is_too_short_does_not_look_set() {
    let mut s = boot(&Disk::new());
    for digits in ["", "12"] {
        play(&mut s, &format!("open setup 5; wait 300; type {digits}; tap 205 303; wait 500"));
        assert!(s.stage.says("At least 4 digits") && s.stage.says("Step 4 of 4"), "{digits}");
        play(&mut s, "wait 9000");
    }
    play(&mut s, "type 34; key enter; wait 3000");
    assert!(!s.stage.says("Step 4 of 4") && !s.stage.sys.recovery().is_empty());
}

/// The bar went on to a hit that was not on the page, and Enter opened it.
#[test]
fn find_opens_what_is_seen_and_says_that_there_is_more() {
    let mut s = boot(&Disk::new());
    for i in 1..=8 {
        play(&mut s, &format!("open notes; press sym n; type Boat {i}; tap 30 303"));
    }
    play(&mut s, "open find; type boat; wait 1000");
    assert!(s.stage.says("There are more: type more letters"));
    let seen: Vec<_> = (1..=8).filter(|i| s.stage.says(&format!("Boat {i}"))).collect();
    play(&mut s, "key down; key down; key down; key down; key down; key down; key down; key enter; wait 500");
    let last = format!("Boat {}", seen.last().unwrap());
    assert!(s.stage.says(&last) && !s.stage.says("All apps"), "{last} {seen:?}");
    play(&mut s, "open find; type boat 7; wait 1000");
    assert!(s.stage.says("Boat 7") && !s.stage.says("There are more: type more letters"));
}

#[test]
fn a_position_without_anybody_to_send_it_to() {
    let mut s = boot(&Disk::new());
    play(&mut s, "open gps; wait 300; tap 205 303; wait 9000");
    assert!(s.stage.says("Restart") && s.stage.sys.fix().is_some());
    play(&mut s, "tap 86 303; wait 300");
    assert!(s.stage.says("There is no conversation to send it to"));
}

/// Without a day there was no next one, and the first tick ended it.
#[test]
fn a_task_that_repeats_comes_back() {
    let mut s = boot(&Disk::new());
    play(&mut s, "open tasks; press sym n; type Water; tap 60 134; wait 300; key down; key enter; wait 300");
    let id = s.stage.sys.task_row(0).unwrap().id;
    let of = |s: &Sim<Unit>| s.stage.sys.task(id).map(|t| (t.due, t.repeat, t.done)).unwrap();
    assert_eq!(of(&s), (Some(TODAY), Repeat::Daily, false));
    play(&mut s, "tap 30 303; wait 300; press space; wait 500");
    assert_eq!(of(&s), (Some(TODAY + 1), Repeat::Daily, false));
    // Due, "No day".
    play(&mut s, "key enter; wait 500; tap 60 78; wait 300; tap 120 195; wait 300");
    assert_eq!(of(&s), (None, Repeat::Never, false));
}

/// Types this at the lock screen, whatever has to be waited for first.
fn unlock_with(s: &mut Sim<Unit>, pin: &str) {
    s.stage.now += u64::from(s.stage.sys.tries().wait) * 1000;
    s.beat();
    play(s, &format!("press space; type {pin}; key enter; wait 500"));
}

/// Ten wrong PINs erase the vault, and the owner found it empty one day.
#[test]
fn the_owner_is_told_what_ten_wrong_pins_have_erased() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    set_pin(&mut s);
    play(&mut s, "open vault 1; tap 95 303; type Shed; key down; type sam; key down; type brick; key enter; wait 500");
    assert_eq!(s.stage.sys.secrets(1), 1);
    play(&mut s, "open notes; tap 30 303; type Gate code; press sym p; wait 9000");
    s.stage.sys.set_pref(Pref::EraseVault, 1);
    play(&mut s, "wait 3000; press side");
    for _ in 0..10 {
        unlock_with(&mut s, "1111");
        play(&mut s, "key back");
    }
    let day = s.stage.sys.now();
    let told = "This was erased: 1 entry of the vault, 1 private entry.";
    // Whoever has tried learns nothing, on either page.
    for page in ["press side; wait 1500", "press space; wait 1500"] {
        play(&mut s, page);
        assert!(!s.stage.says("Erased") && !s.stage.says("This was erased:"), "{page}");
    }
    // Neither does a restart tell it.
    let mut s = boot(&disk);
    play(&mut s, "wait 1500");
    assert!(!s.stage.says("This was erased:"));
    unlock_with(&mut s, "2468");
    assert!(s.stage.says(told) && s.stage.says("There were 10 wrong codes."));
    let date = format!("{} Dec 2026, {:02}:{:02}:", day.day, day.hour, day.minute);
    assert!(s.stage.says(&date), "{date}");
    // It stays: over the lock, and over a restart.
    play(&mut s, "press side; wait 1500");
    assert!(!s.stage.says("This was erased:"));
    unlock_with(&mut s, "2468");
    assert!(s.stage.says(told));
    let mut s = boot(&disk);
    unlock_with(&mut s, "2468");
    assert!(s.stage.says(told));
    // A finger or a key of the moment before does not answer it.
    play(&mut s, "wait 1500; key enter; wait 300");
    assert!(!s.stage.says("This was erased:"));
    play(&mut s, "press side");
    unlock_with(&mut s, "2468");
    assert!(s.stage.sys.is_open(Lock::Device) && !s.stage.says("This was erased:"));
    let mut s = boot(&disk);
    unlock_with(&mut s, "2468");
    assert!(s.stage.sys.is_open(Lock::Device) && !s.stage.says("This was erased:"));
}

/// The star was on the page of the contact only, and nobody saw in the list
/// who has one.
#[test]
fn the_list_shows_who_is_a_favourite() {
    let mut s = boot(&Disk::new());
    for name in ["Zoe", "Abel", "Mia"] {
        play(&mut s, &format!("open contacts; tap 30 303; type {name}; tap 30 303"));
    }
    let names = |s: &Sim<Unit>| (0..3).map(|i| s.stage.sys.contact_row(i).unwrap().name).collect::<Vec<_>>();
    play(&mut s, "open contacts; wait 6000");
    let (order, before) = (names(&s), *s.stage.frame());
    // Zoe is the last one.
    play(&mut s, "tap 100 85; wait 300; tap 167 303; wait 300; open contacts; wait 6000");
    let after = *s.stage.frame();
    assert_eq!((names(&s), order[2].as_str()), (order.clone(), "Zoe"));
    // The third row is another one now, and nothing else.
    let both = hand_sim::pixels(&before).zip(hand_sim::pixels(&after));
    let ys: Vec<_> = (0..).zip(both).filter(|(_, (a, b))| a != b).map(|(i, _)| i / 240).collect();
    assert!(ys.len() > 30 && ys.iter().all(|y| (70..94).contains(y)), "{ys:?}");
}

/// Without a card Music left Home, and all apps behind it moved.
#[test]
fn apps_keep_their_places_without_a_card_and_say_that_it_is_missing() {
    let mut s = boot(&Disk::new());
    // The question about the time zone comes by itself, once.
    play(&mut s, "key home; wait 9000");
    // Without the title bar, which has the clock. The letters put the focus
    // on the same app each time.
    let apps = |s: &mut Sim<Unit>| {
        play(s, "key home; type cal; wait 9000");
        assert!(s.stage.shell.sheet().is_none() && s.stage.says("Reader") && s.stage.says("Music"));
        hand_sim::pixels(s.stage.frame()).skip(22 * 240).collect::<Vec<_>>()
    };
    let before = apps(&mut s);
    // Eject.
    play(&mut s, "open settingspage 6; wait 1500; tap 40 303; wait 2500");
    assert!(!s.stage.sys.has(Part::Card));
    assert!(apps(&mut s) == before);
    // By its name in Home, as its owner opens it.
    play(&mut s, "type mu; key enter; wait 500");
    assert_eq!(s.stage.shell.screen(), Id::Music);
    for page in ["music", "library", "recorder", "pictures", "books", "maps", "files"] {
        play(&mut s, &format!("open {page}; wait 1500"));
        assert!(s.stage.says("No card"), "{page}");
    }
}

/// It showed Bluetooth with a dash, and said "Not available" to a finger.
#[test]
fn the_quick_panel_has_only_what_works() {
    let mut s = boot(&Disk::new());
    play(&mut s, "key panel; wait 500");
    for there in ["Wi-Fi", "Mesh", "GPS", "Night", "Silent"] {
        assert!(s.stage.says(there), "{there}");
    }
    assert!(!s.stage.says("Bluetooth") && !s.stage.says("Cellular") && !s.stage.says("–"));
    // The third one is GPS now, and the fifth Silent.
    play(&mut s, "tap 200 60; wait 300; tap 120 115; wait 300");
    assert!(s.stage.sys.radio(Radio::Gps).on == Some(true) && s.stage.sys.flag(Flag::Silent));
}

/// "Details" went to Wi-Fi, whatever was chosen.
#[test]
fn each_radio_opens_its_own_page() {
    let mut s = boot(&Disk::new());
    play(&mut s, "open radios; wait 300");
    assert!(!s.stage.says("Details"));
    for (down, page) in [(1, Id::Wifi), (3, Id::Nodes), (5, Id::Gps)] {
        play(&mut s, &format!("open radios; wait 300; {}key enter; wait 300", "key down; ".repeat(down)));
        assert_eq!(s.stage.shell.screen(), page);
    }
}

/// It was said that this list does not listen to letters. It does, on both
/// ways to it, and also after the arrows or a finger have moved it.
#[test]
fn letters_look_up_a_time_zone_at_the_first_start() {
    for first in ["", "key down; key down; ", "swipe 100 250 100 140; wait 500; "] {
        for way in ["key home; wait 9000", "open setup 1; wait 300; key enter; wait 300"] {
            let mut s = boot(&Disk::new());
            play(&mut s, &format!("{way}; {first}type osl; wait 300"));
            assert_eq!(s.stage.shell.screen(), Id::Zone);
            assert!(s.stage.says("Oslo") && !s.stage.says("Abidjan"), "{way}; {first}");
            play(&mut s, "key enter; wait 300");
            assert_ne!(s.stage.shell.screen(), Id::Zone);
            assert_eq!(hand_apps::zones::Place::chosen(s.stage.sys.pref(Pref::Zone)).unwrap().city().as_str(), "Oslo");
        }
    }
}

/// Two letters are Base32 as well, and made a code that no page would take.
#[test]
fn a_word_is_not_the_secret_of_a_code() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    set_pin(&mut s);
    play(&mut s, "open vault 0; tap 95 303; type Forge; key down; key down; type ab; key enter; wait 300");
    // It says why, and what was typed is still there.
    assert_eq!((s.stage.shell.screen(), s.stage.sys.secrets(0)), (Id::SecretEdit, 0));
    assert!(s.stage.says("The secret of a code has at least 16 letters"));
    assert_eq!(s.stage.sys.secret_draft(Piece::Otp).unwrap().text(), "ab");
    // Whoever leaves it so finds it again, also after a restart, and no code.
    play(&mut s, "key home; wait 3000");
    let mut s = boot(&disk);
    unlock_with(&mut s, "2468");
    let id = s.stage.sys.secret(0, 0).unwrap().id;
    play(&mut s, &format!("open secret {id}; wait 300"));
    assert!(s.stage.sys.code(id).is_none() && s.stage.says("not valid"));
    // The rest of it makes it a real one: 16 letters, in groups as pages show them.
    play(
        &mut s,
        &format!("open secretedit {id}; wait 100; key down; key down; type cd efgh ijkl mnop; key enter; wait 300"),
    );
    assert!(s.stage.sys.code(id).is_some());
}

/// What a page has given out is taken however short it is, and a code that is
/// there stays when something else of its entry is changed.
#[test]
fn a_short_secret_that_is_there_goes_on() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    set_pin(&mut s);
    play(
        &mut s,
        "open vault 0; tap 95 303; type Forge; key down; key down; type otpauth://totp/a?secret=GEZDGNBV; key enter",
    );
    play(&mut s, "wait 300");
    let id = s.stage.sys.secret(0, 0).unwrap().id;
    let was = s.stage.sys.code(id).unwrap().digits;
    play(&mut s, &format!("open secretedit {id}; wait 100; type s; key enter; wait 3000"));
    let mut s = boot(&disk);
    unlock_with(&mut s, "2468");
    assert_eq!(s.stage.sys.secret_by_id(id).unwrap().title.as_str(), "Forges");
    assert_eq!(s.stage.sys.code(id).unwrap().digits, was);
}

/// Ticked before the clock was set, it was done for good.
#[test]
fn a_task_that_repeats_waits_for_the_date() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    s.set_clock(0);
    // Repeat, "Every day". Without a date it gets no day.
    play(&mut s, "open tasks; press sym n; type Water; tap 60 134; wait 300; key down; key enter; wait 300");
    let id = s.stage.sys.task_row(0).unwrap().id;
    let of = |s: &Sim<Unit>| s.stage.sys.task(id).map(|t| (t.due, t.repeat, t.done)).unwrap();
    assert_eq!(of(&s), (None, Repeat::Daily, false));
    play(&mut s, "tap 30 303; wait 300; press space; wait 300");
    assert_eq!(of(&s), (None, Repeat::Daily, false));
    assert!(s.stage.says("the date is not known yet"));
    // With the date the first one goes on.
    s.set_clock(i64::from(TODAY) * 86_400 + 43_200);
    play(&mut s, "open tasks; wait 3000; press space; wait 300");
    assert_eq!(of(&s), (Some(TODAY + 1), Repeat::Daily, false));
    // One with a day needs no clock.
    s.set_clock(0);
    play(&mut s, "open tasks; wait 3000; press space; wait 300");
    assert_eq!(of(&s), (Some(TODAY + 2), Repeat::Daily, false));
}

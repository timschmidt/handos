//! A device over empty stores: what it makes of a clock that nobody has set,
//! and how long a step of its own work takes.

mod device;

use device::{Metered, Parts, Traffic, Unit};
use embedded_storage_async::nor_flash::{NorFlash as _, ReadNorFlash as _};
use hand_apps::Id;
use hand_apps::services::*;
use hand_apps::strings::EN;
use hand_settings::{Nor, Store};
use hand_sim::flash::Failed;
use hand_system::bare::Source;
use hand_system::drift::Told;
use hand_system::saver::Charge;
use hand_ui::{Key, Point};

/// 18 Nov 2030, 02:56.
const NOW: i64 = 1_921_200_000;

/// The flash as `hand-settings` wants to see it.
struct Raw(Metered);

impl Nor for Raw {
    type Error = Failed;
    async fn read(&mut self, at: u32, out: &mut [u8]) -> Result<(), Failed> {
        self.0.read(at, out).await
    }
    async fn program(&mut self, at: u32, data: &[u8]) -> Result<(), Failed> {
        self.0.write(at, data).await
    }
    async fn erase(&mut self, at: u32) -> Result<(), Failed> {
        self.0.erase(at, at + hand_settings::SECTOR).await
    }
}

fn drawer(p: &Parts) -> Store<Raw, 3, 96> {
    embassy_futures::block_on(Store::mount(Raw(p.settings()))).unwrap()
}

/// Both values come together, whichever row was taken.
#[test]
fn a_time_without_a_day_does_not_set_the_clock() {
    const TIME: u32 = 7;
    for down in [1, 2] {
        let mut u = Unit::start(&Parts::new(), None);
        u.stage.open(Id::SettingsPage, TIME);
        u.stage.keys(&[Key::Down; 2][..down]);
        u.stage.keys(&[Key::Enter]);
        u.stage.settle();
        u.stage.keys(&[Key::Right, Key::Enter]);
        u.stage.settle();
        assert!(!u.stage.sys.knows_time(), "row {down}: a day alone");
        u.stage.keys(&[Key::Enter]);
        u.stage.settle();
        assert!(u.stage.sys.knows_time(), "row {down}");
        assert!(u.stage.sys.now().moment().is_known() && u.stage.sys.now().year > 2020, "{:?}", u.stage.sys.now());
    }
}

#[test]
fn a_note_gets_its_time_with_the_first_change_after_the_clock() {
    let mut u = Unit::start(&Parts::new(), None);
    let id = u.stage.sys.add_note();
    u.stage.sys.note_text(id).unwrap().splice(0..0, "Shoes");
    u.wait(3000);
    assert!(!u.stage.sys.note(0).unwrap().changed.is_known());
    u.learn_time(NOW);
    u.wait(5000);
    assert!(!u.stage.sys.note(0).unwrap().changed.is_known(), "nobody knows when that was");
    u.stage.sys.note_text(id).unwrap().splice(0..0, "New ");
    u.wait(3000);
    assert_eq!(u.stage.sys.note(0).unwrap().changed, u.stage.sys.now().moment());
}

/// An alarm that rings once, made before the time was known.
#[test]
fn an_alarm_waits_for_the_clock() {
    let mut u = Unit::start(&Parts::new(), None);
    let wake = Wake { on: true, minute: 7 * 60, ..Wake::default() };
    u.stage.sys.set_wake(0, &wake);
    assert_eq!(u.stage.sys.alarm(), None);
    u.learn_time(NOW);
    let now = u.stage.sys.now().moment();
    let w = u.stage.sys.wake(0).unwrap();
    assert!(w.on, "it is not over");
    assert_eq!((w.day, w.minute), (now.day, 7 * 60), "it is before seven");
    assert_eq!(u.stage.sys.alarm().unwrap().at.moment(), Moment { day: now.day, minute: 7 * 60 });
}

/// The first firmware kept the name and the alarms of the sample data. They
/// do not come back, and what the owner sets does.
#[test]
fn invented_settings_are_forgotten() {
    let p = Parts::new();
    let mut old = drawer(&p);
    embassy_futures::block_on(async {
        old.set(0x500, b"Heron").await.unwrap();
        old.set(0x600, &[1; 14]).await.unwrap();
        // The battery saver, from when it did nothing.
        old.set(0x303, &[1]).await.unwrap();
    });
    drop(old);
    let mut u = Unit::start(&p, None);
    assert_eq!((u.stage.sys.mesh_name().as_str(), u.stage.sys.wake(0)), ("", None));
    assert!(!u.stage.sys.flag(Flag::Saver));
    assert!(drawer(&p).keys().all(|k| ![0x303, 0x500, 0x600].contains(&k)));

    u.stage.sys.set_mesh_name("Otter");
    u.stage.sys.set_wake(0, &Wake { on: true, minute: 400, days: 0x1f, ..Wake::default() });
    u.stage.sys.set_flag(Flag::Aeroplane, true);
    u.wait(5000);
    let mut u = Unit::start(&p, None);
    assert_eq!(u.stage.sys.mesh_name(), "Otter");
    assert_eq!(u.stage.sys.wake(0).unwrap().minute, 400);
    assert!(u.stage.sys.flag(Flag::Aeroplane));
    // What is there already is not written again.
    u.wait(1000);
    let before = u.traffic.get();
    u.stage.sys.set_flag(Flag::Aeroplane, true);
    u.wait(5000);
    assert_eq!(u.traffic.get().writes, before.writes);
}

/// The switches come back as they were, although they are off in between.
#[test]
fn aeroplane_mode_forgets_no_radio() {
    let p = Parts::new();
    let start = || {
        let mut u = Unit::start(&p, None);
        u.stage.sys.rest.radios[Radio::Wifi as usize] = Some(false);
        // The firmware says what there is before it loads.
        u.stage.sys.load();
        u
    };
    let mut u = start();
    u.stage.sys.set_radio(Radio::Wifi, true);
    u.wait(4000);
    u.stage.sys.set_flag(Flag::Aeroplane, true);
    u.wait(4000);
    let mut u = start();
    assert_eq!(u.stage.sys.radio(Radio::Wifi).on, Some(false));
    u.stage.sys.set_flag(Flag::Aeroplane, false);
    assert_eq!(u.stage.sys.radio(Radio::Wifi).on, Some(true));
}

/// What was learned about the clock is there after a restart, and is written
/// down once for each measure.
#[test]
fn how_the_clock_goes_is_kept() {
    const DAY: u64 = 86_400_000_000;
    let p = Parts::new();
    let mut u = Unit::start(&p, None);
    u.wait(5000);
    for day in 0..3 {
        // Two seconds slow in a day.
        let utc = NOW * 1_000_000 + (day * (DAY + 2_000_000)) as i64;
        u.stage.sys.rest.drift.heard(Told { utc, at: day * DAY, doubt: 1000, by: Source::Gps });
        if u.stage.sys.rest.drift.take_learned() {
            u.stage.sys.has_learned();
        }
        let before = u.traffic.get().writes;
        u.wait(5000);
        assert_eq!(u.traffic.get().writes > before, day > 0, "day {day}");
    }
    let rate = u.stage.sys.rest.drift.rate();
    assert_eq!(rate, 2314);
    assert_eq!(Unit::start(&p, None).stage.sys.rest.drift.rate(), rate);
}

/// A device that ran empty has a full battery after a night at the charger.
#[test]
fn a_saver_that_came_by_itself_is_not_kept() {
    let p = Parts::new();
    let start = || {
        let mut u = Unit::start(&p, None);
        u.stage.sys.rest.radios[Radio::Wifi as usize] = Some(false);
        u.stage.sys.load();
        u
    };
    let mut u = start();
    u.stage.sys.set_radio(Radio::Wifi, true);
    u.wait(4000);
    u.stage.sys.rest.set_charge(Charge::Low);
    assert_eq!(u.stage.sys.radio(Radio::Wifi).on, Some(false));
    // Anything that stores the settings.
    u.stage.sys.set_mesh_name("Otter");
    u.wait(4000);
    let mut u = start();
    assert_eq!(u.stage.sys.mesh_name(), "Otter");
    assert!(!u.stage.sys.flag(Flag::Saver));
    assert_eq!(u.stage.sys.radio(Radio::Wifi).on, Some(true));
    // The owner's own is.
    u.stage.sys.set_flag(Flag::Saver, true);
    u.wait(4000);
    let mut u = start();
    assert!(u.stage.sys.flag(Flag::Saver));
    u.stage.sys.set_flag(Flag::Saver, false);
    assert_eq!(u.stage.sys.radio(Radio::Wifi).on, Some(true));
}

/// A step holds the interface up. The chip takes 166 µs for each write of a
/// few bytes, and reads 32 KB in some 1.6 ms.
fn most(steps: &[(u64, Traffic)]) -> Traffic {
    steps.iter().fold(Traffic::default(), |m, (_, t)| Traffic {
        reads: m.reads.max(t.reads),
        bytes_read: m.bytes_read.max(t.bytes_read),
        writes: m.writes.max(t.writes),
        bytes_written: m.bytes_written.max(t.bytes_written),
        erases: m.erases.max(t.erases),
    })
}

/// Opening Notes and beginning one after a restart, with few and many there.
#[test]
fn steps_do_not_grow_with_the_records() {
    let after_restart = |notes: usize| {
        let p = Parts::new();
        let mut u = Unit::start(&p, None);
        for i in 0..notes {
            let id = u.stage.sys.add_note();
            u.stage.sys.note_text(id).unwrap().splice(0..0, &format!("Note {i}\nwith some words"));
            u.stage.sys.organiser.save().unwrap();
        }
        u.wait(10_000);
        let mut u = Unit::start(&p, None);
        u.steps.clear();
        u.stage.open(Id::Notes, 0);
        u.wait(500);
        u.stage.keys(&[Key::Command('N')]);
        u.wait(1500);
        u.stage.type_text("Three");
        u.wait(20_000);
        assert_eq!(u.stage.sys.notes(), notes + 1);
        most(&u.steps)
    };
    let (few, many) = (after_restart(2), after_restart(2000));
    println!("{few:?}\n{many:?}");
    assert_eq!(few, many);
    assert!(few.writes <= 2 && few.erases == 0 && few.bytes_read <= 33_000, "{few:?}");
}

/// The first time all of them go to flash, which was 18 ms in one piece.
#[test]
fn settings_are_written_in_steps() {
    let p = Parts::new();
    let mut u = Unit::start(&p, None);
    u.wait(10_000);
    u.steps.clear();
    u.stage.sys.set_pref(Pref::Movement, 1);
    u.wait(5000);
    let m = most(&u.steps);
    println!("{m:?}");
    assert!(m.writes <= 3 * hand_system::kept::AT_ONCE as u32 && m.erases == 0, "{m:?}");
    // A change in the middle of it is not lost.
    u.stage.sys.set_pref(Pref::Movement, 0);
    for _ in 0..3 {
        u.stage.sys.work();
    }
    u.stage.sys.set_pref(Pref::Movement, 1);
    u.stage.sys.set_level(Level::Volume, 20);
    u.wait(5000);
    let u = Unit::start(&p, None);
    assert_eq!((u.stage.sys.pref(Pref::Movement), u.stage.sys.level(Level::Volume)), (1, 20));
}

/// Its switch is a picture of a switch only.
#[test]
fn what_is_missing_cannot_be_switched_on() {
    let mut u = Unit::start(&Parts::new(), None);
    u.stage.swipe(Point::new(100, 10), Point::new(100, 150));
    for r in Radio::ALL {
        u.stage.sys.set_radio(r, true);
        assert_eq!(u.stage.sys.radio(r).on, None);
    }
    for p in [Part::Modem, Part::Audio, Part::Music, Part::ScreenLight, Part::Card] {
        assert!(!u.stage.sys.has(p));
    }
    assert!((0..12).all(|p| p == 0 || !u.stage.sys.setting(p).contains("Wi-Fi")));
    assert_eq!((u.stage.sys.past_calls(), u.stage.sys.networks()), (0, 0));
    assert_eq!((u.stage.sys.collection(), u.stage.sys.track()), (Collection::NoCard, None));
    assert!((0..Hour::MOST).all(|i| u.stage.sys.hour(i).is_none()));
    assert!(
        [Sense::Motion, Sense::Steps, Sense::Light, Sense::Radio].iter().all(|s| u.stage.sys.reading(*s) == [None; 3])
    );
    assert_eq!(u.stage.sys.battery().percent, 0);
    assert!(!u.stage.sys.battery().is_known());
}

/// How long they shine, and the keys, can be chosen only where they shine.
#[test]
fn the_lights_come_with_their_settings() {
    // The keys may shine alone.
    for (there, screen) in [(false, false), (true, false), (true, true)] {
        let mut u = Unit::start(&Parts::new(), None);
        (u.stage.sys.rest.lights, u.stage.sys.rest.screen_light) = (there, screen);
        assert_eq!(u.stage.sys.has(Part::ScreenLight), screen);
        for p in [Pref::LightTime, Pref::KeyLight] {
            assert_eq!(u.stage.sys.built(Feature::Pref(p)), there);
        }
    }
}

/// Without a radio that sends there is nobody to write to: neither the app
/// nor the ways to it are there. With one they are.
#[test]
fn messages_need_a_radio() {
    for there in [false, true] {
        let mut u = Unit::start(&Parts::new(), None);
        u.stage.sys.rest.radios[Radio::Mesh as usize] = there.then_some(false);
        u.stage.sys.rest.mesh_sends = there;
        assert_eq!(u.stage.sys.built(Feature::App(Id::Messages)), there);
        u.stage.home();
        u.stage.type_text("mes");
        u.stage.keys(&[Key::Enter]);
        assert_eq!(u.stage.shell.screen() == Id::Messages, there);
    }
}

/// The clock may use the receiver although its owner has switched it off.
#[test]
fn the_receiver_says_that_it_looks_for_the_time() {
    let mut u = Unit::start(&Parts::new(), None);
    u.stage.sys.rest.radios[Radio::Gps as usize] = Some(false);
    let says = |u: &Unit| (u.stage.sys.radio(Radio::Gps).on, u.stage.sys.radio(Radio::Gps).detail.to_string());
    assert_eq!(says(&u), (Some(false), "Off".into()));
    u.stage.sys.rest.clock.looking = true;
    assert_eq!(says(&u), (Some(false), "Looks for the time".into()));
    u.stage.sys.rest.radios[Radio::Gps as usize] = Some(true);
    assert_eq!(says(&u), (Some(true), "On".into()));
}

/// The text for somebody who helps says what was found, and nothing that
/// tells one device from another.
#[test]
fn the_summary_of_the_hardware_test() {
    let mut u = Unit::start(&Parts::new(), Some(NOW));
    u.stage.sys.rest.model = "Audio";
    u.stage.sys.rest.parts[2] = Some(PartRow { chip: "SX1262".into(), found: true });
    u.stage.sys.set_mesh_name("Somebody");
    let mut t = Tested { day: Some(20_000), ..Tested::default() };
    t.found[Test::Keys as usize] = Verdict::Passed;
    t.found[Test::Usb as usize] = Verdict::Failed;
    u.stage.sys.set_tested(t);
    let all = hand_apps::hardware_summary(&u.stage.sys, &EN);
    let lines: Vec<_> = all.lines().collect();
    assert_eq!(lines[..5], ["HandOS 9.8.7", "Audio", "Last tested on 2024-10-04", "", "Keys: Passed"]);
    assert!(lines.contains(&"Vibration: Not available") && lines.contains(&"USB: Failed"));
    assert_eq!(lines.last(), Some(&"LoRa: SX1262 answered"));
    // The longest names still fit.
    u.stage.sys.rest.parts = [Some(PartRow { chip: "x".repeat(24).as_str().into(), found: false }); 7];
    let all = hand_apps::hardware_summary(&u.stage.sys, &EN);
    assert!(all.lines().last().unwrap().starts_with("Cellular: ") && all.ends_with(&format!("{}\n", EN.chip_silent)));
}

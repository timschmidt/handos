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

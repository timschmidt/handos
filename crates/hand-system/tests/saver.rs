//! What the battery saver switches off, and who ends it.

use hand_apps::services::*;
use hand_apps::strings::EN;
use hand_apps::{Low, Notice};
use hand_system::Bare;
use hand_system::saver::Charge;

const LOW: Option<Notice> = Some(Notice::Battery(Low::Saver));
const EMPTY: Option<Notice> = Some(Notice::Battery(Low::Empty));

fn bare() -> Bare {
    let mut b = Bare::new(&EN, "1");
    b.radios = [Some(true); Radio::ALL.len()];
    b
}

/// Which radios are really on.
fn on(b: &Bare) -> Vec<Radio> {
    Radio::ALL.into_iter().filter(|r| b.is_on(*r)).collect()
}

#[test]
fn it_comes_and_goes_with_the_battery() {
    let mut b = bare();
    assert_eq!(b.set_charge(Charge::Good), None);
    assert_eq!(b.set_charge(Charge::Low), LOW);
    assert!(b.flag(Flag::Saver));
    assert_eq!(on(&b), [Radio::Mesh, Radio::Cellular]);
    let wifi = b.radio(Radio::Wifi);
    assert_eq!((wifi.on, &*wifi.detail), (Some(false), EN.off_to_save));
    // Said once.
    assert_eq!(b.set_charge(Charge::Low), None);
    assert_eq!(b.set_charge(Charge::Empty), EMPTY);
    assert_eq!(b.set_charge(Charge::Good), None);
    assert!(!b.flag(Flag::Saver));
    assert_eq!(on(&b).len(), Radio::ALL.len());
}

#[test]
fn the_owner_ends_it_until_the_next_time() {
    let mut b = bare();
    b.set_charge(Charge::Low);
    b.set_flag(Flag::Saver, false);
    assert_eq!(on(&b).len(), Radio::ALL.len());
    assert_eq!(b.set_charge(Charge::Low), None);
    assert!(!b.flag(Flag::Saver));
    // Three percent is another matter.
    assert_eq!(b.set_charge(Charge::Empty), EMPTY);
    assert!(b.flag(Flag::Saver));
    b.set_charge(Charge::Good);
    assert_eq!(b.set_charge(Charge::Low), LOW);
}

#[test]
fn one_radio_can_be_had_back() {
    let mut b = bare();
    b.set_charge(Charge::Low);
    // The switch shows it off, so this is what a tap does.
    b.set_radio(Radio::Wifi, true);
    assert!(b.is_on(Radio::Wifi) && !b.is_on(Radio::Gps) && b.flag(Flag::Saver));
    b.set_radio(Radio::Wifi, false);
    b.set_charge(Charge::Good);
    assert!(!b.is_on(Radio::Wifi) && b.is_on(Radio::Gps));
}

#[test]
fn what_the_owner_switched_on_stays() {
    let mut b = bare();
    b.set_flag(Flag::Saver, true);
    assert_eq!(on(&b), [Radio::Mesh, Radio::Cellular]);
    assert_eq!(b.set_charge(Charge::Low), None);
    assert_eq!(b.set_charge(Charge::Good), None);
    assert!(b.flag(Flag::Saver));
    b.set_flag(Flag::Saver, false);
    assert_eq!(on(&b).len(), Radio::ALL.len());
}

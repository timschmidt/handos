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

/// Every page says the same about who keeps a radio off, and what the owner
/// has switched off is just off.
#[test]
fn a_radio_says_who_keeps_it_off() {
    let mut b = bare();
    b.set_radio(Radio::Mesh, false);
    b.set_flag(Flag::Aeroplane, true);
    b.set_flag(Flag::Saver, true);
    let says = |b: &Bare, r| {
        let r = b.radio(r);
        (r.on, r.short.as_str().to_owned(), r.detail.as_str().to_owned())
    };
    let off = |short: &str, long: &str| (Some(false), short.to_owned(), long.to_owned());
    // The aeroplane first: the saver gives way to a tap, and that does not.
    for r in [Radio::Wifi, Radio::Bluetooth, Radio::Cellular] {
        assert_eq!(says(&b, r), off(EN.plane_short, EN.off_in_plane));
    }
    assert_eq!(says(&b, Radio::Gps), off(EN.saver_short, EN.off_to_save));
    assert_eq!(says(&b, Radio::Mesh), off(EN.off, EN.off));
    b.set_flag(Flag::Aeroplane, false);
    assert_eq!(says(&b, Radio::Wifi), off(EN.saver_short, EN.off_to_save));
    b.set_flag(Flag::Saver, false);
    assert_eq!(says(&b, Radio::Wifi), (Some(true), EN.on.to_owned(), EN.on.to_owned()));
}

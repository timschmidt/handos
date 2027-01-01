//! What the battery's pages say after hours and days, over restarts, and when
//! the power goes while it is written down.

mod device;

use device::{Parts, Unit};
use hand_apps::Id;
use hand_apps::services::*;
use hand_apps::strings::EN;
use hand_ui::{Key, Switch};

const NOW: i64 = 1_921_234_567;
const MINUTE: u64 = 60_000;

/// What the gauge says when so much is left.
fn cell(left_mah: u16) -> Battery {
    let percent = (left_mah / 14) as u8;
    Battery { percent, millivolts: 3800, left_mah, full_mah: 1400, ..Battery::default() }
}

/// `minutes` in which the battery gives `ma`.
fn live(u: &mut Unit, minutes: u64, left: &mut f64, ma: f64) {
    for _ in 0..minutes {
        *left -= ma / 60.0;
        u.stage.sys.rest.battery = cell(*left as u16);
        // A step of the whole minute, where the firmware sleeps too.
        u.stage.now += MINUTE - 100;
        u.wait(100);
    }
}

fn unit(p: &Parts, clock: i64, left: f64) -> Unit {
    let mut u = Unit::start(p, Some(clock));
    u.stage.sys.rest.battery = cell(left as u16);
    u
}

fn percents(u: &Unit, hours: usize) -> Vec<Option<u8>> {
    (0..hours).map(|i| u.stage.sys.hour(i).map(|h| h.percent)).collect()
}

#[test]
fn the_time_left_comes_from_what_was_measured() {
    let p = Parts::new();
    let mut left = 1000.0;
    let mut u = unit(&p, NOW, left);
    assert_eq!(u.stage.sys.battery().hours_left, 0, "nothing was measured yet");
    live(&mut u, 5 * 60, &mut left, 40.0);
    let b = u.stage.sys.battery();
    // 800 are left, and 42 of them are out of reach.
    assert!((18..=19).contains(&b.hours_left) && b.measured == 5, "{b:?}");
    // A gauge that believes in another cell is no measure.
    u.stage.sys.rest.battery.left_mah = 0;
    assert_eq!(u.stage.sys.battery().hours_left, 0);
}

#[test]
fn keys_and_radios_leave_their_hours() {
    let p = Parts::new();
    let mut left = 1000.0;
    let mut u = unit(&p, NOW, left);
    live(&mut u, 125, &mut left, 10.0);
    u.stage.switch(Switch::Letter(b'w'));
    u.stage.sys.rest.radios[Radio::Gps as usize] = Some(true);
    live(&mut u, 1, &mut left, 10.0);
    u.stage.sys.rest.radios[Radio::Gps as usize] = Some(false);
    live(&mut u, 120, &mut left, 10.0);
    let was = |w| (0..4).map(|i| u.stage.sys.hour(i).unwrap().was(w)).collect::<Vec<_>>();
    assert_eq!(was(Was::Used), [false, false, true, false]);
    assert_eq!(was(Was::Gps), [false, false, true, false]);
    assert_eq!(was(Was::Usb), [false; 4]);
}

#[test]
fn a_restart_keeps_the_week_and_a_cut_loses_six_hours_at_most() {
    let p = Parts::new();
    let mut left = 1400.0;
    let mut u = unit(&p, NOW, left);
    live(&mut u, 30 * 60, &mut left, 20.0);
    let before = percents(&u, 30);
    assert!(before.iter().all(Option::is_some));
    // The power is gone, without a word.
    let mut v = unit(&p, NOW + 30 * 3600, left);
    live(&mut v, 1, &mut left, 0.0);
    let after = percents(&v, 30);
    assert!(after[1..6].iter().flatten().count() <= 5);
    assert_eq!(after[7..30], before[7..30]);
    // An orderly one keeps all.
    u.stage.sys.keep();
    let mut v = unit(&p, NOW + 30 * 3600, left);
    live(&mut v, 1, &mut left, 0.0);
    assert_eq!(percents(&v, 30)[1..], before[1..]);
    // Without the time nobody can tell how old it is.
    let mut v = Unit::start(&p, None);
    v.stage.sys.rest.battery = cell(700);
    live(&mut v, 1, &mut left, 0.0);
    assert_eq!(percents(&v, 30)[1..], [None; 29]);
    v.learn_time(NOW + 31 * 3600);
    assert_eq!(percents(&v, 31)[2..], before[1..]);
}

#[test]
fn a_cut_while_it_is_written_leaves_the_old_or_the_new() {
    let p = Parts::new();
    let mut left = 1400.0;
    let mut now = NOW;
    let (mut cuts, mut before) = (0, 0);
    for n in 0..80 {
        let mut u = unit(&p, now, left);
        live(&mut u, 60, &mut left, 10.0);
        let known = percents(&u, 100).iter().flatten().count();
        // The one that was cut may be lost, and no other.
        assert!(known > before || n == 0, "cut {n}: {known} hours after {before}");
        before = known.max(2) - 2;
        // The settings are written before it, so those first.
        u.stage.sys.keep();
        live(&mut u, 1, &mut left, 0.0);
        p.cut_after(Some(n % 4));
        u.stage.sys.keep();
        cuts += u32::from(p.cut_after(None));
        now += (u.stage.now / 1000) as i64;
    }
    assert!(cuts > 5, "{cuts} cuts");
    assert!(before > 15, "{before}");
}

/// The page promises some 70 erased sectors a year for each of the three.
#[test]
fn a_month_wears_little() {
    let p = Parts::new();
    let mut u = unit(&p, NOW, 1000.0);
    // First it formats the store of the records.
    u.wait(60_000);
    let (mut left, before) = (1000.0, p.traffic.get());
    live(&mut u, 30 * 24 * 60, &mut left, 0.1);
    let t = p.traffic.get();
    let erased = t.erases - before.erases;
    assert!((10..=25).contains(&erased), "{erased}");
}

#[test]
fn fingers_and_keys_reach_the_history() {
    const THERE: &str = "The gauge counts nothing below 5 mA.";
    let p = Parts::new();
    let mut left = 1400.0;
    let mut u = unit(&p, NOW, left);
    live(&mut u, 180, &mut left, 30.0);
    // It has locked itself meanwhile.
    u.stage.switch(Switch::Space);
    u.stage.open(Id::Power, 0);
    assert!(u.stage.says("Last 48 hours"));
    u.stage.tap(200, 300);
    assert!(!u.stage.says("No history yet"));
    assert!(!u.stage.says("Last 48 hours"));
    assert!(u.stage.says("2 days"));
    assert!(u.stage.says(THERE));
    u.stage.keys(&[Key::Leave]);
    assert!(!u.stage.says(THERE));
    // Down to the bar, and there to the button on the right.
    u.stage.keys(&[Key::Down, Key::Down, Key::Down, Key::Right, Key::Enter]);
    assert!(u.stage.says(THERE));
}

#[test]
fn the_page_says_for_whom_something_is_on() {
    use hand_system::doze::{Reasons, Why};
    let p = Parts::new();
    let mut u = unit(&p, NOW, 1000.0);
    let s = &mut u.stage.sys;
    s.rest.audio = true;
    s.rest.radios = [Some(true), None, Some(true), None, Some(false)];
    let by = |u: &Unit, l| u.stage.sys.holding(l).map(|h| (h.on, h.by.as_str().to_string()));
    assert_eq!(by(&u, Load::Processor), None, "nobody can tell");
    u.stage.sys.rest.awake = Some(Reasons::NONE);
    assert_eq!(by(&u, Load::Processor), Some((false, EN.sleeps_after.into())));
    u.stage.sys.rest.awake = Some(Reasons::NONE.with(Why::Radio, true).with(Why::Stopped, true));
    assert_eq!(by(&u, Load::Processor), Some((true, "Wi-Fi or Bluetooth, A task stands still".into())));
    assert_eq!(by(&u, Load::Wifi), Some((true, EN.for_nobody.into())));
    assert_eq!(by(&u, Load::Bluetooth), None);
    assert_eq!(by(&u, Load::Mesh), Some((true, EN.for_messages.into())));
    assert_eq!(by(&u, Load::Gps), Some((false, EN.at_rest.into())));
    u.stage.sys.rest.clock.looking = true;
    assert_eq!(by(&u, Load::Gps), Some((true, EN.gps_for_time.into())));
    assert_eq!(by(&u, Load::Sound), Some((false, EN.at_rest.into())));
    // And on the screen, by keys alone.
    u.stage.open(Id::Power, 0);
    u.stage.keys(&[Key::Down, Key::Down, Key::Down, Key::Enter]);
    assert!(u.stage.says(EN.for_nobody));
    u.stage.keys(&[Key::Down, Key::Enter]);
    assert!(!u.stage.says(EN.for_nobody), "the row of the Wi-Fi opens its page");
}

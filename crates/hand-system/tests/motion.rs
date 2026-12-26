//! The motion sensor's numbers, and the steps of a day over midnight and
//! restarts.

use hand_apps::services::*;
use hand_apps::strings::EN;
use hand_system::Bare;
use hand_system::motion::{Motion, Walk, When};

fn at(day: i32, hour: u16, minute: u16) -> Option<When> {
    Some(When { day, minute: hour * 60 + minute })
}

/// The chart as heights from 0 to 255.
fn chart(b: &Bare, s: Sense, k: usize) -> Option<Vec<i32>> {
    let mut out = [0; CHART];
    b.chart(s, k, &mut out).then(|| out.iter().map(|v| i32::from(*v) + 128).collect())
}

fn bare() -> Bare {
    let mut b = Bare::new(&EN, "1");
    b.motion.works = true;
    b
}

#[test]
fn a_day_begins_at_midnight() {
    let mut w = Walk::default();
    // What was counted before we knew of it may be from any day.
    w.count(500, at(10, 9, 0));
    assert_eq!(w.today(), 0);
    w.count(620, at(10, 9, 5));
    w.count(700, at(10, 23, 59));
    assert_eq!(w.today(), 200);
    w.at(at(11, 0, 0));
    assert_eq!(w.today(), 0);
    w.count(710, at(11, 0, 1));
    assert_eq!(w.today(), 10);
    // The sensor lost its program, and began anew.
    w.count(4, at(11, 8, 0));
    assert_eq!(w.today(), 14);
    w.begin();
    w.count(6, at(11, 8, 1));
    assert_eq!(w.today(), 20);
}

#[test]
fn steps_before_the_time_is_known_count_for_today() {
    let mut w = Walk::default();
    w.begin();
    w.count(30, None);
    w.count(40, at(10, 12, 0));
    assert_eq!(w.today(), 40);
}

#[test]
fn a_restart_keeps_the_steps_and_damage_does_not_invent_any() {
    let mut w = Walk::default();
    assert_eq!(Walk::from_words(&w.to_words()), Some(w));
    w.begin();
    for i in 0..96u16 {
        w.count(u32::from(i) * 300, at(-3, i / 4, i % 4 * 15));
    }
    w.count(u32::MAX, at(-3, 23, 50));
    let words = w.to_words();
    assert_eq!(Walk::from_words(&words), Some(w));
    assert_eq!(Walk::from_words(&[0; Walk::WORDS]), None);
    for bit in 0..Walk::WORDS * 32 {
        let mut bad = words;
        bad[bit / 32] ^= 1 << (bit % 32);
        assert_eq!(Walk::from_words(&bad), None, "bit {bit}");
    }
}

#[test]
fn numbers_are_hundredths_of_g() {
    let mut b = bare();
    assert_eq!(b.reading(Sense::Motion), [None; 3]);
    b.motion.feel([4096, -2048, 20], 1000);
    assert_eq!(b.reading(Sense::Motion), [Some(100), Some(-50), Some(0)]);
    b.motion.feel([i16::MIN, i16::MAX, -21], 1010);
    assert_eq!(b.reading(Sense::Motion), [Some(-800), Some(800), Some(-1)]);
    b.hold_sensors(true);
    b.motion.feel([0; 3], 2000);
    assert_eq!(b.reading(Sense::Motion)[0], Some(-800));
    b.motion.works = false;
    assert_eq!((b.reading(Sense::Motion), b.reading(Sense::Steps)), ([None; 3], [None; 3]));
    assert!(chart(&b, Sense::Motion, 0).is_none() && chart(&b, Sense::Steps, 0).is_none());
}

#[test]
fn a_sensor_without_its_program_says_so() {
    let mut b = bare();
    assert!(b.has(Part::Motion));
    (b.motion.works, b.motion.lacks) = (false, true);
    assert!(!b.has(Part::Motion) && b.built(Feature::App(hand_apps::Id::Sensors)));
    assert!(!b.built(Feature::Pref(Pref::RaiseToWake)));
}

/// Whoever looks switches the sensor on, and nobody else.
#[test]
fn only_a_look_asks_for_g() {
    let b = bare();
    _ = b.reading(Sense::Steps);
    assert!(!b.motion.take_asked());
    _ = b.reading(Sense::Motion);
    assert!(b.motion.take_asked() && !b.motion.take_asked());
}

#[test]
fn the_line_goes_back_thirty_seconds() {
    let mut b = bare();
    assert!(chart(&b, Sense::Motion, 0).is_none());
    // 12.5 numbers a second, for 40 s: 1 g for 25 s, then -1 g for 15 s.
    for i in 0..500u64 {
        let g = if i < 313 { 4096 } else { -4096 };
        b.motion.feel([g, 0, 0], 5000 + i * 80);
    }
    let x = chart(&b, Sense::Motion, 0).unwrap();
    assert_eq!((x[0], x[CHART - 1]), (128 + 64, 128 - 64));
    let turn = x.iter().position(|v| *v < 128).unwrap();
    // 15 of 30 seconds.
    assert!(turn.abs_diff(CHART / 2) <= 2, "{turn}");
    assert!(chart(&b, Sense::Motion, 1).unwrap().iter().all(|v| *v == 128));
    assert!(chart(&b, Sense::Motion, 3).is_none());
    // The page was closed for a while: what was there before is no line to now.
    b.motion.feel([0, 0, 0], 100_000);
    assert!(chart(&b, Sense::Motion, 0).unwrap().iter().all(|v| *v == 128));
}

#[test]
fn the_steps_reach_from_midnight_to_now() {
    let mut b = bare();
    b.motion.walk.begin();
    b.motion.walk.count(1000, at(5, 0, 10));
    b.motion.walk.count(1500, at(5, 5, 50));
    let c = chart(&b, Sense::Steps, 0).unwrap();
    // 24 quarters: the first and the last have steps.
    assert_eq!((c[0], c[CHART / 2], c[CHART - 1]), (255, 0, 127));
    assert_eq!(b.reading(Sense::Steps), [Some(1500), None, None]);
    // A few steps are no mountain.
    let mut m = Motion::default();
    m.walk.begin();
    m.walk.count(40, at(5, 0, 10));
    b.motion = m;
    b.motion.works = true;
    assert!(chart(&b, Sense::Steps, 0).unwrap()[0] < 30);
}

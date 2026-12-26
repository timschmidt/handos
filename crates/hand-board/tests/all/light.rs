use hand_board::light::{Keys, LEAST, LIMIT, Lights, PERIOD, Wish, pulse};

const WISH: Wish = Wish { screen: 40, keys: Keys::WithScreen, stay_ms: 15_000 };

#[test]
fn every_step_is_brighter_and_none_passes_the_limit() {
    assert_eq!(pulse(0), 0);
    let all: Vec<u16> = (1..=100).map(pulse).collect();
    assert!(all.is_sorted_by(|a, b| a < b), "{all:?}");
    assert!(all[0] >= LEAST && all[99] == LIMIT && pulse(255) == LIMIT);
    // Both together never shine at once: each has its half.
    assert!(u32::from(LIMIT) * 2 < u32::from(PERIOD));
}

/// CIE 1931, computed the other way round: from the light to what the eye makes of it.
#[test]
fn equal_steps_look_equal() {
    for p in 1..=100u8 {
        let y = f64::from(pulse(p) - LEAST) / f64::from(LIMIT - LEAST);
        let l = if y > 0.008_856 { 116.0 * y.cbrt() - 16.0 } else { 903.3 * y };
        assert!((l - f64::from(p)).abs() < 0.2, "{p} looks like {l}");
    }
}

#[test]
fn they_shine_from_the_first_key_until_nothing_happens() {
    let mut l = Lights::new();
    l.set(WISH);
    assert_eq!(l.at(0), ([0, 0], None));
    l.touch(1000);
    assert_eq!(l.at(1000), ([40, 40], Some(16_000)));
    l.touch(9000);
    assert_eq!(l.at(23_999), ([40, 40], Some(24_000)));
    assert_eq!(l.at(24_000), ([0, 0], None));
    // The slider does not switch them on, and is followed while they are.
    l.set(Wish { screen: 80, ..WISH });
    assert_eq!(l.at(24_001).0, [0, 0]);
    l.touch(25_000);
    l.set(WISH);
    assert_eq!(l.at(25_001).0, [40, 40]);
}

#[test]
fn a_locked_device_is_dark_until_the_next_key() {
    let mut l = Lights::new();
    l.set(WISH);
    l.touch(1000);
    l.lock();
    assert_eq!(l.at(1001), ([0, 0], None));
    l.touch(2000);
    assert_eq!(l.at(2000).0, [40, 40]);
}

#[test]
fn the_keys_follow_the_owner() {
    let mut l = Lights::new();
    l.touch(0);
    for (screen, keys, want) in [
        (40, Keys::Never, [40, 0]),
        (0, Keys::WithScreen, [0, 0]),
        (70, Keys::WithScreen, [70, 70]),
        (0, Keys::Always, [0, 35]),
        (70, Keys::Always, [70, 70]),
        (0, Keys::Never, [0, 0]),
    ] {
        l.set(Wish { screen, keys, ..WISH });
        let (all, due) = l.at(1);
        assert_eq!(all, want, "{screen} {keys:?}");
        // Dark lights need no look at the clock.
        assert_eq!(due.is_some(), want != [0, 0]);
    }
}

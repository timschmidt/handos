//! When the device may sleep. The questions that matter are asked of any
//! situation: nothing planned is slept over, nobody sleeps while something is
//! at work, and a task that has stopped is noticed.
use hand_system::doze::{Next, Reasons, Rounds, Rules, Why};
use hand_testkit::adversarial::config;
use proptest::prelude::*;

const RULES: Rules = Rules { quiet: 3_000, young: 90_000, look: 1_000, longest: 60_000, shortest: 5 };

fn reasons(bits: u32) -> Reasons {
    Why::ALL.into_iter().enumerate().fold(Reasons::NONE, |r, (i, w)| r.with(w, bits >> i & 1 != 0))
}

#[test]
fn a_night_on_the_table() {
    let next = |now, input, plans: &[u64]| RULES.next(now, input, Reasons::NONE, plans);
    // Young, then just used, then alone.
    assert_eq!(next(10_000, None, &[]), Next::Stay { until: 11_000 });
    assert_eq!(next(100_000, Some(99_000), &[]), Next::Stay { until: 101_000 });
    assert_eq!(next(101_500, Some(99_000), &[]), Next::Stay { until: 102_000 });
    assert_eq!(next(102_000, Some(99_000), &[]), Next::Sleep { until: 162_000 });
    // An alarm in 20 s, and one that is due.
    assert_eq!(next(102_000, None, &[500_000, 122_000]), Next::Sleep { until: 122_000 });
    assert_eq!(next(122_000, None, &[500_000, 122_000]), Next::Stay { until: 122_005 });
    assert_eq!(next(121_997, None, &[122_000]), Next::Stay { until: 122_002 });
}

#[test]
fn each_reason_alone_keeps_it_awake() {
    for (i, why) in Why::ALL.into_iter().enumerate() {
        let r = Reasons::NONE.with(why, true);
        assert_eq!((r.bits(), r.has(why)), (1 << i, true), "{why:?} has its own bit");
        assert!(matches!(RULES.next(1_000_000, None, r, &[]), Next::Stay { .. }), "{why:?}");
        assert!(r.with(why, false).has(why), "nobody else takes it back");
    }
}

proptest! {
    #![proptest_config(config("doze_next", 20_000))]

    #[test]
    fn nothing_is_slept_over(
        now in 0u64..10_000_000,
        input in proptest::option::of(0u64..10_100_000),
        bits in prop_oneof![3 => Just(0u32), 1 => 0u32..1 << Why::ALL.len()],
        plans in proptest::collection::vec(prop_oneof![0u64..10_200_000, Just(u64::MAX)], 0..6),
        (quiet, young, look) in (0u64..10_000, 0u64..200_000, 0u64..5_000),
        (longest, shortest) in (0u64..100_000, 0u64..100),
    ) {
        let rules = Rules { quiet, young, look, longest, shortest };
        match rules.next(now, input, reasons(bits), &plans) {
            Next::Sleep { until } => {
                prop_assert_eq!(bits, 0);
                prop_assert!(now >= young);
                prop_assert!(input.is_none_or(|t| t < now + 1 && t + quiet <= now));
                prop_assert!(plans.iter().all(|p| until <= *p));
                prop_assert!(until > now && until <= now + longest);
            }
            // It asks again, soon, and never in a circle without time.
            Next::Stay { until } => prop_assert!(until > now && until <= now + look.max(shortest).max(1)),
        }
    }
}

proptest! {
    #![proptest_config(config("doze_days", 300))]

    /// The device over some hours, with events, work and alarms at any time.
    /// Whenever it sleeps it sees nothing until the end of that sleep, unless
    /// an event wakes it: no alarm may be late then.
    #[test]
    fn alarms_are_in_time(
        alarms in proptest::collection::vec(0u64..4_000_000, 1..30),
        inputs in proptest::collection::vec(0u64..4_000_000, 0..30),
        work in proptest::collection::vec((0u64..4_000_000, 1u64..100_000), 0..8),
    ) {
        let (mut alarms, mut inputs) = (alarms, inputs);
        alarms.sort_unstable();
        inputs.sort_unstable();
        let (mut now, mut slept) = (0, 0);
        let mut input = None;
        while let Some(&alarm) = alarms.first() {
            if alarm <= now {
                prop_assert!(now - alarm <= 1, "{} ms late", now - alarm);
                alarms.remove(0);
                continue;
            }
            let busy = work.iter().any(|(from, long)| (*from..from + long).contains(&now));
            let r = Reasons::NONE.with(Why::Sound, busy);
            let event = inputs.first().copied().unwrap_or(u64::MAX);
            let woken = match RULES.next(now, input, r, &[alarm]) {
                // Awake the timer of the alarm itself comes.
                Next::Stay { until } => until.min(alarm),
                Next::Sleep { until } => {
                    slept += until.min(event).saturating_sub(now);
                    until
                }
            };
            now = woken.min(event).max(now);
            if event <= now {
                input = Some(inputs.remove(0));
            }
        }
        // It does sleep, or the test would say nothing.
        if now > 2_000_000 && work.is_empty() {
            prop_assert!(slept > now / 2);
        }
    }

    #[test]
    fn a_task_that_stops_is_noticed(
        most in proptest::array::uniform4(1_000u64..100_000),
        stops in 0usize..4,
        at in 0u64..1_000_000,
    ) {
        let mut rounds = Rounds::new(0, most);
        let mut now = 0;
        loop {
            // Everybody comes in time, but one stops.
            for (i, m) in most.iter().enumerate() {
                if (i != stops || now < at) && (now / 100).is_multiple_of(m / 200) {
                    rounds.came(i, now);
                }
            }
            match rounds.missing(now) {
                None => prop_assert!(now <= at + most[stops], "nobody noticed"),
                Some(i) => {
                    prop_assert_eq!(i, stops);
                    prop_assert!(now >= at);
                    break;
                }
            }
            // A sleep that ends when it is due sees it at once.
            prop_assert!(rounds.due() > now);
            now += 100;
        }
        prop_assert!(Rounds::new(0, most).missing(*most.iter().min().unwrap() + 1).is_some());
    }
}

/// The unit of the first trial has a tick of 3262054, or 161 kHz.
const SEEN: u32 = 3_262_054;

#[test]
fn a_comparison_that_fails_does_not_keep_the_device_awake() {
    use hand_system::doze::{Tick, judge};
    assert_eq!(judge(&[None, None, None], SEEN), Tick::Old);
    assert_eq!(judge(&[], SEEN), Tick::Old);
    assert_eq!(judge(&[Some(SEEN + 5_000)], SEEN), Tick::New(SEEN + 5_000));
    // One that is far off is a mistake, two that agree are not.
    let far = SEEN / 4 * 5;
    assert_eq!(judge(&[Some(far)], SEEN), Tick::Old);
    assert_eq!(judge(&[Some(far), Some(far + 900)], SEEN), Tick::New(far));
    assert_eq!(judge(&[Some(far), None, Some(far + 900)], SEEN), Tick::New(far));
    // Without any length nobody knows when a sleep ends.
    assert_eq!(judge(&[None], 0), Tick::None);
    assert_eq!(judge(&[Some(far)], 0), Tick::None);
}

proptest! {
    #[test]
    fn no_impossible_tick_is_ever_used(m in proptest::collection::vec(proptest::option::of(any::<u32>()), 0..4), b: u32) {
        use hand_system::doze::{Tick, judge};
        if let Tick::New(t) = judge(&m, b) {
            prop_assert!(m.contains(&Some(t)) && (2_570_000..=7_710_000).contains(&t));
        }
    }

    #[test]
    fn a_tick_is_measured_well(hz in 70_000u32..200_000) {
        let crystal = (40_000_000u64 * 1024 / u64::from(hz)) as u32;
        let t = f64::from(hand_system::doze::tick(crystal, 1024).unwrap());
        let is = 1e6 / f64::from(hz) * f64::from(1 << 19);
        prop_assert!((t / is - 1.0).abs() < 20e-6);
    }

    #[test]
    fn a_minute_is_full_when_it_comes(us in -4_000_000_000_000_000i64..4_000_000_000_000_000) {
        let wait = hand_system::doze::to_minute(us);
        prop_assert!((1..=60_000_000).contains(&wait));
        prop_assert_eq!((us + wait as i64).rem_euclid(60_000_000), 0);
    }
}

#[test]
fn what_is_no_measurement_has_no_tick() {
    use hand_system::doze::tick;
    for (crystal, ticks) in [(0, 1024), (1, 1024), (u32::MAX, 1), (5, 0), (149_800, 1024)] {
        assert_eq!(tick(crystal, ticks), None, "{crystal} {ticks}");
    }
}

/// How far a clock is off after sleeping, in microseconds, if the chip cools as
/// on the unit: its tick was 3247000 awake, 3228600 after five minutes, and
/// fell by half of that in the first seconds.
fn off_after(ms: u64, corrects: bool) -> (f64, u32) {
    use hand_system::doze::Pace;
    let tick = |t: f64| 3_228_600.0 + 9_200.0 * (-t / 3_000.0).exp() + 9_200.0 * (-t / 40_000.0).exp();
    let (mut pace, mut used, mut off, mut slept, mut n) = (Pace::new(), tick(0.0), 0.0, 0.0, 0);
    // 10 ms at a time; the clock counts by the last tick that it was told.
    for now in (0..=ms).step_by(10) {
        if now >= pace.due() {
            let new = tick(now as f64);
            let by = pace.compared(now, Some(new as u32), slept as u64);
            off += if corrects { by as f64 } else { 0.0 };
            (used, slept, n) = (new, 0.0, n + 1);
        }
        let counted = 10_000.0 * used / tick(now as f64 + 5.0);
        slept += counted;
        off += counted - 10_000.0;
    }
    (off, n)
}

#[test]
fn the_clock_stays_right_while_the_chip_cools() {
    for ms in [10_000, 60_000, 300_000, 3_600_000] {
        let (off, n) = off_after(ms, true);
        // A tenth of what the unit showed without it, and few comparisons.
        assert!(off.abs() < 20_000.0, "{ms} ms: {off} us");
        assert!(u64::from(n) <= 7 + ms / 60_000, "{ms} ms: {n}");
    }
    // The correction is what does it, not only the steps.
    assert!(off_after(60_000, false).0 > 2.0 * off_after(60_000, true).0.abs());
}

#[test]
fn a_correction_needs_two_ticks_and_goes_both_ways() {
    use hand_system::doze::Pace;
    let mut p = Pace::new();
    assert_eq!(p.compared(0, Some(3_000_000), 5_000_000), 0);
    assert_eq!(p.compared(1_000, Some(2_994_000), 1_000_000), -1_000);
    assert_eq!(p.compared(3_000, None, 1_000_000), 0);
    assert_eq!(p.compared(7_000, Some(3_005_976), 1_000_000), 2_000);
    // Warm again, it begins with short steps.
    let far = p.due();
    p.awake();
    assert_eq!(p.due(), 0);
    p.compared(8_000, None, 0);
    assert!(p.due() == 9_000 && far > 9_000);
    assert_eq!(Pace::new().compared(u64::MAX, Some(0), u64::MAX), 0);
}

/// The first trials counted three minutes in one, 5 to 44 s late: each time
/// that anything on the page of the clock had changed.
#[test]
fn only_a_minute_counts_as_a_minute() {
    use hand_system::doze::Face;
    const S: i64 = 1_000_000;
    let mut f = Face::new();
    assert_eq!(f.shows(50 * S, 7), None);
    assert_eq!(f.shows(55 * S, 7), None);
    assert_eq!(f.shows(60 * S + 300, 7), Some(300));
    for s in [65, 80, 104] {
        assert_eq!(f.shows(s * S, 7), None);
    }
    // One that is truly late is told, also if another one went by meanwhile.
    assert_eq!(f.shows(164 * S, 7), Some(44 * 1_000_000));
    assert_eq!(f.shows(305 * S, 7), Some(125 * 1_000_000));
    // The clock goes back a little, and shows the same minute again.
    assert_eq!(f.shows(360 * S, 7), Some(0));
    assert_eq!(f.shows(360 * S - 2_000, 7), None);
    assert_eq!(f.shows(360 * S + 10, 7), None);
    // Set anew it says nothing about the time before.
    assert_eq!(f.shows(9_000 * S, 8), None);
}

proptest! {
    /// Whatever else happens in between: as many minutes as went by, each as
    /// late as the first look after it.
    #[test]
    fn minutes_are_counted_right(gaps in proptest::collection::vec(1i64..59_000_000, 1..200)) {
        let (mut f, mut now, mut count) = (hand_system::doze::Face::new(), 0i64, 0);
        f.shows(now, 0);
        for g in gaps {
            let before = now;
            now += g;
            let told = f.shows(now, 0);
            let full = now / 60_000_000 > before / 60_000_000;
            prop_assert_eq!(told, full.then_some((now % 60_000_000) as u64));
            count += i64::from(told.is_some());
        }
        prop_assert_eq!(count, now / 60_000_000);
    }
}

/// Those that only look after something come round together, and nobody waits
/// longer than it wanted.
#[test]
fn rounds_fall_together() {
    use hand_system::doze::next_round;
    let mut wakes = std::collections::BTreeSet::new();
    for (mut now, every) in [(3, 5_000), (1_777, 5_000), (59_000, 60_000), (4_999, 60_000), (5_000, 60_000)] {
        while now < 600_000 {
            let next = next_round(now, every);
            assert!(next > now && next - now <= every);
            wakes.insert(next);
            now = next;
        }
    }
    assert_eq!(wakes.len(), 120);
    assert_eq!(next_round(7, 0), 8);
}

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

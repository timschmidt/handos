//! The record of a trial of sleeping: it says the truth, and a damaged one
//! says nothing.
use hand_trial::nap::{Count, Kind, MOST_SECS, Nap, PINS, Stage, WORDS};

const TIMER: u32 = 1 << 3;
const EXT1: u32 = 1 << 1;

fn tell(n: &Nap) -> String {
    n.lines().map(|l| format!("{l}\n")).collect()
}

/// A trial of 60 s in which all went well.
fn good(kind: Kind) -> Nap {
    let mut n = Nap::begin(kind, 60);
    n.add(Count::Left, 1);
    for _ in 0..12 {
        n.sleeps(30_000);
        n.wakes(4_900_000, TIMER, 0);
    }
    n.sleeps(10_000);
    n.wakes(1_000_000, EXT1, 1 << 21);
    for late in [300, 900, 450] {
        n.add(Count::Planned, 1);
        n.rang(late);
    }
    n.compared(3_855_000);
    n.compared(3_857_000);
    n.set(Count::After, 1);
    n.end(Stage::Done);
    n.add(Count::Back, 1);
    n
}

#[test]
fn it_counts_and_tells() {
    let n = Nap::read(good(Kind::Plain).0).unwrap();
    assert_eq!((n.kind(), n.stage(), n.secs()), (Some(Kind::Plain), Some(Stage::Done), 60));
    assert_eq!((n.get(Count::Sleeps), n.slept_us(), n.awake_us()), (13, 59_800_000, 370_000));
    assert_eq!((n.get(Count::LongestSleepUs), n.get(Count::LongestAwakeUs)), (4_900_000, 30_000));
    assert_eq!((n.by_pin(21), n.by_pin(12), n.by_pin(99)), (1, 0, 0));
    assert_eq!((n.get(Count::Rang), n.get(Count::LatestUs), n.get(Count::Early)), (3, 900, 0));
    assert_eq!((n.get(Count::LeastPeriod), n.get(Count::MostPeriod)), (3_855_000, 3_857_000));
    assert_eq!(n.verdict(), Ok(()));
    let text = tell(&n);
    for part in ["sleeps=13 slept_ms=59800", "timer=12", "ext1=1", "motion=1 other=0", "after=same", "verdict=right"] {
        assert!(text.contains(part), "{part} is missing in\n{text}");
    }
    assert!(text.lines().all(|l| l.starts_with("hand_doze ") && l.len() < 200), "{text}");
}

#[test]
fn a_damaged_record_is_no_trial() {
    let n = good(Kind::Stuck);
    assert_eq!(Nap::read([0; WORDS]), None);
    assert_eq!(Nap::read([u32::MAX; WORDS]), None);
    // The words that say whether there was a trial, and which.
    for word in 0..5 {
        for bit in 0..32 {
            let mut w = n.0;
            w[word] ^= 1 << bit;
            // Only the stage may become another one of the known.
            assert!(Nap::read(w).is_none() || word == 1, "word {word} bit {bit}");
        }
    }
    for secs in [0, MOST_SECS + 1, u32::MAX] {
        assert_eq!(Nap::read(Nap::begin(Kind::Plain, secs).0), None);
    }
    // Whatever the counts have become, it can be told.
    let mut w = [u32::MAX; WORDS];
    w[..5].copy_from_slice(&n.0[..5]);
    let mut n = Nap::read(w).unwrap();
    assert!(!tell(&n).is_empty());
    n.sleeps(u64::MAX);
    n.wakes(u64::MAX, u32::MAX, u64::MAX);
    n.rang(i64::MIN);
    n.add(Count::Sleeps, 1);
    assert!(tell(&n).contains("verdict=wrong"));
}

/// Each thing that can go wrong is told, whatever else was right.
#[test]
fn nothing_wrong_passes_for_right() {
    use Count::*;
    let faults: [(Count, u32); 19] = [
        (Sleeps, 0),
        (GaveUp, 1),
        (Silent, 1),
        (Odd, 1),
        (Rang, 2),
        (Early, 1),
        (LatestUs, 200_000),
        (ClockLatestUs, 3_000_000),
        (MinuteLatestUs, 3_000_000),
        (PanelFaults, 1),
        (I2cFaults, 1),
        (CardFaults, 1),
        (LoraFaults, 1),
        (ChargerSilent, 1),
        (ChargerWrong, 1),
        (ChargerNews, 1),
        (After, 2),
        (Left, 2),
        (Back, 0),
    ];
    for kind in [Kind::Plain, Kind::Motion] {
        assert_eq!(good(kind).verdict(), Ok(()));
        for (count, value) in faults {
            let mut n = good(kind);
            n.set(count, value);
            assert!(n.verdict().is_err(), "{kind:?} {count:?}");
        }
        for stage in [Stage::Charger, Stage::Overdue, Stage::NotBitten] {
            let mut n = Nap::begin(kind, 60);
            n.0[5..].copy_from_slice(&good(kind).0[5..]);
            n.end(stage);
            // Whatever comes later does not hide it.
            n.end(Stage::Done);
            assert!(n.stage() == Some(stage) && n.verdict().is_err(), "{stage:?}");
        }
    }
    let mut awake = good(Kind::Plain);
    awake.sleeps(100_000_000);
    awake.wakes(1_000, TIMER, 0);
    assert_eq!(awake.verdict(), Err("it was awake most of the time"));
    let mut quiet = Nap::begin(Kind::Motion, 60);
    quiet.0[5..WORDS - PINS.len() - 1].copy_from_slice(&good(Kind::Motion).0[5..WORDS - PINS.len() - 1]);
    quiet.end(Stage::Done);
    assert_eq!(quiet.verdict(), Err("the line of the motion sensor woke nobody"));
}

/// The watchdog has to end a sleep: neither a timer, nor a device that hangs.
#[test]
fn only_a_sleep_that_was_bitten_proves_the_dog() {
    let mut n = Nap::begin(Kind::Stuck, 160);
    n.sleeps(5_000);
    assert_eq!(n.verdict(), Ok(()));
    let mut hung = n;
    hung.wakes(3_000_000, TIMER, 0);
    assert!(hung.verdict().is_err());
    n.wakes(120_000_000, TIMER, 0);
    n.end(Stage::NotBitten);
    assert_eq!(n.verdict(), Err("the watchdog did not end the sleep"));
}

/// The first trial on the unit slept never and could not say why.
#[test]
fn a_trial_without_a_sleep_names_the_cause() {
    let without = || {
        let mut n = good(Kind::Plain);
        n.set(Count::Sleeps, 0);
        n
    };
    let mut clock = without();
    clock.add(Count::Compared, 9);
    clock.add(Count::GaveUp, 9);
    assert_eq!(clock.verdict(), Err("the slow oscillator could not be compared"));
    assert!(tell(&clock).contains("compared=9 gave_up=9 silent=0 odd=0"));
    let mut lock = without();
    lock.add(Count::Allowed, 3);
    lock.add(Count::Looks, 20);
    lock.add(Count::Locked, 20);
    lock.set(Count::Holders, 0b10101);
    assert_eq!(lock.verdict(), Err("it never slept"));
    assert!(tell(&lock).contains("allowed=3 looks=20 locked=20 by panel spi other\n"), "{}", tell(&lock));
}

/// Ten wakes a second had no name in the first trials.
#[test]
fn who_comes_round_is_told() {
    let mut n = good(Kind::Plain);
    for i in 0..hand_trial::nap::TURNS.len() {
        (0..=i).for_each(|_| n.turn(i));
    }
    n.turn(99);
    n.set(Count::Mended, (-190_000i32).cast_unsigned());
    assert!(
        tell(&n)
            .contains("mended_us=-190000 turns panel=1 interface=2 beat=3 guard=4 gauge=5 motion=6 music=7 rules=8 alarms=9 looks=10\n"),
        "{}",
        tell(&n)
    );
    // Nothing else has moved.
    assert_eq!((n.verdict(), n.get(Count::Sleeps), n.get(Count::Holders)), (Ok(()), 13, 0));
}

/// An attempt that the chip refused is none.
#[test]
fn a_sleep_that_never_was_does_not_count() {
    let mut n = Nap::begin(Kind::Plain, 60);
    n.sleeps(1_000);
    n.wakes(40, TIMER, 1 << 12);
    assert_eq!((n.get(Count::Sleeps), n.get(Count::Short), n.slept_us(), n.by_pin(12)), (0, 1, 0, 0));
    assert_eq!(n.get(Count::Asleep), 0);
}

/// Pin 7 is the bit clock of the sound on one model and rings on the other.
#[test]
fn the_pin_with_two_meanings_is_not_among_them() {
    assert!(PINS.iter().all(|(pin, _)| *pin != 7));
}

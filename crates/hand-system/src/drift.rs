//! How much too fast or too slow the clock of this device goes.
//!
//! Between two true times, from satellites or from servers, it has counted some
//! microseconds too many or too few. What two such measures in a row agree on
//! is put right from then on, and outlives a restart. One alone says nothing:
//! a server may be wrong, and in light sleep another oscillator counts, whose
//! errors nobody knows beforehand.

use crate::bare::Source;

/// A true time, when it came by the clock of the processor, and how far it may
/// be off: all in microseconds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Told {
    pub utc: i64,
    pub at: u64,
    pub doubt: u64,
    pub by: Source,
}

/// Rates are in hundredths of a millionth; more than 0 if the clock is slow.
/// Every byte of this lies in memory that is short, so nothing is an `Option`.
#[derive(Clone, Copy, Debug)]
pub struct Drift {
    /// The newest time and its moment.
    utc: i64,
    at: u64,
    /// That from which is measured, and its doubt: [`UNKNOWN`] if there is none.
    from_utc: i64,
    from_at: u64,
    from_doubt: u32,
    rate: i16,
    /// What was measured last, or [`NONE`].
    last: i16,
}

/// Microseconds: more than an hour is as good as nothing.
const UNKNOWN: u32 = u32::MAX;

/// Shorter says too little.
const LEAST: u64 = 12 * 3_600_000_000;
/// So much may be unknown in a measure, and so far may two of them differ.
const FINE: i16 = 500;
/// A crystal is off by 50 millionths at most, the cold adds some. Whoever lies
/// about the time can spoil the clock by no more than this either.
const MOST: i16 = 15_000;
/// Hundredths of a millionth.
const UNIT: i128 = 100_000_000;
const NONE: i16 = i16::MIN;

impl Default for Drift {
    fn default() -> Self {
        Self { utc: 0, at: u64::MAX, from_utc: 0, from_at: 0, from_doubt: UNKNOWN, rate: 0, last: NONE }
    }
}

impl Drift {
    /// Microseconds to add when the clock has counted so many.
    #[must_use]
    pub fn adds(rate: i16, counted: u64) -> i64 {
        i64::try_from(i128::from(counted) * i128::from(rate) / UNIT).unwrap_or(0)
    }

    #[must_use]
    pub fn rate(&self) -> i16 {
        self.rate
    }

    fn measure_from(&mut self, t: Told) {
        (self.from_utc, self.from_at) = (t.utc, t.at);
        // The owner's minute is not a measure.
        let doubt = if t.by == Source::Hand { UNKNOWN } else { t.doubt.try_into().unwrap_or(UNKNOWN) };
        self.from_doubt = doubt;
    }

    /// The time by which the clock goes now. Call it again and again: one that
    /// came at the same moment as before is the same one, put right after sleep.
    /// True if something was measured, which is to be kept.
    pub fn heard(&mut self, t: Told) -> bool {
        let before = core::mem::replace(&mut self.utc, t.utc);
        if core::mem::replace(&mut self.at, t.at) == t.at {
            self.from_utc = self.from_utc.saturating_add(t.utc.saturating_sub(before));
            return false;
        }
        if self.from_doubt == UNKNOWN || t.by == Source::Hand {
            self.measure_from(t);
            return false;
        }
        let counted = t.at.saturating_sub(self.from_at);
        let doubt = i128::from(self.from_doubt) + i128::from(t.doubt);
        if counted < LEAST || doubt * UNIT > i128::from(counted) * i128::from(FINE) {
            if t.doubt < self.from_doubt.into() {
                self.measure_from(t);
            }
            return false;
        }
        let ahead = i128::from(t.utc) - i128::from(self.from_utc) - i128::from(counted);
        self.measure_from(t);
        let rate = i16::try_from(ahead * UNIT / i128::from(counted)).unwrap_or(NONE);
        if rate.unsigned_abs() > MOST.unsigned_abs() {
            // One of the two was wrong.
            return false;
        }
        let last = core::mem::replace(&mut self.last, rate);
        if last != NONE && last.abs_diff(rate) <= FINE.unsigned_abs() {
            self.rate = i16::midpoint(last, rate);
        }
        true
    }

    /// For the settings. `None` before the first measure.
    #[must_use]
    pub fn write(&self) -> Option<[u8; 4]> {
        let ([a, b], [c, d]) = (self.rate.to_le_bytes(), self.last.to_le_bytes());
        (self.last != NONE).then_some([a, b, c, d])
    }

    pub fn read(&mut self, [a, b, c, d]: [u8; 4]) {
        let (rate, last) = (i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d]));
        if rate.unsigned_abs().max(last.unsigned_abs()) <= MOST.unsigned_abs() {
            (self.rate, self.last) = (rate, last);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 86_400_000_000;

    /// A true time after `days` by a clock that is slow by so many millionths.
    fn told(days: u64, slow: i64, doubt: u64) -> Told {
        let at = 5_000_000 + days * DAY;
        Told {
            utc: 1_900_000_000_000_000 + (days * DAY) as i64 + days as i64 * 86_400 * slow,
            at,
            doubt,
            by: Source::Gps,
        }
    }

    #[test]
    fn two_that_agree_put_the_clock_right() {
        let mut d = Drift::default();
        for (day, rate) in [(0, 0), (1, 0), (2, 2000), (3, 2000)] {
            assert_eq!(d.heard(told(day, 20, 1000)), day > 0);
            assert!(!d.heard(told(day, 20, 1000)), "the same one again");
            assert_eq!(d.rate(), rate, "day {day}");
        }
        // 20 millionths of a day are 1.7 s.
        assert_eq!((Drift::adds(d.rate(), DAY), Drift::adds(-2000, DAY)), (1_728_000, -1_728_000));
        assert_eq!(Drift::adds(i16::MAX, u64::MAX), i64::try_from(i128::from(u64::MAX) * 32_767 / UNIT).unwrap());
        // It is there after a restart, and one measure is enough then.
        let mut e = Drift::default();
        e.read(d.write().unwrap());
        assert_eq!(e.rate(), 2000);
        e.heard(told(0, 24, 1000));
        e.heard(told(1, 24, 1000));
        assert_eq!(e.rate(), 2200);
    }

    #[test]
    fn what_cannot_be_true_changes_nothing() {
        let mut d = Drift::default();
        d.heard(told(0, 20, 1000));
        // Twenty seconds in a day: somebody is wrong.
        let mut t = told(1, 20, 1000);
        t.utc += 20_000_000;
        d.heard(t);
        assert_eq!((d.rate(), d.write()), (0, None));
        // Too soon after the last one, or too vague.
        t.at += LEAST - 1;
        t.utc += LEAST as i64 - 1;
        d.heard(t);
        d.heard(told(3, 20, 2_000_000));
        assert_eq!(d.write(), None);
        for bad in [[0xff, 0x7f, 0, 0], [0, 0, 0, 0x80], [0, 0x80, 0, 0]] {
            d.read(bad);
            assert_eq!(d.write(), None);
        }
        d.heard(Told { utc: i64::MAX, at: u64::MAX, doubt: u64::MAX, by: Source::Network });
        d.heard(Told { utc: i64::MIN, at: 0, doubt: 0, by: Source::Network });
    }

    /// One that differs from the last is not believed, but the next may prove it.
    #[test]
    fn a_measure_that_stands_alone_is_not_used() {
        let mut d = Drift::default();
        let mut utc = told(0, 0, 0).utc;
        for (day, slow, rate) in [(0, 0, 0), (1, 20, 0), (2, 60, 0), (3, 20, 0), (4, 22, 2100)] {
            utc += if day > 0 { DAY as i64 + 86_400 * slow } else { 0 };
            d.heard(Told { utc, ..told(day, 0, 1000) });
            assert_eq!(d.rate(), rate, "day {day}");
        }
    }

    #[test]
    fn the_owners_time_is_no_measure() {
        let mut d = Drift::default();
        for day in 0..4 {
            d.heard(Told { by: if day % 2 == 1 { Source::Hand } else { Source::Gps }, ..told(day, 20, 1000) });
        }
        assert_eq!(d.write(), None);
    }

    /// What sleep made wrong was put right already, and is not the crystal's.
    #[test]
    fn what_was_put_right_after_sleep_counts_once() {
        let mut d = Drift::default();
        let mut put_right = 0;
        for day in 0..3 {
            let mut t = told(day, 20, 1000);
            // The processor has slept, and counted so much less.
            t.at -= put_right;
            d.heard(t);
            t.utc += 30_000_000;
            put_right += 30_000_000;
            d.heard(t);
        }
        assert_eq!(d.rate(), 2000);
    }
}

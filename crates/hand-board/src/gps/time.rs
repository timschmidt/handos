//! Time from the receiver, with how wrong it may be.
use super::ubx::Pvt;

#[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd, Ord)]
pub struct Date {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

impl Date {
    /// `None` for a day that does not exist, or outside 2024 to 2099. A receiver that has the week wrong reports years
    /// far in the past.
    #[must_use]
    pub const fn new(year: u16, month: u8, day: u8) -> Option<Self> {
        let days = match month {
            4 | 6 | 9 | 11 => 30,
            // Right for every year in the range.
            2 if year.is_multiple_of(4) => 29,
            2 => 28,
            1..=12 => 31,
            _ => return None,
        };
        if 2024 <= year && year <= 2099 && 1 <= day && day <= days { Some(Self { year, month, day }) } else { None }
    }

    /// Days since 1 January 1970.
    #[must_use]
    pub const fn days(self) -> i32 {
        // Years that start in March, so that a leap day is the last one. 719,468 days from 1 March of year 0.
        let (year, month) = (self.year as i32, self.month as i32);
        let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
        365 * year + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + self.day as i32 - 1 - 719_468
    }
}

/// A moment, in nanoseconds since 1 January 1970, UTC, without leap seconds.
#[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd, Ord)]
pub struct Utc {
    pub unix_ns: i64,
}

impl Utc {
    /// `rest` is month, day, hour, minute, second; `nano` may be negative. `None` if that moment does not exist, and
    /// during a leap second, which Unix time cannot express.
    #[must_use]
    pub fn new(year: u16, [month, day, hour, minute, second]: [u8; 5], nano: i32) -> Option<Self> {
        let days = Date::new(year, month, day)?.days();
        if hour > 23 || minute > 59 || second > 59 || nano.unsigned_abs() > 1_000_000_000 {
            return None;
        }
        let seconds = i64::from(days) * 86_400 + i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second);
        Some(Self { unix_ns: seconds * 1_000_000_000 + i64::from(nano) })
    }
}

/// "At this moment of the ESP32's clock it was that time."
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClockSample {
    pub utc: Utc,
    /// The caller's clock, in microseconds.
    pub at_us: u64,
    /// The true time is not further away than this. Three times the receiver's standard deviation, and what the way
    /// into the ESP32 adds.
    pub uncertainty_ns: u64,
}

/// Joins the two things the receiver sends: a pulse at the start of each second, which does not say which second it
/// was, and a message somewhat later that does.
#[derive(Clone, Copy, Debug, Default)]
pub struct Clock {
    pulse_us: Option<u64>,
}

/// From the pulse to the caller's time stamp: an interrupt of the ESP32. Guess, on the safe side.
const PULSE_DELAY_NS: u64 = 20_000;
/// How long after its second a message may arrive, with one fix per second.
const PERIOD_US: u64 = 1_000_000;

impl Clock {
    /// The pulse pin has gone high at `at_us`. By default the receiver sends pulses only while it knows the time.
    pub fn pulse(&mut self, at_us: u64) {
        self.pulse_us = Some(at_us);
    }

    /// The first byte of the message `pvt` has arrived at `arrived_us`. Expects the receiver's default of one fix per
    /// second. `None` while the receiver is not sure of the time.
    ///
    /// Without a pulse the answer is good to half a second only: the receiver does not say how long it calculates.
    pub fn time(&mut self, pvt: &Pvt, arrived_us: u64) -> Option<ClockSample> {
        const SECOND: i64 = 1_000_000_000;
        let pulse = self.pulse_us.take().filter(|p| arrived_us.checked_sub(*p).is_some_and(|age| age < PERIOD_US));
        let utc = pvt.utc?;
        let receiver = 3 * u64::from(pvt.time_accuracy_ns);
        // A fix is calculated for a moment next to a full second. When it is not, it cannot be joined with a pulse.
        let second = (utc.unix_ns + SECOND / 2).div_euclid(SECOND) * SECOND;
        if let Some(at_us) = pulse.filter(|_| (utc.unix_ns - second).abs() < 10_000_000) {
            return Some(ClockSample {
                utc: Utc { unix_ns: second },
                at_us,
                uncertainty_ns: receiver + PULSE_DELAY_NS,
            });
        }
        let half = PERIOD_US * 1000 / 2;
        Some(ClockSample {
            utc: Utc { unix_ns: utc.unix_ns + half as i64 },
            at_us: arrived_us,
            uncertainty_ns: receiver + half,
        })
    }
}

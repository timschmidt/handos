//! Calendar arithmetic. A day is a number counted from 1970-01-01, a moment
//! is `i64` seconds since then in UTC, and a wall-clock time is a [`Local`].

pub const DAY: i64 = 86_400;
/// Dates outside these years are refused; four digits is all the formats have.
pub const MIN_YEAR: i32 = 1600;
pub const MAX_YEAR: i32 = 9999;
/// 1600-01-01 and 9999-12-31 as day numbers.
pub const MIN_DAY: i32 = -135_140;
pub const MAX_DAY: i32 = 2_932_896;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

/// What a wall clock and calendar show, without saying where.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Local {
    pub day: i32,
    /// Seconds since midnight, below 86 400.
    pub secs: u32,
}

impl Date {
    /// `None` for a date that does not exist or is out of range.
    pub fn new(year: i32, month: u8, day: u8) -> Option<Self> {
        ((MIN_YEAR..=MAX_YEAR).contains(&year)
            && (1..=12).contains(&month)
            && (1..=month_len(year, month)).contains(&day))
        .then_some(Date { year, month, day })
    }

    /// Day number. The calendar is counted in years that start in March, so
    /// that the leap day comes last.
    pub fn number(self) -> i32 {
        let (m, d) = (i32::from(self.month), i32::from(self.day));
        let y = if m <= 2 { self.year - 1 } else { self.year };
        let era = y.div_euclid(400);
        let yoe = y.rem_euclid(400);
        let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
        era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
    }

    pub fn from_number(n: i32) -> Self {
        // In 32 bits: the device has no division for more.
        let z = n.saturating_add(719_468);
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i32::from(month <= 2);
        Date { year, month: month as u8, day: (doy - (153 * mp + 2) / 5 + 1) as u8 }
    }
}

pub fn is_leap(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

pub fn month_len(year: i32, month: u8) -> u8 {
    match month {
        2 => 28 + u8::from(is_leap(year)),
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Monday is 0.
pub fn weekday(day: i32) -> u8 {
    (day.rem_euclid(7) + 3) as u8 % 7
}

impl Local {
    pub fn new(day: i32, hour: u8, minute: u8) -> Self {
        Local { day, secs: (u32::from(hour) * 60 + u32::from(minute)) * 60 }
    }

    /// Seconds since 1970 as if the clock stood in UTC.
    pub fn as_utc(self) -> i64 {
        i64::from(self.day) * DAY + i64::from(self.secs)
    }

    /// The reverse of [`Local::as_utc`]; far-off values stop at the last day.
    pub fn from_utc(t: i64) -> Self {
        let day = t.div_euclid(DAY).clamp(i64::from(i32::MIN / 2), i64::from(i32::MAX / 2));
        Local { day: day as i32, secs: t.rem_euclid(DAY) as u32 }
    }

    pub fn hour(self) -> u8 {
        (self.secs / 3600) as u8
    }

    pub fn minute(self) -> u8 {
        (self.secs / 60 % 60) as u8
    }
}

/// A date with or without a time, as the text formats write it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub day: i32,
    pub secs: Option<u32>,
}

/// `20261224T093000`, the basic form of ISO 8601.
impl core::fmt::Display for Stamp {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        let d = Date::from_number(self.day);
        write!(f, "{:04}{:02}{:02}", d.year, d.month, d.day)?;
        match self.secs {
            Some(s) => write!(f, "T{:02}{:02}{:02}", s / 3600, s / 60 % 60, s % 60),
            None => Ok(()),
        }
    }
}

/// Reads `20261224`, `2026-12-24`, `20261224T0930`, `2026-12-24 09:30:00` and
/// the like. The flag says that a `Z` for UTC followed.
pub fn parse_stamp(text: &str) -> Option<(Stamp, bool)> {
    let text = text.trim();
    let (date, time) = match text.find(['T', 't', ' ']) {
        Some(i) => (text.get(..i)?, Some(text.get(i + 1..)?)),
        None => (text, None),
    };
    let digits = |s: &str, sep: char| {
        let (mut v, mut n) = (0u32, 0u32);
        for c in s.chars().filter(|c| *c != sep) {
            v = v.checked_mul(10)?.checked_add(c.to_digit(10)?)?;
            n += 1;
        }
        Some((v, n))
    };
    let (v, 8) = digits(date, '-')? else { return None };
    let day = Date::new((v / 10_000) as i32, (v / 100 % 100) as u8, (v % 100) as u8)?.number();
    let Some(time) = time else { return Some((Stamp { day, secs: None }, false)) };
    let utc = time.ends_with(['Z', 'z']);
    let time = time.trim_end_matches(['Z', 'z']);
    // Fractions of a second are dropped.
    let (v, n) = digits(time.split(['.', ',']).next()?, ':')?;
    let v = match n {
        4 => v * 100,
        6 => v,
        _ => return None,
    };
    let (h, m, s) = (v / 10_000, v / 100 % 100, (v % 100).min(59));
    (h < 24 && m < 60).then_some((Stamp { day, secs: Some(h * 3600 + m * 60 + s) }, utc))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_day_in_order() {
        // The slow and obvious calendar: count up one day at a time.
        let (mut y, mut m, mut d) = (MIN_YEAR, 1, 1);
        for n in MIN_DAY..=MAX_DAY {
            let date = Date { year: y, month: m, day: d };
            assert_eq!(Date::from_number(n), date);
            assert_eq!(date.number(), n);
            d += 1;
            if d > month_len(y, m) {
                (d, m) = (1, m + 1);
            }
            if m > 12 {
                (m, y) = (1, y + 1);
            }
        }
        assert_eq!(y, MAX_YEAR + 1);
        assert_eq!(weekday(0), 3); // A Thursday.
        assert_eq!(Date::from_number(20_811), Date { year: 2026, month: 12, day: 24 });
        assert_eq!(weekday(20_811), 3);
        assert_eq!(Date::new(2100, 2, 29), None);
    }

    #[test]
    fn stamps() {
        let day = 20_811;
        for (t, secs, utc) in [
            ("20261224", None, false),
            ("2026-12-24", None, false),
            ("20261224T093005Z", Some(34_205), true),
            ("2026-12-24 09:30", Some(34_200), false),
            ("2026-12-24T09:30:05.123Z", Some(34_205), true),
        ] {
            assert_eq!(parse_stamp(t), Some((Stamp { day, secs }, utc)), "{t}");
        }
        assert_eq!(Stamp { day, secs: Some(34_205) }.to_string(), "20261224T093005");
        for t in ["", "2026", "20261324", "20261224T", "20261224T2500", "99999999999999", "é", "2026122\u{665}"] {
            assert_eq!(parse_stamp(t), None, "{t}");
        }
    }
}

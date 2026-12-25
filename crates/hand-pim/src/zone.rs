//! Time zones with daylight saving, from rules of a few bytes each.
//!
//! Only the rules in force today are known, not their history: an event of
//! 1995 is shown with today's summer time dates. Morocco, Western Sahara, Gaza
//! and Hebron also move their clocks for Ramadan; that is not covered.

use crate::time::{DAY, Date, Local, month_len, weekday};
use crate::zone_table::{RULES, WINDOWS, ZONES};

/// The n-th weekday of a month at a wall-clock time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    pub month: u8,
    /// 1 to 4, or 5 for the last.
    pub week: u8,
    /// Monday is 0.
    pub weekday: u8,
    /// Minutes after midnight on the clock before the change; may be
    /// negative or beyond the day.
    pub minute: i16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Summer {
    /// Minutes east of UTC while summer time holds.
    pub offset: i16,
    pub start: Change,
    pub end: Change,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZoneRule {
    /// Minutes east of UTC.
    pub standard: i16,
    pub summer: Option<Summer>,
}

/// Where an event's clock stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    /// Wherever the owner is. All-day events are always like this.
    Floating,
    Utc,
    /// Place in the built-in table; these numbers never change.
    Named(u16),
    /// A rule that came with an imported event.
    Rule(ZoneRule),
}

impl Change {
    /// The change in `year`, in local seconds since 1970 on the old clock.
    fn at(&self, year: i32) -> i64 {
        let first = Date { year, month: self.month, day: 1 }.number();
        let mut day = i32::from((self.weekday + 7 - weekday(first)) % 7) + 7 * (i32::from(self.week) - 1);
        while day >= i32::from(month_len(year, self.month)) {
            day -= 7;
        }
        i64::from(first + day) * DAY + i64::from(self.minute) * 60
    }

    fn valid(&self) -> bool {
        (1..=12).contains(&self.month)
            && (1..=5).contains(&self.week)
            && self.weekday < 7
            && self.minute.unsigned_abs() <= 7 * 1440
    }
}

impl ZoneRule {
    pub const UTC: ZoneRule = ZoneRule { standard: 0, summer: None };

    pub const fn fixed(minutes: i16) -> Self {
        ZoneRule { standard: minutes, summer: None }
    }

    /// Whether offsets and dates are ones a real zone could have.
    pub fn valid(&self) -> bool {
        let near = |m: i16| m.unsigned_abs() <= 1440;
        near(self.standard) && self.summer.is_none_or(|s| near(s.offset) && s.start.valid() && s.end.valid())
    }

    /// Seconds east of UTC at a moment.
    pub fn offset_at(&self, utc: i64) -> i64 {
        let std = i64::from(self.standard) * 60;
        let Some(s) = &self.summer else { return std };
        let dst = i64::from(s.offset) * 60;
        let year = Date::from_number(Local::from_utc(utc + std).day).year;
        let (start, end) = (s.start.at(year) - std, s.end.at(year) - dst);
        let summer = if start <= end { start <= utc && utc < end } else { !(end <= utc && utc < start) };
        if summer { dst } else { std }
    }

    pub fn to_local(&self, utc: i64) -> Local {
        Local::from_utc(utc + self.offset_at(utc))
    }

    /// The moment a wall clock shows `l`. As iCalendar asks: a time that
    /// comes twice means the first, a time that is skipped is read with the
    /// offset from before the gap.
    pub fn to_utc(&self, l: Local) -> i64 {
        let t = l.as_utc();
        let a = i64::from(self.standard) * 60;
        let b = self.summer.map_or(a, |s| i64::from(s.offset) * 60);
        let (late, early) = (t - a.min(b), t - a.max(b));
        if self.offset_at(early) == a.max(b) { early } else { late }
    }
}

impl Zone {
    /// By IANA or Windows name.
    pub fn by_name(name: &str) -> Option<Zone> {
        // Some programs put a path in front: "/freeassociation.sourceforge.net/Europe/Rome".
        let find = |n: &str| ZONES.iter().position(|z| z.0.eq_ignore_ascii_case(n)).map(|i| i as u16);
        if matches!(name, "UTC" | "GMT" | "Etc/UTC" | "Etc/GMT" | "Z") {
            return Some(Zone::Utc);
        }
        let mut n = name.trim_matches('"');
        loop {
            if let Some(i) = find(n) {
                return Some(Zone::Named(i));
            }
            match n.split_once('/') {
                Some((_, rest)) if name.starts_with('/') => n = rest,
                _ => break,
            }
        }
        WINDOWS.iter().find(|w| w.0.eq_ignore_ascii_case(n)).and_then(|w| find(w.1)).map(Zone::Named)
    }

    pub fn name(&self) -> Option<&'static str> {
        match self {
            Zone::Utc => Some("UTC"),
            Zone::Named(i) => ZONES.get(usize::from(*i)).map(|z| z.0),
            _ => None,
        }
    }

    /// The rule to use; `here` is the owner's own zone.
    pub fn rule(&self, here: &ZoneRule) -> ZoneRule {
        match self {
            Zone::Floating => *here,
            Zone::Utc => ZoneRule::UTC,
            // A number from newer firmware than this: the owner's zone is the best guess.
            Zone::Named(i) => {
                ZONES.get(usize::from(*i)).and_then(|z| RULES.get(usize::from(z.1))).map_or(*here, |r| *r)
            }
            Zone::Rule(r) => *r,
        }
    }
}

/// All zone names with their numbers, for the picker.
pub fn all() -> impl Iterator<Item = (u16, &'static str)> {
    ZONES.iter().enumerate().map(|(i, z)| (i as u16, z.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn against_zoneinfo() {
        let mut n = 0;
        for line in include_str!("../tests/data/zones.txt").lines().skip(1) {
            let mut f = line.split(' ');
            let r = Zone::by_name(f.next().unwrap()).unwrap().rule(&ZoneRule::UTC);
            assert!(r.valid());
            let mut off: i64 = f.next().unwrap().parse().unwrap();
            for c in f {
                let (t, next) = c.split_once(':').unwrap();
                let (t, next): (i64, i64) = (t.parse().unwrap(), next.parse().unwrap());
                assert_eq!((r.offset_at(t - 1), r.offset_at(t)), (off * 60, next * 60), "{line}");
                // Both directions around the change.
                for d in [-7200, -1, 0, 1, 1800, 7200] {
                    let l = r.to_local(t + d);
                    let back = r.to_utc(l);
                    assert_eq!(r.to_local(back), l);
                    assert!(back == t + d || back == t + d - (off - next) * 60, "{line} {d}");
                }
                if next > off {
                    // In the gap: the old offset counts.
                    assert_eq!(r.to_utc(Local::from_utc(t + off * 60 + 60)), t + 60);
                }
                off = next;
                n += 1;
            }
        }
        assert!(n > 1000, "{n}");
    }

    #[test]
    fn names() {
        assert_eq!(Zone::by_name("Eastern Standard Time"), Zone::by_name("America/New_York"));
        assert_eq!(Zone::by_name("/x.org/20070101/Europe/Berlin"), Zone::by_name("Europe/Berlin"));
        assert_eq!(Zone::by_name("Middle/Earth"), None);
        assert_eq!(Zone::by_name("utc-nonsense"), None);
        assert!(ZONES.len() < 1024 && WINDOWS.iter().all(|w| Zone::by_name(w.0).is_some()));
    }
}

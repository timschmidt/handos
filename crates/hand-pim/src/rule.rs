//! Repeating events after RFC 5545: DAILY, WEEKLY, MONTHLY and YEARLY with
//! INTERVAL, COUNT, UNTIL, BYDAY, BYMONTHDAY, BYMONTH, BYSETPOS and WKST.
//! The rest (hours, week numbers, days of the year) is refused, never guessed.
//!
//! As in the reference library, a start that does not fit its own rule is not
//! an occurrence. An event has at most one occurrence a day, so its day in
//! its own zone names an occurrence.

use crate::time::{Date, Local, MAX_DAY, MAX_YEAR, Stamp, month_len, parse_stamp, weekday};
use crate::wire::{In, NoSpace, Out};
use crate::zone::ZoneRule;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Freq {
    #[default]
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum End {
    #[default]
    Never,
    /// This many occurrences, counted before exceptions are taken out.
    Count(u32),
    /// Last day, in the event's zone.
    Day(i32),
    /// Last moment, UTC.
    Moment(i64),
}

/// "The second Tuesday": weekday (Monday is 0) and which, negative from the end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Nth {
    pub nth: i8,
    pub weekday: u8,
}

pub const MAX_NTH: usize = 7;
pub const MAX_POS: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rule {
    pub freq: Freq,
    /// Every n-th day, week, month or year. 0 is read as 1.
    pub interval: u16,
    pub end: End,
    /// Bit 0 is Monday.
    pub weekdays: u8,
    /// Unused places have `nth` 0.
    pub nth: [Nth; MAX_NTH],
    /// Bits 1 to 31.
    pub month_days: u32,
    /// The same, counted from the end of the month.
    pub month_days_back: u32,
    /// Bits 1 to 12.
    pub months: u16,
    /// Which of the days of one period count; 0 is unused.
    pub positions: [i16; MAX_POS],
    /// First day of the week, Monday is 0.
    pub week_start: u8,
}

impl Rule {
    pub fn every(freq: Freq) -> Self {
        Rule { freq, interval: 1, ..Rule::default() }
    }

    /// Whether every value is in range. Rules read from outside are checked once.
    pub fn valid(&self) -> bool {
        self.weekdays < 0x80
            && self.nth.iter().all(|n| n.weekday < 7 && n.nth.unsigned_abs() <= 53)
            && (self.month_days | self.month_days_back) & 1 == 0
            && self.months & !0x1ffe == 0
            && self.positions.iter().all(|p| p.unsigned_abs() <= 366)
            && self.week_start < 7
            && self.end != End::Count(0)
    }

    fn step(&self) -> i32 {
        i32::from(self.interval.max(1))
    }

    pub(crate) fn encode(&self, o: &mut Out) -> Result<(), NoSpace> {
        let end = match self.end {
            End::Never => 0,
            End::Count(_) => 1,
            End::Day(_) => 2,
            End::Moment(_) => 3,
        };
        o.byte(self.freq as u8 | end << 2 | self.week_start << 4)?;
        let nth = self.nth.iter().filter(|n| n.nth != 0);
        let positions = self.positions.iter().filter(|p| **p != 0);
        let has = [
            self.step() != 1,
            self.weekdays != 0,
            nth.clone().count() != 0,
            self.month_days != 0,
            self.month_days_back != 0,
            self.months != 0,
            positions.clone().count() != 0,
        ];
        o.byte(has.iter().enumerate().fold(0, |b, (i, h)| b | u8::from(*h) << i))?;
        match self.end {
            End::Never => {}
            End::Count(n) => o.uint(n)?,
            End::Day(d) => o.int(d)?,
            End::Moment(t) => o.bytes(&t.to_le_bytes())?,
        }
        if has[0] {
            o.uint(self.step() as u32)?;
        }
        if has[1] {
            o.byte(self.weekdays)?;
        }
        if has[2] {
            o.byte(nth.clone().count() as u8)?;
            for n in nth {
                o.bytes(&[n.nth as u8, n.weekday])?;
            }
        }
        if has[3] {
            o.uint(self.month_days >> 1)?;
        }
        if has[4] {
            o.uint(self.month_days_back >> 1)?;
        }
        if has[5] {
            o.uint(u32::from(self.months))?;
        }
        if has[6] {
            o.byte(positions.clone().count() as u8)?;
            for p in positions {
                o.int(i32::from(*p))?;
            }
        }
        Ok(())
    }

    pub(crate) fn decode(b: &[u8]) -> Option<Rule> {
        let mut i = In(b);
        let head = i.byte()?;
        let has = i.byte()?;
        let mut r = Rule {
            freq: [Freq::Daily, Freq::Weekly, Freq::Monthly, Freq::Yearly][usize::from(head & 3)],
            interval: 1,
            week_start: head >> 4,
            ..Rule::default()
        };
        r.end = match head >> 2 & 3 {
            0 => End::Never,
            1 => End::Count(i.uint()?),
            2 => End::Day(i.int()?),
            _ => End::Moment(i64::from_le_bytes(i.bytes(8)?.try_into().ok()?)),
        };
        if has & 1 != 0 {
            r.interval = i.uint()?.try_into().ok()?;
        }
        if has & 2 != 0 {
            r.weekdays = i.byte()?;
        }
        if has & 4 != 0 {
            for k in 0..usize::from(i.byte()?) {
                *r.nth.get_mut(k)? = Nth { nth: i.byte()? as i8, weekday: i.byte()? };
            }
        }
        if has & 8 != 0 {
            r.month_days = i.uint()?.checked_mul(2)?;
        }
        if has & 16 != 0 {
            r.month_days_back = i.uint()?.checked_mul(2)?;
        }
        if has & 32 != 0 {
            r.months = i.uint()?.try_into().ok()?;
        }
        if has & 64 != 0 {
            for k in 0..usize::from(i.byte()?) {
                *r.positions.get_mut(k)? = i.int()?.try_into().ok()?;
            }
        }
        r.valid().then_some(r)
    }

    /// The days of all occurrences, in order.
    pub fn days(&self, start: Local, zone: ZoneRule) -> Days {
        let mut rule = *self;
        // What the start implies when the rule does not say.
        let date = Date::from_number(start.day);
        let by_day = rule.weekdays != 0 || rule.nth.iter().any(|n| n.nth != 0);
        if !by_day && rule.month_days == 0 && rule.month_days_back == 0 {
            match rule.freq {
                Freq::Daily => {}
                Freq::Weekly => rule.weekdays = 1 << weekday(start.day),
                Freq::Monthly => rule.month_days = 1 << date.day,
                Freq::Yearly => {
                    if rule.months == 0 {
                        rule.months = 1 << date.month;
                    }
                    rule.month_days = 1 << date.day;
                }
            }
        }
        if matches!(rule.freq, Freq::Daily | Freq::Weekly) {
            // "The second Tuesday" means nothing within a week.
            for n in rule.nth.iter_mut().filter(|n| n.nth != 0) {
                rule.weekdays |= 1 << n.weekday;
                *n = Nth::default();
            }
        }
        Days { rule, zone, start, period: 0, first: 0, set: [0; 6], loaded: false, given: 0 }
    }

    /// The first day a repeating task falls due after `after`, for a task that was due on `due`.
    pub fn next_after(&self, due: i32, after: i32) -> Option<i32> {
        let mut days = self.days(Local { day: due, secs: 0 }, ZoneRule::UTC);
        days.seek(after);
        days.until(MAX_DAY.min(after.saturating_add(366 * 30))).find(|d| *d > after)
    }
}

const DAYS: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];
const FREQS: [(&str, Freq); 4] =
    [("DAILY", Freq::Daily), ("WEEKLY", Freq::Weekly), ("MONTHLY", Freq::Monthly), ("YEARLY", Freq::Yearly)];

/// The text form of iCalendar.
impl Rule {
    /// `None` for anything this type cannot express exactly.
    pub fn parse(text: &str) -> Option<Rule> {
        let mut r = Rule::every(Freq::Daily);
        let mut freq = None;
        for part in text.trim().split(';').filter(|p| !p.is_empty()) {
            let (key, value) = part.split_once('=')?;
            let value = value.trim();
            let list = value.split(',').map(str::trim);
            let is = |k: &str| key.trim().eq_ignore_ascii_case(k);
            if is("FREQ") {
                freq = Some(FREQS.iter().find(|f| f.0.eq_ignore_ascii_case(value))?.1);
            } else if is("INTERVAL") {
                r.interval = value.parse().ok().filter(|n| *n > 0)?;
            } else if is("COUNT") {
                r.end = End::Count(value.parse().ok()?);
            } else if is("UNTIL") {
                let (t, utc) = parse_stamp(value)?;
                r.end = match t.secs {
                    Some(secs) if utc => End::Moment(Local { day: t.day, secs }.as_utc()),
                    _ => End::Day(t.day),
                };
            } else if is("WKST") {
                r.week_start = day_code(value)?;
            } else if is("BYDAY") {
                let mut free = r.nth.iter_mut();
                for d in list {
                    let (n, code) = d.split_at_checked(d.len().checked_sub(2)?)?;
                    let weekday = day_code(code)?;
                    if n.is_empty() {
                        r.weekdays |= 1 << weekday;
                    } else {
                        *free.next()? = Nth { nth: n.parse().ok().filter(|n| *n != 0)?, weekday };
                    }
                }
            } else if is("BYMONTHDAY") {
                for d in list {
                    let n: i8 = d.parse().ok().filter(|n: &i8| (1..=31).contains(&n.unsigned_abs()))?;
                    let set = if n > 0 { &mut r.month_days } else { &mut r.month_days_back };
                    *set |= 1 << n.unsigned_abs();
                }
            } else if is("BYMONTH") {
                for m in list {
                    r.months |= 1 << m.parse().ok().filter(|m: &u8| (1..=12).contains(m))?;
                }
            } else if is("BYSETPOS") {
                let mut free = r.positions.iter_mut();
                for p in list {
                    *free.next()? = p.parse().ok().filter(|p| *p != 0)?;
                }
            } else {
                return None;
            }
        }
        r.freq = freq?;
        r.valid().then_some(r)
    }
}

impl core::fmt::Display for Rule {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        let name = FREQS.iter().find(|n| n.1 == self.freq).map_or("DAILY", |n| n.0);
        write!(f, "FREQ={name}")?;
        if self.step() != 1 {
            write!(f, ";INTERVAL={}", self.interval)?;
        }
        match self.end {
            End::Never => {}
            End::Count(n) => write!(f, ";COUNT={n}")?,
            End::Day(d) => write!(f, ";UNTIL={}", Stamp { day: d, secs: None })?,
            End::Moment(t) => {
                let l = Local::from_utc(t);
                write!(f, ";UNTIL={}Z", Stamp { day: l.day, secs: Some(l.secs) })?;
            }
        }
        let mut sep = ";BYDAY=";
        for n in self.nth.iter().filter(|n| n.nth != 0) {
            write!(f, "{sep}{}{}", n.nth, DAYS[usize::from(n.weekday % 7)])?;
            sep = ",";
        }
        for (_, d) in DAYS.iter().enumerate().filter(|(i, _)| self.weekdays & 1 << i != 0) {
            write!(f, "{sep}{d}")?;
            sep = ",";
        }
        sep = ";BYMONTHDAY=";
        for (set, sign) in [(self.month_days, ""), (self.month_days_back, "-")] {
            for d in (1..32).filter(|d| set & 1 << d != 0) {
                write!(f, "{sep}{sign}{d}")?;
                sep = ",";
            }
        }
        sep = ";BYMONTH=";
        for m in (1..13).filter(|m| self.months & 1 << m != 0) {
            write!(f, "{sep}{m}")?;
            sep = ",";
        }
        sep = ";BYSETPOS=";
        for p in self.positions.iter().filter(|p| **p != 0) {
            write!(f, "{sep}{p}")?;
            sep = ",";
        }
        if self.week_start != 0 {
            write!(f, ";WKST={}", DAYS[usize::from(self.week_start % 7)])?;
        }
        Ok(())
    }
}

fn day_code(s: &str) -> Option<u8> {
    DAYS.iter().position(|d| d.eq_ignore_ascii_case(s)).map(|i| i as u8)
}

/// Iterates over the days of a rule. See [`Rule::days`].
#[derive(Clone, Debug)]
pub struct Days {
    rule: Rule,
    zone: ZoneRule,
    start: Local,
    /// Which period `set` holds, and its first day.
    period: i32,
    first: i32,
    /// Days of the period still to give.
    set: [u64; 6],
    loaded: bool,
    given: u32,
}

impl Days {
    /// Skip periods that end before `day`. With COUNT nothing is skipped,
    /// because every occurrence has to be counted.
    pub fn seek(&mut self, day: i32) {
        if matches!(self.rule.end, End::Count(_)) || day <= self.start.day || self.loaded {
            return;
        }
        let (a, b) = (Date::from_number(self.start.day), Date::from_number(day.min(MAX_DAY)));
        let periods = match self.rule.freq {
            Freq::Daily => day - self.start.day,
            Freq::Weekly => (day - self.start.day) / 7,
            Freq::Monthly => (b.year - a.year) * 12 + i32::from(b.month) - i32::from(a.month),
            Freq::Yearly => b.year - a.year,
        };
        self.period = periods / self.rule.step();
    }

    /// The next day not after `last`, or `None`. A rule that never matches
    /// ends here too, after looking at every period up to `last`.
    pub fn next_until(&mut self, last: i32) -> Option<i32> {
        loop {
            if !self.loaded {
                self.first = self.first_day()?;
                if self.first > last {
                    return None;
                }
                self.fill();
                self.loaded = true;
            }
            let Some(day) = self.peek() else {
                self.period = self.period.checked_add(1)?;
                self.loaded = false;
                continue;
            };
            if day > last {
                return None;
            }
            self.drop_day(day);
            if day < self.start.day {
                continue;
            }
            let past = match self.rule.end {
                End::Never => false,
                End::Count(n) => self.given >= n,
                End::Day(d) => day > d,
                End::Moment(t) => self.zone.to_utc(Local { day, secs: self.start.secs }) > t,
            };
            if past {
                self.period = i32::MAX;
                self.set = [0; 6];
                return None;
            }
            self.given += 1;
            return Some(day);
        }
    }

    /// The days up to and including `last`.
    pub fn until(mut self, last: i32) -> impl Iterator<Item = i32> {
        core::iter::from_fn(move || self.next_until(last))
    }

    fn peek(&self) -> Option<i32> {
        let (i, w) = self.set.iter().enumerate().find(|(_, w)| **w != 0)?;
        Some(self.first + i as i32 * 64 + w.trailing_zeros() as i32)
    }

    fn drop_day(&mut self, day: i32) {
        let i = (day - self.first) as usize;
        self.set[i / 64] &= !(1 << (i % 64));
    }

    /// First day of the current period, `None` beyond the calendar.
    fn first_day(&self) -> Option<i32> {
        let n = self.period.checked_mul(self.rule.step())?;
        let date = Date::from_number(self.start.day);
        let day = match self.rule.freq {
            Freq::Daily => self.start.day.checked_add(n)?,
            Freq::Weekly => {
                let back = i32::from((weekday(self.start.day) + 7 - self.rule.week_start) % 7);
                (self.start.day - back).checked_add(n.checked_mul(7)?)?
            }
            Freq::Monthly => {
                let m = (date.year * 12 + i32::from(date.month) - 1).checked_add(n)?;
                Date::new(m / 12, (m % 12) as u8 + 1, 1)?.number()
            }
            Freq::Yearly => Date::new(date.year.checked_add(n)?, 1, 1)?.number(),
        };
        (day <= MAX_DAY).then_some(day)
    }

    /// Work out which days of the current period match.
    fn fill(&mut self) {
        self.set = [0; 6];
        let date = Date::from_number(self.first);
        match self.rule.freq {
            Freq::Daily => self.fill_days(1),
            Freq::Weekly => self.fill_days(7),
            Freq::Monthly => self.fill_month(date.year, date.month, None),
            Freq::Yearly => {
                let year = (self.first, 365 + i32::from(crate::time::is_leap(date.year)));
                // "The 20th Monday" counts in the year unless months are named.
                let within = (self.rule.months == 0).then_some(year);
                for m in 1..=12 {
                    self.fill_month(date.year, m, within);
                }
            }
        }
        if self.rule.positions.iter().any(|p| *p != 0) {
            self.pick_positions();
        }
    }

    fn mark(&mut self, day: i32) {
        if let Some(w) = usize::try_from(day - self.first).ok().and_then(|i| Some((self.set.get_mut(i / 64)?, i % 64)))
        {
            *w.0 |= 1 << w.1;
        }
    }

    fn fill_days(&mut self, n: i32) {
        for day in self.first..self.first + n {
            let d = Date::from_number(day);
            if d.year <= MAX_YEAR && self.matches(d, day, (0, 0)) {
                self.mark(day);
            }
        }
    }

    fn fill_month(&mut self, year: i32, month: u8, within: Option<(i32, i32)>) {
        if self.rule.months != 0 && self.rule.months & 1 << month == 0 {
            return;
        }
        let first = Date { year, month, day: 1 }.number();
        let len = month_len(year, month);
        let span = within.unwrap_or((first, i32::from(len)));
        for day in 1..=len {
            let n = first + i32::from(day) - 1;
            if self.matches(Date { year, month, day }, n, span) {
                self.mark(n);
            }
        }
    }

    /// `span` is the first day and length of what "nth weekday" counts in.
    fn matches(&self, d: Date, day: i32, span: (i32, i32)) -> bool {
        let r = &self.rule;
        let wd = weekday(day);
        let month_ok = r.months == 0 || r.months & 1 << d.month != 0;
        let back = month_len(d.year, d.month) + 1 - d.day;
        let day_ok = (r.month_days | r.month_days_back) == 0
            || r.month_days & 1 << d.day != 0
            || r.month_days_back & 1 << back != 0;
        let (from_start, from_end) = ((day - span.0) / 7 + 1, (span.0 + span.1 - 1 - day) / 7 + 1);
        let mut nth = r.nth.iter().filter(|n| n.nth != 0).peekable();
        let week_ok = (r.weekdays == 0 && nth.peek().is_none())
            || r.weekdays & 1 << wd != 0
            || nth.any(|n| n.weekday == wd && (i32::from(n.nth) == from_start || -i32::from(n.nth) == from_end));
        month_ok && day_ok && week_ok
    }

    fn pick_positions(&mut self) {
        let total: u32 = self.set.iter().map(|w| w.count_ones()).sum();
        let mut seen = 0;
        for w in &mut self.set {
            let mut left = *w;
            while left != 0 {
                let bit = left.isolate_lowest_one();
                left ^= bit;
                seen += 1;
                let (pos, back) = (seen, seen - total as i32 - 1);
                if !self.rule.positions.iter().any(|p| *p != 0 && (i32::from(*p) == pos || i32::from(*p) == back)) {
                    *w ^= bit;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zone::Zone;

    fn vectors() -> impl Iterator<Item = (&'static str, ZoneRule, Local, Rule, usize, u64)> {
        include_str!("../tests/data/recurrence.txt").lines().skip(1).map(|line| {
            let mut f = line.split(' ');
            let zone = Zone::by_name(f.next().unwrap()).unwrap().rule(&ZoneRule::UTC);
            let start = parse_stamp(f.next().unwrap()).unwrap().0;
            let rule = Rule::parse(f.next().unwrap()).unwrap();
            let n = f.next().unwrap().parse().unwrap();
            let hash = u64::from_str_radix(f.next().unwrap(), 16).unwrap();
            (line, zone, Local { day: start.day, secs: start.secs.unwrap() }, rule, n, hash)
        })
    }

    #[test]
    fn against_dateutil() {
        let last = Date::new(2059, 12, 31).unwrap().number();
        for (line, zone, start, rule, n, hash) in vectors() {
            let (mut h, mut count) = (0xcbf2_9ce4_8422_2325u64, 0);
            for day in rule.days(start, zone).until(last).take(60) {
                let t = zone.to_utc(Local { day, secs: start.secs });
                if let Some(want) = line.split(' ').nth(5 + count).filter(|_| count < 2) {
                    assert_eq!(t, want.parse::<i64>().unwrap(), "{line}");
                }
                h = t.to_le_bytes().iter().fold(h, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3));
                count += 1;
            }
            assert_eq!((count, h), (n, hash), "{line}");
        }
    }

    #[test]
    fn text_and_bytes_round_trip() {
        for (line, _, _, rule, ..) in vectors() {
            assert_eq!(Rule::parse(&rule.to_string()), Some(rule), "{line}");
            let mut b = [0; 80];
            let mut o = Out::new(&mut b);
            rule.encode(&mut o).unwrap();
            assert_eq!(Rule::decode(o.finish()), Some(rule), "{line}");
        }
    }

    #[test]
    fn seeking_gives_the_same_days() {
        for (i, (line, zone, start, rule, ..)) in vectors().enumerate() {
            let from = start.day + (i as i32 * 37) % 4000;
            let mut days = rule.days(start, zone);
            days.seek(from);
            let last = from + 800;
            let quick: Vec<i32> = days.until(last).filter(|d| *d >= from).collect();
            let slow: Vec<i32> = rule.days(start, zone).until(last).filter(|d| *d >= from).collect();
            assert_eq!(quick, slow, "{line}");
        }
    }

    #[test]
    fn refused_and_odd_rules() {
        for bad in [
            "",
            "FREQ=HOURLY",
            "FREQ=DAILY;COUNT=0",
            "FREQ=DAILY;INTERVAL=0",
            "FREQ=YEARLY;BYWEEKNO=3",
            "FREQ=DAILY;BYHOUR=3,4",
            "FREQ=MONTHLY;BYDAY=XX",
            "FREQ=MONTHLY;BYDAY=\u{e9}",
            "FREQ=MONTHLY;BYMONTHDAY=32",
        ] {
            assert_eq!(Rule::parse(bad), None, "{bad}");
        }
        // Union of plain and numbered weekdays, as RFC 5545 has it.
        let r = Rule::parse("FREQ=MONTHLY;BYDAY=1TU,MO").unwrap();
        let start = Local { day: Date::new(2026, 12, 1).unwrap().number(), secs: 0 };
        let days: Vec<u8> =
            r.days(start, ZoneRule::UTC).until(start.day + 30).map(|d| Date::from_number(d).day).collect();
        assert_eq!(days, [1, 7, 14, 21, 28]);
        // Never matches: ends at the limit instead of running on.
        let r = Rule::parse("FREQ=MONTHLY;BYMONTH=2;BYMONTHDAY=30").unwrap();
        assert_eq!(r.days(start, ZoneRule::UTC).until(MAX_DAY).next(), None);
    }

    #[test]
    fn next_due() {
        let r = Rule::parse("FREQ=WEEKLY;INTERVAL=2").unwrap();
        assert_eq!(
            (r.next_after(100, 100), r.next_after(100, 114), r.next_after(100, 113)),
            (Some(114), Some(128), Some(114))
        );
    }

    #[test]
    fn damaged_bytes() {
        let mut x = crate::testing::Random(1);
        for _ in 0..200_000 {
            let b: Vec<u8> = (0..x.below(24)).map(|_| x.next() as u8).collect();
            if let Some(r) = Rule::decode(&b) {
                let start = Local { day: x.below(40_000) as i32, secs: 0 };
                r.days(start, ZoneRule::UTC).until(start.day + 400).for_each(drop);
            }
        }
    }
}

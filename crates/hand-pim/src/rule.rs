//! Repeating events after RFC 5545: DAILY, WEEKLY, MONTHLY and YEARLY with
//! INTERVAL, COUNT, UNTIL, BYDAY, BYMONTHDAY, BYMONTH, BYSETPOS and WKST.
//! The rest (hours, week numbers, days of the year) is refused, never guessed.
//!
//! As in the reference library, a start that does not fit its own rule is not
//! an occurrence. An event has at most one occurrence a day, so its day in
//! its own zone names an occurrence.

use crate::time::{Date, Local, MAX_DAY, MAX_YEAR, MIN_YEAR, Stamp, month_len, parse_stamp, weekday};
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
        // A day has one place at most, so all other positions never match.
        let positions = rule.positions.iter().filter(|p| **p != 0);
        let never = rule.freq == Freq::Daily && {
            let first = positions.clone().any(|p| p.unsigned_abs() == 1);
            positions.count() > 0 && !first
        };
        if rule.freq == Freq::Daily {
            rule.positions = [0; MAX_POS];
        }
        Days {
            rule,
            zone,
            start,
            date,
            period: if never { NEVER } else { 0 },
            first: 0,
            set: [0; 6],
            loaded: false,
            given: 0,
            #[cfg(test)]
            looks: 0,
            #[cfg(test)]
            walked: 0,
        }
    }

    /// How many occurrences there are before `day`.
    pub fn count_before(&self, start: Local, zone: ZoneRule, day: i32) -> u32 {
        let mut days = self.days(start, zone);
        // Only a rule that counts also counts what it skips.
        if matches!(self.end, End::Count(_)) {
            days.seek(day);
        }
        while days.next_until(day.saturating_sub(1)).is_some() {}
        days.given
    }

    /// The same rule for what begins on `next`, the occurrence after `before`
    /// others.
    pub(crate) fn after(&self, before: u32) -> Rule {
        let end = match self.end {
            End::Count(n) => End::Count(n.saturating_sub(before).max(1)),
            end => end,
        };
        Rule { end, ..*self }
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
    /// Of the start.
    date: Date,
    /// Which period `set` holds, and its first day.
    period: i32,
    first: i32,
    /// Days of the period still to give.
    set: [u64; 6],
    loaded: bool,
    given: u32,
    /// Days or months looked at, for the tests.
    #[cfg(test)]
    looks: u64,
    /// Months, weeks and years only counted, which is much quicker.
    #[cfg(test)]
    pub(crate) walked: u64,
}

/// After 400 years the calendar begins anew, on the same weekday.
const DAYS_OF_CYCLE: i32 = 146_097;
const WEEKS: i32 = DAYS_OF_CYCLE / 7;

/// A period beyond the calendar for every rule.
const NEVER: i32 = i32::MAX;

fn gcd(a: i32, b: i32) -> i32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// The sum over the periods from `from` to before `to`, of which each has as
/// much as the one `cycle` periods later.
fn cycle(from: i32, to: i32, cycle: i32, mut sum: impl FnMut(i32, i32) -> u32) -> u32 {
    let whole = (to - from) / cycle;
    if whole < 2 {
        return sum(from, to);
    }
    let one = sum(from, from + cycle);
    one.saturating_mul(whole as u32) + sum(from + cycle, from + cycle + (to - from) % cycle)
}

/// Months of the same length that begin on the same weekday have the same days.
fn sort_of(year: i32, month: u8) -> usize {
    let first = Date { year, month, day: 1 }.number();
    usize::from(month_len(year, month) - 28) * 7 + usize::from(weekday(first))
}

/// A walk over the months, for rules by days and weeks.
#[derive(Clone, Default)]
struct Months {
    year: i32,
    month: u8,
    first: i32,
    len: i32,
    /// The matching days by sort of month, once they are worked out. No
    /// month has a day 0, which stands for "not yet".
    masks: [u32; 28],
}

impl Months {
    fn go_to(&mut self, day: i32) {
        let d = Date::from_number(day);
        (self.year, self.month) = (d.year, d.month);
        self.first = day - i32::from(d.day) + 1;
        self.len = month_len(d.year, d.month).into();
    }

    fn next(&mut self) {
        self.first += self.len;
        self.month += 1;
        if self.month > 12 {
            (self.year, self.month) = (self.year + 1, 1);
        }
        self.len = month_len(self.year, self.month).into();
    }

    /// The days that match, as bits 1 to 31.
    fn mask(&mut self, days: &mut Days) -> u32 {
        let r = &days.rule;
        if self.year > MAX_YEAR || (r.months != 0 && r.months & 1 << self.month == 0) {
            return 0;
        }
        let sort = (self.len - 28) as usize * 7 + usize::from(weekday(self.first));
        if self.masks[sort] == 0 {
            self.masks[sort] = days.month(self.year, self.month, None) | 1;
        }
        self.masks[sort] & !1
    }
}

impl Days {
    /// 14 years of 12 months, and the first period.
    pub const MOST_LOOKS: u64 = 14 * 12 + 12;
    /// All months there are, and two rounds of weeks.
    pub const MOST_WALKED: u64 = 12 * (MAX_YEAR - MIN_YEAR + 1) as u64 + 2 * WEEKS as u64 + 2;

    /// Skip periods that end before `day`. With COUNT the occurrences in them
    /// are counted, which takes some time for a start long ago: a clone made
    /// after this can go on from there.
    ///
    /// The calendar repeats itself after 400 years, and there are only 28
    /// sorts of months and 14 of years. So whatever the rule is, no more than
    /// [`Days::MOST_LOOKS`] months are looked at, and [`Days::MOST_WALKED`]
    /// periods or months are passed over, a few instructions each.
    pub fn seek(&mut self, day: i32) {
        // Nothing happens after the last day of the calendar.
        let day = day.min(MAX_DAY + 1);
        if day <= self.start.day || self.loaded {
            return;
        }
        let (a, b) = (self.date, Date::from_number(day.min(MAX_DAY)));
        let periods = match self.rule.freq {
            Freq::Daily => day - self.start.day,
            Freq::Weekly => (day - self.start.day) / 7,
            Freq::Monthly => (b.year - a.year) * 12 + i32::from(b.month) - i32::from(a.month),
            Freq::Yearly => b.year - a.year,
        };
        let period = periods / self.rule.step();
        if period <= self.period {
            return;
        }
        if let End::Count(n) = self.rule.end
            // More than there are days: it never ends, so nothing to count.
            && i64::from(n) <= i64::from(MAX_DAY) - i64::from(self.start.day)
        {
            self.given = self.given.saturating_add(self.count(self.period, period));
            if self.given >= n {
                self.period = NEVER;
                return;
            }
        }
        self.period = period;
    }

    /// How many occurrences the periods from one to before another have.
    fn count(&mut self, from: i32, to: i32) -> u32 {
        let r = self.rule;
        let on_dates = r.months != 0 || (r.month_days | r.month_days_back) != 0;
        // The first period may begin before the start.
        let first = if from == 0 { self.size(0) } else { 0 };
        let from = from.max(1);
        if from >= to {
            return first;
        }
        let rest = match r.freq {
            // As many in each period.
            Freq::Daily if !on_dates && r.weekdays == 0 => (to - from) as u32,
            Freq::Weekly if !on_dates => ((to - from) as u32).saturating_mul(self.size(1)),
            Freq::Weekly if r.positions != [0; MAX_POS] => {
                let mut walk = Months::default();
                let mut picked = [u8::MAX; 128];
                cycle(from, to, WEEKS / gcd(WEEKS, r.step()), |a, b| {
                    (a..b).map(|p| self.picked_in_week(p, &mut walk, &mut picked)).sum()
                })
            }
            Freq::Daily | Freq::Weekly => {
                let length = if r.freq == Freq::Daily { 1 } else { 7 };
                let mut walk = Months::default();
                cycle(from, to, DAYS_OF_CYCLE / length / gcd(DAYS_OF_CYCLE / length, r.step()), |a, b| {
                    self.days_between(a, b, length, &mut walk)
                })
            }
            Freq::Monthly => {
                // By length and first weekday.
                let mut sizes = [u8::MAX; 28];
                cycle(from, to, 4800 / gcd(4800, r.step()), |a, b| {
                    let one = |p| {
                        self.walked(1);
                        let Some((year, month)) = self.month_of(p) else { return 0 };
                        if r.months != 0 && r.months & 1 << month == 0 {
                            return 0;
                        }
                        let sort = sort_of(year, month);
                        if sizes[sort] == u8::MAX {
                            sizes[sort] = self.size(p) as u8;
                        }
                        u32::from(sizes[sort])
                    };
                    (a..b).map(one).sum()
                })
            }
            Freq::Yearly => {
                // Leap or not, and first weekday.
                let mut sizes = [u16::MAX; 14];
                cycle(from, to, 400 / gcd(400, r.step()), |a, b| {
                    let one = |p| {
                        self.walked(1);
                        let Some(first) = self.first_of(p) else { return 0 };
                        let leap = crate::time::is_leap(self.date.year + p * r.step());
                        let sort = usize::from(weekday(first)) + if leap { 7 } else { 0 };
                        if sizes[sort] == u16::MAX {
                            sizes[sort] = self.size(p) as u16;
                        }
                        u32::from(sizes[sort])
                    };
                    (a..b).map(one).sum()
                })
            }
        };
        first.saturating_add(rest)
    }

    /// Occurrences of a rule by days or weeks in the periods from `a` to
    /// before `b`, none of them the first. `length` is that of a period.
    fn days_between(&mut self, a: i32, b: i32, length: i32, walk: &mut Months) -> u32 {
        let zero = self.first_of(0).unwrap_or(self.start.day);
        let day = |p: i32| {
            let n = i64::from(zero) + i64::from(p) * i64::from(self.rule.step()) * i64::from(length);
            n.min(i64::from(MAX_DAY) + 1) as i32
        };
        let (from, to, every) = (day(a), day(b), self.rule.step().saturating_mul(length));
        // The days of periods that count, from the first day of one on.
        let mut days = 0u64;
        for start in (0..40).step_by(every.min(40) as usize) {
            days |= ((1 << length) - 1) << start;
        }
        let mut count = 0;
        walk.go_to(from);
        while walk.first < to {
            self.walked(1);
            let mask = u64::from(walk.mask(self)) >> 1;
            if mask != 0 {
                let into = (walk.first - zero).rem_euclid(every);
                let on = if into < length {
                    days >> into
                } else if every - into < 32 {
                    days << (every - into)
                } else {
                    0
                };
                let before = u64::MAX << (from - walk.first).clamp(0, 63);
                let after = u64::MAX << (to - walk.first).clamp(0, 63);
                count += (mask & on & before & !after).count_ones();
            }
            walk.next();
        }
        count
    }

    /// For a rule by weeks that depends on dates and has positions. Not for
    /// the first week, and with rising weeks.
    fn picked_in_week(&mut self, period: i32, walk: &mut Months, picked: &mut [u8; 128]) -> u32 {
        let Some(first) = self.first_of(period) else { return 0 };
        self.walked(1);
        while !(walk.first..walk.first + walk.len).contains(&first) {
            self.walked(1);
            if walk.first == 0 && walk.len == 0 { walk.go_to(first) } else { walk.next() }
        }
        let at = first - walk.first;
        let mut set = u64::from(walk.mask(self)) >> (at + 1);
        if at + 7 > walk.len {
            let mut next = walk.clone();
            next.next();
            set |= u64::from(next.mask(self)) >> 1 << (walk.len - at);
            walk.masks = next.masks;
        }
        let set = (set & 0x7f) as usize;
        if picked[set] == u8::MAX {
            self.set = [set as u64, 0, 0, 0, 0, 0];
            self.pick_positions();
            picked[set] = self.set[0].count_ones() as u8;
        }
        picked[set].into()
    }

    #[cfg_attr(not(test), expect(clippy::unused_self, reason = "counts in the tests"))]
    fn walked(&mut self, _steps: u64) {
        #[cfg(test)]
        {
            self.walked += _steps;
        }
    }

    /// Occurrences in a period, not before the start.
    fn size(&mut self, period: i32) -> u32 {
        let Some(first) = self.first_of(period) else { return 0 };
        self.first = first;
        self.fill();
        let before = usize::try_from(self.start.day - first).unwrap_or(0);
        let sizes = self.set.iter().enumerate().map(|(i, w)| match before.saturating_sub(i * 64) {
            n @ 0..64 => (w >> n).count_ones(),
            _ => 0,
        });
        sizes.sum()
    }

    /// The next day not after `last`, or `None`. A rule that never matches
    /// ends here too, after looking at every period up to `last`.
    pub fn next_until(&mut self, last: i32) -> Option<i32> {
        loop {
            if !self.loaded {
                self.first = self.first_of(self.period)?;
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
                self.period = NEVER;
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

    /// First day of a period, `None` beyond the calendar.
    fn first_of(&self, period: i32) -> Option<i32> {
        let n = period.checked_mul(self.rule.step())?;
        let day = match self.rule.freq {
            Freq::Daily => self.start.day.checked_add(n)?,
            Freq::Weekly => {
                let back = i32::from((weekday(self.start.day) + 7 - self.rule.week_start) % 7);
                (self.start.day - back).checked_add(n.checked_mul(7)?)?
            }
            Freq::Monthly => {
                let (year, month) = self.month_of(period)?;
                Date::new(year, month, 1)?.number()
            }
            Freq::Yearly => Date::new(self.date.year.checked_add(n)?, 1, 1)?.number(),
        };
        (day <= MAX_DAY).then_some(day)
    }

    /// The year and month that is a period of a rule by months.
    fn month_of(&self, period: i32) -> Option<(i32, u8)> {
        let n = period.checked_mul(self.rule.step())?;
        let m = (self.date.year * 12 + i32::from(self.date.month) - 1).checked_add(n)?;
        (m / 12 <= MAX_YEAR).then_some((m / 12, (m % 12) as u8 + 1))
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
            if d.year <= MAX_YEAR && self.matches(d, day) {
                self.mark(day);
            }
        }
    }

    fn fill_month(&mut self, year: i32, month: u8, within: Option<(i32, i32)>) {
        let first = Date { year, month, day: 1 }.number();
        let mut days = self.month(year, month, within);
        while days != 0 {
            self.mark(first + days.trailing_zeros() as i32 - 1);
            days &= days - 1;
        }
    }

    /// The days of a month that match, as bits 1 to 31. `within` is the first
    /// day and length of the year if "nth weekday" counts in that.
    fn month(&mut self, year: i32, month: u8, within: Option<(i32, i32)>) -> u32 {
        #[cfg(test)]
        {
            self.looks += 1;
        }
        let r = &self.rule;
        if r.months != 0 && r.months & 1 << month == 0 {
            return 0;
        }
        let first = Date { year, month, day: 1 }.number();
        let len = i32::from(month_len(year, month));
        let all = ((1u64 << (len + 1)) - 2) as u32;
        let mut days = all;
        if r.month_days | r.month_days_back != 0 {
            // Counted from the end, bit 1 is the last day.
            let back = (u64::from(r.month_days_back.reverse_bits()) << (len + 1) >> 31) as u32;
            days = all & (r.month_days | back);
        }
        let mut nth = r.nth.iter().filter(|n| n.nth != 0).peekable();
        if r.weekdays == 0 && nth.peek().is_none() {
            return days;
        }
        const WEEKS: u64 = 1 | 1 << 7 | 1 << 14 | 1 << 21 | 1 << 28;
        // The first day from `day` on that is this weekday.
        let next = |day: i32, wd: u8| i32::from((wd + 7 - weekday(day)) % 7) + day;
        let mut week = 0;
        for wd in (0..7).filter(|wd| r.weekdays & 1 << wd != 0) {
            week |= WEEKS << (next(first, wd) - first + 1);
        }
        let (from, length) = within.unwrap_or((first, len));
        for n in nth {
            let day = if n.nth > 0 {
                next(from, n.weekday) + 7 * (i32::from(n.nth) - 1)
            } else {
                next(from + length - 7, n.weekday) + 7 * (i32::from(n.nth) + 1)
            };
            if (from..from + length).contains(&day) && (first..first + len).contains(&day) {
                week |= 1 << (day - first + 1);
            }
        }
        days & week as u32
    }

    /// For days and weeks, where there is no "nth weekday".
    fn matches(&mut self, d: Date, day: i32) -> bool {
        #[cfg(test)]
        {
            self.looks += 1;
        }
        let r = &self.rule;
        let back = month_len(d.year, d.month) + 1 - d.day;
        (r.months == 0 || r.months & 1 << d.month != 0)
            && ((r.month_days | r.month_days_back) == 0
                || r.month_days & 1 << d.day != 0
                || r.month_days_back & 1 << back != 0)
            && (r.weekdays == 0 || r.weekdays & 1 << weekday(day) != 0)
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
    use crate::time::MIN_DAY;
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

    /// The same with a number of occurrences, small, about as many as there
    /// are, and huge; from a start long ago too.
    #[test]
    fn seeking_with_a_count() {
        for (i, (line, zone, start, rule, ..)) in vectors().enumerate() {
            let back = [0, 1000, 40_000][i % 3];
            let start = Local { day: start.day - back, ..start };
            let from = start.day + back + (i as i32 * 37) % 4000;
            let last = from + 200;
            let plain = Rule { end: End::Never, ..rule };
            let all: Vec<i32> = plain.days(start, zone).until(last).collect();
            let before = all.iter().filter(|d| **d < from).count() as u32;
            for n in [1, before.max(1), before + 1, before + 3, all.len() as u32 + 1, 3_000_000, u32::MAX] {
                let mut days = Rule { end: End::Count(n), ..rule }.days(start, zone);
                days.seek(from);
                let quick: Vec<i32> = days.until(last).filter(|d| *d >= from).collect();
                let slow: Vec<i32> = all.iter().take(n as usize).copied().filter(|d| *d >= from).collect();
                assert_eq!(quick, slow, "{line} {n}");
            }
        }
    }

    /// Each look at one month began to count in the year 1600.
    #[test]
    fn a_huge_count_is_quick() {
        let start = Local { day: MIN_DAY, secs: 0 };
        let mut looks = 0;
        for rule in [
            "DAILY",
            "DAILY;BYMONTH=1,3,5,7,8,10,12",
            "DAILY;INTERVAL=3;BYDAY=MO,WE,FR",
            "WEEKLY;BYDAY=MO,TU",
            "MONTHLY;BYDAY=2TU,-1FR",
            "YEARLY;BYDAY=20MO",
            "WEEKLY;BYDAY=MO,TU,WE;BYSETPOS=2",
        ] {
            for count in [150_000, 1_000_000, u32::MAX] {
                let r = Rule::parse(&format!("FREQ={rule};COUNT={count}")).unwrap();
                let mut days = r.days(start, ZoneRule::UTC);
                days.seek(20_800);
                while days.next_until(20_864).is_some_and(|d| d < 20_800) {}
                looks += days.looks;
            }
        }
        assert!(looks < 21 * 25_000, "{looks}");
    }

    /// Any rule that the readers let through, as text or as bytes.
    fn any_rule(x: &mut crate::testing::Random) -> Rule {
        loop {
            if x.below(4) == 0 {
                let b: Vec<u8> = (0..x.below(24)).map(|_| x.next() as u8).collect();
                if let Some(r) = Rule::decode(&b) {
                    return r;
                }
                continue;
            }
            let mut pick = |all: &[&str]| all[x.below(all.len())].to_owned();
            let text = "FREQ=".to_owned()
                + &pick(&["DAILY", "WEEKLY", "MONTHLY", "YEARLY"])
                + &pick(&["", "", ";INTERVAL=2", ";INTERVAL=3", ";INTERVAL=7", ";INTERVAL=30", ";INTERVAL=32"])
                + &pick(&["", "", "", ";WKST=SU", ";WKST=TH", ";INTERVAL=365", ";INTERVAL=65535"])
                + &pick(&["", "", ";BYMONTH=2", ";BYMONTH=1,3,5,7,8,10,12", ";BYMONTH=6,12"])
                + &pick(&["", "", ";BYMONTHDAY=29", ";BYMONTHDAY=1,15,-1", ";BYMONTHDAY=30,31,-31", ";BYMONTHDAY=13"])
                + &pick(&["", "", ";BYDAY=MO", ";BYDAY=FR", ";BYDAY=TU,TH,SU", ";BYDAY=1MO,-1FR", ";BYDAY=20MO,-53SU"])
                + &pick(&[
                    "",
                    "",
                    ";BYSETPOS=1",
                    ";BYSETPOS=-1",
                    ";BYSETPOS=2",
                    ";BYSETPOS=-2,1",
                    ";BYSETPOS=366,-366",
                ]);
            return Rule::parse(&text).unwrap();
        }
    }

    /// A day has one place in itself: the first, which is the last too.
    #[test]
    fn places_within_a_day() {
        let start = Local { day: 20_000, secs: 0 };
        let days = |rule: &str| -> Vec<i32> {
            let r = Rule::parse(&format!("FREQ=DAILY;INTERVAL=2;COUNT=3{rule}")).unwrap();
            r.days(start, ZoneRule::UTC).until(20_100).collect()
        };
        for always in ["", ";BYSETPOS=1", ";BYSETPOS=-1", ";BYSETPOS=5,-1"] {
            assert_eq!(days(always), [20_000, 20_002, 20_004], "{always}");
        }
        for never in [";BYSETPOS=2", ";BYSETPOS=-2,366"] {
            assert!(days(never).is_empty(), "{never}");
        }
    }

    /// The owner opens the calendar with an event that somebody has sent.
    #[test]
    fn every_rule_has_a_bound() {
        let mut x = crate::testing::Random(4);
        let mut most = [0; 3];
        for i in 0..30_000 {
            let start = Local { day: [MIN_DAY, MIN_DAY + x.below(3_000_000) as i32][i % 2], secs: 0 };
            let to = [20_811, MAX_DAY - 50, MAX_DAY, MIN_DAY + x.below(3_068_000) as i32][x.below(4)];
            let n = [1, 1000, 150_000, 2_700_000, u32::MAX][x.below(5)];
            let r = Rule { end: End::Count(n), ..any_rule(&mut x) };
            let mut days = r.days(start, ZoneRule::UTC);
            days.seek(to);
            let counted = days.looks;
            assert!(counted <= Days::MOST_LOOKS && days.walked <= Days::MOST_WALKED, "{r} {counted} {}", days.walked);
            most = [most[0].max(counted), most[1].max(days.walked), most[2]];
            // Six weeks of a calendar.
            while days.next_until(to.saturating_add(42)).is_some() {}
            most[2] = most[2].max(days.looks - counted);
        }
        assert!(most[2] <= 64, "{most:?}");
    }

    /// Any rule with its occurrences counted at once, in two parts, and one
    /// by one.
    #[test]
    fn counting_any_rule() {
        let mut x = crate::testing::Random(9);
        for i in 0..600 {
            let start = Local { day: MIN_DAY + x.below([400_000, 2_900_000][i % 2]) as i32, secs: 0 };
            let from = start.day + x.below([3000, 400_000, 1_500_000][i % 3]) as i32;
            let last = from.saturating_add(100);
            let plain = Rule { end: End::Never, ..any_rule(&mut x) };
            let all: Vec<i32> = plain.days(start, ZoneRule::UTC).until(last).collect();
            let before = all.iter().filter(|d| **d < from).count() as u32;
            for n in [before.saturating_sub(1).max(1), before.max(1), before + 1, before + 2, 3_100_000] {
                let r = Rule { end: End::Count(n), ..plain };
                let want: Vec<i32> = all.iter().take(n as usize).copied().filter(|d| *d >= from).collect();
                let mut once = r.days(start, ZoneRule::UTC);
                let mut parts = once.clone();
                once.seek(from);
                parts.seek(start.day + x.below((from - start.day) as usize + 1) as i32);
                parts.seek(from);
                for days in [once, parts] {
                    let got: Vec<i32> = days.until(last).filter(|d| *d >= from).collect();
                    assert_eq!(got, want, "{r} {start:?} {from} {n}");
                }
            }
        }
    }

    /// Prints times: `--release -- --ignored --nocapture`.
    #[test]
    #[ignore = "prints times"]
    fn slow_rules() {
        for rule in [
            "DAILY;BYSETPOS=1",
            "DAILY;BYMONTH=1,3;BYDAY=MO,TU;INTERVAL=11",
            "WEEKLY;BYDAY=MO,TU,WE;BYSETPOS=2;BYMONTH=1,3,5",
            "MONTHLY;BYDAY=2TU,-1FR;BYSETPOS=1",
            "YEARLY;BYDAY=20MO",
        ] {
            for to in [20_811, MAX_DAY - 50] {
                let r = Rule::parse(&format!("FREQ={rule};COUNT=2700000")).unwrap();
                let time = |_| {
                    let begun = std::time::Instant::now();
                    let mut days = r.days(Local { day: MIN_DAY, secs: 0 }, ZoneRule::UTC);
                    days.seek(to);
                    core::hint::black_box(days);
                    begun.elapsed()
                };
                println!("{rule} to {to}: {:?}", (0..200).map(time).min().unwrap());
            }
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

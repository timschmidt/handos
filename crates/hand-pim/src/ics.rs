//! iCalendar (RFC 5545): events and tasks, in and out.
//!
//! Reading takes the file in pieces of any size and holds one entry at a
//! time. It forgives what real programs do: missing time zone definitions,
//! Windows zone names, Latin-1, odd line ends. Writing follows the standard.

use crate::lines::{Collector, Folder, Line, Problems, Texts, Uid, UtcStamp, duration, lines, utc_stamp};
use crate::record::{Event, Exception, Exceptions, MAX_LEAD, Task};
use crate::rule::{End, Freq, Rule};
use crate::store::Meta;
use crate::time::{DAY, Date, Local, Stamp, month_len, parse_stamp};
use crate::zone::{Change, Summer, Zone, ZoneRule};
use core::fmt::{self, Write};

/// Most exceptions read for one event.
const MAX_EXCEPTIONS: usize = 366;
/// Most time zones a file can define that we do not know by name.
const MAX_ZONES: usize = 8;
const ALL_DAY: Option<u32> = None;

/// An entry of a calendar file. Texts point into the reader's buffers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item<'a> {
    Event(ReadEvent<'a>),
    Task(ReadTask<'a>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReadEvent<'a> {
    pub event: Event<'a>,
    pub category: &'a str,
    pub private: bool,
    /// The file says in so many words that it is not private. If it says
    /// nothing, that may be another program that has dropped the line.
    pub public: bool,
    pub cancelled: bool,
    /// This entry stands for one occurrence of the event with the same UID.
    pub replaces: Option<Replaces>,
    /// When it was last changed, in seconds since 1970, if the file says.
    pub modified: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Replaces {
    /// The day of that occurrence as written, and the moment if a time was given.
    pub day: i32,
    pub moment: Option<i64>,
}

impl Replaces {
    /// The day in the zone of the repeating event itself.
    pub fn day_of(&self, series: &Event, here: &ZoneRule) -> i32 {
        match self.moment {
            Some(t) if !series.all_day => series.zone.rule(here).to_local(t).day,
            _ => self.day,
        }
    }
}

/// Also what the table reader in [`crate::csv`] gives.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ReadTask<'a> {
    pub task: Task<'a>,
    pub category: &'a str,
    pub private: bool,
    /// The file says in so many words that it is not private. If it says
    /// nothing, that may be another program that has dropped the line.
    pub public: bool,
    /// When it was last changed, in seconds since 1970, if the file says.
    pub modified: Option<u32>,
}

/// Call [`Reader::push`] with the file's bytes and [`Reader::item`] after
/// each call; [`Reader::end`] after the last byte, then `item` once more.
pub struct Reader<'b> {
    lines: Collector<'b>,
    /// Texts of the present entry.
    texts: &'b mut [u8],
    zones: [(u64, ZoneRule); MAX_ZONES],
    zone_count: usize,
    here: ZoneRule,
    pub problems: Problems,
}

const WANTED: [&str; 3] = ["VEVENT", "VTODO", "VTIMEZONE"];

fn name_hash(name: &str) -> u64 {
    name.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

impl<'b> Reader<'b> {
    /// Two buffers of the same size; 40 KB each take the longest record. `here`
    /// is the owner's zone.
    pub fn new(lines: &'b mut [u8], texts: &'b mut [u8], here: ZoneRule) -> Self {
        Reader {
            lines: Collector::new(lines, &WANTED),
            texts,
            zones: [(0, ZoneRule::UTC); MAX_ZONES],
            zone_count: 0,
            here,
            problems: Problems::default(),
        }
    }

    /// The same reader with other buffers, in which lies what was in the last
    /// ones. So somebody who reads with pauses can give the memory away and
    /// keep the reader, with `&mut []`.
    pub fn with<'c>(self, lines: &'c mut [u8], texts: &'c mut [u8]) -> Reader<'c> {
        let Self { lines: old, zones, zone_count, here, problems, .. } = self;
        Reader { lines: old.with(lines), texts, zones, zone_count, here, problems }
    }

    /// Returns how many bytes were taken. Fewer than given: an item is ready.
    pub fn push(&mut self, input: &[u8]) -> usize {
        self.lines.push(input)
    }

    pub fn end(&mut self) {
        self.lines.end();
    }

    pub fn item(&mut self) -> Option<Item<'_>> {
        let mut changed = self.lines.cut;
        let (which, text) = self.lines.take()?;
        let text = core::str::from_utf8(text).unwrap_or("");
        if which == 2 {
            if let Some((name, rule)) = read_zone(text)
                && Zone::by_name(name).is_none()
                && self.zone_count < MAX_ZONES
            {
                self.zones[self.zone_count] = (name_hash(name), rule);
                self.zone_count += 1;
            }
            return None;
        }
        let zones = Zones { own: &self.zones[..self.zone_count], here: self.here };
        let item = if which == 0 {
            read_event(text, self.texts, &zones, &mut changed).map(Item::Event)
        } else {
            read_task(text, self.texts, &zones, &mut changed).map(Item::Task)
        };
        self.problems.changed += u32::from(changed && item.is_some());
        self.problems.skipped += u32::from(item.is_none());
        item
    }
}

struct Zones<'z> {
    own: &'z [(u64, ZoneRule)],
    here: ZoneRule,
}

/// A time as a line gives it.
#[derive(Clone, Copy)]
struct When {
    day: i32,
    /// `None` for a date without a time.
    secs: Option<u32>,
    zone: Zone,
}

impl When {
    fn local(&self) -> Local {
        Local { day: self.day, secs: self.secs.unwrap_or(0) }
    }

    fn utc(&self, here: &ZoneRule) -> i64 {
        self.zone.rule(here).to_utc(self.local())
    }
}

impl Zones<'_> {
    fn when(&self, l: &Line, value: &str, changed: &mut bool) -> Option<When> {
        let (s, utc) = parse_stamp(value)?;
        let zone = match l.param("TZID") {
            _ if utc => Zone::Utc,
            _ if s.secs == ALL_DAY => Zone::Floating,
            None => Zone::Floating,
            Some(name) => {
                let own = || self.own.iter().find(|z| z.0 == name_hash(name)).map(|z| Zone::Rule(z.1));
                Zone::by_name(name).or_else(own).unwrap_or_else(|| {
                    *changed = true;
                    Zone::Floating
                })
            }
        };
        Some(When { day: s.day, secs: s.secs, zone })
    }
}

fn read_event<'a>(text: &str, texts: &'a mut [u8], zones: &Zones, changed: &mut bool) -> Option<ReadEvent<'a>> {
    let mut texts = Texts::new(texts);
    let mut e = Event::default();
    // The start decides how the other lines are read.
    let mut start = None;
    let mut inner = 0;
    for l in lines(text) {
        inner += nesting(&l);
        if inner == 0 && l.is("DTSTART") {
            start = zones.when(&l, l.value, changed);
        }
    }
    let start = start?;
    let here = &zones.here;
    e.start = start.local();
    e.all_day = start.secs == ALL_DAY;
    e.zone = start.zone;
    let mut r = ReadEvent {
        event: e,
        category: "",
        private: false,
        public: false,
        cancelled: false,
        replaces: None,
        modified: None,
    };
    let mut length = None;
    let mut inner = 0;
    for l in lines(text) {
        inner += nesting(&l);
        if inner > 0 {
            continue;
        }
        if l.is("SUMMARY") {
            e.title = texts.plain(l.value);
        } else if l.is("LOCATION") {
            e.place = texts.plain(l.value);
        } else if l.is("DESCRIPTION") {
            e.notes = texts.plain(l.value);
        } else if l.is("UID") {
            e.uid = texts.plain(l.value);
        } else if l.is("CATEGORIES") {
            let first = crate::lines::parts(l.value, ',').next().unwrap_or("");
            r.category = texts.plain(first.trim());
        } else if l.is("CLASS") {
            // Of two lines, the one that keeps it closed counts.
            r.private |= !l.value.trim().eq_ignore_ascii_case("PUBLIC");
            r.public = !r.private;
        } else if l.is("STATUS") {
            r.cancelled = l.value.trim().eq_ignore_ascii_case("CANCELLED");
        } else if l.is("TRANSP") {
            e.free = l.value.trim().eq_ignore_ascii_case("TRANSPARENT");
        } else if l.is("DTEND") {
            if let Some(end) = zones.when(&l, l.value, changed) {
                length = Some(if e.all_day {
                    i64::from(end.day - start.day) * DAY
                } else {
                    end.utc(here) - start.utc(here)
                });
            }
        } else if l.is("DURATION") {
            length = duration(l.value);
        } else if l.is("RRULE") {
            e.rule = Rule::parse(l.value).map(|r| local_until(r, l.value, &e));
            if e.rule.is_none() {
                e.other_rule = texts.plain(l.value);
                *changed = true;
            }
        } else if l.is("LAST-MODIFIED") {
            // DTSTAMP is no help: some programs put the time of the export there.
            r.modified = utc_stamp(l.value.trim());
        } else if l.is("RECURRENCE-ID") {
            r.replaces =
                zones.when(&l, l.value, changed).map(|w| Replaces { day: w.day, moment: w.secs.map(|_| w.utc(here)) });
        }
    }
    let least = if e.all_day { DAY } else { 0 };
    e.length = u32::try_from(length.unwrap_or(least).max(least)).unwrap_or(least as u32);
    for (trigger, from_end) in triggers(text) {
        let minutes = match trigger {
            Trigger::Before(s) => (s - if from_end { i64::from(e.length) } else { 0 }) / 60,
            Trigger::At(t) => (start.utc(here) - t) / 60,
        };
        let minutes = minutes.clamp(-i64::from(MAX_LEAD) - 1, i64::from(MAX_LEAD) + 1) as i32;
        *changed |= !e.alarms.as_slice().contains(&minutes) && !e.alarms.add(minutes);
    }
    *changed |= texts.cut;
    let (left, right) = texts.halves();
    e.except = read_days("EXDATE", text, &e, zones, left, changed);
    e.extra = read_days("RDATE", text, &e, zones, right, changed);
    r.event = e;
    Some(r)
}

/// The days that all lines of one name list, as the event's own zone has them.
fn read_days<'a>(
    name: &str,
    text: &str,
    e: &Event,
    zones: &Zones,
    buf: &'a mut [u8],
    changed: &mut bool,
) -> Exceptions<'a> {
    let here = &zones.here;
    let mut days = [Exception { day: 0, changed: false }; MAX_EXCEPTIONS];
    let mut count = 0;
    let mut inner = 0;
    for l in lines(text) {
        inner += nesting(&l);
        if inner > 0 || !l.is(name) {
            continue;
        }
        for v in l.value.split(',') {
            // A period is a start and an end or a length.
            let Some(w) = zones.when(&l, v.split('/').next().unwrap_or(v), changed) else { continue };
            let at = match w.secs {
                Some(_) if !e.all_day && w.zone != e.zone => e.zone.rule(here).to_local(w.utc(here)),
                _ => w.local(),
            };
            // An extra day is kept without a time of its own.
            if name == "RDATE" && w.secs.is_some() && at.secs != e.start.secs {
                *changed = true;
                continue;
            }
            match days.get_mut(count) {
                Some(d) => {
                    d.day = at.day;
                    count += 1;
                }
                None => *changed = true,
            }
        }
    }
    days[..count].sort_unstable();
    let (list, fits) = Exceptions::from_days(&days[..count], buf);
    *changed |= !fits;
    list
}

/// UNTIL without a zone counts on the event's own clock. [`Rule`] keeps only
/// the day, so a time before the event's start means the day before.
fn local_until(mut r: Rule, text: &str, e: &Event) -> Rule {
    let until = text.split(';').find_map(|p| p.trim().strip_prefix("UNTIL=")).and_then(parse_stamp);
    if let (End::Day(d), Some((Stamp { secs: Some(s), .. }, _))) = (&mut r.end, until) {
        *d -= i32::from(!e.all_day && s < e.start.secs);
    }
    r
}

/// +1 where an inner component begins, -1 behind its end.
fn nesting(l: &Line) -> i32 {
    i32::from(l.is("BEGIN")) - i32::from(l.is("END"))
}

enum Trigger {
    /// Seconds before the start or end; negative after it.
    Before(i64),
    At(i64),
}

/// The alarms of an entry, and whether they count from its end.
fn triggers(text: &str) -> impl Iterator<Item = (Trigger, bool)> {
    lines(text).filter(|l| l.is("TRIGGER")).filter_map(|l| {
        let from_end = l.param("RELATED").is_some_and(|r| r.eq_ignore_ascii_case("END"));
        if let Some(s) = duration(l.value) {
            return Some((Trigger::Before(-s), from_end));
        }
        utc_stamp(l.value).map(|t| (Trigger::At(i64::from(t)), false))
    })
}

fn read_task<'a>(text: &str, texts: &'a mut [u8], zones: &Zones, changed: &mut bool) -> Option<ReadTask<'a>> {
    let mut texts = Texts::new(texts);
    let mut t = Task::default();
    let mut r = ReadTask::default();
    let (mut due, mut start) = (None, None);
    let (mut done, mut stamp) = (false, None);
    let mut inner = 0;
    for l in lines(text) {
        inner += nesting(&l);
        if inner > 0 {
            continue;
        }
        let value = l.value.trim();
        if l.is("SUMMARY") {
            t.title = texts.plain(l.value);
        } else if l.is("DESCRIPTION") {
            t.notes = texts.plain(l.value);
        } else if l.is("UID") {
            t.uid = texts.plain(l.value);
        } else if l.is("CATEGORIES") {
            r.category = texts.plain(crate::lines::parts(l.value, ',').next().unwrap_or("").trim());
        } else if l.is("CLASS") {
            r.private |= !value.eq_ignore_ascii_case("PUBLIC");
            r.public = !r.private;
        } else if l.is("LAST-MODIFIED") {
            r.modified = utc_stamp(value);
        } else if l.is("PRIORITY") {
            t.priority = match value.parse::<u8>().unwrap_or(0) {
                0 => 0,
                1..=4 => 1,
                5 => 2,
                _ => 3,
            };
        } else if l.is("STATUS") {
            done |= value.eq_ignore_ascii_case("COMPLETED");
        } else if l.is("PERCENT-COMPLETE") {
            done |= value == "100";
        } else if l.is("COMPLETED") {
            (done, stamp) = (true, utc_stamp(value));
        } else if l.is("DUE") {
            due = zones.when(&l, l.value, changed);
        } else if l.is("DTSTART") {
            start = zones.when(&l, l.value, changed);
        } else if l.is("RRULE") {
            t.rule = Rule::parse(l.value);
            *changed |= t.rule.is_none();
        }
    }
    // On the owner's calendar, which is where a task is due.
    let here = &zones.here;
    let local = |w: When| if w.secs.is_some() { here.to_local(w.utc(here)) } else { w.local() };
    t.due = due.map(|w| local(w).day);
    if done {
        t.done = Some(stamp.unwrap_or(0));
    }
    let first = triggers(text).find_map(|(trigger, _)| match trigger {
        Trigger::At(t) => Some(t),
        Trigger::Before(s) => due.or(start).map(|w| w.utc(here) - s),
    });
    t.remind = first.map(|t| here.to_local(t));
    if t.title.is_empty() && t.notes.is_empty() {
        return None;
    }
    *changed |= texts.cut;
    r.task = t;
    Some(r)
}

/// The rule in force at the end of a time zone definition.
fn read_zone(text: &str) -> Option<(&str, ZoneRule)> {
    let mut name = None;
    // The latest standard and summer block: when it began, offset, change.
    let mut best: [Option<(Stamp, i16, Option<Change>)>; 2] = [None; 2];
    let mut part = None;
    let (mut start, mut offset, mut rule) = (None, None, None);
    for l in lines(text) {
        if l.is("TZID") {
            name = Some(l.value.trim());
        } else if l.is("BEGIN") {
            part = Some(usize::from(l.value.trim().eq_ignore_ascii_case("DAYLIGHT")));
            (start, offset, rule) = (None, None, None);
        } else if l.is("DTSTART") {
            start = parse_stamp(l.value).map(|s| s.0);
        } else if l.is("TZOFFSETTO") {
            offset = parse_offset(l.value);
        } else if l.is("RRULE") {
            rule = Rule::parse(l.value);
        } else if l.is("END") {
            let (Some(p), Some(s), Some(o)) = (part.take(), start, offset) else { continue };
            if best[p].is_none_or(|b| b.0.day <= s.day) {
                best[p] = Some((s, o, rule.and_then(|r| yearly_change(&r, &s))));
            }
        }
    }
    let name = name?;
    let rule = match best {
        [Some((_, standard, Some(end))), Some((_, summer, Some(start)))] => {
            ZoneRule { standard, summer: Some(Summer { offset: summer, start, end }) }
        }
        [Some((_, standard, _)), _] => ZoneRule::fixed(standard),
        [None, Some((_, summer, _))] => ZoneRule::fixed(summer),
        _ => return None,
    };
    rule.valid().then_some((name, rule))
}

fn yearly_change(r: &Rule, start: &Stamp) -> Option<Change> {
    let past = match r.end {
        End::Never => false,
        End::Day(d) => d < 20_454,
        End::Moment(t) => t < 20_454 * DAY,
        End::Count(_) => true,
    };
    if r.freq != Freq::Yearly || past {
        return None;
    }
    let month = if r.months == 0 { Date::from_number(start.day).month } else { r.months.trailing_zeros() as u8 };
    let minute = (start.secs? / 60) as i16;
    let nth = r.nth[0];
    if nth.nth != 0 {
        let week = if nth.nth < 0 { 5 } else { nth.nth as u8 };
        return Some(Change { month, week, weekday: nth.weekday, minute });
    }
    // "The Sunday from the 8th to the 14th", another way to say the second.
    if r.weekdays.count_ones() == 1 && r.month_days != 0 {
        let first = r.month_days.trailing_zeros() as u8;
        let week = if first + 6 >= month_len(2026, month) { 5 } else { first.div_ceil(7) };
        return Some(Change { month, week, weekday: r.weekdays.trailing_zeros() as u8, minute });
    }
    None
}

/// `+0130`, in minutes.
fn parse_offset(text: &str) -> Option<i16> {
    let t = text.trim();
    let (sign, digits) = match t.as_bytes().first()? {
        b'-' => (-1, t.get(1..)?),
        b'+' => (1, t.get(1..)?),
        _ => (1, t),
    };
    let n: i16 = digits.get(..4)?.parse().ok().filter(|n| *n >= 0)?;
    Some(sign * (n / 100 * 60 + n % 100))
}

/// Writes one calendar file, entry by entry, to anything that takes text.
pub struct IcsWriter {
    /// Zones already defined in this file, by number.
    zones: [u64; 16],
    here: ZoneRule,
}

impl IcsWriter {
    pub fn begin<W: Write>(out: &mut W, here: ZoneRule) -> Result<Self, fmt::Error> {
        let mut f = Folder::new(out);
        f.line(format_args!("BEGIN:VCALENDAR"))?;
        f.line(format_args!("VERSION:2.0"))?;
        f.line(format_args!("PRODID:-//HandOS//Organiser//EN"))?;
        Ok(IcsWriter { zones: [0; 16], here })
    }

    pub fn end<W: Write>(self, out: &mut W) -> fmt::Result {
        Folder::new(out).line(format_args!("END:VCALENDAR"))
    }

    /// `series` is the repeating event this one is a changed occurrence of;
    /// without it such an event is written as one of its own.
    pub fn event<W: Write>(
        &mut self,
        out: &mut W,
        meta: &Meta,
        event: &Event,
        category: &str,
        series: Option<(&Event, u32)>,
    ) -> fmt::Result {
        self.define_zone(out, &event.zone, event.all_day)?;
        if let Some((s, _)) = series {
            self.define_zone(out, &s.zone, s.all_day)?;
        }
        let mut f = Folder::new(out);
        f.line(format_args!("BEGIN:VEVENT"))?;
        let origin = event.origin.zip(series);
        match origin {
            Some((_, (s, id))) => f.line(format_args!("UID:{}", Uid(s.uid, id)))?,
            None => f.line(format_args!("UID:{}", Uid(event.uid, meta.id)))?,
        }
        f.line(format_args!("DTSTAMP:{}", UtcStamp(meta.modified.into())))?;
        f.line(format_args!("LAST-MODIFIED:{}", UtcStamp(meta.modified.into())))?;
        if let Some((o, (s, _))) = origin {
            f.line(format_args!("RECURRENCE-ID{}", At(s, o.day, s.start.secs)))?;
        }
        f.line(format_args!("DTSTART{}", At(event, event.start.day, event.start.secs)))?;
        if event.all_day {
            let end = event.start.day.saturating_add((i64::from(event.length) / DAY) as i32);
            f.line(format_args!("DTEND{}", At(event, end, 0)))?;
        } else {
            f.line(format_args!("DURATION:PT{}S", event.length))?;
        }
        match &event.rule {
            Some(r) => f.line(format_args!("RRULE:{}", UntilUtc(r, event, &self.here)))?,
            None if !event.other_rule.is_empty() => f.line(format_args!("RRULE:{}", OneLine(event.other_rule)))?,
            None => {}
        }
        for e in event.except.iter().filter(|e| !e.changed) {
            f.line(format_args!("EXDATE{}", At(event, e.day, event.start.secs)))?;
        }
        for e in event.extra.iter() {
            f.line(format_args!("RDATE{}", At(event, e.day, event.start.secs)))?;
        }
        f.text("SUMMARY", event.title)?;
        f.text("LOCATION", event.place)?;
        f.text("DESCRIPTION", event.notes)?;
        f.text("CATEGORIES", category)?;
        if meta.private {
            f.line(format_args!("CLASS:PRIVATE"))?;
        }
        if event.free {
            f.line(format_args!("TRANSP:TRANSPARENT"))?;
        }
        for m in event.alarms.as_slice() {
            f.line(format_args!("BEGIN:VALARM"))?;
            f.line(format_args!("ACTION:DISPLAY"))?;
            f.text("DESCRIPTION", if event.title.is_empty() { "Alarm" } else { event.title })?;
            let sign = if *m > 0 { "-" } else { "" };
            f.line(format_args!("TRIGGER:{sign}PT{}M", m.unsigned_abs()))?;
            f.line(format_args!("END:VALARM"))?;
        }
        f.line(format_args!("END:VEVENT"))
    }

    pub fn task<W: Write>(&mut self, out: &mut W, meta: &Meta, task: &Task, category: &str) -> fmt::Result {
        let mut f = Folder::new(out);
        f.line(format_args!("BEGIN:VTODO"))?;
        f.line(format_args!("UID:{}", Uid(task.uid, meta.id)))?;
        f.line(format_args!("DTSTAMP:{}", UtcStamp(meta.modified.into())))?;
        f.line(format_args!("LAST-MODIFIED:{}", UtcStamp(meta.modified.into())))?;
        if let Some(d) = task.due {
            if task.rule.is_some() {
                // A rule needs a start to count from.
                f.line(format_args!("DTSTART;VALUE=DATE:{}", Stamp { day: d, secs: None }))?;
            }
            f.line(format_args!("DUE;VALUE=DATE:{}", Stamp { day: d, secs: None }))?;
        }
        if let Some(r) = &task.rule {
            f.line(format_args!("RRULE:{r}"))?;
        }
        f.text("SUMMARY", task.title)?;
        f.text("DESCRIPTION", task.notes)?;
        f.text("CATEGORIES", category)?;
        if meta.private {
            f.line(format_args!("CLASS:PRIVATE"))?;
        }
        if task.priority != 0 {
            f.line(format_args!("PRIORITY:{}", [1, 5, 9][usize::from(task.priority.clamp(1, 3)) - 1]))?;
        }
        if let Some(t) = task.done {
            f.line(format_args!("STATUS:COMPLETED"))?;
            if t != 0 {
                f.line(format_args!("COMPLETED:{}", UtcStamp(t.into())))?;
            }
        }
        if let Some(r) = task.remind {
            f.line(format_args!("BEGIN:VALARM"))?;
            f.line(format_args!("ACTION:DISPLAY"))?;
            f.text("DESCRIPTION", if task.title.is_empty() { "Alarm" } else { task.title })?;
            f.line(format_args!("TRIGGER;VALUE=DATE-TIME:{}", UtcStamp(self.here.to_utc(r))))?;
            f.line(format_args!("END:VALARM"))?;
        }
        f.line(format_args!("END:VTODO"))
    }

    fn define_zone<W: Write>(&mut self, out: &mut W, zone: &Zone, all_day: bool) -> fmt::Result {
        let known = match zone {
            _ if all_day => return Ok(()),
            Zone::Floating | Zone::Utc => return Ok(()),
            Zone::Named(n) => {
                let (word, bit) = (usize::from(n / 64) % 16, 1 << (n % 64));
                let known = self.zones[word] & bit != 0;
                self.zones[word] |= bit;
                known
            }
            // Written again for each event: allowed, and rare.
            Zone::Rule(_) => false,
        };
        if known {
            return Ok(());
        }
        let rule = zone.rule(&self.here);
        let mut f = Folder::new(out);
        f.line(format_args!("BEGIN:VTIMEZONE"))?;
        f.line(format_args!("TZID:{}", ZoneName(zone)))?;
        let mut block = |name: &str, from: i16, to: i16, change: Option<&Change>| {
            f.line(format_args!("BEGIN:{name}"))?;
            match change {
                None => f.line(format_args!("DTSTART:19700101T000000"))?,
                Some(c) => {
                    let (rule, minute) = change_rule(c);
                    let first = rule.days(Local::default(), ZoneRule::UTC).until(800).next().unwrap_or(0);
                    let at = Stamp { day: first, secs: Some(u32::from(minute) * 60) };
                    f.line(format_args!("DTSTART:{at}"))?;
                    f.line(format_args!("RRULE:{rule}"))?;
                }
            }
            f.line(format_args!("TZOFFSETFROM:{}", Offset(from)))?;
            f.line(format_args!("TZOFFSETTO:{}", Offset(to)))?;
            f.line(format_args!("END:{name}"))
        };
        match &rule.summer {
            None => block("STANDARD", rule.standard, rule.standard, None)?,
            Some(s) => {
                block("STANDARD", s.offset, rule.standard, Some(&s.end))?;
                block("DAYLIGHT", rule.standard, s.offset, Some(&s.start))?;
            }
        }
        f.line(format_args!("END:VTIMEZONE"))
    }
}

/// A change as a yearly rule and the minute of that day. Changes "before
/// midnight" or "at 24:00" move to the neighbouring day; where a rule cannot
/// say that (the day after the last Thursday), one minute is lost.
fn change_rule(c: &Change) -> (Rule, u16) {
    let mut r = Rule { months: 1 << c.month, ..Rule::every(Freq::Yearly) };
    let shift = c.minute.div_euclid(1440);
    let minute = c.minute.rem_euclid(1440) as u16;
    let nth = if c.week == 5 { -1 } else { c.week as i8 };
    let len = i16::from(month_len(2026, c.month));
    let first = if c.week == 5 { len - 6 } else { i16::from(c.week) * 7 - 6 } + shift;
    if shift == 0 || first < 1 || first + 6 > len {
        r.nth[0] = crate::rule::Nth { nth, weekday: c.weekday };
        return (r, if shift == 0 { minute } else { 1439 });
    }
    r.weekdays = 1 << (i16::from(c.weekday) + shift).rem_euclid(7);
    r.month_days = (first..first + 7).fold(0, |b, d| b | 1 << d);
    (r, minute)
}

struct Offset(i16);

impl fmt::Display for Offset {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let (sign, m) = (if self.0 < 0 { '-' } else { '+' }, self.0.unsigned_abs());
        write!(f, "{sign}{:02}{:02}", m / 60, m % 60)
    }
}

struct ZoneName<'a>(&'a Zone);

impl fmt::Display for ZoneName<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Zone::Rule(r) = self.0 else { return f.write_str(self.0.name().unwrap_or("Local")) };
        // Any name will do as long as each rule has its own.
        write!(f, "HandOS{}", Offset(r.standard))?;
        if let Some(s) = &r.summer {
            write!(f, "{}", Offset(s.offset))?;
            for c in [&s.start, &s.end] {
                write!(f, "/{}.{}.{}.{}", c.month, c.week, c.weekday, c.minute)?;
            }
        }
        Ok(())
    }
}

/// The parameters and value of a time in an event's zone.
struct At<'a>(&'a Event<'a>, i32, u32);

impl fmt::Display for At<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let At(e, day, secs) = *self;
        if e.all_day {
            return write!(f, ";VALUE=DATE:{}", Stamp { day, secs: None });
        }
        let at = Stamp { day, secs: Some(secs) };
        match e.zone {
            Zone::Floating => write!(f, ":{at}"),
            Zone::Utc => write!(f, ":{at}Z"),
            z => write!(f, ";TZID={}:{at}", ZoneName(&z)),
        }
    }
}

/// UNTIL must have the same form as the start: UTC for a time with a zone,
/// a date for all-day events, local time for floating ones.
struct UntilUtc<'a>(&'a Rule, &'a Event<'a>, &'a ZoneRule);

impl fmt::Display for UntilUtc<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let UntilUtc(rule, e, here) = *self;
        let mut r = *rule;
        let zone = e.zone.rule(here);
        if e.all_day {
            if let End::Moment(t) = r.end {
                r.end = End::Day(zone.to_local(t).day);
            }
        } else if e.zone == Zone::Floating {
            let last = match r.end {
                End::Day(day) => Local { day, secs: DAY as u32 - 1 },
                End::Moment(t) => zone.to_local(t),
                _ => return write!(f, "{r}"),
            };
            r.end = End::Never;
            return write!(f, "{r};UNTIL={}", Stamp { day: last.day, secs: Some(last.secs) });
        } else if let End::Day(day) = r.end {
            // The end of that day.
            r.end = End::Moment(zone.to_utc(Local { day, secs: DAY as u32 - 1 }));
        }
        write!(f, "{r}")
    }
}

/// A stored rule we could not read goes out as it came, but on one line.
struct OneLine<'a>(&'a str);

impl fmt::Display for OneLine<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.0.chars().filter(|c| !c.is_control()).try_for_each(|c| f.write_char(c))
    }
}

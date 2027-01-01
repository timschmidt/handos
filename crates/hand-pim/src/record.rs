//! What the organiser's records contain, and their stored form.
//!
//! Stored contents start with [`VERSION`], then fields (see [`crate::wire`]).
//! The tag says what a field is to code that knows nothing else about the
//! record: below 0x40 data, 0x40 to 0x7f names and titles, from 0x80 other
//! text. Find uses that. Fields the lists need come first, long text last.
//! A field may be added; a tag may never change its meaning.

use crate::rule::{Days, End, Rule};
use crate::time::{DAY, Date, Local};
use crate::wire::{In, NoSpace, Out, text};
use crate::zone::{Change, Summer, Zone, ZoneRule};

pub const VERSION: u8 = 1;

/// First tag of names and titles, first tag of other text.
pub const TITLES: u8 = 0x40;
pub const TEXTS: u8 = 0x80;

const NOTES: u8 = 0x90;

/// Kinds are numbers below 8. Unknown ones are stored and synced like the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Kind(pub u8);

impl Kind {
    /// The store's own records and the names of categories.
    pub const SYSTEM: Kind = Kind(0);
    pub const EVENT: Kind = Kind(1);
    pub const CONTACT: Kind = Kind(2);
    pub const TASK: Kind = Kind(3);
    pub const NOTE: Kind = Kind(4);
    /// Of the store in [`crate::messages`]. (5 is `hand-vault`'s.)
    pub const MESSAGE: Kind = Kind(6);
    pub const CHAT: Kind = Kind(7);
    /// In the store of records, where there are no messages: the programs in
    /// Rune and all that belongs to them. The store does not look into them,
    /// overwrites old copies at once, and [`crate::sync`] leaves them out.
    pub const PROGRAM: Kind = Kind(6);
}

/// The name by which other programs know a record, from its contents or the
/// first part of them.
pub(crate) fn uid_of(kind: Kind, content: &[u8]) -> Option<&[u8]> {
    let tag = match kind {
        Kind::EVENT => 5,
        Kind::CONTACT => 3,
        Kind::TASK => 6,
        Kind::NOTE => 1,
        _ => return None,
    };
    let mut i = fields(content).ok()?;
    core::iter::from_fn(|| i.field()).find(|f| f.0 == tag).map(|f| f.1)
}

/// Contents that are no record this version can read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Malformed;

/// The fields of a record, after the version byte. A higher version is a
/// change that old code must not guess at.
pub fn fields(content: &[u8]) -> Result<In<'_>, Malformed> {
    match content.split_first() {
        Some((&VERSION, rest)) => Ok(In(rest)),
        _ => Err(Malformed),
    }
}

fn put_time(o: &mut Out, secs: u32) -> Result<(), NoSpace> {
    // Whole minutes, nearly always, take a byte less.
    if secs.is_multiple_of(60) { o.uint(secs / 60 * 2) } else { o.uint(secs.saturating_mul(2) | 1) }
}

fn get_time(i: &mut In) -> Option<u32> {
    let v = i.uint()?;
    if v & 1 == 0 { (v / 2).checked_mul(60) } else { Some(v / 2) }
}

fn put_zone(o: &mut Out, zone: &Zone) -> Result<(), NoSpace> {
    let change = |o: &mut Out, c: &Change| {
        o.bytes(&[c.month, c.week, c.weekday])?;
        o.int(i32::from(c.minute))
    };
    match zone {
        Zone::Floating | Zone::Utc => Ok(()),
        Zone::Named(n) => o.uint(u32::from(*n)),
        Zone::Rule(r) => {
            o.int(i32::from(r.standard))?;
            let Some(s) = &r.summer else { return o.byte(0) };
            o.byte(1)?;
            o.int(i32::from(s.offset))?;
            change(o, &s.start)?;
            change(o, &s.end)
        }
    }
}

/// A zone's rule on its own, for whoever has to pass it on.
pub fn put_rule(o: &mut Out, rule: &ZoneRule) -> Result<(), NoSpace> {
    put_zone(o, &Zone::Rule(*rule))
}

pub fn get_rule(i: &mut In) -> Option<ZoneRule> {
    match get_zone(i, 3)? {
        Zone::Rule(r) => Some(r),
        _ => None,
    }
}

fn get_zone(i: &mut In, form: u8) -> Option<Zone> {
    fn minutes(i: &mut In) -> Option<i16> {
        i.int()?.try_into().ok()
    }
    fn change(i: &mut In) -> Option<Change> {
        Some(Change { month: i.byte()?, week: i.byte()?, weekday: i.byte()?, minute: minutes(i)? })
    }
    Some(match form {
        0 => Zone::Floating,
        1 => Zone::Utc,
        2 => Zone::Named(i.uint()?.try_into().ok()?),
        _ => {
            let standard = minutes(i)?;
            let summer = match i.byte()? {
                0 => None,
                _ => Some(Summer { offset: minutes(i)?, start: change(i)?, end: change(i)? }),
            };
            Zone::Rule(Some(ZoneRule { standard, summer }).filter(ZoneRule::valid)?)
        }
    })
}

pub const MAX_ALARMS: usize = 4;
/// Alarms can be four weeks before or after the start, in minutes.
pub const MAX_LEAD: i32 = 40_320;

/// Alarms in minutes before the start; negative is after it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Alarms {
    list: [i32; MAX_ALARMS],
    len: u8,
}

impl Alarms {
    /// More than [`MAX_ALARMS`], beyond [`MAX_LEAD`] or already there:
    /// nothing changes, and `false`.
    pub fn add(&mut self, minutes: i32) -> bool {
        let n = usize::from(self.len);
        let new = !self.as_slice().contains(&minutes) && n < MAX_ALARMS && (-MAX_LEAD..=MAX_LEAD).contains(&minutes);
        if new {
            self.list[n] = minutes;
            self.len += 1;
        }
        new
    }

    pub fn as_slice(&self) -> &[i32] {
        &self.list[..usize::from(self.len).min(MAX_ALARMS)]
    }
}

/// Days on which a repeating event does not happen as its rule says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Exceptions<'a>(&'a [u8]);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Exception {
    /// In the event's own zone.
    pub day: i32,
    /// Another record holds the changed occurrence; otherwise it is just gone.
    pub changed: bool,
}

impl<'a> Exceptions<'a> {
    /// The list as it is stored in an event. Any bytes are safe here.
    pub fn from_stored(b: &'a [u8]) -> Self {
        Exceptions(b)
    }

    /// From a sorted list; days that do not fit are left out, and `false`.
    pub(crate) fn from_days(days: &[Exception], buf: &'a mut [u8]) -> (Self, bool) {
        let (mut o, mut last, mut fits) = (Out::new(buf), 0, true);
        for (i, e) in days.iter().enumerate() {
            if i > 0 && days[i - 1].day == e.day {
                continue;
            }
            fits &= put_exception(&mut o, &mut last, *e).is_ok();
        }
        // A number cut in the middle ends the list when read.
        (Exceptions(o.finish()), fits)
    }

    pub fn stored(&self) -> &'a [u8] {
        self.0
    }

    pub fn iter(&self) -> impl Iterator<Item = Exception> + Clone + use<'a> {
        let (mut i, mut last) = (In(self.0), 0i32);
        core::iter::from_fn(move || {
            let v = i.uint()?;
            last = last.checked_add((v >> 1) as i32)?;
            Some(Exception { day: last - 1_000_000, changed: v & 1 != 0 })
        })
    }

    pub fn contains(&self, day: i32) -> bool {
        self.iter().take_while(|e| e.day <= day).any(|e| e.day == day)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The same list with `new` added, or replaced if its day is there.
    pub fn with<'b>(&self, new: Exception, buf: &'b mut [u8]) -> Result<Exceptions<'b>, NoSpace> {
        self.rebuilt(new.day, Some(new), buf)
    }

    /// Those that `f` keeps, as it wants them.
    pub(crate) fn kept<'b>(
        &self,
        f: impl Fn(Exception) -> Option<Exception>,
        buf: &'b mut [u8],
    ) -> Result<Exceptions<'b>, NoSpace> {
        let (mut o, mut last) = (Out::new(buf), 0);
        for e in self.iter().filter_map(f) {
            put_exception(&mut o, &mut last, e)?;
        }
        Ok(Exceptions(o.finish()))
    }

    pub fn without<'b>(&self, day: i32, buf: &'b mut [u8]) -> Result<Exceptions<'b>, NoSpace> {
        self.rebuilt(day, None, buf)
    }

    fn rebuilt<'b>(&self, day: i32, mut new: Option<Exception>, buf: &'b mut [u8]) -> Result<Exceptions<'b>, NoSpace> {
        let mut o = Out::new(buf);
        let mut last = 0;
        let mut put = |e| put_exception(&mut o, &mut last, e);
        for e in self.iter().filter(|e| e.day != day) {
            if let Some(n) = new.take_if(|n| n.day < e.day) {
                put(n)?;
            }
            put(e)?;
        }
        if let Some(n) = new {
            put(n)?;
        }
        Ok(Exceptions(o.finish()))
    }
}

/// Counted from far before any date, so that every step is positive.
fn put_exception(o: &mut Out, last: &mut i32, e: Exception) -> Result<(), NoSpace> {
    let n = e.day.saturating_add(1_000_000).max(*last);
    let step = (n - *last) as u32;
    *last = n;
    o.uint(step << 1 | u32::from(e.changed))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event<'a> {
    pub title: &'a str,
    pub place: &'a str,
    pub notes: &'a str,
    pub start: Local,
    /// Meaningless for all-day events, which belong to the day wherever one is.
    pub zone: Zone,
    pub all_day: bool,
    /// Seconds; whole days for all-day events.
    pub length: u32,
    /// The time is not blocked.
    pub free: bool,
    pub rule: Option<Rule>,
    pub except: Exceptions<'a>,
    /// Further days, besides those of the rule or the start. The time is the
    /// same as at the start; `changed` means nothing here.
    pub extra: Exceptions<'a>,
    /// This is the changed occurrence of that day of another event.
    pub origin: Option<Origin>,
    pub alarms: Alarms,
    /// The name other programs know the event by. Empty for events made here.
    pub uid: &'a str,
    /// A repeat rule [`Rule`] cannot express: kept for export, not followed.
    pub other_rule: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Origin {
    pub event: u32,
    pub day: i32,
}

/// In the first byte of an event's time: `extra` is not empty, even if it
/// lies beyond the part of a long record at hand.
const HAS_EXTRA: u8 = 1 << 4;

/// Whether an event has extra days, from the start of its contents.
pub(crate) fn has_extra(content: &[u8]) -> bool {
    let first = fields(content).ok().and_then(|mut i| i.field());
    matches!(first, Some((1, [form, ..])) if form & HAS_EXTRA != 0)
}

impl Default for Event<'_> {
    fn default() -> Self {
        Event {
            title: "",
            place: "",
            notes: "",
            start: Local::default(),
            zone: Zone::Floating,
            all_day: false,
            length: 0,
            free: false,
            rule: None,
            except: Exceptions::default(),
            extra: Exceptions::default(),
            origin: None,
            alarms: Alarms::default(),
            uid: "",
            other_rule: "",
        }
    }
}

impl<'a> Event<'a> {
    pub fn encode<'b>(&self, buf: &'b mut [u8]) -> Result<&'b [u8], NoSpace> {
        let mut o = Out::new(buf);
        o.byte(VERSION)?;
        o.small(1, |o| {
            let form = match self.zone {
                _ if self.all_day => 0,
                Zone::Floating => 0,
                Zone::Utc => 1,
                Zone::Named(_) => 2,
                Zone::Rule(_) => 3,
            };
            let extra = u8::from(!self.extra.is_empty()) * HAS_EXTRA;
            o.byte(form | u8::from(self.all_day) << 2 | u8::from(self.free) << 3 | extra)?;
            if !self.all_day {
                put_zone(o, &self.zone)?;
            }
            o.int(self.start.day)?;
            if self.all_day {
                return o.uint(self.length.div_ceil(DAY as u32).max(1));
            }
            put_time(o, self.start.secs)?;
            put_time(o, self.length)
        })?;
        if let Some(r) = &self.rule {
            o.small(2, |o| r.encode(o))?;
        }
        if self.alarms.len > 0 {
            o.small(3, |o| self.alarms.as_slice().iter().try_for_each(|a| o.int(*a)))?;
        }
        if let Some(f) = self.origin {
            o.small(4, |o| {
                o.uint(f.event)?;
                o.int(f.day)
            })?;
        }
        o.field(TITLES, self.title.as_bytes())?;
        o.field(5, self.uid.as_bytes())?;
        o.field(TEXTS, self.place.as_bytes())?;
        o.field(6, self.except.0)?;
        o.field(7, self.other_rule.as_bytes())?;
        o.field(8, self.extra.0)?;
        o.field(NOTES, self.notes.as_bytes())?;
        Ok(o.finish())
    }

    /// Also takes the first part of a long record; what is cut off is missing.
    pub fn decode(content: &'a [u8]) -> Result<Self, Malformed> {
        let mut e = Event::default();
        let mut started = false;
        let mut i = fields(content)?;
        while let Some((tag, b)) = i.field() {
            match tag {
                1 => {
                    e.read_start(&mut In(b)).ok_or(Malformed)?;
                    started = true;
                }
                2 => e.rule = Some(Rule::decode(b).ok_or(Malformed)?),
                3 => {
                    let mut i = In(b);
                    while let Some(a) = i.int() {
                        e.alarms.add(a);
                    }
                }
                4 => {
                    let mut i = In(b);
                    e.origin = i.uint().zip(i.int()).map(|(event, day)| Origin { event, day });
                }
                5 => e.uid = text(b),
                6 => e.except = Exceptions(b),
                7 => e.other_rule = text(b),
                8 => e.extra = Exceptions(b),
                TITLES => e.title = text(b),
                TEXTS => e.place = text(b),
                NOTES => e.notes = text(b),
                _ => {}
            }
        }
        if started { Ok(e) } else { Err(Malformed) }
    }

    fn read_start(&mut self, i: &mut In) -> Option<()> {
        let form = i.byte()?;
        self.all_day = form & 4 != 0;
        self.free = form & 8 != 0;
        self.zone = get_zone(i, form & 3)?;
        self.start.day = i.int().filter(|d| (crate::time::MIN_DAY..=crate::time::MAX_DAY).contains(d))?;
        if self.all_day {
            self.length = i.uint()?.checked_mul(DAY as u32)?;
        } else {
            self.start.secs = get_time(i).filter(|s| i64::from(*s) < DAY)?;
            self.length = get_time(i)?;
        }
        Some(())
    }

    /// When an occurrence on `day` begins and ends; `here` is the owner's zone.
    pub fn span(&self, day: i32, here: &ZoneRule) -> (i64, i64) {
        let zone = self.zone.rule(here);
        let start = zone.to_utc(Local { day, secs: self.start.secs });
        if self.all_day {
            // By the calendar: a day with a clock change is not 24 hours long.
            let days = (self.length / DAY as u32) as i32;
            return (start, zone.to_utc(Local { day: day.saturating_add(days), secs: 0 }));
        }
        (start, start + i64::from(self.length))
    }

    pub fn repeats(&self) -> bool {
        self.rule.is_some() || !self.extra.is_empty()
    }

    /// The days on which the event happens, without its exceptions.
    pub fn days(&self, from: i32, until: i32, here: &ZoneRule) -> impl Iterator<Item = i32> + use<'a> {
        self.days_on(&mut None, from, until, here)
    }

    /// The same for one that is asked again and again, with later days each
    /// time: `at` keeps how far the rule has been followed.
    pub(crate) fn days_on(
        &self,
        at: &mut Option<Days>,
        from: i32,
        until: i32,
        here: &ZoneRule,
    ) -> impl Iterator<Item = i32> + use<'a> {
        let (start, except) = (self.start, self.except);
        let mut extra = self.extra.iter().map(|e| e.day).filter(move |d| (from..=until).contains(d)).peekable();
        let mut days = self.rule.map(|r| at.take().unwrap_or_else(|| r.days(start, self.zone.rule(here))));
        if let Some(d) = &mut days {
            d.seek(from);
            *at = Some(d.clone());
        }
        let mut single = days.is_none().then_some(start.day);
        let mut main = core::iter::from_fn(move || match &mut days {
            Some(d) => d.next_until(until),
            None => single.take().filter(|d| *d <= until),
        })
        .filter(move |d| *d >= from)
        .peekable();
        // Both are in order; a day in both counts once.
        core::iter::from_fn(move || {
            let day = main.peek().into_iter().chain(extra.peek()).min().copied()?;
            main.next_if_eq(&day);
            while extra.next_if_eq(&day).is_some() {}
            Some(day)
        })
        .filter(move |d| !except.contains(*d))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ReachKind {
    Phone = 1,
    Email,
    /// The address of a mesh node.
    Mesh,
    /// See [`Address`] for its value.
    Address,
    Web,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Label {
    None = 1,
    Mobile,
    Home,
    Work,
    Main,
    Fax,
    Pager,
}

/// One way to reach a person.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reach<'a> {
    pub kind: ReachKind,
    pub label: Label,
    pub value: &'a str,
}

impl Reach<'_> {
    /// As a field of a contact, the form [`Reaches::Stored`] reads.
    pub(crate) fn write(&self, o: &mut Out) -> Result<(), NoSpace> {
        let mut b = [0; 6];
        let mut head = Out::new(&mut b);
        head.byte(REACH)?;
        head.uint(self.value.len() as u32 + 2)?;
        if o.left() < head.len() + 2 + self.value.len() {
            return Err(NoSpace);
        }
        o.bytes(head.finish())?;
        o.bytes(&[self.kind as u8, self.label as u8])?;
        o.bytes(self.value.as_bytes())
    }
}

/// A postal address, the value of a [`ReachKind::Address`]. Stored as its
/// parts with [`Address::SEPARATOR`] between them, the street first, so that
/// an address typed as plain text is one that has only a street.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Address<'a> {
    pub street: &'a str,
    pub city: &'a str,
    pub region: &'a str,
    pub code: &'a str,
    pub country: &'a str,
    pub post_box: &'a str,
    pub extra: &'a str,
}

impl<'a> Address<'a> {
    pub const SEPARATOR: char = '\u{1f}';

    pub fn parse(value: &'a str) -> Self {
        let mut p = value.splitn(7, Self::SEPARATOR);
        let mut next = || p.next().unwrap_or("");
        Address {
            street: next(),
            city: next(),
            region: next(),
            code: next(),
            country: next(),
            post_box: next(),
            extra: next(),
        }
    }

    /// The form [`Address::parse`] reads.
    pub fn write(&self, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        let parts = [self.street, self.city, self.region, self.code, self.country, self.post_box, self.extra];
        let used = parts.iter().rposition(|p| !p.is_empty()).map_or(0, |i| i + 1);
        for (i, p) in parts[..used].iter().enumerate() {
            if i > 0 {
                out.write_char(Self::SEPARATOR)?;
            }
            out.write_str(p)?;
        }
        Ok(())
    }

    /// The parts that are there, in the order they are shown in: a line each.
    pub fn lines(&self) -> impl Iterator<Item = &'a str> + use<'a> {
        [self.post_box, self.extra, self.street, self.city, self.region, self.code, self.country]
            .into_iter()
            .flat_map(str::lines)
            .filter(|l| !l.is_empty())
    }
}

/// The ways to reach a person, best first: given as a list or read from a record.
#[derive(Clone, Copy, Debug)]
pub enum Reaches<'a> {
    List(&'a [Reach<'a>]),
    Stored(&'a [u8]),
}

const REACH: u8 = TEXTS;

impl<'a> Reaches<'a> {
    pub fn iter(&self) -> impl Iterator<Item = Reach<'a>> + use<'a> {
        let (list, mut stored) = match *self {
            Reaches::List(l) => (l, In(&[])),
            Reaches::Stored(b) => (&[][..], In(b)),
        };
        let stored = core::iter::from_fn(move || {
            loop {
                let (tag, b) = stored.field()?;
                if let (REACH, [kind, label, value @ ..]) = (tag, b) {
                    return Some(Reach { kind: reach_kind(*kind), label: label_of(*label), value: text(value) });
                }
            }
        });
        list.iter().copied().chain(stored)
    }
}

impl PartialEq for Reaches<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}

fn reach_kind(b: u8) -> ReachKind {
    use ReachKind::*;
    [Phone, Email, Mesh, Address, Web].into_iter().find(|k| *k as u8 == b).unwrap_or(Other)
}

fn label_of(b: u8) -> Label {
    use Label::*;
    [Mobile, Home, Work, Main, Fax, Pager].into_iter().find(|k| *k as u8 == b).unwrap_or(None)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Birthday {
    /// 0 when not known.
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contact<'a> {
    pub given: &'a str,
    pub family: &'a str,
    pub company: &'a str,
    pub nick: &'a str,
    /// Before the name, like "Dr.", and behind it, like "Jr.".
    pub prefix: &'a str,
    pub suffix: &'a str,
    pub job: &'a str,
    pub reach: Reaches<'a>,
    pub birthday: Option<Birthday>,
    pub star: bool,
    pub notes: &'a str,
    pub uid: &'a str,
}

impl Default for Contact<'_> {
    fn default() -> Self {
        Contact {
            given: "",
            family: "",
            company: "",
            nick: "",
            prefix: "",
            suffix: "",
            job: "",
            reach: Reaches::List(&[]),
            birthday: None,
            star: false,
            notes: "",
            uid: "",
        }
    }
}

/// The names of a contact by tag, in the order lists are sorted by.
pub(crate) const NAME_TAGS: [u8; 4] = [TITLES, TITLES + 1, TITLES + 2, TITLES + 3];

impl<'a> Contact<'a> {
    pub fn encode<'b>(&self, buf: &'b mut [u8]) -> Result<&'b [u8], NoSpace> {
        let mut o = Out::new(buf);
        o.byte(VERSION)?;
        if self.star {
            o.small(1, |o| o.byte(1))?;
        }
        for (tag, name) in NAME_TAGS.iter().zip([self.family, self.given, self.company, self.nick]) {
            o.field(*tag, name.as_bytes())?;
        }
        o.field(3, self.uid.as_bytes())?;
        o.field(TITLES + 4, self.prefix.as_bytes())?;
        o.field(TITLES + 5, self.suffix.as_bytes())?;
        if let Some(b) = self.birthday {
            o.small(2, |o| {
                o.bytes(&[b.month, b.day])?;
                o.uint(b.year.max(0) as u32)
            })?;
        }
        for r in self.reach.iter() {
            r.write(&mut o)?;
        }
        o.field(TEXTS + 1, self.job.as_bytes())?;
        o.field(NOTES, self.notes.as_bytes())?;
        Ok(o.finish())
    }

    pub fn decode(content: &'a [u8]) -> Result<Self, Malformed> {
        let mut i = fields(content)?;
        let mut c = Contact { reach: Reaches::Stored(i.0), ..Contact::default() };
        while let Some((tag, b)) = i.field() {
            match tag {
                1 => c.star = b.first() == Some(&1),
                2 => {
                    let mut i = In(b);
                    c.birthday = (|| {
                        let (month, day, year) = (i.byte()?, i.byte()?, i.uint()? as i32);
                        // A leap year, so that 29 February passes.
                        Date::new(2000, month, day)?;
                        Some(Birthday { year: year.clamp(0, 9999), month, day })
                    })();
                }
                3 => c.uid = text(b),
                0x40 => c.family = text(b),
                0x41 => c.given = text(b),
                0x42 => c.company = text(b),
                0x43 => c.nick = text(b),
                0x44 => c.prefix = text(b),
                0x45 => c.suffix = text(b),
                0x81 => c.job = text(b),
                NOTES => c.notes = text(b),
                _ => {}
            }
        }
        Ok(c)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Task<'a> {
    pub title: &'a str,
    /// 1 is the most urgent, 3 the least, 0 not set.
    pub priority: u8,
    pub due: Option<i32>,
    /// When it was ticked, in seconds since 1970.
    pub done: Option<u32>,
    /// On the owner's clock, wherever they are.
    pub remind: Option<Local>,
    pub rule: Option<Rule>,
    pub notes: &'a str,
    pub uid: &'a str,
}

impl<'a> Task<'a> {
    pub fn encode<'b>(&self, buf: &'b mut [u8]) -> Result<&'b [u8], NoSpace> {
        let mut o = Out::new(buf);
        o.byte(VERSION)?;
        if self.priority != 0 {
            o.small(1, |o| o.byte(self.priority.min(3)))?;
        }
        if let Some(d) = self.due {
            o.small(2, |o| o.int(d))?;
        }
        if let Some(t) = self.done {
            o.small(3, |o| o.uint(t))?;
        }
        if let Some(r) = self.remind {
            o.small(4, |o| {
                o.int(r.day)?;
                put_time(o, r.secs)
            })?;
        }
        if let Some(r) = &self.rule {
            o.small(5, |o| r.encode(o))?;
        }
        o.field(TITLES, self.title.as_bytes())?;
        o.field(6, self.uid.as_bytes())?;
        o.field(NOTES, self.notes.as_bytes())?;
        Ok(o.finish())
    }

    pub fn decode(content: &'a [u8]) -> Result<Self, Malformed> {
        let mut t = Task::default();
        let mut i = fields(content)?;
        while let Some((tag, b)) = i.field() {
            let mut v = In(b);
            match tag {
                1 => t.priority = v.byte().unwrap_or(0).min(3),
                2 => t.due = v.int().filter(|d| (crate::time::MIN_DAY..=crate::time::MAX_DAY).contains(d)),
                3 => t.done = v.uint(),
                4 => {
                    t.remind =
                        v.int().zip(get_time(&mut v)).map(|(day, secs)| Local { day, secs: secs.min(DAY as u32 - 1) })
                }
                5 => t.rule = Some(Rule::decode(b).ok_or(Malformed)?),
                6 => t.uid = text(b),
                TITLES => t.title = text(b),
                NOTES => t.notes = text(b),
                _ => {}
            }
        }
        Ok(t)
    }

    /// The task as it stands after being ticked at `now` (`today` on the
    /// owner's calendar, if the time is known): a repeating one moves to its
    /// next day instead. One without a day counts from today. If nobody knows
    /// that either it stays as it is: done would be done for good.
    pub fn ticked(&self, now: u32, today: Option<i32>) -> Task<'a> {
        let from = self.due.or(today.filter(|d| (crate::time::MIN_DAY..=crate::time::MAX_DAY).contains(d)));
        if self.rule.is_some() && from.is_none() {
            return *self;
        }
        let next = self.rule.zip(from).and_then(|(r, due)| {
            let after = today.map_or(due, |t| t.max(due));
            Some((r.next_after(due, after)?, due, r))
        });
        let Some((next, due, rule)) = next else { return Task { done: Some(now), ..*self } };
        // One that comes so many times has fewer left, also by those missed.
        let rule = match rule.end {
            End::Count(_) => rule.after(rule.count_before(Local { day: due, secs: 0 }, ZoneRule::UTC, next)),
            _ => rule,
        };
        let remind = self.remind.map(|r| Local { day: r.day.saturating_add(next - due), ..r });
        Task { due: Some(next), remind, rule: Some(rule), ..*self }
    }
}

/// Plain text or Markdown. The first line is the title.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Note<'a> {
    pub text: &'a str,
    pub uid: &'a str,
}

impl<'a> Note<'a> {
    pub fn encode<'b>(&self, buf: &'b mut [u8]) -> Result<&'b [u8], NoSpace> {
        let mut o = Out::new(buf);
        o.byte(VERSION)?;
        o.field(1, self.uid.as_bytes())?;
        o.field(NOTES, self.text.as_bytes())?;
        Ok(o.finish())
    }

    pub fn decode(content: &'a [u8]) -> Result<Self, Malformed> {
        let mut n = Note::default();
        let mut i = fields(content)?;
        while let Some((tag, b)) = i.field() {
            match tag {
                1 => n.uid = text(b),
                NOTES => n.text = text(b),
                _ => {}
            }
        }
        Ok(n)
    }

    /// First line that says something, without its Markdown heading marks.
    pub fn title(&self) -> &'a str {
        let line = self.text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        line.trim_start_matches('#').trim()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Random;

    #[test]
    fn exceptions() {
        let (mut a, mut b, mut c) = ([0; 32], [0; 32], [0; 32]);
        let e = |day, changed| Exception { day, changed };
        let x = Exceptions::default().with(e(20_000, false), &mut a).unwrap();
        let x = x.with(e(19_990, true), &mut b).unwrap();
        let x = x.with(e(20_000, true), &mut c).unwrap();
        assert!(x.iter().eq([e(19_990, true), e(20_000, true)]));
        assert!(x.contains(20_000) && !x.contains(19_999));
        assert!(x.without(19_990, &mut a).unwrap().iter().eq([e(20_000, true)]));
        assert_eq!(x.with(e(0, false), &mut [0; 3]), Err(NoSpace));
    }

    fn event<'a>(except: Exceptions<'a>) -> Event<'a> {
        let mut alarms = Alarms::default();
        assert!(alarms.add(15) && alarms.add(-5) && !alarms.add(15));
        Event {
            title: "Lunch with Priya",
            place: "Café Lindqvist",
            notes: "She has the spare battery.",
            start: Local::new(20_811, 11, 30),
            zone: Zone::by_name("Europe/Stockholm").unwrap(),
            all_day: false,
            length: 5400,
            free: true,
            rule: Rule::parse("FREQ=MONTHLY;BYDAY=-1FR;COUNT=9"),
            except,
            extra: Exceptions::default(),
            origin: Some(Origin { event: 0x0100_0007, day: 20_800 }),
            alarms,
            uid: "x@y",
            other_rule: "FREQ=HOURLY",
        }
    }

    /// These bytes are on people's devices. If this test fails, the change
    /// breaks their data: read the old form too, and add a line, not an edit.
    #[test]
    fn stored_form_does_not_change() {
        let mut b = [0; 256];
        let mut x = [0; 8];
        let except = Exceptions::default().with(Exception { day: 20_839, changed: true }, &mut x).unwrap();
        let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let e = event(except);
        let stored = include_str!("../tests/data/stored-v1.txt");
        let mut lines = stored.lines();
        let mut check = |b: &[u8]| assert_eq!(hex(b), lines.next().unwrap_or(""));
        check(e.encode(&mut b).unwrap());
        let list = [
            Reach { kind: ReachKind::Phone, label: Label::Mobile, value: "+44 555 0163" },
            Reach { kind: ReachKind::Mesh, label: Label::None, value: "a41f 09c2 77be" },
        ];
        let c = Contact {
            given: "Priya",
            family: "Devi",
            company: "Lindqvist Instruments",
            nick: "P",
            prefix: "",
            suffix: "",
            job: "Engineer",
            reach: Reaches::List(&list),
            birthday: Some(Birthday { year: 0, month: 3, day: 3 }),
            star: true,
            notes: "Has the spare 18650s.",
            uid: "u1",
        };
        check(c.encode(&mut b).unwrap());
        let old = |n: usize| -> Vec<u8> {
            let l = stored.lines().nth(n).unwrap().as_bytes();
            l.chunks(2).map(|h| u8::from_str_radix(core::str::from_utf8(h).unwrap(), 16).unwrap()).collect()
        };
        // With the fields in another order, as an earlier version wrote them.
        assert_eq!(Event::decode(&old(4)).unwrap(), e);
        assert_eq!(Contact::decode(&old(5)).unwrap(), c);
        let t = Task {
            title: "Reply to Marina",
            priority: 2,
            due: Some(20_811),
            done: Some(1_798_000_000),
            remind: Some(Local::new(20_811, 9, 0)),
            rule: Rule::parse("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,TH;UNTIL=20270101"),
            notes: "n",
            uid: "u2",
        };
        check(t.encode(&mut b).unwrap());
        let n = Note { text: "# Hut rules\nBoots off", uid: "u3" };
        check(n.encode(&mut b).unwrap());
        assert_eq!(n.title(), "Hut rules");
        // Lines 7 and 8: extra days, and the parts of names and addresses.
        let mut lines = stored.lines().skip(6);
        let mut check = |b: &[u8]| assert_eq!(hex(b), lines.next().unwrap_or(""));
        let mut y = [0; 8];
        let extra = Exceptions::from_days(&[Exception { day: 20_850, changed: false }], &mut y).0;
        let more = Event { extra, ..e };
        check(more.encode(&mut b).unwrap());
        let mut address = String::new();
        let a = Address { street: "1 Hill Road", code: "AB1 2CD", ..Address::default() };
        a.write(&mut address).unwrap();
        let list = [Reach { kind: ReachKind::Address, label: Label::Home, value: &address }];
        let titled = Contact { prefix: "Dr.", suffix: "Jr.", reach: Reaches::List(&list), ..Contact::default() };
        check(titled.encode(&mut b).unwrap());
        assert_eq!(Event::decode(&old(6)), Ok(more));
        assert_eq!(Contact::decode(&old(7)), Ok(titled));

        // And reading them gives the same again.
        let bytes: Vec<Vec<u8>> = stored
            .lines()
            .map(|l| (0..l.len() / 2).map(|i| u8::from_str_radix(&l[2 * i..2 * i + 2], 16).unwrap()).collect())
            .collect();
        assert_eq!(Event::decode(&bytes[0]), Ok(e));
        assert_eq!(Contact::decode(&bytes[1]), Ok(c));
        assert_eq!(Task::decode(&bytes[2]), Ok(t));
        assert_eq!(Note::decode(&bytes[3]), Ok(n));
    }

    #[test]
    fn unknown_fields_and_versions() {
        let mut b = Note { text: "a", uid: "" }.encode(&mut [0; 9]).unwrap().to_vec();
        b.extend([0x3f, 2, 9, 9, 0xf0, 1, 7]);
        assert_eq!(Note::decode(&b).unwrap().text, "a");
        b[0] = 2;
        assert_eq!(Note::decode(&b), Err(Malformed));
        assert_eq!(Event::decode(&[]), Err(Malformed));
    }

    #[test]
    fn damaged_records_do_not_panic() {
        let mut x = Random(7);
        let mut ex = [0; 8];
        let except = Exceptions::default().with(Exception { day: 20_839, changed: true }, &mut ex).unwrap();
        let mut b = [0; 256];
        let mut more = [0; 32];
        let extra = [20_812, 20_815, 21_000].map(|day| Exception { day, changed: false });
        let extra = Exceptions::from_days(&extra, &mut more).0;
        let good = Event { extra, ..event(except) }.encode(&mut b).unwrap().to_vec();
        for _ in 0..100_000 {
            let mut b = good.clone();
            for _ in 0..=x.below(3) {
                let i = x.below(b.len());
                b[i] = x.next() as u8;
            }
            b.truncate(x.below(b.len() + 1));
            if let Ok(e) = Event::decode(&b) {
                let last = e.start.day.saturating_add(400);
                for d in e.days(e.start.day, last, &ZoneRule::UTC).take(20) {
                    let _ = e.span(d, &ZoneRule::UTC);
                }
                let _ = e.encode(&mut [0; 512]);
            }
            let _ = (Contact::decode(&b).map(|c| c.reach.iter().count()), Task::decode(&b), Note::decode(&b));
        }
    }

    #[test]
    fn ticking() {
        let t = Task { due: Some(100), rule: Rule::parse("FREQ=WEEKLY"), ..Task::default() };
        let n = t.ticked(5, Some(109));
        assert_eq!((n.due, n.done), (Some(114), None));
        // Ticked early: the next one after the day it was due.
        assert_eq!(t.ticked(5, Some(98)).due, Some(107));
        // Without a clock it goes on from the day it has.
        assert_eq!((t.ticked(0, None).due, t.ticked(0, None).done), (Some(107), None));
        assert_eq!(Task::default().ticked(5, Some(1)).done, Some(5));
        // Three times in all: the last one is done, and those missed are gone.
        let mut left = Task { due: Some(100), rule: Rule::parse("FREQ=DAILY;COUNT=3"), ..Task::default() };
        for (due, n) in [(101, 2), (102, 1)] {
            left = left.ticked(5, None);
            assert_eq!((left.due, left.done, left.rule.unwrap().end), (Some(due), None, End::Count(n)));
        }
        assert_eq!(left.ticked(5, None).done, Some(5));
        let t = Task { due: Some(100), rule: Rule::parse("FREQ=WEEKLY;COUNT=9"), ..Task::default() };
        let late = t.ticked(5, Some(120));
        assert_eq!((late.due, late.rule.unwrap().end), (Some(121), End::Count(6)));
        assert_eq!(Task::default().ticked(0, None).done, Some(0));
        // Without a day it counts from today, and waits if nobody knows that.
        let t = Task { due: None, remind: None, ..t };
        assert_eq!((t.ticked(5, Some(109)).due, t.ticked(5, Some(109)).done), (Some(116), None));
        assert_eq!(t.ticked(0, None), t);
    }
}

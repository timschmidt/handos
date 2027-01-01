//! Calendar, contacts, tasks and notes in the record store of `hand-pim`.
//!
//! The screens ask row by row. Rows are read from flash when they are drawn;
//! what needs a look at all records, the lists' order and the calendar, is
//! kept until something changes. Only searching every text takes long, so
//! [`Organiser::work`] does that while nothing else happens.
//!
//! **Typing.** One record at a time is open. Its texts live in memory and go
//! to flash one second after the first change, when another record is opened,
//! or when [`Organiser::save`] is called. So a power cut loses the last
//! second. Everything else is stored before the call returns.

mod apps;
#[cfg(test)]
mod lent_tests;

use crate::export::Written;
use crate::kept::Loss;
use crate::sheet::{Sheet, TEXTS};
use crate::stock::{Cell, Stock};
use crate::sync::{Session, Shared, day_of};
use crate::{Work, finish};
use core::cell::RefCell;
use core::ops::{Deref, DerefMut};
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::services::{
    Agenda, Alarm, CATEGORIES, Computer, Contact, ContactCode, ContactRow, Contacts, Cycle, DateTime, Day, Event,
    Field, Finder, Hit, Kind as HitKind, MOST_CYCLES, MOST_TIMES, Moment, NoteHead, Notes, Record, Records, Repeat,
    Spot, Task, Tasks, Thrown, Times, Trash, Unit, Until, Waste, place_in_month, weekday,
};
use hand_apps::strings::{Strings, clock};
use hand_pim::calendar::{Scratch, change_occurrence, remove_occurrence, restore_event, split_series, trash_event};
use hand_pim::query::{self, Filter, Find, KeptAlarms, List, Occurrence, Order, Ringing, Sorted, Step, View, WhoIs};
use hand_pim::record::{self, Alarms, Birthday, Kind, Label, Reach, ReachKind, Reaches};
use hand_pim::rule::{End, Freq, Nth, Rule};
use hand_pim::store::{self, Arena, BODY, Class, Env, Error, MAX_CONTENT, Memory, Remains, Store, Work as StoreWork};
use hand_pim::text::Query;
use hand_pim::time::Local;
use hand_pim::vcard::{self, Version};
use hand_pim::zone::{Zone, ZoneRule};
use hand_qr::Code;
use hand_sync::Partners;
use hand_ui::{Str, TextBuf, text};
use hand_vault::entry::MAX_ENTRY;
use zeroize::Zeroize;

/// Texts go to flash so long after the first change that is not stored.
pub const SAVE_AFTER_MS: u64 = 1000;
/// If that fails, the next try is so much later.
const RETRY_AFTER_MS: u64 = 10_000;
/// Tidying the flash waits until the owner has done nothing for so long.
const TIDY_AFTER_MS: u64 = 3000;
/// If there was no room to overwrite old text, the next try is so much later.
const WIPE_AGAIN_MS: u64 = 30_000;
/// What is thrown away can come back for so long.
const TRASH_DAYS: u32 = 30;
/// Days that the calendar works out at once: a month with the weeks around it.
const SPAN: i32 = 64;
/// Days of a span before the one that it is made for.
const BEFORE: i32 = 8;
/// Entries of such a span. If there are more, the span becomes shorter.
const ENTRIES: usize = 1024;
/// The next alarm is looked for so far ahead.
const ALARM_DAYS: i64 = 370;
const DAY: i64 = 86_400;
/// The end of 1970.
const FIRST_YEAR: i64 = 365 * DAY;
/// Most ways to reach a person that can be edited here.
const REACHES: usize = 48;
/// Search results that are kept.
const HITS: usize = 24;
/// Sectors that a search looks through before the first answer: 128 KB.
const EAGER: usize = 32;

/// What the organiser needs besides the store's own memory.
struct Desk {
    contacts: [u32; 10_000],
    tasks: [u32; 2_000],
    notes: [u32; 5_000],
    trash: [u32; 4_000],
    /// Places in the list of contacts: those of the category shown, and of
    /// these the ones that fit what is typed.
    people: [u16; 10_000],
    found: [u16; 10_000],
    spans: [[Entry; ENTRIES]; 2],
    read: [u8; MAX_CONTENT],
    sheet: [u8; MAX_CONTENT],
    /// The contents of a record as it was, for Undo where the trash is no
    /// help.
    last: [u8; MAX_CONTENT],
    scratch: Scratch,
}

/// All memory of an organiser in one piece, for a `static` in PSRAM. See
/// [`Arena`] for the numbers.
pub struct Memories<const SLOTS: usize, const BUCKETS: usize, const SECTORS: usize, const NAMES: usize> {
    arena: Arena<SLOTS, BUCKETS, SECTORS, NAMES>,
    desk: Desk,
}

/// For the limits in the plan, on a partition of 5 MB: 10,000 contacts,
/// 20,000 events, 1,000 tasks, 1.4 MB of notes.
pub type Full = Memories<36_000, 48_000, 1_280, 330_000>;

impl<const S: usize, const B: usize, const T: usize, const N: usize> Memories<S, B, T, N> {
    #[allow(clippy::new_without_default, reason = "far too large to build on a stack")]
    #[must_use]
    pub const fn new() -> Self {
        let desk = Desk {
            contacts: [0; 10_000],
            tasks: [0; 2_000],
            notes: [0; 5_000],
            trash: [0; 4_000],
            people: [0; 10_000],
            found: [0; 10_000],
            spans: [[Entry::NONE; ENTRIES]; 2],
            read: [0; MAX_CONTENT],
            sheet: [0; MAX_CONTENT],
            last: [0; MAX_CONTENT],
            scratch: Scratch::NEW,
        };
        Self { arena: Arena::new(), desk }
    }

    fn parts(&mut self) -> (Memory<'_>, &mut Desk) {
        (self.arena.memory(), &mut self.desk)
    }
}

/// The clock and the randomness that writing needs.
pub(crate) struct Writer {
    now: u32,
    random: fn(&mut [u8]),
}

impl Env for Writer {
    fn now(&mut self) -> u32 {
        self.now
    }
    fn random(&mut self, out: &mut [u8]) {
        (self.random)(out);
    }
}

/// The vault's entries, which only `keeper` can read.
const SEALED: Kind = Kind(hand_vault::entry::RECORD_KIND);

/// An event on one day. The order of the fields is the order of a day.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
struct Entry {
    /// Counted from the span's first day.
    day: u16,
    timed: bool,
    from: u16,
    id: u32,
    to: u16,
}

impl Entry {
    const NONE: Self = Self { day: 0, timed: false, from: 0, id: 0, to: 0 };
}

const _: () = assert!(MAX_ENTRY <= MAX_CONTENT);

/// A buffer that somebody else gets for one call, wiped however that ends.
struct Lent<'a>(&'a mut [u8]);

impl Drop for Lent<'_> {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

/// What [`Organiser::rewrite_sealed`] lends.
pub(crate) struct Rewrite<'a> {
    /// The entry as it is stored, if there is one.
    pub was: Option<&'a [u8]>,
    /// Room for it in the clear, and for the new one: what is longer than this
    /// could be stored, but not edited again.
    pub old: &'a mut [u8],
    pub new: &'a mut [u8],
    /// Where the new one goes, sealed.
    pub out: &'a mut [u8],
}

struct Span<'m> {
    first: Day,
    days: i32,
    entries: &'m mut [Entry],
    len: usize,
    /// The store's state that this is from.
    epoch: Option<u32>,
}

impl Span<'_> {
    fn covers(&self, day: Day, epoch: u32) -> bool {
        self.epoch == Some(epoch) && (self.first..self.first.saturating_add(self.days)).contains(&day)
    }

    /// The entries from `day` on.
    fn from(&self, day: Day) -> &[Entry] {
        let all = self.entries.get(..self.len).unwrap_or(&[]);
        &all[all.partition_point(|e| i32::from(e.day) < day - self.first)..]
    }

    fn on(&self, day: Day) -> &[Entry] {
        let rest = self.from(day);
        &rest[..rest.partition_point(|e| i32::from(e.day) <= day - self.first)]
    }
}

/// A list of ids in order, and what it was made from.
struct Rows<'m> {
    ids: &'m mut [u32],
    len: usize,
    made: Option<(u32, Filter)>,
}

impl<'m> Rows<'m> {
    fn new(ids: &'m mut [u32]) -> Self {
        Self { ids, len: 0, made: None }
    }

    fn refresh<F: NorFlash>(&mut self, store: &Store<'_, F>, filter: Filter, order: Order) {
        let epoch = store.epoch_of(filter.kind);
        if self.made != Some((epoch, filter)) {
            let mut list = List::new(self.ids, filter, order);
            while !matches!(list.step(store), Step::Done) {}
            self.len = list.ids().len();
            self.made = Some((epoch, filter));
        }
    }

    fn all(&self) -> &[u32] {
        self.ids.get(..self.len).unwrap_or(&[])
    }
}

/// The record whose texts are in the sheet.
#[derive(Clone, Copy)]
struct Open {
    id: u32,
    kind: Kind,
    private: bool,
    /// The store's counter at the change that the texts are from: a computer
    /// may have put another version there since.
    change: u32,
    /// The store's state when that was so.
    epoch: u32,
    /// The sheet's counter when it was stored last.
    stored: u32,
    /// Since when something is not stored.
    since: Option<u64>,
    /// The store's state and the sheet's counter when storing failed.
    failed: Option<(u32, u32)>,
}

struct Search {
    what: Str<48>,
    find: Option<Find>,
    hits: [query::Hit; HITS],
    len: usize,
}

/// The memory for what is done in one go. Between two looks at a QR code nobody
/// needs it as a rule, so the code stays in there, and is gone when somebody
/// else takes it.
struct Bench<'m> {
    all: &'m mut Scratch,
    /// A code lies in `read`: whose, the state of the contacts then, and whether
    /// the note is in it.
    coded: Option<(u32, u32, Option<bool>)>,
}

impl Deref for Bench<'_> {
    type Target = Scratch;

    fn deref(&self) -> &Scratch {
        self.all
    }
}

impl DerefMut for Bench<'_> {
    fn deref_mut(&mut self) -> &mut Scratch {
        self.coded = None;
        self.all
    }
}

struct Inner<'m, F> {
    store: Stock<'m, F>,
    writer: Writer,
    now: i64,
    ms: u64,
    /// The last time that somebody wanted something.
    used: u64,
    zone: Zone,
    here: ZoneRule,
    words: &'static Strings,
    /// All of them by name; typing a name or choosing a category does not
    /// sort them again.
    contacts: List<'m>,
    people: View<'m>,
    tasks: Rows<'m>,
    notes: Rows<'m>,
    /// What the owner threw away. Programs are in the trash too, but come
    /// back in another way, and are not in here.
    trash: Rows<'m>,
    /// Emptying it has failed, and is not tried again before this.
    empty_at: u64,
    found: &'m mut [u16],
    found_len: usize,
    /// What `found` is for: the state of the contacts, the category and the
    /// letters.
    looked: Option<(u32, Filter, Str<32>)>,
    look_up: Str<32>,
    shown: [Option<u8>; 4],
    show_done: bool,
    spans: [Span<'m>; 2],
    /// The categories of each kind, and the store's state they are from.
    names: [[Str<24>; CATEGORIES]; 4],
    named: Option<u32>,
    read: &'m mut [u8; MAX_CONTENT],
    sheet: Sheet<'m>,
    open: Option<Open>,
    last: &'m mut [u8; MAX_CONTENT],
    /// The record in `last`: its id, class and length.
    gone: Option<(u32, Class, usize)>,
    /// The last records that were made here, and what stood in them.
    fresh: [(u32, u64); 4],
    scratch: Bench<'m>,
    page: [u8; BODY],
    search: Search,
    /// The next alarm, and the store's state it is from.
    next: Option<(u32, Option<query::Alarm>)>,
    /// Alarms up to here have rung.
    rung: i64,
    ringing: Option<query::Alarm>,
    snoozed: Option<query::Alarm>,
    kept: KeptAlarms,
    problem: Option<Error>,
    tidy: bool,
    /// Old copies are not overwritten before this.
    wipe_at: u64,
    /// The trash and the day when it was last looked through for what is too
    /// old.
    swept: Option<(u32, u32)>,
    walk: Option<apps::Walk>,
}

/// See the [module's](self) description.
pub struct Organiser<'m, F>(RefCell<Inner<'m, F>>);

const KINDS: [Record; 4] = [Record::Event, Record::Contact, Record::Task, Record::Note];

fn kind_of(what: Record) -> Kind {
    match what {
        Record::Event => Kind::EVENT,
        Record::Contact => Kind::CONTACT,
        Record::Task => Kind::TASK,
        Record::Note => Kind::NOTE,
    }
}

/// Where a text stands in the sheet.
fn place_of(f: Field) -> (Kind, usize) {
    match f {
        Field::EventTitle => (Kind::EVENT, 0),
        Field::EventPlace => (Kind::EVENT, 1),
        Field::EventNotes => (Kind::EVENT, 2),
        Field::TaskTitle => (Kind::TASK, 0),
        Field::TaskNotes => (Kind::TASK, 1),
        Field::Given => (Kind::CONTACT, 0),
        Field::Family => (Kind::CONTACT, 1),
        Field::Company => (Kind::CONTACT, 2),
        Field::Mobile => (Kind::CONTACT, 3),
        Field::Email => (Kind::CONTACT, 4),
        Field::Mesh => (Kind::CONTACT, 5),
        Field::ContactNotes => (Kind::CONTACT, 6),
    }
}

/// The ways to reach a person that have a field of their own.
const OWN: [(ReachKind, Label); 3] =
    [(ReachKind::Phone, Label::Mobile), (ReachKind::Email, Label::None), (ReachKind::Mesh, Label::None)];

/// Which of `all` the field for `(kind, label)` shows: the one with that
/// label, else the first of its kind.
fn own_place<'a>(all: impl Iterator<Item = Reach<'a>>, (kind, label): (ReachKind, Label)) -> Option<usize> {
    let mut first = None;
    for (i, r) in all.enumerate().filter(|(_, r)| r.kind == kind) {
        if r.label == label {
            return Some(i);
        }
        first = first.or(Some(i));
    }
    first
}

/// The texts of a record as the sheet holds them.
fn texts_of(kind: Kind, content: &[u8]) -> Option<[&str; TEXTS]> {
    let mut t = [""; TEXTS];
    match kind {
        Kind::EVENT => {
            let e = record::Event::decode(content).ok()?;
            (t[0], t[1], t[2]) = (e.title, e.place, e.notes);
        }
        Kind::TASK => {
            let k = record::Task::decode(content).ok()?;
            (t[0], t[1]) = (k.title, k.notes);
        }
        Kind::NOTE => t[0] = record::Note::decode(content).ok()?.text,
        Kind::CONTACT => {
            let c = record::Contact::decode(content).ok()?;
            (t[0], t[1], t[2], t[6]) = (c.given, c.family, c.company, c.notes);
            for (to, own) in t[3..6].iter_mut().zip(OWN) {
                let at = own_place(c.reach.iter(), own);
                *to = at.and_then(|i| c.reach.iter().nth(i)).map_or("", |r| r.value);
            }
        }
        _ => return None,
    }
    Some(t)
}

/// The record in `content` with other texts, ordered as in [`texts_of`], in
/// `buf`.
fn with_texts<'b>(kind: Kind, content: &[u8], t: [&str; TEXTS], buf: &'b mut [u8]) -> Result<&'b [u8], Error> {
    Ok(match kind {
        Kind::EVENT => {
            let e = record::Event::decode(content)?;
            record::Event { title: t[0], place: t[1], notes: t[2], ..e }.encode(buf)?
        }
        Kind::TASK => record::Task { title: t[0], notes: t[1], ..record::Task::decode(content)? }.encode(buf)?,
        Kind::NOTE => record::Note { text: t[0], ..record::Note::decode(content)? }.encode(buf)?,
        Kind::CONTACT => {
            let c = record::Contact::decode(content)?;
            let mut list = [Reach { kind: ReachKind::Phone, label: Label::None, value: "" }; REACHES];
            let mut n = 0;
            for r in c.reach.iter() {
                // Rather no change than a contact that has lost something.
                *list.get_mut(n).ok_or(Error::TooLong)? = r;
                n += 1;
            }
            for (value, own) in t[3..6].iter().zip(OWN) {
                match own_place(c.reach.iter(), own) {
                    Some(i) => list[i].value = value,
                    None if value.is_empty() => {}
                    None => {
                        *list.get_mut(n).ok_or(Error::TooLong)? = Reach { kind: own.0, label: own.1, value };
                        n += 1;
                    }
                }
            }
            // An emptied field takes its entry along.
            let mut left = 0;
            for i in 0..n {
                if !list[i].value.is_empty() {
                    list[left] = list[i];
                    left += 1;
                }
            }
            let reach = Reaches::List(&list[..left]);
            record::Contact { given: t[0], family: t[1], company: t[2], notes: t[6], reach, ..c }.encode(buf)?
        }
        _ => return Err(Error::NotFound),
    })
}

/// "Devi, Priya", as lists are sorted.
fn sort_name(given: &str, family: &str, company: &str) -> Str<48> {
    match (family.is_empty(), given.is_empty()) {
        (true, true) => company.into(),
        (true, false) => given.into(),
        (false, true) => family.into(),
        (false, false) => text!("{family}, {given}"),
    }
}

fn full_name(given: &str, family: &str, company: &str) -> Str<48> {
    if given.is_empty() || family.is_empty() { sort_name(given, family, company) } else { text!("{given} {family}") }
}

/// A note's title, and the start of the rest on one line.
fn note_lines(text: &str) -> (Str<48>, Str<48>) {
    let title = record::Note { text, uid: "" }.title();
    let rest = text.lines().skip_while(|l| title.is_empty() || !l.contains(title)).skip(1);
    let mut preview = Str::new();
    for word in rest.flat_map(str::split_whitespace).take(48) {
        preview.push_str(if preview.is_empty() { "" } else { " " });
        preview.push_str(word);
    }
    (title.into(), preview)
}

/// The rule for something that starts on `first`.
fn rule_for(r: Repeat, first: Day) -> Option<Rule> {
    let c = r.cycle()?;
    let freq = match c.unit {
        Unit::Day => Freq::Daily,
        Unit::Week => Freq::Weekly,
        Unit::Month => Freq::Monthly,
        Unit::Year => Freq::Yearly,
    };
    let end = match c.until {
        Until::Never => End::Never,
        Until::Day(d) => End::Day(d),
        Until::Times(n) => End::Count(n.max(1).into()),
    };
    let mut rule = Rule { interval: c.every, weekdays: c.days, end, ..Rule::every(freq) };
    if c.spot != Spot::Date {
        let nth = if c.spot == Spot::Last { -1 } else { place_in_month(first).0 as i8 };
        rule.nth[0] = Nth { nth, weekday: weekday(first) };
        if c.unit == Unit::Year {
            // Else it would be counted within the year.
            rule.months = 1 << DateTime::at(Moment { day: first, minute: 0 }).month;
        }
    }
    Some(rule)
}

/// What goes after too many wrong tries.
fn is_locked_away(l: &store::Listed) -> bool {
    l.record && (l.trashed || !l.deleted) && (l.kind == SEALED || l.private)
}

/// What says the same as a rule for something that starts at `start` in `zone`.
fn repeat_of(rule: Option<&Rule>, start: Local, zone: &ZoneRule) -> Repeat {
    let Some(rule) = rule else { return Repeat::Never };
    let mut r = Rule { interval: rule.interval.max(1), ..*rule };
    let (day, weekday) = (start.day, weekday(start.day));
    let date = DateTime::at(Moment { day, minute: 0 });
    // Programs like to say what follows from the start anyway.
    if r.freq == Freq::Weekly && r.weekdays == 1 << weekday {
        r.weekdays = 0;
    }
    let by_date = r.month_days == 1 << date.day;
    if matches!(r.freq, Freq::Monthly | Freq::Yearly) && by_date {
        r.month_days = 0;
    }
    if r.freq == Freq::Yearly && r.months == 1 << date.month && r.nth == [Nth::default(); 7] {
        r.months = 0;
    }
    if r.weekdays == 0 || r.interval == 1 {
        // It matters only for some days of every second week.
        r.week_start = 0;
    }
    if r.freq == Freq::Daily && r.weekdays != 0 && r.interval == 1 {
        r.freq = Freq::Weekly;
    }
    let until = match r.end {
        End::Never => Until::Never,
        End::Day(d) => Until::Day(d),
        End::Moment(t) => {
            // The last day on which it can still begin.
            let last = zone.to_local(t);
            Until::Day(last.day - Day::from(last.secs < start.secs))
        }
        End::Count(n) => match u16::try_from(n) {
            Ok(n) if n <= MOST_TIMES => Until::Times(n),
            _ => return Repeat::Other,
        },
    };
    if let Until::Day(d) = until {
        r.end = End::Day(d);
    }
    if r.interval > MOST_CYCLES {
        return Repeat::Other;
    }
    let unit = match r.freq {
        Freq::Daily => Unit::Day,
        Freq::Weekly => Unit::Week,
        Freq::Monthly => Unit::Month,
        Freq::Yearly => Unit::Year,
    };
    let spot = match r.nth[0].nth {
        0 => Spot::Date,
        -1 => Spot::Last,
        // Nobody can choose the fifth one.
        1..5 => Spot::Nth,
        _ => return Repeat::Other,
    };
    let repeat = Cycle { unit, every: r.interval, days: r.weekdays, spot, until }.repeat(day);
    // Whatever these words leave out of it makes the two differ.
    if rule_for(repeat, day) == Some(r) { repeat } else { Repeat::Other }
}

fn task_repeat(t: &record::Task<'_>) -> Repeat {
    repeat_of(t.rule.as_ref(), Local { day: t.due.unwrap_or_default(), secs: 0 }, &ZoneRule::UTC)
}

fn moment(l: Local) -> Moment {
    Moment { day: l.day, minute: (l.secs / 60) as u16 }
}

fn local(day: Day, minute: u16) -> Local {
    Local { day: day.saturating_add(i32::from(minute / 1440)), secs: u32::from(minute % 1440) * 60 }
}

fn class_of(m: &store::Meta) -> Class {
    Class { kind: m.kind, category: m.category, private: m.private }
}

impl<'m, F: NorFlash> Organiser<'m, F> {
    /// Make an empty store, over whatever is in the partition.
    ///
    /// # Errors
    /// Those of the flash.
    pub fn format(flash: &mut F, work: &mut StoreWork) -> Result<(), Error> {
        finish(Store::<F>::format(flash, work))
    }

    /// For what it says itself.
    pub(crate) fn set_words(&mut self, words: &'static Strings) {
        self.0.get_mut().words = words;
    }

    /// Read the store. `random` must fill its argument from the hardware
    /// generator; private records depend on it.
    ///
    /// # Errors
    /// [`Error::NotFormatted`] on a new device: [`Organiser::format`] it.
    pub fn mount<const S: usize, const B: usize, const T: usize, const N: usize>(
        flash: F,
        memory: &'m mut Memories<S, B, T, N>,
        random: fn(&mut [u8]),
        words: &'static Strings,
    ) -> Result<(Self, store::Report), Error> {
        let (memory, desk) = memory.parts();
        let (store, report) = finish(Store::mount(flash, memory, 1))?;
        let [a, b] = &mut desk.spans;
        let none = query::Hit { id: 0, kind: Kind::SYSTEM, in_title: false };
        let mut inner = Inner {
            store: Stock::Own(Cell::new(store)),
            writer: Writer { now: 0, random },
            now: 0,
            ms: 0,
            used: 0,
            zone: Zone::Floating,
            here: ZoneRule::UTC,
            words,
            contacts: List::new(&mut desk.contacts, Filter::all(Kind::CONTACT), Order::Name),
            people: View::new(&mut desk.people, Filter::all(Kind::CONTACT)),
            tasks: Rows::new(&mut desk.tasks),
            notes: Rows::new(&mut desk.notes),
            trash: Rows::new(&mut desk.trash),
            empty_at: 0,
            found: &mut desk.found,
            found_len: 0,
            looked: None,
            look_up: Str::new(),
            shown: [None; 4],
            show_done: true,
            spans: [
                Span { first: 0, days: 0, entries: a, len: 0, epoch: None },
                Span { first: 0, days: 0, entries: b, len: 0, epoch: None },
            ],
            names: [[Str::new(); CATEGORIES]; 4],
            named: None,
            read: &mut desk.read,
            sheet: Sheet::new(&mut desk.sheet),
            open: None,
            last: &mut desk.last,
            gone: None,
            fresh: [(0, 0); 4],
            scratch: Bench { all: &mut desk.scratch, coded: None },
            page: [0; BODY],
            search: Search { what: Str::new(), find: None, hits: [none; HITS], len: 0 },
            next: None,
            rung: 0,
            ringing: None,
            snoozed: None,
            kept: KeptAlarms::NONE,
            problem: None,
            tidy: true,
            wipe_at: 0,
            swept: None,
            walk: None,
        };
        inner.read_names();
        Ok((Self(RefCell::new(inner)), report))
    }

    /// Lets computers sync: moves the store into `place`, where a session can
    /// reach it too. Whoever has a line to a computer gives it to the
    /// [`Session`], in a task of the same thread. Without this call the
    /// device has no sync, and the screens do not offer it.
    #[must_use]
    pub fn share(self, place: &'m mut Option<Shared<'m, F>>) -> (Self, Session<'m, F>) {
        let inner = self.0.into_inner();
        let shared: &'m Shared<'m, F> = match inner.store {
            Stock::Own(store) => place.insert(Shared::new(store)),
            Stock::Shared(shared) => shared,
        };
        let session = Session::new(shared, inner.writer.random);
        (Self(RefCell::new(Inner { store: Stock::Shared(shared), ..inner })), session)
    }

    /// The time in seconds since 1970 or 0 if nobody knows it, the owner's
    /// zone, and milliseconds since the start. Call it before each event.
    ///
    /// What is written without a clock has no time, also not later: only the
    /// next change gives it one.
    pub fn set_time(&mut self, now: i64, zone: Zone, ms: u64) {
        let s = self.0.get_mut();
        // A clock that stands in 1970 has only counted since the start.
        let now = if now < FIRST_YEAR { 0 } else { now };
        // What should have rung while the device was off is over. And when a
        // clock that was wrong is put back, what comes until then has not rung;
        // after a small step nothing rings twice.
        if s.now == 0 || now != 0 && now < s.rung - crate::clocks::LATE {
            (s.rung, s.next) = (now, None);
        }
        (s.now, s.ms, s.writer.now) = (now, ms, u32::try_from(now).unwrap_or(0));
        if s.zone != zone {
            (s.zone, s.here) = (zone, zone.rule(&ZoneRule::UTC));
            s.spans.iter_mut().for_each(|s| s.epoch = None);
            s.next = None;
            // What the change has put into the past does not ring now.
            s.rung = now;
        }
        if let Stock::Shared(shared) = s.store {
            shared.set_time(s.writer.now, s.here);
        }
    }

    /// What a session with a computer shares, if the device has the sync.
    pub(crate) fn shared(&self) -> Option<&'m Shared<'m, F>> {
        match self.0.borrow().store {
            Stock::Shared(shared) => Some(shared),
            Stock::Own(_) => None,
        }
    }

    pub(crate) fn random(&self) -> fn(&mut [u8]) {
        self.0.borrow().writer.random
    }

    /// A computer.
    pub(crate) fn partner(&self, i: usize) -> Option<Computer> {
        let s = self.0.borrow();
        let all = s.store.with(|st| finish(Partners::load(st))).ok()?;
        all.iter().nth(i).map(|p| Computer {
            id: p.computer,
            name: p.name.as_str().into(),
            paired: day_of(p.paired, s.here),
            last: day_of(p.last, s.here),
        })
    }

    /// False if it could not be stored: the computer may still sync.
    pub(crate) fn remove_partner(&mut self, id: &[u8; 16]) -> bool {
        let s = self.0.get_mut();
        let done = s.store.with(|st| finish(Partners::remove(st, id, &mut s.writer)));
        s.note(done).is_some()
    }

    /// One short piece of waiting work.
    pub fn work(&mut self) -> Work {
        let s = self.0.get_mut();
        s.notice_edits();
        if s.open.is_some_and(|o| o.since.is_some_and(|t| s.ms.saturating_sub(t) >= SAVE_AFTER_MS)) {
            s.save();
            return Work::More;
        }
        if s.store.is_emptying() && s.ms >= s.empty_at {
            return if s.empty_on() { Work::More } else { Work::Changed };
        }
        if s.search.find.is_some() {
            return if s.search_on(1) { Work::Changed } else { Work::More };
        }
        // What was made private or deleted should not lie about in the clear
        // until the device has nothing to do.
        if s.store.remains() == Remains::Left && s.ms >= s.wipe_at {
            let more = s.store.wipe_some().unwrap_or(false);
            if !more && s.store.remains() == Remains::Left {
                (s.wipe_at, s.tidy) = (s.ms + WIPE_AGAIN_MS, true);
            }
            return Work::More;
        }
        // Both move records about, and a computer may be reading the list.
        if s.ms.saturating_sub(s.used) >= TIDY_AFTER_MS && !s.store.is_visited() {
            if s.sweep() {
                return Work::More;
            }
            if s.tidy {
                // An error shows itself again when something is to be stored.
                s.tidy = s.store.tidy().unwrap_or(false);
                return Work::More;
            }
        }
        Work::Idle
    }

    /// Whether old copies of what is private now, or deleted, are still in
    /// flash. Then [`Organiser::work`] is wanted before the device sleeps, and
    /// nobody may be told yet that something is erased.
    #[must_use]
    pub fn has_remains(&self) -> bool {
        self.0.borrow().store.remains() == Remains::Left
    }

    /// Stores what is typed. Call it before the device sleeps or switches off.
    ///
    /// # Errors
    /// The text stays in memory, and the next call tries again.
    pub fn save(&mut self) -> Result<(), Error> {
        let s = self.0.get_mut();
        s.notice_edits();
        s.problem = None;
        s.save();
        s.problem.take().map_or(Ok(()), Err)
    }

    /// What went wrong since the last call: the owner should hear of a full
    /// store or bad flash.
    pub fn problem(&mut self) -> Option<Error> {
        self.0.get_mut().problem.take()
    }

    /// True once when an alarm has become due; [`Agenda::alarm`] then says
    /// which.
    pub fn rings(&mut self) -> bool {
        self.0.get_mut().rings()
    }

    /// The next moment at which something has to ring, for the wake-up timer.
    pub fn next_alarm(&self) -> Option<i64> {
        self.0.borrow_mut().coming().map(|a| a.at)
    }

    /// Something rings, and nobody has answered yet.
    #[must_use]
    pub fn is_ringing(&self) -> bool {
        self.0.borrow().ringing.is_some()
    }

    /// A contact as a file for other programs, and its name. `None` if it is
    /// not there, or locked.
    pub(crate) fn contact_file(&mut self, id: u32) -> Option<(Str<48>, &[u8])> {
        self.0.get_mut().contact_file(id)
    }

    /// Opens private records with the key that the vault gives.
    ///
    /// # Errors
    /// [`Error::WrongKey`] if the store was closed with another.
    pub fn unlock(&mut self, key: &[u8; 32]) -> Result<(), Error> {
        let s = self.0.get_mut();
        s.store.unlock(key, &mut s.writer)?;
        s.kept.forget();
        // What was looked for while they were locked may be in them.
        s.search.what = Str::new();
        Ok(())
    }

    /// Forgets the key and everything read with it. Private alarms of the
    /// next weeks still ring, without their names.
    pub fn lock(&mut self) {
        if let Some(shared) = self.shared() {
            shared.lock();
        }
        let s = self.0.get_mut();
        s.settle();
        if s.open.is_none_or(|o| o.private) {
            s.open = None;
            s.sheet.wipe();
        }
        // Also what is no longer offered to be undone.
        if s.gone.is_none_or(|g| g.1.private) {
            s.gone = None;
            s.last.zeroize();
        }
        if !s.store.is_locked() {
            s.kept = s.store.with(|st| finish(KeptAlarms::lock(st, s.now, s.here, s.read))).0;
        }
        s.scratch.wipe();
        s.page.zeroize();
        s.search.what = Str::new();
        (s.search.find, s.search.len) = (None, 0);
    }

    // -- records of other parts -------------------------------------------------

    /// Each record of this kind that is not in the trash: its id and its
    /// start, which is all that a list needs.
    fn each(&self, kind: Kind, mut f: impl FnMut(u32, &[u8])) {
        let s = &mut *self.0.borrow_mut();
        let mut n = 0;
        while let Some(l) = s.store.nth(n) {
            n += 1;
            if !l.record || l.deleted || l.kind != kind {
                continue;
            }
            if let Ok((_, start, _)) = s.store.peek(l.id, &mut s.page) {
                f(l.id, start);
            }
        }
    }

    /// A whole record of this kind.
    fn whole<T>(&self, kind: Kind, id: u32, f: impl FnOnce(&[u8]) -> T) -> Option<T> {
        let s = &mut *self.0.borrow_mut();
        let (meta, content) = s.store.read(id, s.read).ok()?;
        (meta.kind == kind).then(|| f(content))
    }

    /// Stores what `write` puts into its argument, as a new record for 0.
    /// Returns the id.
    fn put(&mut self, kind: Kind, id: u32, write: impl FnOnce(&mut [u8]) -> Option<usize>) -> Option<u32> {
        let len = write(&mut self.0.get_mut().scratch.write[..])?;
        self.put_written(kind, id, len)
    }

    /// The same with the first bytes of `scratch.write`.
    fn put_written(&mut self, kind: Kind, id: u32, len: usize) -> Option<u32> {
        let s = self.0.get_mut();
        let (class, content) = (Class::new(kind), s.scratch.write.get(..len)?);
        let done = match id {
            0 => s.store.add(class, content, &mut s.writer),
            id => s.store.put(id, class, content, &mut s.writer).map(|()| id),
        };
        s.note(done)
    }

    /// Each entry of the vault.
    pub(crate) fn each_sealed(&self, f: impl FnMut(u32, &[u8])) {
        self.each(SEALED, f);
    }

    pub(crate) fn sealed<T>(&self, id: u32, f: impl FnOnce(&[u8]) -> T) -> Option<T> {
        self.whole(SEALED, id, f)
    }

    /// The same with room for opening it, as much as the entry has bytes. The
    /// vault borrows it from the changes to events, which rest meanwhile.
    pub(crate) fn open_sealed<T>(&self, id: u32, f: impl FnOnce(&[u8], &mut [u8]) -> T) -> Option<T> {
        let s = &mut *self.0.borrow_mut();
        let (_, content) = s.store.read(id, s.read).ok().filter(|r| r.0.kind == SEALED)?;
        let room = Lent(s.scratch.read.get_mut(..content.len())?);
        Some(f(content, room.0))
    }

    /// Stores what `f` makes of the entry with this id, or a new one for 0.
    /// Nothing changes if `f` fails; `None` if the flash does.
    pub(crate) fn rewrite_sealed<E>(
        &mut self,
        id: u32,
        f: impl FnOnce(Rewrite<'_>) -> Result<usize, E>,
    ) -> Result<Option<u32>, E> {
        let s = self.0.get_mut();
        let was = if id == 0 { None } else { s.store.read(id, s.read).ok() };
        let was = was.filter(|r| r.0.kind == SEALED).map(|r| r.1);
        let Scratch { read, other, write, .. } = &mut *s.scratch;
        let (old, new) = (Lent(read), Lent(&mut other[..MAX_ENTRY]));
        let len = f(Rewrite { was, old: old.0, new: new.0, out: write })?;
        drop((old, new));
        Ok(self.put_written(SEALED, id, len))
    }

    pub(crate) fn put_sealed(&mut self, id: u32, write: impl FnOnce(&mut [u8]) -> Option<usize>) -> Option<u32> {
        self.put(SEALED, id, write)
    }

    /// Another number whenever the trash is another.
    pub(crate) fn trash_epoch(&self) -> u32 {
        self.0.borrow().store.epoch_of_trash()
    }

    /// When the `i`th thing in the trash came there; `None` if nobody knew.
    pub(crate) fn thrown_when(&self, i: usize) -> Option<Moment> {
        let s = &mut *self.0.borrow_mut();
        let id = *s.seen_trash().get(i)?;
        let at = s.store.meta(id).ok()?.trashed.filter(|at| *at != 0)?;
        Some(moment(s.here.to_local(at.into())))
    }

    /// The trash is no place for secrets: this deletes for good, and only
    /// what is in memory can bring it back.
    pub(crate) fn trash_sealed(&mut self, id: u32) {
        self.0.get_mut().delete(id);
    }

    pub(crate) fn restore_sealed(&mut self, id: u32) {
        self.0.get_mut().restore(id);
    }

    /// Events, contacts, tasks and notes that are neither private nor in the
    /// trash: what a backup says about itself without a PIN.
    pub(crate) fn counts(&self) -> [u16; 4] {
        const KINDS: [Kind; 4] = [Kind::EVENT, Kind::CONTACT, Kind::TASK, Kind::NOTE];
        let s = &mut *self.0.borrow_mut();
        let mut all = [0u16; 4];
        for l in (0..).map_while(|n| s.store.nth(n)).filter(|l| l.record && !l.deleted && !l.private) {
            if let Some(n) = KINDS.iter().position(|k| *k == l.kind).and_then(|i| all.get_mut(i)) {
                *n = n.saturating_add(1);
            }
        }
        all
    }

    /// The paired computers are others now, or know of things that are not here
    /// any more: they have to be paired again. With `sealed`, what another lock
    /// has closed goes as well, so that the one of this device can be used.
    pub(crate) fn clear_for_another(&mut self, sealed: bool) {
        if sealed {
            self.erase_locked();
        }
        let s = self.0.get_mut();
        for id in [Some(store::PARTNERS_ID), sealed.then_some(store::KEY_CHECK_ID)].into_iter().flatten() {
            let done = s.store.delete(id, &mut s.writer);
            s.note(done);
        }
    }

    /// How much [`Organiser::erase_locked`] would delete now.
    pub(crate) fn locked_things(&self) -> Loss {
        let s = &mut *self.0.borrow_mut();
        let mut found = Loss { paired: s.store.meta(store::PARTNERS_ID).is_ok_and(|m| !m.deleted), ..Loss::default() };
        for l in (0..).map_while(|n| s.store.nth(n)).filter(is_locked_away) {
            let n = if l.kind == SEALED { &mut found.secrets } else { &mut found.private };
            *n = n.saturating_add(1);
        }
        found
    }

    /// Deletes the vault and all private records, also those in the trash,
    /// and the keys of the paired computers, which would get what is left.
    /// They need no key for that. The bytes themselves are gone once
    /// [`Organiser::has_remains`] says so.
    pub(crate) fn erase_locked(&mut self) {
        let s = self.0.get_mut();
        s.gone = None;
        s.last.zeroize();
        // Not in the list below: it is none of the owner's records.
        let done = s.store.delete(store::PARTNERS_ID, &mut s.writer);
        s.note(done);
        // Deleting one moves others to another place in the list, so that one
        // pass may miss some.
        let mut found = true;
        while core::mem::take(&mut found) {
            let mut n = 0;
            while let Some(l) = s.store.nth(n) {
                n += 1;
                if is_locked_away(&l) {
                    let done = s.store.delete(l.id, &mut s.writer);
                    found |= s.note(done).is_some();
                }
            }
        }
        s.wipe_at = 0;
    }

    #[must_use]
    pub fn is_locked(&self) -> bool {
        self.0.borrow().store.is_locked()
    }

    /// Kilobytes left and in all, for the storage page.
    #[must_use]
    pub fn space(&self) -> (u32, u32) {
        self.0.borrow().store.space()
    }

    /// The contact with this number, for calls and text messages.
    #[must_use]
    pub fn whose(&self, number: &str) -> Option<(u32, Str<48>)> {
        let s = &mut *self.0.borrow_mut();
        s.settle();
        let mut who = WhoIs::new(number);
        while matches!(s.store.with(|st| finish(who.step(st, s.read))), Ok(Step::More | Step::Item(()))) {}
        let id = who.found()?.1;
        Some((id, s.contact(id)?.0.name))
    }

    /// Another number whenever [`whose`](Self::whose) may answer otherwise.
    #[cfg(feature = "cellular")]
    pub(crate) fn contacts_state(&self) -> u32 {
        let s = self.0.borrow();
        s.store.epoch_of(Kind::CONTACT) << 1 | u32::from(s.store.is_locked())
    }

    /// The mesh address in a contact, as it was typed.
    #[must_use]
    pub fn mesh_of(&self, id: u32) -> Option<Str<72>> {
        self.0.borrow_mut().contact(id).map(|c| c.1).filter(|m| !m.is_empty())
    }

    /// How many of a kind a file may have, and how many are private.
    pub(crate) fn open_and_private(&self, kind: Kind) -> (u16, u16) {
        let s = self.0.borrow();
        let all = (0..).map_while(|n| s.store.nth(n)).filter(|l| l.record && !l.deleted && l.kind == kind);
        all.fold((0u16, 0u16), |(open, private), l| match l.private {
            true => (open, private.saturating_add(1)),
            false => (open.saturating_add(1), private),
        })
    }

    /// A computer is reading or changing the records now.
    pub(crate) fn is_visited(&self) -> bool {
        self.0.borrow().store.is_visited()
    }

    /// The store with what writing to it needs, and the owner's zone: for
    /// [`crate::exchange`], which comes back soon and wants to find the records
    /// where they were.
    pub(crate) fn lend<T>(&mut self, f: impl FnOnce(&mut Store<'m, F>, &mut Writer, ZoneRule) -> T) -> T {
        let s = self.0.get_mut();
        s.settle();
        // Whoever has it may change anything.
        s.open = None;
        (s.next, s.tidy, s.used) = (None, true, s.ms);
        let Inner { store, writer, here, .. } = s;
        store.with(|store| f(store, writer, *here))
    }

    /// The store itself, for sync, import and backup.
    pub fn store(&mut self) -> impl DerefMut<Target = Store<'m, F>> {
        let s = self.0.get_mut();
        s.settle();
        // Whoever has it may change anything.
        s.open = None;
        (s.next, s.tidy) = (None, true);
        s.store.get()
    }
}

impl<F: NorFlash> Inner<'_, F> {
    /// Reads the categories if they are not those in memory.
    fn read_names(&mut self) {
        let epoch = Some(self.store.epoch_of(Kind::SYSTEM));
        if self.named == epoch {
            return;
        }
        for (what, names) in KINDS.into_iter().zip(&mut self.names) {
            for (i, to) in names.iter_mut().enumerate() {
                let number = u8::try_from(i + 1).unwrap_or(1);
                *to = self.store.category_name_of(kind_of(what), number, &mut self.page).unwrap_or("").into();
            }
        }
        self.named = epoch;
    }

    /// Keeps what went wrong for the owner. What is only not there is not
    /// worth a word.
    fn note<T>(&mut self, r: Result<T, Error>) -> Option<T> {
        self.tidy = true;
        match r {
            Ok(t) => return Some(t),
            Err(Error::NotFound | Error::Locked) => {}
            Err(e) => self.problem = Some(e),
        }
        None
    }

    // The open record.

    /// The sheet is changed by the screens directly, so that this looks for
    /// changes whenever something else happens.
    fn notice_edits(&mut self) {
        if let Some(o) = &mut self.open
            && o.since.is_none()
            && o.stored != self.sheet.edits
        {
            o.since = Some(self.ms);
        }
    }

    fn save(&mut self) {
        let Some(o) = self.open.filter(|o| o.stored != self.sheet.edits) else { return };
        let done = (|| {
            let (meta, content) = self.store.read(o.id, self.read)?;
            let texts = core::array::from_fn(|i| self.sheet.get(i));
            let new = with_texts(o.kind, content, texts, &mut self.scratch.write)?;
            let class = class_of(&meta);
            if meta.change != o.change {
                // A computer was faster by less than a second. The letters just
                // typed count, and what came goes where it can be found.
                match self.store.replace(o.id, class, new, true, 0, &mut self.writer) {
                    Err(Error::Full(_)) => {}
                    r => {
                        self.store.say_kept();
                        return r;
                    }
                }
            }
            self.store.put(o.id, class, new, &mut self.writer)
        })();
        let change = self.store.meta(o.id).map_or(o.change, |m| m.change);
        self.open = Some(match done {
            // Deleted meanwhile: there is nothing to store any more.
            Ok(()) | Err(Error::NotFound) => {
                let epoch = self.store.epoch();
                Open { change, epoch, stored: self.sheet.edits, since: None, failed: None, ..o }
            }
            Err(_) => {
                let failed = Some((self.store.epoch(), self.sheet.edits));
                Open { since: Some(self.ms + RETRY_AFTER_MS), failed, ..o }
            }
        });
        self.note(done);
    }

    /// Whatever shows titles from the store wants them as they are now.
    fn settle(&mut self) {
        self.used = self.ms;
        self.notice_edits();
        // What has just failed would fail again, for every row of a list.
        let now = (self.store.epoch(), self.sheet.edits);
        if self.open.is_some_and(|o| o.failed != Some(now)) {
            self.save();
        }
    }

    fn open(&mut self, kind: Kind, id: u32) -> Option<()> {
        self.used = self.ms;
        self.notice_edits();
        if let Some(o) = self.open.filter(|o| (o.id, o.kind) == (id, kind))
            && (o.stored != self.sheet.edits || !self.has_newer(o))
        {
            return Some(());
        }
        self.save();
        if self.open.is_some_and(|o| o.stored != self.sheet.edits) {
            // Not stored, so it must not be forgotten either.
            return None;
        }
        self.open = None;
        let (meta, content) = self.store.read(id, self.read).ok().filter(|r| r.0.kind == kind)?;
        self.sheet.fill(texts_of(kind, content)?).then_some(())?;
        self.open = Some(Open {
            id,
            kind,
            private: meta.private,
            change: meta.change,
            epoch: self.store.epoch(),
            stored: self.sheet.edits,
            since: None,
            failed: None,
        });
        Some(())
    }

    /// Whether the store has another version of the open record than the
    /// sheet, or none any more.
    fn has_newer(&mut self, o: Open) -> bool {
        let epoch = self.store.epoch();
        if epoch == o.epoch {
            return false;
        }
        let same = self.store.meta(o.id).is_ok_and(|m| m.change == o.change);
        if same {
            self.open = Some(Open { epoch, ..o });
        }
        !same
    }

    // Records.

    /// The start of a record, in `page`; its texts may be cut.
    fn peek(&mut self, id: u32, kind: Kind) -> Option<(store::Meta, usize)> {
        if self.open.is_some_and(|o| o.id == id) {
            self.settle();
        }
        let (meta, content, _) = self.store.peek(id, &mut self.page).ok()?;
        (meta.kind == kind).then_some((meta, content.len()))
    }

    /// Reads a record, lets `change` write another of it, and stores that.
    fn change(&mut self, id: u32, change: impl FnOnce(&[u8], &mut [u8]) -> Result<usize, Error>) {
        self.settle();
        let done = (|| {
            let (meta, content) = self.store.read(id, self.read)?;
            let len = change(content, &mut self.scratch.write[..])?;
            let new = self.scratch.write.get(..len).unwrap_or(&[]);
            self.store.put(id, class_of(&meta), new, &mut self.writer)
        })();
        self.note(done);
    }

    /// Stores what is in `scratch.write` as a new record.
    fn add(&mut self, class: Class, len: usize) -> u32 {
        let done = self.store.add(class, self.scratch.write.get(..len).unwrap_or(&[]), &mut self.writer);
        self.note(done).unwrap_or(0)
    }

    fn set_category(&mut self, id: u32, i: Option<u8>) {
        self.settle();
        let number = i.map_or(0, |i| i.saturating_add(1));
        let done = self.store.set_category(id, number, &mut self.writer);
        self.note(done);
    }

    fn trash(&mut self, id: u32) {
        self.settle();
        self.gone = None;
        let done = self.store.meta(id).and_then(|m| {
            if m.kind == Kind::EVENT {
                self.store.with(|st| finish(trash_event(st, id, &mut self.scratch, &mut self.writer)))
            } else {
                self.store.trash(id, &[], &mut self.writer)
            }
        });
        self.note(done);
        self.forget(id);
    }

    /// Deletes for good, except for what `last` keeps.
    fn delete(&mut self, id: u32) {
        self.settle();
        self.gone = None;
        let done = self.store.read(id, self.last).map(|(m, c)| (class_of(&m), c.len()));
        let Some((class, len)) = self.note(done) else { return };
        let done = self.store.delete(id, &mut self.writer);
        if self.note(done).is_some() {
            self.gone = Some((id, class, len));
        }
        self.forget(id);
    }

    /// The open record is no longer there.
    fn forget(&mut self, id: u32) {
        if self.open.is_some_and(|o| o.id == id) {
            self.open = None;
        }
    }

    /// False if it stays where it is.
    fn restore(&mut self, id: u32) -> bool {
        let done = if let Some((_, class, len)) = self.gone.take_if(|g| g.0 == id) {
            let content = self.last.get(..len).unwrap_or(&[]);
            self.store.put(id, class, content, &mut self.writer)
        } else {
            self.store.meta(id).and_then(|m| {
                if m.kind == Kind::EVENT {
                    self.store.with(|st| finish(restore_event(st, id, &mut self.scratch, &mut self.writer)))
                } else {
                    self.store.restore(id, &mut self.writer)
                }
            })
        };
        self.note(done).is_some()
    }

    /// The list of the trash.
    fn list_trash(&mut self) {
        let epoch = self.store.epoch_of_trash();
        if self.trash.made.is_some_and(|m| m.0 == epoch) {
            return;
        }
        let mut list = List::new(self.trash.ids, Filter::trash(), Order::Trashed);
        while !matches!(list.step(&self.store.look()), Step::Done) {}
        self.trash.len = list.ids().len();
        self.trash.made = Some((epoch, Filter::trash()));
    }

    fn thrown(&mut self, id: u32) -> Option<Thrown> {
        let meta = self.store.meta(id).ok()?;
        let what = match meta.kind {
            Kind::EVENT => Waste::Event,
            Kind::CONTACT => Waste::Contact,
            Kind::TASK => Waste::Task,
            Kind::NOTE => Waste::Note,
            Kind::PROGRAM => Waste::Program,
            _ => return None,
        };
        let at = meta.trashed?;
        // Days of the calendar, as an owner counts them; `sweep` waits at least
        // as long.
        let since = (at != 0).then(|| {
            let day = |t: i64| self.here.to_local(t).day;
            let days = day(self.now).saturating_sub(day(at.into()));
            (moment(self.here.to_local(at.into())), (TRASH_DAYS as i32 - days).clamp(0, 30) as u8)
        });
        // A private one cannot be read while those are locked.
        let title = self.store.peek_trash(id, &mut self.page).ok().and_then(|(_, content, _)| {
            Some(match what {
                Waste::Event => record::Event::decode(content).ok()?.title.into(),
                Waste::Contact => {
                    record::Contact::decode(content).ok().map(|c| sort_name(c.given, c.family, c.company))?
                }
                Waste::Task => record::Task::decode(content).ok()?.title.into(),
                Waste::Note => record::Note::decode(content).ok()?.title().into(),
                Waste::Program => crate::rune::name_in(content)?.into(),
                // Those are no records.
                Waste::File | Waste::Folder | Waste::Picture | Waste::Recording | Waste::Song => return None,
            })
        });
        // An old version of something public is sealed too. As long as it cannot
        // be read, it stands there as what it is; then as what it will be.
        let private = meta.private && (title.is_none() || self.store.comes_back_private(id).unwrap_or(true));
        Some(Thrown { what, id, title: title.unwrap_or_default(), private, since })
    }

    /// For good, unless it was brought back in the meantime.
    fn drop_thrown(&mut self, id: u32) -> bool {
        let done = match self.store.meta(id) {
            Ok(m) if m.trashed.is_some() => self.store.delete(id, &mut self.writer),
            Ok(_) | Err(Error::NotFound) => Ok(()),
            Err(e) => Err(e),
        };
        self.note(done).is_some()
    }

    /// The next one. True if there are more.
    fn empty_on(&mut self) -> bool {
        let more = self.store.empty_on(&mut self.writer);
        let done = self.note(more);
        if done.is_none() {
            // What cannot be deleted shows up again. Without this it would be
            // tried again and again, and nobody could see it.
            self.empty_at = self.ms + RETRY_AFTER_MS;
            let _ = self.store.stop_emptying(&mut self.writer);
        }
        done == Some(true)
    }

    /// The trash, but not while it is being emptied: then it counts as empty.
    fn seen_trash(&mut self) -> &[u32] {
        if self.store.is_emptying() {
            return &[];
        }
        self.list_trash();
        self.trash.all()
    }

    /// Deletes for good what has been in the trash for too long. True if
    /// there may be more. Without a clock nothing is too old.
    fn sweep(&mut self) -> bool {
        let now = self.writer.now;
        if now == 0 || self.swept == Some((self.store.epoch_of_trash(), now / DAY as u32)) {
            return false;
        }
        let before = now.saturating_sub(TRASH_DAYS * DAY as u32);
        let more = self.store.empty_trash(before, &mut self.writer).unwrap_or(false);
        if !more {
            self.swept = Some((self.store.epoch_of_trash(), now / DAY as u32));
        }
        more
    }

    fn category(&mut self, what: Record, number: u8) -> Str<24> {
        self.read_names();
        let i = usize::from(number).checked_sub(1);
        i.and_then(|i| self.names[what as usize].get(i)).copied().unwrap_or_default()
    }

    fn name_category(&mut self, what: Record, i: u8, name: &str) -> bool {
        if usize::from(i) >= CATEGORIES {
            return false;
        }
        let done = self.store.set_category_name_of(kind_of(what), i + 1, name, &mut self.writer);
        self.note(done).is_some()
    }

    /// A number for a new category. One whose name was deleted still stands
    /// in the records it had, which must not turn up in the new one: it is
    /// used only if there is no other, and taken off them first.
    fn free_category(&mut self, what: Record) -> Option<u8> {
        self.settle();
        let kind = kind_of(what);
        let nameless = |s: &mut Self, i: &u8| s.category(what, i + 1).is_empty();
        let all = 0..CATEGORIES as u8;
        for i in all.clone() {
            let of = Filter { category: Some(i + 1), ..Filter::all(kind) };
            if nameless(self, &i) && self.first(of).is_none() && self.first(Filter { trash: true, ..of }).is_none() {
                return Some(i);
            }
        }
        let i = all.into_iter().find(|i| nameless(self, i))?;
        while let Some(id) = self.first(Filter { category: Some(i + 1), ..Filter::all(kind) }) {
            let done = self.store.set_category(id, 0, &mut self.writer);
            self.note(done)?;
        }
        Some(i)
    }

    /// Any record that a filter lets through.
    fn first(&self, filter: Filter) -> Option<u32> {
        let mut id = [0];
        let mut list = List::new(&mut id, filter, Order::Newest);
        while !matches!(list.step(&self.store.look()), Step::Done) {}
        list.ids().first().copied()
    }

    /// The day on the owner's calendar, if the time is known.
    fn today(&self) -> Option<Day> {
        (self.now != 0).then(|| self.here.to_local(self.now).day)
    }

    fn filter(&self, what: Record) -> Filter {
        let category = self.shown[what as usize].map(|i| i + 1);
        Filter { category, ..Filter::all(kind_of(what)) }
    }

    // Calendar.

    /// The span with this day.
    fn span(&mut self, day: Day) -> &Span<'_> {
        self.settle();
        let epoch = self.store.epoch_of(Kind::EVENT);
        if !self.spans[0].covers(day, epoch) {
            // The one used last comes first; the other one goes.
            self.spans.swap(0, 1);
            if !self.spans[0].covers(day, epoch) {
                self.make_span(day);
            }
        }
        &self.spans[0]
    }

    fn make_span(&mut self, day: Day) {
        let first = day.saturating_sub(BEFORE);
        let category = self.shown[Record::Event as usize].map(|i| i + 1);
        let mut agenda = query::Agenda::days(first, SPAN, self.here, category);
        let span = &mut self.spans[0];
        let mut sorted = Sorted::new(span.entries);
        loop {
            match self.store.with(|st| finish(agenda.step(st, &mut self.read[..]))) {
                Ok(Step::Item(o)) => entries(&o, first, &self.here, |e| sorted.push(e)),
                Ok(Step::More) => {}
                Ok(Step::Done | Step::Stale) => break,
                Err(e) => {
                    self.problem = Some(e);
                    break;
                }
            }
        }
        let len = sorted.as_slice().len();
        // The day that did not fit whole is left to the next span, unless it
        // is the one that is wanted.
        let end = sorted.cut.then(|| sorted.as_slice().last().map_or(0, |e| i32::from(e.day)));
        span.days = end.unwrap_or(SPAN).max(day - first + 1);
        (span.first, span.len, span.epoch) = (first, len, Some(self.store.epoch_of(Kind::EVENT)));
    }

    fn next_busy(&mut self, day: Day) -> Option<Day> {
        let (mut at, end) = (day, day.saturating_add(400));
        while at < end {
            let span = self.span(at);
            let after = span.first.saturating_add(span.days);
            if let Some(d) = span.from(at).first().map(|e| span.first + i32::from(e.day)).filter(|d| *d < after) {
                return Some(d);
            }
            at = after;
        }
        None
    }

    fn last_busy(&mut self, day: Day) -> Option<Day> {
        let end = day.saturating_sub(366);
        let mut at = day.saturating_sub(1);
        while at > end {
            let epoch = self.store.epoch_of(Kind::EVENT);
            if !self.spans.iter().any(|s| s.covers(at, epoch)) {
                // Going back needs a span that ends here, not one that begins.
                self.settle();
                self.spans.swap(0, 1);
                self.make_span(at.saturating_sub(SPAN - BEFORE - 1));
            }
            let span = self.span(at);
            let all = span.entries.get(..span.len).unwrap_or(&[]);
            let n = all.partition_point(|e| i32::from(e.day) <= at - span.first);
            if let Some(e) = n.checked_sub(1).and_then(|n| all.get(n)) {
                return Some(span.first + i32::from(e.day)).filter(|d| *d > end);
            }
            at = span.first.saturating_sub(1);
        }
        None
    }

    fn times(&mut self, id: u32) -> Option<Times> {
        let (_, len) = self.peek(id, Kind::EVENT)?;
        let e = record::Event::decode(self.page.get(..len)?).ok()?;
        Some(times_of(&e, &self.here))
    }

    /// The day that names what a repeating event is on `day`: the one on
    /// which it starts, in its own zone. One that reaches in from the day
    /// before counts only if there is no other.
    fn happens(&mut self, id: u32, day: Day) -> Option<i32> {
        self.settle();
        let mut find = query::Agenda::days(day, 1, self.here, None);
        let mut found = None;
        loop {
            match self.store.with(|st| finish(find.step(st, self.read))).ok()? {
                Step::Item(o) if o.id == id && o.repeats => {
                    if self.here.to_local(o.start).day == day {
                        return Some(o.day);
                    }
                    found = Some(o.day);
                }
                Step::Done | Step::Stale => return found,
                _ => {}
            }
        }
    }

    fn take_out(&mut self, id: u32, day: Day) -> Option<u32> {
        let day = self.happens(id, day)?;
        let done = self.store.read(id, self.read).and_then(|(_, content)| {
            let mut e = record::Event::decode(content)?;
            e.start.day = day;
            self.store.with(|st| finish(change_occurrence(st, id, day, &e, &mut self.scratch, &mut self.writer)))
        });
        self.note(done)
    }

    fn split(&mut self, id: u32, day: Day) -> Option<u32> {
        let day = self.happens(id, day)?;
        let done = self.store.with(|st| finish(split_series(st, id, day, &mut self.scratch, &mut self.writer)));
        // The owner hears of it from the page.
        if matches!(done, Err(store::Error::NotFound)) { None } else { self.note(done) }
    }

    fn leave_out(&mut self, id: u32, day: Day) {
        let Some(day) = self.happens(id, day) else { return };
        // To take it back, the whole series is put back.
        let done = self.store.read(id, self.last).map(|(m, c)| (class_of(&m), c.len()));
        self.gone = self.note(done).map(|(class, len)| (id, class, len));
        let done = self.store.with(|st| finish(remove_occurrence(st, id, day, &mut self.scratch, &mut self.writer)));
        self.note(done);
    }

    // Alarms.

    fn coming(&mut self) -> Option<query::Alarm> {
        let epoch = self.store.epoch_of(Kind::EVENT).wrapping_add(self.store.epoch_of(Kind::TASK));
        if self.next.is_none_or(|n| n.0 != epoch) {
            let mut ringing = Ringing::new(self.rung, self.now + ALARM_DAYS * DAY, self.here);
            let mut next: Option<query::Alarm> = None;
            loop {
                match self.store.with(|st| finish(ringing.step(st, &mut self.read[..]))) {
                    Ok(Step::Item(a)) => next = Some(next.map_or(a, |n| n.min(a))),
                    Ok(Step::More) => {}
                    Ok(Step::Done | Step::Stale) => break,
                    Err(e) => {
                        self.problem = Some(e);
                        break;
                    }
                }
            }
            if let Some(k) = self.kept.after(&self.store.look(), self.rung).next() {
                let kept = query::Alarm { at: k.at, start: k.at, id: k.id, day: 0 };
                next = Some(next.map_or(kept, |n| n.min(kept)));
            }
            self.next = Some((epoch, next));
        }
        let next = self.next.and_then(|n| n.1);
        match (next, self.snoozed) {
            (Some(a), Some(b)) => Some(if b.at <= a.at { b } else { a }),
            (a, b) => a.or(b),
        }
    }

    fn rings(&mut self) -> bool {
        let Some(a) = self.coming().filter(|a| a.at <= self.now) else { return false };
        if self.snoozed == Some(a) {
            self.snoozed = None;
        } else {
            (self.rung, self.next) = (a.at, None);
        }
        self.ringing = Some(a);
        true
    }

    fn alarm(&mut self) -> Option<Alarm> {
        self.settle();
        let a = match self.ringing {
            Some(a) => a,
            None => self.coming()?,
        };
        let mut out = Alarm { at: DateTime::at(moment(self.here.to_local(a.at))), ..Alarm::default() };
        match self.store.peek(a.id, &mut self.page) {
            Ok((meta, c, _)) if meta.kind == Kind::TASK => {
                let t = record::Task::decode(c).ok()?;
                (out.title, out.note) = (t.title.into(), t.notes.into());
            }
            Ok((_, c, _)) => {
                let e = record::Event::decode(c).ok()?;
                (out.title, out.note) = (e.title.into(), if e.place.is_empty() { e.notes } else { e.place }.into());
                if a.start != a.at {
                    let start = moment(self.here.to_local(a.start));
                    out.more = text!("{} {}", self.words.starts_at, clock(start.minute));
                }
            }
            Err(_) => out.title = self.words.private_note.into(),
        }
        Some(out)
    }

    // Contacts.

    /// The contact as a file, and its name.
    fn contact_file(&mut self, id: u32) -> Option<(Str<48>, &[u8])> {
        self.settle();
        let (meta, content) = self.store.read(id, self.read).ok().filter(|r| r.0.kind == Kind::CONTACT)?;
        let c = record::Contact::decode(content).ok()?;
        let category = self.names[Record::Contact as usize].get(usize::from(meta.category).wrapping_sub(1));
        // Who reads the file need not know that it was private here.
        let meta = store::Meta { private: false, ..meta };
        let mut sheet = Written::new(&mut self.scratch.other[..]);
        vcard::write(&mut sheet, Version::V3, &meta, &c, category.map_or("", |n| n)).ok()?;
        let len = sheet.len();
        Some((full_name(c.given, c.family, c.company), self.scratch.other.get(..len)?))
    }

    /// Makes the QR code of a contact, if it is not the last one.
    fn make_code(&mut self, id: u32) -> Option<()> {
        self.settle();
        let epoch = self.store.epoch_of(Kind::CONTACT);
        if self.scratch.coded.is_some_and(|c| (c.0, c.1) == (id, epoch)) {
            return Some(());
        }
        let (_, content) = self.store.read(id, self.read).ok().filter(|r| r.0.kind == Kind::CONTACT)?;
        let c = record::Contact::decode(content).ok()?;
        let Scratch { read, write, other, .. } = &mut *self.scratch;
        for note in [true, false] {
            // What does not fit here is too long for a code all the more.
            let mut sheet = Written::new(&mut other[..]);
            let fits = vcard::write_short(&mut sheet, &c, note).is_ok();
            let len = sheet.len();
            if fits && hand_qr::encode(other.get(..len)?, &mut write[..], &mut read[..]).is_some() {
                self.scratch.coded = Some((id, epoch, (!c.notes.is_empty()).then_some(note)));
                return Some(());
            }
        }
        None
    }

    /// The contact, and its mesh address.
    fn contact(&mut self, id: u32) -> Option<(Contact, Str<72>)> {
        let (meta, len) = self.peek(id, Kind::CONTACT)?;
        let c = record::Contact::decode(self.page.get(..len)?).ok()?;
        let mesh = c.reach.iter().find(|r| r.kind == ReachKind::Mesh).map_or("", |r| r.value);
        let contact = Contact {
            name: full_name(c.given, c.family, c.company),
            birthday: c.birthday.map(|b| (b.month, b.day)),
            star: c.star,
            category: meta.category.checked_sub(1),
            chat: None,
            heard: None,
        };
        Some((contact, mesh.into()))
    }

    fn find_contacts(&mut self) {
        self.settle();
        let filter = self.filter(Record::Contact);
        let wanted = (self.store.epoch_of(Kind::CONTACT), filter, self.look_up);
        if self.looked == Some(wanted) {
            return;
        }
        while !matches!(self.contacts.step(&self.store.look()), Step::Done) {}
        self.people.set_filter(filter);
        while matches!(self.people.step(&self.store.look(), &self.contacts), Step::More) {}
        let (query, mut at) = (Query::new(&self.look_up), 0);
        // Both go through the list from its start.
        let mut people = self.people.rows().iter().copied().peekable();
        self.found_len = 0;
        loop {
            match self.contacts.look_up(&self.store.look(), &query, &mut at) {
                Step::Item(i) => {
                    while people.next_if(|p| usize::from(*p) < i).is_some() {}
                    if let Some(p) = people.next_if(|p| usize::from(*p) == i)
                        && let Some(to) = self.found.get_mut(self.found_len)
                    {
                        *to = p;
                        self.found_len += 1;
                    }
                }
                Step::More => {}
                Step::Done | Step::Stale => break,
            }
        }
        self.looked = Some(wanted);
    }

    // Notes.

    fn note_head(&mut self, id: u32) -> Option<NoteHead> {
        if let Some((meta, len)) = self.peek(id, Kind::NOTE) {
            let (title, preview) = note_lines(record::Note::decode(self.page.get(..len)?).ok()?.text);
            return Some(NoteHead { title, preview, ..self.head_of(&meta) });
        }
        // A locked one: that it exists is no secret.
        let meta = self.store.meta(id).ok()?;
        let there = !meta.deleted && meta.trashed.is_none();
        (meta.private && there && meta.kind == Kind::NOTE).then(|| self.head_of(&meta))
    }

    fn head_of(&mut self, m: &store::Meta) -> NoteHead {
        let category = self.category(Record::Note, m.category);
        let changed = moment(self.here.to_local(m.modified.into()));
        NoteHead { id: m.id, changed, private: m.private, category, ..NoteHead::default() }
    }

    // Tasks.

    fn task(&mut self, id: u32) -> Option<Task> {
        let (meta, len) = self.peek(id, Kind::TASK)?;
        let t = record::Task::decode(self.page.get(..len)?).ok()?;
        Some(Task {
            id,
            title: t.title.into(),
            due: t.due,
            priority: t.priority,
            done: t.done.is_some(),
            repeat: task_repeat(&t),
            remind: t.remind.map(|r| moment(r).minute),
            category: meta.category.checked_sub(1),
            private: meta.private,
        })
    }

    fn refresh_tasks(&mut self) {
        self.settle();
        let marked = if self.show_done { None } else { Some(false) };
        let filter = Filter { marked, ..self.filter(Record::Task) };
        self.tasks.refresh(&self.store.look(), filter, Order::Due);
    }

    // Search.

    /// Looks through up to `sectors`. True if something was found or the end
    /// is reached.
    fn search_on(&mut self, sectors: usize) -> bool {
        let mut left = sectors;
        let mut news = false;
        while let Some(find) = self.search.find.as_mut().filter(|_| left > 0) {
            match self.store.with(|st| finish(find.step(st))) {
                Ok(Step::Item(h)) => {
                    let s = &mut self.search;
                    let known = s.hits[..s.len].iter().any(|k| k.id == h.id);
                    let shown = matches!(h.kind, Kind::EVENT | Kind::CONTACT | Kind::TASK | Kind::NOTE);
                    // Names and titles go before other words.
                    let at = if h.in_title { s.hits[..s.len].partition_point(|k| k.in_title) } else { s.len };
                    if !known && shown && at < HITS {
                        s.len = (s.len + 1).min(HITS);
                        s.hits.copy_within(at..s.len - 1, at + 1);
                        s.hits[at] = h;
                        news = true;
                    }
                }
                Ok(Step::More) => left -= 1,
                Ok(Step::Done | Step::Stale) | Err(_) => {
                    self.search.find = None;
                    news = true;
                }
            }
        }
        news
    }

    fn describe(&mut self, h: query::Hit) -> Option<Hit> {
        let id = h.id;
        let (kind, title, detail): (_, Str<32>, Str<40>) = match h.kind {
            Kind::EVENT => {
                let t = self.times(id)?;
                let (_, len) = self.peek(id, h.kind)?;
                let e = record::Event::decode(self.page.get(..len)?).ok()?;
                let day = self.words.day(t.day);
                let detail = if t.all_day { day.as_str().into() } else { text!("{day}, {}", clock(t.from)) };
                (HitKind::Event, e.title.into(), detail)
            }
            Kind::CONTACT => {
                let (_, len) = self.peek(id, h.kind)?;
                let c = record::Contact::decode(self.page.get(..len)?).ok()?;
                let reach = c.reach.iter().next().map_or("", |r| r.value);
                (HitKind::Contact, full_name(c.given, c.family, c.company).as_str().into(), reach.into())
            }
            Kind::TASK => {
                let t = self.task(id)?;
                let due = t.due.map_or(Str::new(), |d| self.words.day(d));
                (HitKind::Task, t.title.as_str().into(), due.as_str().into())
            }
            Kind::NOTE => {
                let n = self.note_head(id)?;
                (HitKind::Note, n.title.as_str().into(), n.preview.as_str().into())
            }
            _ => return None,
        };
        Some(Hit { kind, id, title, detail })
    }
}

/// The days that an occurrence touches, as entries.
fn entries(o: &Occurrence, first: Day, here: &ZoneRule, mut put: impl FnMut(Entry)) {
    let (start, end) = (moment(here.to_local(o.start)), here.to_local(o.end.max(o.start)));
    // What ends at midnight is not on the day after.
    let last = if end.secs == 0 && o.end > o.start { end.day - 1 } else { end.day };
    for day in start.day.max(first)..=last.min(first + SPAN - 1) {
        let from = if day == start.day && o.timed { start.minute } else { 0 };
        let to = if day == end.day && o.timed { moment(end).minute } else { 1440 };
        put(Entry { day: (day - first) as u16, timed: o.timed, from, id: o.id, to });
    }
}

/// An alarm in minutes before the start. One after it rings at the start, as
/// far as the screens know.
fn lead(minutes: i32) -> u16 {
    u16::try_from(minutes.max(0)).unwrap_or(u16::MAX)
}

/// When an event is, on the owner's clock.
fn times_of(e: &record::Event<'_>, here: &ZoneRule) -> Times {
    let (start, end) = e.span(e.start.day, here);
    let at = moment(here.to_local(start));
    let odd = !e.other_rule.is_empty() || (e.rule.is_none() && e.repeats());
    let mut repeat = repeat_of(e.rule.as_ref(), e.start, &e.zone.rule(here));
    // Its days are those of its own zone: the words would say other ones.
    if odd || (at.day != e.start.day && !e.all_day && matches!(repeat, Repeat::Own(_))) {
        repeat = Repeat::Other;
    }
    let alarms = e.alarms.as_slice().iter().map(|a| lead(*a)).collect();
    // An all-day event keeps no hours: these are for when it gets some.
    let (from, to) = if e.all_day {
        (540, 600 + 1440 * (e.length / DAY as u32).clamp(1, Times::DAYS.into()).saturating_sub(1) as u16)
    } else {
        (at.minute, at.minute.saturating_add(u16::try_from((end - start) / 60).unwrap_or(u16::MAX)))
    };
    Times { day: at.day, from, to, all_day: e.all_day, repeat, alarms }
}

/// `e` at other times. What the choices cannot say stays as it is.
fn at_times<'a>(e: &record::Event<'a>, t: &Times, zone: Zone, here: &ZoneRule) -> record::Event<'a> {
    let old = times_of(e, here);
    let mut new = *e;
    let moved = (t.day, t.from, t.to, t.all_day) != (old.day, old.from, old.to, old.all_day);
    if moved {
        if t.all_day {
            // One from elsewhere may be longer than can be chosen here.
            let kept = e.all_day && t.days() == old.days();
            let length = if kept { e.length } else { u32::from(t.days()) * DAY as u32 };
            (new.all_day, new.length, new.start) = (true, length, Local { day: t.day, secs: 0 });
        } else {
            // An event from elsewhere stays in its zone.
            new.zone = if e.all_day { zone } else { e.zone };
            new.all_day = false;
            new.start = new.zone.rule(here).to_local(here.to_utc(local(t.day, t.from)));
            // Until after midnight.
            let to = if t.to < t.from { t.to + 1440 } else { t.to };
            new.length = u32::from(to - t.from) * 60;
        }
    }
    if matches!(t.repeat, Repeat::Own(_)) && (moved || t.repeat != old.repeat) && new.start.day != t.day {
        // The owner means days of their own.
        (new.zone, new.start) = (zone, local(t.day, t.from));
    }
    if t.repeat != old.repeat {
        new.rule = rule_for(t.repeat, new.start.day);
        (new.other_rule, new.extra) = ("", record::Exceptions::default());
    } else if t.repeat != Repeat::Other && moved {
        // The rule follows the start to another day of the week or month.
        new.rule = rule_for(t.repeat, new.start.day);
    }
    if t.alarms != old.alarms {
        new.alarms = Alarms::default();
        for m in t.alarms.as_slice() {
            // Those that stay do so as they are.
            let as_it_was = e.alarms.as_slice().iter().find(|a| lead(**a) == *m);
            new.alarms.add(as_it_was.copied().unwrap_or(i32::from(*m)));
        }
    }
    new
}

/// FNV-1a: only to see whether something is as it was.
fn fingerprint(content: &[u8]) -> u64 {
    content.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3))
}

impl<F: NorFlash> Records for Organiser<'_, F> {
    fn add(&mut self, what: Record, at: Moment) -> u32 {
        let s = self.0.get_mut();
        s.settle();
        let start = s.zone.rule(&s.here).to_local(s.here.to_utc(local(at.day, at.minute)));
        let event = record::Event { start, zone: s.zone, length: 3600, ..record::Event::default() };
        let buf = &mut s.scratch.write[..];
        let new = match what {
            Record::Event => event.encode(buf),
            Record::Contact => record::Contact::default().encode(buf),
            Record::Task => record::Task::default().encode(buf),
            Record::Note => record::Note::default().encode(buf),
        };
        let len = new.map_or(0, <[u8]>::len);
        // What is added to a filtered list should show up in it.
        let category = s.shown[what as usize].map_or(0, |i| i + 1);
        let print = fingerprint(s.scratch.write.get(..len).unwrap_or(&[]));
        let id = s.add(Class { category, ..Class::new(kind_of(what)) }, len);
        s.fresh.rotate_right(1);
        s.fresh[0] = (id, print);
        id
    }
    fn drop_blank(&mut self, id: u32) -> bool {
        let s = self.0.get_mut();
        let Some(new) = s.fresh.iter_mut().find(|f| id != 0 && f.0 == id) else { return false };
        let print = core::mem::take(new).1;
        s.settle();
        let blank = s.store.read(id, s.read).is_ok_and(|(_, content)| fingerprint(content) == print);
        if blank {
            // Not what Undo would bring back: nothing was lost.
            let done = s.store.delete(id, &mut s.writer);
            s.note(done);
            s.forget(id);
        }
        blank
    }
    fn trash(&mut self, _: Record, id: u32) {
        self.0.get_mut().trash(id);
    }
    fn restore(&mut self, _: Record, id: u32) -> bool {
        self.0.get_mut().restore(id)
    }
    fn text(&mut self, f: Field, id: u32) -> Option<&mut dyn TextBuf> {
        let s = self.0.get_mut();
        let (kind, i) = place_of(f);
        s.open(kind, id)?;
        Some(s.sheet.pick(i))
    }
    fn category(&self, what: Record, i: usize) -> Option<Str<24>> {
        let number = u8::try_from(i.checked_add(1)?).ok()?;
        Some(self.0.borrow_mut().category(what, number)).filter(|n| !n.is_empty())
    }
    fn make_category(&mut self, what: Record, name: &str) -> Option<u8> {
        let s = self.0.get_mut();
        let i = s.free_category(what)?;
        s.name_category(what, i, name).then_some(i)
    }
    fn name_category(&mut self, what: Record, i: u8, name: &str) -> bool {
        self.0.get_mut().name_category(what, i, name)
    }
    fn category_of(&self, what: Record, id: u32) -> Option<u8> {
        let s = &mut *self.0.borrow_mut();
        let number = s.store.meta(id).ok()?.category;
        number.checked_sub(1).filter(|_| !s.category(what, number).is_empty())
    }
    fn set_category(&mut self, _: Record, id: u32, i: Option<u8>) {
        self.0.get_mut().set_category(id, i);
    }
    fn show_category(&mut self, what: Record, i: Option<u8>) {
        let s = self.0.get_mut();
        s.shown[what as usize] = i;
        if what == Record::Event {
            s.spans.iter_mut().for_each(|s| s.epoch = None);
        }
    }
    fn shown_category(&self, what: Record) -> Option<u8> {
        self.0.borrow().shown[what as usize]
    }
    fn is_private(&self, what: Record, id: u32) -> Option<bool> {
        let meta = self.0.borrow_mut().store.meta(id).ok()?;
        (!meta.deleted && meta.trashed.is_none() && meta.kind == kind_of(what)).then_some(meta.private)
    }
    fn set_private(&mut self, _: Record, id: u32, on: bool) -> bool {
        let s = self.0.get_mut();
        if s.store.is_locked() {
            return false;
        }
        s.settle();
        let done = (|| {
            let (meta, content) = s.store.read(id, s.read)?;
            s.store.put(id, Class { private: on, ..class_of(&meta) }, content, &mut s.writer)
        })();
        if let Some(o) = s.open.as_mut().filter(|o| o.id == id && done.is_ok()) {
            o.private = on;
        }
        // At once, even if there was no room for it a moment ago.
        s.wipe_at = 0;
        s.note(done).is_some()
    }
    fn hides(&self, what: Record) -> bool {
        let s = self.0.borrow();
        let hidden = match what {
            Record::Event => true,
            // Whether one is done is as secret as the rest of it.
            Record::Task => !s.show_done,
            Record::Contact | Record::Note => false,
        };
        let is_one = |l: &store::Listed| l.record && !l.deleted && l.private && l.kind == kind_of(what);
        hidden && s.store.is_locked() && (0..).map_while(|n| s.store.nth(n)).any(|l| is_one(&l))
    }
}

impl<F: NorFlash> Agenda for Organiser<'_, F> {
    fn event(&self, day: Day, i: usize) -> Option<Event> {
        let s = &mut *self.0.borrow_mut();
        let Entry { timed, from, id, to, .. } = *s.span(day).on(day).get(i)?;
        let shown = Event { id, from, to, all_day: !timed, ..Event::default() };
        // `None` would mean the end of the day.
        let Some((meta, len)) = s.peek(id, Kind::EVENT) else { return Some(shown) };
        let Ok(e) = record::Event::decode(s.page.get(..len)?) else { return Some(shown) };
        Some(Event {
            title: e.title.into(),
            place: e.place.into(),
            note: e.notes.into(),
            repeats: e.repeats(),
            private: meta.private,
            ..shown
        })
    }
    fn parts(&self, day: Day) -> u8 {
        let s = &mut *self.0.borrow_mut();
        s.span(day).on(day).iter().fold(0, |bits, e| {
            let taken = |a: u16, b: u16| u8::from(e.from < b && e.to.max(e.from + 1) > a);
            bits | if e.timed { taken(0, 720) | taken(720, 1020) << 1 | taken(1020, 1440) << 2 } else { 1 }
        })
    }
    fn next_busy(&self, day: Day) -> Option<Day> {
        self.0.borrow_mut().next_busy(day)
    }
    fn last_busy(&self, day: Day) -> Option<Day> {
        self.0.borrow_mut().last_busy(day)
    }
    fn times(&self, id: u32) -> Option<Times> {
        self.0.borrow_mut().times(id)
    }
    fn set_times(&mut self, id: u32, t: Times) {
        let s = self.0.get_mut();
        let (zone, here) = (s.zone, s.here);
        s.change(id, |old, buf| Ok(at_times(&record::Event::decode(old)?, &t, zone, &here).encode(buf)?.len()));
    }
    fn take_out(&mut self, id: u32, day: Day) -> Option<u32> {
        self.0.get_mut().take_out(id, day)
    }
    fn split(&mut self, id: u32, day: Day) -> Option<u32> {
        self.0.get_mut().split(id, day)
    }
    fn leave_out(&mut self, id: u32, day: Day) {
        self.0.get_mut().leave_out(id, day);
    }
    fn alarm(&self) -> Option<Alarm> {
        self.0.borrow_mut().alarm()
    }
    fn snooze(&mut self, minutes: u16) {
        let s = self.0.get_mut();
        if let Some(a) = s.ringing.take() {
            s.snoozed = Some(query::Alarm { at: s.now + i64::from(minutes) * 60, ..a });
        }
    }
    fn stop_alarm(&mut self) {
        self.0.get_mut().ringing = None;
    }
}

impl<F: NorFlash> Contacts for Organiser<'_, F> {
    fn look_up(&mut self, what: &str) {
        self.0.get_mut().look_up = what.into();
    }
    fn contacts(&self) -> usize {
        let s = &mut *self.0.borrow_mut();
        s.find_contacts();
        s.found_len
    }
    fn contact_row(&self, i: usize) -> Option<ContactRow> {
        let s = &mut *self.0.borrow_mut();
        s.find_contacts();
        let at = *s.found.get(..s.found_len)?.get(i)?;
        let id = *s.contacts.ids().get(usize::from(at))?;
        let Some((meta, len)) = s.peek(id, Kind::CONTACT) else {
            return Some(ContactRow { id, private: true, ..ContactRow::default() });
        };
        let c = record::Contact::decode(s.page.get(..len)?).ok()?;
        let has = |k| c.reach.iter().find(|r| r.kind == k).map(|r| r.value);
        let reach = match has(ReachKind::Mesh) {
            Some(_) => "",
            None => has(ReachKind::Phone).or_else(|| has(ReachKind::Email)).unwrap_or("–"),
        };
        let name = sort_name(c.given, c.family, c.company);
        Some(ContactRow { id, name, reach: reach.into(), star: c.star, private: meta.private })
    }
    fn contact(&self, id: u32) -> Option<Contact> {
        self.0.borrow_mut().contact(id).map(|c| c.0)
    }
    fn set_contact(&mut self, id: u32, new: &Contact) {
        let s = self.0.get_mut();
        s.change(id, |old, buf| {
            let c = record::Contact::decode(old)?;
            let year = c.birthday.map_or(0, |b| b.year);
            let birthday = new.birthday.map(|(month, day)| Birthday { year, month, day });
            Ok(record::Contact { star: new.star, birthday, ..c }.encode(buf)?.len())
        });
        s.set_category(id, new.category);
    }
    fn contact_code(&mut self, id: u32) -> Option<ContactCode<'_>> {
        let s = self.0.get_mut();
        s.make_code(id)?;
        Some(ContactCode { code: Code::again(&s.scratch.read)?, with_note: s.scratch.coded?.2 })
    }
    /// Only what has a card can do this: see [`crate::joined::Joined`].
    fn save_contact(&mut self, _: u32) -> bool {
        false
    }
}

impl<F: NorFlash> Tasks for Organiser<'_, F> {
    fn tasks(&self) -> usize {
        let s = &mut *self.0.borrow_mut();
        s.refresh_tasks();
        s.tasks.len
    }
    fn task_row(&self, i: usize) -> Option<Task> {
        let s = &mut *self.0.borrow_mut();
        s.refresh_tasks();
        let id = *s.tasks.all().get(i)?;
        s.task(id).or_else(|| Some(Task { id, private: true, ..Task::default() }))
    }
    fn task(&self, id: u32) -> Option<Task> {
        self.0.borrow_mut().task(id)
    }
    fn set_task(&mut self, id: u32, t: &Task) {
        let s = self.0.get_mut();
        let (now, known) = (s.writer.now, s.today());
        let today = known.unwrap_or_else(|| s.here.to_local(s.now).day);
        s.change(id, |old, buf| {
            let old = record::Task::decode(old)?;
            let remind = t.remind.map(|m| local(t.due.unwrap_or(today), m));
            let mut new = record::Task { priority: t.priority, due: t.due, remind, ..old };
            // The rule follows the day.
            let was = task_repeat(&old);
            if t.repeat != was || (t.due != old.due && was != Repeat::Other) {
                new.rule = rule_for(t.repeat, t.due.unwrap_or(today));
            }
            match (t.done, old.done) {
                // One that repeats moves on to its next day.
                (true, None) => new = new.ticked(now, known),
                (false, Some(_)) => new.done = None,
                _ => {}
            }
            Ok(new.encode(buf)?.len())
        });
        s.set_category(id, t.category);
    }
    fn show_done(&mut self, show: bool) {
        self.0.get_mut().show_done = show;
    }
    fn shows_done(&self) -> bool {
        self.0.borrow().show_done
    }
}

impl<F: NorFlash> Notes for Organiser<'_, F> {
    fn notes(&self) -> usize {
        let s = &mut *self.0.borrow_mut();
        s.settle();
        let filter = s.filter(Record::Note);
        s.notes.refresh(&s.store.look(), filter, Order::Newest);
        s.notes.len
    }
    fn note(&self, i: usize) -> Option<NoteHead> {
        self.notes();
        let s = &mut *self.0.borrow_mut();
        let id = *s.notes.all().get(i)?;
        s.note_head(id)
    }
    fn note_head(&self, id: u32) -> Option<NoteHead> {
        let s = &mut *self.0.borrow_mut();
        if !s.open.is_some_and(|o| o.id == id && o.kind == Kind::NOTE) {
            return s.note_head(id);
        }
        // The page being written asks for this at each letter, which must not
        // send each letter to flash.
        let meta = s.store.meta(id).ok()?;
        let head = s.head_of(&meta);
        let (title, preview) = note_lines(s.sheet.get(0));
        Some(NoteHead { title, preview, ..head })
    }
    fn set_note_category(&mut self, id: u32, i: Option<u8>) {
        self.0.get_mut().set_category(id, i);
    }
    fn note_text(&mut self, id: u32) -> Option<&mut dyn TextBuf> {
        let s = self.0.get_mut();
        s.open(Kind::NOTE, id)?;
        Some(s.sheet.pick(0))
    }
    fn add_note(&mut self) -> u32 {
        self.add(Record::Note, Moment::default())
    }
    fn copy_note(&mut self, id: u32) -> Option<u32> {
        let s = self.0.get_mut();
        s.settle();
        let (meta, content) = s.store.read(id, s.read).ok()?;
        // Without the name that other programs know it by, or they would take
        // both for one.
        let text = record::Note::decode(content).ok()?.text;
        let len = record::Note { text, uid: "" }.encode(&mut s.scratch.write[..]).ok()?.len();
        Some(s.add(class_of(&meta), len)).filter(|id| *id != 0)
    }
    fn trash_note(&mut self, id: u32) {
        self.0.get_mut().trash(id);
    }
    fn restore_note(&mut self, id: u32) {
        self.0.get_mut().restore(id);
    }
}

impl<F: NorFlash> Trash for Organiser<'_, F> {
    fn thrown(&self) -> usize {
        self.0.borrow_mut().seen_trash().len()
    }
    fn thrown_at(&self, i: usize) -> Option<Thrown> {
        let s = &mut *self.0.borrow_mut();
        let id = *s.seen_trash().get(i)?;
        s.thrown(id)
    }
    /// A program needs [`crate::rune`] for that.
    fn bring_back(&mut self, _: Waste, id: u32) -> bool {
        let s = self.0.get_mut();
        s.restore(id);
        s.store.meta(id).is_ok_and(|m| m.trashed.is_none() && !m.deleted)
    }
    fn drop_thrown(&mut self, _: Waste, id: u32) {
        self.0.get_mut().drop_thrown(id);
    }
    fn trash_on_card(&self) -> u64 {
        0
    }
    fn empty_trash(&mut self) {
        let s = self.0.get_mut();
        let done = s.store.start_emptying(&mut s.writer);
        s.empty_at = 0;
        s.note(done);
    }
}

impl<F: NorFlash> Finder for Organiser<'_, F> {
    fn find(&self, what: &str, hit: &mut dyn FnMut(Hit)) {
        let s = &mut *self.0.borrow_mut();
        s.settle();
        if s.search.what != what {
            s.search.what = what.into();
            s.search.len = 0;
            s.search.find = (!what.is_empty()).then(|| Find::new(Query::new(what)));
            s.search_on(EAGER);
        }
        for kind in [Kind::CONTACT, Kind::EVENT, Kind::TASK, Kind::NOTE] {
            for i in 0..s.search.len {
                let h = s.search.hits[i];
                if h.kind == kind
                    && let Some(h) = s.describe(h)
                {
                    hit(h);
                }
            }
        }
    }
}

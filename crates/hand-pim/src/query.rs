//! Questions the screens ask. Each is a small value that the caller steps
//! until it says [`Step::Done`]; a step reads at most a few KB of flash or
//! looks at a few thousand records in memory, so that drawing and keys can
//! go on in between.

use crate::index::{ALARM, MARK, MULTI, PRIVATE, Slot, UNKNOWN};
use crate::phone::{Digits, Match};
use crate::record::{Contact, Event, Kind, MAX_LEAD, ReachKind, Task, has_extra};
use crate::rule::Days;
use crate::store::{BODY, Error, Store, days_key, due_key, span_of};
use crate::text::{Query, Scan};
use crate::time::{DAY, Local, MAX_DAY, MIN_DAY};
use crate::zone::ZoneRule;
use core::cmp::{Ordering, Reverse};
use embedded_storage_async::nor_flash::NorFlash;
use zeroize::Zeroize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step<T> {
    Item(T),
    /// Nothing yet; go on.
    More,
    Done,
    /// Records have changed since the start: ask again from the beginning.
    Stale,
}

/// Records looked at in memory in one step.
const STRIDE: usize = 2048;
/// Clocks differ from UTC by less than this many seconds. The index does not
/// know the owner's zone, so searches by time are this much too generous.
const SLACK: i64 = 15 * 3600;

/// Of repeating events, those are found that have begun so many seconds
/// before the span or later: one that lasts a century and comes each day would
/// be there tens of thousands of times.
const LONGEST: u32 = 400 * DAY as u32;

/// The state of what a walk through the index goes by. A record that was
/// removed, of whatever kind, may have moved others past the walk.
type Stamp = (u32, u32);

fn stamp<F: NorFlash>(store: &Store<'_, F>, kinds: &[Kind]) -> Stamp {
    (kinds.iter().fold(0, |n: u32, k| n.wrapping_add(store.epoch_of(*k))), store.index.moves)
}

/// One happening of an event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Occurrence {
    /// Seconds since 1970, UTC.
    pub start: i64,
    pub end: i64,
    /// All-day events come first in a day.
    pub timed: bool,
    pub id: u32,
    /// Its day in the event's own zone, which names it for changes and exceptions.
    pub day: i32,
    pub repeats: bool,
}

/// All occurrences that touch a span of time, in no order. Private events
/// are missing while the store is locked.
#[derive(Clone, Debug)]
pub struct Agenda {
    from: i64,
    to: i64,
    here: ZoneRule,
    category: Option<u8>,
    at: usize,
    /// The repeating event being followed, and the day to go on with.
    current: Option<(u32, i32)>,
    /// How far its rule has been followed.
    rule: Option<Days>,
    stamp: Option<Stamp>,
}

impl Agenda {
    pub fn new(from: i64, to: i64, here: ZoneRule, category: Option<u8>) -> Self {
        Agenda { from, to, here, category, at: 0, current: None, rule: None, stamp: None }
    }

    /// Whole days on the owner's calendar: 1 for a day, 7 for a week.
    pub fn days(first: i32, count: i32, here: ZoneRule, category: Option<u8>) -> Self {
        let midnight = |day| here.to_utc(Local { day, secs: 0 });
        Agenda::new(midnight(first), midnight(first.saturating_add(count)), here, category)
    }

    /// The rule that is followed now, for the tests.
    #[cfg(test)]
    pub(crate) fn rule(&self) -> Option<&Days> {
        self.rule.as_ref()
    }

    /// `buf` must be [`crate::store::MAX_CONTENT`] long.
    pub async fn step<F: NorFlash>(
        &mut self,
        store: &mut Store<'_, F>,
        buf: &mut [u8],
    ) -> Result<Step<Occurrence>, Error> {
        let now = stamp(store, &[Kind::EVENT]);
        if *self.stamp.get_or_insert(now) != now {
            return Ok(Step::Stale);
        }
        let (first, last) = span_of(days_key(self.from.saturating_sub(SLACK), self.to.saturating_add(SLACK)));
        let wanted = |s: &Slot| {
            s.alive()
                && s.kind() == Kind::EVENT
                && touches(s, first, last)
                && self.category.is_none_or(|c| c == s.category)
        };
        let (id, day) = match self.current.take() {
            Some(c) => c,
            None => match next_slot(store, &mut self.at, wanted) {
                Ok(s) => {
                    self.rule = None;
                    (s.id, MIN_DAY)
                }
                Err(done) => return Ok(if done { Step::Done } else { Step::More }),
            },
        };
        let Some(e) = event(store, id, buf).await? else { return Ok(Step::More) };
        let zone = e.zone.rule(&self.here);
        let back = i64::from(if e.repeats() { e.length.min(LONGEST) } else { e.length });
        let first = zone.to_local(self.from.saturating_sub(back)).day.saturating_sub(1).max(day);
        let last = zone.to_local(self.to).day;
        for day in e.days_on(&mut self.rule, first, last, &self.here) {
            let (start, end) = e.span(day, &self.here);
            if start < self.to && (end > self.from || (start == end && start == self.from)) {
                if e.repeats() {
                    self.current = Some((id, day + 1));
                }
                return Ok(Step::Item(Occurrence { start, end, timed: !e.all_day, id, day, repeats: e.repeats() }));
            }
        }
        Ok(Step::More)
    }
}

/// Whether an event may happen between two days, as the index counts them.
fn touches(s: &Slot, first: u32, last: u32) -> bool {
    let (from, to) = span_of(s.key);
    s.key != UNKNOWN && from <= last && to >= first
}

/// The next slot that `wanted` accepts; `Err(true)` at the end, `Err(false)` for a pause.
fn next_slot<F: NorFlash>(store: &Store<'_, F>, at: &mut usize, wanted: impl Fn(&Slot) -> bool) -> Result<Slot, bool> {
    let slots = store.index.slots().get(*at..).unwrap_or(&[]);
    let part = &slots[..slots.len().min(STRIDE)];
    match part.iter().position(wanted) {
        Some(i) => {
            *at += i + 1;
            Ok(part[i])
        }
        None => {
            *at += part.len();
            Err(slots.len() <= STRIDE)
        }
    }
}

/// An event, as much of it as needed to follow its rule. Unreadable ones are passed over.
async fn event<'b, F: NorFlash>(
    store: &mut Store<'_, F>,
    id: u32,
    buf: &'b mut [u8],
) -> Result<Option<Event<'b>>, Error> {
    let part: &mut [u8; BODY] = buf.first_chunk_mut().ok_or(Error::TooLong)?;
    let n = match store.peek(id, part).await {
        // Of a long repeating event the exceptions may be further back.
        Ok((_, c, whole)) if whole || Event::decode(c).is_ok_and(|e| e.rule.is_none() && !has_extra(c)) => c.len(),
        Ok(_) => match store.read(id, buf).await {
            Ok((_, c)) => c.len(),
            Err(e @ (Error::Flash(_) | Error::TooLong)) => return Err(e),
            Err(_) => return Ok(None),
        },
        Err(e @ Error::Flash(_)) => return Err(e),
        Err(_) => return Ok(None),
    };
    Ok(Event::decode(buf.get(..n).unwrap_or(&[])).ok())
}

/// Which bars a day gets in the month view: 1 before noon, 2 noon to 17:00, 4 later.
pub fn parts_of_day(o: &Occurrence, day: i32, here: &ZoneRule) -> u8 {
    let hour = |h| here.to_utc(Local::new(day, h, 0));
    let next = here.to_utc(Local { day: day.saturating_add(1), secs: 0 });
    if !o.timed {
        return u8::from(o.start < next && o.end > hour(0));
    }
    let edges = [hour(0), hour(12), hour(17), next];
    let touches = |i: usize| o.start < edges[i + 1] && (o.end > edges[i] || (o.start == o.end && o.start == edges[i]));
    (0..3).filter(|i| touches(*i)).fold(0, |b, i| b | 1 << i)
}

/// Keeps the smallest items in order, as many as the caller has room for.
pub struct Sorted<'b, T> {
    items: &'b mut [T],
    len: usize,
    /// Some items did not fit.
    pub cut: bool,
}

impl<'b, T: Ord + Copy> Sorted<'b, T> {
    pub fn new(items: &'b mut [T]) -> Self {
        Sorted { items, len: 0, cut: false }
    }

    pub fn push(&mut self, item: T) {
        let at = self.items[..self.len].partition_point(|x| *x <= item);
        if self.len < self.items.len() {
            self.len += 1;
        } else {
            self.cut = true;
        }
        if at < self.len {
            self.items.copy_within(at..self.len - 1, at + 1);
            self.items[at] = item;
        }
    }

    pub fn as_slice(&self) -> &[T] {
        &self.items[..self.len]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Alarm {
    /// When to ring, and when the event starts; seconds since 1970, UTC.
    pub at: i64,
    pub start: i64,
    pub id: u32,
    /// The occurrence's day in the event's own zone.
    pub day: i32,
}

/// All alarms after one moment and up to another, in no order: feed them to
/// a [`Sorted`] to get the next few. Ticked tasks do not ring.
#[derive(Clone, Debug)]
pub struct Ringing {
    after: i64,
    until: i64,
    here: ZoneRule,
    at: usize,
    /// Record, day and number of the alarm to go on with.
    current: Option<(u32, i32, usize)>,
    rule: Option<Days>,
    private_only: bool,
    stamp: Option<Stamp>,
}

impl Ringing {
    pub fn new(after: i64, until: i64, here: ZoneRule) -> Self {
        Ringing { after, until, here, at: 0, current: None, rule: None, private_only: false, stamp: None }
    }

    #[cfg(test)]
    pub(crate) fn rule(&self) -> Option<&Days> {
        self.rule.as_ref()
    }

    /// `buf` must be [`crate::store::MAX_CONTENT`] long.
    pub async fn step<F: NorFlash>(&mut self, store: &mut Store<'_, F>, buf: &mut [u8]) -> Result<Step<Alarm>, Error> {
        let now = stamp(store, &[Kind::EVENT, Kind::TASK]);
        if *self.stamp.get_or_insert(now) != now {
            return Ok(Step::Stale);
        }
        let lead = i64::from(MAX_LEAD) * 60 + SLACK;
        let (first, last) = span_of(days_key(self.after.saturating_sub(lead), self.until.saturating_add(lead)));
        let wanted = |s: &Slot| {
            let task = s.kind() == Kind::TASK && !s.is(MARK);
            let event = s.kind() == Kind::EVENT && touches(s, first, last);
            s.alive() && s.is(ALARM) && (task || event) && (s.is(PRIVATE) || !self.private_only)
        };
        let (id, day, number, kind) = match self.current.take() {
            Some((id, day, n)) => (id, day, n, Kind::EVENT),
            None => match next_slot(store, &mut self.at, wanted) {
                Ok(s) => {
                    self.rule = None;
                    (s.id, MIN_DAY, 0, s.kind())
                }
                Err(done) => return Ok(if done { Step::Done } else { Step::More }),
            },
        };
        if kind == Kind::TASK {
            let part = buf.first_chunk_mut().ok_or(Error::TooLong)?;
            let remind = match store.peek(id, part).await {
                Ok((_, c, _)) => Task::decode(c).ok().and_then(|t| t.remind),
                Err(e @ Error::Flash(_)) => return Err(e),
                Err(_) => None,
            };
            let at = remind.map(|r| (self.here.to_utc(r), r.day));
            return Ok(match at.filter(|(at, _)| (self.after + 1..=self.until).contains(at)) {
                Some((at, day)) => Step::Item(Alarm { at, start: at, id, day }),
                None => Step::More,
            });
        }
        let Some(e) = event(store, id, buf).await? else { return Ok(Step::More) };
        let zone = e.zone.rule(&self.here);
        let leads = e.alarms.as_slice();
        let secs = |m: Option<&i32>| i64::from(m.copied().unwrap_or(0)) * 60;
        let from = zone.to_local(self.after.saturating_add(secs(leads.iter().min()))).day.saturating_sub(1).max(day);
        let to = zone.to_local(self.until.saturating_add(secs(leads.iter().max()))).day.saturating_add(1);
        for d in e.days_on(&mut self.rule, from, to, &self.here) {
            let (start, _) = e.span(d, &self.here);
            let skip = if d == day { number } else { 0 };
            for (i, lead) in leads.iter().enumerate().skip(skip) {
                let at = start - i64::from(*lead) * 60;
                if (self.after + 1..=self.until).contains(&at) {
                    self.current = Some((id, d, i + 1));
                    return Ok(Step::Item(Alarm { at, start, id, day: d }));
                }
            }
        }
        Ok(Step::More)
    }
}

/// How far ahead private alarms are kept while the store is locked.
pub const KEPT_DAYS: i64 = 30;
/// How many of them.
pub const KEPT: usize = 64;

/// Private alarms that ring while the store is locked.
///
/// What stays in memory is the record's number and the time, for the next
/// [`KEPT`] alarms within [`KEPT_DAYS`] days. (The index always knows number,
/// kind, category and place in flash of private records, but nothing said in them.)
/// Someone who reads the memory of a locked device learns when its owner
/// has private appointments, but not what they are.
///
/// Past that, and after a restart, no private alarm rings until the store is
/// unlocked: [`KeptAlarms::until`] says when that begins, so that the device
/// can ask for it in time.
///
/// The times are fixed when locking. If the device moves to another time zone
/// while locked, alarms of events without a zone of their own are off by the
/// difference until it is unlocked.
#[derive(Clone, Debug)]
pub struct KeptAlarms {
    /// Seconds since 1970, and the record.
    list: [(u32, u32); KEPT],
    len: usize,
    until: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeptAlarm {
    pub at: i64,
    pub id: u32,
}

impl Default for KeptAlarms {
    fn default() -> Self {
        KeptAlarms::NONE
    }
}

impl KeptAlarms {
    pub const NONE: KeptAlarms = KeptAlarms { list: [(0, 0); KEPT], len: 0, until: i64::MIN };

    /// Lock the store, keeping the private alarms after `now`. It is locked
    /// afterwards even if this fails; the alarms are then not complete.
    /// Reads the private events that have alarms, one after the other. Where
    /// that takes too long, as in an emergency, there is [`Store::lock`].
    ///
    /// `buf` must be [`crate::store::MAX_CONTENT`] long. Its contents are wiped.
    pub async fn lock<F: NorFlash>(
        store: &mut Store<'_, F>,
        now: i64,
        here: ZoneRule,
        buf: &mut [u8],
    ) -> (Self, Result<(), Error>) {
        let mut kept = KeptAlarms { until: now.saturating_add(KEPT_DAYS * DAY), ..KeptAlarms::NONE };
        let mut result = Ok(());
        if !store.is_locked() {
            result = kept.gather(store, now, here, buf).await;
        } else {
            kept.until = now;
        }
        if result.is_err() {
            kept.until = now;
        }
        store.lock();
        buf.zeroize();
        (kept, result)
    }

    async fn gather<F: NorFlash>(
        &mut self,
        store: &mut Store<'_, F>,
        now: i64,
        here: ZoneRule,
        buf: &mut [u8],
    ) -> Result<(), Error> {
        let mut ringing = Ringing { private_only: true, ..Ringing::new(now, self.until, here) };
        let mut sorted = Sorted::new(&mut self.list);
        loop {
            match ringing.step(store, buf).await? {
                Step::Item(a) => {
                    let Ok(at) = u32::try_from(a.at) else { continue };
                    sorted.push((at, a.id));
                    if let (true, Some(last)) = (sorted.cut, sorted.as_slice().last()) {
                        // What comes later than all that are kept is of no
                        // use. At that very moment some may be missing.
                        self.until = i64::from(last.0) - 1;
                        ringing.until = i64::from(last.0);
                    }
                }
                Step::More => {}
                // Nothing else can run in between.
                Step::Done | Step::Stale => break,
            }
        }
        self.len = sorted.as_slice().len();
        Ok(())
    }

    /// The alarms after one moment, in order. `store` is asked whether the
    /// record is still there: it can be deleted while locked.
    pub fn after<F: NorFlash>(&self, store: &Store<'_, F>, moment: i64) -> impl Iterator<Item = KeptAlarm> {
        let list = self.list[..self.len].iter().map(|a| KeptAlarm { at: i64::from(a.0), id: a.1 });
        list.filter(move |a| a.at > moment && store.slot(a.id).is_ok())
    }

    /// Up to this moment no private alarm is missing.
    pub fn until(&self) -> i64 {
        self.until
    }

    /// Call this after unlocking: [`Ringing`] finds everything again.
    pub fn forget(&mut self) {
        self.list.zeroize();
        *self = KeptAlarms::NONE;
    }
}

/// Finds the contact with a phone number, for calls and text messages.
///
/// Contacts are told apart in memory by hashes of their numbers; only those
/// that may match are read. The best match wins; see [`Match`].
#[derive(Clone, Debug)]
pub struct WhoIs {
    number: Digits,
    at: usize,
    best: Option<(Match, u32)>,
    stamp: Option<Stamp>,
}

impl WhoIs {
    pub fn new(number: &str) -> Self {
        WhoIs { number: Digits::new(number), at: 0, best: None, stamp: None }
    }

    /// `More`, or `Done` with the answer in [`WhoIs::found`]. `buf` must be
    /// [`crate::store::MAX_CONTENT`] long.
    pub async fn step<F: NorFlash>(&mut self, store: &mut Store<'_, F>, buf: &mut [u8]) -> Result<Step<()>, Error> {
        let now = stamp(store, &[Kind::CONTACT]);
        if *self.stamp.get_or_insert(now) != now {
            return Ok(Step::Stale);
        }
        if self.number.is_empty() {
            return Ok(Step::Done);
        }
        let hash = self.number.hash();
        let index = &store.index;
        let slot = match next_slot(store, &mut self.at, |s| {
            s.alive() && s.kind() == Kind::CONTACT && index.has_phone(s, hash)
        }) {
            Ok(s) => s,
            Err(done) => return Ok(if done { Step::Done } else { Step::More }),
        };
        let content = match store.read(slot.id, buf).await {
            Ok((_, c)) => c,
            Err(e @ (Error::Flash(_) | Error::TooLong)) => return Err(e),
            Err(_) => return Ok(Step::More),
        };
        let Ok(contact) = Contact::decode(content) else { return Ok(Step::More) };
        let numbers = contact.reach.iter().filter(|r| r.kind == ReachKind::Phone).map(|r| Digits::new(r.value));
        let found = numbers.filter_map(|n| n.compare(&self.number)).max().map(|m| (m, slot.id));
        // The first of equal ones, whatever the order in memory.
        let better = |f: &(Match, u32)| self.best.is_none_or(|b| f.0 > b.0 || (f.0 == b.0 && f.1 < b.1));
        if let Some(f) = found.filter(better) {
            self.best = Some(f);
        }
        Ok(Step::More)
    }

    pub fn found(&self) -> Option<(Match, u32)> {
        self.best
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// Contacts by family name, then given name; those without a name last.
    Name,
    /// Tasks: open ones first, then by due day, then by priority.
    Due,
    /// Tasks: open ones first, then by priority, then by due day.
    Priority,
    /// Notes, the last changed first.
    Newest,
    /// In the trash, the last thrown away first.
    Trashed,
    /// By number, which is the order in which they were made here.
    Made,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Filter {
    pub kind: Kind,
    pub category: Option<u8>,
    /// Contacts: only favourites or only others. Tasks: only done or only open.
    pub marked: Option<bool>,
    /// Tasks due on this day or before.
    pub due_by: Option<i32>,
    /// Only what is in the trash, instead of only what is not. What went
    /// there along with another record is left out: it comes back with it.
    pub trash: bool,
    /// Messages of one conversation, by the conversation's id.
    pub chat: Option<u32>,
}

impl Filter {
    pub fn all(kind: Kind) -> Self {
        Filter { kind, category: None, marked: None, due_by: None, trash: false, chat: None }
    }

    /// Everything in the trash. With another `kind` only that.
    pub fn trash() -> Self {
        Filter { trash: true, ..Filter::all(Kind::SYSTEM) }
    }

    fn accepts(&self, s: &Slot) -> bool {
        if self.trash {
            return s.in_trash()
                && s.kind & ALARM == 0
                && (self.kind == Kind::SYSTEM || s.kind() == self.kind)
                && self.category.is_none_or(|c| c == s.category);
        }
        s.alive()
            && self.chat.is_none_or(|c| c == s.key)
            && s.kind() == self.kind
            && self.category.is_none_or(|c| c == s.category)
            && self.marked.is_none_or(|m| m == s.is(MARK) && !(s.is(PRIVATE) && s.key == UNKNOWN))
            && self.due_by.is_none_or(|d| s.key <= due_key(Some(d.clamp(MIN_DAY, MAX_DAY)), 7))
    }
}

/// The records of one kind in order, as ids in the caller's memory. Built in
/// steps from the index alone, without reading flash. Locked private records
/// are in it: their rows say "Private".
///
/// To switch quickly between categories or done and open, make the list with
/// [`Filter::all`] and look at it through a [`View`]: that needs no sorting.
pub struct List<'b> {
    ids: &'b mut [u32],
    len: usize,
    filter: Filter,
    order: Order,
    phase: Phase,
    stamp: Stamp,
    /// More records match than there is room for.
    pub cut: bool,
}

#[derive(Clone, Copy, Debug)]
enum Phase {
    Start,
    /// Collect the numbers of slots, from this one on.
    Gather(usize),
    /// Make a heap: this many roots to go.
    Heap(usize),
    /// Take the largest off: this many left.
    Sort(usize),
    /// Turn slot numbers into ids.
    Name(usize),
    Done,
}

impl<'b> List<'b> {
    pub fn new(ids: &'b mut [u32], filter: Filter, order: Order) -> Self {
        List { ids, len: 0, filter, order, phase: Phase::Start, stamp: (0, 0), cut: false }
    }

    fn now<F: NorFlash>(&self, store: &Store<'_, F>) -> Stamp {
        if self.filter.trash { (store.epoch_of_trash(), store.index.moves) } else { stamp(store, &[self.filter.kind]) }
    }

    /// Do some of the work: `More` or `Done`. After a change of a record of
    /// this kind it starts over.
    pub fn step<F: NorFlash>(&mut self, store: &Store<'_, F>) -> Step<()> {
        let now = self.now(store);
        // The finished list has ids, which do not move.
        let same = if matches!(self.phase, Phase::Done) { self.stamp.0 == now.0 } else { self.stamp == now };
        if !same || matches!(self.phase, Phase::Start) {
            (self.stamp, self.phase, self.len, self.cut) = (now, Phase::Gather(0), 0, false);
        }
        let before = |a: u32, b: u32| compare(store, self.order, a, b) == Ordering::Less;
        match self.phase {
            Phase::Start => {}
            Phase::Gather(at) => {
                let slots = store.index.slots();
                let end = (at + STRIDE).min(slots.len());
                for (i, _) in slots.iter().enumerate().take(end).skip(at).filter(|(_, s)| self.filter.accepts(s)) {
                    match self.ids.get_mut(self.len) {
                        Some(to) => {
                            *to = i as u32;
                            self.len += 1;
                        }
                        None => self.cut = true,
                    }
                }
                self.phase = if end < slots.len() { Phase::Gather(end) } else { Phase::Heap(self.len / 2) };
            }
            Phase::Heap(left) => {
                let to = left.saturating_sub(STRIDE / 8);
                for root in (to..left).rev() {
                    sift(&mut self.ids[..self.len], root, before);
                }
                self.phase = if to > 0 { Phase::Heap(to) } else { Phase::Sort(self.len) };
            }
            Phase::Sort(left) => {
                let to = left.saturating_sub(STRIDE / 16).max(1.min(left));
                for end in (to..left).rev() {
                    self.ids.swap(0, end);
                    sift(&mut self.ids[..end], 0, before);
                }
                self.phase = if to > 1 { Phase::Sort(to) } else { Phase::Name(0) };
            }
            Phase::Name(at) => {
                let end = (at + STRIDE).min(self.len);
                for i in &mut self.ids[at..end] {
                    *i = store.index.get(*i as usize).map_or(0, |s| s.id);
                }
                self.phase = if end < self.len { Phase::Name(end) } else { Phase::Done };
            }
            Phase::Done => return Step::Done,
        }
        Step::More
    }

    /// The finished list; empty before that.
    pub fn ids(&self) -> &[u32] {
        if matches!(self.phase, Phase::Done) { &self.ids[..self.len] } else { &[] }
    }

    pub fn is_current<F: NorFlash>(&self, store: &Store<'_, F>) -> bool {
        matches!(self.phase, Phase::Done) && self.stamp.0 == self.now(store).0
    }

    /// The next contact in the list whose names match what is typed, as a
    /// place in the list. `at` is where to look on; start with 0.
    pub fn look_up<F: NorFlash>(&self, store: &Store<'_, F>, query: &Query, at: &mut usize) -> Step<usize> {
        if !self.is_current(store) {
            return Step::Stale;
        }
        let ids = self.ids().get(*at..).unwrap_or(&[]);
        for id in ids.iter().take(STRIDE) {
            *at += 1;
            let name = store.index.head(*id).map_or(&[][..], |s| store.index.name(s));
            if query.is_empty() || query.matches_folded(name) {
                return Step::Item(*at - 1);
            }
        }
        if ids.len() > STRIDE { Step::More } else { Step::Done }
    }
}

/// Those records of a finished [`List`] that a filter accepts, in the list's
/// order, as places in it. Another filter costs one look at each record in
/// memory, and no sorting.
pub struct View<'b> {
    rows: &'b mut [u16],
    len: usize,
    /// How far the list has been looked through; `None` when done.
    at: Option<usize>,
    filter: Filter,
    /// The list's state that this is from.
    made: Option<(Stamp, Filter, Order)>,
}

impl<'b> View<'b> {
    /// `rows` needs a place for each record of the list.
    pub fn new(rows: &'b mut [u16], filter: Filter) -> Self {
        View { rows, len: 0, at: Some(0), filter, made: None }
    }

    pub fn set_filter(&mut self, filter: Filter) {
        if self.filter != filter {
            (self.filter, self.at, self.len) = (filter, Some(0), 0);
        }
    }

    /// `More` or `Done`; `Stale` if the list is not finished or old. `filter`
    /// can only take away from what the list was made with.
    pub fn step<F: NorFlash>(&mut self, store: &Store<'_, F>, list: &List<'_>) -> Step<()> {
        if !list.is_current(store) {
            return Step::Stale;
        }
        let made = Some((list.stamp, list.filter, list.order));
        if self.made != made {
            (self.made, self.at, self.len) = (made, Some(0), 0);
        }
        let Some(at) = self.at else { return Step::Done };
        let end = (at + STRIDE).min(list.ids().len());
        for (i, id) in list.ids().iter().enumerate().take(end).skip(at) {
            if let (true, Some(to), Ok(i)) = (
                store.index.head(*id).is_some_and(|s| self.filter.accepts(s)),
                self.rows.get_mut(self.len),
                u16::try_from(i),
            ) {
                *to = i;
                self.len += 1;
            }
        }
        self.at = (end < list.ids().len()).then_some(end);
        if self.at.is_some() { Step::More } else { Step::Done }
    }

    /// Places in the list; empty until `step` says `Done`.
    pub fn rows(&self) -> &[u16] {
        if self.at.is_none() { &self.rows[..self.len] } else { &[] }
    }
}

fn compare<F: NorFlash>(store: &Store<'_, F>, order: Order, a: u32, b: u32) -> Ordering {
    let (Some(a), Some(b)) = (store.index.get(a as usize), store.index.get(b as usize)) else {
        return Ordering::Equal;
    };
    let by = match order {
        Order::Name => {
            let (a, b) = (store.index.name(a), store.index.name(b));
            a.is_empty().cmp(&b.is_empty()).then_with(|| a.cmp(b))
        }
        Order::Due => (a.is(MARK), a.key).cmp(&(b.is(MARK), b.key)),
        // The priority is in the lowest bits; see `due_key`.
        Order::Priority => (a.is(MARK), a.key & 7, a.key).cmp(&(b.is(MARK), b.key & 7, b.key)),
        Order::Newest | Order::Trashed => Reverse(a.key).cmp(&Reverse(b.key)),
        Order::Made => Ordering::Equal,
    };
    by.then({ a.id }.cmp(&{ b.id }))
}

/// Restore the heap below `root`: no item comes before its children.
fn sift(heap: &mut [u32], mut root: usize, before: impl Fn(u32, u32) -> bool) {
    loop {
        let mut child = 2 * root + 1;
        if child >= heap.len() {
            return;
        }
        if child + 1 < heap.len() && before(heap[child], heap[child + 1]) {
            child += 1;
        }
        if !before(heap[root], heap[child]) {
            return;
        }
        heap.swap(root, child);
        root = child;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub id: u32,
    pub kind: Kind,
    /// All words are in the name or title: show these first.
    pub in_title: bool,
}

/// Looks for words in all records, one sector of flash a step. Records that
/// change meanwhile may be reported twice, but none is missed.
#[derive(Clone, Debug)]
pub struct Find {
    query: Query,
    /// The sector being looked through, by sequence number, and how far.
    seq: u32,
    offset: usize,
    /// Long records come last, by number in the index.
    long: Option<usize>,
}

impl Find {
    pub fn new(query: Query) -> Self {
        Find { query, seq: 0, offset: 0, long: None }
    }

    pub async fn step<F: NorFlash>(&mut self, store: &mut Store<'_, F>) -> Result<Step<Hit>, Error> {
        if self.query.is_empty() {
            return Ok(Step::Done);
        }
        if let Some(at) = &mut self.long {
            let locked = store.is_locked();
            let wanted = |s: &Slot| s.is(MULTI) && s.alive() && !(locked && s.is(PRIVATE));
            let slot = match next_slot(store, at, wanted) {
                Ok(s) => s,
                Err(done) => return Ok(if done { Step::Done } else { Step::More }),
            };
            let mut scan = Scan::new(&self.query, slot.kind());
            match store.pieces(slot.id, |b| scan.feed(b)).await {
                Err(e @ Error::Flash(_)) => return Err(e),
                Err(_) => return Ok(Step::More),
                Ok(()) => {}
            }
            return Ok(hit(&scan, &slot));
        }
        let again = self.offset > 0;
        let Some((sector, seq)) = store.next_sector(if again { self.seq - 1 } else { self.seq }).await? else {
            self.long = Some(0);
            return Ok(Step::More);
        };
        if seq != self.seq {
            (self.seq, self.offset) = (seq, 0);
        }
        while let Some((slot, content)) = store.next_record(sector, &mut self.offset) {
            if slot.is(MULTI) || slot.id < crate::store::FIRST_ID {
                continue;
            }
            let mut scan = Scan::new(&self.query, slot.kind());
            scan.feed(content);
            if let Step::Item(h) = hit(&scan, &slot) {
                return Ok(Step::Item(h));
            }
        }
        self.offset = 0;
        Ok(Step::More)
    }
}

fn hit(scan: &Scan, slot: &Slot) -> Step<Hit> {
    if scan.found() {
        Step::Item(Hit { id: slot.id, kind: slot.kind(), in_title: scan.in_title() })
    } else {
        Step::More
    }
}

/// Days between two moments on the owner's calendar, for "in 3 days".
pub fn days_between(from: i64, to: i64, here: &ZoneRule) -> i32 {
    here.to_local(to).day - here.to_local(from).day
}

const _: () = assert!(DAY == 24 * 3600);

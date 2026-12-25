//! Questions the screens ask. Each is a small value that the caller steps
//! until it says [`Step::Done`]; a step reads at most a few KB of flash or
//! looks at a few thousand records in memory, so that drawing and keys can
//! go on in between.

use crate::index::{ALARM, DELETED, MARK, MULTI, PRIVATE, Slot, UNKNOWN};
use crate::record::{Event, Kind, MAX_LEAD, Task};
use crate::store::{BODY, Error, Store, minute};
use crate::text::{Query, Scan};
use crate::time::{DAY, Local, MAX_DAY, MIN_DAY};
use crate::zone::ZoneRule;
use core::cmp::{Ordering, Reverse};
use embedded_storage_async::nor_flash::NorFlash;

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
/// Clocks differ from UTC by less than this many minutes. The index does not
/// know the owner's zone, so searches by time are this much too generous.
const SLACK: u32 = 15 * 60;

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
    epoch: Option<u32>,
}

impl Agenda {
    pub fn new(from: i64, to: i64, here: ZoneRule, category: Option<u8>) -> Self {
        Agenda { from, to, here, category, at: 0, current: None, epoch: None }
    }

    /// Whole days on the owner's calendar: 1 for a day, 7 for a week.
    pub fn days(first: i32, count: i32, here: ZoneRule, category: Option<u8>) -> Self {
        let midnight = |day| here.to_utc(Local { day, secs: 0 });
        Agenda::new(midnight(first), midnight(first.saturating_add(count)), here, category)
    }

    /// `buf` must be [`crate::store::MAX_CONTENT`] long.
    pub async fn step<F: NorFlash>(
        &mut self,
        store: &mut Store<'_, F>,
        buf: &mut [u8],
    ) -> Result<Step<Occurrence>, Error> {
        if *self.epoch.get_or_insert(store.epoch()) != store.epoch() {
            return Ok(Step::Stale);
        }
        let (first, last) = (minute(self.from).saturating_sub(SLACK), minute(self.to).saturating_add(SLACK));
        let wanted = |s: &Slot| {
            s.alive()
                && s.kind() == Kind::EVENT
                && s.k0 != UNKNOWN
                && s.k0 <= last
                && s.k1 >= first
                && self.category.is_none_or(|c| c == s.category)
        };
        let (id, day) = match self.current.take() {
            Some(c) => c,
            None => match next_slot(store, &mut self.at, wanted) {
                Ok(s) => (s.id, MIN_DAY),
                Err(done) => return Ok(if done { Step::Done } else { Step::More }),
            },
        };
        let Some(e) = event(store, id, buf).await? else { return Ok(Step::More) };
        let zone = e.zone.rule(&self.here);
        let first = zone.to_local(self.from.saturating_sub(i64::from(e.length))).day.saturating_sub(1).max(day);
        let last = zone.to_local(self.to).day;
        for day in e.days(first, last, &self.here) {
            let (start, end) = e.span(day, &self.here);
            if start < self.to && (end > self.from || (start == end && start == self.from)) {
                if e.rule.is_some() {
                    self.current = Some((id, day + 1));
                }
                return Ok(Step::Item(Occurrence {
                    start,
                    end,
                    timed: !e.all_day,
                    id,
                    day,
                    repeats: e.rule.is_some(),
                }));
            }
        }
        Ok(Step::More)
    }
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
        Ok((_, c, whole)) if whole || Event::decode(c).is_ok_and(|e| e.rule.is_none()) => c.len(),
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
    epoch: Option<u32>,
}

impl Ringing {
    pub fn new(after: i64, until: i64, here: ZoneRule) -> Self {
        Ringing { after, until, here, at: 0, current: None, epoch: None }
    }

    /// `buf` must be [`crate::store::MAX_CONTENT`] long.
    pub async fn step<F: NorFlash>(&mut self, store: &mut Store<'_, F>, buf: &mut [u8]) -> Result<Step<Alarm>, Error> {
        if *self.epoch.get_or_insert(store.epoch()) != store.epoch() {
            return Ok(Step::Stale);
        }
        let lead = MAX_LEAD.unsigned_abs() + SLACK;
        let (first, last) = (minute(self.after).saturating_sub(lead), minute(self.until).saturating_add(lead));
        let wanted = |s: &Slot| {
            let task = s.kind() == Kind::TASK && !s.is(MARK);
            let event = s.kind() == Kind::EVENT && s.k0 <= last && s.k1 >= first;
            s.alive() && s.is(ALARM) && (task || event)
        };
        let (id, day, number, kind) = match self.current.take() {
            Some((id, day, n)) => (id, day, n, Kind::EVENT),
            None => match next_slot(store, &mut self.at, wanted) {
                Ok(s) => (s.id, MIN_DAY, 0, s.kind()),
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
        for d in e.days(from, to, &self.here) {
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Filter {
    pub kind: Kind,
    pub category: Option<u8>,
    /// Contacts: only favourites or only others. Tasks: only done or only open.
    pub marked: Option<bool>,
    /// Tasks due on this day or before.
    pub due_by: Option<i32>,
}

impl Filter {
    pub fn all(kind: Kind) -> Self {
        Filter { kind, category: None, marked: None, due_by: None }
    }

    fn accepts(&self, s: &Slot) -> bool {
        s.alive()
            && s.kind() == self.kind
            && self.category.is_none_or(|c| c == s.category)
            && self.marked.is_none_or(|m| m == s.is(MARK) && !(s.is(PRIVATE) && s.k1 == UNKNOWN))
            && self.due_by.is_none_or(|d| s.k0 <= (d.clamp(MIN_DAY, MAX_DAY) - MIN_DAY) as u32)
    }
}

/// The records of one kind in order, as ids in the caller's memory. Built in
/// steps from the index alone, without reading flash. Locked private records
/// are in it: their rows say "Private".
pub struct List<'b> {
    ids: &'b mut [u32],
    len: usize,
    filter: Filter,
    order: Order,
    phase: Phase,
    epoch: u32,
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
        List { ids, len: 0, filter, order, phase: Phase::Start, epoch: 0, cut: false }
    }

    /// Do some of the work: `More` or `Done`. After a change of any record it starts over.
    pub fn step<F: NorFlash>(&mut self, store: &Store<'_, F>) -> Step<()> {
        if self.epoch != store.epoch() || matches!(self.phase, Phase::Start) {
            (self.epoch, self.phase, self.len, self.cut) = (store.epoch(), Phase::Gather(0), 0, false);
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
        matches!(self.phase, Phase::Done) && self.epoch == store.epoch()
    }

    /// The next contact in the list whose names match what is typed, as a
    /// place in the list. `at` is where to look on; start with 0.
    pub fn look_up<F: NorFlash>(&self, store: &Store<'_, F>, query: &Query, at: &mut usize) -> Step<usize> {
        if self.epoch != store.epoch() {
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

fn compare<F: NorFlash>(store: &Store<'_, F>, order: Order, a: u32, b: u32) -> Ordering {
    let (Some(a), Some(b)) = (store.index.get(a as usize), store.index.get(b as usize)) else {
        return Ordering::Equal;
    };
    let by = match order {
        Order::Name => (a.k0 == UNKNOWN, a.k1)
            .cmp(&(b.k0 == UNKNOWN, b.k1))
            .then_with(|| store.index.name(a).cmp(store.index.name(b))),
        Order::Due => (a.is(MARK), a.k0, a.k1).cmp(&(b.is(MARK), b.k0, b.k1)),
        Order::Priority => (a.is(MARK), a.k1, a.k0).cmp(&(b.is(MARK), b.k1, b.k0)),
        Order::Newest => Reverse(a.k0).cmp(&Reverse(b.k0)),
    };
    by.then(a.id.cmp(&b.id))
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
            let wanted = |s: &Slot| s.is(MULTI) && !s.is(DELETED) && !(locked && s.is(PRIVATE));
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

//! From the readers into the store.
//!
//! What is there already is not added again, changed occurrences find their
//! repeating event, and what was changed here after the file was written
//! stays. For that, a record from a file keeps the date of its last change
//! that the file gives.
//!
//! An import can be long. To refuse one that does not fit before anything is
//! written, read the file twice: first into an [`Estimate`], then ask
//! [`Importer::fits`], then import. With [`Importer::dry`] the first time also
//! counts what would become of the items.
//!
//! [`Importer::new`] trusts the names in the file, as is right for files of this
//! very device. For files from anywhere there is [`Importer::begin`].

use crate::calendar::{Scratch, change_as, delete_event, keep_changed, remove_occurrence};
use crate::ics::{ReadEvent, ReadTask, Replaces};
use crate::notes::ReadNote;
use crate::record::{Contact, Event, Exception, Kind, Note, Origin, Task, uid_of};
use crate::store::{BODY, Class, Env, Error, FIRST_ID, Meta, Room, Store};
use crate::vcard::ReadContact;
use crate::wire::{NoSpace, Out};
use crate::zone::ZoneRule;
use core::fmt::Write;
use embedded_storage_async::nor_flash::NorFlash;

/// Place for one name of another program: its hash and our id.
pub type Known = (u32, u32);

/// So many records with one name are looked at. No sound file has more, and
/// a file made to be slow must not become so. Records beyond that are found by
/// their name and title together; if there are as many of those too, further
/// ones are left out.
const SAME_NAME: usize = 8;

/// The n-th of those that wait for their repeating event to say whether they
/// are private.
fn waiting(uid: &str, n: i32) -> u32 {
    hash(Kind::EVENT, uid.as_bytes(), Some(n)) ^ 0x3c6e_f372
}

/// Instead of the hash of a name, for records that have none.
const NAMELESS: u32 = 0x9e37_79b9;

/// Finds records by the names other programs gave them. Rarely two names
/// share a hash, so a match is checked against the record itself.
struct Names<'b>(&'b mut [Known]);

fn hash(kind: Kind, uid: &[u8], day: Option<i32>) -> u32 {
    let day = day.map_or([0xff; 4], i32::to_le_bytes);
    let all = [kind.0].into_iter().chain(uid.iter().copied()).chain(day);
    all.fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193))
}

/// A second hash for records whose name is crowded: also with the title, and
/// the day of an event. The start of a long record is enough for it.
fn hash_more(kind: Kind, hash: u32, content: &[u8]) -> u32 {
    let (title, day) = match kind {
        Kind::EVENT => Event::decode(content).map_or(("", 0), |e| (e.title, e.start.day)),
        Kind::CONTACT => Contact::decode(content).map_or(("", 0), |c| (c.family, c.given.len() as i32)),
        Kind::TASK => Task::decode(content).map_or(("", 0), |t| (t.title, t.due.unwrap_or(0))),
        _ => Note::decode(content).map_or(("", 0), |n| (n.title(), 0)),
    };
    let all = title.bytes().take(60).chain(day.to_le_bytes());
    all.fold(hash ^ 0x5bd1_e995, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193))
}

/// A changed occurrence is known by its series and day.
fn origin_hash(o: Origin) -> u32 {
    hash(Kind::EVENT, &o.event.to_le_bytes(), Some(o.day))
}

impl Names<'_> {
    /// Places to look at for a hash, in order.
    fn places(&self, hash: u32) -> impl Iterator<Item = usize> + use<> {
        let n = self.0.len().max(1);
        (0..self.0.len()).map(move |i| (hash as usize % n + i) % n)
    }

    fn add(&mut self, hash: u32, id: u32) -> Result<(), Error> {
        let free = self.places(hash).find(|p| self.0[*p].1 == 0 || self.0[*p] == (hash, id));
        self.0[free.ok_or(Error::Memory)?] = (hash, id);
        Ok(())
    }

    fn nth(&self, hash: u32, n: usize) -> Option<u32> {
        let used = self.places(hash).map(|p| self.0[p]).take_while(|k| k.1 != 0);
        used.filter(|k| k.0 == hash).nth(n).map(|k| k.1)
    }

    fn is_crowded(&self, hash: u32) -> bool {
        self.nth(hash, SAME_NAME - 1).is_some()
    }

    /// Add a record under its name, or if that is crowded, under name and
    /// title. `false` if that is crowded too.
    fn add_named(&mut self, kind: Kind, hash: u32, content: &[u8], id: u32) -> Result<bool, Error> {
        let more = if self.is_crowded(hash) { hash_more(kind, hash, content) } else { hash };
        if self.is_crowded(more) {
            return Ok(false);
        }
        self.add(more, id).map(|()| true)
    }
}

/// What to do when a record here and in the file differ, and no dates say
/// which is the newer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Doubt {
    #[default]
    KeepBoth,
    KeepOurs,
    TakeTheirs,
    /// Do nothing and return [`Outcome::Ask`]. Set another answer and give
    /// the same item again.
    Ask,
}

/// What became of an item, with the id of the record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Added(u32),
    Updated(u32),
    /// It was here already, just the same.
    Same(u32),
    /// The record here was changed later than the one in the file, and stays.
    Kept(u32),
    /// See [`Doubt::Ask`].
    Ask(u32),
    /// Cancelled events, texts longer than a record can be, and the ninth
    /// entry with the same name and title.
    Skipped,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub added: u32,
    pub updated: u32,
    pub same: u32,
    pub kept: u32,
    pub skipped: u32,
    /// Changed occurrences that came before their repeating event and stand
    /// alone. If there are any, import the file a second time. Until the event
    /// is here and public, they are private, unless the file says otherwise.
    pub early: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    Take,
    Keep,
    Both,
    Ask,
}

pub struct Importer<'b> {
    names: Names<'b>,
    here: ZoneRule,
    /// See [`Importer::begin`].
    mark: Option<u64>,
    pub doubt: Doubt,
    /// Nothing is written: only the counts say what would be. An item that is
    /// in the file twice counts twice then.
    pub dry: bool,
    pub counts: Counts,
}

/// The name that an entry made here has in a file that may go anywhere: without
/// the mark, a file of another device could stand for the wrong entry here.
pub fn name_with_mark(id: u32, mark: u64) -> Name {
    let mut n = Name([0; NAME]);
    _ = write!(Out::new(&mut n.0), "{id:08x}.{mark:016x}@handos");
    n
}

const NAME: usize = 8 + 1 + 16 + 7;

/// See [`name_with_mark`].
pub struct Name([u8; NAME]);

impl core::ops::Deref for Name {
    type Target = str;
    fn deref(&self) -> &str {
        crate::wire::text(&self.0)
    }
}

/// Gives records the date from the file, but never one in the future: later
/// edits here would then seem older than the file.
struct Dated<'e, E>(&'e mut E, Option<u32>);

impl<E: Env> Env for Dated<'_, E> {
    fn now(&mut self) -> u32 {
        let now = self.0.now();
        self.1.filter(|t| *t != 0 && (*t < now || now == 0)).unwrap_or(now)
    }

    fn random(&mut self, out: &mut [u8]) {
        self.0.random(out);
    }
}

/// Whether two contents say the same, apart from the names other programs
/// use. Changed occurrences are records of their own and do not count.
fn same(kind: Kind, a: &[u8], b: &[u8]) -> bool {
    match kind {
        Kind::EVENT => Event::decode(a).ok().zip(Event::decode(b).ok()).is_some_and(|(a, b)| {
            let gone = |e: Exception| !e.changed;
            let days = a.except.iter().filter(|e| gone(*e)).eq(b.except.iter().filter(|e| gone(*e)));
            let plain = |e| Event { except: Default::default(), uid: "", origin: None, ..e };
            days && plain(a) == plain(b)
        }),
        Kind::CONTACT => {
            let all = Contact::decode(a).ok().zip(Contact::decode(b).ok());
            all.is_some_and(|(a, b)| Contact { uid: "", ..a } == Contact { uid: "", ..b })
        }
        Kind::TASK => {
            let all = Task::decode(a).ok().zip(Task::decode(b).ok());
            all.is_some_and(|(a, b)| Task { uid: "", ..a } == Task { uid: "", ..b })
        }
        _ => Note::decode(a).ok().zip(Note::decode(b).ok()).is_some_and(|(a, b)| a.text == b.text),
    }
}

fn class_of(m: &Meta) -> Class {
    Class { kind: m.kind, category: m.category, private: m.private }
}

/// An item to be stored.
struct Incoming<'u> {
    class: Class,
    /// Its name in the file.
    uid: &'u str,
    modified: Option<u32>,
    /// The file says that it is not private.
    public: bool,
    /// Nobody knows yet whether it is private. If it is new, it counts as that.
    waits: bool,
}

impl<'b> Importer<'b> {
    /// Reads the whole store once. Private records can be found and added
    /// only while the store is unlocked.
    ///
    /// `table` needs a place for each record with a foreign name, before and
    /// after the import, and better a third more.
    pub async fn new<F: NorFlash>(
        store: &mut Store<'_, F>,
        table: &'b mut [Known],
        here: ZoneRule,
        doubt: Doubt,
    ) -> Result<Self, Error> {
        let mut new = Self::empty(table, here, doubt, None);
        let mut seq = 0;
        while new.scan(store, &mut seq).await? {}
        Ok(new)
    }

    /// For files that may come from anywhere. `mark` is a number that only this
    /// device has: names made by [`name_with_mark`] with another one are those
    /// of a stranger. Records here that no other program has named are known by
    /// what is in them, and so are items without a name.
    ///
    /// Call [`Importer::scan`] until it says `false`, before anything else. The
    /// table then needs a place for each record.
    pub fn begin(table: &'b mut [Known], here: ZoneRule, doubt: Doubt, mark: u64) -> Self {
        Self::empty(table, here, doubt, Some(mark))
    }

    fn empty(table: &'b mut [Known], here: ZoneRule, doubt: Doubt, mark: Option<u64>) -> Self {
        table.fill((0, 0));
        Importer { names: Names(table), here, mark, doubt, dry: false, counts: Counts::default() }
    }

    /// The same with another table, in which lies what was in the last one. So
    /// somebody who imports with pauses can give the memory away meanwhile.
    pub fn with(self, table: &mut [Known]) -> Importer<'_> {
        let Self { here, mark, doubt, dry, counts, .. } = self;
        Importer { names: Names(table), here, mark, doubt, dry, counts }
    }

    /// Reads the sector of the store after `seq`, which begins with 0. False if
    /// there is none.
    pub async fn scan<F: NorFlash>(&mut self, store: &mut Store<'_, F>, seq: &mut u32) -> Result<bool, Error> {
        let Some((sector, s)) = store.next_sector(*seq).await? else { return Ok(false) };
        *seq = s;
        let mut offset = 0;
        while let Some((slot, content)) = store.next_record(sector, &mut offset) {
            let kind = slot.kind();
            let origin = Event::decode(content).ok().filter(|_| kind == Kind::EVENT).and_then(|e| e.origin);
            let hash = match (origin, uid_of(kind, content)) {
                _ if slot.id < FIRST_ID => continue,
                (Some(o), _) => origin_hash(o),
                (None, Some(uid)) => hash(kind, uid, None),
                (None, None) if self.mark.is_none() => continue,
                (None, None) => hash_more(kind, NAMELESS, content),
            };
            self.names.add_named(kind, hash, content, slot.id)?;
        }
        Ok(true)
    }

    /// Whether everything in the estimate has room, in the store and in the
    /// table. Items that are here already are counted as well, so near the
    /// limit this may refuse what would just fit.
    pub fn fits<F: NorFlash>(&self, store: &Store<'_, F>, estimate: &Estimate) -> Result<(), Error> {
        store.fits(estimate.needed)?;
        let free = self.names.0.iter().filter(|k| k.1 == 0).count();
        if free < estimate.items as usize { Err(Error::Memory) } else { Ok(()) }
    }

    fn done(&mut self, o: Outcome) -> Outcome {
        let c = &mut self.counts;
        match o {
            Outcome::Added(_) => c.added += 1,
            Outcome::Updated(_) => c.updated += 1,
            Outcome::Same(_) => c.same += 1,
            Outcome::Kept(_) => c.kept += 1,
            Outcome::Skipped => c.skipped += 1,
            Outcome::Ask(_) => {}
        }
        o
    }

    fn choose(&self, ours: &Meta, theirs: Option<u32>) -> Choice {
        match theirs.filter(|t| *t != 0 && ours.modified != 0 && *t != ours.modified) {
            Some(t) if t > ours.modified => Choice::Take,
            Some(_) => Choice::Keep,
            None => match self.doubt {
                Doubt::KeepBoth => Choice::Both,
                Doubt::KeepOurs => Choice::Keep,
                Doubt::TakeTheirs => Choice::Take,
                Doubt::Ask => Choice::Ask,
            },
        }
    }

    /// One of ours that comes back.
    fn own<F: NorFlash>(&self, store: &Store<'_, F>, kind: Kind, uid: &str) -> Option<u32> {
        let mut name = uid.strip_suffix("@handos")?;
        if let Some(mark) = self.mark {
            let (id, of) = name.split_once('.')?;
            name = id;
            if of.len() != 16 || u64::from_str_radix(of, 16) != Ok(mark) {
                return None;
            }
        }
        let id = u32::from_str_radix(name, 16).ok()?;
        (id >= FIRST_ID && store.slot(id).is_ok_and(|s| s.kind() == kind)).then_some(id)
    }

    /// The records with this name, a few at most: the first ones, and if there
    /// are more, those with the same title as `content`.
    async fn find_all<F: NorFlash>(
        &self,
        store: &mut Store<'_, F>,
        kind: Kind,
        uid: &str,
        content: &[u8],
    ) -> Result<([u32; 2 * SAME_NAME + 1], usize), Error> {
        let (mut ids, mut n) = ([0; 2 * SAME_NAME + 1], 0);
        if uid.is_empty() {
            return Ok((ids, 0));
        }
        let own = self.own(store, kind, uid);
        if let Some(id) = own {
            (ids[0], n) = (id, 1);
        }
        let hash = hash(kind, uid.as_bytes(), None);
        let more = self.is_crowded(hash).then(|| hash_more(kind, hash, content));
        let mut b = [0; BODY];
        for hash in [Some(hash), more].into_iter().flatten() {
            for id in (0..SAME_NAME).map_while(|i| self.names.nth(hash, i)) {
                match store.peek(id, &mut b).await {
                    Ok((m, c, _)) if m.kind == kind && uid_of(kind, c) == Some(uid.as_bytes()) => {
                        ids[n] = id;
                        n += 1;
                    }
                    Err(e @ Error::Flash(_)) => return Err(e),
                    _ => {}
                }
            }
        }
        Ok((ids, n))
    }

    fn is_crowded(&self, hash: u32) -> bool {
        self.names.is_crowded(hash)
    }

    /// The first record with this name.
    async fn find<F: NorFlash>(&self, store: &mut Store<'_, F>, kind: Kind, uid: &str) -> Result<Option<u32>, Error> {
        let (ids, n) = self.find_all(store, kind, uid, &[]).await?;
        Ok(ids[..n].first().copied())
    }

    /// Store an item, unless what is here is the same or newer. `encode`
    /// writes its contents with the name it is given.
    async fn settle<F: NorFlash>(
        &mut self,
        store: &mut Store<'_, F>,
        item: Incoming<'_>,
        read: &mut [u8],
        write: &mut [u8],
        env: &mut impl Env,
        encode: impl Fn(&str, &mut [u8]) -> Result<usize, NoSpace>,
    ) -> Result<Outcome, Error> {
        let Incoming { class, uid, modified, public, waits } = item;
        // A private record is made public only if the file says so.
        let class_for = |m: &Meta| Class { private: class.private || (m.private && !public), ..class };
        let Ok(len) = encode(uid, write) else { return Ok(self.done(Outcome::Skipped)) };
        let mut first = None;
        let (ids, n) = self.find_all(store, class.kind, uid, &write[..len]).await?;
        for id in &ids[..n] {
            let id = *id;
            let (m, content) = store.read(id, read).await?;
            if class_of(&m) == class_for(&m) && same(class.kind, content, &write[..len]) {
                return Ok(self.done(Outcome::Same(id)));
            }
            first = first.or(Some(m));
        }
        let nameless = hash_more(class.kind, NAMELESS, &write[..len]);
        if self.mark.is_some() && first.is_none() {
            for id in (0..SAME_NAME).map_while(|i| self.names.nth(nameless, i)) {
                let (m, content) = match store.read(id, read).await {
                    Ok(r) => r,
                    Err(e @ Error::Flash(_)) => return Err(e),
                    Err(_) => continue,
                };
                if class_of(&m) == class_for(&m) && same(class.kind, content, &write[..len]) {
                    return Ok(self.done(Outcome::Same(id)));
                }
            }
        }
        let env = &mut Dated(env, modified);
        let class = first.as_ref().map_or(class, class_for);
        let outcome = match first.map(|m| (m.id, self.choose(&m, modified))) {
            Some((id, Choice::Ask)) => Outcome::Ask(id),
            Some((id, Choice::Keep)) => Outcome::Kept(id),
            Some((id, Choice::Take)) => {
                let own = self.own(store, class.kind, uid) == Some(id);
                let len = encode(if own { "" } else { uid }, write)?;
                if self.dry {
                    return Ok(self.done(Outcome::Updated(id)));
                }
                store.put(id, class, &write[..len], env).await?;
                Outcome::Updated(id)
            }
            None | Some((_, Choice::Both)) => {
                let hash = hash(class.kind, uid.as_bytes(), None);
                // It could not be found again, and would be added each time.
                if self.is_crowded(hash) && self.is_crowded(hash_more(class.kind, hash, &write[..len])) {
                    return Ok(self.done(Outcome::Skipped));
                }
                let class = Class { private: class.private || waits, ..class };
                if self.dry {
                    if class.private && store.is_locked() {
                        return Err(Error::Locked);
                    }
                    return Ok(self.done(Outcome::Added(0)));
                }
                let id = store.add(class, &write[..len], env).await?;
                if !uid.is_empty() {
                    self.names.add_named(class.kind, hash, &write[..len], id)?;
                } else if self.mark.is_some() {
                    self.names.add_named(class.kind, nameless, &write[..len], id)?;
                }
                Outcome::Added(id)
            }
        };
        Ok(self.done(outcome))
    }

    /// `category` is the number for the item's category name; see
    /// [`category_for_kind`]. The same goes for the functions below.
    pub async fn event<F: NorFlash>(
        &mut self,
        store: &mut Store<'_, F>,
        item: &ReadEvent<'_>,
        category: u8,
        scratch: &mut Scratch,
        env: &mut impl Env,
    ) -> Result<Outcome, Error> {
        let series = self.find(store, Kind::EVENT, item.event.uid).await?;
        let class = Class { kind: Kind::EVENT, category, private: item.private };
        let mut name = [0; 200];
        let mut uid = item.event.uid;
        if let Some(r) = item.replaces {
            // Until its series is here, it stands alone under a name of its own.
            let mut o = Out::new(&mut name);
            let fits = !uid.is_empty() && write!(o, "{uid}#{}", r.day).is_ok();
            let len = if fits { o.len() } else { 0 };
            uid = crate::wire::text(&name[..len]);
            if let Some(id) = series {
                let outcome = self.occurrence(store, item, id, r, class, scratch, env).await?;
                if !self.dry
                    && let Some(alone) = self.find(store, Kind::EVENT, uid).await?
                {
                    store.delete(alone, env).await?;
                }
                return Ok(self.done(outcome));
            }
            self.counts.early += u32::from(!item.cancelled);
        }
        let waits = item.replaces.is_some() && !item.private && !item.public;
        if item.cancelled {
            return Ok(self.done(Outcome::Skipped));
        }
        let Scratch { read, write, days, .. } = scratch;
        // Changed occurrences are records of their own and stay.
        let event = match series.filter(|_| item.replaces.is_none()) {
            Some(id) => {
                let (_, old) = store.read(id, read).await?;
                keep_changed(&item.event, Event::decode(old).map(|e| e.except).unwrap_or_default(), days)?
            }
            None => item.event,
        };
        let new = Incoming { class, uid, modified: item.modified, public: item.public, waits };
        let encode = |uid: &str, b: &mut [u8]| Event { uid, ..event }.encode(b).map(<[u8]>::len);
        let outcome = self.settle(store, new, read, write, env, encode).await?;
        if self.dry {
            return Ok(outcome);
        }
        match outcome {
            // Told the repeating event when it comes.
            Outcome::Added(id) if waits && !uid.is_empty() => {
                // The first free number, in few steps: a file may have thousands.
                let used = |n| self.names.nth(waiting(item.event.uid, n), 0).is_some();
                let (mut from, mut to) = (0, 1);
                while used(to - 1) {
                    (from, to) = (to, to * 2);
                }
                while from < to - 1 {
                    let half = from + (to - from) / 2;
                    if used(half - 1) { from = half } else { to = half }
                }
                self.names.add(waiting(item.event.uid, from), id)?;
            }
            Outcome::Added(id) | Outcome::Updated(id) | Outcome::Same(id) | Outcome::Kept(id)
                if item.replaces.is_none() && self.names.nth(waiting(item.event.uid, 0), 0).is_some() =>
            {
                self.open_waiting(store, id, item.event.uid, scratch, env).await?;
            }
            _ => {}
        }
        Ok(outcome)
    }

    /// If a repeating event is public, so are its days that came before it and
    /// said nothing.
    async fn open_waiting<F: NorFlash>(
        &mut self,
        store: &mut Store<'_, F>,
        series: u32,
        uid: &str,
        scratch: &mut Scratch,
        env: &mut impl Env,
    ) -> Result<(), Error> {
        if store.meta(series).await?.private {
            return Ok(());
        }
        for n in 0.. {
            let Some(id) = self.names.nth(waiting(uid, n), 0) else { break };
            let (m, content) = match store.read(id, &mut scratch.read).await {
                Ok(r) => r,
                Err(e @ Error::Flash(_)) => return Err(e),
                Err(_) => continue,
            };
            // Another name can have the same hash.
            let name = uid_of(m.kind, content).and_then(|name| name.strip_prefix(uid.as_bytes()));
            if m.kind == Kind::EVENT && m.private && name.is_some_and(|day| day.starts_with(b"#")) {
                let class = Class { private: false, ..class_of(&m) };
                store.put(id, class, content, &mut Dated(env, Some(m.modified))).await?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments, reason = "one caller, all of it needed")]
    async fn occurrence<F: NorFlash>(
        &mut self,
        store: &mut Store<'_, F>,
        item: &ReadEvent<'_>,
        series: u32,
        replaces: Replaces,
        class: Class,
        scratch: &mut Scratch,
        env: &mut impl Env,
    ) -> Result<Outcome, Error> {
        let (series_meta, content) = store.read(series, &mut scratch.read).await?;
        let event = Event::decode(content)?;
        let day = replaces.day_of(&event, &self.here);
        let listed = event.except.iter().find(|x| x.day == day);
        let origin = Origin { event: series, day };
        // It takes the category from its series, unless changed here, and is
        // private if either says so.
        let class = Class { category: series_meta.category, private: series_meta.private || item.private, ..class };
        let e = Event { origin: Some(origin), rule: None, other_rule: "", uid: "", ..item.event };
        let e = Event { except: Default::default(), extra: Default::default(), ..e };
        let Ok(len) = e.encode(&mut scratch.write).map(<[u8]>::len) else { return Ok(Outcome::Skipped) };
        let mut first = None;
        for id in (0..SAME_NAME).map_while(|n| self.names.nth(origin_hash(origin), n)) {
            let (m, content) = match store.read(id, &mut scratch.read).await {
                Ok(r) => r,
                Err(e @ Error::Flash(_)) => return Err(e),
                Err(_) => continue,
            };
            if m.kind != Kind::EVENT || Event::decode(content).ok().and_then(|e| e.origin) != Some(origin) {
                continue;
            }
            let closes = item.private && !m.private;
            if !item.cancelled && !closes && same(Kind::EVENT, content, &scratch.write[..len]) {
                return Ok(Outcome::Same(id));
            }
            first = first.or(Some(m));
        }
        let env = &mut Dated(env, item.modified);
        let closed = class.private && store.is_locked();
        match first.map(|m| (m, self.choose(&m, item.modified))) {
            Some((m, Choice::Ask)) => Ok(Outcome::Ask(m.id)),
            Some((m, Choice::Keep)) => Ok(Outcome::Kept(m.id)),
            // There is nothing in a cancellation that could be kept as well.
            Some((m, Choice::Both)) if item.cancelled => Ok(Outcome::Kept(m.id)),
            _ if self.dry && closed => Err(Error::Locked),
            Some((m, Choice::Take)) if self.dry => Ok(Outcome::Updated(m.id)),
            Some((m, Choice::Take)) if item.cancelled => {
                delete_event(store, m.id, scratch, env).await?;
                Ok(Outcome::Updated(m.id))
            }
            Some((m, Choice::Take)) => {
                let class = Class { private: m.private || item.private, ..class_of(&m) };
                store.put(m.id, class, &scratch.write[..len], env).await?;
                Ok(Outcome::Updated(m.id))
            }
            // More versions of one day than anybody has.
            Some((_, Choice::Both)) if self.is_crowded(origin_hash(origin)) => Ok(Outcome::Skipped),
            Some((_, Choice::Both)) if self.dry => Ok(Outcome::Added(0)),
            Some((_, Choice::Both)) => {
                let id = store.add(class, &scratch.write[..len], env).await?;
                self.names.add(origin_hash(origin), id)?;
                Ok(Outcome::Added(id))
            }
            None if item.cancelled => {
                if listed.is_some_and(|x| !x.changed) {
                    return Ok(Outcome::Same(series));
                }
                if self.dry {
                    return Ok(Outcome::Updated(series));
                }
                remove_occurrence(store, series, day, scratch, env).await?;
                Ok(Outcome::Updated(series))
            }
            // Deleted here after the file was written.
            None if listed == Some(Exception { day, changed: false })
                && self.choose(&series_meta, item.modified) == Choice::Keep =>
            {
                Ok(Outcome::Kept(series))
            }
            None if self.dry => Ok(Outcome::Added(0)),
            None => {
                let id = change_as(store, series, day, &item.event, item.private, scratch, env).await?;
                self.names.add(origin_hash(origin), id)?;
                Ok(Outcome::Added(id))
            }
        }
    }

    pub async fn contact<F: NorFlash>(
        &mut self,
        store: &mut Store<'_, F>,
        item: &ReadContact<'_>,
        category: u8,
        scratch: &mut Scratch,
        env: &mut impl Env,
    ) -> Result<Outcome, Error> {
        let c = item.contact;
        let class = Class { kind: Kind::CONTACT, category, private: item.private };
        let item = Incoming { class, uid: c.uid, modified: item.modified, public: item.public, waits: false };
        let Scratch { read, write, .. } = scratch;
        self.settle(store, item, read, write, env, |uid, b| Contact { uid, ..c }.encode(b).map(<[u8]>::len)).await
    }

    pub async fn task<F: NorFlash>(
        &mut self,
        store: &mut Store<'_, F>,
        item: &ReadTask<'_>,
        category: u8,
        scratch: &mut Scratch,
        env: &mut impl Env,
    ) -> Result<Outcome, Error> {
        let t = item.task;
        let class = Class { kind: Kind::TASK, category, private: item.private };
        let item = Incoming { class, uid: t.uid, modified: item.modified, public: item.public, waits: false };
        let Scratch { read, write, .. } = scratch;
        self.settle(store, item, read, write, env, |uid, b| Task { uid, ..t }.encode(b).map(<[u8]>::len)).await
    }

    pub async fn note<F: NorFlash>(
        &mut self,
        store: &mut Store<'_, F>,
        item: &ReadNote<'_>,
        category: u8,
        scratch: &mut Scratch,
        env: &mut impl Env,
    ) -> Result<Outcome, Error> {
        let text = item.text;
        let class = Class { kind: Kind::NOTE, category, private: item.private };
        let item = Incoming { class, uid: item.uid, modified: item.modified, public: item.public, waits: false };
        let Scratch { read, write, .. } = scratch;
        self.settle(store, item, read, write, env, |uid, b| Note { text, uid }.encode(b).map(<[u8]>::len)).await
    }
}

/// Adds up what an import will take, from the same items.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Estimate {
    pub needed: Room,
    pub items: u32,
    /// Category names met so far, as a filter of hashes.
    categories: [u64; 4],
}

impl Estimate {
    fn add(&mut self, class: Class, category: &str, content: Result<&[u8], NoSpace>) {
        let Ok(content) = content else { return };
        self.needed = self.needed.and(Room::of(class, content));
        self.items = self.items.saturating_add(1);
        let h = hash(Kind::SYSTEM, category.trim().as_bytes(), None);
        let (word, bit) = ((h >> 6 & 3) as usize, 1 << (h & 63));
        if !category.trim().is_empty() && self.categories[word] & bit == 0 {
            self.categories[word] |= bit;
            self.needed = self.needed.and(Room::of(Class::new(Kind::SYSTEM), category.as_bytes()));
        }
    }

    pub fn event(&mut self, item: &ReadEvent, scratch: &mut Scratch) {
        let class = Class { private: item.private || item.replaces.is_some(), ..Class::new(Kind::EVENT) };
        self.add(class, item.category, item.event.encode(&mut scratch.write));
        if item.replaces.is_some() {
            // The series gets longer by an exception. If it comes later, the
            // day may be sealed, and takes a second place in the table.
            self.needed.bytes = self.needed.bytes.saturating_add(8);
            self.items = self.items.saturating_add(1);
        }
    }

    pub fn contact(&mut self, item: &ReadContact, scratch: &mut Scratch) {
        let class = Class { private: item.private, ..Class::new(Kind::CONTACT) };
        self.add(class, item.category, item.contact.encode(&mut scratch.write));
    }

    pub fn task(&mut self, item: &ReadTask, scratch: &mut Scratch) {
        let class = Class { private: item.private, ..Class::new(Kind::TASK) };
        self.add(class, item.category, item.task.encode(&mut scratch.write));
    }

    pub fn note(&mut self, item: &ReadNote, scratch: &mut Scratch) {
        let class = Class { private: item.private, ..Class::new(Kind::NOTE) };
        self.add(class, item.category, Note { text: item.text, uid: item.uid }.encode(&mut scratch.write));
    }
}

/// The number of a category by its name among the names that all kinds share,
/// made if there is none. 0, no category, for an empty name or when all
/// numbers are taken. A new one gets a number that no record has: one whose
/// name was deleted still stands in the records it had, and they must not turn
/// up under the new name. If all are in use so, one is taken off its records
/// first; see [`Store::free_category`] for how long that takes.
pub async fn category_for<F: NorFlash>(store: &mut Store<'_, F>, name: &str, env: &mut impl Env) -> Result<u8, Error> {
    number_for(store, None, name, env).await
}

/// The same for one kind of records.
pub async fn category_for_kind<F: NorFlash>(
    store: &mut Store<'_, F>,
    kind: Kind,
    name: &str,
    env: &mut impl Env,
) -> Result<u8, Error> {
    number_for(store, Some(kind), name, env).await
}

/// The same, but nothing is made: `None` if there is none of that name.
pub async fn known_category<F: NorFlash>(
    store: &mut Store<'_, F>,
    kind: Kind,
    name: &str,
) -> Result<Option<u8>, Error> {
    search_category(store, Some(kind), name.trim(), &mut [false; 256]).await
}

async fn search_category<F: NorFlash>(
    store: &mut Store<'_, F>,
    kind: Option<Kind>,
    name: &str,
    nameless: &mut [bool; 256],
) -> Result<Option<u8>, Error> {
    if name.is_empty() {
        return Ok(Some(0));
    }
    let mut b = [0; BODY];
    for i in 1..=u8::MAX {
        let found = match kind {
            Some(kind) => store.category_name_of(kind, i, &mut b).await,
            None => store.category_name(i, &mut b).await,
        };
        match found {
            Ok(n) if n.eq_ignore_ascii_case(name) => return Ok(Some(i)),
            Ok(_) => {}
            Err(Error::NotFound) => nameless[usize::from(i)] = true,
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

async fn number_for<F: NorFlash>(
    store: &mut Store<'_, F>,
    kind: Option<Kind>,
    name: &str,
    env: &mut impl Env,
) -> Result<u8, Error> {
    let name = name.trim();
    let mut nameless = [false; 256];
    if let Some(i) = search_category(store, kind, name, &mut nameless).await? {
        return Ok(i);
    }
    let Some(i) = store.free_category(kind, &nameless, env).await? else { return Ok(0) };
    match kind {
        Some(kind) => store.set_category_name_of(kind, i, name, env).await?,
        None => store.set_category_name(i, name, env).await?,
    }
    Ok(i)
}

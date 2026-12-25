//! Two-way sync, for the device and a computer that both change records.
//!
//! Each side numbers its changes with a counter of its own. After a sync
//! both numbers of each record are noted ([`Base`]); a record whose number
//! differs from the note has changed since. [`Plan`] compares the two sides
//! and says what to do, record by record; [`apply`] does one step. A sync
//! may break off anywhere: planned anew, it goes on where it stopped.
//!
//! If a record has changed on both sides, ours stays under its id and theirs
//! becomes a new record on both sides. An edit wins over a deletion. Of two
//! names for one category, ours stays.
//!
//! What is in the trash counts as deleted. What the other side has deleted
//! goes to the trash here, so that it can be brought back; it is then sent
//! again. When it leaves the trash for good, there is nothing left to do.
//!
//! Only what [`travels`] takes part: events, contacts, tasks, notes and the
//! names of their categories. The entries of the vault never leave the device,
//! not even sealed. A [`Kind::PROGRAM`] says whose a program is and what it may
//! do, which only the owner decides, on the device; and one program is several
//! records, of which a sync that broke off would leave half. Programs travel
//! as packages.

use crate::record::Kind;
use crate::store::{Class, Env, Error, FIRST_ID, Store, is_category};
use core::cmp::Ordering;
use core::fmt;
use embedded_storage_async::nor_flash::NorFlash;

/// 64-bit FNV-1a over a record's class and contents.
pub struct Digest(u64);

impl Digest {
    pub fn new(class: Class) -> Self {
        let mut d = Digest(0xcbf2_9ce4_8422_2325);
        d.add(&[class.kind.0, class.category, class.private.into()]);
        d
    }

    pub fn of(class: Class, content: &[u8]) -> u64 {
        let mut d = Digest::new(class);
        d.add(content);
        d.finish()
    }

    pub fn add(&mut self, bytes: &[u8]) {
        self.0 = bytes.iter().fold(self.0, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3));
    }

    pub fn finish(&self) -> u64 {
        self.0
    }
}

/// One side's view of a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: u32,
    /// The side's counter at the last change.
    pub change: u32,
    pub deleted: bool,
    /// [`Digest`] of class and contents. Looked at only if the record has
    /// changed on both sides or is new on both, so it may be 0 as long as
    /// `change` is the one in the base.
    pub digest: u64,
}

/// The state of a record when both sides last agreed on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Base {
    pub id: u32,
    pub ours: u32,
    pub theirs: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Our version goes to them.
    Send(u32),
    /// Their version comes to us.
    Get(u32),
    DeleteTheirs(u32),
    DeleteOurs(u32),
    /// Changed on both sides: theirs becomes the new record `copy` on both.
    KeepBoth {
        id: u32,
        copy: u32,
    },
    /// The same on both sides already: only note it.
    Note(Base),
    /// Gone on both sides: the note can go too.
    Forget(u32),
}

/// An action, and the versions it was decided on: the change counter of each
/// side's record, 0 if it has none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Task {
    pub action: Action,
    pub ours: u32,
    pub theirs: u32,
}

/// Ids for second versions, apart from those either side gives out.
const COPIES: u32 = 0xff00_0000;

/// Compares two sides; an iterator over what there is to do. All three lists
/// must be sorted by id.
#[derive(Clone, Debug)]
pub struct Plan<'a> {
    ours: &'a [Entry],
    theirs: &'a [Entry],
    base: &'a [Base],
    all: (&'a [Entry], &'a [Entry]),
}

impl<'a> Plan<'a> {
    pub fn new(ours: &'a [Entry], theirs: &'a [Entry], base: &'a [Base]) -> Self {
        Plan { ours, theirs, base, all: (ours, theirs) }
    }

    /// Whether one side seems to have lost its records or started anew, so
    /// that a sync would delete them on the other side too. Ask the owner,
    /// and drop the base if both sides are to be joined.
    pub fn looks_wiped(&self) -> bool {
        let gone = |side: &[Entry]| {
            let missing = self.base.iter().filter(|b| side.binary_search_by_key(&b.id, |e| e.id).is_err()).count();
            missing >= 10 && missing * 2 > self.base.len()
        };
        let back = |side: &[Entry], number: fn(&Base) -> u32| {
            // A counter never goes back, unless the store is another one.
            self.base.iter().any(|b| {
                let e = side.binary_search_by_key(&b.id, |e| e.id).ok().and_then(|i| side.get(i));
                e.is_some_and(|e| e.change < number(b))
            })
        };
        gone(self.ours) || gone(self.theirs) || back(self.ours, |b| b.ours) || back(self.theirs, |b| b.theirs)
    }

    /// An id for their version that depends only on what it is, so that a
    /// sync that broke off does not make a second copy.
    fn copy_id(&self, e: &Entry) -> u32 {
        let h = e.digest ^ u64::from(e.id).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut id = COPIES | ((h ^ h >> 24 ^ h >> 48) as u32 & 0x00ff_ffff);
        let other = |side: &[Entry], id| {
            side.binary_search_by_key(&id, |e| e.id).is_ok_and(|i| side[i].deleted || side[i].digest != e.digest)
        };
        while other(self.all.0, id) || other(self.all.1, id) {
            id = COPIES | (id.wrapping_add(1) & 0x00ff_ffff);
        }
        id
    }

    fn decide(&self, ours: Option<Entry>, theirs: Option<Entry>, base: Option<Base>) -> Option<Action> {
        let alive = |e: Option<Entry>| e.filter(|e| !e.deleted);
        let id = ours.or(theirs).map(|e| e.id).or(base.map(|b| b.id))?;
        // Missing altogether, after it was there, is deleted too: the mark
        // has been purged, or a file was removed by hand.
        let changed = |e: Option<Entry>, was: Option<u32>| e.map(|e| e.change) != was;
        let (we, they) = (changed(ours, base.map(|b| b.ours)), changed(theirs, base.map(|b| b.theirs)));
        match (alive(ours), alive(theirs)) {
            (None, None) if ours.is_none() || theirs.is_none() => base.map(|_| Action::Forget(id)),
            (None, None) if we || they => note(ours, theirs),
            (None, None) => None,
            // One side deleted it, or never had it.
            (Some(_), None) => Some(if base.is_some() && !we { Action::DeleteOurs(id) } else { Action::Send(id) }),
            (None, Some(_)) => Some(if base.is_some() && !they { Action::DeleteTheirs(id) } else { Action::Get(id) }),
            (Some(o), Some(t)) => match (we, they) {
                (false, false) => None,
                (true, true) if o.digest == t.digest => note(ours, theirs),
                (true, false) => Some(Action::Send(id)),
                (false, true) => Some(Action::Get(id)),
                (true, true) if id < FIRST_ID => Some(Action::Send(id)),
                (true, true) => Some(Action::KeepBoth { id, copy: self.copy_id(&t) }),
            },
        }
    }
}

fn note(ours: Option<Entry>, theirs: Option<Entry>) -> Option<Action> {
    let (o, t) = ours.zip(theirs)?;
    Some(Action::Note(Base { id: o.id, ours: o.change, theirs: t.change }))
}

impl Iterator for Plan<'_> {
    type Item = Task;

    fn next(&mut self) -> Option<Task> {
        loop {
            let ids =
                [self.ours.first().map(|e| e.id), self.theirs.first().map(|e| e.id), self.base.first().map(|b| b.id)];
            let id = ids.into_iter().flatten().min()?;
            fn take<T: Copy>(list: &mut &[T], id: u32, key: fn(&T) -> u32) -> Option<T> {
                let (first, rest) = list.split_first()?;
                (key(first).cmp(&id) == Ordering::Equal).then(|| {
                    *list = rest;
                    *first
                })
            }
            let ours = take(&mut self.ours, id, |e| e.id);
            let theirs = take(&mut self.theirs, id, |e| e.id);
            let base = take(&mut self.base, id, |b| b.id);
            if let Some(action) = self.decide(ours, theirs, base) {
                let change = |e: Option<Entry>| e.map_or(0, |e| e.change);
                return Some(Task { action, ours: change(ours), theirs: change(theirs) });
            }
        }
    }
}

/// How many records of a kind go which way, for the screen before a sync.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub send: u32,
    pub get: u32,
    pub both: u32,
}

impl Tally {
    pub fn add(&mut self, a: &Action) {
        match a {
            Action::Send(_) | Action::DeleteTheirs(_) => self.send += 1,
            Action::Get(_) | Action::DeleteOurs(_) => self.get += 1,
            Action::KeepBoth { .. } => self.both += 1,
            Action::Note(_) | Action::Forget(_) => {}
        }
    }
}

/// Class, change counter and contents of a record.
pub type Version<'b> = (Class, u32, &'b [u8]);

/// A place that holds records: the store, or files on a computer.
#[allow(async_fn_in_trait, reason = "used with one executor")]
pub trait Side {
    type Error: fmt::Debug;
    /// `None` if deleted or not there.
    async fn get<'b>(&mut self, id: u32, buf: &'b mut [u8]) -> Result<Option<Version<'b>>, Self::Error>;
    /// Create or replace, and return the new change counter. With `over`,
    /// only if the present version has that counter (0: there is none);
    /// otherwise nothing happens, and `None`.
    async fn put(
        &mut self,
        id: u32,
        over: Option<u32>,
        class: Class,
        content: &[u8],
    ) -> Result<Option<u32>, Self::Error>;
    /// The same for deleting; returns the counter of the mark that is left.
    async fn delete(&mut self, id: u32, over: u32) -> Result<Option<u32>, Self::Error>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failed<O, T> {
    Ours(O),
    Theirs(T),
    /// The record has changed since the comparison; the next plan takes care of it.
    Moved,
}

/// What to write into the base after a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Update {
    Set(Base),
    Remove(u32),
}

/// Do one step. The updates must be saved before the next step. If that
/// fails, the next plan finds both sides equal and only notes it.
pub async fn apply<O: Side, T: Side>(
    task: Task,
    ours: &mut O,
    theirs: &mut T,
    buf: &mut [u8],
    mut save: impl FnMut(Update),
) -> Result<(), Failed<O::Error, T::Error>> {
    let Task { action, ours: o, theirs: t } = task;
    match action {
        Action::Send(id) => {
            let read = ours.get(id, buf).await.map_err(Failed::Ours)?;
            let (class, _, content) = read.filter(|v| v.1 == o).ok_or(Failed::Moved)?;
            let t = theirs.put(id, Some(t), class, content).await.map_err(Failed::Theirs)?.ok_or(Failed::Moved)?;
            save(Update::Set(Base { id, ours: o, theirs: t }));
        }
        Action::Get(id) => {
            let read = theirs.get(id, buf).await.map_err(Failed::Theirs)?;
            let (class, _, content) = read.filter(|v| v.1 == t).ok_or(Failed::Moved)?;
            let o = ours.put(id, Some(o), class, content).await.map_err(Failed::Ours)?.ok_or(Failed::Moved)?;
            save(Update::Set(Base { id, ours: o, theirs: t }));
        }
        Action::DeleteOurs(id) => {
            let o = ours.delete(id, o).await.map_err(Failed::Ours)?.ok_or(Failed::Moved)?;
            save(Update::Set(Base { id, ours: o, theirs: t }));
        }
        Action::DeleteTheirs(id) => {
            let t = theirs.delete(id, t).await.map_err(Failed::Theirs)?.ok_or(Failed::Moved)?;
            save(Update::Set(Base { id, ours: o, theirs: t }));
        }
        Action::KeepBoth { id, copy } => {
            let read = theirs.get(id, buf).await.map_err(Failed::Theirs)?;
            let (class, _, content) = read.filter(|v| v.1 == t).ok_or(Failed::Moved)?;
            let co = ours.put(copy, None, class, content).await.map_err(Failed::Ours)?.ok_or(Failed::Moved)?;
            let ct = theirs.put(copy, None, class, content).await.map_err(Failed::Theirs)?.ok_or(Failed::Moved)?;
            save(Update::Set(Base { id: copy, ours: co, theirs: ct }));
            // Their version is safe on both sides; now ours may replace it.
            let read = ours.get(id, buf).await.map_err(Failed::Ours)?;
            let (class, _, content) = read.filter(|v| v.1 == o).ok_or(Failed::Moved)?;
            let t = theirs.put(id, Some(t), class, content).await.map_err(Failed::Theirs)?.ok_or(Failed::Moved)?;
            save(Update::Set(Base { id, ours: o, theirs: t }));
        }
        Action::Note(b) => save(Update::Set(b)),
        Action::Forget(id) => save(Update::Remove(id)),
    }
    Ok(())
}

/// Whether sync may see and change a record at all.
pub fn travels(id: u32, kind: Kind) -> bool {
    match kind {
        Kind::EVENT | Kind::CONTACT | Kind::TASK | Kind::NOTE => id >= FIRST_ID,
        Kind::SYSTEM => is_category(id),
        _ => false,
    }
}

/// The store as a side.
pub struct StoreSide<'s, 'm, F, E> {
    pub store: &'s mut Store<'m, F>,
    pub env: &'s mut E,
}

impl<F: NorFlash, E> StoreSide<'_, '_, F, E> {
    fn stays(&self, id: u32) -> bool {
        self.store.index.head(id).is_some_and(|s| !travels(id, s.kind()))
    }

    async fn change(&mut self, id: u32) -> Result<u32, Error> {
        match self.store.meta(id).await {
            Ok(m) => Ok(m.change),
            Err(Error::NotFound) => Ok(0),
            Err(e) => Err(e),
        }
    }
}

impl<F: NorFlash, E: Env> Side for StoreSide<'_, '_, F, E> {
    type Error = Error;

    async fn get<'b>(&mut self, id: u32, buf: &'b mut [u8]) -> Result<Option<Version<'b>>, Error> {
        if self.stays(id) {
            return Ok(None);
        }
        match self.store.read(id, buf).await {
            Ok((m, c)) => Ok(Some((Class { kind: m.kind, category: m.category, private: m.private }, m.change, c))),
            Err(Error::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn put(&mut self, id: u32, over: Option<u32>, class: Class, content: &[u8]) -> Result<Option<u32>, Error> {
        if !travels(id, class.kind) || self.stays(id) {
            return Err(Error::Malformed);
        }
        if let Some(over) = over
            && self.change(id).await? != over
        {
            return Ok(None);
        }
        self.store.put(id, class, content, self.env).await?;
        self.change(id).await.map(Some)
    }

    async fn delete(&mut self, id: u32, over: u32) -> Result<Option<u32>, Error> {
        if self.stays(id) || self.change(id).await? != over {
            return Ok(None);
        }
        // The trash shows no names of categories.
        if id < FIRST_ID {
            self.store.delete(id, self.env).await?;
        } else {
            self.store.trash(id, &[], self.env).await?;
        }
        self.change(id).await.map(Some)
    }
}

/// The store's list for [`Plan`], in the caller's memory and sorted. `base`
/// spares reading records that have not changed. Private records are left
/// out while the store is locked, together with their notes: `skipped` says
/// how many; pass a base without them.
pub async fn entries<'b, F: NorFlash>(
    store: &mut Store<'_, F>,
    base: &[Base],
    out: &'b mut [Entry],
) -> Result<(&'b [Entry], usize), Error> {
    let (mut n, mut skipped) = (0, 0);
    for i in 0.. {
        let Some(e) = store.nth(i) else { break };
        if !e.record || !travels(e.id, e.kind) {
            continue;
        }
        if e.private && !e.deleted && store.is_locked() {
            skipped += 1;
            continue;
        }
        let change = store.meta(e.id).await?.change;
        let known = base.binary_search_by_key(&e.id, |b| b.id).is_ok_and(|i| base[i].ours == change);
        let digest = if known || e.deleted { 0 } else { store.digest(e.id).await? };
        *out.get_mut(n).ok_or(Error::Memory)? = Entry { id: e.id, change, deleted: e.deleted, digest };
        n += 1;
    }
    let out = &mut out[..n];
    out.sort_unstable_by_key(|e| e.id);
    Ok((out, skipped))
}

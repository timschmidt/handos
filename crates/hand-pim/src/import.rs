//! From the readers into the store: what is there already is brought up to
//! date instead of being added again, and changed occurrences find their
//! repeating event.

use crate::calendar::{Scratch, change_occurrence, keep_changed, remove_occurrence};
use crate::ics::{ReadEvent, ReadTask, Replaces};
use crate::notes::ReadNote;
use crate::record::{Event, Exception, Kind, Note, Origin, uid_of};
use crate::store::{BODY, Class, Env, Error, FIRST_ID, Store};
use crate::vcard::ReadContact;
use crate::zone::ZoneRule;
use embedded_storage_async::nor_flash::NorFlash;

/// Place for one name of another program: its hash and our id.
pub type Known = (u32, u32);

/// Finds records by the names other programs gave them. Rarely two names
/// share a hash, so a match is checked against the record itself.
struct Names<'b>(&'b mut [Known]);

fn hash(kind: Kind, uid: &[u8], day: Option<i32>) -> u32 {
    let day = day.map_or([0xff; 4], i32::to_le_bytes);
    let all = [kind.0].into_iter().chain(uid.iter().copied()).chain(day);
    all.fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193))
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
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub added: u32,
    pub updated: u32,
    /// Cancelled events, and texts longer than a record can be.
    pub skipped: u32,
}

pub struct Importer<'b> {
    names: Names<'b>,
    here: ZoneRule,
    pub counts: Counts,
}

impl<'b> Importer<'b> {
    /// Reads the whole store once. Private records can be
    /// found and added only while the store is unlocked.
    ///
    /// `table` needs a place for each record with
    /// a foreign name, before and after the import, and better a third more.
    pub async fn new<F: NorFlash>(
        store: &mut Store<'_, F>,
        table: &'b mut [Known],
        here: ZoneRule,
    ) -> Result<Self, Error> {
        table.fill((0, 0));
        let mut names = Names(table);
        let mut seq = 0;
        while let Some((sector, s)) = store.next_sector(seq).await? {
            seq = s;
            let mut offset = 0;
            while let Some((slot, content)) = store.next_record(sector, &mut offset) {
                let kind = slot.kind();
                let Some(uid) = uid_of(kind, content).filter(|_| slot.id >= FIRST_ID) else { continue };
                let day = (kind == Kind::EVENT).then(|| Event::decode(content).ok()?.origin.map(|o| o.day)).flatten();
                names.add(hash(kind, uid, day), slot.id)?;
            }
        }
        Ok(Importer { names, here, counts: Counts::default() })
    }

    /// The record with this name; `day` for a changed occurrence.
    async fn find<F: NorFlash>(
        &self,
        store: &mut Store<'_, F>,
        kind: Kind,
        uid: &str,
        day: Option<i32>,
    ) -> Result<Option<u32>, Error> {
        if uid.is_empty() {
            return Ok(None);
        }
        // One of ours that comes back.
        let own = uid.strip_suffix("@handos").and_then(|h| u32::from_str_radix(h, 16).ok()).filter(|_| day.is_none());
        if let Some(id) = own.filter(|id| *id >= FIRST_ID)
            && store.slot(id).is_ok_and(|s| s.kind() == kind)
        {
            return Ok(Some(id));
        }
        let hash = hash(kind, uid.as_bytes(), day);
        let mut b = [0; BODY];
        for n in 0.. {
            let Some(id) = self.names.nth(hash, n) else { break };
            match store.peek(id, &mut b).await {
                Ok((m, c, _)) if m.kind == kind && uid_of(kind, c) == Some(uid.as_bytes()) => return Ok(Some(id)),
                Err(e @ Error::Flash(_)) => return Err(e),
                _ => {}
            }
        }
        Ok(None)
    }

    async fn store<F: NorFlash>(
        &mut self,
        store: &mut Store<'_, F>,
        found: Option<u32>,
        class: Class,
        uid: &str,
        content: &[u8],
        env: &mut impl Env,
    ) -> Result<u32, Error> {
        if let Some(id) = found {
            store.put(id, class, content, env).await?;
            self.counts.updated += 1;
            return Ok(id);
        }
        let id = store.add(class, content, env).await?;
        self.counts.added += 1;
        if !uid.is_empty() {
            self.names.add(hash(class.kind, uid.as_bytes(), None), id)?;
        }
        Ok(id)
    }

    /// `category` is the number for the item's category name; see
    /// [`category_for`]. The same goes for the functions below.
    pub async fn event<F: NorFlash>(
        &mut self,
        store: &mut Store<'_, F>,
        item: &ReadEvent<'_>,
        category: u8,
        scratch: &mut Scratch,
        env: &mut impl Env,
    ) -> Result<(), Error> {
        let e = &item.event;
        let class = Class { kind: Kind::EVENT, category, private: item.private };
        let found = self.find(store, Kind::EVENT, e.uid, None).await?;
        if let (Some(r), Some(series)) = (item.replaces, found) {
            return self.occurrence(store, item, series, r, scratch, env).await;
        }
        if item.cancelled {
            self.counts.skipped += 1;
            return Ok(());
        }
        let content = match found {
            Some(id) => {
                let (_, old) = store.read(id, &mut scratch.read).await?;
                let old = Event::decode(old).map(|e| e.except).unwrap_or_default();
                keep_changed(e, old, &mut scratch.days)?.encode(&mut scratch.write)
            }
            None => e.encode(&mut scratch.write),
        };
        let Ok(content) = content else {
            self.counts.skipped += 1;
            return Ok(());
        };
        self.store(store, found, class, e.uid, content, env).await.map(drop)
    }

    async fn occurrence<F: NorFlash>(
        &mut self,
        store: &mut Store<'_, F>,
        item: &ReadEvent<'_>,
        series: u32,
        replaces: Replaces,
        scratch: &mut Scratch,
        env: &mut impl Env,
    ) -> Result<(), Error> {
        let (_, content) = store.read(series, &mut scratch.read).await?;
        let event = Event::decode(content)?;
        let day = replaces.day_of(&event, &self.here);
        let listed = event.except.iter().any(|x| x == Exception { day, changed: true });
        let uid = item.event.uid;
        let known = self.find(store, Kind::EVENT, uid, Some(day)).await?;
        if item.cancelled {
            if let Some(id) = known {
                store.delete(id, env).await?;
            }
            self.counts.updated += 1;
            return remove_occurrence(store, series, day, scratch, env).await;
        }
        if let Some(id) = known.filter(|_| listed) {
            let m = store.meta(id).await?;
            let e = Event { origin: Some(Origin { event: series, day }), rule: None, other_rule: "", ..item.event };
            let class = Class { kind: Kind::EVENT, category: m.category, private: m.private };
            store.put(id, class, e.encode(&mut scratch.write)?, env).await?;
            self.counts.updated += 1;
            return Ok(());
        }
        let id = change_occurrence(store, series, day, &item.event, scratch, env).await?;
        self.counts.added += 1;
        self.names.add(hash(Kind::EVENT, uid.as_bytes(), Some(day)), id)
    }

    pub async fn contact<F: NorFlash>(
        &mut self,
        store: &mut Store<'_, F>,
        item: &ReadContact<'_>,
        category: u8,
        scratch: &mut Scratch,
        env: &mut impl Env,
    ) -> Result<(), Error> {
        let class = Class { kind: Kind::CONTACT, category, private: item.private };
        let uid = item.contact.uid;
        let content = item.contact.encode(&mut scratch.write).ok();
        self.simple(store, class, uid, content, env).await
    }

    pub async fn task<F: NorFlash>(
        &mut self,
        store: &mut Store<'_, F>,
        item: &ReadTask<'_>,
        category: u8,
        scratch: &mut Scratch,
        env: &mut impl Env,
    ) -> Result<(), Error> {
        let class = Class { kind: Kind::TASK, category, private: item.private };
        let content = item.task.encode(&mut scratch.write).ok();
        self.simple(store, class, item.task.uid, content, env).await
    }

    pub async fn note<F: NorFlash>(
        &mut self,
        store: &mut Store<'_, F>,
        item: &ReadNote<'_>,
        category: u8,
        scratch: &mut Scratch,
        env: &mut impl Env,
    ) -> Result<(), Error> {
        let class = Class { kind: Kind::NOTE, category, private: item.private };
        let content = Note { text: item.text, uid: item.uid }.encode(&mut scratch.write).ok();
        self.simple(store, class, item.uid, content, env).await
    }

    async fn simple<F: NorFlash>(
        &mut self,
        store: &mut Store<'_, F>,
        class: Class,
        uid: &str,
        content: Option<&[u8]>,
        env: &mut impl Env,
    ) -> Result<(), Error> {
        let Some(content) = content else {
            self.counts.skipped += 1;
            return Ok(());
        };
        let found = self.find(store, class.kind, uid, None).await?;
        self.store(store, found, class, uid, content, env).await.map(drop)
    }
}

/// The number of a category by its name, made if there is none. 0, no
/// category, for an empty name or when all numbers are taken.
pub async fn category_for<F: NorFlash>(store: &mut Store<'_, F>, name: &str, env: &mut impl Env) -> Result<u8, Error> {
    let name = name.trim();
    if name.is_empty() {
        return Ok(0);
    }
    let mut free = None;
    let mut b = [0; BODY];
    for i in 1..=u8::MAX {
        match store.category_name(i, &mut b).await {
            Ok(n) if n.eq_ignore_ascii_case(name) => return Ok(i),
            Ok(_) => {}
            Err(Error::NotFound) => free = free.or(Some(i)),
            Err(e) => return Err(e),
        }
    }
    match free {
        Some(i) => store.set_category_name(i, name, env).await.map(|()| i),
        None => Ok(0),
    }
}

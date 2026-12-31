//! What is on the device, and how it looks as an entry of a file.

use crate::convert::{Bad, Converter, Rec, exceptions, named, origin, own_uid, uid, with_exceptions};
use crate::doc::{Doc, Form};
use crate::folder::{Found, with_days};
use crate::state::State;
use crate::trouble::Trouble;
use crate::work::{Progress, Tell};
use embedded_io_async::{Read, Write};
use hand_pim::record::{Contact, Event, Kind, Note, Origin, Task};
use hand_pim::store::{Class, category_id, is_category};
use hand_pim::sync::travels;
use hand_sync::{Client, Record};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Bytes of all records together. No device holds as much.
const MOST: usize = 64 << 20;
/// Records asked for before their size is looked at.
const AT_ONCE: usize = 256;

#[derive(Default)]
pub struct World {
    /// Records, and the names of categories.
    pub records: BTreeMap<u32, Rec>,
    /// Counters of deleted ones, also of those in the trash.
    pub deleted: BTreeMap<u32, u32>,
    /// Of those, the ones that were private.
    pub was_private: HashSet<u32>,
    /// On the list, but not to be read, or of a later version.
    pub odd: HashSet<u32>,
    pub left_out: bool,
    /// The device's counter when the list began.
    pub change: u32,
    /// Changed days of repeating events that are there.
    pub occurrences: HashMap<u32, BTreeMap<i32, u32>>,
    /// Records that are one day of an event in the folder, and those that
    /// stand there for themselves.
    pub(crate) days: HashSet<u32>,
    pub(crate) alone: HashSet<u32>,
}

fn readable(kind: Kind, content: &[u8]) -> bool {
    match kind {
        Kind::SYSTEM => std::str::from_utf8(content).is_ok(),
        Kind::EVENT => Event::decode(content).is_ok(),
        Kind::CONTACT => Contact::decode(content).is_ok(),
        Kind::TASK => Task::decode(content).is_ok(),
        Kind::NOTE => Note::decode(content).is_ok(),
        _ => false,
    }
}

impl World {
    /// Fetch what is not known from the last time.
    pub async fn load<S: Read + Write>(
        device: &mut Client<'_, S>,
        known: &State,
        tell: Option<Tell>,
    ) -> Result<Self, Trouble> {
        let mut w = World::default();
        let mut list = BTreeMap::new();
        let end = device
            .list(|e| match e {
                Some(e) if travels(e.id, e.kind) => _ = list.insert(e.id, e),
                Some(_) => {}
                None => list.clear(),
            })
            .await?;
        (w.left_out, w.change) = (end.left_out, end.change);
        let mut ask = Vec::new();
        for e in list.values() {
            if e.deleted {
                w.deleted.insert(e.id, e.change);
                if e.private {
                    w.was_private.insert(e.id);
                }
                continue;
            }
            let old = known.records.get(&e.id).and_then(|b| b.base.as_ref()).map(|v| &v.rec);
            match old.filter(|r| r.change == e.change && r.digest() == e.digest && r.class.kind == e.kind) {
                Some(r) => _ = w.records.insert(e.id, r.clone()),
                None => ask.push(e.id),
            }
        }
        let mut bytes = 0;
        let mut progress = Progress::new(tell.filter(|_| !ask.is_empty()), "Reading the device", ask.len());
        for ask in ask.chunks(AT_ONCE) {
            let one = |id, r: Option<Record>| {
                progress.step();
                bytes += r.map_or(0, |r| r.content.len());
                let fine = r.filter(|r| r.class.kind == list[&id].kind && readable(r.class.kind, r.content));
                let Some(r) = fine else {
                    w.odd.insert(id);
                    return;
                };
                let (class, change, modified) = (r.class, r.change, r.modified);
                w.records.insert(id, Rec { id, class, change, modified, content: r.content.to_vec() });
            };
            device.get(ask, one).await?;
            if bytes > MOST {
                return Err(hand_sync::Error::Broken.into());
            }
        }
        for (id, b) in known.records.iter().filter(|(_, b)| b.base.is_some()) {
            if b.key.day.is_some() {
                w.days.insert(*id)
            } else {
                w.alone.insert(*id)
            };
        }
        w.link();
        Ok(w)
    }

    /// After changes to `records`. If two of them are for the same day, only
    /// one can be that in the folder: the one that is it there already, or
    /// else the first. The other one stands for itself.
    pub fn link(&mut self) {
        let mut all = Vec::new();
        for r in self.records.values().filter(|r| r.class.kind == Kind::EVENT) {
            if let Some(o) = origin(&r.content)
                && self.is_series(o.event)
            {
                let rank = if self.days.contains(&r.id) { 0 } else { 1 + u8::from(self.alone.contains(&r.id)) };
                all.push((rank, r.id, o));
            }
        }
        all.sort_unstable_by_key(|(rank, id, _)| (*rank, *id));
        self.occurrences.clear();
        for (_, id, o) in all {
            if *self.occurrences.entry(o.event).or_default().entry(o.day).or_insert(id) == id {
                self.days.insert(id);
            }
        }
    }

    fn is_series(&self, id: u32) -> bool {
        self.records.get(&id).is_some_and(|r| r.class.kind == Kind::EVENT && origin(&r.content).is_none())
    }

    /// The repeating event that this record is one day of.
    pub fn series(&self, r: &Rec) -> Option<(&Rec, i32)> {
        let o = if r.class.kind == Kind::EVENT { origin(&r.content)? } else { return None };
        self.occurrences.get(&o.event)?.get(&o.day).filter(|id| **id == r.id)?;
        self.records.get(&o.event).map(|s| (s, o.day))
    }

    /// Whether a record is private on the device, or was when it was deleted.
    pub fn is_closed(&self, id: u32) -> bool {
        self.records.get(&id).map_or_else(|| self.was_private.contains(&id), |r| r.class.private)
    }

    pub fn days(&self, id: u32) -> Vec<i32> {
        self.occurrences.get(&id).map(|d| d.keys().copied().collect()).unwrap_or_default()
    }

    /// The name of a category: that for one kind, or else that for all.
    pub fn category(&self, kind: Kind, number: u8) -> &str {
        if number == 0 {
            return "";
        }
        let own = self.records.get(&category_id(kind, number)).or_else(|| self.records.get(&number.into()));
        own.and_then(|r| std::str::from_utf8(&r.content).ok()).map_or("", str::trim)
    }

    /// Everything but the names of categories.
    pub fn entries(&self) -> impl Iterator<Item = &Rec> {
        self.records.values().filter(|r| !is_category(r.id))
    }
}

/// The name that a record has from another program. One day of a repeating
/// event has that event's name, so it counts for nothing if it stands alone.
pub fn foreign_name(r: &Rec) -> String {
    if r.class.kind == Kind::EVENT && origin(&r.content).is_some() {
        return String::new();
    }
    uid(r.class.kind, &r.content)
}

/// Where a record belongs on the device.
pub struct Numbers {
    pub id: u32,
    /// Its repeating event.
    pub series: Option<u32>,
    pub category: u8,
    pub private: bool,
}

/// Turns records into entries and back.
pub struct Maker {
    pub convert: Converter,
    /// The names that records have in the folder.
    names: HashMap<u32, String>,
    used: HashSet<(u8, String)>,
}

impl Maker {
    pub fn new(convert: Converter) -> Self {
        Maker { convert, names: HashMap::new(), used: HashSet::new() }
    }

    /// A name that is in the folder.
    pub fn reserve(&mut self, kind: Kind, uid: &str) {
        self.used.insert((kind.0, uid.into()));
    }

    /// The record has this name in the folder already.
    pub fn is_named(&mut self, id: u32, uid: &str) {
        self.names.insert(id, uid.into());
    }

    /// Its name in the folder: the one from another program, unless another
    /// record has that already.
    pub fn name(&mut self, r: &Rec) -> String {
        if let Some(n) = self.names.get(&r.id) {
            return n.clone();
        }
        let foreign = foreign_name(r);
        let free = !foreign.is_empty() && self.used.insert((r.class.kind.0, foreign.clone()));
        let mut name = if free { foreign } else { own_uid(r.id) };
        let mut n = 1;
        // Another device's record of that number may be in the same folder.
        while !free && !self.used.insert((r.class.kind.0, name.clone())) {
            n += 1;
            name = format!("{:08x}-{n}@handos", r.id);
        }
        self.names.insert(r.id, name.clone());
        name
    }

    /// The name, if it has got one.
    pub fn named(&self, id: u32) -> Option<&str> {
        self.names.get(&id).map(String::as_str)
    }

    /// Take back the name that a record got without need.
    pub fn forget(&mut self, r: &Rec) {
        if let Some(n) = self.names.remove(&r.id) {
            self.used.remove(&(r.class.kind.0, n));
        }
    }

    /// A file with this record alone. `old` is the entry it is to replace.
    pub fn text(&mut self, w: &World, r: &Rec, old: Option<&[u8]>) -> Option<Vec<u8>> {
        let mut r = r.clone();
        if r.class.kind == Kind::EVENT {
            // A changed day whose record is not shown to us must at least
            // not appear as it was before the change.
            let there = w.occurrences.get(&r.id);
            let mut days = exceptions(&r.content);
            let hidden = |d: &(i32, bool)| d.1 && there.is_none_or(|t| !t.contains_key(&d.0));
            if days.iter().any(hidden) {
                days.iter_mut().filter(|d| hidden(d)).for_each(|d| d.1 = false);
                r.content = with_exceptions(&r.content, &days).ok()?;
            }
        }
        let name = self.name(&r);
        let series = w.series(&r).map(|(s, _)| s);
        let series_name = series.map(|s| self.name(s)).unwrap_or_default();
        let category = w.category(r.class.kind, r.class.category);
        self.convert.write(&r, &name, category, series.map(|s| (s, &series_name[..])), old)
    }

    /// The digest that [`crate::folder::Files::scan`] gives for that text.
    pub fn seen(&mut self, w: &World, r: &Rec) -> Option<u64> {
        let text = self.text(w, r, None)?;
        let read = if r.class.kind == Kind::NOTE {
            self.convert.note(&text).ok()?
        } else {
            let form = if r.class.kind == Kind::CONTACT { Form::Contacts } else { Form::Calendar };
            let doc = Doc::read(form, &text).ok()?;
            let zones: Vec<u8> = doc.zones().flatten().copied().collect();
            self.convert.read(form, &zones, doc.entries().next()?.1).ok()?
        };
        Some(with_days(read.digest(), &w.days(r.id)))
    }

    /// The record that an entry stands for. `like` is the version that the
    /// device has or had, for what files do not say.
    pub fn record(&self, w: &World, f: &Found, like: Option<&Rec>, n: Numbers, now: u32) -> Result<Rec, Bad> {
        let Numbers { id, series, category, private } = n;
        let kind = f.kind();
        let mut name = like.map(|l| uid(kind, &l.content)).unwrap_or_default();
        if name.is_empty() && f.read.uid != own_uid(id) && series.is_none() {
            // Also a name of ours that belongs to another number: under this
            // one it is to be found again.
            name.clone_from(&f.read.uid);
        }
        let origin = match (series, f.key.day) {
            (Some(event), Some(day)) => Some(Origin { event, day }),
            _ => like.and_then(|l| origin(&l.content)).filter(|o| !w.is_series(o.event)),
        };
        let mut content = f.read.content.clone();
        if kind == Kind::EVENT {
            let mut days = exceptions(&content);
            days.extend(f.days.iter().map(|d| (*d, true)));
            // Changed days that we are not shown stay marked.
            let there = w.occurrences.get(&id);
            let old = like.map(|l| exceptions(&l.content)).unwrap_or_default();
            days.extend(old.iter().filter(|d| d.1 && there.is_none_or(|t| !t.contains_key(&d.0))));
            if !days.is_empty() {
                content = with_exceptions(&content, &days)?;
            }
        }
        if !name.is_empty() || origin.is_some() {
            content = named(kind, &content, &name, origin)?;
        }
        let class = Class { kind, category, private };
        let modified = if f.read.modified == 0 { now } else { f.read.modified };
        Ok(Rec { id, class, change: 0, modified, content })
    }
}

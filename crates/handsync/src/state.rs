//! What handsync remembers, and its backups. Each file ends with a checksum;
//! a damaged one is refused, never taken for an empty one.

use crate::convert::Rec;
use crate::disk;
use crate::trouble::Trouble;
use hand_pim::record::{Kind, get_rule, put_rule};
use hand_pim::store::Class;
use hand_pim::wire::{In, Out};
use hand_pim::zone::ZoneRule;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;
use zeroize::{Zeroize, Zeroizing};

/// How an entry is found again in the folder.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    pub kind: u8,
    /// For a note the path of its file, for an entry without a name a mark
    /// of its contents.
    pub uid: String,
    /// The day of the repeating event that it replaces.
    pub day: Option<i32>,
}

/// A record that was the same on both sides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    /// Without contents if it is private and the owner does not let private
    /// ones go any more: see [`State::forget_private`].
    pub rec: Rec,
    /// [`Rec::digest`] of the whole record.
    pub digest: u64,
    /// The name of its category.
    pub category: String,
    /// The digest of the entry in the folder.
    pub seen: u64,
}

/// What is about to be done. If the sync breaks off, the next one sees by
/// this whether it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    /// Done if the device has this version.
    Up(Version),
    /// Done if the folder has it.
    Down(Version),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Based {
    pub key: Key,
    pub file: String,
    pub base: Option<Version>,
    pub next: Vec<Next>,
    /// With the present pairing. Otherwise a record missing on one side says
    /// nothing: the device may be a new one.
    pub agreed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// The owner's time zone at the last sync.
    pub here: Option<ZoneRule>,
    /// The last number given to a new record.
    pub last: u32,
    pub records: BTreeMap<u32, Based>,
}

pub struct Pairing {
    pub computer: [u8; 16],
    pub key: Zeroizing<[u8; 32]>,
    pub replica: u8,
    pub name: String,
    pub port: String,
    pub folder: String,
}

pub struct Backup {
    pub here: ZoneRule,
    /// The device kept something back, such as private records.
    pub left_out: bool,
    pub records: Vec<Rec>,
}

#[derive(Default)]
struct Put(Vec<u8>);

impl Put {
    fn number(&mut self, n: u32) {
        self.0.extend(n.to_le_bytes());
    }

    fn bytes(&mut self, b: &[u8]) {
        self.number(b.len() as u32);
        self.0.extend(b);
    }

    fn zone(&mut self, z: &ZoneRule) {
        let mut b = [0; 100];
        let mut o = Out::new(&mut b);
        // A rule is a few numbers and always fits.
        let done = put_rule(&mut o, z).is_ok();
        debug_assert!(done);
        let len = o.len();
        self.bytes(&b[..len]);
    }

    fn rec(&mut self, r: &Rec) {
        [r.id, r.change, r.modified].into_iter().for_each(|n| self.number(n));
        self.0.extend([r.class.kind.0, r.class.category, r.class.private.into()]);
        self.bytes(&r.content);
    }

    fn version(&mut self, v: &Version) {
        self.rec(&v.rec);
        self.0.extend(v.digest.to_le_bytes());
        self.bytes(v.category.as_bytes());
        self.0.extend(v.seen.to_le_bytes());
    }
}

struct Get<'a>(&'a [u8]);

impl<'a> Get<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn number(&mut self) -> Option<u32> {
        self.take(4)?.try_into().ok().map(u32::from_le_bytes)
    }

    fn long(&mut self) -> Option<u64> {
        self.take(8)?.try_into().ok().map(u64::from_le_bytes)
    }

    fn bytes(&mut self) -> Option<&'a [u8]> {
        let n = self.number()?;
        self.take(n as usize)
    }

    fn text(&mut self) -> Option<String> {
        String::from_utf8(self.bytes()?.to_vec()).ok()
    }

    fn zone(&mut self) -> Option<ZoneRule> {
        get_rule(&mut In(self.bytes()?))
    }

    fn rec(&mut self) -> Option<Rec> {
        let [id, change, modified] = [self.number()?, self.number()?, self.number()?];
        let class = Class { kind: Kind(self.byte()?), category: self.byte()?, private: self.byte()? != 0 };
        Some(Rec { id, class, change, modified, content: self.bytes()?.to_vec() })
    }

    fn version(&mut self) -> Option<Version> {
        let (rec, digest, category, seen) = (self.rec()?, self.long()?, self.text()?, self.long()?);
        Some(Version { rec, digest, category, seen })
    }
}

fn save(path: &Path, head: &str, body: Put) -> Result<(), Trouble> {
    let mut all = Zeroizing::new(head.as_bytes().to_vec());
    all.extend(&*Zeroizing::new(body.0));
    let sum = Sha256::digest(&all[..]);
    all.extend(&sum[..]);
    disk::replace(path, &all, false).map(|_| ()).map_err(|e| Trouble::file(path, &e))
}

/// Give `read` what [`save`] has written. `None` if there is no such file.
fn load<T>(path: &Path, head: &str, read: impl FnOnce(&mut Get) -> Option<T>) -> Result<Option<T>, Trouble> {
    let Some(all) = disk::read(path).map_err(|e| Trouble::file(path, &e))?.map(Zeroizing::new) else {
        return Ok(None);
    };
    let whole = all.split_last_chunk::<32>().filter(|(all, sum)| Sha256::digest(all)[..] == sum[..]);
    let mut get = Get(whole.and_then(|(all, _)| all.strip_prefix(head.as_bytes())).unwrap_or(&[]));
    let read = if whole.is_some() { read(&mut get).filter(|_| get.0.is_empty()) } else { None };
    let damaged = || Trouble::File(path.display().to_string(), "damaged, or from another version of handsync".into());
    read.map(Some).ok_or_else(damaged)
}

const STATE: &str = "handsync state 2\n";
const PAIRING: &str = "handsync pairing 1\n";
const BACKUP: &str = "HandOS backup 1\n";

impl Version {
    /// Real contents have one byte at least.
    pub fn is_whole(&self) -> bool {
        !self.rec.content.is_empty()
    }

    pub fn title(&self) -> String {
        if self.is_whole() { self.rec.title() } else { "a private entry".into() }
    }
}

impl State {
    /// Take the contents out of everything private, and of what `hidden`
    /// names: what is left is enough to see whether it has changed. If both
    /// sides have, both versions are kept then. Returns whether there was any.
    pub fn forget_private(&mut self, hidden: impl Fn(u32) -> bool) -> bool {
        let mut any = false;
        for (id, b) in &mut self.records {
            let next = b.next.iter_mut().map(|n| match n {
                Next::Up(v) | Next::Down(v) => v,
            });
            for v in b.base.iter_mut().chain(next).filter(|v| v.is_whole() && (v.rec.class.private || hidden(*id))) {
                v.rec.content.zeroize();
                v.rec.content = Vec::new();
                any = true;
            }
        }
        any
    }

    pub fn load(path: &Path) -> Result<Self, Trouble> {
        let state = load(path, STATE, |g| {
            let here = if g.byte()? != 0 { Some(g.zone()?) } else { None };
            let mut s = State { here, last: g.number()?, records: BTreeMap::new() };
            for _ in 0..g.number()? {
                let id = g.number()?;
                let kind = g.byte()?;
                let day = if g.byte()? != 0 { Some(g.number()? as i32) } else { None };
                let key = Key { kind, uid: g.text()?, day };
                let (file, agreed) = (g.text()?, g.byte()? != 0);
                let base = if g.byte()? != 0 { Some(g.version()?) } else { None };
                let mut next = Vec::new();
                for _ in 0..g.byte()? {
                    next.push(if g.byte()? == 0 { Next::Up(g.version()?) } else { Next::Down(g.version()?) });
                }
                s.records.insert(id, Based { key, file, base, next, agreed });
            }
            Some(s)
        })?;
        Ok(state.unwrap_or_default())
    }

    /// After a new pairing: the device may be another one, or erased. What was
    /// begun with the last one says nothing.
    pub fn paired_anew(&mut self) {
        self.records.retain(|_, b| b.base.is_some());
        for b in self.records.values_mut() {
            b.agreed = false;
            b.next.clear();
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), Trouble> {
        let mut p = Put::default();
        p.0.push(self.here.is_some().into());
        if let Some(z) = &self.here {
            p.zone(z);
        }
        p.number(self.last);
        p.number(self.records.len() as u32);
        for (id, b) in &self.records {
            p.number(*id);
            p.0.extend([b.key.kind, b.key.day.is_some().into()]);
            if let Some(day) = b.key.day {
                p.number(day as u32);
            }
            p.bytes(b.key.uid.as_bytes());
            p.bytes(b.file.as_bytes());
            p.0.extend([u8::from(b.agreed), u8::from(b.base.is_some())]);
            if let Some(v) = &b.base {
                p.version(v);
            }
            p.0.push(b.next.len() as u8);
            for n in &b.next {
                let (Next::Up(v) | Next::Down(v)) = n;
                p.0.push(matches!(n, Next::Down(_)).into());
                p.version(v);
            }
        }
        save(path, STATE, p)
    }
}

impl Pairing {
    pub fn load(path: &Path) -> Result<Option<Self>, Trouble> {
        load(path, PAIRING, |g| {
            Some(Pairing {
                computer: g.take(16)?.try_into().ok()?,
                key: Zeroizing::new(g.take(32)?.try_into().ok()?),
                replica: g.byte()?,
                name: g.text()?,
                port: g.text()?,
                folder: g.text()?,
            })
        })
    }

    pub fn save(&self, path: &Path) -> Result<(), Trouble> {
        let mut p = Put::default();
        p.0.reserve_exact(1024 + self.port.len() + self.folder.len());
        p.0.extend(self.computer);
        p.0.extend(&self.key[..]);
        p.0.push(self.replica);
        [&self.name, &self.port, &self.folder].into_iter().for_each(|t| p.bytes(t.as_bytes()));
        save(path, PAIRING, p)
    }
}

impl Backup {
    pub fn load(path: &Path) -> Result<Option<Self>, Trouble> {
        load(path, BACKUP, |g| {
            let mut b = Backup { left_out: g.byte()? != 0, here: g.zone()?, records: Vec::new() };
            for _ in 0..g.number()? {
                b.records.push(g.rec()?);
            }
            Some(b)
        })
    }

    pub fn save<'a>(
        path: &Path,
        here: &ZoneRule,
        left_out: bool,
        records: impl ExactSizeIterator<Item = &'a Rec>,
    ) -> Result<(), Trouble> {
        let mut p = Put::default();
        p.0.push(left_out.into());
        p.zone(here);
        p.number(records.len() as u32);
        records.for_each(|r| p.rec(r));
        save(path, BACKUP, p)
    }
}

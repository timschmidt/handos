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
use std::collections::{BTreeMap, HashMap};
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

/// Makes names and digests of private entries into something that nobody can
/// read, and that still can be compared. Lies in the state too, so whoever has
/// that file can try out what they guess; without a guess there is nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Salt([u8; 16]);

/// In front of names that were made unreadable. No file and no entry has one
/// like that.
const SEALED: char = '\u{1}';

impl Salt {
    fn mix(self, what: &[u8]) -> [u8; 32] {
        Sha256::new_with_prefix(self.0).chain_update(what).finalize().into()
    }

    /// What becomes of a digest.
    pub fn number(self, n: u64) -> u64 {
        let [a, ..] = *self.mix(&n.to_le_bytes()).as_chunks::<8>().0 else { return 0 };
        u64::from_le_bytes(a)
    }

    pub fn name(self, name: &str) -> String {
        let hex = self.mix(name.as_bytes())[..16].iter().map(|b| format!("{b:02x}")).collect::<String>();
        format!("{SEALED}{hex}")
    }

    pub fn key(self, key: &Key) -> Key {
        let day = key.day.map(|d| self.number(u64::from(d as u32)) as i32);
        Key { kind: key.kind, uid: self.name(&key.uid), day }
    }

    /// Whether the version is a record with this digest.
    pub fn is(self, v: &Version, digest: u64) -> bool {
        v.digest == if v.is_whole() { digest } else { self.number(digest) }
    }

    /// Whether its entry in the folder had this digest.
    pub fn saw(self, v: &Version, seen: u64) -> bool {
        v.seen == if v.is_whole() { seen } else { self.number(seen) }
    }

    pub fn is_in(self, v: &Version, category: &str) -> bool {
        if v.is_whole() { v.category == category } else { v.category == self.name(category) }
    }

    /// What is noted for an entry, by its key or by what became of that.
    pub fn find<'a, T>(self, map: &'a HashMap<Key, T>, key: &Key) -> Option<&'a T> {
        map.get(key).or_else(|| map.get(&self.key(key)))
    }

    fn seal(self, v: &mut Version) {
        v.rec.content.zeroize();
        (v.rec.content, v.rec.modified) = (Vec::new(), 0);
        (v.digest, v.seen) = (self.number(v.digest), self.number(v.seen));
        v.category = self.name(&v.category);
    }
}

/// A record that was the same on both sides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    /// Without contents if it is private and the owner does not let private
    /// ones go any more: see [`State::forget_private`]. What follows here can
    /// be compared only by [`Salt`] then.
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
    /// Its entry was missing in the folder at the last sync already.
    pub gone: bool,
}

impl Based {
    pub fn is_private(&self) -> bool {
        let next = self.next.iter().map(|(Next::Up(v) | Next::Down(v))| v);
        self.base.iter().chain(next).any(|v| v.rec.class.private)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// The owner's time zone at the last sync.
    pub here: Option<ZoneRule>,
    /// The last number given to a new record.
    pub last: u32,
    pub salt: Salt,
    pub records: BTreeMap<u32, Based>,
}

pub struct Pairing {
    pub computer: [u8; 16],
    pub key: Zeroizing<[u8; 32]>,
    pub replica: u8,
    pub name: String,
    pub port: String,
    pub folder: String,
    /// From before version 3 of the protocol: the key is good for nothing now,
    /// but pairing again keeps the rest.
    pub is_old: bool,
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

fn whole(head: &str, body: Put) -> Zeroizing<Vec<u8>> {
    let mut all = Zeroizing::new(head.as_bytes().to_vec());
    all.extend(&*Zeroizing::new(body.0));
    let sum = Sha256::digest(&all[..]);
    all.extend(&sum[..]);
    all
}

fn save(path: &Path, head: &str, body: Put) -> Result<(), Trouble> {
    let all = whole(head, body);
    disk::replace(path, &all, false).map(|_| ()).map_err(|e| Trouble::file(path, &e))
}

/// Give `read` what [`whole`] has put together. `None` if there is no such file.
/// `help`: what to do if it cannot be read.
fn load<T>(
    path: &Path,
    head: &str,
    help: &str,
    read: impl FnOnce(&mut Get) -> Option<T>,
) -> Result<Option<T>, Trouble> {
    let Some(all) = disk::read(path).map_err(|e| Trouble::file(path, &e))?.map(Zeroizing::new) else {
        return Ok(None);
    };
    let whole = all.split_last_chunk::<32>().filter(|(all, sum)| Sha256::digest(all)[..] == sum[..]);
    let mut get = Get(whole.and_then(|(all, _)| all.strip_prefix(head.as_bytes())).unwrap_or(&[]));
    let read = if whole.is_some() { read(&mut get).filter(|_| get.0.is_empty()) } else { None };
    let damaged =
        || Trouble::File(path.display().to_string(), format!("damaged, or from another version of handsync.{help}"));
    read.map(Some).ok_or_else(damaged)
}

const STATE: &str = "handsync state 3\n";
const PAIRING: &str = "handsync pairing 2\n";
/// The same with a key that could be worked out one day from a recording of the
/// pairing. Devices know none of these any more.
const OLD_PAIRING: &str = "handsync pairing 1\n";
const BACKUP: &str = "HandOS backup 1\n";

const STATE_HELP: &str = " Delete this file and run handsync again; no entry is lost by that. The next sync \
                          then compares everything as if it were the first: entries that differ are kept in both \
                          versions, and what you have deleted on one side since the last sync comes back. Look \
                          first whether your private entries still say so in their files: a missing line cannot be \
                          noticed then.";
const PAIRING_HELP: &str = " Delete this file and pair again.";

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
    /// names, and make their names and digests unreadable: what is left is
    /// enough to see whether it has changed. If both sides have, both versions
    /// are kept then. Returns whether there was any.
    pub fn forget_private(&mut self, hidden: impl Fn(u32) -> bool) -> bool {
        let mut any = false;
        for (id, b) in &mut self.records {
            let next = b.next.iter_mut().map(|n| match n {
                Next::Up(v) | Next::Down(v) => v,
            });
            let mut sealed = false;
            for v in b.base.iter_mut().chain(next) {
                if v.is_whole() && (v.rec.class.private || hidden(*id)) {
                    self.salt.seal(v);
                    any = true;
                }
                sealed |= !v.is_whole();
            }
            if sealed && !b.key.uid.starts_with(SEALED) {
                b.key = self.salt.key(&b.key);
                if b.key.kind == Kind::NOTE.0 {
                    // The name of the file is its title.
                    b.file = self.salt.name(&b.file);
                }
                any = true;
            }
        }
        any
    }

    pub fn load(path: &Path) -> Result<Self, Trouble> {
        let state = load(path, STATE, STATE_HELP, |g| {
            let here = if g.byte()? != 0 { Some(g.zone()?) } else { None };
            let (last, salt) = (g.number()?, Salt(g.take(16)?.try_into().ok()?));
            let mut s = State { here, last, salt, records: BTreeMap::new() };
            for _ in 0..g.number()? {
                let id = g.number()?;
                let kind = g.byte()?;
                let day = if g.byte()? != 0 { Some(g.number()? as i32) } else { None };
                let key = Key { kind, uid: g.text()?, day };
                let (file, agreed, gone) = (g.text()?, g.byte()? != 0, g.byte()? != 0);
                let base = if g.byte()? != 0 { Some(g.version()?) } else { None };
                let mut next = Vec::new();
                for _ in 0..g.byte()? {
                    next.push(if g.byte()? == 0 { Next::Up(g.version()?) } else { Next::Down(g.version()?) });
                }
                s.records.insert(id, Based { key, file, base, next, agreed, gone });
            }
            Some(s)
        })?;
        let mut state = state.unwrap_or_default();
        if state.salt == Salt::default() {
            let none = |e| Trouble::Other(format!("No random numbers from the system: {e}"));
            getrandom::fill(&mut state.salt.0).map_err(none)?;
        }
        Ok(state)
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
        p.0.extend(self.salt.0);
        p.number(self.records.len() as u32);
        for (id, b) in &self.records {
            p.number(*id);
            p.0.extend([b.key.kind, b.key.day.is_some().into()]);
            if let Some(day) = b.key.day {
                p.number(day as u32);
            }
            p.bytes(b.key.uid.as_bytes());
            p.bytes(b.file.as_bytes());
            p.0.extend([b.agreed, b.gone, b.base.is_some()].map(u8::from));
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
        let is_old = disk::read(path).is_ok_and(|all| {
            all.is_some_and(|all| {
                let all = Zeroizing::new(all);
                all.starts_with(OLD_PAIRING.as_bytes())
            })
        });
        load(path, if is_old { OLD_PAIRING } else { PAIRING }, PAIRING_HELP, |g| {
            Some(Pairing {
                is_old,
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
        load(path, BACKUP, "", |g| {
            let mut b = Backup { left_out: g.byte()? != 0, here: g.zone()?, records: Vec::new() };
            for _ in 0..g.number()? {
                b.records.push(g.rec()?);
            }
            Some(b)
        })
    }

    /// What its file is to hold.
    pub fn bytes<'a>(
        here: &ZoneRule,
        left_out: bool,
        records: impl ExactSizeIterator<Item = &'a Rec>,
    ) -> Zeroizing<Vec<u8>> {
        let mut p = Put::default();
        p.0.push(left_out.into());
        p.zone(here);
        p.number(records.len() as u32);
        records.for_each(|r| p.rec(r));
        whole(BACKUP, p)
    }
}

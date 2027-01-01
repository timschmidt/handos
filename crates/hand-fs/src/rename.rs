//! `rename`: the new entry is written before the old one goes, so that a power cut never loses the file. In between
//! two entries own the same clusters, which would be fatal once one of them is removed. A record of the move, one
//! sector in the hidden file `/.handos/rename.jnl`, says that this is the state of the card; the next mount then
//! finishes the move or takes it back.
//!
//! The steps: record written, new entry written, replaced entry removed, `..` of a moved FAT folder set, old entry
//! removed, record cleared, clusters of the replaced file freed. All but the last can be repeated from the record.

use crate::block::BlockDevice;
use crate::cache::Kind;
use crate::dir::{
    ATTR_ARCHIVE, ATTR_DIR, DirSpec, EntryInfo, EntryLoc, NewEntry, NoSink, Plan, components, set_checksum,
    validate_name,
};
use crate::volume::{Chain, FsKind, Volume, rd16, rd32, rd64};
use crate::{Error, Result};

const FOLDER: &str = ".handos";
const FILE: &str = "rename.jnl";
const PATH: &str = "/.handos/rename.jnl";
const HIDDEN: u8 = 0x02;
const SYSTEM: u8 = 0x04;
/// Slots of the longest name: 1 + 20 (FAT), 2 + 17 (exFAT).
const SLOTS: usize = 21;
const MAGIC: [u8; 4] = *b"HMV1";
/// What the record says is going on (byte 4).
const MOVE: u8 = 1;
const GROWTH: u8 = 2;
/// Bytes of a [`Set`] in the record.
const SET: usize = 78;

/// An entry set as the record describes it: enough to know it again, and each of its slots by a checksum.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Set {
    start: EntryLoc,
    count: u8,
    first: u32,
    size: u64,
    /// FAT: the short name; exFAT: length and hash of the name.
    tag: [u8; 11],
    sums: [u16; SLOTS],
}

impl Set {
    fn new(start: EntryLoc, count: u8) -> Set {
        Set { start, count, first: 0, size: 0, tag: [0; 11], sums: [0; SLOTS] }
    }

    /// Take in slot `k`; to be called for all of them.
    fn add(&mut self, exfat: bool, k: u8, e: &[u8; 32]) {
        if let Some(s) = self.sums.get_mut(usize::from(k)) {
            *s = set_checksum(0, e, false);
        }
        if exfat && k == 1 {
            self.tag[..3].copy_from_slice(&e[3..6]);
            (self.first, self.size) = (rd32(e, 20), rd64(e, 24));
        } else if !exfat && k + 1 == self.count {
            self.tag.copy_from_slice(&e[..11]);
            self.first = (u32::from(rd16(e, 20)) << 16) | u32::from(rd16(e, 26));
            self.size = u64::from(rd32(e, 28));
        }
    }

    fn put(&self, to: &mut [u8]) {
        to[..4].copy_from_slice(&self.start.cluster.to_le_bytes());
        to[4..8].copy_from_slice(&self.start.off.to_le_bytes());
        to[8..12].copy_from_slice(&self.first.to_le_bytes());
        to[12..20].copy_from_slice(&self.size.to_le_bytes());
        to[20] = u8::from(self.start.contig);
        to[21] = self.count;
        to[22..33].copy_from_slice(&self.tag);
        for (d, s) in to[34..34 + 2 * SLOTS].as_chunks_mut::<2>().0.iter_mut().zip(self.sums) {
            *d = s.to_le_bytes();
        }
    }

    fn get(from: &[u8]) -> Set {
        let start = EntryLoc { cluster: rd32(from, 0), off: rd32(from, 4), contig: from[20] != 0 };
        let mut set = Set::new(start, from[21]);
        (set.first, set.size) = (rd32(from, 8), rd64(from, 12));
        set.tag.copy_from_slice(&from[22..33]);
        for (k, s) in set.sums.iter_mut().enumerate() {
            *s = rd16(from, 34 + 2 * k);
        }
        set
    }
}

/// One move.
struct Move {
    old: Set,
    new: Set,
    replaced: Option<Set>,
    /// A moved FAT folder's new parent, for its `..`.
    up: Option<u32>,
}

/// How an entry set on the card compares with the record.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Found {
    Same,
    /// The same entry, but with other contents: another program wrote the file.
    Edited,
    /// Another entry is in its place.
    Other,
    Gone,
}

/// A record in a damaged state is no reason to fail: what it names is then not there.
fn unless_corrupt<T, E>(r: Result<T, E>, other: T) -> Result<T, E> {
    match r {
        Err(Error::Corrupt) => Ok(other),
        r => r,
    }
}

impl<D: BlockDevice> Volume<'_, D> {
    /// Rename or move a file or directory. An existing *file* at `to` is replaced.
    ///
    /// A power cut at any moment leaves the file under one of the two names, or under both until the next mount that
    /// may write; a replaced file is there or replaced, and at worst its clusters stay marked as used. If the card
    /// fails in the middle and the move can neither be finished nor taken back, the volume becomes read-only until
    /// it is mounted again.
    ///
    /// The first rename on a card makes the hidden file `/.handos/rename.jnl` (one cluster), whatever the write
    /// prefix is; that file itself cannot be renamed. Until the end both names need their slots: in a full root
    /// folder of FAT12 or FAT16 the call returns `DirectoryFull` and changes nothing.
    pub async fn rename(&mut self, from: &str, to: &str) -> Result<(), D::Error> {
        self.check_prefix(from)?;
        self.check_prefix(to)?;
        self.begin_write().await?;
        // First of all: making the record can lengthen folders on the way to `from` and `to`.
        let (lba, own) = self.record_place().await?;
        self.recover(lba).await?;
        let src = self.walk(from).await?;
        if src.name.is_empty() {
            return Err(Error::InvalidName);
        }
        let si = src.info.ok_or(Error::NotFound)?;
        if si.is_dir() {
            // refuse moving a directory into itself
            let mut a = components(to);
            let inside = components(from).all(|c| a.next().is_some_and(|x| crate::unicode::eq_ignore_case(x, c)));
            if inside && a.next().is_some() {
                return Err(Error::InvalidName);
            }
        }
        let dst = self.walk(to).await?;
        if dst.name.is_empty() {
            return Err(Error::InvalidName);
        }
        validate_name::<D::Error>(dst.name)?;
        let di = dst.info.filter(|d| d.start != si.start);
        if di.is_some_and(|d| d.is_dir() || si.is_dir()) {
            return Err(Error::AlreadyExists);
        }
        if si.first_cluster == own || di.is_some_and(|d| d.first_cluster == own) {
            return Err(Error::InvalidName);
        }
        let ne = NewEntry {
            attr: si.attr,
            first: si.first_cluster,
            size: si.size,
            valid: si.valid,
            contig: si.contig,
            created: si.created,
            modified: si.modified,
        };
        let mut parent = dst.parent;
        let ignore = [si.start, di.map_or(EntryLoc::NONE, |d| d.start)];
        let plan = self.plan_entry(&mut parent, dst.name, &ne, ignore, Some(lba)).await?;
        let exfat = self.g.is_exfat();
        let mut new = Set::new(plan.start(), plan.need as u8);
        for k in 0..new.count {
            new.add(exfat, k, &plan.slot(dst.name, &ne, u32::from(k)));
        }
        let root = self.spec_root().first;
        let up = (si.is_dir() && !exfat && parent.first != src.parent.first).then_some(if parent.first == root {
            0
        } else {
            parent.first
        });
        let old = self.set_of(&si).await?;
        let replaced = match &di {
            Some(d) => Some(self.set_of(d).await?),
            None => None,
        };
        if si.is_dir() {
            self.forget_walks();
        }
        let m = Move { old, new, replaced, up };
        if let Err(e) = self.make_move(lba, &m, &plan, dst.name, &ne).await {
            match self.recover(lba).await {
                Ok(true) => {}
                Ok(false) => return Err(e),
                Err(_) => {
                    self.read_only = true;
                    return Err(e);
                }
            }
        }
        match &di {
            Some(d) => self.free_entry_clusters(d).await,
            None => Ok(()),
        }
    }

    async fn make_move(&mut self, lba: u32, m: &Move, plan: &Plan, name: &str, ne: &NewEntry) -> Result<(), D::Error> {
        self.write_record(lba, MOVE, m.up, [Some(&m.old), Some(&m.new), m.replaced.as_ref()]).await?;
        self.put_entry(plan, name, ne).await?;
        self.settle().await?;
        self.finish_move(m).await?;
        self.clear_record(lba).await
    }

    /// Everything after the new entry is on the card.
    async fn finish_move(&mut self, m: &Move) -> Result<(), D::Error> {
        if let Some(d) = &m.replaced {
            let there = self.look(d).await?;
            if matches!(there, Found::Same | Found::Gone) {
                self.wipe(d, there == Found::Same).await?;
            }
        }
        if let Some(up) = m.up
            && self.g.valid_cluster(m.old.first)
        {
            let dots = EntryLoc { cluster: m.old.first, off: 32, contig: false };
            self.modify_entry(dots, |e| {
                if &e[..2] == b".." {
                    e[20..22].copy_from_slice(&((up >> 16) as u16).to_le_bytes());
                    e[26..28].copy_from_slice(&(up as u16).to_le_bytes());
                }
            })
            .await?;
        }
        self.settle().await?;
        let there = self.look(&m.old).await?;
        if there != Found::Other {
            self.wipe(&m.old, there != Found::Gone).await?;
        }
        self.settle().await
    }

    /// After mounting a volume that was not unmounted: repair a move that a power cut stopped. Errors of the card do
    /// not stop the mount, but nothing may then be written.
    pub(crate) async fn recover_at_mount(&mut self) -> Result<(), D::Error> {
        if self.read_only || !self.was_in_use().await? {
            return Ok(());
        }
        if let Some((lba, _)) = self.find_record().await.unwrap_or(None)
            && self.recover(lba).await.is_err()
        {
            self.read_only = true;
        }
        Ok(())
    }

    /// Repair what the record says was going on. True if that was a move and it is now complete.
    async fn recover(&mut self, lba: u32) -> Result<bool, D::Error> {
        let Some((what, up, [old, new, replaced])) = self.read_record(lba).await? else {
            return Ok(false);
        };
        let mut done = false;
        if what == GROWTH {
            // A folder's length and the checksum over it are in two sectors: bring them together.
            if self.look_loosely(&new).await? {
                unless_corrupt(self.exfat_fix_checksum(new.start).await, ())?;
            }
        } else {
            let there = (self.look(&old).await?, self.look(&new).await?);
            match there {
                // Another program went on with the file under its old name.
                (Found::Edited, Found::Same) => self.wipe(&new, true).await?,
                (Found::Edited, Found::Edited) | (_, Found::Other) => {}
                (_, Found::Gone) => self.wipe(&new, false).await?,
                (_, Found::Same | Found::Edited) => {
                    let replaced = (replaced.count > 0).then_some(replaced);
                    unless_corrupt(self.finish_move(&Move { old, new, replaced, up }).await, ())?;
                    done = true;
                }
            }
        }
        self.settle().await?;
        self.clear_record(lba).await?;
        Ok(done)
    }

    async fn settle(&mut self) -> Result<(), D::Error> {
        self.cache.flush(&mut self.dev).await?;
        self.dev.sync().await.map_err(Error::Io)
    }

    // ------------------------------------------------------------ entry sets

    async fn set_of(&mut self, info: &EntryInfo) -> Result<Set, D::Error> {
        self.read_set(info.start, info.count).await
    }

    async fn read_set(&mut self, start: EntryLoc, count: u8) -> Result<Set, D::Error> {
        let mut set = Set::new(start, count);
        let mut l = start;
        for k in 0..count {
            if k > 0 {
                l = self.loc_next(l).await?;
            }
            let e = self.raw_at(l.cluster, l.off).await?;
            set.add(self.g.is_exfat(), k, &e);
        }
        Ok(set)
    }

    /// Whether the folder cluster of a recorded set can still be one: another program may have removed the folder.
    async fn has_place(&mut self, set: &Set) -> Result<bool, D::Error> {
        let l = set.start;
        if !l.off.is_multiple_of(32) || !(1..=SLOTS as u8).contains(&set.count) {
            return Ok(false);
        }
        if l.cluster == 0 {
            return Ok(matches!(self.g.kind, FsKind::Fat12 | FsKind::Fat16) && l.off < self.g.root_entries * 32);
        }
        Ok(l.off < self.g.cluster_bytes() && self.g.valid_cluster(l.cluster) && !self.is_free(l.cluster).await?)
    }

    /// Compare a recorded set with what is in its place now.
    async fn look(&mut self, set: &Set) -> Result<Found, D::Error> {
        if !unless_corrupt(self.has_place(set).await, false)? {
            return Ok(Found::Gone);
        }
        let l = set.start;
        let spec = DirSpec { first: l.cluster, contig: l.contig, len: u64::from(set.count) * 32, self_loc: l };
        let mut pos = crate::dir::DirPos { cluster: l.cluster, off: l.off, ..crate::dir::DirPos::NONE };
        let found = unless_corrupt(self.next_set(&spec, &mut pos, &mut NoSink, None, u32::MAX).await, None)?;
        // A set that starts later is only looked at for its slots.
        let Some(info) = found.filter(|i| i.index == 0) else { return Ok(Found::Gone) };
        let now = self.set_of(&info).await?;
        Ok(if info.count != set.count || now.tag != set.tag {
            Found::Other
        } else if (now.first, now.size) == (set.first, set.size) {
            Found::Same
        } else {
            Found::Edited
        })
    }

    /// The same for an exFAT set whose checksum may be wrong.
    async fn look_loosely(&mut self, set: &Set) -> Result<bool, D::Error> {
        if !self.g.is_exfat() || !unless_corrupt(self.has_place(set).await, false)? {
            return Ok(false);
        }
        let head = self.raw_at(set.start.cluster, set.start.off).await?;
        let now = unless_corrupt(self.read_set(set.start, set.count).await, Set::new(EntryLoc::NONE, 0))?;
        Ok(head[0] == 0x85 && head[1].checked_add(1) == Some(now.count) && (now.tag, now.first) == (set.tag, set.first))
    }

    /// Mark the slots of a set as deleted: all of them, or of a set that is no longer whole those that still hold
    /// what the record says.
    async fn wipe(&mut self, set: &Set, whole: bool) -> Result<(), D::Error> {
        if !unless_corrupt(self.has_place(set).await, false)? {
            return Ok(());
        }
        let exfat = self.g.is_exfat();
        let mut l = set.start;
        for k in 0..set.count {
            if k > 0 {
                match self.loc_next(l).await {
                    Ok(next) => l = next,
                    Err(Error::Corrupt) => return Ok(()),
                    Err(e) => return Err(e),
                }
            }
            let e = self.raw_at(l.cluster, l.off).await?;
            let used = if exfat { e[0] & 0x80 != 0 } else { e[0] != 0 && e[0] != 0xE5 };
            let sum = set.sums.get(usize::from(k)).copied();
            if used && (whole || sum == Some(set_checksum(0, &e, false))) {
                self.modify_entry(l, |e| e[0] = if exfat { e[0] & 0x7F } else { 0xE5 }).await?;
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------ the record

    /// The sector of the record and its cluster, if the file is there.
    async fn find_record(&mut self) -> Result<Option<(u32, u32)>, D::Error> {
        let info = match self.walk(PATH).await {
            Ok(w) => w.info,
            Err(Error::NotFound) => None,
            Err(e) => return Err(e),
        };
        Ok(info
            .filter(|i| !i.is_dir() && i.size >= 512 && self.g.valid_cluster(i.first_cluster))
            .map(|i| (self.g.cluster_lba(i.first_cluster), i.first_cluster)))
    }

    /// The same, with the file made if it is missing.
    async fn record_place(&mut self) -> Result<(u32, u32), D::Error> {
        if let Some(place) = self.find_record().await? {
            return Ok(place);
        }
        let folder = self.walk(FOLDER).await?;
        if folder.info.is_none() {
            self.make_dir(folder.parent, FOLDER, ATTR_DIR).await?;
        }
        let file = self.walk(PATH).await?;
        if let Some(i) = file.info {
            // Not one of ours: cut short by a repair program, or a folder.
            if i.is_dir() {
                return Err(Error::AlreadyExists);
            }
            self.delete_entry(&i).await?;
            self.settle().await?;
            self.free_entry_clusters(&i).await?;
        }
        let c = self.alloc_cluster(0, true).await?;
        let lba = self.g.cluster_lba(c);
        self.clear_record(lba).await?;
        let now = self.now;
        let attr = ATTR_ARCHIVE | HIDDEN | SYSTEM;
        let ne = NewEntry { attr, first: c, size: 512, valid: 512, contig: false, created: now, modified: now };
        let mut parent = file.parent;
        if let Err(e) = self.create_entry(&mut parent, FILE, ne).await {
            self.free_chain(c, Chain::Row(1), None).await?;
            return Err(e);
        }
        self.settle().await?;
        Ok((lba, c))
    }

    /// Before a folder is made longer whose own entry at `loc` has its length and its checksum in two sectors.
    pub(crate) async fn record_growth(&mut self, lba: u32, loc: EntryLoc) -> Result<(), D::Error> {
        let count = self.raw_at(loc.cluster, loc.off).await?[1].saturating_add(1);
        let set = self.read_set(loc, count).await?;
        self.write_record(lba, GROWTH, None, [None, Some(&set), None]).await
    }

    async fn write_record(
        &mut self,
        lba: u32,
        what: u8,
        up: Option<u32>,
        sets: [Option<&Set>; 3],
    ) -> Result<(), D::Error> {
        self.settle().await?;
        let serial = self.g.serial;
        let i = self.cache.load(&mut self.dev, lba, Kind::Meta, true).await?;
        let s = self.cache.data_mut(i);
        s[..4].copy_from_slice(&MAGIC);
        s[4] = what;
        s[5] = u8::from(up.is_some());
        s[8..12].copy_from_slice(&serial.to_le_bytes());
        s[12..16].copy_from_slice(&up.unwrap_or(0).to_le_bytes());
        for (to, set) in s[16..].as_chunks_mut::<SET>().0.iter_mut().zip(sets) {
            if let Some(set) = set {
                set.put(to);
            }
        }
        let sum = check(s);
        s[508..].copy_from_slice(&sum.to_le_bytes());
        self.settle().await
    }

    pub(crate) async fn clear_record(&mut self, lba: u32) -> Result<(), D::Error> {
        let i = self.cache.load(&mut self.dev, lba, Kind::Meta, true).await?;
        self.cache.data_mut(i)[..4].copy_from_slice(&MAGIC);
        self.settle().await
    }

    /// The record if it is whole, of this volume, and something was going on: what, `up`, and old, new and replaced.
    async fn read_record(&mut self, lba: u32) -> Result<Option<(u8, Option<u32>, [Set; 3])>, D::Error> {
        let i = self.cache.load(&mut self.dev, lba, Kind::Meta, false).await?;
        let s = self.cache.data(i);
        let whole = s[..4] == MAGIC && rd32(s, 508) == check(s) && rd32(s, 8) == self.g.serial;
        if !whole || !matches!(s[4], MOVE | GROWTH) {
            return Ok(None);
        }
        let set = |n: usize| Set::get(&s[16 + n * SET..16 + (n + 1) * SET]);
        Ok(Some((s[4], (s[5] != 0).then(|| rd32(s, 12)), [set(0), set(1), set(2)])))
    }
}

fn check(s: &[u8; 512]) -> u32 {
    s[..508].iter().fold(0, |sum, &b| crate::format::sum32(sum, b))
}

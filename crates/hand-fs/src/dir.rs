//! Directories: positions, entry-set parsing (FAT short/long names, exFAT
//! entry sets), lookup, iteration with resumable cursors, creation, removal,
//! renaming and the path walk.

use crate::block::BlockDevice;
use crate::cache::Kind;
use crate::chain::Place;
use crate::unicode::{cp437, fold16, utf16_to_utf8_in_place};
use crate::volume::{Chain, DateTime, FsKind, Volume, rd16, rd32, rd64};
use crate::{Error, Result};

/// Maximum UTF-8 length of a name (255 UTF-16 units, 3 bytes each).
pub const MAX_NAME_UTF8: usize = 765;
const NAME_BUF: usize = 768;
/// Where UTF-16 units are collected inside the name buffer before the
/// in-place conversion (see `utf16_to_utf8_in_place`).
const U16_AT: usize = NAME_BUF - 2 * 255;
const MAX_NAME16: usize = 255;
/// FAT directories hold at most 65536 entries.
const FAT_DIR_MAX_BYTES: u64 = 65536 * 32;
const END: u32 = u32::MAX;
/// Slots without an entry that a step looks at: 60 sectors, see [`crate::chain::STRETCH`].
const SLOTS: u32 = 60 * 16;
/// More than a folder on FAT can have: see [`Volume::find`].
const ENDLESS: u32 = 65536;
const MAX_DEPTH: usize = 32;

pub(crate) const ATTR_RO: u8 = 0x01;
pub(crate) const ATTR_DIR: u8 = 0x10;
pub(crate) const ATTR_ARCHIVE: u8 = 0x20;

/// Directories the path walk resolved lately (lent to the volume with
/// [`Volume::set_walk_cache`], like the sector cache): a walk starts at the
/// longest cached prefix instead of the root. On a large card the root directory
/// alone can take tens of sector reads to search, and the firmware opens
/// files under `/.handos/...` while audio plays. Keys are the exact path
/// bytes up to a component (at most [`WALK_KEY`] bytes); the cache is
/// emptied whenever a cached directory may have moved or changed shape: a
/// directory's entry set is deleted or restored (remove, rename) or an
/// exFAT directory grows (its length). Removing or renaming a file keeps
/// it (a file is never cached, and the entries around it stay where they
/// are).
pub(crate) const WALK_KEY: usize = 24;
const WALK_SLOTS: usize = 3;

/// One cached directory, packed (a `DirSpec` is 32 bytes with padding).
#[derive(Clone, Copy, Default)]
struct WalkSlot {
    first: u32,
    /// Byte length bound (at most 256 MiB).
    len: u32,
    loc_cluster: u32,
    loc_off: u32,
    /// Bit 0: the directory is contiguous; bit 1: its entry's location is;
    /// bits 2–7: uses ([`USE_SHIFT`]: +4 per hit, −1 every 8th insert).
    flags: u8,
    /// Key length; 0: an empty slot.
    klen: u8,
    key: [u8; WALK_KEY],
}

/// The use count in `WalkSlot::flags` (bits 2–7, saturating at 63).
const USE_SHIFT: u8 = 2;

impl WalkSlot {
    fn uses(&self) -> u8 {
        self.flags >> USE_SHIFT
    }

    fn set_uses(&mut self, n: u8) {
        self.flags = (self.flags & 0b11) | (n.min(63) << USE_SHIFT);
    }

    fn spec(&self) -> DirSpec {
        DirSpec {
            first: self.first,
            contig: self.flags & 1 != 0,
            len: u64::from(self.len),
            self_loc: EntryLoc { cluster: self.loc_cluster, off: self.loc_off, contig: self.flags & 2 != 0 },
        }
    }
}

/// A small cache of resolved directory paths, so repeated walks to the
/// same folder skip the directory reads.
#[derive(Clone, Copy, Default)]
pub struct WalkCache {
    slots: [WalkSlot; WALK_SLOTS],
    next: u8,
    /// Walks served from the cache (statistics, tests).
    hits: u32,
}

impl WalkCache {
    /// A cache with no entries.
    pub const EMPTY: WalkCache = WalkCache {
        slots: [WalkSlot { first: 0, len: 0, loc_cluster: 0, loc_off: 0, flags: 0, klen: 0, key: [0; WALK_KEY] };
            WALK_SLOTS],
        next: 0,
        hits: 0,
    };

    /// Count `key` (a cached directory, as walked) as much used, so it
    /// outlives the walks through other folders for a long while (the
    /// firmware's index folder, resolved at mount while nothing plays).
    pub fn boost(&mut self, key: &[u8]) {
        for s in &mut self.slots {
            if s.klen > 0 && s.key.get(..usize::from(s.klen)) == Some(key) {
                s.set_uses(63);
            }
        }
    }

    pub(crate) fn clear(&mut self) {
        for s in &mut self.slots {
            s.klen = 0;
        }
    }

    /// The longest cached directory that `path` starts with, ending at a
    /// component boundary: its spec and where the rest of the path starts.
    fn lookup(&mut self, path: &str) -> Option<(DirSpec, usize)> {
        let b = path.as_bytes();
        let mut best: Option<(usize, usize)> = None;
        for (i, s) in self.slots.iter().enumerate().filter(|(_, s)| s.klen > 0) {
            let n = usize::from(s.klen);
            let boundary = matches!(b.get(n), None | Some(b'/'));
            if boundary && b.get(..n) == s.key.get(..n) && best.is_none_or(|(_, m)| n > m) {
                best = Some((i, n));
            }
        }
        let (i, n) = best?;
        let s = self.slots.get_mut(i)?;
        s.set_uses(s.uses().saturating_add(4));
        Some((s.spec(), n))
    }

    fn insert(&mut self, key: &[u8], spec: DirSpec) {
        let Ok(len) = u32::try_from(spec.len) else { return };
        if key.len() > WALK_KEY || key.is_empty() {
            return;
        }
        if self.slots.iter().any(|s| s.klen > 0 && s.key.get(..usize::from(s.klen)) == Some(key)) {
            return;
        }
        let mut k = [0u8; WALK_KEY];
        if let Some(d) = k.get_mut(..key.len()) {
            d.copy_from_slice(key);
        }
        // An empty slot, else the least used (from `next` round, so equal
        // counts take turns): the firmware's own folders (`/.handos/index`,
        // read by every listing) outlive the art and library walks that
        // pass through. Round robin alone evicted them, and each listing
        // then searched the card's root again (60 ms).
        let start = usize::from(self.next) % WALK_SLOTS;
        let i = (0..WALK_SLOTS)
            .map(|d| (start + d) % WALK_SLOTS)
            .min_by_key(|&j| self.slots.get(j).map_or(0, |s| if s.klen == 0 { 0 } else { 1 + u16::from(s.uses()) }))
            .unwrap_or(start);
        self.next = self.next.wrapping_add(1);
        if self.next.is_multiple_of(8) {
            for s in &mut self.slots {
                s.set_uses(s.uses().saturating_sub(1));
            }
        }
        if let Some(slot) = self.slots.get_mut(i) {
            *slot = WalkSlot {
                first: spec.first,
                len,
                loc_cluster: spec.self_loc.cluster,
                loc_off: spec.self_loc.off,
                flags: u8::from(spec.contig) | u8::from(spec.self_loc.contig) << 1,
                klen: key.len() as u8,
                key: k,
            };
        }
    }
}

/// Path components: split on `/`, empty and `.` components dropped.
pub(crate) fn components(path: &str) -> impl Iterator<Item = &str> {
    path.split('/').filter(|c| !c.is_empty() && *c != ".")
}

/// Location of one 32-byte directory entry.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct EntryLoc {
    /// Cluster holding the entry; 0 = FAT12/16 fixed root; `END` = none.
    pub cluster: u32,
    /// Byte offset inside the cluster (or the fixed root).
    pub off: u32,
    /// The directory is a contiguous exFAT run (NoFatChain).
    pub contig: bool,
}

impl EntryLoc {
    pub const NONE: EntryLoc = EntryLoc { cluster: END, off: 0, contig: false };
}

/// Which directory and how to walk it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct DirSpec {
    pub first: u32,
    pub contig: bool,
    /// Byte length bound.
    pub len: u64,
    /// exFAT: the directory's own entry set in its parent (for growth).
    pub self_loc: EntryLoc,
}

/// Position inside a directory.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct DirPos {
    pub cluster: u32,
    pub off: u32,
    pub index: u32,
    /// See [`Place`].
    pub seen: u32,
}

impl DirPos {
    pub const NONE: DirPos = DirPos { cluster: END, off: 0, index: 0, seen: 0 };
}

/// A resumable directory cursor (48 bytes, `Copy`). Store it to come back
/// to the same place later; it stays valid until the directory changes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DirCursor {
    pub(crate) spec: DirSpec,
    pub(crate) pos: DirPos,
}

impl DirCursor {
    /// Entry index (32-byte slot number) of the next entry to examine.
    #[must_use]
    pub fn index(&self) -> u32 {
        self.pos.index
    }
    /// True once the end of the directory was reached.
    #[must_use]
    pub fn at_end(&self) -> bool {
        self.pos.cluster == END
    }
    /// First cluster of the directory (0 for a FAT12/16 root).
    #[must_use]
    pub fn dir_cluster(&self) -> u32 {
        self.spec.first
    }
}

/// Where a path walk in stretches is ([`Volume::walk_step`]; 56 bytes,
/// `Copy`): keep it between the calls. [`PathWalk::START`] before the first.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PathWalk {
    /// The directory searched and the place reached; once found, the
    /// parent and (`pos.index`) the entry's index.
    cur: DirCursor,
    /// Byte offset in the path of the component looked for (`FRESH`: not
    /// started; `FOUND`: done).
    from: u16,
}

impl PathWalk {
    const FRESH: u16 = u16::MAX;
    const FOUND: u16 = u16::MAX - 1;

    /// A walk not started yet.
    pub const START: PathWalk = PathWalk {
        cur: DirCursor {
            spec: DirSpec { first: 0, contig: false, len: 0, self_loc: EntryLoc::NONE },
            pos: DirPos::NONE,
        },
        from: Self::FRESH,
    };

    /// The walk found its entry ([`Volume::walk_step`] returned it).
    #[must_use]
    pub fn found(&self) -> bool {
        self.from == Self::FOUND
    }
}

/// Compact reference to a directory entry: the directory's first cluster
/// and the entry-set index (bit 31: the directory is a contiguous exFAT
/// run). Together with the volume serial and a name hash kept by the caller
/// this is the 16-byte file locator.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Locator {
    /// First cluster of the parent directory.
    pub dir: u32,
    /// Entry index of the set's first slot; bit 31 = contiguous directory.
    pub index: u32,
}

/// Metadata of one entry set.
#[derive(Clone, Copy, Debug)]
pub(crate) struct EntryInfo {
    pub attr: u8,
    pub first_cluster: u32,
    pub size: u64,
    pub valid: u64,
    pub contig: bool,
    pub start: EntryLoc,
    pub main: EntryLoc,
    pub count: u8,
    pub index: u32,
    pub created: DateTime,
    pub modified: DateTime,
    /// The short name. On exFAT the hash of the name.
    pub sfn: [u8; 11],
    pub has_lfn: bool,
    /// When it was read, see [`Volume::cut`].
    pub cuts: u16,
}

impl EntryInfo {
    const EMPTY: EntryInfo = EntryInfo {
        attr: 0,
        first_cluster: 0,
        size: 0,
        valid: 0,
        contig: false,
        start: EntryLoc::NONE,
        main: EntryLoc::NONE,
        count: 0,
        index: 0,
        created: DateTime::DEFAULT,
        modified: DateTime::DEFAULT,
        sfn: [0; 11],
        has_lfn: false,
        cuts: 0,
    };
    pub fn is_dir(&self) -> bool {
        self.attr & ATTR_DIR != 0
    }
    fn pos(&self) -> DirPos {
        DirPos { cluster: self.start.cluster, off: self.start.off, index: self.index, seen: 0 }
    }
}

/// One directory entry as returned by [`Volume::read_dir`] (about 840 bytes;
/// the caller owns it).
#[derive(Clone)]
pub struct DirEntry {
    name: [u8; NAME_BUF],
    name_len: u16,
    pub(crate) info: EntryInfo,
    pub(crate) dir: DirSpec,
}

impl Default for DirEntry {
    fn default() -> Self {
        Self::new()
    }
}

impl DirEntry {
    /// An empty entry to be filled by `read_dir`/`stat`.
    #[must_use]
    pub const fn new() -> Self {
        DirEntry {
            name: [0; NAME_BUF],
            name_len: 0,
            info: EntryInfo::EMPTY,
            dir: DirSpec { first: 0, contig: false, len: 0, self_loc: EntryLoc::NONE },
        }
    }
    /// The (long) name.
    #[must_use]
    pub fn name(&self) -> &str {
        let n = usize::from(self.name_len).min(NAME_BUF);
        core::str::from_utf8(&self.name[..n]).unwrap_or("")
    }
    /// True for a directory.
    #[must_use]
    pub fn is_dir(&self) -> bool {
        self.info.is_dir()
    }
    /// File size in bytes (exFAT directories: allocated bytes).
    #[must_use]
    pub fn size(&self) -> u64 {
        self.info.size
    }
    /// FAT attribute bits (0x01 read-only, 0x02 hidden, 0x04 system,
    /// 0x10 directory, 0x20 archive).
    #[must_use]
    pub fn attributes(&self) -> u8 {
        self.info.attr
    }
    /// Last modification time.
    #[must_use]
    pub fn modified(&self) -> DateTime {
        self.info.modified
    }
    /// Creation time.
    #[must_use]
    pub fn created(&self) -> DateTime {
        self.info.created
    }
    /// First data cluster (0 for an empty file).
    #[must_use]
    pub fn first_cluster(&self) -> u32 {
        self.info.first_cluster
    }
    /// FAT 8.3 name as stored (11 bytes, space padded), if FAT.
    #[must_use]
    pub fn short_name(&self) -> [u8; 11] {
        self.info.sfn
    }
    /// Entry-set index inside its directory.
    #[must_use]
    pub fn index(&self) -> u32 {
        self.info.index
    }
    /// Locator for re-opening this entry without a path walk.
    #[must_use]
    pub fn locator(&self) -> Locator {
        Locator { dir: self.dir.first, index: self.info.index | if self.dir.contig { 1 << 31 } else { 0 } }
    }
    /// Cursor positioned on this entry (`read_dir` returns it again).
    #[must_use]
    pub fn cursor(&self) -> DirCursor {
        DirCursor { spec: self.dir, pos: self.info.pos() }
    }
}

// ------------------------------------------------------------ name sinks

pub(crate) trait Sink {
    fn reset(&mut self);
    fn set_len(&mut self, len16: usize);
    fn put(&mut self, idx: usize, units: &[u16]);
}

pub(crate) struct Matcher<'a> {
    target: &'a str,
    len16: usize,
    pub ok: bool,
}

impl<'a> Matcher<'a> {
    pub fn new(target: &'a str) -> Self {
        Matcher { target, len16: target.encode_utf16().count(), ok: false }
    }
}

impl Sink for Matcher<'_> {
    fn reset(&mut self) {
        self.ok = true;
    }
    fn set_len(&mut self, len16: usize) {
        if len16 != self.len16 {
            self.ok = false;
        }
    }
    fn put(&mut self, idx: usize, units: &[u16]) {
        if !self.ok {
            return;
        }
        if idx + units.len() > self.len16 {
            self.ok = false;
            return;
        }
        let t = self.target.encode_utf16().skip(idx);
        for (&u, v) in units.iter().zip(t) {
            if fold16(u) != fold16(v) {
                self.ok = false;
                return;
            }
        }
    }
}

struct Collector<'a> {
    buf: &'a mut [u8; NAME_BUF],
    len: usize,
}

impl Sink for Collector<'_> {
    fn reset(&mut self) {
        self.len = 0;
    }
    fn set_len(&mut self, len16: usize) {
        self.len = len16.min(MAX_NAME16);
    }
    fn put(&mut self, idx: usize, units: &[u16]) {
        for (k, &u) in units.iter().enumerate() {
            let i = idx + k;
            if i >= MAX_NAME16 {
                return;
            }
            let p = U16_AT + 2 * i;
            self.buf[p..p + 2].copy_from_slice(&u.to_le_bytes());
        }
    }
}

pub(crate) struct NoSink;
impl Sink for NoSink {
    fn reset(&mut self) {}
    fn set_len(&mut self, _: usize) {}
    fn put(&mut self, _: usize, _: &[u16]) {}
}

/// Free-slot tracking during a scan (for creating entries).
pub(crate) struct FreeTrack {
    need: u32,
    run_start: DirPos,
    run_len: u32,
    found: bool,
    last_cluster: u32,
    last_index: u32,
    /// Never start a set in the last slot of a sector (exFAT): its first two slots, which change together with every
    /// write to the file, are then in one sector, and no power cut can part them.
    pair: bool,
    /// A free slot passed over for that.
    skipped: Option<DirPos>,
}

impl FreeTrack {
    fn new(need: u32, pair: bool) -> Self {
        FreeTrack {
            need,
            pair,
            skipped: None,
            run_start: DirPos::NONE,
            run_len: 0,
            found: false,
            last_cluster: END,
            last_index: 0,
        }
    }
    fn free_at(&mut self, p: DirPos) {
        self.last_cluster = p.cluster;
        self.last_index = p.index;
        if self.found {
            return;
        }
        if self.run_len == 0 {
            if self.pair && p.off % 512 == 480 {
                self.skipped = Some(p);
                return;
            }
            self.run_start = p;
        }
        self.run_len += 1;
        if self.run_len >= self.need {
            self.found = true;
        }
    }
    fn used(&mut self, p: DirPos) {
        self.last_cluster = p.cluster;
        self.last_index = p.index;
        if !self.found {
            self.run_len = 0;
            self.skipped = None;
        }
    }
}

// ----------------------------------------------------------- FAT helpers

fn sfn_checksum(sfn: &[u8; 11]) -> u8 {
    let mut s: u8 = 0;
    for &b in sfn {
        s = (if s & 1 != 0 { 0x80u8 } else { 0 }).wrapping_add(s >> 1).wrapping_add(b);
    }
    s
}

/// Decode a short name into UTF-16 units; returns the count.
fn sfn_units(e: &[u8], out: &mut [u16; 12]) -> usize {
    let nt = e.get(12).copied().unwrap_or(0);
    let mut n = 0;
    let base_end = (0..8).rev().find(|&i| e[i] != b' ').map_or(0, |i| i + 1);
    for (i, &b0) in e[..base_end].iter().enumerate() {
        let b = if i == 0 && b0 == 0x05 { 0xE5 } else { b0 };
        let b = if nt & 0x08 != 0 { b.to_ascii_lowercase() } else { b };
        out[n] = cp437(b);
        n += 1;
    }
    let ext_end = (8..11).rev().find(|&i| e[i] != b' ').map_or(8, |i| i + 1);
    if ext_end > 8 {
        out[n] = u16::from(b'.');
        n += 1;
        for &b in &e[8..ext_end] {
            let b = if nt & 0x10 != 0 { b.to_ascii_lowercase() } else { b };
            out[n] = cp437(b);
            n += 1;
        }
    }
    n
}

fn sfn_char_ok(c: char) -> bool {
    c.is_ascii_alphanumeric() || "!#$%&'()-@^_`{}~".contains(c)
}

/// The name as an exact 8.3 short name, if it is one: (sfn, NT case flags).
fn short_form(name: &str) -> Option<([u8; 11], u8)> {
    let (base, ext) = match name.rfind('.') {
        Some(i) => (&name[..i], &name[i + 1..]),
        None => (name, ""),
    };
    if base.is_empty() || base.len() > 8 || ext.len() > 3 || (name.contains('.') && ext.is_empty()) {
        return None;
    }
    if !base.chars().all(sfn_char_ok) || !ext.chars().all(sfn_char_ok) {
        return None;
    }
    let case = |s: &str| -> Option<bool> {
        // Some(true) all lower, Some(false) all upper/no letters, None mixed
        let lower = s.chars().any(|c| c.is_ascii_lowercase());
        let upper = s.chars().any(|c| c.is_ascii_uppercase());
        match (lower, upper) {
            (true, true) => None,
            (true, false) => Some(true),
            _ => Some(false),
        }
    };
    let bl = case(base)?;
    let el = case(ext)?;
    let mut sfn = [b' '; 11];
    for (i, b) in base.bytes().enumerate() {
        sfn[i] = b.to_ascii_uppercase();
    }
    for (i, b) in ext.bytes().enumerate() {
        sfn[8 + i] = b.to_ascii_uppercase();
    }
    if sfn[0] == 0xE5 {
        sfn[0] = 0x05;
    }
    let nt = if bl { 0x08 } else { 0 } | if el { 0x10 } else { 0 };
    Some((sfn, nt))
}

fn name_hash32(name: &str, seed: u32) -> u32 {
    let mut h: u32 = 0x811C_9DC5 ^ seed;
    for u in name.encode_utf16() {
        h = (h ^ u32::from(u)).wrapping_mul(0x0100_0193);
    }
    h
}

/// Short-name candidate `k` (0..8) for a long name.
fn sfn_candidate(name: &str, k: u32) -> [u8; 11] {
    let trimmed = name.trim_start_matches('.');
    let (base, ext) = match trimmed.rfind('.') {
        Some(i) if i > 0 => (&trimmed[..i], &trimmed[i + 1..]),
        _ => (trimmed, ""),
    };
    let conv = |c: char| -> Option<u8> {
        if c == ' ' || c == '.' {
            None
        } else if sfn_char_ok(c) {
            Some(c.to_ascii_uppercase() as u8)
        } else {
            Some(b'_')
        }
    };
    let mut b = [b' '; 8];
    let mut bl = 0;
    for c in base.chars().filter_map(conv) {
        if bl == 8 {
            break;
        }
        b[bl] = c;
        bl += 1;
    }
    if bl == 0 {
        b[0] = b'_';
        bl = 1;
    }
    let mut sfn = [b' '; 11];
    for (i, c) in ext.chars().filter_map(conv).take(3).enumerate() {
        sfn[8 + i] = c;
    }
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    if k < 4 {
        let keep = bl.min(6);
        sfn[..keep].copy_from_slice(&b[..keep]);
        sfn[keep] = b'~';
        sfn[keep + 1] = b'1' + k as u8;
    } else {
        let keep = bl.min(2);
        sfn[..keep].copy_from_slice(&b[..keep]);
        let h = name_hash32(name, k);
        for i in 0..4 {
            sfn[keep + i] = HEX[((h >> (12 - 4 * i)) & 0xF) as usize];
        }
        sfn[keep + 4] = b'~';
        sfn[keep + 5] = b'1' + (k - 4) as u8;
    }
    if sfn[0] == 0xE5 {
        sfn[0] = 0x05;
    }
    sfn
}

fn lfn_units(e: &[u8; 32]) -> [u16; 13] {
    let mut u = [0u16; 13];
    let offs = [1usize, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
    for (k, &o) in offs.iter().enumerate() {
        u[k] = rd16(e, o);
    }
    u
}

fn lfn_entry(name: &str, seq: u8, last: bool, cksum: u8) -> [u8; 32] {
    let mut e = [0u8; 32];
    e[0] = seq | if last { 0x40 } else { 0 };
    e[11] = 0x0F;
    e[13] = cksum;
    let start = (usize::from(seq) - 1) * 13;
    let mut it = name.encode_utf16().skip(start);
    let offs = [1usize, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
    let mut ended = false;
    for &o in &offs {
        let v = if ended {
            0xFFFF
        } else if let Some(u) = it.next() {
            u
        } else {
            ended = true;
            0x0000
        };
        e[o..o + 2].copy_from_slice(&v.to_le_bytes());
    }
    e
}

/// Validate a new name; returns its UTF-16 length.
pub(crate) fn validate_name<E>(name: &str) -> Result<usize, E> {
    if name.is_empty() || name == "." || name == ".." {
        return Err(Error::InvalidName);
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err(Error::InvalidName);
    }
    for c in name.chars() {
        if (c as u32) < 0x20 || "\"*/:<>?\\|".contains(c) {
            return Err(Error::InvalidName);
        }
    }
    let n = name.encode_utf16().count();
    if n > MAX_NAME16 {
        return Err(Error::NameTooLong);
    }
    Ok(n)
}

// --------------------------------------------------------- exFAT helpers

pub(crate) fn set_checksum(mut sum: u16, e: &[u8; 32], first: bool) -> u16 {
    for (i, &b) in e.iter().enumerate() {
        if first && (i == 2 || i == 3) {
            continue;
        }
        sum = (if sum & 1 != 0 { 0x8000u16 } else { 0 }).wrapping_add(sum >> 1).wrapping_add(u16::from(b));
    }
    sum
}

/// One unit more, in upper case, of the hash of a name on exFAT.
fn name_hash(h: u16, up: u16) -> u16 {
    up.to_le_bytes().iter().fold(h, |h, b| h.rotate_right(1).wrapping_add(u16::from(*b)))
}

/// On exFAT this is in [`EntryInfo::sfn`].
pub(crate) fn name_of_hash(h: u16) -> [u8; 11] {
    let mut s = [0; 11];
    s[..2].copy_from_slice(&h.to_le_bytes());
    s
}

fn exfat_ts(dt: &DateTime) -> u32 {
    let (d, t) = dt.to_fat();
    (u32::from(d) << 16) | u32::from(t)
}

/// What a new entry set describes.
#[derive(Clone, Copy)]
pub(crate) struct NewEntry {
    pub attr: u8,
    pub first: u32,
    pub size: u64,
    pub valid: u64,
    pub contig: bool,
    pub created: DateTime,
    pub modified: DateTime,
}

/// Where a new entry set goes, and what its slots hold besides the name and the [`NewEntry`].
pub(crate) struct Plan {
    spec: DirSpec,
    pos: DirPos,
    pub need: u32,
    sfn: [u8; 11],
    nt: u8,
    hash: u16,
    /// exFAT: the checksum over the whole set.
    sum: u16,
    exfat: bool,
}

impl Plan {
    pub fn start(&self) -> EntryLoc {
        EntryLoc { cluster: self.pos.cluster, off: self.pos.off, contig: self.spec.contig }
    }

    /// Slot `k` of the set.
    pub fn slot(&self, name: &str, ne: &NewEntry, k: u32) -> [u8; 32] {
        let mut e = [0u8; 32];
        if self.exfat {
            match k {
                0 => {
                    e[0] = 0x85;
                    e[1] = (self.need - 1) as u8;
                    e[2..4].copy_from_slice(&self.sum.to_le_bytes());
                    e[4] = ne.attr;
                    e[8..12].copy_from_slice(&exfat_ts(&ne.created).to_le_bytes());
                    e[12..16].copy_from_slice(&exfat_ts(&ne.modified).to_le_bytes());
                    e[16..20].copy_from_slice(&exfat_ts(&ne.modified).to_le_bytes());
                    e[20] = ne.created.tenms();
                    e[21] = ne.modified.tenms();
                }
                1 => {
                    e[0] = 0xC0;
                    e[1] = u8::from(ne.first != 0) | if ne.contig { 2 } else { 0 };
                    e[3] = name.encode_utf16().count() as u8;
                    e[4..6].copy_from_slice(&self.hash.to_le_bytes());
                    e[8..16].copy_from_slice(&ne.valid.to_le_bytes());
                    e[20..24].copy_from_slice(&ne.first.to_le_bytes());
                    e[24..32].copy_from_slice(&ne.size.to_le_bytes());
                }
                _ => {
                    e[0] = 0xC1;
                    let units = name.encode_utf16().skip((k as usize - 2) * 15);
                    for (d, u) in e[2..].as_chunks_mut::<2>().0.iter_mut().zip(units) {
                        *d = u.to_le_bytes();
                    }
                }
            }
            return e;
        }
        let long = self.need - 1;
        if k < long {
            return lfn_entry(name, (long - k) as u8, k == 0, sfn_checksum(&self.sfn));
        }
        let (d, t) = ne.modified.to_fat();
        let (cd, ct) = ne.created.to_fat();
        e[..11].copy_from_slice(&self.sfn);
        e[11] = ne.attr;
        e[12] = self.nt;
        e[13] = ne.created.tenms();
        e[14..16].copy_from_slice(&ct.to_le_bytes());
        e[16..18].copy_from_slice(&cd.to_le_bytes());
        e[18..20].copy_from_slice(&d.to_le_bytes());
        e[20..22].copy_from_slice(&((ne.first >> 16) as u16).to_le_bytes());
        e[22..24].copy_from_slice(&t.to_le_bytes());
        e[24..26].copy_from_slice(&d.to_le_bytes());
        e[26..28].copy_from_slice(&(ne.first as u16).to_le_bytes());
        e[28..32].copy_from_slice(&(ne.size.min(u64::from(u32::MAX)) as u32).to_le_bytes());
        e
    }
}

/// Result of a path walk.
pub(crate) struct Walk<'p> {
    pub parent: DirSpec,
    pub name: &'p str,
    pub info: Option<EntryInfo>,
}

impl<'c, D: BlockDevice> Volume<'c, D> {
    // ----------------------------------------------------- positions

    pub(crate) fn spec_root(&self) -> DirSpec {
        match self.g.kind {
            FsKind::Fat12 | FsKind::Fat16 => {
                DirSpec { first: 0, contig: false, len: u64::from(self.g.root_entries) * 32, self_loc: EntryLoc::NONE }
            }
            FsKind::Fat32 => {
                let len = self.dir_limit(FAT_DIR_MAX_BYTES);
                DirSpec { first: self.g.root_cluster, contig: false, len, self_loc: EntryLoc::NONE }
            }
            FsKind::ExFat => {
                let len = self.dir_limit(256 << 20);
                DirSpec { first: self.g.root_cluster, contig: false, len, self_loc: EntryLoc::NONE }
            }
        }
    }

    /// The most a folder can have, and never more than the volume.
    fn dir_limit(&self, most: u64) -> u64 {
        most.min(u64::from(self.g.cluster_count) << self.g.cbits())
    }

    pub(crate) fn dir_spec(&self, info: &EntryInfo) -> DirSpec {
        if self.g.is_exfat() {
            DirSpec {
                first: info.first_cluster,
                contig: info.contig,
                len: self.dir_limit(info.size.min(256 << 20)),
                self_loc: info.start,
            }
        } else if info.first_cluster == 0 {
            self.spec_root()
        } else {
            let len = self.dir_limit(FAT_DIR_MAX_BYTES);
            DirSpec { first: info.first_cluster, contig: false, len, self_loc: info.main }
        }
    }

    fn start_pos(&self, spec: &DirSpec) -> DirPos {
        let fixed = spec.first == 0 && !self.g.is_exfat() && self.g.kind != FsKind::Fat32;
        let ok = fixed || self.g.valid_cluster(spec.first);
        if ok && spec.len > 0 { DirPos { cluster: spec.first, ..DirPos::NONE } } else { DirPos::NONE }
    }

    pub(crate) fn cursor_for(&self, spec: DirSpec) -> DirCursor {
        DirCursor { spec, pos: self.start_pos(&spec) }
    }

    /// Cursor at the start of the root directory.
    pub fn root(&self) -> DirCursor {
        self.cursor_for(self.spec_root())
    }

    fn pos_lba(&self, cluster: u32, off: u32) -> u32 {
        if cluster == 0 { self.g.root_start + off / 512 } else { self.g.cluster_lba(cluster) + off / 512 }
    }

    pub(crate) async fn advance(&mut self, spec: &DirSpec, pos: &mut DirPos) -> Result<(), D::Error> {
        if pos.cluster == END {
            return Ok(());
        }
        #[cfg(feature = "std")]
        {
            self.steps = self.steps.wrapping_add(1);
        }
        let index = pos.index + 1;
        if u64::from(index) * 32 >= spec.len {
            *pos = DirPos { index, ..DirPos::NONE };
            return Ok(());
        }
        let unit = if pos.cluster == 0 { self.g.root_entries * 32 } else { self.g.cluster_bytes() };
        if pos.off + 32 < unit {
            (pos.off, pos.index) = (pos.off + 32, index);
            return Ok(());
        }
        let next = if pos.cluster == 0 { Ok(None) } else { self.next_cluster(pos.cluster, spec.contig).await };
        // After damage there is nothing more to find here, but a card that did not answer may do so the next time.
        let mut to = DirPos { index, ..DirPos::NONE };
        let mut done = Ok(());
        match next {
            Ok(Some(n)) if spec.contig => to.cluster = n,
            Ok(Some(n)) => {
                let mut p =
                    Place { idx: (index / (unit / 32)).saturating_sub(1), seen: pos.seen, ..Place::start(spec.first) };
                if p.step(n) {
                    (to.cluster, to.seen) = (n, p.seen);
                } else {
                    done = Err(Error::Corrupt);
                }
            }
            Ok(None) => {}
            Err(Error::Io(e)) => return Err(Error::Io(e)),
            Err(e) => done = Err(e),
        }
        *pos = to;
        done
    }

    pub(crate) async fn raw_at(&mut self, cluster: u32, off: u32) -> Result<[u8; 32], D::Error> {
        let lba = self.pos_lba(cluster, off);
        let i = self.cache.load(&mut self.dev, lba, Kind::Meta, false).await?;
        let o = (off % 512) as usize;
        let mut e = [0u8; 32];
        e.copy_from_slice(&self.cache.data(i)[o..o + 32]);
        Ok(e)
    }

    /// Read the raw entry at `pos` and advance; `None` at the end.
    pub(crate) async fn dir_raw_next(
        &mut self,
        spec: &mut DirSpec,
        pos: &mut DirPos,
    ) -> Result<Option<[u8; 32]>, D::Error> {
        if pos.cluster == END {
            return Ok(None);
        }
        let e = self.raw_at(pos.cluster, pos.off).await?;
        self.advance(spec, pos).await?;
        Ok(Some(e))
    }

    fn loc_of(p: &DirPos, spec: &DirSpec) -> EntryLoc {
        EntryLoc { cluster: p.cluster, off: p.off, contig: spec.contig }
    }

    /// Step an entry location to the next entry.
    pub(crate) async fn loc_next(&mut self, loc: EntryLoc) -> Result<EntryLoc, D::Error> {
        let spec = DirSpec { first: loc.cluster, contig: loc.contig, len: u64::MAX, self_loc: EntryLoc::NONE };
        let mut p = DirPos { cluster: loc.cluster, off: loc.off, ..DirPos::NONE };
        self.advance(&spec, &mut p).await?;
        if p.cluster == END {
            return Err(Error::Corrupt);
        }
        Ok(EntryLoc { cluster: p.cluster, off: p.off, contig: loc.contig })
    }

    pub(crate) async fn modify_entry(&mut self, loc: EntryLoc, f: impl FnOnce(&mut [u8])) -> Result<(), D::Error> {
        if loc.cluster == END {
            return Err(Error::Corrupt);
        }
        let lba = self.pos_lba(loc.cluster, loc.off);
        let i = self.cache.load(&mut self.dev, lba, Kind::Meta, false).await?;
        let o = (loc.off % 512) as usize;
        f(&mut self.cache.data_mut(i)[o..o + 32]);
        Ok(())
    }

    // ------------------------------------------------------ set parsing

    pub(crate) async fn next_set<S: Sink>(
        &mut self,
        spec: &DirSpec,
        pos: &mut DirPos,
        sink: &mut S,
        free: Option<&mut FreeTrack>,
        // Slots without an entry until it is [`Error::Again`]; `pos` has moved on then.
        most: u32,
    ) -> Result<Option<EntryInfo>, D::Error> {
        if self.g.is_exfat() {
            self.next_set_exfat(spec, pos, sink, free, most).await
        } else {
            self.next_set_fat(spec, pos, sink, free, most).await
        }
    }

    /// Free slots from `pos` (an end marker) to the end of the allocation.
    async fn track_tail(&mut self, spec: &DirSpec, pos: &mut DirPos, f: &mut FreeTrack) -> Result<(), D::Error> {
        while pos.cluster != END {
            f.free_at(*pos);
            if f.found {
                break;
            }
            self.advance(spec, pos).await?;
        }
        Ok(())
    }

    pub(crate) async fn next_set_fat<S: Sink>(
        &mut self,
        spec: &DirSpec,
        pos: &mut DirPos,
        sink: &mut S,
        mut free: Option<&mut FreeTrack>,
        most: u32,
    ) -> Result<Option<EntryInfo>, D::Error> {
        // (start position, total, checksum, next expected seq, len16)
        let mut lfn: Option<(DirPos, u8, u8, u8, usize)> = None;
        let begin = pos.index;
        loop {
            if pos.cluster == END {
                return Ok(None);
            }
            // Not within a long name, which would be lost.
            if lfn.is_none() && pos.index - begin >= most {
                return Err(Error::Again);
            }
            let here = *pos;
            let e = self.raw_at(here.cluster, here.off).await?;
            if e[0] == 0 {
                if let Some(f) = free.as_deref_mut() {
                    self.track_tail(spec, pos, f).await?;
                }
                pos.cluster = END;
                return Ok(None);
            }
            self.advance(spec, pos).await?;
            if e[0] == 0xE5 {
                lfn = None;
                if let Some(f) = free.as_deref_mut() {
                    f.free_at(here);
                }
                continue;
            }
            if let Some(f) = free.as_deref_mut() {
                f.used(here);
            }
            let attr = e[11];
            if attr & 0x3F == 0x0F {
                let ord = e[0];
                let units = lfn_units(&e);
                if ord & 0x40 != 0 {
                    let seq = ord & 0x1F;
                    if seq == 0 || seq > 20 {
                        lfn = None;
                        continue;
                    }
                    let valid = units.iter().position(|&u| u == 0).unwrap_or(13);
                    let len16 = (usize::from(seq) - 1) * 13 + valid;
                    if len16 == 0 || len16 > MAX_NAME16 {
                        lfn = None;
                        continue;
                    }
                    sink.reset();
                    sink.set_len(len16);
                    sink.put((usize::from(seq) - 1) * 13, &units[..valid]);
                    lfn = Some((here, seq, e[13], seq - 1, len16));
                } else if let Some((st, total, ck, expect, len16)) = lfn {
                    if expect != 0 && ord == expect && e[13] == ck {
                        sink.put((usize::from(ord) - 1) * 13, &units);
                        lfn = Some((st, total, ck, expect - 1, len16));
                    } else {
                        lfn = None;
                    }
                }
                continue;
            }
            if attr & 0x08 != 0 || e[0] == b'.' {
                lfn = None;
                continue;
            }
            let mut sfn = [0u8; 11];
            sfn.copy_from_slice(&e[..11]);
            let (start, has_lfn, count) = match lfn {
                Some((st, total, ck, 0, _)) if ck == sfn_checksum(&sfn) => (st, true, total + 1),
                _ => (here, false, 1),
            };
            if !has_lfn {
                let mut u = [0u16; 12];
                let n = sfn_units(&e, &mut u);
                sink.reset();
                sink.set_len(n);
                sink.put(0, &u[..n]);
            }
            let first = (u32::from(rd16(&e, 20)) << 16) | u32::from(rd16(&e, 26));
            let first = if self.g.kind == FsKind::Fat32 { first & 0x0FFF_FFFF } else { first & 0xFFFF };
            let size = u64::from(rd32(&e, 28));
            let info = EntryInfo {
                attr,
                first_cluster: first,
                size,
                valid: size,
                contig: false,
                start: Self::loc_of(&start, spec),
                main: Self::loc_of(&here, spec),
                count,
                index: start.index,
                created: DateTime::from_fat(rd16(&e, 16), rd16(&e, 14), e[13]),
                modified: DateTime::from_fat(rd16(&e, 24), rd16(&e, 22), 0),
                sfn,
                has_lfn,
                cuts: self.cuts,
            };
            return Ok(Some(info));
        }
    }

    pub(crate) async fn next_set_exfat<S: Sink>(
        &mut self,
        spec: &DirSpec,
        pos: &mut DirPos,
        sink: &mut S,
        mut free: Option<&mut FreeTrack>,
        most: u32,
    ) -> Result<Option<EntryInfo>, D::Error> {
        let begin = pos.index;
        loop {
            if pos.cluster == END {
                return Ok(None);
            }
            if pos.index - begin >= most {
                return Err(Error::Again);
            }
            let here = *pos;
            let e = self.raw_at(here.cluster, here.off).await?;
            if e[0] == 0 {
                if let Some(f) = free.as_deref_mut() {
                    self.track_tail(spec, pos, f).await?;
                }
                pos.cluster = END;
                return Ok(None);
            }
            self.advance(spec, pos).await?;
            if e[0] & 0x80 == 0 {
                if let Some(f) = free.as_deref_mut() {
                    f.free_at(here);
                }
                continue;
            }
            if let Some(f) = free.as_deref_mut() {
                f.used(here);
            }
            if e[0] != 0x85 {
                continue;
            }
            let sec = e[1];
            if !(2..=18).contains(&sec) {
                continue;
            }
            let expect = rd16(&e, 2);
            let mut sum = set_checksum(0, &e, true);
            sink.reset();
            // (flags, name_len, vdl, first, len)
            let mut stream: Option<(u8, usize, u64, u32, u64)> = None;
            let mut names = 0usize;
            let mut ok = true;
            let mut n = 0u8;
            // A set that another system put across two sectors, with its size in the second, may have been parted by a
            // power cut: an old slot and a new one, each whole. The hash of the name vouches for it then, not the
            // checksum. Our own never lie like that, see [`FreeTrack`].
            let parted = here.off % 512 == 480;
            let (mut hash, mut want) = (0, 0);
            while n < sec {
                if pos.cluster == END {
                    ok = false;
                    break;
                }
                let p = *pos;
                let s = self.raw_at(p.cluster, p.off).await?;
                if s[0] & 0xC0 != 0xC0 {
                    ok = false;
                    break;
                }
                self.advance(spec, pos).await?;
                if let Some(f) = free.as_deref_mut() {
                    f.used(p);
                }
                sum = set_checksum(sum, &s, false);
                match s[0] {
                    0xC0 if n == 0 => {
                        let nl = usize::from(s[3]);
                        sink.set_len(nl);
                        want = rd16(&s, 4);
                        stream = Some((s[1], nl, rd64(&s, 8), rd32(&s, 20), rd64(&s, 24)));
                    }
                    0xC1 => {
                        if let Some((_, nl, ..)) = stream {
                            let at = names * 15;
                            if at < nl {
                                let mut u = [0u16; 15];
                                for (k, x) in u.iter_mut().enumerate() {
                                    *x = rd16(&s, 2 + 2 * k);
                                }
                                let take = (nl - at).min(15);
                                sink.put(at, &u[..take]);
                                if parted {
                                    for x in &u[..take] {
                                        hash = name_hash(hash, self.vol_upcase(*x).await?);
                                    }
                                }
                            }
                            names += 1;
                        }
                    }
                    _ if n == 0 => ok = false,
                    _ => {}
                }
                n += 1;
            }
            let Some((flags, nl, vdl, first, len)) = stream else {
                continue;
            };
            if !ok || (sum != expect && !(parted && hash == want)) || nl == 0 || names * 15 < nl {
                continue;
            }
            let info = EntryInfo {
                attr: e[4],
                first_cluster: first,
                size: len,
                valid: vdl.min(len),
                contig: flags & 2 != 0,
                start: Self::loc_of(&here, spec),
                main: Self::loc_of(&here, spec),
                count: sec + 1,
                index: here.index,
                created: {
                    let t = rd32(&e, 8);
                    DateTime::from_fat((t >> 16) as u16, t as u16, e[20])
                },
                modified: {
                    let t = rd32(&e, 12);
                    DateTime::from_fat((t >> 16) as u16, t as u16, e[21])
                },
                sfn: name_of_hash(want),
                has_lfn: true,
                cuts: self.cuts,
            };
            return Ok(Some(info));
        }
    }

    /// Look a name up in a directory (case-insensitive).
    pub(crate) async fn find(&mut self, spec: &DirSpec, name: &str) -> Result<Option<EntryInfo>, D::Error> {
        let mut pos = self.start_pos(spec);
        let mut m = Matcher::new(name);
        let mut guard = 0u32;
        if self.endless == Some(pos.cluster) {
            return Err(Error::Corrupt);
        }
        loop {
            let info = match self.next_set(spec, &mut pos, &mut m, None, u32::MAX).await {
                Ok(Some(info)) => info,
                Ok(None) => break,
                Err(e) => {
                    // The device has lost patience. The next one who looks for something there need not wait as long.
                    if matches!(e, Error::Io(_)) && pos.index >= ENDLESS {
                        self.endless = Some(self.start_pos(spec).cluster);
                    }
                    return Err(e);
                }
            };
            if m.ok || (info.has_lfn && !self.g.is_exfat() && self.sfn_matches(&info, name)) {
                return Ok(Some(info));
            }
            guard += 1;
            if guard > 8 << 20 {
                return Err(Error::Corrupt);
            }
        }
        Ok(None)
    }

    fn sfn_matches(&self, info: &EntryInfo, name: &str) -> bool {
        let mut e = [0u8; 13];
        e[..11].copy_from_slice(&info.sfn);
        let mut u = [0u16; 12];
        let n = sfn_units(&e, &mut u);
        let mut m = Matcher::new(name);
        m.reset();
        m.set_len(n);
        m.put(0, &u[..n]);
        m.ok
    }

    /// Whether a raw slot can be the first of an entry set: an exFAT file
    /// entry; on FAT a long-name entry with the last-entry flag, or a short
    /// entry that is not free, deleted, a volume label or a dot entry.
    /// Looked at in the cached sector (no copy: this sits in
    /// `open_locator`'s future).
    async fn set_starts_at(&mut self, cluster: u32, off: u32) -> Result<bool, D::Error> {
        let lba = self.pos_lba(cluster, off);
        let i = self.cache.load(&mut self.dev, lba, Kind::Meta, false).await?;
        let o = (off % 512) as usize;
        let (b0, attr) = (self.cache.data(i)[o], self.cache.data(i)[o + 11]);
        Ok(if self.g.is_exfat() {
            b0 == 0x85
        } else if b0 == 0 || b0 == 0xE5 {
            false
        } else if attr & 0x3F == 0x0F {
            b0 & 0x40 != 0
        } else {
            attr & 0x08 == 0 && b0 != b'.'
        })
    }

    // -------------------------------------------------------- public API

    /// Read the next entry into `out`. Returns `false` at the end.
    pub async fn read_dir(&mut self, cur: &mut DirCursor, out: &mut DirEntry) -> Result<bool, D::Error> {
        self.next_entry(cur, out, u32::MAX).await
    }

    /// The same, but [`Error::Again`] after some 40 ms without an entry: a folder can have any number of deleted ones.
    /// The cursor has moved on.
    pub async fn read_dir_step(&mut self, cur: &mut DirCursor, out: &mut DirEntry) -> Result<bool, D::Error> {
        #[cfg(feature = "std")]
        self.play_again()?;
        self.next_entry(cur, out, SLOTS).await
    }

    async fn next_entry(&mut self, cur: &mut DirCursor, out: &mut DirEntry, most: u32) -> Result<bool, D::Error> {
        let spec = cur.spec;
        let mut col = Collector { buf: &mut out.name, len: 0 };
        match self.next_set(&spec, &mut cur.pos, &mut col, None, most).await? {
            Some(info) => {
                let n = col.len;
                out.name_len = utf16_to_utf8_in_place(&mut out.name, U16_AT, n) as u16;
                out.info = info;
                out.dir = spec;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Move a cursor to entry index `index` (a value from
    /// [`DirEntry::index`] or [`DirCursor::index`]). Reads nothing but the
    /// FAT for the clusters it crosses: inside a cluster (or the fixed
    /// root) it moves in one step, so a seek costs one step per cluster,
    /// not one per entry slot. It used to step slot by slot inside the
    /// entry's cluster: up to 4,095 steps in a 128 KiB exFAT cluster, for
    /// every Up next title.
    pub async fn seek_dir(&mut self, cur: &mut DirCursor, index: u32) -> Result<(), D::Error> {
        let spec = cur.spec;
        if index < cur.pos.index || cur.pos.cluster == END {
            cur.pos = self.start_pos(&spec);
        }
        let at = cur.pos;
        if at.cluster == END || at.index == index {
            return Ok(());
        }
        // What stays if it is not reached.
        cur.pos = DirPos { index, ..DirPos::NONE };
        if u64::from(index) * 32 >= spec.len {
            return Ok(());
        }
        if at.cluster == 0 {
            cur.pos = DirPos { index, off: index * 32, ..at };
            return Ok(());
        }
        let per = self.g.cluster_bytes() / 32;
        let mut p = Place { idx: at.index / per, cluster: at.cluster, seen: at.seen, ..Place::start(spec.first) };
        let to = index / per;
        let there = if spec.contig {
            p.cluster = p.cluster.saturating_add(to - p.idx);
            Ok(self.g.valid_cluster(p.cluster))
        } else {
            match self.follow(&mut p, to, false, crate::chain::FAR).await {
                // Nobody can go on from there, and it would be as far the next time.
                Err(Error::Again) => Err(Error::Corrupt),
                there => there,
            }
        };
        #[cfg(feature = "std")]
        {
            self.steps = self.steps.wrapping_add(p.idx - at.index / per + 1);
        }
        if there? {
            cur.pos = DirPos { cluster: p.cluster, off: index % per * 32, index, seen: p.seen };
        }
        Ok(())
    }

    /// The directory a [`Locator`] names and its entry index.
    fn locator_spec(&self, loc: Locator) -> (DirSpec, u32) {
        let contig = loc.index & (1 << 31) != 0;
        let index = loc.index & !(1 << 31);
        let spec = if loc.dir == self.spec_root().first {
            self.spec_root()
        } else {
            DirSpec {
                first: loc.dir,
                contig,
                len: self.dir_limit(if self.g.is_exfat() { 256 << 20 } else { FAT_DIR_MAX_BYTES }),
                self_loc: EntryLoc::NONE,
            }
        };
        (spec, index)
    }

    /// A cursor on the set a [`Locator`] points at; `NotFound` if no set
    /// starts there (the entry is gone: `read_dir` would look on for the
    /// next set, through a run of deleted entries or to the end of a
    /// directory that changed, only to fail).
    async fn seek_locator(&mut self, loc: Locator) -> Result<(DirCursor, u32), D::Error> {
        let (spec, index) = self.locator_spec(loc);
        let mut cur = self.cursor_for(spec);
        self.seek_dir(&mut cur, index).await?;
        if cur.pos.cluster == END || cur.pos.index != index {
            return Err(Error::NotFound);
        }
        if !self.set_starts_at(cur.pos.cluster, cur.pos.off).await? {
            return Err(Error::NotFound);
        }
        Ok((cur, index))
    }

    /// Re-read the entry a [`Locator`] points at. (Written out, not on
    /// [`Volume::seek_locator`]: its future is on the firmware's deepest
    /// card path, every listing row and Up next title.)
    pub async fn open_locator(&mut self, loc: Locator, out: &mut DirEntry) -> Result<(), D::Error> {
        let (spec, index) = self.locator_spec(loc);
        let mut cur = self.cursor_for(spec);
        self.seek_dir(&mut cur, index).await?;
        // As `seek_locator`.
        if cur.pos.cluster == END || cur.pos.index != index {
            return Err(Error::NotFound);
        }
        if !self.set_starts_at(cur.pos.cluster, cur.pos.off).await? {
            return Err(Error::NotFound);
        }
        // What begins there need not be a whole entry, and then it could be far to the next one.
        match self.next_entry(&mut cur, out, SLOTS).await {
            Ok(true) if out.info.index == index => Ok(()),
            Ok(_) | Err(Error::Again) => Err(Error::NotFound),
            Err(e) => Err(e),
        }
    }

    /// The entry a [`Locator`] points at if it is still named `name`
    /// (compared as a path walk compares: case-insensitive, or the 8.3
    /// alias); `NotFound` otherwise. No name buffer (for
    /// [`Volume::open_at`]).
    pub(crate) async fn find_at(&mut self, loc: Locator, name: &str) -> Result<EntryInfo, D::Error> {
        let (mut cur, index) = self.seek_locator(loc).await?;
        let mut m = Matcher::new(name);
        let spec = cur.spec;
        let Some(info) = self.next_set(&spec, &mut cur.pos, &mut m, None, u32::MAX).await? else {
            return Err(Error::NotFound);
        };
        let named = m.ok || (info.has_lfn && !self.g.is_exfat() && self.sfn_matches(&info, name));
        if info.index != index || !named {
            return Err(Error::NotFound);
        }
        Ok(info)
    }

    /// Resolve a path: parent directory, last component and its entry.
    /// Resolve the directory `path` into the walk cache now and count it
    /// as much used ([`WalkCache::boost`]): later walks below it skip the
    /// directories above, even after many walks elsewhere. Without a lent
    /// cache, nothing happens. Found 2026-11-25: the first listing after a
    /// start searched the card's root for `/.handos/index` (59 ms) while
    /// music played.
    pub async fn warm_walk(&mut self, path: &str) -> Result<(), D::Error> {
        if self.walks.is_none() {
            return Ok(());
        }
        let p = path.trim_end_matches('/');
        // Walking to an entry inside `p` caches `p` itself (directories are
        // cached as the walk passes through them).
        let mut probe = [0u8; 96];
        let probe_len = p.len() + 2;
        let Some(dst) = probe.get_mut(..probe_len) else { return Ok(()) };
        dst[..p.len()].copy_from_slice(p.as_bytes());
        dst[p.len()..].copy_from_slice(b"/~");
        let probe = core::str::from_utf8(dst).unwrap_or("");
        match self.walk(probe).await {
            Ok(_) | Err(Error::NotFound) => {}
            Err(e) => return Err(e),
        }
        if let Some(w) = self.walks.as_deref_mut() {
            w.boost(p.as_bytes());
        }
        Ok(())
    }

    pub(crate) async fn walk<'p>(&mut self, path: &'p str) -> Result<Walk<'p>, D::Error> {
        if components(path).count() > MAX_DEPTH {
            return Err(Error::NameTooLong);
        }
        if components(path).any(|c| c == "..") {
            return Err(Error::InvalidName);
        }
        // The last component is looked up in its parent; a cached directory
        // can stand for the parent (or any ancestor) only.
        let last = components(path).last().map_or(0, |c| c.as_ptr() as usize - path.as_ptr() as usize);
        let cached = self.walks.as_deref_mut().and_then(|w| {
            let r = w.lookup(path.get(..last).unwrap_or(""))?;
            w.hits = w.hits.wrapping_add(1);
            Some(r)
        });
        let (mut spec, from) = match cached {
            Some(r) => r,
            None => (self.spec_root(), 0),
        };
        let rest = path.get(from..).unwrap_or("");
        let mut it = components(rest);
        let Some(mut name) = it.next() else {
            return Ok(Walk { parent: spec, name: "", info: None });
        };
        loop {
            let info = self.find(&spec, name).await?;
            match it.next() {
                None => {
                    return Ok(Walk { parent: spec, name, info });
                }
                Some(next) => {
                    let info = info.ok_or(Error::NotFound)?;
                    if !info.is_dir() {
                        return Err(Error::NotADirectory);
                    }
                    spec = self.dir_spec(&info);
                    // `path` up to the end of this directory's name.
                    let end = name.as_ptr() as usize - path.as_ptr() as usize + name.len();
                    if let (Some(k), Some(w)) = (path.as_bytes().get(..end), self.walks.as_deref_mut()) {
                        w.insert(k, spec);
                    }
                    name = next;
                }
            }
        }
    }

    /// One stretch of a path walk to the entry `path` names (pass the same
    /// path every time), for a caller that must keep each card operation
    /// short: at most `sets` entry sets are looked at (at least one), then
    /// the call returns, and the walk goes on from `w` in the next call
    /// (between them the volume may be used for anything). `Ok(Some(loc))`:
    /// found, its entry's [`Locator`] ([`Volume::open_at`] opens a file from
    /// it); later calls return it again without I/O. `Ok(None)`: not yet.
    /// `Err(NotFound)`: a component is missing; `NotADirectory`, `InvalidName`,
    /// `NameTooLong` as [`Volume::open`]. The first call starts at the
    /// longest directory above the last component that the walk cache holds
    /// (no I/O); the directories passed go into the cache, as a walk's do.
    /// A stretch of 16 sets is at most 3 sector reads (exFAT) or 6 (FAT32
    /// with 512-byte clusters: a FAT sector per cluster); a whole walk
    /// through a root of hundreds of folders was 100–330 reads in one call.
    /// An entry added to a directory meanwhile, before
    /// the place the walk had reached, is not seen (`NotFound`); the found
    /// entry is the one with that name.
    pub async fn walk_step(&mut self, w: &mut PathWalk, path: &str, sets: u32) -> Result<Option<Locator>, D::Error> {
        if w.from == PathWalk::FRESH {
            if components(path).count() > MAX_DEPTH {
                return Err(Error::NameTooLong);
            }
            if components(path).any(|c| c == "..") {
                return Err(Error::InvalidName);
            }
            let last = components(path).last().map_or(0, |c| c.as_ptr() as usize - path.as_ptr() as usize);
            let cached = self.walks.as_deref_mut().and_then(|wc| {
                let r = wc.lookup(path.get(..last).unwrap_or(""))?;
                wc.hits = wc.hits.wrapping_add(1);
                Some(r)
            });
            let (spec, from) = cached.unwrap_or((self.spec_root(), 0));
            w.cur = self.cursor_for(spec);
            w.from = u16::try_from(from).map_err(|_| Error::NameTooLong)?;
        }
        let spec = w.cur.spec;
        let loc = |index: u32| Locator { dir: spec.first, index: index | if spec.contig { 1 << 31 } else { 0 } };
        if w.from == PathWalk::FOUND {
            return Ok(Some(loc(w.cur.pos.index)));
        }
        let rest = path.get(usize::from(w.from)..).ok_or(Error::InvalidName)?;
        let mut it = components(rest);
        let name = it.next().ok_or(Error::InvalidName)?;
        let last = it.next().is_none();
        let mut m = Matcher::new(name);
        for _ in 0..sets.max(1) {
            let Some(info) = self.next_set(&spec, &mut w.cur.pos, &mut m, None, u32::MAX).await? else {
                return Err(Error::NotFound);
            };
            if !(m.ok || (info.has_lfn && !self.g.is_exfat() && self.sfn_matches(&info, name))) {
                continue;
            }
            if last {
                w.cur.pos.index = info.index;
                w.from = PathWalk::FOUND;
                return Ok(Some(loc(info.index)));
            }
            if !info.is_dir() {
                return Err(Error::NotADirectory);
            }
            let dspec = self.dir_spec(&info);
            // `path` up to the end of this directory's name.
            let end = name.as_ptr() as usize - path.as_ptr() as usize + name.len();
            if let (Some(k), Some(wc)) = (path.as_bytes().get(..end), self.walks.as_deref_mut()) {
                wc.insert(k, dspec);
            }
            w.cur = self.cursor_for(dspec);
            w.from = u16::try_from(end).map_err(|_| Error::NameTooLong)?;
            return Ok(None);
        }
        Ok(None)
    }

    /// Walks served from the directory cache so far.
    #[must_use]
    pub fn walk_hits(&self) -> u32 {
        self.walks.as_deref().map_or(0, |w| w.hits)
    }

    /// Lend the volume a directory cache for its path walks (emptied now:
    /// it may hold another volume's directories).
    pub fn set_walk_cache(&mut self, w: &'c mut WalkCache) {
        w.clear();
        self.walks = Some(w);
    }

    pub(crate) fn forget_walks(&mut self) {
        if let Some(w) = self.walks.as_deref_mut() {
            w.clear();
        }
    }

    /// Open a directory for iteration.
    pub async fn open_dir(&mut self, path: &str) -> Result<DirCursor, D::Error> {
        let w = self.walk(path).await?;
        if w.name.is_empty() {
            return Ok(self.root());
        }
        let info = w.info.ok_or(Error::NotFound)?;
        if !info.is_dir() {
            return Err(Error::NotADirectory);
        }
        Ok(self.cursor_for(self.dir_spec(&info)))
    }

    /// Cursor for a directory found by `read_dir`.
    pub fn dir_cursor(&self, entry: &DirEntry) -> Result<DirCursor, D::Error> {
        if !entry.is_dir() {
            return Err(Error::NotADirectory);
        }
        Ok(self.cursor_for(self.dir_spec(&entry.info)))
    }

    /// Look up a path and fill `out` with its entry.
    pub async fn stat(&mut self, path: &str, out: &mut DirEntry) -> Result<(), D::Error> {
        let w = self.walk(path).await?;
        let info = w.info.ok_or(Error::NotFound)?;
        let mut cur = DirCursor { spec: w.parent, pos: info.pos() };
        if !self.read_dir(&mut cur, out).await? {
            return Err(Error::Corrupt);
        }
        Ok(())
    }

    /// True if the path exists.
    pub async fn exists(&mut self, path: &str) -> Result<bool, D::Error> {
        match self.walk(path).await {
            Ok(w) => Ok(w.name.is_empty() || w.info.is_some()),
            Err(Error::NotFound | Error::NotADirectory) => Ok(false),
            Err(e) => Err(e),
        }
    }

    // ------------------------------------------------------ mutation

    /// Count clusters of a directory chain and return the last one.
    ///
    /// On exFAT the folder's length counts, if it has one. Its links can lead to one cluster more, if the power went
    /// while it became longer: an empty one, and whatever is put behind that nobody finds.
    async fn dir_last_cluster(&mut self, spec: &DirSpec) -> Result<(u32, u32), D::Error> {
        let cnt = (spec.len >> self.g.cbits()).clamp(1, u64::from(self.g.cluster_count)) as u32;
        if spec.contig {
            let last = spec.first.wrapping_add(cnt - 1);
            if !self.g.valid_cluster(spec.first) || !self.g.valid_cluster(last) {
                return Err(Error::Corrupt);
            }
            return Ok((last, cnt));
        }
        let most = if self.g.is_exfat() { cnt } else { u32::MAX };
        let mut p = Place::start(spec.first);
        loop {
            if p.idx + 1 == most {
                return Ok((p.cluster, most));
            }
            match self.fat_get(p.cluster).await? {
                crate::volume::Link::Next(n) if p.step(n) => {}
                crate::volume::Link::End => return Ok((p.cluster, p.idx + 1)),
                _ => return Err(Error::Corrupt),
            }
        }
    }

    /// Add one zeroed cluster to a directory; updates `spec`.
    async fn grow_dir(&mut self, spec: &mut DirSpec) -> Result<u32, D::Error> {
        // exFAT: the directory's cached length bound (and maybe its
        // contiguity) changes. FAT: a cached directory is its first cluster
        // and a fixed bound, which growth leaves as they are.
        if self.g.is_exfat() {
            self.forget_walks();
        }
        if spec.first == 0 && !self.g.is_exfat() {
            return Err(Error::DirectoryFull);
        }
        let (last, count) = self.dir_last_cluster(spec).await?;
        let cb = u64::from(self.g.cluster_bytes());
        let new_len = (u64::from(count) + 1) * cb;
        let max = if self.g.is_exfat() { 256 << 20 } else { FAT_DIR_MAX_BYTES };
        if new_len > max {
            return Err(Error::DirectoryFull);
        }
        let new = self.alloc_cluster(last + 1, !spec.contig).await?;
        self.zero_cluster(new, false).await?;
        if self.g.is_exfat() {
            if spec.contig && new != last + 1 {
                // convert the directory to a FAT chain
                for k in 0..count - 1 {
                    self.fat_set(spec.first + k, spec.first + k + 1).await?;
                }
                self.fat_set(last, new).await?;
                self.fat_set(new, self.g.eoc()).await?;
                spec.contig = false;
            } else if !spec.contig {
                self.link(last, new).await?;
            }
            spec.len = new_len;
            if spec.self_loc.cluster != END {
                let contig = spec.contig;
                let loc = spec.self_loc;
                let mut pair = self.exfat_pair(loc).await?;
                let s = &mut pair[1];
                s[1] = (s[1] & !2) | 1 | if contig { 2 } else { 0 };
                s[8..16].copy_from_slice(&new_len.to_le_bytes());
                s[24..32].copy_from_slice(&new_len.to_le_bytes());
                self.exfat_put(loc, &mut pair).await?;
            }
        } else {
            self.link(last, new).await?;
        }
        Ok(new)
    }

    /// The first two slots of the exFAT set at `loc`: of the file, and with its size and clusters.
    pub(crate) async fn exfat_pair(&mut self, loc: EntryLoc) -> Result<[[u8; 32]; 2], D::Error> {
        let e = self.raw_at(loc.cluster, loc.off).await?;
        if e[0] != 0x85 {
            return Err(Error::Corrupt);
        }
        let l = self.loc_next(loc).await?;
        Ok([e, self.raw_at(l.cluster, l.off).await?])
    }

    /// Writes them, with the checksum of the set. Everything is read and summed before the first byte changes, so
    /// nothing comes between the two changes: in one sector they reach the card together.
    pub(crate) async fn exfat_put(&mut self, loc: EntryLoc, pair: &mut [[u8; 32]; 2]) -> Result<(), D::Error> {
        let mut sum = set_checksum(set_checksum(0, &pair[0], true), &pair[1], false);
        let mut l = loc;
        for k in 1..=pair[0][1] {
            l = self.loc_next(l).await?;
            if k > 1 {
                sum = set_checksum(sum, &self.raw_at(l.cluster, l.off).await?, false);
            }
        }
        pair[0][2..4].copy_from_slice(&sum.to_le_bytes());
        l = self.loc_next(loc).await?;
        self.modify_entry(l, |d| d.copy_from_slice(&pair[1])).await?;
        self.modify_entry(loc, |d| d.copy_from_slice(&pair[0])).await
    }

    /// Puts the checksum of a set right.
    pub(crate) async fn exfat_fix_checksum(&mut self, loc: EntryLoc) -> Result<(), D::Error> {
        let e = self.raw_at(loc.cluster, loc.off).await?;
        if e[0] != 0x85 {
            return Err(Error::Corrupt);
        }
        let sec = e[1];
        let mut sum = set_checksum(0, &e, true);
        let mut l = loc;
        for _ in 0..sec {
            l = self.loc_next(l).await?;
            let s = self.raw_at(l.cluster, l.off).await?;
            sum = set_checksum(sum, &s, false);
        }
        self.modify_entry(loc, |e| e[2..4].copy_from_slice(&sum.to_le_bytes())).await
    }

    /// exFAT name hash with the volume's up-case table.
    async fn exfat_name_hash(&mut self, name: &str) -> Result<u16, D::Error> {
        let mut h: u16 = 0;
        for u in name.encode_utf16() {
            let up = self.vol_upcase(u).await?;
            h = name_hash(h, up);
        }
        Ok(h)
    }

    /// Create an entry set for `name` in `parent`. Fails if the name exists.
    pub(crate) async fn create_entry(
        &mut self,
        parent: &mut DirSpec,
        name: &str,
        ne: NewEntry,
    ) -> Result<EntryInfo, D::Error> {
        let plan = self.plan_entry(parent, name, &ne, [EntryLoc::NONE; 2], None).await?;
        let main = self.put_entry(&plan, name, &ne).await?;
        Ok(EntryInfo {
            attr: ne.attr,
            first_cluster: ne.first,
            size: ne.size,
            valid: ne.valid,
            contig: ne.contig,
            start: plan.start(),
            main,
            count: plan.need as u8,
            index: plan.pos.index,
            created: ne.created,
            modified: ne.modified,
            sfn: if self.g.is_exfat() { name_of_hash(plan.hash) } else { plan.sfn },
            has_lfn: self.g.is_exfat() || plan.need > 1,
            cuts: self.cuts,
        })
    }

    /// Find the slots for a new entry set, making the folder longer if it has too few, and everything else that is
    /// needed to write it. The sets at `ignore` do not count as taking the name: `rename` removes them afterwards.
    /// `record` is the sector of its record, for the one step here that a power cut could spoil.
    pub(crate) async fn plan_entry(
        &mut self,
        parent: &mut DirSpec,
        name: &str,
        ne: &NewEntry,
        ignore: [EntryLoc; 2],
        record: Option<u32>,
    ) -> Result<Plan, D::Error> {
        let len16 = validate_name(name)?;
        let exfat = self.g.is_exfat();
        let short = if exfat { None } else { short_form(name) };
        let need: u32 = if exfat {
            2 + len16.div_ceil(15) as u32
        } else if short.is_some() {
            1
        } else {
            1 + len16.div_ceil(13) as u32
        };
        // One pass: existence, free run, short-name collisions.
        let mut cands = [[0u8; 11]; 8];
        if !exfat && short.is_none() {
            for (k, c) in cands.iter_mut().enumerate() {
                *c = sfn_candidate(name, k as u32);
            }
        }
        let mut taken: u8 = 0;
        let mut track = FreeTrack::new(need, exfat);
        let mut pos = self.start_pos(parent);
        let mut m = Matcher::new(name);
        let spec = *parent;
        while let Some(info) = self.next_set(&spec, &mut pos, &mut m, Some(&mut track), u32::MAX).await? {
            if ignore.iter().any(|l| (l.cluster, l.off) == (info.start.cluster, info.start.off)) {
                continue;
            }
            if m.ok || (info.has_lfn && !exfat && self.sfn_matches(&info, name)) {
                return Err(Error::AlreadyExists);
            }
            if !exfat {
                if let Some((s, _)) = short
                    && s == info.sfn
                {
                    return Err(Error::AlreadyExists);
                }
                for (k, c) in cands.iter().enumerate() {
                    if *c == info.sfn {
                        taken |= 1 << k;
                    }
                }
            }
        }
        let sfn = match short {
            Some((s, _)) => s,
            None if exfat => [0; 11],
            None => {
                let Some(k) = (0..8).find(|k| taken & (1 << k) == 0) else {
                    return Err(Error::DirectoryFull);
                };
                cands[k]
            }
        };
        // Space.
        let pos = if track.found {
            track.run_start
        } else {
            let trailing = track.run_len;
            let cb = self.g.cluster_bytes() / 32;
            let clusters = (need - trailing).div_ceil(cb);
            let mut first_new = END;
            if parent.first == 0 && !exfat {
                return Err(Error::DirectoryFull);
            }
            let (_, count_before) = self.dir_last_cluster(parent).await?;
            // Another program may have put the folder's own first two slots into two sectors.
            let guard = record.filter(|_| parent.self_loc.cluster != END && exfat && parent.self_loc.off % 512 == 480);
            if let Some(lba) = guard {
                self.record_growth(lba, parent.self_loc).await?;
            }
            for _ in 0..clusters {
                let c = self.grow_dir(parent).await?;
                if first_new == END {
                    first_new = c;
                }
            }
            if let Some(lba) = guard {
                self.cache.flush(&mut self.dev).await?;
                self.clear_record(lba).await?;
            }
            if trailing > 0 {
                track.run_start
            } else {
                DirPos { cluster: first_new, index: count_before * cb, ..DirPos::NONE }
            }
        };
        if let Some(p) = track.skipped {
            // A slot of zeros would end the folder in front of the new set.
            let loc = Self::loc_of(&p, parent);
            if self.raw_at(p.cluster, p.off).await?[0] == 0 {
                self.modify_entry(loc, |e| e[0] = 0x05).await?;
            }
        }
        let hash = if exfat { self.exfat_name_hash(name).await? } else { 0 };
        let mut plan = Plan { spec: *parent, pos, need, sfn, nt: short.map_or(0, |(_, nt)| nt), hash, sum: 0, exfat };
        if exfat {
            plan.sum = (0..need).fold(0, |sum, k| set_checksum(sum, &plan.slot(name, ne, k), k == 0));
        }
        Ok(plan)
    }

    /// Write a planned entry set; returns where its main slot is.
    pub(crate) async fn put_entry(&mut self, plan: &Plan, name: &str, ne: &NewEntry) -> Result<EntryLoc, D::Error> {
        let mut p = plan.pos;
        let mut main = EntryLoc::NONE;
        for k in 0..plan.need {
            if p.cluster == END {
                return Err(Error::Corrupt);
            }
            let loc = Self::loc_of(&p, &plan.spec);
            // No cut may leave an entry behind the folder's old end mark: the next new file would remove that.
            if p.off == 0 && self.cache.folder_above(self.pos_lba(p.cluster, 0)) {
                self.cache.flush(&mut self.dev).await?;
            }
            if k == if plan.exfat { 0 } else { plan.need - 1 } {
                main = loc;
            }
            let e = plan.slot(name, ne, k);
            self.modify_entry(loc, |d| d.copy_from_slice(&e)).await?;
            self.advance(&plan.spec, &mut p).await?;
        }
        Ok(main)
    }

    /// Mark an entry set deleted.
    pub(crate) async fn delete_entry(&mut self, info: &EntryInfo) -> Result<(), D::Error> {
        // Only a directory can be in the walk cache (or hold one); a file's
        // entry going leaves every directory where it was. Every removal
        // emptied the cache: each index or library build removes its
        // scratch files, and the next listing searched the card's root again.
        if info.is_dir() {
            self.forget_walks();
            self.single.iter_mut().filter(|c| **c == info.first_cluster).for_each(|c| *c = 0);
        }
        let exfat = self.g.is_exfat();
        let gone = |e: &mut [u8]| {
            if exfat {
                e[0] &= 0x7F;
            } else {
                e[0] = 0xE5;
            }
        };
        let sector = |l: EntryLoc| (l.cluster, l.off / 512);
        if sector(info.start) != sector(info.main) {
            // The entry that counts goes first. If the power went when only the parts of its long name were gone, the
            // file would be there under its short one.
            self.modify_entry(info.main, gone).await?;
            self.cache.flush(&mut self.dev).await?;
        }
        let mut l = info.start;
        for k in 0..info.count {
            if k > 0 {
                l = self.loc_next(l).await?;
            }
            self.modify_entry(l, gone).await?;
        }
        Ok(())
    }

    async fn dir_is_empty(&mut self, info: &EntryInfo) -> Result<bool, D::Error> {
        let spec = self.dir_spec(info);
        let mut pos = self.start_pos(&spec);
        Ok(self.next_set(&spec, &mut pos, &mut NoSink, None, u32::MAX).await?.is_none())
    }

    /// Create a directory.
    pub async fn create_dir(&mut self, path: &str) -> Result<(), D::Error> {
        self.check_prefix(path)?;
        self.begin_write().await?;
        let w = self.walk(path).await?;
        if w.name.is_empty() || w.info.is_some() {
            return Err(Error::AlreadyExists);
        }
        validate_name::<D::Error>(w.name)?;
        self.make_dir(w.parent, w.name, ATTR_DIR).await
    }

    /// Create the directory `name`, which does not exist, in `parent`.
    pub(crate) async fn make_dir(&mut self, mut parent: DirSpec, name: &str, attr: u8) -> Result<(), D::Error> {
        let c = self.alloc_cluster(0, !self.g.is_exfat()).await?;
        let now = self.now;
        if self.g.is_exfat() {
            self.zero_cluster(c, false).await?;
        } else {
            self.zero_cluster(c, true).await?;
            let lba = self.g.cluster_lba(c);
            let i = self.cache.load(&mut self.dev, lba, Kind::Meta, true).await?;
            let parent_cluster = if parent.first == self.spec_root().first { 0 } else { parent.first };
            let (d, t) = now.to_fat();
            let s = self.cache.data_mut(i);
            for (k, (nm, cl)) in [(*b".          ", c), (*b"..         ", parent_cluster)].iter().enumerate() {
                let e = &mut s[k * 32..k * 32 + 32];
                e[..11].copy_from_slice(nm);
                e[11] = ATTR_DIR;
                e[14..16].copy_from_slice(&t.to_le_bytes());
                e[16..18].copy_from_slice(&d.to_le_bytes());
                e[18..20].copy_from_slice(&d.to_le_bytes());
                e[20..22].copy_from_slice(&((cl >> 16) as u16).to_le_bytes());
                e[22..24].copy_from_slice(&t.to_le_bytes());
                e[24..26].copy_from_slice(&d.to_le_bytes());
                e[26..28].copy_from_slice(&(*cl as u16).to_le_bytes());
            }
            // "." and ".." must be on the medium before the entry naming
            // the directory (both are directory sectors in the cache).
            self.cache.flush_range(&mut self.dev, lba, 1).await?;
        }
        let cb = u64::from(self.g.cluster_bytes());
        let ne = NewEntry {
            attr,
            first: c,
            size: if self.g.is_exfat() { cb } else { 0 },
            valid: if self.g.is_exfat() { cb } else { 0 },
            contig: self.g.is_exfat(),
            created: now,
            modified: now,
        };
        match self.create_entry(&mut parent, name, ne).await {
            Ok(_) => {
                self.know_single(c);
                Ok(())
            }
            Err(e) => {
                let _ = self.free_chain(c, Chain::Row(1), None).await;
                Err(e)
            }
        }
    }

    /// Remove a file or an empty directory.
    pub async fn remove(&mut self, path: &str) -> Result<(), D::Error> {
        self.check_prefix(path)?;
        self.begin_write().await?;
        let w = self.walk(path).await?;
        if w.name.is_empty() {
            return Err(Error::InvalidName);
        }
        let info = w.info.ok_or(Error::NotFound)?;
        if info.is_dir() && !self.dir_is_empty(&info).await? {
            return Err(Error::DirectoryNotEmpty);
        }
        self.remove_entry(&info).await
    }

    pub(crate) async fn remove_entry(&mut self, info: &EntryInfo) -> Result<(), D::Error> {
        // Somebody may have it open, and have written what is not in the entry yet.
        self.cut();
        self.delete_entry(info).await?;
        // The entry must be gone on disk before its clusters can be reused.
        self.cache.flush(&mut self.dev).await?;
        self.free_entry_clusters(info).await
    }

    pub(crate) async fn free_entry_clusters(&mut self, info: &EntryInfo) -> Result<(), D::Error> {
        if info.first_cluster == 0 {
            return Ok(());
        }
        let size = u32::try_from(info.size.div_ceil(u64::from(self.g.cluster_bytes()))).unwrap_or(u32::MAX);
        let chain = match self.g.is_exfat() {
            true if info.contig => Chain::Row(size),
            true => Chain::Links(size.max(1)),
            false => Chain::Links(u32::MAX),
        };
        self.free_chain(info.first_cluster, chain, None).await
    }
}

#[cfg(test)]
mod tests {

    /// Regression: with round-robin eviction the art and
    /// library walks pushed `/.handos/index` out of the 3-slot cache and
    /// every listing searched the card's root again (60 ms on the player).
    /// A directory in use survives walks that pass through others.
    #[test]
    fn regress_a_walk_entry_in_use_survives_other_walks() {
        let spec = |f| DirSpec { first: f, contig: false, len: 4096, self_loc: EntryLoc::NONE };
        let mut w = WalkCache::EMPTY;
        w.insert(b"/.handos", spec(10));
        w.insert(b"/.handos/index", spec(11));
        for round in 0..50u32 {
            // A listing: the index folder is found in the cache.
            assert!(w.lookup("/.handos/index/3").is_some_and(|(s, n)| s.first == 11 && n == 14), "round {round}");
            // Art and library walks through other folders.
            for k in 0..4u32 {
                let key = [b'/', b'M', b'0' + (k as u8), b'/', b'a' + (round % 26) as u8];
                w.insert(&key, spec(100 + k));
            }
        }
    }

    /// A boosted entry outlives a long run of other walks.
    #[test]
    fn a_boosted_entry_outlives_many_walks() {
        let spec = |f| DirSpec { first: f, contig: false, len: 4096, self_loc: EntryLoc::NONE };
        let mut w = WalkCache::EMPTY;
        w.insert(b"/.handos/index", spec(11));
        w.boost(b"/.handos/index");
        for k in 0..200u32 {
            let key = [b'/', b'A' + (k % 26) as u8, b'0' + (k % 10) as u8];
            w.insert(&key, spec(100 + k));
        }
        assert!(w.lookup("/.handos/index/3").is_some_and(|(s, _)| s.first == 11));
    }
    use super::*;

    #[test]
    fn short_forms() {
        assert_eq!(short_form("README.TXT").unwrap().0, *b"README  TXT");
        assert_eq!(short_form("readme.txt").unwrap().1, 0x18);
        assert_eq!(short_form("README.txt").unwrap().1, 0x10);
        assert!(short_form("ReadMe.txt").is_none());
        assert!(short_form("long name.txt").is_none());
        assert!(short_form("a.b.c").is_none());
        assert!(short_form("toolongname.txt").is_none());
        assert!(short_form("x+y.txt").is_none());
    }

    #[test]
    fn candidates() {
        assert_eq!(&sfn_candidate("Long File Name.mp3", 0), b"LONGFI~1MP3");
        assert_eq!(&sfn_candidate("Long File Name.mp3", 3), b"LONGFI~4MP3");
        let c = sfn_candidate("Пётр.flac", 0);
        assert_eq!(&c[..3], b"___");
        assert_eq!(&c[8..], b"FLA");
        let h = sfn_candidate("x", 5);
        assert_eq!(&h[5..7], b"~2");
        assert_eq!(&sfn_candidate(".hidden", 0)[..8], b"HIDDEN~1");
    }

    #[test]
    fn checksums() {
        // known value: "FOO     BAR"
        let s = *b"FOO     BAR";
        let mut sum: u8 = 0;
        for &b in &s {
            sum = sum.rotate_right(1).wrapping_add(b);
        }
        assert_eq!(sfn_checksum(&s), sum);
    }

    #[test]
    fn name_validation() {
        assert!(validate_name::<()>("ok name.txt").is_ok());
        assert!(validate_name::<()>("bad?").is_err());
        assert!(validate_name::<()>("trailing.").is_err());
        assert!(validate_name::<()>("..").is_err());
        let long: std::string::String = core::iter::repeat_n('x', 256).collect();
        assert_eq!(validate_name::<()>(&long), Err(Error::NameTooLong));
    }
}

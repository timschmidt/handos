//! The record store: a log of checksummed frames on NOR flash.
//!
//! **Sectors.** The partition is a set of 4 KB sectors. Each starts with a
//! header in two steps: an erase count right after the erase, and a sequence
//! number when the sector is taken into use. Frames follow. The frame that is
//! latest in the log counts. Nothing is ever changed in place; old frames may
//! be written over with zeros, see below.
//!
//! **Records.** Up to [`BODY`] bytes a record is one frame. A longer one is a
//! head frame with a list of part names and its first bytes, and up to
//! [`MAX_PARTS`] part frames. An edit writes the parts that changed under new
//! names, then the head. The head is what makes the edit count, so a power
//! cut leaves either the old record or the new one.
//!
//! **Collecting.** To get space back, the live frames of a sector are copied
//! to the end of the log and the sector is erased. One such step is the
//! longest single piece of work: at most 4 KB read, 4 KB written, one erase.
//! [`Store::tidy`] does them ahead of need while the device is idle.
//!
//! **Old copies.** What an edit replaces stays in flash until its sector is
//! collected. That must not be so for the plain text of a record that is made
//! private, nor for what is deleted. The replaced frame is therefore written
//! over with zeros at once, and [`Store::wipe`] looks through the whole log
//! for still older copies, for frames that a power cut left half written, and
//! for sectors whose erase was cut. It is due after each start too, so a power
//! cut cannot make it forget. [`Store::remains`] says whether it is through.
//!
//! This relies on NOR flash taking a second write to the same words that only
//! clears bits. ESP-IDF's own key-value store does the same on these chips: it
//! changes the states of its entries that way and has a mode that sets deleted
//! values to zero (`NVS_READWRITE_PURGE`), and `esp-storage` implements
//! `MultiwriteNorFlash`. It does not hold with the chip's flash encryption
//! switched on, or for flash with error correction. Each such write is read
//! back; if it is not all zero, the sector is collected and erased instead.
//! Zeros cost no erase. A write to a page takes about as long as any other.
//!
//! **Trash.** A record in the trash keeps its parts; only its head is written
//! anew, with the time in front. It needs no key for that.
//!
//! The copies that [`Store::replace`] puts there are always sealed: the record
//! may be made private later, and nobody would think of them. A copy of
//! something public has the bit `DELETED` in its tag, and the record that it was
//! made of in place of the one it went along with. Both are bound to what is
//! sealed, so they cannot be forged; anyone can read them. It comes back public,
//! unless that record is private by then.
//!
//! **Checksums** cover the place of a frame too, so stale or misplaced bytes,
//! or a note whose text looks like a frame, are never taken for one.
//!
//! Futures must run to their end. Dropping one keeps flash consistent, but
//! the edit may come back at the next start.

use crate::index::{ALARM, At, Crowded, DELETED, Index, MARK, MULTI, PRIVATE, Phones, Slot, UNKNOWN};
use crate::phone::Digits;
use crate::record::{Contact, Event, Kind, Malformed, NAME_TAGS, Note, ReachKind, Task, fields, has_extra};
use crate::rule::{End, Freq, Rule};
use crate::seal::{KEY, NONCE, OVERHEAD, Sealer};
use crate::text::fold_into;
use crate::time::{MAX_DAY, MIN_DAY};
use crate::wire::{NoSpace, text};
use crate::zone::ZoneRule;
use core::ops::Range;
use embedded_storage_async::nor_flash::{NorFlash, NorFlashError, NorFlashErrorKind};
use zeroize::Zeroize;

pub const SECTOR: usize = 4096;
const SECTOR_HEAD: usize = 20;
/// Bytes of a sector that hold frames.
pub const USABLE: usize = SECTOR - SECTOR_HEAD;
const MAGIC: u32 = u32::from_le_bytes(*b"HPM1");
/// Frame: tag, category, payload length (2), checksum (4), id (4), change
/// counter or part name (4), time of the change (4).
pub const FRAME_HEAD: usize = 20;
/// Longest text in one frame. Four such frames fill a sector, sealed or not.
pub const BODY: usize = 956;
/// In front of the payload of a head in the trash: since when, and the record
/// that it went along with, or 0. Of an open copy, the record it was made of.
const TRASH: usize = 8;
const FRAME: usize = FRAME_HEAD + TRASH + OVERHEAD + BODY;
/// Parts are first written this long: five fill a sector, and there is room to type.
const PART: usize = 752;
/// What the head of a long record holds itself, enough for lists and titles.
pub const INLINE: usize = 256;
pub const MAX_PARTS: usize = 64;
/// Longest record: a note of 32 KB and some more.
pub const MAX_CONTENT: usize = 34 * 1024;

const HEAD_TAG: u8 = 0x40;
const PART_TAG: u8 = 0x80;
/// A head in the trash.
const TRASH_TAG: u8 = 0xc0;
/// All three.
const FORM: u8 = 0xc0;

/// Records of the store itself.
const STATE_ID: u32 = 0;
const INTENT_ID: u32 = 257;
pub const KEY_CHECK_ID: u32 = 258;
const EMPTY_ID: u32 = 259;
/// Kept here for `hand-sync`: the computers that may sync, always private.
/// Neither lists nor sync show it.
pub const PARTNERS_ID: u32 = 260;
const KEY_CHECK: &[u8] = b"HandOS private records";
/// Ids below this are not the owner's records.
pub const FIRST_ID: u32 = 1 << 24;
/// Each maker of records has a range of 2^24 ids. Those from here on in it
/// are never given out, and one that comes from elsewhere does not move the
/// counter: else a single such record would use up all numbers.
pub const LAST_IN_RANGE: u32 = 0xff_0000;
/// Names of categories: 1 to 255 for all kinds, as earlier versions had them,
/// and from here on 256 for each kind.
const CATEGORIES: u32 = 1 << 16;
/// So many records lose a category whose name is gone for a new one, at most.
/// Each takes a frame, up to 14 ms, and now and then a sector is erased.
pub const MOST_TAKEN_OFF: usize = 64;
/// From this kind on the store does not know what the contents are, only that
/// other crates keep secrets there: old copies are always wiped at once.
const GUARDED: u8 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The flash driver reports an error, or what was written does not read back.
    Flash(NorFlashErrorKind),
    /// No space left for this record: so much is missing, and nothing has
    /// been written. Deleting still works. See [`Store::fits`] to ask before.
    Full(Room),
    /// Longer than [`MAX_CONTENT`], or than the buffer given.
    TooLong,
    NotFound,
    /// A private record and no key.
    Locked,
    WrongKey,
    /// The record's bytes in flash are bad.
    Damaged,
    /// There is no store in this partition.
    NotFormatted,
    /// The memory given is too small for the partition or what it holds.
    Memory,
    /// Contents that no version of this code has written.
    Malformed,
}

impl From<Malformed> for Error {
    fn from(_: Malformed) -> Self {
        Error::Malformed
    }
}

impl From<NoSpace> for Error {
    fn from(_: NoSpace) -> Self {
        Error::TooLong
    }
}

fn flash_error(e: impl NorFlashError) -> Error {
    Error::Flash(e.kind())
}

/// Space in a store: what is left, what records take, or what is missing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Room {
    /// Bytes of flash.
    pub bytes: u32,
    /// Places in the index: one a record, and one for each 750 bytes of a long one.
    pub records: u32,
    /// Bytes for the names of contacts in memory.
    pub names: u32,
}

impl Room {
    /// What a new record takes. An edit needs less.
    pub fn of(class: Class, content: &[u8]) -> Room {
        let extra = if class.private { OVERHEAD } else { 0 };
        let mut name = [0; crate::index::MAX_NAME];
        let names = if class.kind == Kind::CONTACT { contact_entry(content, false, &mut name).2 } else { 0 };
        name.zeroize();
        let (parts, bytes) = if content.len() <= BODY {
            (0, aligned(FRAME_HEAD + extra + content.len()))
        } else {
            let rest = content.len() - INLINE;
            let parts = pieces(rest);
            let part = |i| aligned(FRAME_HEAD + extra + share(&(0..rest), parts, i).len());
            (parts, aligned(FRAME_HEAD + 1 + 2 * parts + extra + INLINE) + (0..parts).map(part).sum::<usize>())
        };
        Room { bytes: bytes as u32, records: 1 + parts as u32, names: names as u32 }
    }

    /// Both together.
    pub fn and(self, other: Room) -> Room {
        Room {
            bytes: self.bytes.saturating_add(other.bytes),
            records: self.records.saturating_add(other.records),
            names: self.names.saturating_add(other.names),
        }
    }

    /// What is missing if `self` is needed and `left` is there.
    fn beyond(self, left: Room) -> Result<(), Error> {
        let missing = Room {
            bytes: self.bytes.saturating_sub(left.bytes),
            records: self.records.saturating_sub(left.records),
            names: self.names.saturating_sub(left.names),
        };
        if missing == Room::default() { Ok(()) } else { Err(Error::Full(missing)) }
    }
}

/// The room that [`Store::replace`] takes to keep what is replaced. The copy is
/// sealed, whatever `class` says.
pub fn room_for_copy(class: Class, content: &[u8]) -> Room {
    let r = Room::of(Class { private: true, ..class }, content);
    Room { bytes: r.bytes.saturating_add(TRASH as u32), names: 0, ..r }
}

/// How many parts a text is cut into.
fn pieces(n: usize) -> usize {
    if n <= BODY { n.min(1) } else { n.div_ceil(PART) }
}

/// See [`Store::delete_all`].
pub const MOST_AT_ONCE: usize = (BODY - 1 - TRASH) / 4;

/// Whether old text is left in flash that must not be there: copies of what is
/// private now, or deleted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remains {
    /// None.
    Gone,
    /// Since the start [`Store::wipe`] has not looked everywhere yet. There is
    /// something only if the power was cut at the wrong moment.
    Unchecked,
    /// Yes. Do not say "erased" yet.
    Left,
}

/// What is in the trash.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trash {
    pub records: u32,
    /// What emptying it gives back.
    pub room: Room,
}

/// Sectors that one step looks through for old copies, as long as there are
/// none. Reading them takes less time than one erase.
const LOOKS: usize = 8;

/// So long one step may take to overwrite old copies, in microseconds. A
/// sector takes up to about 14 ms, and somebody may be typing.
const PIECE: usize = 2_500;

/// About how long the chip takes to write so many bytes within one page. One
/// word was measured as 166 us, a whole page is reckoned.
const fn write_time(len: usize) -> usize {
    155 + 3 * len
}

/// How far [`Store::wipe`] has got with one sector.
enum Wiped {
    Done,
    /// There is more to overwrite in it.
    Partly,
    /// Nothing could be done for lack of room.
    NoRoom,
}

const _: () = assert!(write_time(256) <= PIECE);

/// Places in the index kept for the store's own records.
const OWN_SLOTS: usize = 5;

/// What the store needs from outside when it writes.
pub trait Env {
    /// Seconds since 1970; 0 if the time is not known.
    fn now(&mut self) -> u32;
    /// Fill with random bytes from the hardware generator. A repeated value
    /// would break the secrecy of private records.
    fn random(&mut self, out: &mut [u8]);
}

/// What is known about one sector. 12 bytes.
#[derive(Clone, Copy, Debug)]
pub struct Sector {
    /// Place in the log, from 1.
    seq: u32,
    erases: u32,
    /// Bytes of frames that still count.
    live: u16,
    state: State,
    has_parts: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Must be erased before use.
    Dirty,
    Free,
    Log,
}

impl Sector {
    pub const NEW: Sector = Sector { seq: 0, erases: 0, live: 0, state: State::Dirty, has_parts: false };
}

/// Buffers for work in progress. Their contents mean nothing between calls.
pub struct Work {
    sector: [u8; SECTOR],
    frame: [u8; FRAME],
}

impl Work {
    pub const NEW: Work = Work { sector: [0; SECTOR], frame: [0; FRAME] };
}

/// The memory a store works in, meant for PSRAM.
pub struct Memory<'m> {
    pub slots: &'m mut [Slot],
    pub buckets: &'m mut [u16],
    pub sectors: &'m mut [Sector],
    pub names: &'m mut [u8],
    pub work: &'m mut Work,
}

/// [`Memory`] in one piece. `SLOTS`: records, deletion marks and parts of
/// long records. `BUCKETS`: more than `SLOTS`, better a third more: a search
/// looks at 8 places at worst on average then, at 4 with half more.
/// `SECTORS`: partition size / 4096. `NAMES`: about 32 bytes a contact.
pub struct Arena<const SLOTS: usize, const BUCKETS: usize, const SECTORS: usize, const NAMES: usize> {
    slots: [Slot; SLOTS],
    buckets: [u16; BUCKETS],
    sectors: [Sector; SECTORS],
    names: [u8; NAMES],
    work: Work,
}

impl<const S: usize, const B: usize, const T: usize, const N: usize> Arena<S, B, T, N> {
    #[allow(clippy::new_without_default, reason = "far too large to build on a stack")]
    pub const fn new() -> Self {
        Arena { slots: [Slot::EMPTY; S], buckets: [0; B], sectors: [Sector::NEW; T], names: [0; N], work: Work::NEW }
    }

    pub fn memory(&mut self) -> Memory<'_> {
        Memory {
            slots: &mut self.slots,
            buckets: &mut self.buckets,
            sectors: &mut self.sectors,
            names: &mut self.names,
            work: &mut self.work,
        }
    }
}

/// How the store looked at start-up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Sectors with bytes that are no frame. One after a power cut is normal.
    pub damaged_sectors: u32,
    /// Parts of long records that are missing.
    pub lost_parts: u32,
    /// A change of two records that was cut half way has been taken back, or
    /// a deletion of several has been finished.
    pub undone: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage {
    /// Bytes that count, and how many there may be.
    pub live: usize,
    pub limit: usize,
    /// Sectors ready to be written.
    pub free_sectors: usize,
    pub slots: usize,
    pub slots_free: usize,
    pub least_erased: u32,
    pub most_erased: u32,
    /// Since the start: collecting steps, records lost to bad flash, writes that had to be repeated.
    pub collected: u32,
    pub lost: u32,
    pub bad_writes: u32,
}

/// A record without its contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meta {
    pub id: u32,
    pub kind: Kind,
    pub category: u8,
    pub private: bool,
    /// Only the mark is left.
    pub deleted: bool,
    /// In the trash since then; 0 if the time was not known.
    pub trashed: Option<u32>,
    /// `private` only because it is a copy in the trash: it was public. See
    /// [`Store::comes_back_private`].
    pub was_open: bool,
    /// The store's counter at the record's last change.
    pub change: u32,
    /// Seconds since 1970.
    pub modified: u32,
}

/// What a caller decides about a record besides its contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Class {
    pub kind: Kind,
    /// 0 is none.
    pub category: u8,
    pub private: bool,
}

impl Class {
    pub fn new(kind: Kind) -> Self {
        Class { kind, category: 0, private: false }
    }
}

#[derive(Clone, Copy, Debug)]
struct Frame {
    offset: usize,
    /// Header and payload, without padding.
    len: usize,
    tag: u8,
    category: u8,
    id: u32,
    change: u32,
    modified: u32,
    /// Since when, and along with which record, or a copy of which.
    trashed: Option<(u32, u32)>,
}

/// A frame read into the work buffer: where its part names and its text are.
struct Loaded {
    frame: Frame,
    table: Range<usize>,
    body: Range<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct Saved {
    next_id: u32,
    change: u32,
    purge: u32,
}

/// How a long record is laid out after an edit.
struct Plan {
    names: [u16; MAX_PARTS],
    count: usize,
    /// Which of them are new, and the text they share out.
    new: Range<usize>,
    text: Range<usize>,
}

const fn aligned(n: usize) -> usize {
    n.next_multiple_of(4)
}

const CRC: [u32; 256] = {
    let mut t = [0; 256];
    let mut i = 0;
    while i < 256 {
        let (mut c, mut k) = (i as u32, 0);
        while k < 8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ c >> 1 } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
};

/// CRC-32 as in Ethernet and zip; start and end with `!0` and `!`.
fn crc(state: u32, bytes: &[u8]) -> u32 {
    bytes.iter().fold(state, |c, b| CRC[usize::from(c as u8 ^ b)] ^ c >> 8)
}

fn frame_crc(seq: u32, offset: usize, frame: &[u8]) -> u32 {
    let mut c = crc(!0, &seq.to_le_bytes());
    c = crc(c, &(offset as u32).to_le_bytes());
    c = crc(c, frame.get(..4).unwrap_or(&[]));
    !crc(c, frame.get(8..).unwrap_or(&[]))
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).and_then(|b| b.try_into().ok()).map_or(0, u32::from_le_bytes)
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).and_then(|b| b.try_into().ok()).map_or(0, u16::from_le_bytes)
}

impl Frame {
    fn at(buf: &[u8], offset: usize, seq: u32) -> Option<Frame> {
        let b = buf.get(offset..)?;
        let head = b.get(..FRAME_HEAD)?;
        let len = FRAME_HEAD + usize::from(u16_at(head, 2));
        let trash = head[0] & FORM == TRASH_TAG;
        if head[0] & FORM == 0
            || (trash && len < FRAME_HEAD + TRASH)
            || len > FRAME
            || frame_crc(seq, offset, b.get(..len)?) != u32_at(head, 4)
        {
            return None;
        }
        Some(Frame {
            offset,
            len,
            tag: head[0],
            category: head[1],
            id: u32_at(head, 8),
            change: u32_at(head, 12),
            modified: u32_at(head, 16),
            trashed: trash.then(|| (u32_at(b, FRAME_HEAD), u32_at(b, FRAME_HEAD + 4))),
        })
    }

    /// The next good frame of a sector. After bad bytes the search goes on
    /// word by word, so that damage to one frame costs only that frame.
    fn next(buf: &[u8], offset: &mut usize, seq: u32, bad: &mut bool) -> Option<Frame> {
        while *offset + FRAME_HEAD <= buf.len() {
            let rest = &buf[*offset..];
            if u32_at(rest, 0) == 0 {
                // Wiped.
                *offset += 4;
                continue;
            }
            if u32_at(rest, 0) == u32::MAX && rest.iter().all(|b| *b == 0xff) {
                return None;
            }
            if let Some(f) = Frame::at(buf, *offset, seq) {
                *offset += aligned(f.len);
                return Some(f);
            }
            *bad = true;
            *offset += 4;
        }
        None
    }

    fn is_head(&self) -> bool {
        self.tag & FORM != PART_TAG
    }

    fn part(&self) -> u16 {
        if self.is_head() { 0 } else { self.change as u16 }
    }

    /// Of a copy of something public in the trash: the record it was made of.
    fn copy_of(&self) -> Option<u32> {
        self.trashed.filter(|_| self.tag & DELETED != 0).map(|t| t.1)
    }

    fn payload(&self) -> Range<usize> {
        self.offset + FRAME_HEAD..self.offset + self.len
    }

    /// The list of parts, as a range of the buffer the frame is in.
    fn table(&self, buf: &[u8]) -> Range<usize> {
        let mut p = self.payload();
        p.start += if self.trashed.is_some() { TRASH } else { 0 };
        if !self.is_head() || self.tag & MULTI == 0 {
            return p.start..p.start;
        }
        let n = usize::from(buf.get(p.start).copied().unwrap_or(0)).min(MAX_PARTS);
        p.start..(p.start + 1 + 2 * n).min(p.end)
    }
}

/// The part names in a head's table.
fn names_in(table: &[u8]) -> impl Iterator<Item = u16> {
    table.get(1..).unwrap_or(&[]).as_chunks::<2>().0.iter().map(|b| u16_at(b, 0))
}

/// What is sealed together with the text, so that parts cannot be exchanged,
/// and nothing private be passed off as a copy of something public.
struct Bound([u8; 8 + 1 + 2 * MAX_PARTS + 4], usize);

impl Bound {
    fn new(id: u32, part: u16, kind: u8, table: &[u8], copy_of: Option<u32>) -> Self {
        let mut out = [0; 8 + 1 + 2 * MAX_PARTS + 4];
        out[..4].copy_from_slice(&id.to_le_bytes());
        out[4..6].copy_from_slice(&part.to_le_bytes());
        out[6..8].copy_from_slice(&[if part == 0 { kind & 7 } else { 0xff }, copy_of.is_some().into()]);
        let mut n = 8 + table.len().min(1 + 2 * MAX_PARTS);
        out[8..n].copy_from_slice(&table[..n - 8]);
        if let Some(of) = copy_of {
            out[n..n + 4].copy_from_slice(&of.to_le_bytes());
            n += 4;
        }
        Bound(out, n)
    }

    fn get(&self) -> &[u8] {
        &self.0[..self.1]
    }
}

/// For lists and searches, by kind:
/// - event: first and last day since 1970 on which it can happen
/// - contact: place of its name and phone numbers
/// - task: due day and priority
/// - note: time of the last change
/// - message and conversation: see [`crate::messages`]
///
/// A deletion mark has its change counter.
#[derive(Clone, Copy)]
struct Key {
    key: u32,
    flags: u8,
}

/// Two moments as days since 1970, in one number. What lies outside of 1970
/// to 2149 counts as the nearest day within.
pub(crate) fn days_key(from: i64, to: i64) -> u32 {
    let day = |t: i64| t.div_euclid(crate::time::DAY).clamp(0, 0xfffe) as u32;
    day(from) << 16 | day(to)
}

pub(crate) fn span_of(key: u32) -> (u32, u32) {
    (key >> 16, key & 0xffff)
}

/// Sorts by due day, then by priority; no day comes last.
pub(crate) fn due_key(due: Option<i32>, priority: u8) -> u32 {
    const { assert!((MAX_DAY - MIN_DAY) < 0x3f_ffff) };
    let day = due.map_or(0x3f_ffff, |d| (d.clamp(MIN_DAY, MAX_DAY) - MIN_DAY) as u32);
    day << 3 | u32::from(if priority == 0 { 4 } else { priority & 7 })
}

/// An upper bound for the last day of a rule, if one is easy to give.
fn last_day(rule: &Rule, start: i32) -> Option<i32> {
    match rule.end {
        End::Never => None,
        End::Day(d) => Some(d),
        End::Moment(t) => Some((t / crate::time::DAY) as i32 + 1),
        End::Count(n) => {
            let every = i64::from(n) * i64::from(rule.interval.max(1));
            let plain = rule.months == 0 && rule.month_days | rule.month_days_back == 0 && rule.positions == [0; 4];
            let by_day = rule.weekdays != 0 || rule.nth.iter().any(|n| n.nth != 0);
            let days = match rule.freq {
                Freq::Daily if plain && !by_day => every,
                Freq::Weekly if plain => (every + 1) * 7,
                _ => return None,
            };
            i32::try_from(i64::from(start) + days).ok()
        }
    }
}

fn event_key(e: &Event, content: &[u8], long: bool) -> Key {
    let (start, end) = e.span(e.start.day, &ZoneRule::UTC);
    let end_of = |day: i32| (i64::from(day) + 2) * crate::time::DAY + i64::from(e.length);
    let more = has_extra(content);
    let mut last = Some(end);
    if let Some(r) = &e.rule {
        last = last_day(r, e.start.day).map(end_of);
    }
    let mut first = start;
    if more {
        // Of a long record the days may lie beyond the part at hand.
        let days = || e.extra.iter().map(|d| d.day);
        first = if long { i64::MIN } else { days().min().map_or(start, |d| start.min(end_of(d - 4))) };
        last = last.filter(|_| !long).map(|l| days().max().map_or(l, |d| l.max(end_of(d))));
    }
    let mut flags = if e.rule.is_some() || more { MARK } else { 0 };
    if !e.alarms.as_slice().is_empty() {
        flags |= ALARM;
    }
    Key { key: days_key(first, last.unwrap_or(i64::MAX)), flags }
}

/// The names of a contact, folded and in the order lists are sorted by, and
/// its phone numbers; also the room the two take in memory.
fn contact_entry(content: &[u8], long: bool, name: &mut [u8; crate::index::MAX_NAME]) -> (usize, Phones, usize) {
    let mut phones = Phones::default();
    if let Ok(c) = Contact::decode(content) {
        c.reach.iter().filter(|r| r.kind == ReachKind::Phone).for_each(|r| phones.add(&Digits::new(r.value)));
    }
    // Some may lie beyond the first part.
    phones.more |= long;
    let n = contact_name(content, name);
    (n, phones, Index::entry_len(&name[..n], &phones))
}

fn contact_name(content: &[u8], out: &mut [u8; crate::index::MAX_NAME]) -> usize {
    let mut n = 0;
    let Ok(all) = fields(content) else { return 0 };
    for tag in NAME_TAGS {
        let mut i = all;
        while let Some((t, b)) = i.field() {
            if t == tag {
                // A byte below the space, so that "Li, Wu" sorts before "Li Wu, An".
                let start = if n == 0 { 0 } else { n + 1 };
                let len = out.get_mut(start..).map_or(0, |o| fold_into(text(b), o));
                if len > 0 {
                    if n > 0 {
                        out[n] = 1;
                    }
                    n = start + len;
                }
                break;
            }
        }
    }
    n
}

pub struct Store<'m, F> {
    flash: F,
    pub(crate) index: Index<'m>,
    sectors: &'m mut [Sector],
    work: &'m mut Work,
    /// The sector being filled and how far.
    open: Option<(usize, usize)>,
    next_seq: u32,
    /// The change counter: the value of the latest change.
    change: u32,
    /// The range of the ids made here, and the next one, if it is free.
    replica: u8,
    next_id: u32,
    saved: Saved,
    purging: bool,
    /// Sectors that are not in the log.
    free: usize,
    live: usize,
    key: Option<Sealer>,
    /// Goes up whenever a record changes, so that lists know they are old.
    epoch: u32,
    /// The same for each kind, and for the trash.
    epochs: [u32; 9],
    /// The next sector that [`Store::wipe`] looks at, and how many are left.
    wiping: (usize, usize),
    /// Something is known to be there.
    remains: bool,
    /// Goes up with each erase, and whenever zeros are written over something.
    cleared: u32,
    /// What went to the trash up to this change is being deleted for good.
    emptying: Option<u32>,
    /// Records taken out of the trash for good to make room.
    pub(crate) dropped: u32,
    turn: u32,
    collected: u32,
    lost: u32,
    bad_writes: u32,
}

/// Sectors kept back: one so that collecting always works, one for deleting when full.
const RESERVE: usize = 2;
/// Fewer sectors than this make no store.
const MIN_SECTORS: usize = 8;

impl<'m, F: NorFlash> Store<'m, F> {
    const SIZES: () = assert!(
        F::ERASE_SIZE == SECTOR && F::WRITE_SIZE <= 4 && F::READ_SIZE <= 4,
        "the store is made for 4 KB sectors and words of 4 bytes"
    );

    /// Make an empty store, over whatever is in the partition. Only flash
    /// that is not blank is erased now; `tidy` prepares the rest.
    pub async fn format(flash: &mut F, work: &mut Work) -> Result<(), Error> {
        let () = Self::SIZES;
        for s in 0..flash.capacity() / SECTOR {
            let at = (s * SECTOR) as u32;
            flash.read(at, &mut work.sector).await.map_err(flash_error)?;
            if work.sector.iter().any(|b| *b != 0xff) {
                flash.erase(at, at + SECTOR as u32).await.map_err(flash_error)?;
            }
        }
        // One sector in the log, still without frames, tells a store from blank flash.
        let mut head = [0; SECTOR_HEAD];
        sector_head(&mut head, 1, 1);
        flash.write(0, &head[..12]).await.map_err(flash_error)?;
        flash.write(12, &head[12..]).await.map_err(flash_error)
    }

    /// Read the whole log and build the index. `replica` marks the ids of
    /// records made here: the device is 1, each computer has its own number.
    pub async fn mount(flash: F, memory: Memory<'m>, replica: u8) -> Result<(Self, Report), Error> {
        let () = Self::SIZES;
        let count = flash.capacity() / SECTOR;
        let Memory { slots, buckets, sectors, names, work } = memory;
        let sectors = sectors.get_mut(..count).ok_or(Error::Memory)?;
        if !(MIN_SECTORS..=4095).contains(&count) || replica == 0 {
            return Err(Error::Memory);
        }
        sectors.fill(Sector::NEW);
        let mut s = Store {
            flash,
            index: Index::new(slots, buckets, names).ok_or(Error::Memory)?,
            sectors,
            work,
            open: None,
            next_seq: 1,
            change: 0,
            replica,
            next_id: u32::from(replica) << 24,
            saved: Saved::default(),
            purging: false,
            free: 0,
            live: 0,
            key: None,
            epoch: 0,
            epochs: [0; 9],
            wiping: (0, count),
            remains: false,
            cleared: 0,
            emptying: None,
            dropped: 0,
            turn: 0,
            collected: 0,
            lost: 0,
            bad_writes: 0,
        };
        let mut report = Report::default();
        s.read_sector_heads().await?;
        if s.free == 0 {
            s.take_back_move().await?;
        }
        s.read_heads(&mut report).await?;
        s.read_parts(&mut report).await?;
        s.live = s.sectors.iter().map(|s| usize::from(s.live)).sum();
        report.undone = match s.finish_intent().await {
            // Better an edit half done than a store that does not open.
            Err(Error::Full(_)) => false,
            r => r?,
        };
        s.purging = s.saved.purge > 0;
        let mut b = [0; BODY];
        s.emptying = match s.read(EMPTY_ID, &mut b).await {
            Ok((_, content)) => content.first_chunk().map(|c| u32::from_le_bytes(*c)),
            Err(e @ Error::Flash(_)) => return Err(e),
            Err(_) => None,
        };
        Ok((s, report))
    }

    async fn read_sector_heads(&mut self) -> Result<(), Error> {
        let (mut sum, mut known) = (0u64, 0u64);
        for i in 0..self.sectors.len() {
            let mut b = [0; SECTOR_HEAD];
            self.flash.read((i * SECTOR) as u32, &mut b).await.map_err(flash_error)?;
            let mut want = [0; SECTOR_HEAD];
            let (erases, seq) = (u32_at(&b, 4), u32_at(&b, 12));
            sector_head(&mut want, erases, seq);
            let s = &mut self.sectors[i];
            if b[..12] != want[..12] {
                continue;
            }
            s.erases = erases;
            (sum, known) = (sum + u64::from(erases), known + 1);
            if b == want && (1..u32::MAX).contains(&seq) {
                (s.state, s.seq) = (State::Log, seq);
                self.next_seq = self.next_seq.max(seq + 1);
            } else if b[12..] == [0xff; 8] {
                s.state = State::Free;
            }
        }
        // A sector whose erase was cut has lost its count.
        let usual = sum.checked_div(known).unwrap_or(0) as u32;
        self.sectors.iter_mut().filter(|s| s.state == State::Dirty && s.erases == 0).for_each(|s| s.erases = usual);
        self.free = self.sectors.iter().filter(|s| s.state != State::Log).count();
        if self.free == self.sectors.len() { Err(Error::NotFormatted) } else { Ok(()) }
    }

    /// Only collecting uses the last free sector, and then erases the one that it empties. If the power went in
    /// between, nothing could be written again: there would be no room to go on collecting. What the newest sector
    /// holds is still where it was, so that one can be erased.
    async fn take_back_move(&mut self) -> Result<(), Error> {
        let newest = self.sectors.iter().enumerate().max_by_key(|(_, s)| s.seq).map(|(i, s)| (i, s.seq));
        let Some((newest, seq)) = newest else { return Ok(()) };
        self.read_whole(newest).await?;
        // A mark for each of its frames, which does not depend on the place. As many as fit into a sector fit here.
        const { assert!((SECTOR - SECTOR_HEAD) / FRAME_HEAD * 4 <= FRAME) };
        let mark =
            |sector: &[u8; SECTOR], f: &Frame| frame_crc(0, 0, &sector[f.offset..f.offset + f.len]).to_le_bytes();
        let (mut offset, mut n) = (SECTOR_HEAD, 0);
        while let Some(f) = Frame::next(&self.work.sector, &mut offset, seq, &mut false) {
            self.work.frame[n..n + 4].copy_from_slice(&mark(&self.work.sector, &f));
            n += 4;
        }
        for i in (0..self.sectors.len()).filter(|i| *i != newest) {
            self.read_whole(i).await?;
            let (mut offset, seq) = (SECTOR_HEAD, self.sectors[i].seq);
            while let Some(f) = Frame::next(&self.work.sector, &mut offset, seq, &mut false) {
                let m = mark(&self.work.sector, &f);
                while let Some(at) = self.work.frame[..n].as_chunks().0.iter().position(|a| *a == m) {
                    n -= 4;
                    self.work.frame.copy_within(n..n + 4, 4 * at);
                }
            }
        }
        if n == 0 {
            // If it cannot be erased, it is not used.
            _ = self.erase(newest).await;
            self.free = 1;
        }
        Ok(())
    }

    /// The sector that follows `seq` in the log.
    fn after(&self, seq: u32) -> Option<usize> {
        let log = self.sectors.iter().enumerate().filter(|(_, s)| s.state == State::Log && s.seq > seq);
        log.min_by_key(|(_, s)| s.seq).map(|(i, _)| i)
    }

    async fn read_whole(&mut self, sector: usize) -> Result<(), Error> {
        self.flash.read((sector * SECTOR) as u32, &mut self.work.sector).await.map_err(flash_error)
    }

    async fn read_heads(&mut self, report: &mut Report) -> Result<(), Error> {
        let mut seq = 0;
        while let Some(i) = self.after(seq) {
            seq = self.sectors[i].seq;
            self.read_whole(i).await?;
            let (mut offset, mut bad) = (SECTOR_HEAD, false);
            while let Some(f) = Frame::next(&self.work.sector, &mut offset, seq, &mut bad) {
                self.count_id(f.id);
                if !f.is_head() {
                    self.sectors[i].has_parts = true;
                    continue;
                }
                self.change = self.change.max(f.change);
                let table = f.table(&self.work.sector);
                let body = table.end..f.payload().end;
                let content = &self.work.sector[body];
                if f.id == STATE_ID && content.len() == 12 {
                    let word = |i: usize| u32_at(content, 4 * i);
                    self.saved = Saved { next_id: word(0), change: word(1), purge: word(2) };
                    self.change = self.change.max(self.saved.change);
                }
                let at = At::new(i, f.offset, f.len);
                let mut slot = slot_of(&f, at);
                if !slot.is(PRIVATE) {
                    set_key(&mut self.index, &mut slot, content, f.modified).map_err(|_| Error::Memory)?;
                } else if slot.kind() == Kind::NOTE && slot.alive() {
                    // No secret, and the list of notes is sorted by it.
                    slot.key = f.modified;
                }
                let old = self.index.insert(slot).map_err(|_| Error::Memory)?;
                self.sectors[i].live += at.len() as u16;
                if let Some(o) = old {
                    self.sectors[o.at.sector()].live -= o.at.len() as u16;
                }
            }
            report.damaged_sectors += u32::from(bad);
        }
        // Saved is the id after the last one.
        self.count_id(self.saved.next_id.saturating_sub(1));
        Ok(())
    }

    /// Now that it is known which heads count, find the parts they name.
    async fn read_parts(&mut self, report: &mut Report) -> Result<(), Error> {
        let heads = self.index.slots().len();
        for i in 0..heads {
            let Some(slot) = self.index.get(i).copied().filter(|s| s.is(MULTI)) else { continue };
            let table = self.load(&slot, false).await?.table;
            for name in names_in(&self.work.sector[table]) {
                self.index.insert(Slot::of_part(slot.id, name, At::NONE)).map_err(|_| Error::Memory)?;
            }
        }
        let mut seq = 0;
        while let Some(i) = self.after(seq) {
            seq = self.sectors[i].seq;
            if !self.sectors[i].has_parts {
                continue;
            }
            self.read_whole(i).await?;
            let (mut offset, mut bad) = (SECTOR_HEAD, false);
            while let Some(f) = Frame::next(&self.work.sector, &mut offset, seq, &mut bad) {
                if f.is_head() {
                    continue;
                }
                if let Some(n) = self.index.find(f.id, f.part()) {
                    self.place(n, At::new(i, f.offset, f.len));
                }
            }
        }
        report.lost_parts = self.index.slots().iter().filter(|s| { s.at } == At::NONE).count() as u32;
        Ok(())
    }

    /// Note that a slot's frame is now at `at`.
    fn place(&mut self, slot: usize, at: At) {
        let Some(s) = self.index.get_mut(slot) else { return };
        let old = s.at;
        s.at = at;
        self.count(at, old);
    }

    fn count(&mut self, new: At, old: At) {
        if new != At::NONE {
            self.sectors[new.sector()].live += new.len() as u16;
            self.live += new.len();
        }
        if old != At::NONE {
            self.sectors[old.sector()].live -= old.len() as u16;
            self.live = self.live.saturating_sub(old.len());
        }
    }

    // Reading.

    /// Read one frame into the work buffer and check it; `open` also unseals it.
    async fn load(&mut self, slot: &Slot, open: bool) -> Result<Loaded, Error> {
        if { slot.at } == At::NONE {
            return Err(Error::Damaged);
        }
        let (sector, offset, len) = (slot.at.sector(), slot.at.offset(), slot.at.len());
        let seq = self.sectors[sector].seq;
        let mut frame = None;
        // Once more before giving up: a bad read is not yet bad flash.
        for _ in 0..2 {
            let to = self.work.sector.get_mut(offset..offset + len).ok_or(Error::Damaged)?;
            self.flash.read((sector * SECTOR + offset) as u32, to).await.map_err(flash_error)?;
            frame = Frame::at(&self.work.sector, offset, seq).filter(|f| f.id == slot.id && f.part() == slot.part());
            if frame.is_some() {
                break;
            }
        }
        let frame = frame.ok_or(Error::Damaged)?;
        let table = frame.table(&self.work.sector);
        let mut body = table.end..frame.payload().end;
        if open && frame.tag & PRIVATE != 0 && (frame.tag & DELETED == 0 || frame.trashed.is_some()) {
            let key = self.key.as_ref().ok_or(Error::Locked)?;
            let table = &self.work.sector[table.clone()];
            let ad = Bound::new(frame.id, frame.part(), frame.tag, table, frame.copy_of());
            key.open(ad.get(), &mut self.work.sector[body.clone()]).ok_or(Error::Damaged)?;
            body = body.start + NONCE..body.end - crate::seal::TAG;
        }
        Ok(Loaded { frame, table, body })
    }

    pub(crate) fn slot(&self, id: u32) -> Result<Slot, Error> {
        self.index.head(id).filter(|s| s.alive()).copied().ok_or(Error::NotFound)
    }

    /// The same for a record in the trash.
    pub(crate) fn trashed(&self, id: u32) -> Result<Slot, Error> {
        self.index.head(id).filter(|s| s.in_trash()).copied().ok_or(Error::NotFound)
    }

    /// The whole record. `buf` must hold it; [`MAX_CONTENT`] always does.
    pub async fn read<'b>(&mut self, id: u32, buf: &'b mut [u8]) -> Result<(Meta, &'b [u8]), Error> {
        let slot = self.slot(id)?;
        self.read_slot(slot, buf).await
    }

    /// The same for a record in the trash, where [`Store::read`] finds nothing.
    pub async fn read_trash<'b>(&mut self, id: u32, buf: &'b mut [u8]) -> Result<(Meta, &'b [u8]), Error> {
        let slot = self.trashed(id)?;
        self.read_slot(slot, buf).await
    }

    async fn read_slot<'b>(&mut self, slot: Slot, buf: &'b mut [u8]) -> Result<(Meta, &'b [u8]), Error> {
        let id = slot.id;
        let l = self.load(&slot, true).await?;
        let meta = meta_of(&l.frame);
        let (mut names, count) = self.names(&l);
        let mut len = l.body.len();
        buf.get_mut(..len).ok_or(Error::TooLong)?.copy_from_slice(&self.work.sector[l.body]);
        for name in &mut names[..count] {
            let part = self.index.find(id, *name).and_then(|i| self.index.get(i)).copied().ok_or(Error::Damaged)?;
            let l = self.load(&part, true).await?;
            let to = buf.get_mut(len..len + l.body.len()).ok_or(Error::TooLong)?;
            to.copy_from_slice(&self.work.sector[l.body.clone()]);
            len += l.body.len();
        }
        Ok((meta, buf.get(..len).unwrap_or(&[])))
    }

    /// The first bytes of a record with one read, for lists: everything up to
    /// [`BODY`] bytes, or [`INLINE`] bytes of a longer record. The flag says
    /// whether that is all.
    pub async fn peek<'b>(&mut self, id: u32, buf: &'b mut [u8; BODY]) -> Result<(Meta, &'b [u8], bool), Error> {
        let slot = self.slot(id)?;
        self.peek_slot(slot, buf).await
    }

    /// The same for a record in the trash.
    pub async fn peek_trash<'b>(&mut self, id: u32, buf: &'b mut [u8; BODY]) -> Result<(Meta, &'b [u8], bool), Error> {
        let slot = self.trashed(id)?;
        self.peek_slot(slot, buf).await
    }

    async fn peek_slot<'b>(&mut self, slot: Slot, buf: &'b mut [u8; BODY]) -> Result<(Meta, &'b [u8], bool), Error> {
        let l = self.load(&slot, true).await?;
        let to = buf.get_mut(..l.body.len()).ok_or(Error::Damaged)?;
        to.copy_from_slice(&self.work.sector[l.body]);
        Ok((meta_of(&l.frame), to, !slot.is(MULTI)))
    }

    /// What is known without the contents; works for deleted and locked records too.
    pub async fn meta(&mut self, id: u32) -> Result<Meta, Error> {
        let slot = self.index.head(id).copied().ok_or(Error::NotFound)?;
        Ok(meta_of(&self.load(&slot, false).await?.frame))
    }

    /// Give the pieces of a record's contents to `f`, in order.
    pub(crate) async fn pieces(&mut self, id: u32, mut f: impl FnMut(&[u8])) -> Result<(), Error> {
        let slot = self.slot(id)?;
        let l = self.load(&slot, true).await?;
        let (names, count) = self.names(&l);
        f(&self.work.sector[l.body]);
        for name in &names[..count] {
            let part = self.index.find(id, *name).and_then(|i| self.index.get(i)).copied().ok_or(Error::Damaged)?;
            let l = self.load(&part, true).await?;
            f(&self.work.sector[l.body]);
        }
        Ok(())
    }

    /// A number that two records share only if class and contents are equal.
    /// Sync uses it to tell a conflict from the same change made twice.
    pub async fn digest(&mut self, id: u32) -> Result<u64, Error> {
        let slot = self.slot(id)?;
        let mut d =
            crate::sync::Digest::new(Class { kind: slot.kind(), category: slot.category, private: slot.is(PRIVATE) });
        self.pieces(id, |b| d.add(b)).await?;
        Ok(d.finish())
    }

    fn names(&self, l: &Loaded) -> ([u16; MAX_PARTS], usize) {
        let mut names = [0; MAX_PARTS];
        let mut n = 0;
        for (to, name) in names.iter_mut().zip(names_in(&self.work.sector[l.table.clone()])) {
            *to = name;
            n += 1;
        }
        (names, n)
    }

    // Writing.

    /// Store a new record and return its id. When this returns, the record
    /// is safe in flash; the same goes for all changes below.
    ///
    /// If it does not fit, the trash makes room, the longest there first. That
    /// shows in [`Store::dropped`]; the owner should be told.
    pub async fn add(&mut self, class: Class, content: &[u8], env: &mut impl Env) -> Result<u32, Error> {
        loop {
            let id = self.free_id()?;
            match self.write(id, class, false, content, env.now(), env).await {
                Err(Error::Full(missing)) => self.drop_trash(missing, id, env).await?,
                r => return r.map(|()| id),
            }
        }
    }

    /// Note that an id is in use, if it is from the range of this store.
    fn count_id(&mut self, id: u32) {
        if id >> 24 == u32::from(self.replica) && id % FIRST_ID < LAST_IN_RANGE {
            self.next_id = self.next_id.max(id + 1);
        }
    }

    /// The number for a new record: the next one, or if that is taken or the
    /// range is through, one that was left out or is free again.
    fn free_id(&mut self) -> Result<u32, Error> {
        let first = u32::from(self.replica) << 24;
        let end = first + LAST_IN_RANGE;
        // Neither takes more steps than there are records.
        let free = |id: &u32| self.index.head(*id).is_none();
        let id = (self.next_id..end).find(free).or_else(|| (first..end).find(free));
        self.next_id = id.ok_or(Error::Full(Room { records: 1, ..Room::default() }))?;
        Ok(self.next_id)
    }

    /// Replace a record, or create it under an id from elsewhere (sync,
    /// Undo). Writing what is already there does nothing. A record in the
    /// trash comes back with the new contents.
    pub async fn put(&mut self, id: u32, class: Class, content: &[u8], env: &mut impl Env) -> Result<(), Error> {
        loop {
            match self.write(id, class, false, content, env.now(), env).await {
                Err(Error::Full(missing)) => self.drop_trash(missing, id, env).await?,
                r => return r,
            }
        }
    }

    /// The same for changes that come from elsewhere: what is there goes to the
    /// trash first, as a copy under a number of its own, if `keep` says so and
    /// the new contents are others. Nothing leaves the trash to make room; if
    /// there is none, nothing is changed. A power cut in between leaves one
    /// copy too many in the trash, never one too few.
    ///
    /// The copy is always sealed, which needs the key: the record may be made
    /// private one day. If it was public, it comes back so.
    ///
    /// `modified` is when it was changed there, 0 for now; never later than now.
    /// The copy is in the trash from now on, whatever that says.
    ///
    /// Fails with [`Error::Damaged`] if what is to be kept cannot be read. That
    /// it is in the trash already does not count: nobody could bring it back.
    pub async fn replace(
        &mut self,
        id: u32,
        class: Class,
        content: &[u8],
        keep: bool,
        modified: u32,
        env: &mut impl Env,
    ) -> Result<(), Error> {
        let now = env.now();
        let modified = if modified != 0 && (modified < now || now == 0) { modified } else { now };
        let there = self.index.head(id).copied().filter(|s| keep && !s.is_mark());
        let mut keep = None;
        if let Some(old) = there {
            match self.has_contents(&old, content).await? {
                Some(true) => {}
                Some(false) => keep = Some(old),
                None if old.in_trash() => {}
                None => return Err(Error::Damaged),
            }
        }
        if let Some(old) = keep {
            let copy = self.copy_to_trash(&old, env).await?;
            if copy.is_none() && old.alive() {
                return Err(Error::Damaged);
            }
            let done = self.write(id, class, false, content, modified, env).await;
            if done.is_err()
                && let Some(copy) = copy
            {
                _ = self.delete_one(copy, env).await;
            }
            return done;
        }
        self.write(id, class, false, content, modified, env).await
    }

    /// Whether a record, in the trash or not, has these contents. `None` if it
    /// cannot be read.
    async fn has_contents(&mut self, slot: &Slot, content: &[u8]) -> Result<Option<bool>, Error> {
        let l = match self.load(slot, true).await {
            Err(Error::Damaged) => return Ok(None),
            l => l?,
        };
        let (names, count) = self.names(&l);
        let mut rest = content.strip_prefix(&self.work.sector[l.body]);
        for name in &names[..count] {
            match self.load_part(slot.id, *name).await? {
                Some(part) => rest = rest.and_then(|r| r.strip_prefix(&self.work.sector[part])),
                None => return Ok(None),
            }
        }
        Ok(Some(rest.is_some_and(<[u8]>::is_empty)))
    }

    /// Returns the number of the copy, or `None` if the record cannot be read.
    async fn copy_to_trash(&mut self, old: &Slot, env: &mut dyn Env) -> Result<Option<u32>, Error> {
        if self.key.is_none() {
            return Err(Error::Locked);
        }
        let of = match self.load(old, false).await?.frame.copy_of() {
            None if !old.is(PRIVATE) => Some(old.id),
            of => of,
        };
        let (_, mut needed) = self.taken(old).await?;
        if !old.is(PRIVATE) {
            needed.bytes = needed.bytes.saturating_add(needed.records * aligned(OVERHEAD) as u32);
        }
        needed.bytes = needed.bytes.saturating_add(TRASH as u32);
        needed.beyond(self.room())?;
        self.make_room(needed.bytes as usize, RESERVE).await?;
        // It may lie in another place now.
        let old = self.index.head(old.id).copied().ok_or(Error::NotFound)?;
        let id = self.free_id()?;
        let time = env.now();
        let done = self.rewrite(&old, id, true, Some((time, of)), env).await?;
        self.count_id(id);
        Ok(done.then_some(id))
    }

    /// Write what `old` holds once more under a number, a new one or its own,
    /// sealed or not. `trashed`: since when, and if it was public, which
    /// record it was. The room for it must be there. `false` if it cannot be
    /// read: then nothing has changed.
    async fn rewrite(
        &mut self,
        old: &Slot,
        id: u32,
        private: bool,
        trashed: Option<(u32, Option<u32>)>,
        env: &mut dyn Env,
    ) -> Result<bool, Error> {
        let copy_of = trashed.and_then(|t| t.1);
        let private_tag = if private { PRIVATE } else { 0 };
        let mut nonce = [0; NONCE];
        if private {
            env.random(&mut nonce);
        }
        let mut text = zeroize::Zeroizing::new([0; BODY]);
        let l = self.load(old, true).await?;
        let (names, count) = self.names(&l);
        let names = &names[..count];
        let mut table = [0; 1 + 2 * MAX_PARTS];
        let t = l.table.len();
        table.get_mut(..t).ok_or(Error::Damaged)?.copy_from_slice(&self.work.sector[l.table]);
        // New names: under its own number the old parts count until the end.
        let mut parts = [(0, At::NONE); MAX_PARTS];
        let mut new = 0u16;
        for (i, name) in names.iter().enumerate() {
            new = new.wrapping_add(1);
            while new == 0 || names.contains(&new) {
                new = new.wrapping_add(1);
            }
            let Some(part) = self.load_part(old.id, *name).await? else { return Ok(false) };
            let n = part.len();
            text.get_mut(..n).ok_or(Error::Damaged)?.copy_from_slice(&self.work.sector[part]);
            let len = self.compose(id, new, PART_TAG | private_tag, &[], None, &text[..n], &nonce, private)?;
            frame_head(&mut self.work.frame, PART_TAG | private_tag, 0, len, id, u32::from(new), 0);
            parts[i] = (new, self.append(len).await?);
            table[1 + 2 * i..3 + 2 * i].copy_from_slice(&new.to_le_bytes());
        }
        let l = self.load(old, true).await?;
        let n = l.body.len();
        text.get_mut(..n).ok_or(Error::Damaged)?.copy_from_slice(&self.work.sector[l.body]);
        let form = if trashed.is_some() { TRASH_TAG } else { HEAD_TAG };
        let open = if copy_of.is_some() { DELETED } else { 0 };
        let tag = l.frame.tag & !(FORM | PRIVATE | DELETED) | form | private_tag | open;
        let mut len = self.compose(id, 0, tag, &table[..t], copy_of, &text[..n], &nonce, private)?;
        let trashed = trashed.map(|(time, of)| (time, of.unwrap_or(0)));
        if let Some((time, of)) = trashed {
            // This comes in between.
            let start = FRAME_HEAD + TRASH;
            self.work.frame.copy_within(FRAME_HEAD..len, start);
            self.work.frame[FRAME_HEAD..FRAME_HEAD + 4].copy_from_slice(&time.to_le_bytes());
            self.work.frame[FRAME_HEAD + 4..start].copy_from_slice(&of.to_le_bytes());
            len += TRASH;
        }
        self.change += 1;
        let (category, modified, change) = (old.category, l.frame.modified, self.change);
        frame_head(&mut self.work.frame, tag, category, len, id, change, modified);
        let at = self.append(len).await?;

        // It counts from here on.
        let f = Frame { offset: 0, len, tag, category, id, change, modified, trashed };
        let mut slot = slot_of(&f, at);
        set_key(&mut self.index, &mut slot, &text[..n], modified).map_err(|_| Error::Memory)?;
        let before = self.index.insert(slot).map_err(|_| Error::Memory)?;
        self.count(at, before.map_or(At::NONE, |b| b.at));
        let mut gone = [At::NONE; 1 + MAX_PARTS];
        if let Some(b) = before {
            gone[0] = b.at;
            for (name, gone) in names.iter().zip(&mut gone[1..]) {
                if let Some(s) = self.index.remove(id, *name) {
                    self.count(At::NONE, s.at);
                    *gone = s.at;
                }
            }
        }
        for (name, at) in &parts[..count] {
            self.index.insert(Slot::of_part(id, *name, *at)).map_err(|_| Error::Memory)?;
            self.count(*at, At::NONE);
        }
        self.touch(old.kind());
        self.touch_trash();
        if secret(Some(&slot)) {
            for at in gone {
                self.wipe_frame(at).await;
            }
        }
        Ok(true)
    }

    /// Delete a record for good, also one in the trash, with those that went
    /// there along with it. Leaves a mark, so that sync can pass the deletion
    /// on; see [`Store::purge`].
    pub async fn delete(&mut self, id: u32, env: &mut impl Env) -> Result<(), Error> {
        if self.trashed(id).is_ok() {
            let mut ids = [0; MOST_AT_ONCE];
            loop {
                let n = self.followers(id, &mut ids[..MOST_AT_ONCE - 1]).await?;
                if n < MOST_AT_ONCE - 1 {
                    ids[n] = id;
                    return self.delete_all(&ids[..=n], env).await;
                }
                self.delete_all(&ids[..n], env).await?;
            }
        }
        self.slot(id)?;
        self.delete_one(id, env).await
    }

    async fn delete_one(&mut self, id: u32, env: &mut dyn Env) -> Result<(), Error> {
        let slot = self.index.head(id).filter(|s| s.alive() || s.in_trash()).ok_or(Error::NotFound)?;
        let class = Class { kind: slot.kind(), category: 0, private: slot.is(PRIVATE) && !slot.is_open_copy() };
        self.write(id, class, true, &[], env.now(), env).await
    }

    /// Move to another category. Works for private records without the key.
    pub async fn set_category(&mut self, id: u32, category: u8, env: &mut impl Env) -> Result<(), Error> {
        let slot = self.slot(id)?;
        if slot.category == category {
            return Ok(());
        }
        let now = env.now();
        self.rehead(id, category, Some(now), None).await?;
        if let Some(s) = self.index.find(id, 0).and_then(|i| self.index.get_mut(i))
            && s.kind() == Kind::NOTE
        {
            s.key = now;
        }
        Ok(())
    }

    /// Write the head of a record anew with another category, or another
    /// place: in the trash since a time and along with a record, or not. What
    /// is sealed stays as it is, so this needs no key.
    async fn rehead(
        &mut self,
        id: u32,
        category: u8,
        modified: Option<u32>,
        trashed: Option<(u32, u32)>,
    ) -> Result<(), Error> {
        let head = |s: &Self| s.index.head(id).filter(|s| !s.is_mark()).copied().ok_or(Error::NotFound);
        let old = head(self)?;
        let back = old.in_trash() && trashed.is_none();
        let known = !old.is(PRIVATE) || self.key.is_some();
        if back && known && old.kind() == Kind::CONTACT {
            let l = self.load(&old, true).await?;
            let mut name = [0; crate::index::MAX_NAME];
            let entry = contact_entry(&self.work.sector[l.body], old.is(MULTI), &mut name).2;
            name.zeroize();
            self.index.names_room(entry).map_err(|c| Error::Full(Room { names: c.0 as u32, ..Room::default() }))?;
        }
        self.make_room(FRAME_HEAD + TRASH + old.at.len(), 1).await?;
        let old = head(self)?;
        let l = self.load(&old, false).await?;
        let from = l.table.start..l.frame.payload().end;
        let start = FRAME_HEAD + if trashed.is_some() { TRASH } else { 0 };
        let len = start + from.len();
        self.work.frame[start..len].copy_from_slice(&self.work.sector[from]);
        if let Some((time, along)) = trashed {
            self.work.frame[FRAME_HEAD..FRAME_HEAD + 4].copy_from_slice(&time.to_le_bytes());
            self.work.frame[FRAME_HEAD + 4..start].copy_from_slice(&along.to_le_bytes());
        }
        self.change += 1;
        let form = if trashed.is_some() { TRASH_TAG } else { HEAD_TAG };
        let tag = l.frame.tag & !FORM | form;
        let modified = modified.unwrap_or(l.frame.modified);
        frame_head(&mut self.work.frame, tag, category, len, id, self.change, modified);
        let at = self.append(len).await?;

        // It counts from here on.
        let i = self.index.find(id, 0).ok_or(Error::NotFound)?;
        self.place(i, at);
        let mut slot = Slot { category, ..old };
        slot.at = at;
        if back || trashed.is_some() {
            let f = Frame { offset: 0, len, tag, category, id, change: self.change, modified, trashed };
            slot = slot_of(&f, at);
            if back && known {
                let l = self.load(&slot, true).await?;
                set_key(&mut self.index, &mut slot, &self.work.sector[l.body], modified).map_err(|_| Error::Memory)?;
            } else if back && slot.kind() == Kind::NOTE {
                slot.key = modified;
            }
            self.touch_trash();
        }
        if let Some(s) = self.index.get_mut(i) {
            *s = slot;
        }
        self.touch(slot.kind());
        if secret(Some(&slot)) {
            self.wipe_frame(old.at).await;
        }
        Ok(())
    }

    // The trash.

    /// Move a record to the trash, together with others that make no sense
    /// without it: all of them or none (with more than [`MOST_AT_ONCE`], some
    /// of the others may have gone already after a power cut). For events see
    /// [`crate::calendar::trash_event`]. Works while locked and when the
    /// store is full. For sync the records are deleted.
    pub async fn trash(&mut self, id: u32, others: &[u32], env: &mut impl Env) -> Result<(), Error> {
        self.slot(id)?;
        let time = env.now();
        let mut ids = [0; MOST_AT_ONCE];
        let mut chunks = others.chunks(MOST_AT_ONCE - 1).peekable();
        loop {
            let some = chunks.next().unwrap_or(&[]);
            ids[..some.len()].copy_from_slice(some);
            let last = chunks.peek().is_none();
            ids[some.len()] = id;
            self.all_at_once(Batch::Trash(time, id), &ids[..some.len() + usize::from(last)], env).await?;
            if last {
                return Ok(());
            }
        }
    }

    /// Bring a record back from the trash, with those that went there along
    /// with it. For events see [`crate::calendar::restore_event`].
    ///
    /// Needs no key, unless it is a copy that [`Store::replace`] has made. That
    /// may also be [`Error::Full`]: it is written anew.
    pub async fn restore(&mut self, id: u32, env: &mut impl Env) -> Result<(), Error> {
        if self.trashed(id)?.is_open_copy() {
            return self.reopen(id, env).await;
        }
        let mut ids = [0; MOST_AT_ONCE];
        loop {
            let n = self.followers(id, &mut ids[..MOST_AT_ONCE - 1]).await?;
            if n < MOST_AT_ONCE - 1 {
                ids[n] = id;
                return self.all_at_once(Batch::Restore, &ids[..=n], env).await;
            }
            self.all_at_once(Batch::Restore, &ids[..n], env).await?;
        }
    }

    /// Whether a record in the trash is private once it is brought back. A copy
    /// of something public is not, unless the record that it was made of is
    /// private by now, or so long gone that nobody can tell; the same goes for
    /// the repeating event that a changed day belongs to. For that a copy of an
    /// event has to be read, which needs the key.
    pub async fn comes_back_private(&mut self, id: u32) -> Result<bool, Error> {
        let slot = self.trashed(id)?;
        if !slot.is_open_copy() {
            return Ok(slot.is(PRIVATE));
        }
        let of = self.load(&slot, false).await?.frame.copy_of();
        let of = of.and_then(|of| self.index.head(of)).filter(|s| s.kind() == slot.kind());
        let closed = |s: &Slot| s.is(PRIVATE) && !s.is_open_copy();
        if of.is_none_or(closed) || slot.kind() != Kind::EVENT {
            return Ok(of.is_none_or(closed));
        }
        // It lies in the first part, whatever comes after it.
        let l = self.load(&slot, true).await?;
        let origin = Event::decode(&self.work.sector[l.body]).ok().and_then(|e| e.origin);
        let series = origin.map(|o| self.index.head(o.event).filter(|s| s.kind() == Kind::EVENT));
        Ok(series.is_some_and(|s| s.is_none_or(closed)))
    }

    /// Bring a copy of something public back from the trash.
    async fn reopen(&mut self, id: u32, env: &mut dyn Env) -> Result<(), Error> {
        if self.key.is_none() {
            return Err(Error::Locked);
        }
        let private = self.comes_back_private(id).await?;
        let old = self.trashed(id)?;
        if old.kind() == Kind::CONTACT {
            let l = self.load(&old, true).await?;
            let mut name = [0; crate::index::MAX_NAME];
            let entry = contact_entry(&self.work.sector[l.body], old.is(MULTI), &mut name).2;
            name.zeroize();
            self.index.names_room(entry).map_err(|c| Error::Full(Room { names: c.0 as u32, ..Room::default() }))?;
        }
        // Not longer than it is now, so it does not count against the limit.
        let needed = self.taken(&old).await?.1.bytes;
        self.make_room(needed as usize, RESERVE).await?;
        let old = self.trashed(id)?;
        match self.rewrite(&old, id, private, None, env).await {
            Ok(true) => Ok(()),
            r => {
                // Some of it may lie there open now, and it is still in the trash.
                self.wipe_all();
                r.and(Err(Error::Damaged))
            }
        }
    }

    /// The records that went to the trash along with this one, as many as
    /// `ids` holds.
    async fn followers(&mut self, id: u32, ids: &mut [u32]) -> Result<usize, Error> {
        let mut n = 0;
        for i in 0..self.index.slots().len() {
            let Some(s) = self.index.get(i).copied() else { break };
            if n == ids.len() || !s.in_trash() || s.kind & ALARM == 0 {
                continue;
            }
            match self.load(&s, false).await {
                Ok(l) if l.frame.trashed.is_some_and(|t| t.1 == id) => {
                    ids[n] = s.id;
                    n += 1;
                }
                Ok(_) | Err(Error::Damaged) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(n)
    }

    /// Delete for good what is in the trash since before this time; all of it
    /// with `u32::MAX`. Does part of the work and says whether there is more.
    ///
    /// What was thrown away while the clock was not known counts from the
    /// first call with a clock that is.
    pub async fn empty_trash(&mut self, before: u32, env: &mut impl Env) -> Result<bool, Error> {
        if self.is_emptying() {
            // Dating something anew would save it from that.
            return self.empty_on(env).await.map(|_| true);
        }
        let now = env.now();
        let mut ids = [0; MOST_AT_ONCE];
        let mut n = 0;
        let due = |s: &&Slot| s.in_trash() && (before == u32::MAX || (s.since() != 0 && s.since() < before));
        for (to, s) in ids.iter_mut().zip(self.index.slots().iter().filter(due)) {
            *to = s.id;
            n += 1;
        }
        if n > 0 {
            self.delete_all(&ids[..n], env).await?;
            return Ok(self.index.slots().iter().any(|s| due(&s)));
        }
        let undated = self.index.slots().iter().find(|s| s.in_trash() && s.since() == 0).copied();
        let Some(s) = undated.filter(|_| now != 0) else { return Ok(false) };
        match self.load(&s, false).await.map(|l| l.frame.trashed.map_or(0, |t| t.1)) {
            Ok(along) => self.rehead(s.id, s.category, None, Some((now, along))).await?,
            // Nobody can bring it back.
            Err(Error::Damaged) => self.delete_one(s.id, env).await?,
            Err(e) => return Err(e),
        }
        Ok(true)
    }

    /// Delete for good what is in the trash now. This only writes down that
    /// it is to be done, so it is certain from here on, also after a power
    /// cut; [`Store::empty_on`] does it. What goes to the trash later, or is
    /// brought back before its turn, stays.
    pub async fn start_emptying(&mut self, env: &mut impl Env) -> Result<(), Error> {
        let until = self.change;
        self.write(EMPTY_ID, Class::new(Kind::SYSTEM), false, &until.to_le_bytes(), 0, env).await?;
        self.emptying = Some(until);
        Ok(())
    }

    /// Whether [`Store::empty_on`] has something to do.
    pub fn is_emptying(&self) -> bool {
        self.emptying.is_some()
    }

    /// Delete the next record of those, with what went along with it, and say
    /// whether there are more.
    pub async fn empty_on(&mut self, env: &mut impl Env) -> Result<bool, Error> {
        let Some(until) = self.emptying else { return Ok(false) };
        // Those that went along with another go together with it. If one is
        // left over, it has lost the other.
        for along in [false, true] {
            for i in 0..self.index.slots().len() {
                let Some(s) = self.index.get(i).copied() else { break };
                if !s.in_trash() || (s.kind & ALARM != 0) != along {
                    continue;
                }
                match self.load(&s, false).await {
                    Ok(l) if l.frame.change > until => {}
                    Ok(_) | Err(Error::Damaged) => return self.delete(s.id, env).await.map(|()| true),
                    Err(e) => return Err(e),
                }
            }
        }
        self.stop_emptying(env).await.map(|()| false)
    }

    /// Leave what is still in the trash there.
    pub async fn stop_emptying(&mut self, env: &mut impl Env) -> Result<(), Error> {
        if self.emptying.is_some() {
            self.write(EMPTY_ID, Class::new(Kind::SYSTEM), true, &[], 0, env).await?;
            self.emptying = None;
        }
        Ok(())
    }

    /// How much the trash holds. It counts as used space.
    pub fn trash_size(&self) -> Trash {
        let mut t = Trash::default();
        for s in self.index.slots() {
            let head = if s.is_part() { self.index.head(s.id) } else { Some(s) };
            if !head.is_some_and(Slot::in_trash) {
                continue;
            }
            t.room.bytes += s.at.len() as u32;
            if s.is_part() {
                t.room.records += 1;
            } else {
                // The deletion mark stays.
                t.room.bytes = t.room.bytes.saturating_sub(FRAME_HEAD as u32);
                t.records += 1;
            }
        }
        t
    }

    /// How many records have left the trash for good to make room for others
    /// since the last call. Tell the owner.
    pub fn dropped(&mut self) -> u32 {
        core::mem::take(&mut self.dropped)
    }

    /// Delete the oldest in the trash, apart from `keep`, if emptying it
    /// makes room for what is `missing`. Otherwise that is still the answer.
    async fn drop_trash(&mut self, missing: Room, keep: u32, env: &mut impl Env) -> Result<(), Error> {
        let there = self.trash_size().room;
        if missing.beyond(there).is_err() {
            return Err(Error::Full(missing));
        }
        // An unknown time counts as late, and the leader comes first.
        let order = |s: &&Slot| (s.since().wrapping_sub(1), s.kind & ALARM != 0);
        let oldest = self.index.slots().iter().filter(|s| s.in_trash() && s.id != keep).min_by_key(order);
        let id = oldest.ok_or(Error::Full(missing))?.id;
        let before = self.trash_size().records;
        self.delete(id, env).await?;
        self.dropped += before - self.trash_size().records;
        Ok(())
    }

    /// `dyn`, so that every kind of `Env` does not get a copy of its own: this
    /// is the store's largest function.
    async fn write(
        &mut self,
        id: u32,
        class: Class,
        deleted: bool,
        content: &[u8],
        now: u32,
        env: &mut dyn Env,
    ) -> Result<(), Error> {
        if content.len() > MAX_CONTENT {
            return Err(Error::TooLong);
        }
        let sealed = class.private && !deleted;
        if sealed && self.key.is_none() {
            return Err(Error::Locked);
        }
        let old = self.index.head(id).copied();
        let long = content.len() > BODY;
        let (inline, rest) = content.split_at(if long { INLINE } else { content.len() });
        let mut old_names = ([0; MAX_PARTS], 0);
        let mut same_head = false;
        // Frames that this replaces.
        let mut gone = ([At::NONE; 1 + MAX_PARTS], 0);
        let mut old_known = true;
        // The parts of the old record are of use if they are readable and sealed alike.
        let mut alike = false;
        if let Some(o) = old {
            alike = o.alive() && !deleted && o.is(PRIVATE) == class.private && o.kind() == class.kind;
            let l = match self.load(&o, alike).await {
                Err(Error::Damaged) => None,
                l => Some(l?),
            };
            (alike, old_known) = (alike && l.is_some(), l.is_some());
            if let Some(l) = l {
                old_names = self.names(&l);
                same_head =
                    alike && o.category == class.category && o.is(MULTI) == long && self.work.sector[l.body] == *inline;
            }
        }
        let old_parts = &old_names.0[..old_names.1];
        let plan = if long {
            self.plan(id, if alike { old_parts } else { &[] }, old_parts, rest).await?
        } else {
            Plan { names: [0; MAX_PARTS], count: 0, new: 0..0, text: 0..0 }
        };
        if same_head && plan.new.is_empty() && plan.count == old_names.1 {
            return Ok(());
        }

        // Everything that can fail for lack of room is tried before anything is written.
        let extra = if sealed { OVERHEAD } else { 0 };
        let piece = |i: usize| share(&plan.text, plan.new.len(), i);
        let part_len = |i: usize| FRAME_HEAD + extra + piece(i).len();
        let table = if long { 1 + 2 * plan.count } else { 0 };
        let head_len = FRAME_HEAD + table + extra + inline.len();
        let need = aligned(head_len) + (0..plan.new.len()).map(|i| aligned(part_len(i))).sum::<usize>();
        let unused = |n: &&u16| !plan.names[..plan.count].contains(n);
        let parts = old_parts.iter().filter(unused).filter_map(|n| self.index.get(self.index.find(id, *n)?));
        let freed = old.map_or(0, |o| o.at.len()) + parts.map(|s| s.at.len()).sum::<usize>();
        // The store's own records are few and small, and keep others whole.
        let own = class.kind == Kind::SYSTEM && id > u32::from(u8::MAX) && id < CATEGORIES;
        let records = (plan.new.len() + usize::from(old.is_none())) as u32;
        let needed = Room { bytes: if deleted || own { 0 } else { need as u32 }, records, names: 0 };
        let left = Room {
            bytes: (self.limit() + freed).saturating_sub(self.live) as u32,
            records: self.index.room().saturating_sub(if own { 0 } else { OWN_SLOTS }) as u32,
            names: 0,
        };
        needed.beyond(left)?;
        if class.kind == Kind::CONTACT && !deleted {
            let mut name = [0; crate::index::MAX_NAME];
            let entry = contact_entry(inline, long, &mut name).2;
            name.zeroize();
            let full = |c: Crowded| Error::Full(Room { names: c.0 as u32, ..Room::default() });
            self.index.names_room(entry).map_err(full)?;
        }
        self.make_room(need, if deleted || own { 1 } else { RESERVE }).await?;

        let mut nonce = [0; NONCE];
        if sealed {
            env.random(&mut nonce);
        }
        let private = if class.private { PRIVATE } else { 0 };
        let mut places = [At::NONE; MAX_PARTS];
        for i in 0..plan.new.len() {
            let part = plan.names[plan.new.start + i];
            let text = &rest[piece(i)];
            let len = self.compose(id, part, PART_TAG | private, &[], None, text, &nonce, sealed)?;
            frame_head(&mut self.work.frame, PART_TAG | private, 0, len, id, u32::from(part), 0);
            places[i] = self.append(len).await?;
        }
        let mut tag = HEAD_TAG | private | class.kind.0 & 7;
        let mut list = [0; 1 + 2 * MAX_PARTS];
        if long {
            tag |= MULTI;
            list[0] = plan.count as u8;
            for (to, n) in list[1..].as_chunks_mut::<2>().0.iter_mut().zip(&plan.names[..plan.count]) {
                to.copy_from_slice(&n.to_le_bytes());
            }
        }
        if deleted {
            tag |= DELETED;
        }
        let len = self.compose(id, 0, tag, &list[..table], None, inline, &nonce, sealed)?;
        self.change += 1;
        let change = self.change;
        frame_head(&mut self.work.frame, tag, class.category, len, id, change, now);
        let at = self.append(len).await?;

        // It counts from here on.
        let f = Frame { offset: 0, len, tag, category: class.category, id, change, modified: now, trashed: None };
        let mut slot = slot_of(&f, at);
        set_key(&mut self.index, &mut slot, inline, now).map_err(|_| Error::Memory)?;
        let old = self.index.insert(slot).map_err(|_| Error::Memory)?;
        let mut replaced = |at: At| {
            if at != At::NONE {
                gone.0[gone.1] = at;
                gone.1 += 1;
            }
        };
        self.count(at, old.map_or(At::NONE, |o| o.at));
        replaced(old.map_or(At::NONE, |o| o.at));
        for n in old_parts.iter().filter(|n| !plan.names[..plan.count].contains(n)) {
            if let Some(s) = self.index.remove(id, *n) {
                self.count(At::NONE, s.at);
                replaced(s.at);
            }
        }
        for (i, at) in places[..plan.new.len()].iter().enumerate() {
            let part = plan.names[plan.new.start + i];
            let old = self.index.insert(Slot::of_part(id, part, *at)).map_err(|_| Error::Memory)?;
            self.count(*at, old.map_or(At::NONE, |o| o.at));
        }
        self.count_id(id);
        self.touch(class.kind);
        if let Some(o) = old {
            self.touch(o.kind());
            if o.in_trash() {
                self.touch_trash();
            }
            if secret(Some(&slot)) {
                for at in &gone.0[..gone.1] {
                    self.wipe_frame(*at).await;
                }
                // Of what was open there may be older copies anywhere.
                if !old_known || !(o.is(PRIVATE) || o.kind().0 >= GUARDED || o.is_mark()) {
                    self.wipe_all();
                }
            }
        }
        Ok(())
    }

    /// Note that something of a kind has changed.
    fn touch(&mut self, kind: Kind) {
        self.epoch = self.epoch.wrapping_add(1);
        let e = &mut self.epochs[usize::from(kind.0 & 7)];
        *e = e.wrapping_add(1);
    }

    fn touch_trash(&mut self) {
        self.epochs[8] = self.epochs[8].wrapping_add(1);
    }

    fn touch_everything(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.epochs.iter_mut().for_each(|e| *e = e.wrapping_add(1));
    }

    /// Find what an edit left alone: the parts at the front and at the back
    /// that still match. What lies between is written anew.
    async fn plan(&mut self, id: u32, old: &[u16], taken: &[u16], rest: &[u8]) -> Result<Plan, Error> {
        let mut lens = [0; MAX_PARTS];
        let (mut i, mut j) = (0, old.len());
        let (mut from, mut to) = (0, rest.len());
        while i < j {
            let Some(l) = self.load_part(id, old[i]).await? else { break };
            if !rest[from..].starts_with(&self.work.sector[l.clone()]) {
                break;
            }
            lens[i] = l.len();
            from += l.len();
            i += 1;
        }
        while j > i {
            let Some(l) = self.load_part(id, old[j - 1]).await? else { break };
            if !rest[from..to].ends_with(&self.work.sector[l.clone()]) {
                break;
            }
            to -= l.len();
            j -= 1;
            lens[j] = l.len();
        }
        // A few typed letters join the part before or after them.
        let n = to - from;
        if n > 0 && n < INLINE {
            if i > 0 && lens[i - 1] + n <= BODY {
                i -= 1;
                from -= lens[i];
            } else if j < old.len() && lens[j] + n <= BODY {
                to += lens[j];
                j += 1;
            }
        }
        if i + pieces(to - from) + old.len() - j > MAX_PARTS {
            (i, j, from, to) = (0, old.len(), 0, rest.len());
        }
        let new = pieces(to - from);
        let mut p = Plan { names: [0; MAX_PARTS], count: i + new + old.len() - j, new: i..i + new, text: from..to };
        p.names[..i].copy_from_slice(&old[..i]);
        p.names[i + new..p.count].copy_from_slice(&old[j..]);
        // Names the old head does not use; until the new head is written, it counts.
        let mut name = taken.iter().copied().max().unwrap_or(0);
        for n in &mut p.names[i..i + new] {
            loop {
                name = name.wrapping_add(1);
                if name != 0 && !taken.contains(&name) {
                    break;
                }
            }
            *n = name;
        }
        Ok(p)
    }

    /// `None` for a part that cannot be read and so must be replaced.
    async fn load_part(&mut self, id: u32, name: u16) -> Result<Option<Range<usize>>, Error> {
        let Some(slot) = self.index.find(id, name).and_then(|i| self.index.get(i)).copied() else { return Ok(None) };
        match self.load(&slot, true).await {
            Ok(l) => Ok(Some(l.body)),
            Err(Error::Damaged) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Build a frame's payload in the work buffer and return the frame's length.
    #[allow(clippy::too_many_arguments, reason = "one caller, all of it needed")]
    fn compose(
        &mut self,
        id: u32,
        part: u16,
        tag: u8,
        table: &[u8],
        copy_of: Option<u32>,
        text: &[u8],
        nonce: &[u8; NONCE],
        sealed: bool,
    ) -> Result<usize, Error> {
        let start = FRAME_HEAD + table.len();
        let (before, after) = if sealed { (NONCE, crate::seal::TAG) } else { (0, 0) };
        let end = start + before + text.len() + after;
        let buf = self.work.frame.get_mut(..end).ok_or(Error::TooLong)?;
        buf[FRAME_HEAD..start].copy_from_slice(table);
        buf[start + before..end - after].copy_from_slice(text);
        if sealed {
            // One random value a record, made different for each part.
            let mut nonce = *nonce;
            for (n, p) in nonce[NONCE - 2..].iter_mut().zip(part.to_le_bytes()) {
                *n ^= p;
            }
            let ad = Bound::new(id, part, tag, table, copy_of);
            let key = self.key.as_ref().ok_or(Error::Locked)?;
            key.seal(&nonce, ad.get(), &mut buf[start..]).ok_or(Error::TooLong)?;
        }
        Ok(end)
    }

    /// Write the frame in the work buffer at the end of the log and read it back.
    async fn append(&mut self, len: usize) -> Result<At, Error> {
        let room = aligned(len);
        for _ in 0..3 {
            let (sector, offset) = match self.open {
                Some((s, o)) if o + room <= SECTOR => (s, o),
                _ => self.open_next().await?,
            };
            // Whatever happens next, this space is used.
            self.open = Some((sector, offset + room));
            let c = frame_crc(self.sectors[sector].seq, offset, &self.work.frame[..len]);
            self.work.frame[4..8].copy_from_slice(&c.to_le_bytes());
            self.work.frame[len..room].fill(0);
            let at = (sector * SECTOR + offset) as u32;
            let done = match self.flash.write(at, &self.work.frame[..room]).await {
                Ok(()) => self.reads_back(at, room).await,
                Err(e) => Err(flash_error(e)),
            };
            if done == Ok(true) {
                self.sectors[sector].has_parts |= self.work.frame[0] & FORM == PART_TAG;
                return Ok(At::new(sector, offset, len));
            }
            // Part of the text may be there now.
            self.wipe_all();
            done?;
            self.open = None;
            self.bad_writes += 1;
        }
        Err(Error::Flash(NorFlashErrorKind::Other))
    }

    async fn reads_back(&mut self, at: u32, len: usize) -> Result<bool, Error> {
        let mut b = [0; 64];
        for (i, want) in self.work.frame[..len].chunks(64).enumerate() {
            let got = &mut b[..want.len()];
            self.flash.read(at + 64 * i as u32, got).await.map_err(flash_error)?;
            if got != want {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Take the least worn free sector into use.
    async fn open_next(&mut self) -> Result<(usize, usize), Error> {
        for _ in 0..3 {
            let free = self.sectors.iter().enumerate().filter(|(_, s)| s.state != State::Log);
            let next = free.min_by_key(|(_, s)| (s.state == State::Dirty, s.erases)).map(|(i, _)| i);
            let i = next.ok_or(Error::Full(Room { bytes: SECTOR as u32, ..Room::default() }))?;
            // An erase that was cut can leave the header of a free sector with
            // old bytes behind it, so its state alone is not to be trusted.
            if self.sectors[i].state == State::Dirty || !self.is_blank(i).await? {
                self.erase(i).await?;
            }
            let mut head = [0; SECTOR_HEAD];
            let (erases, seq) = (self.sectors[i].erases, self.next_seq);
            sector_head(&mut head, erases, seq);
            self.sectors[i].state = State::Dirty;
            self.next_seq += 1;
            let at = (i * SECTOR) as u32;
            self.flash.write(at + 12, &head[12..]).await.map_err(flash_error)?;
            let mut back = [0; SECTOR_HEAD];
            self.flash.read(at, &mut back).await.map_err(flash_error)?;
            if back == head {
                self.sectors[i] = Sector { seq, erases, live: 0, state: State::Log, has_parts: false };
                self.free -= 1;
                return Ok((i, SECTOR_HEAD));
            }
            self.bad_writes += 1;
        }
        Err(Error::Flash(NorFlashErrorKind::Other))
    }

    /// Whether a free sector has nothing behind the first part of its header.
    async fn is_blank(&mut self, i: usize) -> Result<bool, Error> {
        let mut b = [0; 256];
        for at in (0..SECTOR).step_by(b.len()) {
            self.flash.read((i * SECTOR + at) as u32, &mut b).await.map_err(flash_error)?;
            let skip = if at == 0 { 12 } else { 0 };
            if b[skip..].iter().any(|b| *b != 0xff) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Erase a sector that is not in the log.
    async fn erase(&mut self, i: usize) -> Result<(), Error> {
        let at = (i * SECTOR) as u32;
        let erases = self.sectors[i].erases.saturating_add(1);
        self.cleared = self.cleared.wrapping_add(1);
        self.sectors[i] = Sector { erases, ..Sector::NEW };
        self.flash.erase(at, at + SECTOR as u32).await.map_err(flash_error)?;
        let mut head = [0; SECTOR_HEAD];
        sector_head(&mut head, erases, 0);
        self.flash.write(at, &head[..12]).await.map_err(flash_error)?;
        self.sectors[i].state = State::Free;
        Ok(())
    }

    // Collecting.

    /// Bytes of frames there may be. The rest keeps collecting cheap: at
    /// this limit a step still frees a tenth of a sector or more.
    fn limit(&self) -> usize {
        self.sectors.len().saturating_sub(4) * USABLE / 10 * 9
    }

    /// Collect until `bytes` can be written with `reserve` sectors left over.
    async fn make_room(&mut self, bytes: usize, reserve: usize) -> Result<(), Error> {
        let mut steps = 0;
        loop {
            let left = self.open.map_or(0, |(_, o)| SECTOR - o);
            // A frame that does not fit leaves less than its own length unused.
            let sectors = match bytes {
                b if b <= FRAME && b <= left => 0,
                b if b <= USABLE - FRAME => 1,
                b => 1 + b.div_ceil(USABLE - FRAME),
            };
            if self.free >= sectors + reserve {
                return Ok(());
            }
            // Beyond this the space that is left is too scattered to be worth it.
            if steps >= 24 * (sectors + 1) || !self.collect(false).await? {
                return Err(Error::Full(Room { bytes: bytes as u32, ..Room::default() }));
            }
            steps += 1;
        }
    }

    /// The closed sector with the least that counts, or the oldest.
    fn victim(&self, oldest: bool) -> Option<usize> {
        let open = self.open.map(|(s, _)| s);
        let closed = self.sectors.iter().enumerate().filter(|(i, s)| s.state == State::Log && Some(*i) != open);
        if oldest {
            return closed.min_by_key(|(_, s)| s.seq).map(|(i, _)| i);
        }
        closed.min_by_key(|(_, s)| (s.live, s.erases)).map(|(i, _)| i)
    }

    /// Whether some sector has not moved for so long that it should, to share out the wear.
    fn stale(&self) -> bool {
        let oldest = self.victim(true).map_or(self.next_seq, |i| self.sectors[i].seq);
        (self.next_seq - oldest) as usize > 4 * self.sectors.len()
    }

    /// One step. `false` if there is nothing to gain.
    async fn collect(&mut self, oldest: bool) -> Result<bool, Error> {
        self.turn = self.turn.wrapping_add(1);
        let oldest = oldest || (self.turn.is_multiple_of(4) && self.stale());
        let Some(v) = self.victim(oldest) else { return Ok(false) };
        let live = usize::from(self.sectors[v].live);
        // After bad writes there may be no free sector left, but often there
        // is room in the open one.
        let fits = self.free > 0 || live <= self.open.map_or(0, |(_, o)| SECTOR - o);
        if !fits || (!oldest && live + 40 > USABLE) {
            return Ok(false);
        }
        // Deletion marks may go only with the oldest sector: an older version
        // of the record elsewhere would come back to life.
        let may_purge = self.free >= 2
            && self.victim(true) == Some(v)
            && self.sectors.iter().all(|s| s.state != State::Dirty)
            && self.open.is_none_or(|(o, _)| self.sectors[o].seq > self.sectors[v].seq);
        self.clear(v, may_purge).await?;
        Ok(true)
    }

    /// Move what counts out of a sector and erase it.
    async fn clear(&mut self, v: usize, may_purge: bool) -> Result<(), Error> {
        let done = self.move_and_erase(v, may_purge).await;
        if done.is_err() {
            // What was moved is still in there as well.
            self.wipe_all();
        }
        done
    }

    async fn move_and_erase(&mut self, v: usize, may_purge: bool) -> Result<(), Error> {
        self.collected += 1;
        for _ in 0..2 {
            if self.sectors[v].live == 0 {
                break;
            }
            self.read_whole(v).await?;
            self.move_frames(v, may_purge).await?;
        }
        if self.sectors[v].live > 0 {
            self.drop_unreadable(v);
        }
        self.sectors[v].state = State::Dirty;
        self.free += 1;
        self.erase(v).await
    }

    /// Copy what counts from the sector in the work buffer to the end of the log.
    async fn move_frames(&mut self, v: usize, may_purge: bool) -> Result<(), Error> {
        let seq = self.sectors[v].seq;
        let (mut offset, mut bad) = (SECTOR_HEAD, false);
        while let Some(f) = Frame::next(&self.work.sector, &mut offset, seq, &mut bad) {
            let at = At::new(v, f.offset, f.len);
            let Some(i) = self.index.find(f.id, f.part()) else { continue };
            let Some(slot) = self.index.get(i).copied().filter(|s| { s.at } == at) else { continue };
            if may_purge && slot.is_mark() && slot.key <= self.saved.purge && !self.earlier(&f, seq) {
                // The counters must not fall back when their last holder goes.
                self.save_state().await?;
                self.index.remove(f.id, 0);
                self.count(At::NONE, at);
                self.epoch = self.epoch.wrapping_add(1);
                continue;
            }
            self.work.frame[..f.len].copy_from_slice(&self.work.sector[f.offset..f.offset + f.len]);
            let to = self.append(f.len).await?;
            // The slot is still where it was: nothing else runs in between.
            self.place(i, to);
        }
        Ok(())
    }

    /// Whether the sector in the work buffer has an older version of the record.
    fn earlier(&self, f: &Frame, seq: u32) -> bool {
        let (mut offset, mut bad) = (SECTOR_HEAD, false);
        core::iter::from_fn(|| Frame::next(&self.work.sector, &mut offset, seq, &mut bad))
            .take_while(|e| e.offset < f.offset)
            .any(|e| e.id == f.id)
    }

    /// Frames that count but cannot be read any more are given up.
    fn drop_unreadable(&mut self, v: usize) {
        let mut i = 0;
        while let Some(s) = self.index.get(i).copied() {
            if { s.at } == At::NONE || s.at.sector() != v {
                i += 1;
                continue;
            }
            self.lost += 1;
            self.touch(s.kind());
            if !s.is_part() {
                // The last slot moves here and is looked at next.
                self.index.remove(s.id, 0);
                self.count(At::NONE, s.at);
            } else {
                self.place(i, At::NONE);
                i += 1;
            }
        }
        self.sectors[v].live = 0;
    }

    // Old copies.

    /// Whether old text is left that must be gone.
    pub fn remains(&self) -> Remains {
        match self.wiping.1 {
            0 => Remains::Gone,
            _ if self.remains => Remains::Left,
            _ => Remains::Unchecked,
        }
    }

    /// Look at one more sector for old copies of what is private or deleted,
    /// and overwrite them, at most for 2.5 ms: a sector with many of them
    /// takes several calls. Call it until it returns `false`; 5 MB take 1,280
    /// calls with one read of 4 KB each if there is nothing to overwrite. It is the first thing that
    /// [`Store::tidy`] does, but after "make private" it should not wait for
    /// the device to be idle. If [`Store::remains`] does not say `Gone`
    /// afterwards, there was no free sector to work with: try again later.
    pub async fn wipe(&mut self) -> Result<bool, Error> {
        let (i, left) = self.wiping;
        if left == 0 {
            return Ok(false);
        }
        match self.wipe_sector(i).await? {
            Wiped::Done => {}
            // What is zero already is passed over next time. After a power
            // cut, the look at everything that follows a start finds the rest.
            Wiped::Partly => return Ok(true),
            Wiped::NoRoom => return Ok(false),
        }
        self.wiping.0 = if i + 1 < self.sectors.len() { i + 1 } else { 0 };
        // Another round may have been ordered meanwhile.
        self.wiping.1 = self.wiping.1.saturating_sub(1);
        self.remains &= self.wiping.1 > 0;
        Ok(self.wiping.1 > 0)
    }

    /// The same for several sectors, up to the first with something to
    /// overwrite.
    pub async fn wipe_some(&mut self) -> Result<bool, Error> {
        let before = self.cleared;
        for _ in 1..LOOKS {
            if !self.wipe().await? {
                return Ok(false);
            }
            if self.cleared != before {
                return Ok(true);
            }
        }
        self.wipe().await
    }

    /// Everything has to be looked through again.
    fn wipe_all(&mut self) {
        (self.wiping.1, self.remains) = (self.sectors.len(), true);
    }

    async fn wipe_sector(&mut self, i: usize) -> Result<Wiped, Error> {
        self.read_whole(i).await?;
        if self.sectors[i].state != State::Log {
            // An erase that was cut can leave whole frames behind.
            let from = if self.sectors[i].state == State::Free { 12 } else { 0 };
            let filled = |v: u8| self.work.sector[from..].iter().all(|b| *b == v);
            if filled(0xff) || filled(0) {
                return Ok(Wiped::Done);
            }
            let erased = self.erase(i).await;
            // A sector that cannot be erased may still take zeros.
            return if erased.is_err() && self.zero(i, 0..SECTOR).await {
                Ok(Wiped::Done)
            } else {
                erased.map(|()| Wiped::Done)
            };
        }
        let mut good = self.live_in(i) == usize::from(self.sectors[i].live);
        if !good {
            self.read_whole(i).await?;
            good = self.live_in(i) == usize::from(self.sectors[i].live);
        }
        // Everything between the frames that count is rubbish.
        let (mut offset, mut end, mut dirty) = (SECTOR_HEAD, SECTOR_HEAD, false);
        while good && !dirty && end < SECTOR {
            let next = self.next_live(i, &mut offset);
            let gap = end..next.as_ref().map_or(SECTOR, |f| f.start);
            end = next.map_or(SECTOR, |f| f.end);
            dirty = self.is_dirty(i, gap);
        }
        if good && !dirty {
            return Ok(Wiped::Done);
        }
        let (mut offset, mut end, mut left) = (SECTOR_HEAD, SECTOR_HEAD, PIECE);
        while good && end < SECTOR {
            let next = self.next_live(i, &mut offset);
            let mut gap = end..next.as_ref().map_or(SECTOR, |f| f.start);
            end = next.map_or(SECTOR, |f| f.end);
            if end == SECTOR {
                // What was never written stays blank.
                let blank = self.work.sector[gap.clone()].iter().rev().take_while(|b| **b == 0xff).count();
                let open = self.open.filter(|(o, _)| *o == i).map(|(_, offset)| offset);
                gap.end = open.unwrap_or(gap.end - blank / 4 * 4).max(gap.start);
            }
            while good && !gap.is_empty() {
                // The chip writes one page at a time.
                let page = gap.start..(gap.start / 256 * 256 + 256).min(gap.end);
                gap.start = page.end;
                if self.work.sector[page.clone()].iter().all(|b| *b == 0) {
                    continue;
                }
                let time = write_time(page.len());
                if time > left {
                    return Ok(Wiped::Partly);
                }
                left -= time;
                good = self.zero(i, page).await;
            }
        }
        if good {
            return Ok(Wiped::Done);
        }
        // Something that counts cannot be read, or this flash does not take
        // zeros: the hard way.
        if self.free == 0 && !(self.collect(false).await? && self.free > 0) {
            return Ok(Wiped::NoRoom);
        }
        if self.sectors[i].state == State::Log {
            self.open = self.open.filter(|(o, _)| *o != i);
            self.clear(i, false).await?;
        }
        Ok(Wiped::Done)
    }

    /// The place of the next frame that counts in the sector in the work buffer.
    fn next_live(&self, sector: usize, offset: &mut usize) -> Option<Range<usize>> {
        let seq = self.sectors[sector].seq;
        loop {
            let f = Frame::next(&self.work.sector, offset, seq, &mut false)?;
            let at = At::new(sector, f.offset, f.len);
            if self.index.find(f.id, f.part()).and_then(|i| self.index.get(i)).is_some_and(|s| { s.at } == at) {
                return Some(f.offset..f.offset + aligned(f.len));
            }
        }
    }

    fn live_in(&self, sector: usize) -> usize {
        let mut offset = SECTOR_HEAD;
        core::iter::from_fn(|| self.next_live(sector, &mut offset)).map(|f| f.len()).sum()
    }

    /// Whether the space between two frames that count holds a copy that
    /// should not be there, or anything that is no frame.
    fn is_dirty(&self, sector: usize, gap: Range<usize>) -> bool {
        let seq = self.sectors[sector].seq;
        let open = self.open.filter(|(o, at)| *o == sector && gap.contains(at)).map(|(_, at)| at);
        let part = &self.work.sector[..open.unwrap_or(gap.end)];
        let (mut offset, mut bad) = (gap.start, false);
        while let Some(f) = Frame::next(part, &mut offset, seq, &mut bad) {
            if secret(self.index.head(f.id)) {
                return true;
            }
        }
        let rest = &part[offset.min(part.len())..];
        // Before the end of the log nothing may look as if it was never
        // written: the end of a text that has only been wiped in part.
        bad || rest.iter().any(|b| *b != 0) && (open.is_some() || rest.iter().any(|b| *b != 0xff))
    }

    /// Overwrite part of a sector with zeros. `false` if that did not work.
    /// What the work buffer holds of the sector is still what is in flash.
    async fn zero(&mut self, sector: usize, range: Range<usize>) -> bool {
        self.work.frame.fill(0);
        self.cleared = self.cleared.wrapping_add(1);
        let mut at = range.start;
        while at < range.end {
            // The chip writes one page at a time.
            let end = (at / 256 * 256 + 256).min(range.end);
            let to = (sector * SECTOR + at) as u32;
            if self.flash.write(to, &self.work.frame[..end - at]).await.is_err() {
                return false;
            }
            at = end;
        }
        let mut b = [0; 64];
        for at in range.clone().step_by(b.len()) {
            let b = &mut b[..(range.end - at).min(64)];
            if self.flash.read((sector * SECTOR + at) as u32, b).await.is_err() || b.iter().any(|b| *b != 0) {
                return false;
            }
        }
        true
    }

    /// Overwrite one frame that no longer counts. If that fails, the edit
    /// that replaced it is still good, and [`Store::wipe`] has to do it.
    async fn wipe_frame(&mut self, at: At) {
        if at != At::NONE && !self.zero(at.sector(), at.offset()..at.offset() + at.len()).await {
            self.wipe_all();
        }
    }

    /// Delete a record without leaving a mark, for logs that nobody syncs.
    /// Its only copy is overwritten; as long as there may be others, it has
    /// to be a mark after all.
    pub(crate) async fn forget(&mut self, id: u32, env: &mut impl Env) -> Result<(), Error> {
        // Right after a start this takes a moment.
        while self.wiping.1 > 0 && self.wipe().await? {}
        let slot = self.slot(id)?;
        let last = match self.load(&slot, false).await {
            Ok(l) if self.wiping.1 == 0 && secret(Some(&slot)) => {
                id.saturating_add(1) >= self.next_id || l.frame.change == self.change
            }
            Err(e @ Error::Flash(_)) => return Err(e),
            _ => return self.delete(id, env).await,
        };
        if last {
            // The counters must not fall back.
            self.make_room(FRAME_HEAD + 12, 1).await?;
            self.save_state().await?;
        }
        let slot = self.slot(id)?;
        let l = self.load(&slot, false).await?;
        let (names, n) = self.names(&l);
        if !self.zero(slot.at.sector(), slot.at.offset()..slot.at.offset() + slot.at.len()).await {
            self.wipe_all();
            return self.delete(id, env).await;
        }
        self.index.remove(id, 0);
        self.count(At::NONE, slot.at);
        self.touch(slot.kind());
        for name in &names[..n] {
            if let Some(s) = self.index.remove(id, *name) {
                self.count(At::NONE, s.at);
                self.wipe_frame(s.at).await;
            }
        }
        Ok(())
    }

    /// The same for the mark of a deletion. `false` if there may still be
    /// older copies of the record: then the mark has to stay.
    pub(crate) async fn forget_mark(&mut self, id: u32) -> Result<bool, Error> {
        let mark = |s: &Self| s.index.head(id).filter(|s| s.is_mark()).copied().ok_or(Error::NotFound);
        let slot = mark(self)?;
        if self.wiping.1 > 0 || !secret(Some(&slot)) {
            return Ok(false);
        }
        if id.saturating_add(1) >= self.next_id || slot.key == self.change {
            // The counters must not fall back.
            self.make_room(FRAME_HEAD + 12, 1).await?;
            self.save_state().await?;
        }
        let at = mark(self)?.at;
        if self.wiping.1 > 0 || !self.zero(at.sector(), at.offset()..at.offset() + at.len()).await {
            self.wipe_all();
            return Ok(false);
        }
        self.index.remove(id, 0);
        self.count(At::NONE, at);
        self.epoch = self.epoch.wrapping_add(1);
        Ok(true)
    }

    /// Do one piece of housekeeping, or return `false` if there is none.
    /// Call it while the device is idle, again and again until it says so.
    /// Each piece includes at most one erase.
    pub async fn tidy(&mut self) -> Result<bool, Error> {
        if self.wiping.1 > 0 && self.wipe_some().await? {
            return Ok(true);
        }
        if let Some(i) = self.sectors.iter().position(|s| s.state == State::Dirty) {
            self.erase(i).await?;
            return Ok(true);
        }
        if self.purging && self.free > RESERVE {
            let due = |s: &Slot| s.is_mark() && s.key <= self.saved.purge;
            self.purging = self.index.slots().iter().any(due);
            // Marks in the open sector have to wait until it is full.
            if self.purging && self.collect(true).await? {
                return Ok(true);
            }
        }
        if self.free > RESERVE && self.stale() {
            return self.collect(true).await;
        }
        // Enough for the longest record, and more for a longer run of edits
        // as long as it comes cheap.
        let least = self.victim(false).map_or(USABLE, |v| usize::from(self.sectors[v].live));
        let wanted = (self.sectors.len() / 16).clamp(4, 32);
        let worth = (self.free < 16.min(wanted) && least < USABLE / 100 * 95) || least < USABLE / 2;
        if self.free < wanted && worth {
            return self.collect(false).await;
        }
        Ok(false)
    }

    /// All partners have seen the changes up to this counter: deletion marks
    /// that old are no longer needed. `tidy` removes them.
    pub async fn purge(&mut self, change: u32) -> Result<(), Error> {
        self.make_room(aligned(FRAME_HEAD + 12), 1).await?;
        self.saved.purge = self.saved.purge.max(change.min(self.change));
        self.saved.next_id = 0;
        self.save_state().await?;
        self.purging = true;
        Ok(())
    }

    /// What [`Store::purge`] was last given.
    pub fn purged(&self) -> u32 {
        self.saved.purge
    }

    async fn save_state(&mut self) -> Result<(), Error> {
        let now = Saved { next_id: self.next_id, change: self.change, purge: self.saved.purge };
        if now == self.saved {
            return Ok(());
        }
        let b = &mut self.work.frame;
        for (i, v) in [now.next_id, now.change, now.purge].into_iter().enumerate() {
            b[FRAME_HEAD + 4 * i..FRAME_HEAD + 4 * i + 4].copy_from_slice(&v.to_le_bytes());
        }
        let len = FRAME_HEAD + 12;
        frame_head(b, HEAD_TAG, 0, len, STATE_ID, self.change, 0);
        let at = self.append(len).await?;
        let slot = Slot { id: STATE_ID, at, ..Slot::EMPTY };
        let old = self.index.insert(slot).map_err(|_| Error::Memory)?;
        self.count(at, old.map_or(At::NONE, |o| o.at));
        self.saved = now;
        Ok(())
    }

    // Two records at once.

    /// Add a record and change another that refers to it: both or neither.
    /// The calendar needs this when one occurrence of a repeating event is
    /// changed. Returns the new id.
    pub async fn add_linked(
        &mut self,
        class: Class,
        content: &[u8],
        other: u32,
        other_content: &[u8],
        env: &mut impl Env,
    ) -> Result<u32, Error> {
        let slot = self.slot(other)?;
        let (before, there) = self.taken(&slot).await?;
        let class_other = Class { kind: slot.kind(), category: slot.category, private: slot.is(PRIVATE) };
        let needed = Room::of(class, content).and(Room::of(class_other, other_content));
        while let Err(Error::Full(missing)) = needed.beyond(self.room().and(there)) {
            self.drop_trash(missing, other, env).await?;
        }
        let id = self.free_id()?;
        // Written first: if this is still there at the next start, and the
        // other record has not changed, the new one is taken back.
        let mut intent = [0; 12];
        for (to, v) in intent.as_chunks_mut::<4>().0.iter_mut().zip([id, other, before]) {
            to.copy_from_slice(&v.to_le_bytes());
        }
        let system = Class::new(Kind::SYSTEM);
        self.write(INTENT_ID, system, false, &intent, 0, env).await?;
        // Not `add` and `put`: emptying the trash uses the same list.
        let mut done = self.write(id, class, false, content, env.now(), env).await.map(|()| id);
        if done.is_ok()
            && let Err(e) = self.write(other, class_other, false, other_content, env.now(), env).await
        {
            self.delete(id, env).await?;
            done = Err(e);
        }
        self.write(INTENT_ID, system, true, &[], 0, env).await?;
        done
    }

    /// The change counter of a record, and the room it takes.
    async fn taken(&mut self, slot: &Slot) -> Result<(u32, Room), Error> {
        let l = self.load(slot, false).await?;
        let (names, count) = self.names(&l);
        let parts = names[..count].iter().filter_map(|n| self.index.get(self.index.find(slot.id, *n)?));
        let bytes = slot.at.len() + parts.map(|s| s.at.len()).sum::<usize>();
        Ok((l.frame.change, Room { bytes: bytes as u32, records: 1 + count as u32, names: 0 }))
    }

    /// Delete several records for good: all of them or none. More than
    /// [`MOST_AT_ONCE`] go in several such steps, in the order given. Ids that
    /// are not there are passed over.
    pub async fn delete_all(&mut self, ids: &[u32], env: &mut impl Env) -> Result<(), Error> {
        for ids in ids.chunks(MOST_AT_ONCE) {
            self.all_at_once(Batch::Delete, ids, env).await?;
        }
        Ok(())
    }

    /// Do the same to at most [`MOST_AT_ONCE`] records.
    pub(crate) async fn all_at_once(&mut self, what: Batch, ids: &[u32], env: &mut dyn Env) -> Result<(), Error> {
        let system = Class::new(Kind::SYSTEM);
        if ids.len() > 1 {
            // Written first: what is on the list is done at the next start,
            // if this does not get so far.
            let mut list = [0; BODY];
            let start = what.head(&mut list);
            for (to, id) in list[start..].as_chunks_mut::<4>().0.iter_mut().zip(ids) {
                *to = id.to_le_bytes();
            }
            let len = start + 4 * ids.len();
            let all = (ids.len() + 1) * aligned(FRAME_HEAD) + aligned(FRAME_HEAD + len);
            self.make_room(all, 1).await?;
            self.write(INTENT_ID, system, false, &list[..len], 0, env).await?;
        }
        for id in ids {
            match self.one_of(what, *id, env).await {
                Ok(()) | Err(Error::NotFound) => {}
                Err(e) => return Err(e),
            }
        }
        if ids.len() > 1 {
            self.write(INTENT_ID, system, true, &[], 0, env).await?;
        }
        Ok(())
    }

    async fn one_of(&mut self, what: Batch, id: u32, env: &mut dyn Env) -> Result<(), Error> {
        let slot = self.index.head(id).copied().ok_or(Error::NotFound)?;
        match what {
            Batch::Delete => self.delete_one(id, env).await,
            Batch::Trash(time, with) if slot.alive() => {
                self.rehead(id, slot.category, None, Some((time, if with == id { 0 } else { with }))).await
            }
            Batch::Restore if slot.in_trash() && !slot.is_open_copy() => {
                self.rehead(id, slot.category, None, None).await
            }
            _ => Ok(()),
        }
    }

    /// The end of [`Store::all_at_once`] after a restart.
    async fn finish_batch(&mut self, list: &[u8], intent: u32) -> Result<bool, Error> {
        let (what, ids) = Batch::of(list);
        for id in ids.as_chunks::<4>().0 {
            let id = u32::from_le_bytes(*id);
            match self.meta(id).await {
                // Written after the list, so it was not meant.
                Ok(m) if m.change > intent => {}
                Err(e @ Error::Flash(_)) => return Err(e),
                Err(Error::NotFound) => {}
                _ => match self.one_of(what, id, &mut NoEnv).await {
                    Ok(()) | Err(Error::NotFound | Error::Damaged) => {}
                    Err(e) => return Err(e),
                },
            }
        }
        self.write(INTENT_ID, Class::new(Kind::SYSTEM), true, &[], 0, &mut NoEnv).await?;
        Ok(true)
    }

    async fn finish_intent(&mut self) -> Result<bool, Error> {
        let mut b = [0; BODY];
        let (id, at) = match self.read(INTENT_ID, &mut b).await {
            Ok((m, content)) if content.len() == 12 => (u32_at(content, 0), m.change),
            // A list of ids is never 12 bytes long.
            Ok((m, content)) => {
                let (n, change) = (content.len(), m.change);
                return self.finish_batch(&b[..n], change).await;
            }
            Err(e @ Error::Flash(_)) => return Err(e),
            Err(_) => return Ok(false),
        };
        let mut change = [None; 2];
        for (c, id) in change.iter_mut().zip([id, u32_at(&b, 4)]) {
            *c = match self.meta(id).await {
                Ok(m) => Some(m.change),
                Err(e @ Error::Flash(_)) => return Err(e),
                Err(_) => None,
            };
        }
        // The new record was the very next change, and the other never followed.
        let unchanged = change[0] == Some(at + 1) && change[1].is_none_or(|c| c == u32_at(&b, 8));
        let mut env = NoEnv;
        let undo = unchanged && self.slot(id).is_ok();
        if undo {
            self.delete(id, &mut env).await?;
        }
        self.write(INTENT_ID, Class::new(Kind::SYSTEM), true, &[], 0, &mut env).await?;
        Ok(undo)
    }

    // Private records.

    /// Give the key for private records. The first key given to a store is
    /// the one it keeps; another is refused. Reads every private record to
    /// put it into lists and searches.
    pub async fn unlock(&mut self, key: &[u8; KEY], env: &mut impl Env) -> Result<(), Error> {
        self.key = Some(Sealer::new(key));
        if let Err(e) = self.check_key(env).await {
            self.lock();
            return Err(e);
        }
        for i in 0..self.index.slots().len() {
            let Some(mut slot) = self.index.get(i).copied().filter(|s| s.alive() && s.is(PRIVATE)) else { continue };
            let l = match self.load(&slot, true).await {
                Err(Error::Damaged) => continue,
                l => l?,
            };
            let content = &self.work.sector[l.body];
            set_key(&mut self.index, &mut slot, content, l.frame.modified).map_err(|_| Error::Memory)?;
            if let Some(s) = self.index.get_mut(i) {
                *s = slot;
            }
        }
        self.touch_everything();
        Ok(())
    }

    async fn check_key(&mut self, env: &mut impl Env) -> Result<(), Error> {
        let mut b = [0; KEY_CHECK.len()];
        match self.read(KEY_CHECK_ID, &mut b).await {
            Ok((_, content)) if content == KEY_CHECK => Ok(()),
            Err(Error::NotFound) => {
                let class = Class { private: true, ..Class::new(Kind::SYSTEM) };
                self.write(KEY_CHECK_ID, class, false, KEY_CHECK, 0, env).await
            }
            Err(e @ Error::Flash(_)) => Err(e),
            _ => Err(Error::WrongKey),
        }
    }

    /// Forget the key and everything read with it. No private alarm rings
    /// after this; to keep the next ones, use [`crate::query::KeptAlarms::lock`].
    pub fn lock(&mut self) {
        self.key = None;
        self.index.forget_private();
        self.work.sector.zeroize();
        self.work.frame.zeroize();
        self.touch_everything();
    }

    pub fn is_locked(&self) -> bool {
        self.key.is_none()
    }

    // Looking around.

    /// Name a category for all kinds that have no name of their own for it;
    /// 1 to 255. An empty name removes it.
    pub async fn set_category_name(&mut self, category: u8, name: &str, env: &mut impl Env) -> Result<(), Error> {
        let id = u32::from(category.max(1));
        if !name.is_empty() {
            return self.put(id, Class::new(Kind::SYSTEM), name.as_bytes(), env).await;
        }
        match self.delete(id, env).await {
            Err(Error::NotFound) => Ok(()),
            r => r,
        }
    }

    pub async fn category_name<'b>(&mut self, category: u8, buf: &'b mut [u8; BODY]) -> Result<&'b str, Error> {
        let id = u32::from(category.max(1));
        Ok(text(self.peek(id, buf).await?.1))
    }

    /// Name a category of one kind of records. An empty name removes it, also
    /// if there is one for all kinds.
    pub async fn set_category_name_of(
        &mut self,
        kind: Kind,
        category: u8,
        name: &str,
        env: &mut impl Env,
    ) -> Result<(), Error> {
        let id = category_id(kind, category);
        if !name.is_empty() || self.slot(u32::from(category.max(1))).is_ok() {
            return self.put(id, Class::new(Kind::SYSTEM), name.as_bytes(), env).await;
        }
        match self.delete(id, env).await {
            Err(Error::NotFound) => Ok(()),
            r => r,
        }
    }

    /// The name of a category for one kind: its own, or else the one for all.
    pub async fn category_name_of<'b>(
        &mut self,
        kind: Kind,
        category: u8,
        buf: &'b mut [u8; BODY],
    ) -> Result<&'b str, Error> {
        let own = category_id(kind, category);
        let id = if self.slot(own).is_ok() { own } else { u32::from(category.max(1)) };
        let name = text(self.peek(id, buf).await?.1);
        if name.is_empty() { Err(Error::NotFound) } else { Ok(name) }
    }

    /// A number for a new category of one kind, or of all kinds, among those
    /// that are `nameless`. One whose name was deleted still stands in the
    /// records it had, also in the trash. So this looks for one that no record
    /// has, which is one walk through memory. If there is none, the one with
    /// the fewest is taken off them, a frame for each. `None` if that would be
    /// more than [`MOST_TAKEN_OFF`], or if one of them is damaged: rather no category than a wrong one.
    ///
    /// # Errors
    /// Those of [`Store::set_category`]. Some records may have none by then.
    pub async fn free_category(
        &mut self,
        kind: Option<Kind>,
        nameless: &[bool; 256],
        env: &mut impl Env,
    ) -> Result<Option<u8>, Error> {
        let of_kind = |s: &Slot| {
            let there = s.id >= FIRST_ID && !s.is_part() && (s.alive() || s.in_trash());
            there && s.category != 0 && kind.is_none_or(|k| k == s.kind())
        };
        let mut counts = [0u16; 256];
        for s in self.index.slots().iter().filter(|s| of_kind(s)) {
            let n = &mut counts[usize::from(s.category)];
            // What a number means to those who keep secrets here is unknown.
            *n = if s.kind().0 >= GUARDED { u16::MAX } else { n.saturating_add(1) };
        }
        let free = (1..=u8::MAX).filter(|i| nameless[usize::from(*i)]).min_by_key(|i| counts[usize::from(*i)]);
        let Some(i) = free.filter(|i| usize::from(counts[usize::from(*i)]) <= MOST_TAKEN_OFF) else {
            return Ok(None);
        };
        for _ in 0..counts[usize::from(i)] {
            let next = self.index.slots().iter().find(|s| of_kind(s) && s.category == i).copied();
            let Some(s) = next else { break };
            let done = if s.alive() {
                self.set_category(s.id, 0, env).await
            } else {
                match self.load(&s, false).await.map(|l| l.frame.trashed) {
                    Ok(trashed) => self.rehead(s.id, 0, None, trashed).await,
                    Err(e) => Err(e),
                }
            };
            match done {
                // It cannot be written anew, and keeps the number.
                Err(Error::Damaged) => return Ok(None),
                done => done?,
            }
        }
        Ok(Some(i))
    }

    /// The id of the n-th record in memory, with deleted ones if `deleted`.
    /// `None` at the end. Sync and backup walk through all numbers; the
    /// order holds only as long as [`Store::moves`] says the same.
    pub fn nth(&self, n: usize) -> Option<Listed> {
        let s = self.index.get(n)?;
        let own = !s.is_part() && (s.id >= CATEGORIES || (1..256).contains(&{ s.id }));
        let (trashed, deleted, was_open) = (s.in_trash(), !s.alive(), s.is_open_copy());
        Some(Listed { id: s.id, kind: s.kind(), deleted, trashed, private: s.is(PRIVATE), was_open, record: own })
    }

    /// The room that is left. Show the owner how full the store is long
    /// before this is nothing.
    pub fn room(&self) -> Room {
        Room {
            bytes: self.limit().saturating_sub(self.live) as u32,
            records: self.index.room().saturating_sub(OWN_SLOTS) as u32,
            names: self.index.names_left() as u32,
        }
    }

    /// Whether so much more fits; if not, the error says how much is missing.
    /// Ask this before work of many steps, like an import: add up
    /// [`Room::of`] for all of it.
    pub fn fits(&self, needed: Room) -> Result<(), Error> {
        needed.beyond(self.room())
    }

    /// How many records of a kind there are.
    pub fn count_of(&self, kind: Kind) -> usize {
        self.index.slots().iter().filter(|s| s.alive() && s.kind() == kind && s.id >= FIRST_ID).count()
    }

    /// So many places has the list that [`Store::nth`] shows.
    pub fn places(&self) -> usize {
        self.index.slots().len()
    }

    /// The change counter of the latest change.
    pub fn change(&self) -> u32 {
        self.change
    }

    /// A number that differs after any change to any record.
    pub fn epoch(&self) -> u32 {
        self.epoch
    }

    /// A number that differs if records may have changed their places in
    /// [`Store::nth`]: a walk with pauses may then have passed one over.
    pub fn moves(&self) -> u32 {
        self.index.moves
    }

    /// A number that differs after any change to a record of this kind.
    /// Names of categories are of the kind `SYSTEM`. Locking and unlocking
    /// change all kinds. For several kinds add the numbers, wrapping.
    pub fn epoch_of(&self, kind: Kind) -> u32 {
        self.epochs[usize::from(kind.0 & 7)]
    }

    /// The same for the trash.
    pub fn epoch_of_trash(&self) -> u32 {
        self.epochs[8]
    }

    /// The partition below, for tests of what is in it.
    pub fn flash(&self) -> &F {
        &self.flash
    }

    pub fn into_flash(self) -> F {
        self.flash
    }

    #[cfg(test)]
    pub(crate) fn flash_mut(&mut self) -> &mut F {
        &mut self.flash
    }

    pub fn usage(&self) -> Usage {
        let erases = self.sectors.iter().map(|s| s.erases);
        Usage {
            live: self.live,
            limit: self.limit(),
            free_sectors: self.free,
            slots: self.index.slots().len(),
            slots_free: self.index.room(),
            least_erased: erases.clone().min().unwrap_or(0),
            most_erased: erases.max().unwrap_or(0),
            collected: self.collected,
            lost: self.lost,
            bad_writes: self.bad_writes,
        }
    }

    // For Find: the log sector by sector.

    /// The sector that follows `seq` in the log, now in the work buffer:
    /// its place and sequence number.
    pub(crate) async fn next_sector(&mut self, seq: u32) -> Result<Option<(usize, u32)>, Error> {
        let Some(i) = self.after(seq) else { return Ok(None) };
        self.read_whole(i).await?;
        Ok(Some((i, self.sectors[i].seq)))
    }

    /// The next record in the sector in the work buffer that counts, and its
    /// text. Of long records only the first part is given.
    pub(crate) fn next_record(&mut self, sector: usize, offset: &mut usize) -> Option<(Slot, &[u8])> {
        let (i, seq) = (sector, self.sectors.get(sector)?.seq);
        *offset = (*offset).max(SECTOR_HEAD);
        loop {
            let f = Frame::next(&self.work.sector, offset, seq, &mut false)?;
            let at = At::new(i, f.offset, f.len);
            let Some(slot) = self.index.head(f.id).copied() else { continue };
            if !f.is_head() || { slot.at } != at || !slot.alive() || (slot.is(PRIVATE) && self.key.is_none()) {
                continue;
            }
            let table = f.table(&self.work.sector);
            let mut body = table.end..f.payload().end;
            if slot.is(PRIVATE) {
                let ad = Bound::new(f.id, 0, f.tag, &self.work.sector[table], None);
                let opened = self.key.as_ref().and_then(|k| k.open(ad.get(), &mut self.work.sector[body.clone()]));
                if opened.is_none() {
                    continue;
                }
                body = body.start + NONCE..body.end - crate::seal::TAG;
            }
            return Some((slot, &self.work.sector[body]));
        }
    }
}

/// One line of [`Store::nth`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listed {
    pub id: u32,
    pub kind: Kind,
    /// Also in the trash.
    pub deleted: bool,
    pub trashed: bool,
    pub private: bool,
    /// As in [`Meta`].
    pub was_open: bool,
    /// `false` for what only the store itself needs: skip it.
    pub record: bool,
}

/// What is done to several records at once.
#[derive(Clone, Copy)]
pub(crate) enum Batch {
    Delete,
    /// Since when, and the record that the others go along with.
    Trash(u32, u32),
    Restore,
}

impl Batch {
    /// How it starts in flash; returns the length, which is never such that
    /// the whole becomes 12 bytes long.
    fn head(self, out: &mut [u8; BODY]) -> usize {
        match self {
            Batch::Delete => 1,
            Batch::Trash(time, with) => {
                out[0] = 1;
                out[1..5].copy_from_slice(&time.to_le_bytes());
                out[5..9].copy_from_slice(&with.to_le_bytes());
                9
            }
            Batch::Restore => {
                out[0] = 2;
                1
            }
        }
    }

    fn of(list: &[u8]) -> (Batch, &[u8]) {
        let (what, start) = match list.first() {
            Some(1) => (Batch::Trash(u32_at(list, 1), u32_at(list, 5)), 9),
            Some(2) => (Batch::Restore, 1),
            _ => (Batch::Delete, 1),
        };
        (what, list.get(start..).unwrap_or(&[]))
    }
}

/// Whether old copies of a record must not stay: it is private, deleted or
/// never came to be, or not ours to judge. The store's own hold only numbers,
/// except for the keys of the partners.
fn secret(head: Option<&Slot>) -> bool {
    let own = |s: &Slot| (256..CATEGORIES).contains(&{ s.id }) && s.id != PARTNERS_ID;
    head.is_none_or(|s| (s.is(PRIVATE) || s.is_mark() || s.kind().0 >= GUARDED) && !own(s))
}

/// Whether this is the name of a category.
pub fn is_category(id: u32) -> bool {
    (1..256).contains(&id) || (CATEGORIES..CATEGORIES + (8 << 8)).contains(&id)
}

/// The record that holds the name of a category of one kind.
pub fn category_id(kind: Kind, category: u8) -> u32 {
    CATEGORIES | u32::from(kind.0 & 7) << 8 | u32::from(category.max(1))
}

/// Undoing needs neither time nor secrets: it only deletes.
struct NoEnv;

impl Env for NoEnv {
    fn now(&mut self) -> u32 {
        0
    }

    fn random(&mut self, _: &mut [u8]) {}
}

fn sector_head(b: &mut [u8; SECTOR_HEAD], erases: u32, seq: u32) {
    b[..4].copy_from_slice(&MAGIC.to_le_bytes());
    b[4..8].copy_from_slice(&erases.to_le_bytes());
    let c = !crc(!0, &b[..8]);
    b[8..12].copy_from_slice(&c.to_le_bytes());
    b[12..16].copy_from_slice(&seq.to_le_bytes());
    let c = !crc(!0, &b[..16]);
    b[16..].copy_from_slice(&c.to_le_bytes());
}

fn frame_head(b: &mut [u8; FRAME], tag: u8, category: u8, len: usize, id: u32, change: u32, modified: u32) {
    b[0] = tag;
    b[1] = category;
    b[2..4].copy_from_slice(&((len - FRAME_HEAD) as u16).to_le_bytes());
    b[8..12].copy_from_slice(&id.to_le_bytes());
    b[12..16].copy_from_slice(&change.to_le_bytes());
    b[16..20].copy_from_slice(&modified.to_le_bytes());
}

/// The i-th of `n` nearly equal shares.
fn share(all: &Range<usize>, n: usize, i: usize) -> Range<usize> {
    let cut = |i: usize| all.start + all.len() * i / n.max(1);
    cut(i)..cut(i + 1)
}

fn slot_of(f: &Frame, at: At) -> Slot {
    let kind = f.tag & (7 | PRIVATE | DELETED | MULTI);
    let (kind, key) = match f.trashed {
        Some((time, with)) => Slot::trashed(kind, time, with != 0 && f.copy_of().is_none(), f.copy_of().is_some()),
        None if kind & DELETED != 0 => (kind & !MULTI, f.change),
        None => (kind, UNKNOWN),
    };
    Slot { id: f.id, at, key, kind, category: f.category }
}

fn meta_of(f: &Frame) -> Meta {
    Meta {
        id: f.id,
        kind: Kind(f.tag & 7),
        category: f.category,
        private: f.tag & PRIVATE != 0,
        deleted: f.tag & DELETED != 0 && f.trashed.is_none(),
        trashed: f.trashed.map(|t| t.0),
        was_open: f.copy_of().is_some(),
        change: f.change,
        modified: f.modified,
    }
}

/// Fill in what lists and searches need. `content` may be the first part of a long record.
fn set_key(ix: &mut Index, slot: &mut Slot, content: &[u8], modified: u32) -> Result<(), Crowded> {
    if !slot.alive() {
        return Ok(());
    }
    let long = slot.is(MULTI);
    let unknown = Key { key: UNKNOWN, flags: 0 };
    let key = match slot.kind() {
        Kind::EVENT => Event::decode(content).map_or(unknown, |e| event_key(&e, content, long)),
        Kind::CONTACT => {
            let mut name = [0; crate::index::MAX_NAME];
            let (n, phones, _) = contact_entry(content, long, &mut name);
            let key = ix.add_name(slot.id, &name[..n], &phones)?;
            name.zeroize();
            let star = Contact::decode(content).is_ok_and(|c| c.star);
            Key { key, flags: if star { MARK } else { 0 } }
        }
        Kind::TASK => Task::decode(content).map_or(unknown, |t| Key {
            key: due_key(t.due, t.priority),
            flags: if t.done.is_some() { MARK } else { 0 } | if t.remind.is_some() { ALARM } else { 0 },
        }),
        Kind::NOTE => Note::decode(content).map_or(unknown, |_| Key { key: modified, ..unknown }),
        k => {
            let (key, flags) = crate::messages::key_of(k, content);
            Key { key, flags }
        }
    };
    slot.key = key.key;
    slot.kind |= key.flags;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;
    use std::vec;

    /// Who can write to the flash, but has no key, marks something private in
    /// the trash as a copy of something public. It must not come back open.
    #[test]
    fn a_forged_copy_opens_nothing() {
        const SECRET: Class = Class { private: true, ..Class { kind: Kind::NOTE, category: 0, private: false } };
        for forged in [false, true] {
            let (mut flash, mut arena, mut env) = (Flash::new(16), small(), TestEnv::new());
            run(Store::<&mut Flash>::format(&mut &mut flash, &mut { Work::NEW })).unwrap();
            let (public, id, at, seq) = {
                let (mut s, _) = run(Store::mount(&mut flash, arena.memory(), 1)).unwrap();
                run(s.unlock(&[7; 32], &mut env)).unwrap();
                let public = run(s.add(Class::new(Kind::NOTE), b"\x01open", &mut env)).unwrap();
                let id = run(s.add(SECRET, b"\x01secret", &mut env)).unwrap();
                run(s.trash(id, &[], &mut env)).unwrap();
                let at = s.trashed(id).unwrap().at;
                (public, id, at.sector() * SECTOR + at.offset(), s.sectors[at.sector()].seq)
            };
            if forged {
                let frame = &mut flash.data[at..];
                let len = FRAME_HEAD + usize::from(u16_at(frame, 2));
                frame[0] |= DELETED;
                frame[FRAME_HEAD + 4..FRAME_HEAD + 8].copy_from_slice(&public.to_le_bytes());
                let sum = frame_crc(seq, at % SECTOR, &frame[..len]);
                frame[4..8].copy_from_slice(&sum.to_le_bytes());
            }
            let (mut s, _) = run(Store::mount(&mut flash, arena.memory(), 1)).unwrap();
            run(s.unlock(&[7; 32], &mut env)).unwrap();
            assert_eq!(run(s.meta(id)).unwrap().was_open, forged);
            let done = run(s.restore(id, &mut env));
            assert_eq!(done, if forged { Err(Error::Damaged) } else { Ok(()) });
            assert!(run(s.meta(id)).unwrap().private);
            let mut b = vec![0; 100];
            assert_eq!(run(s.read(id, &mut b)).is_ok(), !forged);
        }
    }
}

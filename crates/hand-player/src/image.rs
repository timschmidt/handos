//! The firmware's persistent images: the player store as
//! one fixed-size byte image (`/.handos/player.bin`) and the play queue file
//! (`/.handos/queue.bin`).
//!
//! `player.bin` (680 bytes) is the four [`PlayerStore`] values at fixed
//! offsets, each carrying its own magic, sequence number (resume slots) and
//! CRC-32:
//!
//! | Offset | Bytes | Value |
//! |---|---|---|
//! | 0 | 64 | resume slot A ([`ResumeRecord`], magic `YPL1`) |
//! | 64 | 64 | resume slot B |
//! | 128 | 460 | bookmarks (magic `YBM2`: count, then per bookmark the
//! track locator, frame and sample rate) |
//! | 588 | 92 | automatic bookmarks of long files (magic `YAM1`: count,
//! then per mark the track locator and frame) |
//!
//! The firmware keeps the resume slots in RAM ([`StoreImage`]; the
//! bookmarks live in the player) and writes only the changed span back in
//! place, so a write cut short by a power loss damages at most the slot
//! being written (the other slot still loads). A 588-byte file of an
//! older firmware loads with no automatic bookmarks.
//!
//! `queue.bin` (little-endian):
//!
//! | Offset | Bytes | Value |
//! |---|---|---|
//! | 0 | 4 | magic `YQU2` |
//! | 4 | 4 | item count `n` |
//! | 8 | 4 | queue identity ([`queue_id`]: CRC-32 of serial and locators) |
//! | 12 | 4 | volume serial |
//! | 16 | 8·n | songs: parent directory first cluster, entry index and name ([`Item`]) |
//! | 16 + 8·n | 4 | CRC-32 of everything before |
//!
//! Until the end of 2026 the magic was `YQU1`, and nothing was said about the
//! names. Such a file is still read.
//!
//! [`ResumeRecord`]: crate::ResumeRecord

use core::ops::Range;

use hand_fs::Locator;
use hand_index::crc32_update;

use crate::queue::Item;
use crate::store::{AUTO_MARKS_LEN, AutoMarks, BOOKMARKS_LEN, Bookmark, Bookmarks, Key, PlayerStore, RECORD_LEN};

/// Size of `player.bin`.
pub const IMAGE_LEN: usize = 2 * RECORD_LEN + BOOKMARKS_LEN + AUTO_MARKS_LEN;
const BM_AT: usize = 2 * RECORD_LEN;
const AM_AT: usize = BM_AT + BOOKMARKS_LEN;

/// Where `key` lives in the image.
#[must_use]
pub fn key_range(key: Key) -> Range<usize> {
    match key {
        Key::ResumeA => 0..RECORD_LEN,
        Key::ResumeB => RECORD_LEN..2 * RECORD_LEN,
        Key::Bookmarks => BM_AT..AM_AT,
        Key::AutoMarks => AM_AT..IMAGE_LEN,
    }
}

fn bit(key: Key) -> u8 {
    match key {
        Key::ResumeA => 1,
        Key::ResumeB => 2,
        Key::Bookmarks => 4,
        Key::AutoMarks => 8,
    }
}

/// The player store in RAM: the two resume slots of `player.bin` and which
/// values changed since the last [`StoreImage::clear_dirty`]. The bookmarks
/// are not kept a second time (the player holds them): [`StoreImage::load`]
/// hands the file's bookmarks to `Player::new`, [`StoreImage::image`]
/// encodes the player's when the file is written.
pub struct StoreImage {
    resume: [u8; 2 * RECORD_LEN],
    dirty: u8,
}

impl StoreImage {
    #[must_use]
    pub const fn new() -> Self {
        Self { resume: [0; 2 * RECORD_LEN], dirty: 0 }
    }

    /// Take the resume slots from `file` (the bytes of `player.bin`; a
    /// shorter file leaves the rest empty, so the values there do not
    /// decode). Returns the store to create the player with: it also reads
    /// the file's bookmarks.
    pub fn load<'a>(&'a mut self, file: &'a [u8]) -> Loading<'a> {
        let n = file.len().min(2 * RECORD_LEN);
        self.resume = [0; 2 * RECORD_LEN];
        self.resume[..n].copy_from_slice(&file[..n]);
        self.dirty = 0;
        Loading { image: self, file }
    }

    /// The whole file: the resume slots, `bookmarks` and the automatic
    /// bookmarks `marks` (the player's).
    pub fn image(&self, bookmarks: &[Bookmark], marks: &AutoMarks, out: &mut [u8; IMAGE_LEN]) {
        if let Some((head, am)) = out.split_last_chunk_mut::<AUTO_MARKS_LEN>() {
            am.copy_from_slice(&marks.encode());
            if let Some((head, bm)) = head.split_last_chunk_mut::<BOOKMARKS_LEN>() {
                head.copy_from_slice(&self.resume);
                Bookmarks::encode_into(bookmarks, bm);
            }
        }
    }

    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.dirty != 0
    }

    /// The smallest span of the file covering every changed value.
    #[must_use]
    pub fn dirty_range(&self) -> Option<Range<usize>> {
        let mut r: Option<Range<usize>> = None;
        for key in [Key::ResumeA, Key::ResumeB, Key::Bookmarks, Key::AutoMarks] {
            if self.dirty & bit(key) != 0 {
                let k = key_range(key);
                r = Some(match r {
                    Some(p) => p.start.min(k.start)..p.end.max(k.end),
                    None => k,
                });
            }
        }
        r
    }

    pub fn clear_dirty(&mut self) {
        self.dirty = 0;
    }

    /// Invalidate both resume slots ("stop and clear the resume point").
    pub fn forget_resume(&mut self) {
        self.resume = [0; 2 * RECORD_LEN];
        self.dirty |= bit(Key::ResumeA) | bit(Key::ResumeB);
    }
}

impl Default for StoreImage {
    fn default() -> Self {
        Self::new()
    }
}

impl PlayerStore for StoreImage {
    fn write(&mut self, key: Key, data: &[u8]) {
        if matches!(key, Key::ResumeA | Key::ResumeB) {
            let r = key_range(key);
            let n = data.len().min(r.len());
            self.resume[r.start..r.start + n].copy_from_slice(&data[..n]);
        }
        self.dirty |= bit(key);
    }

    fn read(&mut self, key: Key, buf: &mut [u8]) -> usize {
        let r = key_range(key);
        if !matches!(key, Key::ResumeA | Key::ResumeB) || buf.len() != r.len() {
            return 0;
        }
        buf.copy_from_slice(&self.resume[r]);
        buf.len()
    }
}

/// The store while the player is created (see [`StoreImage::load`]).
pub struct Loading<'a> {
    image: &'a mut StoreImage,
    file: &'a [u8],
}

impl PlayerStore for Loading<'_> {
    fn write(&mut self, key: Key, data: &[u8]) {
        self.image.write(key, data);
    }

    fn read(&mut self, key: Key, buf: &mut [u8]) -> usize {
        if matches!(key, Key::ResumeA | Key::ResumeB) {
            return self.image.read(key, buf);
        }
        match self.file.get(key_range(key)) {
            Some(b) if b.len() == buf.len() => {
                buf.copy_from_slice(b);
                buf.len()
            }
            _ => 0,
        }
    }
}

// ------------------------------------------------------------ queue file

pub const QUEUE_MAGIC: [u8; 4] = *b"YQU2";
/// Without names.
const QUEUE_MAGIC_1: [u8; 4] = *b"YQU1";
/// Header bytes before the songs.
pub const QUEUE_HEAD: usize = 16;

/// Bytes of a queue file with `n` items.
#[must_use]
pub const fn queue_file_len(n: usize) -> usize {
    QUEUE_HEAD + 8 * n + 4
}

/// What a queue file says about its queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueHeader {
    pub len: u32,
    pub id: u32,
    pub serial: u32,
}

fn pair(a: u32, b: u32) -> [u8; 8] {
    (u64::from(a) | u64::from(b) << 32).to_le_bytes()
}

fn item_bytes(i: Item) -> [u8; 8] {
    pair(i.dir, i.place)
}

/// What counts for the queue's identity: the place without the name, as it
/// was before there were names.
fn loc_bytes(i: Item) -> [u8; 8] {
    let l = i.locator();
    pair(l.dir, l.index)
}

fn item_of(named: bool, dir: u32, place: u32) -> Item {
    if named { Item { dir, place } } else { Item::unnamed(Locator { dir, index: place }) }
}

/// The queue's identity (what the resume record compares): CRC-32 of the
/// volume serial and the locators, never 0.
#[must_use]
pub fn queue_id(serial: u32, locs: &[Item]) -> u32 {
    let mut c = crc32_update(0, &serial.to_le_bytes());
    for &l in locs {
        c = crc32_update(c, &loc_bytes(l));
    }
    c.max(1)
}

/// Write the queue file for `locs` into `out`; returns its length, or
/// `None` if `out` is too small.
#[must_use]
pub fn encode_queue(serial: u32, locs: &[Item], out: &mut [u8]) -> Option<usize> {
    let len = queue_file_len(locs.len());
    let out = out.get_mut(..len)?;
    let n = u32::try_from(locs.len()).ok()?;
    out[..4].copy_from_slice(&QUEUE_MAGIC);
    out[4..8].copy_from_slice(&n.to_le_bytes());
    out[8..12].copy_from_slice(&queue_id(serial, locs).to_le_bytes());
    out[12..16].copy_from_slice(&serial.to_le_bytes());
    for (i, &l) in locs.iter().enumerate() {
        let o = QUEUE_HEAD + 8 * i;
        out[o..o + 8].copy_from_slice(&item_bytes(l));
    }
    let crc = crc32_update(0, &out[..len - 4]);
    out[len - 4..].copy_from_slice(&crc.to_le_bytes());
    Some(len)
}

/// Read a queue file back into `out`. `None` if it is damaged, or holds
/// more items than `out` (the firmware's queue length).
#[must_use]
pub fn decode_queue(b: &[u8], out: &mut [Item]) -> Option<QueueHeader> {
    let w = |o: usize| -> Option<u32> { Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?)) };
    let named = b.get(..4)? == QUEUE_MAGIC;
    if !named && b[..4] != QUEUE_MAGIC_1 {
        return None;
    }
    let n = usize::try_from(w(4)?).ok()?;
    if n > out.len() {
        return None;
    }
    let len = queue_file_len(n);
    if b.len() < len || crc32_update(0, &b[..len - 4]) != w(len - 4)? {
        return None;
    }
    for (i, slot) in out[..n].iter_mut().enumerate() {
        let o = QUEUE_HEAD + 8 * i;
        *slot = item_of(named, w(o)?, w(o + 4)?);
    }
    let h = QueueHeader { len: w(4)?, id: w(8)?, serial: w(12)? };
    // The stored identity must be the one these locators give.
    (h.id == queue_id(h.serial, &out[..n])).then_some(h)
}

/// A queue file written in pieces, for a queue that is too long to be
/// encoded at once.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QueueWriter {
    /// Items written so far, with one more for the head and one for the end.
    at: usize,
    crc: u32,
}

impl QueueWriter {
    /// The next bytes of the file, as many as `out` takes (at least 16);
    /// their number, 0 after the last. `locs` and `id` ([`queue_id`]) must be
    /// the same each time.
    pub fn piece(&mut self, serial: u32, id: u32, locs: &[Item], out: &mut [u8]) -> usize {
        let mut n = 0;
        while let Some(free) = out.get_mut(n..).filter(|_| self.at < locs.len() + 2) {
            let mut b = [0; QUEUE_HEAD];
            let len = match self.at.checked_sub(1).map(|i| locs.get(i)) {
                None => {
                    b[..4].copy_from_slice(&QUEUE_MAGIC);
                    b[4..8].copy_from_slice(&(locs.len() as u32).to_le_bytes());
                    b[8..12].copy_from_slice(&id.to_le_bytes());
                    b[12..].copy_from_slice(&serial.to_le_bytes());
                    QUEUE_HEAD
                }
                Some(Some(l)) => {
                    b[..8].copy_from_slice(&item_bytes(*l));
                    8
                }
                Some(None) => {
                    b[..4].copy_from_slice(&self.crc.to_le_bytes());
                    4
                }
            };
            let Some(to) = free.get_mut(..len) else { break };
            to.copy_from_slice(&b[..len]);
            self.crc = crc32_update(self.crc, &b[..len]);
            (self.at, n) = (self.at + 1, n + len);
        }
        n
    }
}

/// A queue file is damaged, or longer than there is room for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadQueue;

/// A queue file read in pieces.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QueueReader {
    head: Option<QueueHeader>,
    items: usize,
    named: bool,
    crc: u32,
    id: u32,
}

impl QueueReader {
    /// The next bytes of the file into `out`; every piece but the last is a
    /// multiple of 16 bytes. `Ok(Some(_))` when the queue is complete and
    /// sound, `Err` if it is damaged or longer than `out`.
    pub fn piece(&mut self, mut b: &[u8], out: &mut [Item]) -> Result<Option<QueueHeader>, BadQueue> {
        let w = |b: &[u8], o: usize| Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?));
        let head = match self.head {
            Some(h) => h,
            None => {
                let (h, rest) = b.split_first_chunk::<QUEUE_HEAD>().ok_or(BadQueue)?;
                let (Some(len), Some(id), Some(serial)) = (w(h, 4), w(h, 8), w(h, 12)) else { return Err(BadQueue) };
                self.named = h[..4] == QUEUE_MAGIC;
                if !self.named && h[..4] != QUEUE_MAGIC_1 || len as usize > out.len() {
                    return Err(BadQueue);
                }
                self.crc = crc32_update(0, h);
                self.id = crc32_update(0, &h[12..]);
                b = rest;
                *self.head.insert(QueueHeader { len, id, serial })
            }
        };
        while self.items < head.len as usize {
            let Some((item, rest)) = b.split_first_chunk::<8>() else {
                return if b.is_empty() { Ok(None) } else { Err(BadQueue) };
            };
            let (Some(dir), Some(index), Some(to)) = (w(item, 0), w(item, 4), out.get_mut(self.items)) else {
                return Err(BadQueue);
            };
            *to = item_of(self.named, dir, index);
            (self.crc, self.id) = (crc32_update(self.crc, item), crc32_update(self.id, &loc_bytes(*to)));
            (self.items, b) = (self.items + 1, rest);
        }
        match w(b, 0) {
            None if b.is_empty() => Ok(None),
            Some(crc) if crc == self.crc && head.id == self.id.max(1) => Ok(Some(head)),
            _ => Err(BadQueue),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;
    use std::vec::Vec;

    /// The same queue as it was written before there were names.
    fn unnamed(file: &[u8]) -> Vec<u8> {
        let mut old = b"YQU1".to_vec();
        old.extend_from_slice(&file[4..QUEUE_HEAD]);
        for i in file[QUEUE_HEAD..file.len() - 4].as_chunks::<8>().0 {
            let w = |o: usize| u32::from_le_bytes(i[o..o + 4].try_into().unwrap());
            old.extend_from_slice(&loc_bytes(Item { dir: w(0), place: w(4) }));
        }
        let crc = crc32_update(0, &old);
        old.extend_from_slice(&crc.to_le_bytes());
        old
    }

    /// In pieces, the same file and the same queue as at once.
    #[test]
    fn a_queue_file_in_pieces() {
        for n in [0usize, 1, 7, 100, 700] {
            let song = |i: u32| Item::new(Locator { dir: i / 9, index: i * 77 }, i * 31);
            let locs: Vec<Item> = (0..n as u32).map(song).collect();
            let mut want = vec![0; queue_file_len(n)];
            assert_eq!(encode_queue(5, &locs, &mut want), Some(want.len()));
            for size in [16, 48, 4096] {
                let (mut w, mut file) = (QueueWriter::default(), Vec::new());
                let mut b = vec![0; size];
                loop {
                    let k = w.piece(5, queue_id(5, &locs), &locs, &mut b);
                    if k == 0 {
                        break;
                    }
                    file.extend_from_slice(&b[..k]);
                }
                assert!(file == want);
                let load = |file: &[u8]| {
                    let (mut r, mut out) = (QueueReader::default(), vec![Item::EMPTY; 700]);
                    for part in file.chunks(size) {
                        if let Some(h) = r.piece(part, &mut out)? {
                            return Ok(Some((h, out[..h.len as usize].to_vec())));
                        }
                    }
                    Ok(None)
                };
                let (h, got) = load(&file).unwrap().unwrap();
                assert!(got == locs && h.serial == 5 && h.id == queue_id(5, &locs));
                // One without names, from before.
                let plain: Vec<Item> = locs.iter().map(|l| Item::unnamed(l.locator())).collect();
                let (h, got) = load(&unnamed(&file)).unwrap().unwrap();
                assert!(got == plain && h.id == queue_id(5, &locs));
                assert!(matches!(load(&file[..file.len() - 1]), Err(BadQueue) | Ok(None)));
                for at in (0..file.len()).step_by(1 + n / 20) {
                    let mut bad = file.clone();
                    bad[at] ^= 0x10;
                    assert!(matches!(load(&bad), Err(BadQueue) | Ok(None)), "{n} {at}");
                }
            }
        }
    }
    use crate::store::{ResumeRecord, TrackRef, load_resume};
    use crate::{Actions, Command, Config, Event, Player};

    #[test]
    fn store_image_round_trips_through_bytes() {
        let mut img = StoreImage::new();
        assert!(load_resume(&mut img).is_none());
        let mut p = Player::new(Config::default(), &mut img.load(&[]));
        let mut out = Actions::default();
        p.handle(Event::Command(Command::PlayQueue { id: 5, len: 3, start: 1 }), &mut img, &mut out);
        let t = TrackRef { serial: 1, dir: 2, index: 3, name_hash: 4 };
        p.handle(Event::Opened { track: t, rate: 44_100, frames: Some(1_000_000) }, &mut img, &mut out);
        p.handle(Event::Position { frame: 441_000 }, &mut img, &mut out);
        p.handle(Event::Command(Command::AddBookmark), &mut img, &mut out);
        p.handle(Event::Command(Command::Pause), &mut img, &mut out);
        assert!(img.is_dirty());
        assert_eq!(img.dirty_range(), Some(0..key_range(Key::Bookmarks).end));
        // The file as written, read back after a reboot.
        let mut file = [0u8; IMAGE_LEN];
        img.image(p.bookmarks(), p.auto_marks(), &mut file);
        let mut back = StoreImage::new();
        let p2 = Player::new(Config::default(), &mut back.load(&file));
        assert!(!back.is_dirty());
        let r = p2.saved().unwrap();
        assert_eq!((r.track, r.frame, r.queue_id, r.queue_len, r.pos, r.playing), (Some(t), 441_000, 5, 3, 1, false));
        assert_eq!(p2.bookmarks(), &[Bookmark { track: t, frame: 441_000, rate: 44_100 }]);
        // The image again, from the restarted player: the same bytes.
        let mut again = [0u8; IMAGE_LEN];
        back.image(p2.bookmarks(), p2.auto_marks(), &mut again);
        assert_eq!(again, file);
        // A shorter file, without the automatic bookmarks: everything else
        // loads.
        let mut old = StoreImage::new();
        let p3 = Player::new(Config::default(), &mut old.load(&file[..key_range(Key::Bookmarks).end]));
        assert_eq!(p3.saved(), p2.saved());
        assert_eq!(p3.bookmarks(), p2.bookmarks());
        assert!(p3.auto_marks().as_slice().is_empty());
    }

    /// Automatic bookmarks are written with the file and come
    /// back after a reboot.
    #[test]
    fn auto_marks_round_trip_through_the_file() {
        let mut img = StoreImage::new();
        let mut p = Player::new(Config::default(), &mut img.load(&[]));
        let mut out = Actions::default();
        let t = TrackRef { serial: 1, dir: 2, index: 3, name_hash: 4 };
        let long = 44_100 * 60 * 30;
        p.handle(Event::Command(Command::PlayQueue { id: 5, len: 3, start: 1 }), &mut img, &mut out);
        p.handle(Event::Opened { track: t, rate: 44_100, frames: Some(long) }, &mut img, &mut out);
        img.clear_dirty();
        p.handle(Event::Position { frame: 441_000 }, &mut img, &mut out);
        p.handle(Event::Command(Command::Pause), &mut img, &mut out);
        assert_eq!(p.auto_marks().get(t), Some(441_000));
        let d = img.dirty_range().unwrap();
        assert!(d.end == IMAGE_LEN && d.contains(&key_range(Key::AutoMarks).start));
        let mut file = [0u8; IMAGE_LEN];
        img.image(p.bookmarks(), p.auto_marks(), &mut file);
        let mut back = StoreImage::new();
        let p2 = Player::new(Config::default(), &mut back.load(&file));
        assert_eq!(p2.auto_marks(), p.auto_marks());
    }

    #[test]
    fn only_the_written_slot_is_dirty_and_a_torn_slot_keeps_the_other() {
        let mut img = StoreImage::new();
        let r = ResumeRecord { frame: 10, queue_len: 2, ..ResumeRecord::default() };
        img.write(Key::ResumeB, &r.encode(2));
        assert_eq!(img.dirty_range(), Some(key_range(Key::ResumeB)));
        img.clear_dirty();
        img.write(Key::Bookmarks, &Bookmarks::default().encode());
        assert_eq!(img.dirty_range(), Some(key_range(Key::Bookmarks)));
        // Slot A torn mid-write: half a newer record.
        let newer = ResumeRecord { frame: 99, ..r }.encode(3);
        let mut file = [0u8; IMAGE_LEN];
        img.image(&[], &AutoMarks::default(), &mut file);
        file[..RECORD_LEN / 2].copy_from_slice(&newer[..RECORD_LEN / 2]);
        let mut back = StoreImage::new();
        let _ = back.load(&file);
        assert_eq!(load_resume(&mut back), Some((r, 2)));
        // Forgetting clears both slots.
        back.forget_resume();
        assert_eq!(load_resume(&mut back), None);
        assert_eq!(back.dirty_range(), Some(0..2 * RECORD_LEN));
        // A short (new) file loads as empty, bookmarks included.
        let p = Player::new(Config::default(), &mut back.load(&file[..10]));
        assert_eq!(load_resume(&mut back), None);
        assert!(p.bookmarks().is_empty());
    }

    #[test]
    fn queue_file_round_trip_and_damage() {
        let song = |i: u32| Item::new(Locator { dir: 100 + i, index: 3 * i }, 7 * i);
        let locs: [Item; 5] = core::array::from_fn(|i| song(i as u32));
        let mut buf = [0u8; 128];
        let n = encode_queue(0xCAFE, &locs, &mut buf).unwrap();
        assert_eq!(n, queue_file_len(5));
        let mut out = [Item::EMPTY; 8];
        let h = decode_queue(&buf[..n], &mut out).unwrap();
        assert_eq!(h, QueueHeader { len: 5, id: queue_id(0xCAFE, &locs), serial: 0xCAFE });
        assert_eq!(&out[..5], &locs);
        assert_ne!(queue_id(0xCAFE, &locs), queue_id(0xCAFF, &locs));
        assert_ne!(queue_id(0xCAFE, &locs), queue_id(0xCAFE, &locs[..4]));
        for i in 0..n {
            let mut d = buf;
            d[i] ^= 0x40;
            assert_eq!(decode_queue(&d[..n], &mut out), None, "byte {i}");
        }
        // Truncated, too long for the RAM queue, buffer too small.
        assert_eq!(decode_queue(&buf[..n - 1], &mut out), None);
        assert_eq!(decode_queue(&buf[..n], &mut out[..4]), None);
        assert_eq!(encode_queue(1, &locs, &mut buf[..n - 1]), None);
        assert_eq!(decode_queue(&unnamed(&buf[..n]), &mut out), Some(h));
        assert_eq!(out[..5], locs.map(|l| Item::unnamed(l.locator())));
        // An empty queue is valid.
        let n0 = encode_queue(7, &[], &mut buf).unwrap();
        assert_eq!(decode_queue(&buf[..n0], &mut out).map(|h| h.len), Some(0));
    }
}

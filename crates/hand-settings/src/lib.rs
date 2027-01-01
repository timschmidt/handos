//! Settings store: small values under 16-bit keys, safe against power cuts, wear-levelled.
//!
//! A log of records over `N` NOR sectors (4 KiB each, erased = `0xFF`,
//! programming only clears bits). One sector is *active*; records are
//! appended to it. When it is full the live records are copied into the
//! next sector, which becomes active; the old one keeps its contents until
//! its turn comes to be erased.
//!
//! Layout (all little-endian, 4-byte aligned):
//!
//! ```text
//! sector: [ sequence, three times, each with another mask | ready u32 ] records…
//!   ready: 0xFFFF_FFFF until all live records are copied, then 0
//! record: [ key u16 | len u16 | crc32 u32 | commit u32 ] data (padded to 4)
//!   crc32: over key, len and data
//!   commit: 0xFFFF_FFFF = not complete (ignored), 0 = complete
//!   len 0xFFFF = deletion marker (no data)
//! ```
//!
//! A record counts only once its commit word was programmed, which is the
//! last write; a power cut at any step leaves either the old or the new
//! value of that key and never disturbs others. The newest valid record
//! for a key wins; the active sector is the ready one with the highest
//! sequence.
//!
//! # Damage
//!
//! Every value is checked when it is read, not only when mounting. If the
//! newest record of a key is damaged, the key has the value before it: from
//! the active sector or, with at least three sectors, from the one that was
//! active before. The records around the damage are found again, and the
//! next write moves everything that is good to a fresh sector. No single
//! damaged byte, in a record or in a sector's header, takes away more than
//! the last change of one key.
//!
//! Only the active sector holds live records, so a store holds at most
//! what one sector does: 4,080 bytes of records. A two-byte setting is a
//! 16-byte record, so 255 of them fill a sector with no room to compact.
//! The RAM index ([`MAX_KEYS`] keys, 4 bytes each) is sized so that it is
//! full before the sector is, with ordinary small settings.
//!
//! A store written with a bigger index mounts with a smaller one as long
//! as it holds no more keys than that; beyond it the smaller index does not
//! see the keys that came last, and its next compaction drops them.
//!
//! An operation that fails or is dropped half-way leaves the old value in
//! place, and the store stays usable without a new mount.
//!
//! Words are programmed twice (first erased, then the commit), so the
//! region must not lie under the chip's flash encryption.

#![warn(missing_docs)]
#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

/// Erase unit of the NOR region, bytes.
pub const SECTOR: u32 = 4096;
/// The masks of the three copies of a sector's sequence number; two that agree also show that the sector is ours.
const MASKS: [u32; 3] = [0x5445_5348, 0x9E37_79B9, 0x3C6E_F372];
const HDR: u32 = 16;
const REC_HDR: u32 = 12;
const DELETED: u16 = 0xFFFF;
/// Largest value.
pub const MAX_VALUE: usize = 1024;
/// Keys tracked in the RAM index (the default of [`Store`]'s `K`).
pub const MAX_KEYS: usize = 192;
// An index slot keeps a record offset in 14 bits.
const _: () = assert!(SECTOR <= 0x4000);

/// The NOR region the store lives in. Addresses are offsets from its
/// start; `erase` takes a sector-aligned offset.
#[allow(async_fn_in_trait)]
pub trait Nor {
    /// The driver's error.
    type Error;
    /// Read `buf.len()` bytes at `off`.
    async fn read(&mut self, off: u32, buf: &mut [u8]) -> Result<(), Self::Error>;
    /// Program bytes (only clears bits); `off` and `data.len()` multiples of 4.
    async fn program(&mut self, off: u32, data: &[u8]) -> Result<(), Self::Error>;
    /// Erase the sector at `sector_off`.
    async fn erase(&mut self, sector_off: u32) -> Result<(), Self::Error>;
}

/// Why a store operation failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error<E> {
    /// The NOR driver failed.
    Nor(E),
    /// The value is longer than [`MAX_VALUE`] (or the key is reserved).
    TooLarge,
    /// No room left, even after compaction.
    Full,
    /// The caller's buffer is shorter than the value.
    BufferTooSmall,
    /// More distinct keys than the index holds ([`MAX_KEYS`] by default).
    TooManyKeys,
}

impl<E> From<E> for Error<E> {
    fn from(e: E) -> Self {
        Error::Nor(e)
    }
}

/// One key of the index. The length is read back from the record header
/// when needed.
#[derive(Clone, Copy, Debug, Default)]
struct Slot {
    key: u16,
    /// Offset of the newest record's header inside the active sector, with
    /// [`Slot::DELETED`] set for a deletion marker and [`Slot::BEFORE`] for
    /// a record in the sector that was active before.
    at: u16,
}

impl Slot {
    const DELETED: u16 = 0x8000;
    const BEFORE: u16 = 0x4000;
    fn new(key: u16, off: u32, deleted: bool) -> Self {
        Slot { key, at: off as u16 | if deleted { Self::DELETED } else { 0 } }
    }
    fn off(self) -> u32 {
        u32::from(self.at & !(Self::DELETED | Self::BEFORE))
    }
    fn before(self) -> bool {
        self.at & Self::BEFORE != 0
    }
    fn deleted(self) -> bool {
        self.at & Self::DELETED != 0
    }
}

/// A wear-levelled key-value store over `N` NOR sectors with an index of
/// `K` keys (4 bytes of RAM each).
pub struct Store<F: Nor, const N: usize, const K: usize = MAX_KEYS> {
    nor: F,
    active: usize,
    /// The sector that was active before, if it is still whole.
    before: Option<usize>,
    seq: u32,
    /// Next free offset inside the active sector.
    head: u32,
    index: [Slot; K],
    n_keys: usize,
    /// The index is not that of the active sector: a scan did not finish.
    stale: bool,
    /// Statistics.
    pub erases: u32,
}

/// CRC-32 (IEEE) register update; it starts as all ones and is inverted at the end.
fn crc32_update(mut c: u32, data: &[u8]) -> u32 {
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg());
        }
    }
    c
}

/// The checksum of a record, over its key, length and data, before the data.
fn crc_start(key: u16, len: u16) -> u32 {
    let ([a, b], [c, d]) = (key.to_le_bytes(), len.to_le_bytes());
    crc32_update(0xFFFF_FFFF, &[a, b, c, d])
}

/// Whether a word that goes from all ones to zero in one write has done so. One damaged byte does not change the
/// answer, and a write cut short in its first half reads as not done.
fn done(b: &[u8]) -> bool {
    b.iter().filter(|&&b| b == 0).count() >= 3
}

/// The header of a record.
#[derive(Clone, Copy)]
struct Head {
    key: u16,
    len: u16,
    crc: u32,
    committed: bool,
}

impl Head {
    fn parse(b: &[u8; REC_HDR as usize]) -> Head {
        let len = u16::from_le_bytes([b[2], b[3]]);
        Head { key: u16::from_le_bytes([b[0], b[1]]), len, crc: word(b, 4), committed: done(&b[8..]) }
    }
    /// Bytes of data; `None` if no record can be that long.
    fn data(self) -> Option<u32> {
        match self.len {
            DELETED => Some(0),
            n if usize::from(n) <= MAX_VALUE => Some(u32::from(n)),
            _ => None,
        }
    }
}

/// NOR is read and copied in pieces of this size, which keeps value-sized
/// buffers out of the futures.
const PIECE: usize = 64;

fn word(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn pad4(n: u32) -> u32 {
    n.div_ceil(4) * 4
}

impl<F: Nor, const N: usize, const K: usize> Store<F, N, K> {
    /// Mount: find the active sector (or format an empty region) and build
    /// the index.
    pub async fn mount(mut nor: F) -> Result<Self, Error<F::Error>> {
        const { assert!(N >= 2) };
        let mut best: Option<(usize, u32)> = None;
        let mut second: Option<(usize, u32)> = None;
        for s in 0..N {
            let mut h = [0u8; HDR as usize];
            nor.read(s as u32 * SECTOR, &mut h).await?;
            let [a, b, c] = [0, 1, 2].map(|k| word(&h, 4 * k) ^ MASKS[k]);
            let seq = if a == b || a == c { a } else { b };
            if (a == b || a == c || b == c) && done(&h[12..]) {
                if best.is_none_or(|(_, b)| seq > b) {
                    second = best;
                    best = Some((s, seq));
                } else if second.is_none_or(|(_, b)| seq > b) {
                    second = Some((s, seq));
                }
            }
        }
        let (active, seq) = best.unwrap_or((0, 1));
        let before = second.filter(|&(_, s)| s.checked_add(1) == Some(seq)).map(|(s, _)| s);
        let mut st = Self {
            nor,
            active,
            before,
            seq,
            head: HDR,
            index: [Slot::default(); K],
            n_keys: 0,
            stale: false,
            erases: 0,
        };
        if best.is_some() {
            st.scan().await?;
        } else {
            st.start_sector(0, 1).await?;
            st.nor.program(HDR - 4, &[0; 4]).await?;
        }
        Ok(st)
    }

    /// Gives the flash back. Everything is written already.
    pub fn close(self) -> F {
        self.nor
    }

    /// [`mount`](Self::mount), tried up to `tries` times with a fresh
    /// driver from `make`: one read error at boot must not leave the device
    /// on default settings until the next restart. A read error never formats or writes anything. Returns the
    /// store and, if tries failed before it, how many and the last one's
    /// error (for the log: which NOR error it was).
    pub async fn mount_retrying(
        mut make: impl FnMut() -> F,
        tries: u8,
    ) -> Result<(Self, Option<(u8, Error<F::Error>)>), Error<F::Error>> {
        let mut failed = None;
        loop {
            match Self::mount(make()).await {
                Ok(s) => return Ok((s, failed)),
                Err(e) => {
                    let n = failed.map_or(1, |(n, _): (u8, _)| n.saturating_add(1));
                    if n >= tries.max(1) {
                        return Err(e);
                    }
                    failed = Some((n, e));
                }
            }
        }
    }

    /// Erase a sector and write its header, but for the word that makes it count.
    async fn start_sector(&mut self, s: usize, seq: u32) -> Result<(), Error<F::Error>> {
        let base = s as u32 * SECTOR;
        self.nor.erase(base).await?;
        self.erases += 1;
        let mut h = [0u8; HDR as usize - 4];
        for (d, m) in h.as_chunks_mut::<4>().0.iter_mut().zip(MASKS) {
            *d = (seq ^ m).to_le_bytes();
        }
        self.nor.program(base, &h).await?;
        Ok(())
    }

    /// Index the valid records.
    async fn scan(&mut self) -> Result<(), Error<F::Error>> {
        self.stale = true;
        self.n_keys = 0;
        let (head, damaged) = self.scan_sector(self.active, 0).await?;
        self.head = head;
        // The sector before holds what this one started with, and is erased by the next compaction if there are
        // only two.
        if damaged
            && N > 2
            && let Some(s) = self.before
        {
            self.scan_sector(s, Slot::BEFORE).await?;
        }
        self.stale = false;
        Ok(())
    }

    /// Walk a sector's records and index the valid ones, with `flag`. Returns where the next one can go, and
    /// whether a complete record is damaged.
    async fn scan_sector(&mut self, sector: usize, flag: u16) -> Result<(u32, bool), Error<F::Error>> {
        let base = sector as u32 * SECTOR;
        let mut off = HDR;
        let (mut damaged, mut dirty) = (false, false);
        // Looking for the next record after one whose length cannot be trusted.
        let mut lost = false;
        while off + REC_HDR <= SECTOR {
            let mut b = [0u8; REC_HDR as usize];
            self.nor.read(base + off, &mut b).await?;
            if b[..8] == [0xFF; 8] {
                let end = self.erased_to(base + off, base + SECTOR).await? - base;
                if end == SECTOR {
                    break;
                }
                // Something is programmed after the end of the log. Appending here could program over it.
                (dirty, lost, off) = (true, true, end);
                continue;
            }
            let h = Head::parse(&b);
            let total = h.data().map(|n| REC_HDR + pad4(n)).filter(|t| off + t <= SECTOR);
            if let Some(total) = total
                && h.committed
                && self.crc_at(base + off, h).await? == h.crc
            {
                self.put_index(h.key, Slot::new(h.key, off, h.len == DELETED).at | flag);
                lost = false;
                off += total;
                continue;
            }
            dirty = true;
            if !lost && h.committed {
                damaged = true;
            }
            // A record that was never completed has a good length.
            match total {
                Some(total) if !lost && !h.committed => off += total,
                _ => (lost, off) = (true, off + 4),
            }
        }
        // A sector that is not clean gets no more records: the next one goes to a fresh sector.
        Ok((if dirty { SECTOR } else { off }, damaged))
    }

    /// Finish a scan that a read error or a dropped future cut short.
    /// Without this its missing keys would read as absent, and the next
    /// compaction would drop them for good.
    async fn refresh(&mut self) -> Result<(), Error<F::Error>> {
        if self.stale { self.scan().await } else { Ok(()) }
    }

    /// The first word in `[from, to)` that is not erased, or `to`.
    async fn erased_to(&mut self, mut from: u32, to: u32) -> Result<u32, Error<F::Error>> {
        let mut buf = [0u8; PIECE];
        while from < to {
            let n = (to - from).min(PIECE as u32);
            let b = &mut buf[..n as usize];
            self.nor.read(from, b).await?;
            if let Some(k) = b.iter().position(|&x| x != 0xFF) {
                return Ok(from + k as u32 / 4 * 4);
            }
            from += n;
        }
        Ok(to)
    }

    /// The checksum of the record `h` at absolute `at`, read piece by piece.
    async fn crc_at(&mut self, at: u32, h: Head) -> Result<u32, Error<F::Error>> {
        let mut c = crc_start(h.key, h.len);
        let mut b = [0u8; PIECE];
        let mut done = 0;
        let len = h.data().unwrap_or(0);
        while done < len {
            let n = (len - done).min(PIECE as u32) as usize;
            self.nor.read(at + REC_HDR + done, &mut b[..n]).await?;
            c = crc32_update(c, &b[..n]);
            done += n as u32;
        }
        Ok(!c)
    }

    /// Index a record as `key`'s newest; one of the sector before only if
    /// the active one has none. A key beyond the index's `K` is not seen
    /// (only a store written with a bigger index has one: module
    /// documentation).
    fn put_index(&mut self, key: u16, at: u16) {
        let slot = Slot { key, at };
        if let Some(s) = self.index[..self.n_keys].iter_mut().find(|s| s.key == key) {
            if s.before() || !slot.before() {
                *s = slot;
            }
        } else if self.n_keys < K {
            self.index[self.n_keys] = slot;
            self.n_keys += 1;
        }
    }

    /// Absolute address of a slot's record.
    fn at(&self, s: Slot) -> u32 {
        let sector = if s.before() { self.before.unwrap_or(self.active) } else { self.active };
        sector as u32 * SECTOR + s.off()
    }

    /// The header of a slot's record, if it still is what was indexed.
    async fn head_of(&mut self, s: Slot) -> Result<Option<Head>, Error<F::Error>> {
        let mut b = [0u8; REC_HDR as usize];
        let at = self.at(s);
        self.nor.read(at, &mut b).await?;
        let h = Head::parse(&b);
        let fits = h.data().is_some_and(|n| s.off() + REC_HDR + pad4(n) <= SECTOR);
        Ok((h.key == s.key && h.len != DELETED && fits).then_some(h))
    }

    /// Read a value; returns its length, or `None` if absent. A value that
    /// no longer has its checksum is not returned, but the one before it.
    pub async fn get(&mut self, key: u16, buf: &mut [u8]) -> Result<Option<usize>, Error<F::Error>> {
        self.refresh().await?;
        for _ in 0..2 {
            let Some(s) = self.index[..self.n_keys].iter().find(|s| s.key == key).copied() else {
                return Ok(None);
            };
            if s.deleted() {
                return Ok(None);
            }
            if let Some(h) = self.head_of(s).await? {
                let at = self.at(s);
                let n = usize::from(h.len);
                if let Some(buf) = buf.get_mut(..n) {
                    self.nor.read(at + REC_HDR, buf).await?;
                    if !crc32_update(crc_start(h.key, h.len), buf) == h.crc {
                        return Ok(Some(n));
                    }
                } else if self.crc_at(at, h).await? == h.crc {
                    return Err(Error::BufferTooSmall);
                }
            }
            // Damaged since the last scan: only what is still valid stays in the index.
            self.scan().await?;
        }
        Ok(None)
    }

    /// The keys that hold a value.
    pub fn keys(&self) -> impl Iterator<Item = u16> + '_ {
        self.index[..self.n_keys].iter().filter(|s| !s.deleted()).map(|s| s.key)
    }

    /// Keys in the index, deletion markers included (each takes a slot
    /// until the next compaction).
    #[must_use]
    pub fn indexed(&self) -> usize {
        self.n_keys
    }

    /// Store `value` under `key`, replacing any older value.
    pub async fn set(&mut self, key: u16, value: &[u8]) -> Result<(), Error<F::Error>> {
        if value.len() > MAX_VALUE || key == 0xFFFF {
            return Err(Error::TooLarge);
        }
        self.refresh().await?;
        if self.index[..self.n_keys].iter().all(|s| s.key != key) && self.n_keys >= K {
            return Err(Error::TooManyKeys);
        }
        self.append(key, value.len() as u16, value).await
    }

    /// Delete the value under `key` (nothing happens if there is none).
    pub async fn remove(&mut self, key: u16) -> Result<(), Error<F::Error>> {
        self.refresh().await?;
        if self.index[..self.n_keys].iter().any(|s| s.key == key && !s.deleted()) {
            self.append(key, DELETED, &[]).await?;
        }
        Ok(())
    }

    async fn append(&mut self, key: u16, len: u16, value: &[u8]) -> Result<(), Error<F::Error>> {
        let need = REC_HDR + pad4(value.len() as u32);
        let from = self.active as u32 * SECTOR + self.head;
        // The room must still be empty: a bit that has flipped there would spoil the record.
        if self.head + need > SECTOR || self.erased_to(from, from + need).await? != from + need {
            self.compact(need).await?;
        }
        let base = self.active as u32 * SECTOR;
        let off = self.head;
        // Until the record is complete the rest of the sector counts as
        // used: a record cut short (flash error, dropped future) is never
        // programmed over, the next one goes to a fresh sector.
        self.head = SECTOR;
        self.write_record(base + off, key, len, value).await?;
        self.head = off + need;
        self.put_index(key, Slot::new(key, off, len == DELETED).at);
        Ok(())
    }

    async fn write_record(&mut self, at: u32, key: u16, len: u16, value: &[u8]) -> Result<(), Error<F::Error>> {
        let crc = !crc32_update(crc_start(key, len), value);
        self.write_header(at, key, len, crc).await?;
        let mut chunk = [0xFFu8; PIECE];
        for (i, part) in value.chunks(PIECE).enumerate() {
            let n = pad4(part.len() as u32) as usize;
            chunk[..n].fill(0xFF);
            chunk[..part.len()].copy_from_slice(part);
            self.nor.program(at + REC_HDR + (i * PIECE) as u32, &chunk[..n]).await?;
        }
        // Commit last.
        self.nor.program(at + 8, &0u32.to_le_bytes()).await?;
        Ok(())
    }

    /// The record's first 8 bytes: key, length, CRC (not yet committed).
    async fn write_header(&mut self, at: u32, key: u16, len: u16, crc: u32) -> Result<(), Error<F::Error>> {
        let mut h = [0u8; 8];
        h[0..2].copy_from_slice(&key.to_le_bytes());
        h[2..4].copy_from_slice(&len.to_le_bytes());
        h[4..8].copy_from_slice(&crc.to_le_bytes());
        self.nor.program(at, &h).await?;
        Ok(())
    }

    /// Copy a value record from absolute `from` to `to` piece by piece:
    /// the same bytes [`write_record`](Self::write_record) would write
    /// for its value, committed last.
    async fn copy_record(&mut self, from: u32, to: u32, key: u16, len: u16, crc: u32) -> Result<(), Error<F::Error>> {
        self.write_header(to, key, len, crc).await?;
        let mut chunk = [0xFFu8; PIECE];
        let mut done = 0;
        while done < u32::from(len) {
            let n = (u32::from(len) - done).min(PIECE as u32) as usize;
            let p = pad4(n as u32) as usize;
            chunk[..p].fill(0xFF);
            self.nor.read(from + REC_HDR + done, &mut chunk[..n]).await?;
            self.nor.program(to + REC_HDR + done, &chunk[..p]).await?;
            done += n as u32;
        }
        self.nor.program(to + 8, &0u32.to_le_bytes()).await?;
        Ok(())
    }

    /// Move live records into the next sector.
    ///
    /// The index is not touched until the new sector is active; it is then
    /// rebuilt by scanning that sector (which drops the deletion markers).
    /// A NOR error part-way leaves the index on the old sector, which is
    /// also the active one in NOR.
    async fn compact(&mut self, need: u32) -> Result<(), Error<F::Error>> {
        // Values damaged since the last scan give way to the ones before them.
        self.scan().await?;
        let (mut live, mut saved) = (0u32, 0u32);
        for i in 0..self.n_keys {
            let s = self.index[i];
            if !s.deleted()
                && let Some(n) = self.head_of(s).await?.and_then(Head::data)
            {
                *(if s.before() { &mut saved } else { &mut live }) += REC_HDR + pad4(n);
            }
        }
        if HDR + live + need > SECTOR {
            return Err(Error::Full);
        }
        // Old values that stand in for damaged ones may not fit with everything else.
        let all = HDR + live + saved + need <= SECTOR;
        // From here on nothing more goes to the old sector: if the last write below fails, the new one may count
        // all the same after a restart.
        self.head = SECTOR;
        let old = self.active;
        let next = (old + 1) % N;
        let seq = self.seq.wrapping_add(1);
        self.start_sector(next, seq).await?;
        let nbase = next as u32 * SECTOR;
        let mut off = HDR;
        for i in 0..self.n_keys {
            let s = self.index[i];
            if s.deleted() || (s.before() && !all) {
                continue;
            }
            let Some(h) = self.head_of(s).await? else { continue };
            let at = self.at(s);
            if self.crc_at(at, h).await? != h.crc {
                continue;
            }
            let total = REC_HDR + pad4(u32::from(h.len));
            if off + total > SECTOR {
                // The old sector read differently from the first pass:
                // stay on it.
                return Err(Error::Full);
            }
            self.copy_record(at, nbase + off, h.key, h.len, h.crc).await?;
            off += total;
        }
        self.nor.program(nbase + HDR - 4, &[0; 4]).await?;
        self.active = next;
        self.before = Some(old);
        self.seq = seq;
        self.scan().await
    }

    /// The driver, for what else the caller does with the same chip. Changing the store's own sectors is found out by
    /// the checksums, but is not a good idea.
    pub fn nor_mut(&mut self) -> &mut F {
        &mut self.nor
    }

    /// Give the storage back (tests).
    pub fn into_inner(self) -> F {
        self.nor
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embassy_futures::block_on;
    use std::collections::HashMap;
    use std::vec;
    use std::vec::Vec;

    /// Simulated NOR: bit-clear programming, 4 KiB erase, and an optional
    /// power cut after `budget` write operations (later writes are lost,
    /// the one that hits the budget is applied only halfway).
    #[derive(Clone)]
    struct SimNor {
        mem: Vec<u8>,
        budget: Option<u32>,
        ops: u32,
        /// Reads that fail before reads work (shared across clones).
        fail_reads: std::rc::Rc<core::cell::Cell<u32>>,
        /// Reads that work before those that fail.
        good_reads: std::rc::Rc<core::cell::Cell<u32>>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct Cut;

    impl SimNor {
        fn new(sectors: usize) -> Self {
            Self {
                mem: vec![0xFF; sectors * SECTOR as usize],
                budget: None,
                ops: 0,
                fail_reads: std::rc::Rc::new(core::cell::Cell::new(0)),
                good_reads: std::rc::Rc::new(core::cell::Cell::new(0)),
            }
        }
        fn tick(&mut self) -> Result<bool, Cut> {
            self.ops += 1;
            match self.budget {
                Some(b) if self.ops > b + 1 => Err(Cut),
                Some(b) if self.ops == b + 1 => Ok(true), // torn op
                _ => Ok(false),
            }
        }
    }

    impl Nor for SimNor {
        type Error = Cut;
        async fn read(&mut self, off: u32, buf: &mut [u8]) -> Result<(), Cut> {
            if self.good_reads.get() > 0 {
                self.good_reads.set(self.good_reads.get() - 1);
            } else if self.fail_reads.get() > 0 {
                self.fail_reads.set(self.fail_reads.get() - 1);
                return Err(Cut);
            }
            let o = off as usize;
            buf.copy_from_slice(&self.mem[o..o + buf.len()]);
            Ok(())
        }
        async fn program(&mut self, off: u32, data: &[u8]) -> Result<(), Cut> {
            assert!(off.is_multiple_of(4) && data.len().is_multiple_of(4), "unaligned program");
            let torn = self.tick()?;
            let n = if torn { data.len() / 2 } else { data.len() };
            for (i, &b) in data[..n].iter().enumerate() {
                self.mem[off as usize + i] &= b;
            }
            if torn { Err(Cut) } else { Ok(()) }
        }
        async fn erase(&mut self, s: u32) -> Result<(), Cut> {
            assert!(s.is_multiple_of(SECTOR));
            let torn = self.tick()?;
            let end = if torn { s + SECTOR / 3 } else { s + SECTOR };
            self.mem[s as usize..end as usize].fill(0xFF);
            if torn { Err(Cut) } else { Ok(()) }
        }
    }

    type S = Store<SimNor, 4>;

    fn get(s: &mut S, k: u16) -> Option<Vec<u8>> {
        let mut b = [0u8; MAX_VALUE];
        block_on(s.get(k, &mut b)).unwrap().map(|n| b[..n].to_vec())
    }

    /// Regression: one NOR read error at boot left the device on default
    /// settings; the mount is retried with a fresh driver
    /// and the stored values come back, and nothing is erased.
    #[test]
    fn regress_mount_survives_a_read_error() {
        let mut nor = SimNor::new(4);
        {
            let mut s = block_on(S::mount(nor.clone())).unwrap();
            block_on(s.set(0x0701, &[1, 0])).unwrap();
            nor = s.nor.clone();
        }
        let erases_before = nor.ops;
        nor.fail_reads.set(1);
        let (mut s, failed) = block_on(S::mount_retrying(|| nor.clone(), 3)).unwrap();
        assert_eq!(failed, Some((1, Error::Nor(Cut))));
        assert_eq!(get(&mut s, 0x0701), Some(vec![1, 0]));
        assert_eq!(s.nor.ops, erases_before, "a retried mount wrote to NOR");
        nor.fail_reads.set(5);
        assert!(block_on(S::mount_retrying(|| nor.clone(), 3)).is_err());
        nor.fail_reads.set(2);
        let (_, failed) = block_on(S::mount_retrying(|| nor.clone(), 3)).unwrap();
        assert_eq!(failed, Some((2, Error::Nor(Cut))), "two failed tries, the last one's error");
        nor.fail_reads.set(0);
        assert_eq!(block_on(S::mount_retrying(|| nor.clone(), 3)).unwrap().1, None);
    }

    /// Regression: a value
    /// whose bytes changed in NOR after the mount (bit rot) was copied by
    /// the next compaction with a fresh CRC, so the corruption became a
    /// valid record. Now the copy checks the CRC and leaves it out, as a
    /// mount would; the other keys are copied.
    #[test]
    fn regress_compaction_does_not_bless_a_rotted_value() {
        let mut s = block_on(S::mount(SimNor::new(4))).unwrap();
        block_on(s.set(1, &[0x55; 40])).unwrap();
        block_on(s.set(2, &[7, 7])).unwrap();
        // Key 1's data starts after the sector and record headers.
        let at = (s.active as u32 * SECTOR + HDR + REC_HDR) as usize + 5;
        s.nor.mem[at] &= 0xFE;
        let erases = s.erases;
        let mut i = 0u16;
        while s.erases == erases {
            block_on(s.set(2, &i.to_le_bytes())).unwrap();
            i += 1;
        }
        assert_eq!(get(&mut s, 1), None, "the rotted value was carried over");
        let mut s = block_on(S::mount(s.into_inner())).unwrap();
        assert_eq!(get(&mut s, 1), None);
        assert_eq!(get(&mut s, 2), Some((i - 1).to_le_bytes().to_vec()));
    }

    #[test]
    fn basic_set_get_remove_remount() {
        let mut s = block_on(S::mount(SimNor::new(4))).unwrap();
        block_on(s.set(1, b"hello")).unwrap();
        block_on(s.set(2, &[7; 100])).unwrap();
        block_on(s.set(1, b"world!")).unwrap();
        assert_eq!(get(&mut s, 1).as_deref(), Some(&b"world!"[..]));
        block_on(s.remove(2)).unwrap();
        assert_eq!(get(&mut s, 2), None);
        let nor = s.into_inner();
        let mut s = block_on(S::mount(nor)).unwrap();
        assert_eq!(get(&mut s, 1).as_deref(), Some(&b"world!"[..]));
        assert_eq!(get(&mut s, 2), None);
        assert_eq!(s.keys().collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn compaction_and_wear_levelling() {
        let mut s = block_on(S::mount(SimNor::new(4))).unwrap();
        for i in 0..2000u32 {
            let k = (i % 10) as u16;
            block_on(s.set(k, &i.to_le_bytes().repeat(8))).unwrap();
        }
        for k in 0..10u16 {
            let last = (1990 + u32::from(k)).to_le_bytes().repeat(8);
            assert_eq!(get(&mut s, k), Some(last));
        }
        // Erases spread over all four sectors.
        assert!(s.erases > 8);
        let nor = s.into_inner();
        let mut s = block_on(S::mount(nor)).unwrap();
        assert_eq!(get(&mut s, 3), Some(1993u32.to_le_bytes().repeat(8)));
    }

    #[test]
    fn full_is_an_error_not_corruption() {
        let mut s = block_on(Store::<SimNor, 2>::mount(SimNor::new(2))).unwrap();
        let mut ok = 0;
        for k in 0..100u16 {
            match block_on(s.set(k, &[k as u8; 200])) {
                Ok(()) => ok += 1,
                Err(Error::Full) => break,
                Err(e) => panic!("{e:?}"),
            }
        }
        assert!(ok >= 15);
        let mut b = [0u8; MAX_VALUE];
        assert_eq!(block_on(s.get(0, &mut b)).unwrap(), Some(200));
    }

    /// One failed write at every step, without a restart: the failed value
    /// is not stored, everything written before and after reads back, also
    /// after a remount.
    ///
    /// Regression: the next record was programmed over the half-written
    /// one, and `set` reported success for a value that was lost.
    #[test]
    fn regress_a_failed_write_does_not_spoil_the_next() {
        for cut in 0..400u32 {
            let mut s = block_on(S::mount(SimNor::new(4))).unwrap();
            let mut model: HashMap<u16, Vec<u8>> = HashMap::new();
            s.nor.budget = Some(s.nor.ops + cut);
            // One more write after the failed one, then look.
            let mut more = 2;
            for i in 0..200u32 {
                if s.nor.budget.is_none() {
                    more -= 1;
                    if more == 0 {
                        break;
                    }
                }
                let (k, v) = ((i % 7) as u16, vec![i as u8; (i % 90) as usize + 1]);
                match block_on(s.set(k, &v)) {
                    Ok(()) => drop(model.insert(k, v)),
                    Err(e) => {
                        assert_eq!(e, Error::Nor(Cut));
                        s.nor.budget = None;
                    }
                }
            }
            for k in 0..7 {
                assert_eq!(get(&mut s, k), model.get(&k).cloned(), "step {cut}, key {k}");
            }
            let mut s = block_on(S::mount(s.into_inner())).unwrap();
            for k in 0..7 {
                assert_eq!(get(&mut s, k), model.get(&k).cloned(), "step {cut}, key {k}, remounted");
            }
        }
    }

    /// Regression: a read error while the index was rebuilt after a
    /// compaction left it incomplete; the missing keys read as absent and
    /// the next compaction dropped them.
    #[test]
    fn regress_a_read_error_while_compacting_loses_no_key() {
        for good in 0..200u32 {
            let mut s = block_on(S::mount(SimNor::new(4))).unwrap();
            for k in 0..20u16 {
                block_on(s.set(k, &[k as u8; 60])).unwrap();
            }
            // Fill the sector to the brim, then let one read fail in the compaction.
            while s.head + 16 <= SECTOR {
                block_on(s.set(100, &[1, 2])).unwrap();
            }
            s.nor.good_reads.set(good);
            s.nor.fail_reads.set(1);
            let _ = block_on(s.set(100, &[3, 4]));
            s.nor.fail_reads.set(0);
            for k in 0..20u16 {
                assert_eq!(get(&mut s, k), Some(vec![k as u8; 60]), "read {good}, key {k}");
            }
        }
    }

    /// Power cut at every write step of a workload: after remount every key
    /// holds either its value before or after the interrupted operation.
    #[test]
    fn power_cut_at_every_step() {
        // Reference run: which operations does the workload do?
        let workload: Vec<(u16, Vec<u8>)> =
            (0..300u32).map(|i| ((i % 7) as u16, vec![(i % 251) as u8; (i % 90) as usize + 1])).collect();
        let mut clean = block_on(S::mount(SimNor::new(4))).unwrap();
        let base_ops = clean.nor.ops;
        for (k, v) in &workload {
            block_on(clean.set(*k, v)).unwrap();
        }
        let total = clean.nor.ops - base_ops;
        for cut in (0..total).step_by(3) {
            let mut nor = SimNor::new(4);
            let s = block_on(S::mount(nor.clone())).unwrap();
            nor = s.into_inner();
            nor.budget = Some(nor.ops + cut);
            let mut s = block_on(S::mount(nor)).unwrap();
            let mut model: HashMap<u16, Vec<u8>> = HashMap::new();
            let mut pending = None;
            for (k, v) in &workload {
                match block_on(s.set(*k, v)) {
                    Ok(()) => {
                        model.insert(*k, v.clone());
                    }
                    Err(Error::Nor(Cut)) => {
                        pending = Some((*k, v.clone()));
                        break;
                    }
                    Err(e) => panic!("{e:?}"),
                }
            }
            let mut nor = s.into_inner();
            nor.budget = None;
            let mut s = block_on(S::mount(nor)).unwrap();
            for k in 0..7u16 {
                let got = get(&mut s, k);
                let old = model.get(&k).cloned();
                let ok = match &pending {
                    Some((pk, pv)) if *pk == k => got == old || got.as_ref() == Some(pv),
                    _ => got == old,
                };
                assert!(ok, "cut {cut}: key {k} = {got:?}, expected {old:?} (pending {pending:?})");
            }
            // The store keeps working after the cut.
            block_on(s.set(9, b"after")).unwrap();
            assert_eq!(get(&mut s, 9).as_deref(), Some(&b"after"[..]));
        }
    }

    /// Bytes programmed after the end of the log (foreign data, bit rot)
    /// are not programmed over: the next value goes to a fresh sector and
    /// reads back intact, before and after a remount.
    ///
    /// Regression: the next
    /// record was programmed over them and read back corrupted.
    #[test]
    fn regress_settings_garbage_after_the_log_end() {
        let mut s = block_on(S::mount(SimNor::new(4))).unwrap();
        block_on(s.set(1, b"kept")).unwrap();
        let mut nor = s.into_inner();
        // After the first record (16 + 12 + 4 bytes): an erased header,
        // then stray bytes.
        nor.mem[100] = 0x75;
        let mut s = block_on(S::mount(nor)).unwrap();
        block_on(s.set(2, &[0x1E; 90])).unwrap();
        assert_eq!(get(&mut s, 2), Some(vec![0x1E; 90]));
        let mut s = block_on(S::mount(s.into_inner())).unwrap();
        assert_eq!(get(&mut s, 2), Some(vec![0x1E; 90]));
        assert_eq!(get(&mut s, 1).as_deref(), Some(&b"kept"[..]));
    }
}

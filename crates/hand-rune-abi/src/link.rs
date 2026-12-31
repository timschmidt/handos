//! The link: one block of shared memory with two rings.
//!
//! Each ring has one writer and one reader, so ordinary loads and stores in
//! the right order suffice. That matters: the chip's compare-and-swap does not
//! work in PSRAM. Each side only ever writes its own counters, and checks the
//! other's before use, so that a broken partner cannot lead it outside the
//! block.
//!
//! The block is an array of 32-bit words:
//!
//! | Word | Written by | Meaning |
//! |---|---|---|
//! | 0 | HandOS | [`MAGIC`] |
//! | 1 | HandOS | [`VERSION`](crate::VERSION) |
//! | 2, 3 | HandOS | words in the ring to Rune, and in the ring from Rune; powers of two |
//! | 4 | HandOS | written so far to the ring to Rune, in words |
//! | 5 | Rune | read so far from it |
//! | 6 | Rune | written so far to the ring from Rune |
//! | 7 | HandOS | read so far from it |
//! | 8 | HandOS | the run that is to stop at once |
//! | 9 | HandOS | how often the owner chose to go on waiting |
//! | 10 | Rune | counts up while a program runs: a sign of life |
//! | 11 to 15 | nobody | 0 |
//!
//! Then the two rings. A message is a word with its kind in the lower half, a
//! word with its length in bytes, and the bytes, filled up to a whole word.

use crate::bytes::Writer;
use core::sync::atomic::{AtomicU32, Ordering};

pub const MAGIC: u32 = u32::from_le_bytes(*b"HRun");
/// Words before the first ring.
pub const HEAD: usize = 16;

const TO_RUNE: usize = 4;
const FROM_RUNE: usize = 6;
const STOP: usize = 8;
const GO_ON: usize = 9;
const PULSE: usize = 10;

/// Words that a link with two rings of `ring` words needs.
#[must_use]
pub const fn words(ring: usize) -> usize {
    HEAD + 2 * ring
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkError {
    /// Not a link, or one of another version.
    Unknown,
    /// No room now. The other side has to read first.
    Full,
    /// Larger than the ring.
    TooLong,
    /// The other side's counters make no sense: it has to be started again.
    Broken,
}

/// Which side of the link this is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    Hand,
    Rune,
}

/// One end of the link.
#[derive(Clone, Copy, Debug)]
pub struct Link<'a> {
    words: &'a [AtomicU32],
    side: Side,
    /// Words in the ring to Rune and from Rune.
    sizes: [u32; 2],
}

impl<'a> Link<'a> {
    /// Prepares a block, for HandOS. Rune must not run yet. Uses the largest
    /// rings that fit.
    #[must_use]
    pub fn create(words: &'a [AtomicU32]) -> Option<Self> {
        let room = u32::try_from(words.len().checked_sub(HEAD)? / 2).ok()?;
        let ring = 1 << room.checked_ilog2()?;
        if ring < 64 {
            return None;
        }
        for w in &words[..HEAD] {
            w.store(0, Ordering::Relaxed);
        }
        words[2].store(ring, Ordering::Relaxed);
        words[3].store(ring, Ordering::Relaxed);
        words[1].store(crate::VERSION, Ordering::Relaxed);
        words[0].store(MAGIC, Ordering::Release);
        Some(Self { words, side: Side::Hand, sizes: [ring; 2] })
    }

    /// Joins a block that HandOS has prepared.
    ///
    /// # Errors
    ///
    /// [`LinkError::Unknown`] unless it is a link of a version that this side
    /// understands.
    pub fn join(words: &'a [AtomicU32]) -> Result<Self, LinkError> {
        let get = |i: usize| words.get(i).map_or(0, |w| w.load(Ordering::Acquire));
        let sizes = [get(2), get(3)];
        let need = HEAD as u64 + u64::from(sizes[0]) + u64::from(sizes[1]);
        let good = get(0) == MAGIC
            && crate::understands(get(1))
            && sizes.iter().all(|s| s.is_power_of_two() && *s >= 64)
            && need <= words.len() as u64;
        if good { Ok(Self { words, side: Side::Rune, sizes }) } else { Err(LinkError::Unknown) }
    }

    #[must_use]
    pub fn side(&self) -> Side {
        self.side
    }

    /// Its ring for writing or reading: the first word of the counters, the
    /// first word of the ring, and its size.
    fn ring(&self, writing: bool) -> (usize, usize, u32) {
        if writing == (self.side == Side::Hand) {
            (TO_RUNE, HEAD, self.sizes[0])
        } else {
            (FROM_RUNE, HEAD + self.sizes[0] as usize, self.sizes[1])
        }
    }

    /// Sends a message made of several pieces.
    ///
    /// # Errors
    ///
    /// Nothing is sent then.
    pub fn send(&self, kind: u16, pieces: &[&[u8]]) -> Result<(), LinkError> {
        let (count, start, size) = self.ring(true);
        let len: usize = pieces.iter().map(|p| p.len()).sum();
        let need = u32::try_from(len.div_ceil(4) + 2).map_err(|_| LinkError::TooLong)?;
        if need > size {
            return Err(LinkError::TooLong);
        }
        let mut at = self.words[count].load(Ordering::Relaxed);
        let used = at.wrapping_sub(self.words[count + 1].load(Ordering::Acquire));
        if used > size {
            return Err(LinkError::Broken);
        }
        if size - used < need {
            return Err(LinkError::Full);
        }
        let mut put = |w: u32| {
            self.words[start + (at & (size - 1)) as usize].store(w, Ordering::Relaxed);
            at = at.wrapping_add(1);
        };
        put(kind.into());
        put(len as u32);
        let mut word = [0; 4];
        let mut n = 0;
        for b in pieces.iter().copied().flatten() {
            word[n] = *b;
            n += 1;
            if n == 4 {
                put(u32::from_le_bytes(word));
                (word, n) = ([0; 4], 0);
            }
        }
        if n > 0 {
            put(u32::from_le_bytes(word));
        }
        self.words[count].store(at, Ordering::Release);
        Ok(())
    }

    /// Begins a message of at most `most` bytes that is written straight into
    /// the ring, so that no buffer is needed for it. The other side sees
    /// nothing of it before [`Message::send`], and nothing at all without.
    /// Meanwhile this link can send nothing else.
    pub fn compose(&mut self, most: usize) -> Message<'_> {
        let (count, start, size) = self.ring(true);
        let words = self.words;
        let begin = words[count].load(Ordering::Relaxed);
        let ring = &words[start..start + size as usize];
        let mut free = Free { ring, read: &words[count + 1], begin, room: 0, lost: false, top: 0, most };
        free.look();
        Message { written: &words[count], writer: Writer::in_ring(free) }
    }

    /// Takes the next message into `buf`: its kind and its length.
    ///
    /// # Errors
    ///
    /// [`LinkError::Broken`] if the counters or the length make no sense, and
    /// [`LinkError::TooLong`] for a message larger than `buf`, which is lost.
    pub fn receive(&self, buf: &mut [u8]) -> Result<Option<(u16, usize)>, LinkError> {
        let (count, start, size) = self.ring(false);
        let at = self.words[count + 1].load(Ordering::Relaxed);
        let ready = self.words[count].load(Ordering::Acquire).wrapping_sub(at);
        if ready == 0 {
            return Ok(None);
        }
        let get = |i: u32| self.words[start + (at.wrapping_add(i) & (size - 1)) as usize].load(Ordering::Relaxed);
        if ready < 2 || ready > size {
            return Err(LinkError::Broken);
        }
        let (kind, len) = (get(0) as u16, get(1) as usize);
        if len.div_ceil(4) as u64 + 2 > u64::from(ready) {
            return Err(LinkError::Broken);
        }
        let fits = buf.len() >= len;
        if fits {
            for (i, part) in buf[..len].chunks_mut(4).enumerate() {
                part.copy_from_slice(&get(2 + i as u32).to_le_bytes()[..part.len()]);
            }
        }
        self.words[count + 1].store(at.wrapping_add(2 + len.div_ceil(4) as u32), Ordering::Release);
        if fits { Ok(Some((kind, len))) } else { Err(LinkError::TooLong) }
    }

    /// Whether [`Link::receive`] has something.
    #[must_use]
    pub fn has_news(&self) -> bool {
        let (count, _, _) = self.ring(false);
        self.words[count].load(Ordering::Acquire) != self.words[count + 1].load(Ordering::Relaxed)
    }

    /// Whether a message of `len` bytes would fit now.
    #[must_use]
    pub fn has_room(&self, len: usize) -> bool {
        let (count, _, size) = self.ring(true);
        let used =
            self.words[count].load(Ordering::Relaxed).wrapping_sub(self.words[count + 1].load(Ordering::Acquire));
        len.div_ceil(4) as u64 + 2 <= u64::from(size.saturating_sub(used))
    }

    /// HandOS: ends a run at once, even inside a loop. 0 ends none.
    pub fn stop(&self, run: u32) {
        self.words[STOP].store(run, Ordering::Release);
    }

    /// Rune: the run that is to stop.
    #[must_use]
    pub fn stopped(&self) -> u32 {
        self.words[STOP].load(Ordering::Acquire)
    }

    /// HandOS: the owner chose Wait, so the budget starts again.
    pub fn go_on(&self) {
        let w = &self.words[GO_ON];
        w.store(w.load(Ordering::Relaxed).wrapping_add(1), Ordering::Release);
    }

    #[must_use]
    pub fn patience(&self) -> u32 {
        self.words[GO_ON].load(Ordering::Acquire)
    }

    /// Rune: a sign of life.
    pub fn beat(&self) {
        let w = &self.words[PULSE];
        w.store(w.load(Ordering::Relaxed).wrapping_add(1), Ordering::Relaxed);
    }

    #[must_use]
    pub fn pulse(&self) -> u32 {
        self.words[PULSE].load(Ordering::Relaxed)
    }
}

/// A message that is being written, see [`Link::compose`].
#[derive(Debug)]
pub struct Message<'l> {
    /// This side's counter.
    written: &'l AtomicU32,
    /// It writes into a [`Free`].
    pub writer: Writer<'l>,
}

impl Message<'_> {
    /// Sends what was written.
    ///
    /// # Errors
    ///
    /// Nothing is sent then, as with [`Link::send`]. [`LinkError::TooLong`]
    /// also if it did not fit into what [`Link::compose`] was told.
    pub fn send(mut self, kind: u16) -> Result<(), LinkError> {
        let len = self.writer.at();
        let full = self.writer.is_full();
        let Some(free) = self.writer.ring() else { return Err(LinkError::Unknown) };
        let size = free.ring.len() as u32;
        let need = u32::try_from(len.div_ceil(4) + 2).map_err(|_| LinkError::TooLong)?;
        if full || need > size {
            return Err(LinkError::TooLong);
        }
        // Only one writes into a ring. If there were two, this would be damaged.
        if free.room > size || self.written.load(Ordering::Relaxed) != free.begin {
            return Err(LinkError::Broken);
        }
        if need > free.room {
            return Err(LinkError::Full);
        }
        // The last word is filled up, and what was taken back is gone.
        free.wipe(len);
        free.top = 0;
        free.word(0).store(kind.into(), Ordering::Relaxed);
        free.word(1).store(len as u32, Ordering::Relaxed);
        self.written.store(free.begin.wrapping_add(need), Ordering::Release);
        Ok(())
    }
}

/// The part of a ring that the other side has read, for the bytes of one
/// message.
///
/// What does not fit there is dropped, but counted by the [`Writer`]: so a
/// message that is too long at any time is told from one that is so only now.
#[derive(Debug)]
pub(crate) struct Free<'l> {
    ring: &'l [AtomicU32],
    /// The other side's counter.
    read: &'l AtomicU32,
    /// This side's counter, where the message begins.
    begin: u32,
    /// Free words; more than the ring has if the counters make no sense.
    room: u32,
    /// Something was dropped.
    lost: bool,
    /// Bytes from here on were not written. Never beyond what there is a place
    /// for.
    top: usize,
    most: usize,
}

impl Free<'_> {
    pub(crate) fn most(&self) -> usize {
        self.most
    }

    /// How far the other side has read by now.
    fn look(&mut self) {
        let used = self.begin.wrapping_sub(self.read.load(Ordering::Acquire));
        self.room = (self.ring.len() as u32).checked_sub(used).unwrap_or(u32::MAX);
    }

    /// Bytes that there is a place for, behind kind and length.
    fn places(&self) -> usize {
        if self.room > self.ring.len() as u32 { 0 } else { self.room.saturating_sub(2) as usize * 4 }
    }

    fn word(&self, i: usize) -> &AtomicU32 {
        &self.ring[self.begin.wrapping_add(i as u32) as usize & (self.ring.len() - 1)]
    }

    /// Writes `b` as the bytes from `at` on.
    pub(crate) fn put(&mut self, at: usize, b: &[u8]) {
        if at + b.len() > self.places() && !self.lost {
            self.look();
            self.lost = at + b.len() > self.places();
        }
        let b = b.get(..self.places().saturating_sub(at)).unwrap_or(b);
        if b.is_empty() {
            return;
        }
        let (mut at, mut b) = (at, b);
        self.top = self.top.max(at + b.len());
        while !b.is_empty() {
            let (word, from) = (self.word(2 + at / 4), at % 4);
            let (now, rest) = b.split_at(b.len().min(4 - from));
            // Nobody else writes here, so this needs no exchange.
            let mut bytes = if now.len() == 4 { [0; 4] } else { word.load(Ordering::Relaxed).to_le_bytes() };
            bytes[from..from + now.len()].copy_from_slice(now);
            word.store(u32::from_le_bytes(bytes), Ordering::Relaxed);
            (at, b) = (at + now.len(), rest);
        }
    }

    /// Puts zeros from the byte `from` on, over all that was written.
    fn wipe(&mut self, from: usize) {
        let end = self.top.max(from).next_multiple_of(4);
        for at in from..from.next_multiple_of(4) {
            self.put(at, &[0]);
        }
        for i in from.div_ceil(4)..end / 4 {
            self.word(2 + i).store(0, Ordering::Relaxed);
        }
    }
}

impl Drop for Message<'_> {
    /// What is not sent does not stay either: there may be private records in
    /// it.
    fn drop(&mut self) {
        if let Some(free) = self.writer.ring() {
            free.wipe(0);
        }
    }
}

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

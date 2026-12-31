//! Two keys, a counter for each way, and which counters were there already.

use crate::noise::{HEAD, Keys, TAG, open, seal};

/// Nothing is sent or taken with a key after so many packets: section 6.1.
const REJECT_MESSAGES: u64 = u64::MAX - (1 << 13);
const REKEY_MESSAGES: u64 = 1 << 60;
/// Then a key is worth nothing any more, in ms.
pub const REJECT_TIME: u64 = 180_000;
pub const REKEY_TIME: u64 = 120_000;

const WORDS: usize = 32;
/// So far behind the newest a packet may come. A word less than there are, as
/// the newest one is only partly used.
const WINDOW: u64 = 32 * (WORDS as u64 - 1);

/// Which counters have been there.
struct Window {
    next: u64,
    seen: [u32; WORDS],
}

impl Window {
    fn place(n: u64) -> (usize, u32) {
        ((n / 32) as usize % WORDS, 1 << (n % 32))
    }

    fn is_new(&self, n: u64) -> bool {
        let (word, bit) = Self::place(n);
        n >= self.next || (self.next - n <= WINDOW && self.seen[word] & bit == 0)
    }

    /// Only after the packet was found to be true.
    fn mark(&mut self, n: u64) {
        if n >= self.next {
            // Whole words that are reached for the first time.
            let (from, to) = (self.next.div_ceil(32), n / 32);
            for w in from..=to.min(from.saturating_add(WORDS as u64 - 1)) {
                self.seen[w as usize % WORDS] = 0;
            }
            self.next = n + 1;
        }
        let (word, bit) = Self::place(n);
        self.seen[word] |= bit;
    }
}

pub struct Session {
    keys: Keys,
    /// Our number for it, and theirs.
    pub ours: u32,
    theirs: u32,
    pub since: u64,
    /// We have begun it, so it is for us to begin the next.
    pub begun: bool,
    sent: u64,
    window: Window,
}

impl Session {
    pub fn new(keys: Keys, ours: u32, theirs: u32, since: u64, begun: bool) -> Self {
        Self { keys, ours, theirs, since, begun, sent: 0, window: Window { next: 0, seen: [0; WORDS] } }
    }

    pub fn is_good(&self, now: u64) -> bool {
        now.saturating_sub(self.since) < REJECT_TIME && self.sent < REJECT_MESSAGES
    }

    /// The next one should be begun when something is sent.
    pub fn is_old(&self, now: u64) -> bool {
        (self.begun && now.saturating_sub(self.since) >= REKEY_TIME) || self.sent >= REKEY_MESSAGES
    }

    /// Seals the packet of `len` bytes behind the first [`HEAD`] of `m`. `most`:
    /// the longest packet that the tunnel carries. The length of the message,
    /// or `None` if there is no room or the key is used up.
    pub fn seal(&mut self, m: &mut [u8], len: usize, most: usize) -> Option<usize> {
        let padded = len.next_multiple_of(16).min(most.max(len));
        let m = m.get_mut(..HEAD + padded + TAG)?;
        if self.sent >= REJECT_MESSAGES {
            return None;
        }
        let (head, text) = m.split_at_mut(HEAD);
        head[..4].copy_from_slice(&[4, 0, 0, 0]);
        head[4..8].copy_from_slice(&self.theirs.to_le_bytes());
        head[8..].copy_from_slice(&self.sent.to_le_bytes());
        text[len..].fill(0);
        seal(&self.keys.send, self.sent, text, &[]);
        self.sent += 1;
        Some(m.len())
    }

    /// Opens a message in place, behind its first [`HEAD`] bytes. False if it is
    /// not true, was there before, or comes too late.
    #[must_use]
    pub fn open(&mut self, m: &mut [u8], now: u64) -> bool {
        let Some((head, text)) = m.split_first_chunk_mut::<HEAD>() else { return false };
        let n = head.last_chunk().map_or(u64::MAX, |n| u64::from_le_bytes(*n));
        let fits = n < REJECT_MESSAGES && now.saturating_sub(self.since) < REJECT_TIME && self.window.is_new(n);
        if !fits || !open(&self.keys.receive, n, text, &[]) {
            return false;
        }
        self.window.mark(n);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// Against a set that forgets nothing.
    #[test]
    fn each_counter_once() {
        let mut rng = 5_u64;
        let mut below = |n: u64| {
            rng = rng.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (rng >> 33) % n
        };
        for spread in [1, 40, 900, 5_000] {
            let mut w = Window { next: 0, seen: [0; WORDS] };
            let (mut all, mut top) = (BTreeSet::new(), 0_u64);
            for _ in 0..30_000 {
                let n = (top + below(spread) + 1).saturating_sub(below(2 * spread));
                let expected = !all.contains(&n) && (n >= w.next || w.next - n <= WINDOW);
                assert_eq!(w.is_new(n), expected, "{n} after {top}");
                if expected {
                    w.mark(n);
                    all.insert(n);
                    top = top.max(n);
                }
            }
        }
    }

    #[test]
    fn a_leap_to_the_end() {
        let mut w = Window { next: 0, seen: [0; WORDS] };
        for n in [0, 5, 1 << 40, u64::MAX - 1] {
            assert!(w.is_new(n));
            w.mark(n);
            assert!(!w.is_new(n));
        }
        assert!(!w.is_new(5));
    }
}

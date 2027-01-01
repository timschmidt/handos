//! The texts of the record that is open for editing.

use core::ops::Range;
use hand_ui::TextBuf;
use zeroize::Zeroize;

/// Most texts that one record has: a contact's.
pub(crate) const TEXTS: usize = 7;
/// Bytes that texts do not grow into: the record has more than them, such as
/// its dates and the name that other programs know it by. What could not be
/// stored must not be typed.
const SPARE: usize = 512;

/// Several texts, one behind the other in one buffer, so that a note can
/// have all of it and an event's three texts share it. As a [`TextBuf`] it
/// is the one that was picked last.
pub(crate) struct Sheet<'m> {
    bytes: &'m mut [u8],
    ends: [usize; TEXTS],
    picked: usize,
    /// Goes up with every change.
    pub edits: u32,
}

impl<'m> Sheet<'m> {
    pub fn new(bytes: &'m mut [u8]) -> Self {
        Self { bytes, ends: [0; TEXTS], picked: 0, edits: 0 }
    }

    /// Takes over `texts`. False if they do not fit.
    pub fn fill(&mut self, texts: [&str; TEXTS]) -> bool {
        let mut at = 0;
        for (end, t) in self.ends.iter_mut().zip(texts) {
            let Some(to) = self.bytes.get_mut(at..at + t.len()) else {
                self.ends = [0; TEXTS];
                return false;
            };
            to.copy_from_slice(t.as_bytes());
            at += t.len();
            *end = at;
        }
        true
    }

    pub fn pick(&mut self, i: usize) -> &mut Self {
        self.picked = i.min(TEXTS - 1);
        self
    }

    fn range(&self, i: usize) -> Range<usize> {
        i.checked_sub(1).map_or(0, |i| self.ends[i])..self.ends[i]
    }

    pub fn get(&self, i: usize) -> &str {
        self.bytes.get(self.range(i)).and_then(|b| core::str::from_utf8(b).ok()).unwrap_or("")
    }

    pub fn wipe(&mut self) {
        self.bytes.zeroize();
        self.ends = [0; TEXTS];
    }
}

impl TextBuf for Sheet<'_> {
    fn text(&self) -> &str {
        self.get(self.picked)
    }

    fn splice(&mut self, r: Range<usize>, with: &str) -> bool {
        let own = self.range(self.picked);
        if r.start > r.end || r.end > own.len() {
            return false;
        }
        let (mut len, gone) = (self.ends[TEXTS - 1], r.len());
        if with.len() > gone && len - gone + with.len() > self.bytes.len() - SPARE.min(self.bytes.len() / 4) {
            return false;
        }
        let ok = hand_ui::splice(self.bytes, &mut len, own.start + r.start..own.start + r.end, with);
        if ok {
            for end in &mut self.ends[self.picked..] {
                *end = *end + with.len() - gone;
            }
            self.edits = self.edits.wrapping_add(1);
        }
        ok
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::string::String;

    /// Against seven separate strings, with random edits.
    #[test]
    fn it_behaves_like_separate_texts() {
        let mut bytes = [0; 200];
        let mut s = Sheet::new(&mut bytes);
        assert!(s.fill(["é", "", "abc", "", "", "", "x€"]));
        let mut plain: [String; TEXTS] = ["é", "", "abc", "", "", "", "x€"].map(String::from);
        let mut seed = 7u32;
        let mut below = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 8) as usize % n
        };
        for _ in 0..5000 {
            let i = below(TEXTS);
            let (a, b) = (below(9), below(9));
            let with = ["", "z", "ü", "€uro", "long text here"][below(5)];
            let t = &mut plain[i];
            let sound = a <= b && b <= t.len() && t.is_char_boundary(a) && t.is_char_boundary(b);
            let done = s.pick(i).splice(a..b, with);
            assert!(sound || !done);
            if done {
                t.replace_range(a..b, with);
            } else if sound {
                // Full: start again.
                assert!(plain.iter().map(String::len).sum::<usize>() + with.len() > 150);
                plain = core::array::from_fn(|_| String::new());
                assert!(s.fill([""; TEXTS]));
            }
            for (i, t) in plain.iter().enumerate() {
                assert_eq!(s.get(i), t);
            }
        }
        assert!(!s.fill([&*"a".repeat(60); TEXTS]));
        assert_eq!(s.get(0), "");
    }
}

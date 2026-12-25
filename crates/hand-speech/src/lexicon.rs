//! The exception lexicon: the words whose pronunciation the rules (or the
//! stress heuristic) get wrong, chosen by frequency within a size budget
//! from CMUdict by Orpheus's `cargo xtask tts-lexicon`
//! (the tool stayed there) and committed as `src/lexicon.bin`. CMUdict's
//! notice: `data/LICENSE-CMUDICT`.
//!
//! # Format (version 1)
//!
//! ```text
//! "OTL1"
//! u16 entries, u16 blocks, u8 entries per block, u8 block alignment (log2)
//! code: u8 symbols, then per symbol (u8 symbol, u8 code length)  — letters
//! code: the same                                                  — phones
//! u16 × blocks: byte offset of each block in the data, shifted right by the alignment
//! data
//! ```
//!
//! Words are sorted (bytewise, lower-case `a`–`z` and `'`) and cut into
//! blocks; a block starts on a byte. An entry is a 4-bit count of letters
//! shared with the previous word of the block (0 for a block's first
//! word), the remaining letters in the letter code and [`END`], then the
//! pronunciation in the phone code: [`Phone::to_u8`] symbols and [`END`],
//! or [`STRESS_ONLY`] and a 4-bit vowel index (the rules' phonemes are right
//! and only the primary stress moves to that vowel). Codes are canonical
//! Huffman codes (at most 15 bits, stored sorted by length then symbol),
//! bits read most significant first.
//!
//! A lookup is a binary search over the blocks' first words and a scan of
//! at most one block.

use crate::phoneme::{Ph, Phone, Stress};

/// End of a word or a pronunciation (both codes).
pub const END: u8 = 0xFF;
/// A stress-only entry follows (phone code).
pub const STRESS_ONLY: u8 = 0xFE;
/// Longest word the lexicon stores.
pub const MAX_WORD: usize = 32;
/// Longest pronunciation the lexicon stores.
pub const MAX_PHONES: usize = 40;

/// The committed lexicon.
pub static DATA: &[u8] = include_bytes!("lexicon.bin");

/// What a lookup found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// The full pronunciation, `n` phones written to the caller's buffer.
    Full(usize),
    /// The rules' phonemes with the primary stress on this vowel (0-based).
    Stress(u8),
}

struct Bits<'a> {
    d: &'a [u8],
    pos: usize, // bit position
}

impl Bits<'_> {
    fn bit(&mut self) -> u32 {
        let b = self.d.get(self.pos / 8).copied().unwrap_or(0);
        let r = (b >> (7 - (self.pos % 8))) & 1;
        self.pos += 1;
        u32::from(r)
    }

    fn bits(&mut self, n: u32) -> u32 {
        let mut v = 0;
        for _ in 0..n {
            v = (v << 1) | self.bit();
        }
        v
    }
}

/// A canonical Huffman code as stored: (symbol, length) pairs sorted by
/// (length, symbol), with the count of codes per length precomputed.
#[derive(Clone, Copy)]
struct Code<'a> {
    table: &'a [u8],
    count: [u8; 16],
}

impl<'a> Code<'a> {
    const EMPTY: Code<'static> = Code { table: &[], count: [0; 16] };

    fn new(table: &'a [u8]) -> Option<Code<'a>> {
        let mut count = [0u8; 16];
        let mut prev = 0;
        for pair in table.as_chunks::<2>().0 {
            let len = pair[1];
            if len == 0 || len > 15 || len < prev {
                return None;
            }
            prev = len;
            count[usize::from(len)] = count[usize::from(len)].checked_add(1)?;
        }
        Some(Code { table, count })
    }

    fn decode(&self, r: &mut Bits) -> Option<u8> {
        // Past the data: stop (zero bits would decode forever).
        if r.pos >= 8 * r.d.len() {
            return None;
        }
        let mut code: u32 = 0;
        let mut first: u32 = 0;
        let mut index = 0usize; // index of the first symbol of this length
        for len in 1..=15 {
            code |= r.bit();
            let count = u32::from(self.count[len]);
            let k = code.wrapping_sub(first);
            if k < count {
                return self.table.get(2 * (index + k as usize)).copied();
            }
            index += count as usize;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

/// A parsed lexicon over its bytes.
#[derive(Clone, Copy)]
pub struct Lexicon<'a> {
    entries: u16,
    blocks: u16,
    per_block: u16,
    shift: u8,
    letters: Code<'a>,
    phones: Code<'a>,
    index: &'a [u8],
    data: &'a [u8],
}

impl core::fmt::Debug for Lexicon<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Lexicon").field("entries", &self.entries).field("blocks", &self.blocks).finish()
    }
}

impl<'a> Lexicon<'a> {
    /// Parses the header; `None` if it is malformed.
    pub fn new(d: &'a [u8]) -> Option<Lexicon<'a>> {
        if d.get(..4)? != b"OTL1" {
            return None;
        }
        let entries = u16::from_le_bytes([*d.get(4)?, *d.get(5)?]);
        let blocks = u16::from_le_bytes([*d.get(6)?, *d.get(7)?]);
        let per_block = u16::from(*d.get(8)?);
        if per_block == 0 || usize::from(entries) > usize::from(blocks) * usize::from(per_block) {
            return None;
        }
        let shift = *d.get(9)?;
        if shift > 7 {
            return None;
        }
        let mut p = 10;
        let nl = usize::from(*d.get(p)?);
        let letters = Code::new(d.get(p + 1..p + 1 + 2 * nl)?)?;
        p += 1 + 2 * nl;
        let np = usize::from(*d.get(p)?);
        let phones = Code::new(d.get(p + 1..p + 1 + 2 * np)?)?;
        p += 1 + 2 * np;
        let index = d.get(p..p + 2 * usize::from(blocks))?;
        let data = d.get(p + 2 * usize::from(blocks)..)?;
        let lex = Lexicon { entries, blocks, per_block, shift, letters, phones, index, data };
        if (0..usize::from(blocks)).any(|b| lex.block_start(b) > data.len()) {
            return None;
        }
        Some(lex)
    }

    /// A lexicon without words.
    pub const fn empty() -> Lexicon<'static> {
        Lexicon {
            entries: 0,
            blocks: 0,
            per_block: 1,
            shift: 0,
            letters: Code::EMPTY,
            phones: Code::EMPTY,
            index: &[],
            data: &[],
        }
    }

    /// The committed lexicon (checked by the tests; empty if it were ever
    /// malformed).
    pub fn builtin() -> Lexicon<'static> {
        Lexicon::new(DATA).unwrap_or(Lexicon::empty())
    }

    /// Number of words.
    pub fn len(&self) -> usize {
        usize::from(self.entries)
    }

    /// Whether it holds no words.
    pub fn is_empty(&self) -> bool {
        self.entries == 0
    }

    fn block_start(&self, b: usize) -> usize {
        usize::from(u16::from_le_bytes([self.index[2 * b], self.index[2 * b + 1]])) << self.shift
    }

    /// Entries in block `b`.
    fn block_len(&self, b: usize) -> usize {
        let per = usize::from(self.per_block);
        let all = usize::from(self.entries);
        (all - (b * per).min(all)).min(per)
    }

    /// Reads one entry's word into `word` (which holds the previous word
    /// for the shared prefix); returns its length, or `None` past the data.
    fn read_word(&self, r: &mut Bits, word: &mut [u8; MAX_WORD], prev_len: usize) -> Option<usize> {
        let shared = (r.bits(4) as usize).min(prev_len);
        let mut n = shared;
        loop {
            let s = self.letters.decode(r)?;
            if s == END {
                return Some(n);
            }
            if n < MAX_WORD {
                word[n] = s;
                n += 1;
            }
        }
    }

    /// Reads (or skips, with `out` empty) one pronunciation.
    fn read_pron(&self, r: &mut Bits, out: &mut [Phone]) -> Option<Entry> {
        let mut n = 0;
        loop {
            let s = self.phones.decode(r)?;
            if s == END {
                return Some(Entry::Full(n));
            }
            if s == STRESS_ONLY {
                return Some(Entry::Stress(r.bits(4) as u8));
            }
            if n < out.len()
                && let Some(p) = Phone::from_u8(s)
            {
                out[n] = p;
                n += 1;
            }
        }
    }

    fn first_word(&self, b: usize, word: &mut [u8; MAX_WORD]) -> Option<usize> {
        let mut r = Bits { d: self.data, pos: 8 * self.block_start(b) };
        self.read_word(&mut r, word, 0)
    }

    /// Looks `key` (lower case) up; on a full entry the phones are written
    /// to `out`.
    pub fn lookup(&self, key: &[u8], out: &mut [Phone]) -> Option<Entry> {
        if self.blocks == 0 || key.is_empty() || key.len() > MAX_WORD {
            return None;
        }
        let mut word = [0u8; MAX_WORD];
        // The last block whose first word is <= key.
        let (mut lo, mut hi) = (0usize, usize::from(self.blocks));
        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            let n = self.first_word(mid, &mut word)?;
            if &word[..n] <= key {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let mut r = Bits { d: self.data, pos: 8 * self.block_start(lo) };
        let mut len = 0;
        let mut skip: [Phone; 0] = [];
        for _ in 0..self.block_len(lo) {
            len = self.read_word(&mut r, &mut word, len)?;
            match word[..len].cmp(key) {
                core::cmp::Ordering::Less => {
                    self.read_pron(&mut r, &mut skip)?;
                }
                core::cmp::Ordering::Equal => return self.read_pron(&mut r, out),
                core::cmp::Ordering::Greater => return None,
            }
        }
        None
    }

    /// Calls `f(word, entry, phones)` for every entry in order (tests and
    /// the tool's statistics).
    pub fn for_each(&self, mut f: impl FnMut(&[u8], Entry, &[Phone])) {
        let mut word = [0u8; MAX_WORD];
        let mut out = [Phone::new(Ph::AH, Stress::None); MAX_PHONES];
        for b in 0..usize::from(self.blocks) {
            let mut r = Bits { d: self.data, pos: 8 * self.block_start(b) };
            let mut len = 0;
            for _ in 0..self.block_len(b) {
                let Some(l) = self.read_word(&mut r, &mut word, len) else { return };
                len = l;
                let Some(e) = self.read_pron(&mut r, &mut out) else { return };
                let n = match e {
                    Entry::Full(n) => n,
                    Entry::Stress(_) => 0,
                };
                f(&word[..len], e, &out[..n]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    #[test]
    fn builtin_parses() {
        assert!(Lexicon::new(DATA).is_some());
        assert!(!Lexicon::builtin().is_empty());
    }

    #[test]
    fn malformed_headers() {
        assert!(Lexicon::new(b"").is_none());
        assert!(Lexicon::new(b"OTL1\x01\x00\x01\x00\x10\xff").is_none());
        assert!(Lexicon::new(b"XXXX\x00\x00\x00\x00\x10\x00\x00").is_none());
        assert!(Lexicon::new(b"OTL1\x05\x00\x01\x00\x02\x00\x00").is_none());
        // Truncations of the real file never panic.
        for n in 0..64.min(DATA.len()) {
            let _ = Lexicon::new(&DATA[..n]);
        }
        let mut out = [Phone::new(Ph::AH, Stress::None); MAX_PHONES];
        if let Some(l) = Lexicon::new(&DATA[..DATA.len() / 2]) {
            for w in [&b"the"[..], b"zebra", b"a", b"mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm"] {
                let _ = l.lookup(w, &mut out);
            }
        }
        let empty = Lexicon::empty();
        assert_eq!(empty.lookup(b"the", &mut out), None);
    }
}

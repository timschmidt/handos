//! New passwords and passphrases, every possible one equally likely.
//!
//! The words are the English list of BIP-39 (MIT licence): 2048 words of 3
//! to 8 letters that differ within their first four, so each is worth
//! exactly 11 bits.

use crate::secret::{SHALLOW, Secret, scrub};
use crate::{Error, Random};
use zeroize::Zeroize;

const WORDS: &str = include_str!("words.txt");
const WORD_COUNT: u32 = 2048;
pub const MAX_LENGTH: usize = 64;

const LOWER: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
const UPPER: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGITS: &[u8] = b"0123456789";
/// Without quotes, backslash and space, which many sites and shells mishandle.
const SYMBOLS: &[u8] = b"!#$%&()*+,-./:;<=>?@[]^_{|}~";
/// Left out on request: they look alike on this screen and on paper.
const ALIKE: &[u8] = b"0Oo1lI|5S2Z8B";

/// A number below `n`, all equally likely: values from the incomplete last
/// round are drawn again.
fn below(n: u32, random: &mut impl Random) -> Result<u32, Error> {
    // With 16 bits and n up to 2048 a draw fails at most one time in 32.
    for _ in 0..100 {
        let mut b = [0; 2];
        random.fill(&mut b)?;
        if let Some(v) = accept(u16::from_le_bytes(b), n) {
            return Ok(v);
        }
    }
    Err(Error::NoRandom)
}

fn accept(v: u16, n: u32) -> Option<u32> {
    let whole = 65536 / n * n;
    (u32::from(v) < whole).then(|| u32::from(v) % n)
}

/// What a password is made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Recipe {
    /// 4 to [`MAX_LENGTH`].
    pub length: u8,
    pub lower: bool,
    pub upper: bool,
    pub digits: bool,
    pub symbols: bool,
    /// Leave out letters that are easily taken for others.
    pub clear: bool,
}

impl Default for Recipe {
    /// 20 letters and digits: 119 bits, and accepted nearly everywhere.
    fn default() -> Self {
        Recipe { length: 20, lower: true, upper: true, digits: true, symbols: false, clear: false }
    }
}

impl Recipe {
    fn classes(&self) -> impl Iterator<Item = &'static [u8]> + Clone {
        [(self.lower, LOWER), (self.upper, UPPER), (self.digits, DIGITS), (self.symbols, SYMBOLS)]
            .into_iter()
            .filter_map(|(on, class)| on.then_some(class))
    }

    fn alphabet(&self, out: &mut [u8; 90]) -> usize {
        let clear = self.clear;
        let all = self.classes().flatten().filter(|c| !(clear && ALIKE.contains(c)));
        out.iter_mut().zip(all).map(|(to, c)| *to = *c).count()
    }

    /// A password with at least one letter of every class asked for. Whole
    /// passwords are drawn until one qualifies; putting missing letters in
    /// afterwards would make some passwords likelier than others.
    pub fn generate<'b>(&self, out: &'b mut Secret<MAX_LENGTH>, random: &mut impl Random) -> Result<&'b str, Error> {
        let mut alphabet = [0; 90];
        let n = self.alphabet(&mut alphabet);
        let length = usize::from(self.length);
        if n == 0 || !(4..=MAX_LENGTH).contains(&length) {
            return Err(Error::Length);
        }
        // At the worst, four classes in four letters, one in 12 qualifies.
        for _ in 0..2000 {
            for to in &mut out.0[..length] {
                *to = alphabet[below(n as u32, random)? as usize];
            }
            if self.classes().all(|class| out.0[..length].iter().any(|c| class.contains(c))) {
                scrub::<SHALLOW>();
                return core::str::from_utf8(&out.0[..length]).map_err(|_| Error::Malformed);
            }
        }
        out.wipe();
        Err(Error::NoRandom)
    }

    /// Strength in bits, rounded down: the logarithm of how many passwords there are.
    pub fn bits(&self) -> u32 {
        let mut alphabet = [0; 90];
        let n = self.alphabet(&mut alphabet) as u32;
        // Those without one of the classes are not many, except in very short ones.
        (log2_16(n) * u32::from(self.length)) >> 16
    }
}

/// The logarithm of `n` to base two, times 65536, rounded down.
fn log2_16(n: u32) -> u32 {
    let Some(whole) = n.checked_ilog2() else { return 0 };
    let mut x = (u64::from(n) << 31) >> whole;
    let mut log = whole;
    for _ in 0..16 {
        x = (x * x) >> 31;
        let bit = u32::from(x >= 1 << 32);
        x >>= bit;
        log = log << 1 | bit;
    }
    log
}

/// Longest passphrase: twelve words and what stands between them.
pub const MAX_PHRASE: usize = 12 * 9;

/// `words` words (3 to 12, 11 bits each) with `between` between them. Six are
/// right for an export or a lock that must resist a copied flash.
pub fn passphrase<'b>(
    words: usize,
    between: char,
    out: &'b mut Secret<MAX_PHRASE>,
    random: &mut impl Random,
) -> Result<&'b str, Error> {
    if !(3..=12).contains(&words) || !between.is_ascii() {
        return Err(Error::Length);
    }
    let mut n = 0;
    for i in 0..words {
        let mut w = below(WORD_COUNT, random)?;
        let word = WORDS.split_terminator('\n').nth(w as usize).ok_or(Error::Malformed)?;
        w.zeroize();
        let start = n + usize::from(i > 0);
        if i > 0 {
            out.0[n] = between as u8;
        }
        n = start + word.len();
        out.0.get_mut(start..n).ok_or(Error::NoSpace)?.copy_from_slice(word.as_bytes());
    }
    scrub::<SHALLOW>();
    core::str::from_utf8(&out.0[..n]).map_err(|_| Error::Malformed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Broken, TestRandom};
    use std::collections::{BTreeMap, HashSet};

    /// All 65536 possible draws: every result comes from the same number of them.
    #[test]
    fn exactly_uniform() {
        for n in (1..=100).chain([WORD_COUNT]) {
            let mut count = vec![0; n as usize];
            (0..=u16::MAX).filter_map(|v| accept(v, n)).for_each(|v| count[v as usize] += 1);
            assert!(count.iter().all(|c| *c == 65536 / n), "{n}");
        }
    }

    #[test]
    fn word_list() {
        let words: Vec<&str> = WORDS.split_terminator('\n').collect();
        assert_eq!(words.len(), WORD_COUNT as usize);
        assert!(words.iter().all(|w| (3..=8).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_lowercase())));
        assert_eq!(words.iter().map(|w| &w[..w.len().min(4)]).collect::<HashSet<_>>().len(), words.len());
        // The published list, unchanged.
        use sha2::Digest;
        let hash = "2f5eed53a4727b4bf8880d8f3f199efc90e58503646d9ff8eff3a2ed3b24dbda";
        assert_eq!(sha2::Sha256::digest(WORDS)[..], crate::testing::hex(hash));
    }

    /// Chi-square of a table of counts that should all be equal, as the
    /// number of standard deviations from what chance gives.
    fn deviation(counts: impl Iterator<Item = u32> + Clone) -> f64 {
        let cells = counts.clone().count() as f64;
        let mean = counts.clone().sum::<u32>() as f64 / cells;
        let chi: f64 = counts.map(|c| (c as f64 - mean).powi(2) / mean).sum();
        (chi - (cells - 1.0)) / (2.0 * (cells - 1.0)).sqrt()
    }

    #[test]
    fn letters_are_even_at_every_place() {
        let recipe = Recipe { length: 12, symbols: true, clear: true, ..Recipe::default() };
        let mut random = TestRandom::new();
        let mut out = Secret::new();
        let mut counts = vec![BTreeMap::<u8, u32>::new(); 12];
        for _ in 0..100_000 {
            let p = recipe.generate(&mut out, &mut random).unwrap();
            assert!(p.bytes().all(|c| !ALIKE.contains(&c)));
            for (c, at) in p.bytes().zip(&mut counts) {
                *at.entry(c).or_default() += 1;
            }
        }
        // Drawing until all classes are there favours small classes a little,
        // so letters are compared within their class.
        for at in &counts {
            for class in [LOWER, UPPER, DIGITS, SYMBOLS] {
                let d = deviation(at.iter().filter(|(c, _)| class.contains(c)).map(|(_, n)| *n));
                assert!(d.abs() < 5.0, "{d}");
            }
        }
    }

    /// Few enough possible passwords to count each: digits and four symbols,
    /// both classes needed.
    #[test]
    fn whole_passwords_are_even() {
        let recipe = Recipe { length: 4, lower: false, upper: false, digits: true, symbols: false, clear: true };
        let mut random = TestRandom::new();
        let mut out = Secret::new();
        let mut counts = BTreeMap::<String, u32>::new();
        // Digits without 0, 1, 2, 5, 8: five of them, 625 passwords.
        for _ in 0..625 * 400 {
            *counts.entry(recipe.generate(&mut out, &mut random).unwrap().into()).or_default() += 1;
        }
        assert_eq!(counts.len(), 625);
        assert!(deviation(counts.values().copied()).abs() < 5.0);
    }

    #[test]
    fn classes_and_strength() {
        let all = Recipe { length: 4, lower: true, upper: true, digits: true, symbols: true, clear: false };
        let (mut out, mut random) = (Secret::new(), TestRandom::new());
        for _ in 0..200 {
            let p = all.generate(&mut out, &mut random).unwrap();
            for class in all.classes() {
                assert!(p.bytes().any(|c| class.contains(&c)), "{p}");
            }
        }
        for n in 1..200u32 {
            let exact = f64::from(n).log2() * 65536.0;
            assert!((exact - f64::from(log2_16(n))).abs() < 2.0, "{n}");
        }
        assert_eq!((Recipe::default().bits(), all.bits()), (119, 25));
        let none = Recipe { lower: false, upper: false, digits: false, ..Recipe::default() };
        assert_eq!(none.generate(&mut out, &mut random).err(), Some(Error::Length));
        assert_eq!(Recipe { length: 65, ..all }.generate(&mut out, &mut random).err(), Some(Error::Length));
        assert_eq!(all.generate(&mut out, &mut Broken).err(), Some(Error::NoRandom), "a stuck generator ends");
    }

    #[test]
    fn phrases() {
        let (mut out, mut random) = (Secret::new(), TestRandom::new());
        let mut counts = BTreeMap::<String, u32>::new();
        for _ in 0..40_000 {
            let p = passphrase(6, '-', &mut out, &mut random).unwrap();
            assert_eq!(p.split('-').count(), 6);
            p.split('-').for_each(|w| *counts.entry(w.into()).or_default() += 1);
        }
        assert_eq!(counts.len(), 2048);
        assert!(deviation(counts.values().copied()).abs() < 5.0);
        assert!(passphrase(12, ' ', &mut out, &mut random).is_ok());
        assert_eq!(passphrase(2, ' ', &mut out, &mut random).err(), Some(Error::Length));
    }
}

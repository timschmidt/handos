//! Telephone numbers: whose is it, however it is written.
//!
//! `+49 170 1234567`, `0170 1234567` and `(0170) 123-4567` are one number.
//! Country codes and dialling prefixes are not looked up in tables: numbers
//! are compared from their ends.

/// Digits that must agree at the end when two numbers are not equal.
const ENOUGH: usize = 7;
const MAX_DIGITS: usize = 20;

/// The digits of a number, as dialled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Digits {
    list: [u8; MAX_DIGITS],
    len: u8,
}

/// How well two numbers agree: more is better.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Match {
    /// This many digits at the end, and the rest does not speak against it.
    End(u8),
    /// All digits.
    Whole,
}

impl Digits {
    /// Extensions and what follows them are left off. Names, as some text
    /// messages have for a sender, give no digits.
    pub fn new(text: &str) -> Self {
        let mut d = Digits::default();
        let text = text.trim();
        let text = text.strip_prefix("tel:").unwrap_or(text);
        // The zero in "+49 (0)170" is dialled only inside the country.
        let (a, b) = if text.starts_with('+') { text.split_once("(0)").unwrap_or((text, "")) } else { (text, "") };
        for c in a.chars().chain(b.chars()) {
            match c {
                '0'..='9' => {
                    let mut n = usize::from(d.len);
                    if n == MAX_DIGITS {
                        d.list.copy_within(1.., 0);
                        n -= 1;
                    }
                    d.list[n] = c as u8;
                    d.len = n as u8 + 1;
                }
                ',' | ';' | '#' => break,
                c if c.is_alphabetic() => break,
                _ => {}
            }
        }
        d
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.list[..usize::from(self.len)]
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Equal for all numbers that may match.
    pub(crate) fn hash(&self) -> u16 {
        let d = self.as_bytes();
        let end = &d[d.len().saturating_sub(ENOUGH)..];
        let h = end.iter().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(*b)).wrapping_mul(0x0100_0193));
        (h ^ h >> 16) as u16
    }

    pub fn compare(&self, other: &Digits) -> Option<Match> {
        let (a, b) = (self.as_bytes(), other.as_bytes());
        if a.is_empty() || a == b {
            return (a == b && !a.is_empty()).then_some(Match::Whole);
        }
        let n = a.iter().rev().zip(b.iter().rev()).take_while(|(a, b)| a == b).count();
        let (a, b) = (&a[..a.len() - n], &b[..b.len() - n]);
        // One of them is written shorter, or with the zero that stands for
        // the country code (in Russia an 8).
        let agree = |a: &[u8], b: &[u8]| matches!((a, b), ([] | b"0", _) | (b"8", b"7"));
        (n >= ENOUGH && (agree(a, b) || agree(b, a))).then_some(Match::End(n as u8))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        let cases = [
            ("+49 170 1234567", "0170 1234567", Some(Match::End(10))),
            ("+49 (0)170/123-4567", "0049 170 1234567", Some(Match::End(12))),
            ("+1 (555) 123-4567", "555.123.4567", Some(Match::End(10))),
            ("+1 (555) 123-4567", "1234567", Some(Match::End(7))),
            ("+7 912 345-67-89", "8 (912) 345 67 89", Some(Match::End(10))),
            ("0170 1234567", "0171 1234567", None),
            ("+49 170 1234567", "+33 170 1234567", None),
            ("112", "112", Some(Match::Whole)),
            ("112", "0112", None),
            ("tel:+44-555-0163", "+44 555 0163 ext. 9", Some(Match::Whole)),
            ("030 123 456, 77", "030123456", Some(Match::Whole)),
            ("DHL24", "24", None),
            ("", "", None),
        ];
        for (a, b, want) in cases {
            let (x, y) = (Digits::new(a), Digits::new(b));
            assert_eq!((x.compare(&y), y.compare(&x)), (want, want), "{a} {b}");
            assert!(want.is_none() || x.hash() == y.hash(), "{a} {b}");
        }
        assert_eq!(Digits::new(&"1234567890".repeat(9)).as_bytes(), b"12345678901234567890");
    }
}

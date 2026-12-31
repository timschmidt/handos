//! The alphabets of text messages, 3GPP TS 23.038.

/// Table of 6.2.1. The escape (0x1B) stands as a space, which is what a receiver shows that does not know it.
const PLAIN: [char; 128] = [
    '@', '£', '$', '¥', 'è', 'é', 'ù', 'ì', 'ò', 'Ç', '\n', 'Ø', 'ø', '\r', 'Å', 'å', //
    'Δ', '_', 'Φ', 'Γ', 'Λ', 'Ω', 'Π', 'Ψ', 'Σ', 'Θ', 'Ξ', ' ', 'Æ', 'æ', 'ß', 'É', //
    ' ', '!', '"', '#', '¤', '%', '&', '\'', '(', ')', '*', '+', ',', '-', '.', '/', //
    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', ':', ';', '<', '=', '>', '?', //
    '¡', 'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J', 'K', 'L', 'M', 'N', 'O', //
    'P', 'Q', 'R', 'S', 'T', 'U', 'V', 'W', 'X', 'Y', 'Z', 'Ä', 'Ö', 'Ñ', 'Ü', '§', //
    '¿', 'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n', 'o', //
    'p', 'q', 'r', 's', 't', 'u', 'v', 'w', 'x', 'y', 'z', 'ä', 'ö', 'ñ', 'ü', 'à',
];

/// Table of 6.2.1.1: what follows the escape.
const EXTRA: [(u8, char); 10] = [
    (0x0A, '\n'),
    (0x14, '^'),
    (0x28, '{'),
    (0x29, '}'),
    (0x2F, '\\'),
    (0x3C, '['),
    (0x3D, '~'),
    (0x3E, ']'),
    (0x40, '|'),
    (0x65, '€'),
];

pub const ESCAPE: u8 = 0x1B;

/// The septets of a letter: one, or the escape and one. `None` if this alphabet does not have it.
#[must_use]
pub fn septets(c: char) -> Option<(Option<u8>, u8)> {
    if c == '\n' {
        return Some((None, 0x0A));
    }
    if let Some(e) = EXTRA.iter().find(|e| e.1 == c) {
        return Some((Some(ESCAPE), e.0));
    }
    // The space of the escape comes before the real one.
    let at = PLAIN.iter().enumerate().position(|(i, p)| *p == c && i != usize::from(ESCAPE))?;
    Some((None, at as u8))
}

/// Makes letters of septets, one after the other.
#[derive(Default)]
pub struct Septets {
    escaped: bool,
}

impl Septets {
    /// `None` after an escape: the next one says which letter it is.
    pub fn next(&mut self, s: u8) -> Option<char> {
        let s = s & 0x7F;
        if core::mem::take(&mut self.escaped) {
            if s == ESCAPE {
                return Some(' ');
            }
            // What the second table does not have is shown as in the first.
            let extra = EXTRA.iter().find(|e| e.0 == s).map(|e| e.1);
            return Some(extra.unwrap_or(PLAIN[usize::from(s)]));
        }
        if s == ESCAPE {
            self.escaped = true;
            return None;
        }
        Some(PLAIN[usize::from(s)])
    }
}

/// The septet at a place of a packed field, 6.1.2.1.1. `None` behind its end.
#[must_use]
pub fn septet(packed: &[u8], i: usize) -> Option<u8> {
    let (byte, bit) = (i * 7 / 8, i * 7 % 8);
    let low = u16::from(*packed.get(byte)?);
    // The last septet may end with its byte.
    let high = packed.get(byte + 1).copied().map(u16::from);
    if bit > 1 && high.is_none() {
        return None;
    }
    Some(((low | high.unwrap_or(0) << 8) >> bit) as u8 & 0x7F)
}

/// Puts a septet at a place of a field that was zero. False behind its end.
pub fn put_septet(packed: &mut [u8], i: usize, s: u8) -> bool {
    let (byte, bit) = (i * 7 / 8, i * 7 % 8);
    let v = u16::from(s & 0x7F) << bit;
    if byte >= packed.len() || (bit > 1 && byte + 1 >= packed.len()) {
        return false;
    }
    packed[byte] |= v as u8;
    if bit > 1 {
        packed[byte + 1] |= (v >> 8) as u8;
    }
    true
}

/// Makes letters of UTF-16. The document says UCS-2, which has no pairs, but every phone sends them; and some cut a
/// long message between the two halves, so that this goes on with the next part.
#[derive(Default)]
pub struct Units {
    high: Option<u16>,
}

impl Units {
    /// Up to two letters: one that could not be ended, and this one.
    pub fn next(&mut self, u: u16) -> [Option<char>; 2] {
        const BAD: char = char::REPLACEMENT_CHARACTER;
        let before = self.high.take();
        match (before, u) {
            (_, 0xD800..=0xDBFF) => {
                self.high = Some(u);
                [before.map(|_| BAD), None]
            }
            (Some(h), 0xDC00..=0xDFFF) => {
                let c = 0x10000 + ((u32::from(h) & 0x3FF) << 10 | u32::from(u) & 0x3FF);
                [None, char::from_u32(c)]
            }
            _ => [before.map(|_| BAD), Some(char::from_u32(u.into()).unwrap_or(BAD))],
        }
    }

    /// At the end of the message.
    pub fn end(&mut self) -> Option<char> {
        self.high.take().map(|_| char::REPLACEMENT_CHARACTER)
    }
}

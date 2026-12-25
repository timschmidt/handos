//! Name search.
//!
//! The name table is `name_count` offsets (`u32`, from the start of the
//! file), sorted by the text they point at: a word in the key of a record. A
//! name with several words has one entry per word, so "ridge" finds "Old
//! Ridge Road", but only one record.

use crate::format::{Kind, LatLon};

/// Longest name kept, in bytes. Keys are cut to the same length.
pub const MAX_NAME: usize = 64;
/// Position and kind.
const TAIL: usize = 9;
/// A buffer this long holds any record.
pub const MAX_RECORD: usize = 2 * MAX_NAME + 2 + TAIL;

/// Fold one character for searching: lower case, common Latin accents
/// removed, punctuation to a space.
pub fn fold(c: char, mut out: impl FnMut(char)) {
    for c in c.to_lowercase() {
        let s = match c {
            'à'..='å' | 'ā' | 'ă' | 'ą' => "a",
            'æ' => "ae",
            'ç' | 'ć' | 'č' => "c",
            'ď' | 'đ' | 'ð' => "d",
            'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' => "e",
            'ğ' => "g",
            'ì'..='ï' | 'ī' | 'į' | 'ı' => "i",
            'ł' | 'ľ' => "l",
            'ñ' | 'ń' | 'ň' => "n",
            'ò'..='ö' | 'ø' | 'ō' | 'ő' => "o",
            'œ' => "oe",
            'ř' => "r",
            'ś' | 'š' | 'ş' | 'ș' => "s",
            'ß' => "ss",
            'ť' | 'ţ' | 'ț' => "t",
            'ù'..='ü' | 'ū' | 'ů' | 'ű' => "u",
            'ý' | 'ÿ' => "y",
            'ź' | 'ż' | 'ž' => "z",
            '\'' | '’' | '.' | '\u{300}'..='\u{36f}' => "",
            c if c.is_alphanumeric() => return out(c),
            _ => " ",
        };
        s.chars().for_each(&mut out);
    }
}

/// A record is key, newline, name, newline, position, kind. Read from a table
/// entry, `key` begins at the word that the entry is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record<'a> {
    pub key: &'a str,
    pub name: &'a str,
    pub at: LatLon,
    pub kind: Kind,
}

impl<'a> Record<'a> {
    /// Read a record; `b` may be longer than the record.
    pub fn decode(b: &'a [u8]) -> Option<Self> {
        let mut parts = b.splitn(3, |&b| b == b'\n');
        let (key, name) = (parts.next()?, parts.next()?);
        let tail: &[u8; TAIL] = parts.next()?.first_chunk()?;
        let int = |i: usize| i32::from_le_bytes([tail[i], tail[i + 1], tail[i + 2], tail[i + 3]]);
        Some(Record {
            key: core::str::from_utf8(key).ok()?,
            name: core::str::from_utf8(name).ok()?,
            at: LatLon { lat: int(0), lon: int(4) },
            kind: Kind::from_u8(tail[8])?,
        })
    }

    /// The part that follows the two texts and their newlines.
    pub fn tail(&self) -> [u8; TAIL] {
        let ([a, b, c, d], [e, f, g, h]) = (self.at.lat.to_le_bytes(), self.at.lon.to_le_bytes());
        [a, b, c, d, e, f, g, h, self.kind as u8]
    }
}

/// First table index whose key is not below `query` (already folded).
/// `less(i)` says whether record `i` has a key below it; it does the reading,
/// so this takes at most 32 reads.
pub fn lower_bound<E>(count: u32, mut less: impl FnMut(u32) -> Result<bool, E>) -> Result<u32, E> {
    let (mut lo, mut hi) = (0, count);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if less(mid)? {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    Ok(lo)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &str) -> String {
        let mut o = String::new();
        s.chars().for_each(|c| fold(c, |c| o.push(c)));
        o
    }

    #[test]
    fn folding() {
        assert_eq!(key("Café Lindqvist"), "cafe lindqvist");
        assert_eq!(key("Straße"), "strasse");
        assert_eq!(key("St. John's-Road"), "st johns road");
        assert_eq!(key("Ørsted"), "orsted");
        assert_eq!(key("Москва 1"), "москва 1");
    }

    #[test]
    fn record_round_trip() {
        let r = Record {
            at: LatLon { lat: -5, lon: 1_790_000_000 },
            kind: Kind::Town,
            key: "old ferrow",
            name: "Old Ferrow",
        };
        let mut b = b"old ferrow\nOld Ferrow\n".to_vec();
        b.extend(r.tail());
        assert_eq!(Record::decode(&b[4..]), Some(Record { key: "ferrow", ..r }));
        for n in 0..b.len() {
            assert_eq!(Record::decode(&b[..n]), None);
        }
        b.extend(b"more\n");
        assert_eq!(Record::decode(&b), Some(r));
    }

    #[test]
    fn bound() {
        let v = ["a", "b", "b", "d"];
        let at = |q: &str| lower_bound::<()>(4, |i| Ok(v[i as usize] < q)).unwrap();
        assert_eq!([at(""), at("b"), at("c"), at("e")], [0, 1, 3, 4]);
    }
}

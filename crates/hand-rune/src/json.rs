//! Reads JSON into Rune's values: objects, lists, texts, numbers, booleans,
//! and `()` for null.

use crate::value::Text;
use hand_rune_abi::value::MAX_DEPTH;
use rune::Value;
use rune::runtime::Object;

pub(crate) enum Bad {
    /// At this byte.
    Json(usize),
    Memory(rune::alloc::Error),
}

impl From<rune::alloc::Error> for Bad {
    fn from(e: rune::alloc::Error) -> Self {
        Bad::Memory(e)
    }
}

struct Json<'a> {
    b: &'a [u8],
    at: usize,
}

/// Reads one whole document.
pub(crate) fn read(s: &str) -> Result<Value, Bad> {
    let mut j = Json { b: s.as_bytes(), at: 0 };
    let v = j.value(0)?;
    j.space();
    if j.at == j.b.len() { Ok(v) } else { j.bad() }
}

impl Json<'_> {
    fn bad<T>(&self) -> Result<T, Bad> {
        Err(Bad::Json(self.at))
    }

    fn space(&mut self) {
        while matches!(self.b.get(self.at), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.at += 1;
        }
    }

    /// Takes `c` if it comes next.
    fn next_is(&mut self, c: u8) -> bool {
        self.space();
        let yes = self.b.get(self.at) == Some(&c);
        self.at += usize::from(yes);
        yes
    }

    fn word(&mut self, w: &str, v: Value) -> Result<Value, Bad> {
        if self.b[self.at..].starts_with(w.as_bytes()) {
            self.at += w.len();
            Ok(v)
        } else {
            self.bad()
        }
    }

    fn value(&mut self, depth: u32) -> Result<Value, Bad> {
        self.space();
        if depth > MAX_DEPTH {
            return self.bad();
        }
        match self.b.get(self.at) {
            Some(b'n') => self.word("null", crate::value::unit()),
            Some(b't') => self.word("true", true.into()),
            Some(b'f') => self.word("false", false.into()),
            Some(b'"') => Ok(Value::try_from(self.string()?)?),
            Some(b'[') => {
                self.at += 1;
                let mut v = rune::alloc::Vec::new();
                if !self.next_is(b']') {
                    loop {
                        v.try_push(self.value(depth + 1)?)?;
                        if self.next_is(b']') {
                            break;
                        }
                        if !self.next_is(b',') {
                            return self.bad();
                        }
                    }
                }
                Ok(Value::vec(v)?)
            }
            Some(b'{') => {
                self.at += 1;
                let mut o = Object::new();
                if !self.next_is(b'}') {
                    loop {
                        self.space();
                        let key = self.string()?;
                        if !self.next_is(b':') {
                            return self.bad();
                        }
                        let v = self.value(depth + 1)?;
                        o.insert(key, v)?;
                        if self.next_is(b'}') {
                            break;
                        }
                        if !self.next_is(b',') {
                            return self.bad();
                        }
                    }
                }
                Ok(Value::try_from(o)?)
            }
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => self.bad(),
        }
    }

    fn number(&mut self) -> Result<Value, Bad> {
        let start = self.at;
        while matches!(self.b.get(self.at), Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')) {
            self.at += 1;
        }
        let s = core::str::from_utf8(&self.b[start..self.at]).unwrap_or("");
        // Rust reads more forms than JSON has: 01, 1. and .5.
        let digits = s.trim_start_matches('-').as_bytes();
        let point = s.find('.').map(|i| s.as_bytes().get(i + 1));
        let good = match digits {
            [b'0', b'0'..=b'9', ..] => false,
            [b'0'..=b'9', ..] => point.is_none_or(|next| next.is_some_and(u8::is_ascii_digit)),
            _ => false,
        };
        if !good {
            self.at = start;
            return self.bad();
        }
        if let Ok(n) = s.parse::<i64>() {
            return Ok(n.into());
        }
        match s.parse::<f64>() {
            Ok(n) if n.is_finite() => Ok(n.into()),
            _ => {
                self.at = start;
                self.bad()
            }
        }
    }

    fn string(&mut self) -> Result<Text, Bad> {
        let mut out = Text::new();
        if self.b.get(self.at) != Some(&b'"') {
            return self.bad();
        }
        self.at += 1;
        loop {
            let start = self.at;
            while !matches!(self.b.get(self.at), None | Some(b'"' | b'\\' | 0..=0x1f)) {
                self.at += 1;
            }
            // The stops are ASCII, so this never cuts a letter in two.
            out.try_push_str(core::str::from_utf8(&self.b[start..self.at]).unwrap_or(""))?;
            match self.b.get(self.at) {
                Some(b'"') => {
                    self.at += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.at += 2;
                    let c = match self.b.get(self.at - 1) {
                        Some(b'n') => '\n',
                        Some(b't') => '\t',
                        Some(b'r') => '\r',
                        Some(b'b') => '\u{8}',
                        Some(b'f') => '\u{c}',
                        Some(c @ (b'"' | b'\\' | b'/')) => char::from(*c),
                        Some(b'u') => self.letter()?,
                        _ => {
                            self.at -= 1;
                            return self.bad();
                        }
                    };
                    out.try_push(c)?;
                }
                _ => return self.bad(),
            }
        }
    }

    /// The four digits after `\u`, or two such for one letter.
    fn letter(&mut self) -> Result<char, Bad> {
        let first = self.digits()?;
        if (0xd800..0xdc00).contains(&first) && self.b[self.at..].starts_with(b"\\u") {
            let back = self.at;
            self.at += 2;
            let second = self.digits()?;
            if (0xdc00..0xe000).contains(&second) {
                let n = 0x1_0000 + ((first - 0xd800) << 10) + (second - 0xdc00);
                return Ok(char::from_u32(n).unwrap_or('\u{fffd}'));
            }
            self.at = back;
        }
        Ok(char::from_u32(first).unwrap_or('\u{fffd}'))
    }

    fn digits(&mut self) -> Result<u32, Bad> {
        let digits = self.b.get(self.at..self.at + 4).filter(|d| d.iter().all(u8::is_ascii_hexdigit));
        let Some(n) = digits.and_then(|d| u32::from_str_radix(core::str::from_utf8(d).ok()?, 16).ok()) else {
            return self.bad();
        };
        self.at += 4;
        Ok(n)
    }
}

// Not where `hand-soak` builds this file in.
#[cfg(all(test, feature = "stage"))]
mod tests {
    use super::*;
    use crate::value::{self, Kind, kind};
    use hand_rune_abi::bytes::{Reader, Writer};
    use serde_json::Value as Other;
    use std::string::String;
    use std::vec::Vec;
    use std::{format, vec};

    fn same(v: &Value, o: &Other) -> bool {
        match (kind(v), o) {
            (Kind::Unit, Other::Null) => true,
            (Kind::Bool, Other::Bool(b)) => v.as_bool().unwrap() == *b,
            // A zero with a sign is a decimal number for them.
            (Kind::Int, Other::Number(n)) => {
                let v = v.as_signed().unwrap();
                n.as_i64() == Some(v) || v == 0 && n.as_f64() == Some(0.0)
            }
            (Kind::Float, Other::Number(n)) => {
                let (a, b) = (v.as_float().unwrap(), n.as_f64().unwrap());
                (a - b).abs() <= a.abs() * 1e-15
            }
            (Kind::Text, Other::String(s)) => value::text(v).as_ref() == Some(s),
            (Kind::List, Other::Array(a)) => {
                let l = v.borrow_ref::<rune::runtime::Vec>().unwrap();
                l.len() == a.len() && l.iter().zip(a).all(|(v, o)| same(v, o))
            }
            (Kind::Object, Other::Object(m)) => {
                let l = v.borrow_ref::<Object>().unwrap();
                l.len() == m.len() && m.iter().all(|(k, o)| l.get(k.as_str()).is_some_and(|v| same(v, o)))
            }
            _ => false,
        }
    }

    struct Chance(u64);

    impl Chance {
        fn next(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }

        fn json(&mut self, depth: u32) -> String {
            let texts = ["\"\"", "\"ä€😀\"", "\"a\\n\\u00e4\\ud83d\\ude00\\/\"", "\"long text with words\""];
            let numbers = ["0", "-7", "3.25", "-0.5e-3", "9223372036854775807", "9223372036854775808", "1E5", "1e300"];
            match self.next(if depth > 4 { 4 } else { 7 }) {
                0 => ["null", "true", "false"][self.next(3)].into(),
                1 | 2 => numbers[self.next(numbers.len())].into(),
                3 => texts[self.next(texts.len())].into(),
                4 | 5 => {
                    let all: Vec<_> = (0..self.next(4)).map(|_| self.json(depth + 1)).collect();
                    format!("[{} ]", all.join(" ,"))
                }
                _ => {
                    let all: Vec<_> =
                        (0..self.next(4)).map(|i| format!("\"k{i}\" : {}", self.json(depth + 1))).collect();
                    format!("{{\n{}\t}}", all.join(","))
                }
            }
        }
    }

    /// What is named as the place of the mistake is in the text, or its end.
    #[test]
    fn a_text_that_ends_too_early() {
        for s in ["\"a\\", "\"\\u12", "[1", "{\"a\"", "tru", "-", "\"\\x\""] {
            assert!(matches!(read(s), Err(Bad::Json(at)) if at <= s.len()), "{s}");
        }
    }

    /// The same texts are good, and mean the same, as for `serde_json`.
    #[test]
    fn against_serde() {
        let mut c = Chance(77);
        let (mut good, mut bad) = (0, 0);
        for i in 0..40_000 {
            let mut s = c.json(0).into_bytes();
            for _ in 0..i % 3 {
                let (at, from) = (c.next(s.len()), c.next(s.len()));
                match c.next(3) {
                    0 => s[at] = s[from],
                    1 => _ = s.remove(at),
                    _ => s.insert(at, b"{}[],:\"\\0-.eE1 "[c.next(15)]),
                }
                if s.is_empty() {
                    s.push(b' ');
                }
            }
            let Ok(s) = String::from_utf8(s) else { continue };
            let theirs = serde_json::from_str::<Other>(&s);
            match read(&s) {
                Ok(v) => {
                    // Half of a pair of codes becomes a replacement here.
                    let lone = theirs.is_err() && s.contains("\\ud");
                    assert!(lone || same(&v, theirs.as_ref().unwrap()), "{s} {v:?} {theirs:?}");
                    good += 1;
                }
                Err(Bad::Memory(_)) => panic!(),
                Err(Bad::Json(at)) => {
                    assert!(at <= s.len() + 2);
                    assert!(theirs.is_err(), "{s} at {at}");
                    bad += 1;
                }
            }
        }
        assert!(good > 15_000 && bad > 8000, "{good} {bad}");
        assert!(read(&"[".repeat(100_000)).is_err());
    }

    /// Written and read back, and with damage in between.
    #[test]
    fn values_as_bytes() {
        let mut c = Chance(78);
        let mut buf = vec![0; 60_000];
        for _ in 0..20_000 {
            let s = c.json(0);
            let Ok(v) = read(&s) else { panic!("{s}") };
            let mut w = Writer::new(&mut buf);
            value::write(&mut w, &v).unwrap();
            let b = w.done().unwrap().to_vec();
            let back = value::read(&mut Reader::new(&b)).unwrap().unwrap();
            assert!(same(&back, &serde_json::from_str(&s).unwrap()), "{s}");
            let mut b = b;
            let at = c.next(b.len());
            b[at] = c.next(256) as u8;
            b.truncate(c.next(b.len() + 1).max(1));
            // Whatever it gives, it can be written again.
            if let Ok(Some(v)) = value::read(&mut Reader::new(&b)) {
                value::write(&mut Writer::new(&mut buf), &v).unwrap();
            }
        }
    }
}

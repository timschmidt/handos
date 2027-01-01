//! The line format that iCalendar and vCard share: `NAME;PARAM=x:value`,
//! long lines folded, components between BEGIN and END.

use crate::time::{Local, Stamp, parse_stamp};
use core::fmt::{self, Write};

/// Counts of what an import could not take over as it was.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Problems {
    /// Entries passed over: no start, not readable, or a kind we do not keep.
    pub skipped: u32,
    /// Entries kept with something left out: too long a text, a repeat rule
    /// we cannot follow, an unknown time zone.
    pub changed: u32,
}

/// Turn text that is not UTF-8 into UTF-8, taking it for Latin-1, in place.
/// Returns the new length; what does not fit is cut.
pub(crate) fn repair(buf: &mut [u8], from: usize, len: usize) -> usize {
    let line = &buf[from..len];
    if core::str::from_utf8(line).is_ok() {
        return len;
    }
    let mut keep = line.len();
    let mut size = keep + line.iter().filter(|b| **b >= 0x80).count();
    while size > buf.len() - from {
        keep -= 1;
        size -= 1 + usize::from(buf[from + keep] >= 0x80);
    }
    let mut to = from + size;
    for i in (from..from + keep).rev() {
        let b = buf[i];
        if b < 0x80 {
            to -= 1;
            buf[to] = b;
        } else {
            to -= 2;
            buf[to] = 0xc0 | b >> 6;
            buf[to + 1] = 0x80 | b & 0x3f;
        }
    }
    from + size
}

/// Decode quoted-printable, which vCard 2.1 uses, into a writer.
pub(crate) fn quoted_printable(value: &str, w: &mut Writer) {
    let mut bytes = value.bytes();
    let (mut held, mut n) = ([0; 4], 0);
    while let Some(b) = bytes.next() {
        let hex = |b: Option<u8>| (b? as char).to_digit(16);
        let b = if b == b'=' {
            match (hex(bytes.next()), hex(bytes.next())) {
                (Some(h), Some(l)) => (h * 16 + l) as u8,
                _ => continue,
            }
        } else {
            b
        };
        held[n] = b;
        n += 1;
        if let Ok(s) = core::str::from_utf8(&held[..n]) {
            s.chars().filter(|c| *c != '\r').for_each(|c| w.char(c));
            n = 0;
        } else if n == 4 {
            // No UTF-8 after all.
            held.iter().for_each(|b| w.char(char::from(*b)));
            n = 0;
        }
    }
    held[..n].iter().for_each(|b| w.char(char::from(*b)));
}

/// Collects the lines of one component, unfolded and separated by newlines.
/// The rest of the file goes by without being kept.
pub(crate) struct Collector<'b> {
    pub buf: &'b mut [u8],
    len: usize,
    /// Where the present line starts.
    line: usize,
    /// A line end that the next byte may turn into a fold.
    ended: bool,
    /// The rest of the line is of no use.
    skip: bool,
    /// The name of the line has been looked at.
    named: bool,
    /// The component being collected, as a place in `wanted`.
    inside: Option<usize>,
    wanted: &'static [&'static str],
    ready: bool,
    /// Something did not fit.
    pub cut: bool,
}

/// Pictures and the like: large and not kept.
const USELESS: [&str; 5] = ["PHOTO", "LOGO", "SOUND", "KEY", "ATTACH"];
/// Room kept for the lines after a text that is too long.
const SPARE: usize = 2048;

impl<'b> Collector<'b> {
    pub fn new(buf: &'b mut [u8], wanted: &'static [&'static str]) -> Self {
        Collector {
            buf,
            len: 0,
            line: 0,
            ended: false,
            skip: false,
            named: false,
            inside: None,
            wanted,
            ready: false,
            cut: false,
        }
    }

    /// The same in another buffer, in which lies what was in the last one.
    pub fn with(self, buf: &mut [u8]) -> Collector<'_> {
        let Self { len, line, ended, skip, named, inside, wanted, ready, cut, .. } = self;
        Collector { buf, len, line, ended, skip, named, inside, wanted, ready, cut }
    }

    /// Take bytes until a component is complete; returns how many were taken.
    pub fn push(&mut self, input: &[u8]) -> usize {
        if self.ready {
            return 0;
        }
        for (i, &b) in input.iter().enumerate() {
            if self.ended {
                self.ended = false;
                if b == b' ' || b == b'\t' {
                    continue;
                }
                if self.end_line() {
                    self.ready = true;
                    return i;
                }
            }
            self.byte(b);
        }
        input.len()
    }

    /// The file is over: finish the last line.
    pub fn end(&mut self) {
        if !self.ready && self.end_line() {
            self.ready = true;
        }
    }

    fn byte(&mut self, b: u8) {
        match b {
            b'\r' | 0 => return,
            b'\n' => {
                self.ended = true;
                return;
            }
            b':' | b';' if !self.named => {
                self.named = true;
                let name = &self.buf[self.line..self.len];
                let name = name.rsplit(|b| *b == b'.').next().unwrap_or(name);
                self.skip = USELESS.iter().any(|u| u.as_bytes().eq_ignore_ascii_case(name));
            }
            _ => {}
        }
        if self.skip {
            return;
        }
        let limit = if self.len - self.line > SPARE { self.buf.len().saturating_sub(SPARE) } else { self.buf.len() };
        if self.len < limit {
            self.buf[self.len] = b;
            self.len += 1;
        } else if self.inside.is_some() {
            self.cut = true;
        }
    }

    /// Returns whether the line completed a component.
    fn end_line(&mut self) -> bool {
        if self.len > self.line && self.buf[self.len - 1] == b'=' && !self.skip && self.is_quoted() {
            // vCard 2.1 goes on in the next line after a "=" at the end.
            self.len -= 1;
            return false;
        }
        self.named = false;
        if core::mem::take(&mut self.skip) {
            self.len = self.line;
            return false;
        }
        self.len = repair(self.buf, self.line, self.len);
        let line = &self.buf[self.line..self.len];
        let is = |key: &str, name: &str| {
            line.split_at_checked(key.len()).is_some_and(|(k, n)| {
                k.eq_ignore_ascii_case(key.as_bytes()) && n.trim_ascii().eq_ignore_ascii_case(name.as_bytes())
            })
        };
        match self.inside {
            None => {
                self.inside = self.wanted.iter().position(|w| is("BEGIN:", w));
                // The marks of the component itself are not kept.
                (self.len, self.line, self.cut) = (0, 0, false);
                false
            }
            Some(i) if is("END:", self.wanted[i]) => {
                self.len = self.line;
                true
            }
            Some(_) => {
                if self.len < self.buf.len() && self.len > self.line {
                    self.buf[self.len] = b'\n';
                    self.len += 1;
                } else {
                    self.len = self.line;
                }
                self.line = self.len;
                false
            }
        }
    }

    fn is_quoted(&self) -> bool {
        const MARK: &[u8] = b"QUOTED-PRINTABLE";
        let line = &self.buf[self.line..self.len.min(self.line + 100)];
        line.windows(MARK.len()).any(|w| w.eq_ignore_ascii_case(MARK))
    }

    /// The component that is complete, and which one it is. The next `push` starts over.
    pub fn take(&mut self) -> Option<(usize, &mut [u8])> {
        if !core::mem::take(&mut self.ready) {
            return None;
        }
        let which = self.inside.take()?;
        let len = self.len;
        (self.len, self.line) = (0, 0);
        Some((which, &mut self.buf[..len]))
    }
}

pub(crate) struct Line<'a> {
    pub name: &'a str,
    pub params: &'a str,
    pub value: &'a str,
}

impl<'a> Line<'a> {
    fn parse(line: &'a str) -> Option<Self> {
        let mut quoted = false;
        let colon = line.bytes().position(|b| {
            quoted ^= b == b'"';
            b == b':' && !quoted
        });
        let (head, value) = line.split_at_checked(colon?)?;
        let (name, params) = head.split_once(';').unwrap_or((head, ""));
        let name = name.rsplit('.').next().unwrap_or(name).trim();
        Some(Line { name, params, value: value.get(1..)? })
    }

    pub fn is(&self, name: &str) -> bool {
        self.name.eq_ignore_ascii_case(name)
    }

    pub fn param(&self, key: &str) -> Option<&'a str> {
        self.params.split(';').find_map(|p| {
            let (k, v) = p.split_once('=')?;
            k.trim().eq_ignore_ascii_case(key).then(|| v.trim().trim_matches('"'))
        })
    }

    /// Whether a TYPE parameter, or a bare parameter as in vCard 2.1, says `t`.
    pub fn has_type(&self, t: &str) -> bool {
        self.params.split(';').any(|p| {
            let v = match p.split_once('=') {
                Some((k, v)) if k.trim().eq_ignore_ascii_case("TYPE") => v,
                Some(_) => return false,
                None => p,
            };
            v.trim_matches('"').split(',').any(|v| v.trim().eq_ignore_ascii_case(t))
        })
    }
}

pub(crate) fn lines(text: &str) -> impl Iterator<Item = Line<'_>> {
    text.split('\n').filter_map(Line::parse)
}

/// Writes text without its backslashes into a buffer, bit by bit.
pub(crate) struct Texts<'a> {
    rest: &'a mut [u8],
    /// A text did not fit.
    pub cut: bool,
}

impl<'a> Texts<'a> {
    pub fn new(buf: &'a mut [u8]) -> Self {
        Texts { rest: buf, cut: false }
    }

    /// Let `f` write a text, then take it out of the buffer.
    pub fn make(&mut self, f: impl FnOnce(&mut Writer)) -> &'a str {
        let mut w = Writer { buf: core::mem::take(&mut self.rest), len: 0, full: false };
        f(&mut w);
        let (used, rest) = w.buf.split_at_mut(w.len);
        self.rest = rest;
        self.cut |= w.full;
        crate::wire::text(used)
    }

    pub fn plain(&mut self, value: &str) -> &'a str {
        self.make(|w| w.unescape(value))
    }

    pub fn left(self) -> &'a mut [u8] {
        self.rest
    }

    /// The same in two parts.
    pub fn halves(self) -> (&'a mut [u8], &'a mut [u8]) {
        let n = self.rest.len() / 2;
        self.rest.split_at_mut(n)
    }
}

pub(crate) struct Writer<'a> {
    buf: &'a mut [u8],
    len: usize,
    full: bool,
}

impl Writer<'_> {
    pub fn char(&mut self, c: char) {
        let n = c.len_utf8();
        match self.buf.get_mut(self.len..self.len + n) {
            Some(b) if !self.full => {
                c.encode_utf8(b);
                self.len += n;
            }
            _ => self.full = true,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn unescape(&mut self, value: &str) {
        let mut chars = value.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => match chars.next() {
                    Some('n' | 'N') => self.char('\n'),
                    Some(c) => self.char(c),
                    None => {}
                },
                c => self.char(c),
            }
        }
    }
}

/// The parts of a value like `N` or `ADR`, cut at semicolons that are not escaped.
pub(crate) fn parts(value: &str, sep: char) -> impl Iterator<Item = &str> {
    let mut rest = Some(value);
    core::iter::from_fn(move || {
        let r = rest?;
        let mut escaped = false;
        let cut = r.char_indices().find(|(_, c)| {
            let hit = *c == sep && !escaped;
            escaped = *c == '\\' && !escaped;
            hit
        });
        match cut {
            Some((i, _)) => {
                rest = r.get(i + sep.len_utf8()..);
                r.get(..i)
            }
            None => rest.take(),
        }
    })
}

/// A duration like `-P1DT2H30M`, in seconds.
pub(crate) fn duration(text: &str) -> Option<i64> {
    let t = text.trim();
    let (sign, t) = match t.strip_prefix('-') {
        Some(t) => (-1, t),
        None => (1, t.strip_prefix('+').unwrap_or(t)),
    };
    let t = t.strip_prefix(['P', 'p'])?;
    let (mut total, mut n, mut digits) = (0i64, 0i64, 0);
    for c in t.chars() {
        let unit = match c.to_ascii_uppercase() {
            '0'..='9' => {
                n = n * 10 + i64::from(c.to_digit(10)?);
                digits += 1;
                if digits > 9 {
                    return None;
                }
                continue;
            }
            'T' => continue,
            'W' => 604_800,
            'D' => 86_400,
            'H' => 3600,
            'M' => 60,
            'S' => 1,
            _ => return None,
        };
        total += n * unit;
        (n, digits) = (0, 0);
    }
    Some(sign * total)
}

/// Breaks lines at 75 bytes, never inside a character.
pub(crate) struct Folder<'w, W> {
    out: &'w mut W,
    column: usize,
    most: usize,
}

impl<'w, W: Write> Folder<'w, W> {
    pub fn new(out: &'w mut W) -> Self {
        Folder { out, column: 0, most: 75 }
    }

    /// Breaks none: not every program that reads QR codes knows broken lines.
    pub fn whole(out: &'w mut W) -> Self {
        Folder { out, column: 0, most: usize::MAX }
    }

    pub fn end(&mut self) -> fmt::Result {
        self.column = 0;
        self.out.write_str("\r\n")
    }

    /// `NAME:value`, escaped; nothing for an empty value.
    pub fn text(&mut self, name: &str, value: &str) -> fmt::Result {
        if value.is_empty() {
            return Ok(());
        }
        write!(self, "{name}:{}", Escaped(value))?;
        self.end()
    }

    pub fn line(&mut self, args: fmt::Arguments) -> fmt::Result {
        self.write_fmt(args)?;
        self.end()
    }
}

impl<W: Write> Write for Folder<'_, W> {
    /// Whatever is written, it stays one line: control characters are left out.
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for c in s.chars().filter(|c| !c.is_control() || *c == '\t') {
            if self.column + c.len_utf8() > self.most {
                self.out.write_str("\r\n ")?;
                self.column = 1;
            }
            self.out.write_char(c)?;
            self.column += c.len_utf8();
        }
        Ok(())
    }
}

/// Text with the backslashes these formats need. Control characters are left out.
pub(crate) struct Escaped<'a>(pub &'a str);

impl fmt::Display for Escaped<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for c in self.0.chars() {
            match c {
                '\n' => f.write_str("\\n")?,
                '\\' | ',' | ';' => {
                    f.write_char('\\')?;
                    f.write_char(c)?;
                }
                c if c.is_control() && c != '\t' => {}
                c => f.write_char(c)?,
            }
        }
        Ok(())
    }
}

/// The name an entry made here has in other programs.
pub(crate) struct Uid<'a>(pub &'a str, pub u32);

impl fmt::Display for Uid<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if self.0.is_empty() { write!(f, "{:08x}@handos", self.1) } else { write!(f, "{}", Escaped(self.0)) }
    }
}

/// `20261224T093000Z`
pub(crate) struct UtcStamp(pub i64);

impl fmt::Display for UtcStamp {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let l = Local::from_utc(self.0);
        write!(f, "{}Z", Stamp { day: l.day, secs: Some(l.secs) })
    }
}

/// A moment that must be UTC, as COMPLETED is.
pub(crate) fn utc_stamp(text: &str) -> Option<u32> {
    let (s, _) = parse_stamp(text)?;
    u32::try_from(Local { day: s.day, secs: s.secs.unwrap_or(0) }.as_utc()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collecting() {
        let file = b"junk\r\nBEGIN:VCARD\r\nFN:A\r\n B\r\nNOTE;X=\"a:b\":\xc3\xa9 caf\xe9\r\nitem1.PHOTO;X=1\
            :AAAA\r\n AAAA\r\nTEL:1\n\nEND:VCARD\r\nBEGIN:VCARD\nFN:C\nEND:VCARD";
        for size in 1..file.len() {
            let mut buf = [0; 60];
            let mut c = Collector::new(&mut buf, &["VCARD"]);
            let mut got = Vec::new();
            for mut part in file.chunks(size) {
                while !part.is_empty() {
                    let n = c.push(part);
                    part = &part[n..];
                    if let Some((_, t)) = c.take() {
                        got.push(String::from_utf8(t.to_vec()).unwrap());
                    }
                }
            }
            c.end();
            got.extend(c.take().map(|(_, t)| String::from_utf8(t.to_vec()).unwrap()));
            // One bad byte, and the whole line is taken for Latin-1.
            assert_eq!(got, ["FN:AB\nNOTE;X=\"a:b\":Ã© café\nTEL:1\n", "FN:C\n"], "{size}");
        }
    }

    #[test]
    fn repairing() {
        let mut b = *b"ab\xe9\xe8.....";
        let n = repair(&mut b, 1, 4);
        assert_eq!(&b[..n], "aéè".replace('a', "ab").as_bytes());
        let mut b = *b"\xe9\xe8";
        assert_eq!((repair(&mut b, 0, 2), &b), (2, &[0xc3, 0xa9]));
        let mut b = *b"\xc3\xa9";
        assert_eq!(repair(&mut b, 0, 2), 2);
    }

    #[test]
    fn small_parts() {
        assert!(parts("a;b\\;c;;d\\\\;e", ';').eq(["a", "b\\;c", "", "d\\\\", "e"]));
        assert_eq!(duration("-PT15M"), Some(-900));
        assert_eq!(duration("P1W2DT3H4M5S"), Some(9 * 86_400 + 3 * 3600 + 245));
        let mut b = [0; 32];
        assert_eq!(Texts::new(&mut b).make(|w| quoted_printable("caf=C3=A9=0D=0A=E9 x=", w)), "café\né x");
        assert_eq!((duration("15M"), duration("P99999999999D")), (None, None));
        let mut b = [0; 64];
        let mut t = Texts::new(&mut b);
        assert_eq!((t.plain("a\\nb\\,c\\\\"), t.plain("d")), ("a\nb,c\\", "d"));
        let l = lines("item1.TEL;TYPE=\"home,CELL\";PREF=1:+44:1").next().unwrap();
        assert!(l.is("tel") && l.has_type("cell") && l.param("pref") == Some("1") && l.value == "+44:1");
    }

    #[test]
    fn folding() {
        let mut s = String::new();
        let mut f = Folder::new(&mut s);
        f.text("NOTE", &"é,\n".repeat(50)).unwrap();
        assert!(s.lines().all(|l| l.len() <= 75) && s.lines().count() > 3 && s.ends_with("\r\n"));
        assert_eq!(s.replace("\r\n ", ""), format!("NOTE:{}\r\n", "é\\,\\n".repeat(50)));
    }
}

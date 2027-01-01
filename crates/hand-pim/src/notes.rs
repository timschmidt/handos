//! Notes as Markdown files: one note a file, its text as it is. What a file
//! system cannot say (category, private) goes into a header between `---`
//! lines, as other note programs do. A header with anything else in it is
//! part of the note and stays there.

use crate::lines::{UtcStamp, repair, utc_stamp};
use crate::store::Meta;
use core::fmt::{self, Write};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadNote<'a> {
    pub text: &'a str,
    pub category: &'a str,
    pub private: bool,
    /// The file says in so many words that it is not private. If it says
    /// nothing, that may be another program that has dropped the line.
    pub public: bool,
    pub uid: &'a str,
    /// When it was last changed, in seconds since 1970, if the file says.
    pub modified: Option<u32>,
}

/// Collects a file; one longer than a note can be becomes several.
pub struct Reader<'b> {
    buf: &'b mut [u8],
    len: usize,
    /// How much of `buf` has been given out as a note.
    given: usize,
    limit: usize,
    first: bool,
    over: bool,
}

impl<'b> Reader<'b> {
    /// `limit` is the longest text for one note, at most half of `buf`.
    pub fn new(buf: &'b mut [u8], limit: usize) -> Self {
        let limit = limit.min(buf.len() / 2);
        Reader { buf, len: 0, given: 0, limit, first: true, over: false }
    }

    /// One that gets its buffer later, by [`Reader::with`]: of twice `limit`.
    #[must_use]
    pub fn waiting(limit: usize) -> Reader<'static> {
        Reader { buf: &mut [], len: 0, given: 0, limit, first: true, over: false }
    }

    /// As [`crate::ics::Reader::with`], with a buffer of the same size.
    pub fn with(self, buf: &mut [u8]) -> Reader<'_> {
        let Self { len, given, limit, first, over, .. } = self;
        Reader { buf, len, given, limit, first, over }
    }

    /// Returns how many bytes were taken. Fewer than given: a note is ready.
    pub fn push(&mut self, input: &[u8]) -> usize {
        self.drop_given();
        for (i, &b) in input.iter().enumerate() {
            if self.len >= self.limit {
                return i;
            }
            if b != b'\r' && b != 0 {
                self.buf[self.len] = b;
                self.len += 1;
            }
        }
        input.len()
    }

    pub fn end(&mut self) {
        self.drop_given();
        self.over = true;
    }

    fn drop_given(&mut self) {
        self.buf.copy_within(self.given..self.len, 0);
        self.len -= core::mem::take(&mut self.given);
    }

    /// The next note, if there is enough text for one or the file is over.
    pub fn item(&mut self) -> Option<ReadNote<'_>> {
        self.drop_given();
        let full = self.len >= self.limit;
        if !(full || self.over) || self.len == 0 {
            return None;
        }
        let mut cut = self.len;
        if full && !self.over {
            // At the end of a line if there is one, never inside a character.
            let line = self.buf[..cut].iter().rposition(|b| *b == b'\n').map(|p| p + 1);
            let char = (1..cut).rev().take(4).find(|i| self.buf[*i] & 0xc0 != 0x80);
            cut = line.filter(|l| *l > cut / 2).or(char).unwrap_or(cut);
        }
        // Whether the whole file is Latin-1 shows line by line at best; here
        // piece by piece. The text can only get longer into the free half.
        let bad = core::str::from_utf8(&self.buf[..cut]).is_err();
        if bad {
            // Longer than the limit it must not get: then the rest is for the next note.
            let mut room = self.limit;
            let mut fits = |b: &u8| {
                let need = 1 + usize::from(*b >= 0x80);
                room.checked_sub(need).inspect(|r| room = *r).is_some()
            };
            let fit = self.buf[..cut].iter().take_while(|b| fits(b)).count();
            if fit < cut {
                cut = (1..=fit).rev().take(4).find(|i| self.buf[*i] & 0xc0 != 0x80).unwrap_or(fit).max(1);
            }
            let rest = self.len - cut;
            let extra = self.buf[..cut].iter().filter(|b| **b >= 0x80).count();
            self.buf.copy_within(cut..cut + rest, cut + extra);
            cut = repair(&mut self.buf[..cut + extra], 0, cut);
            self.len = cut + rest;
        }
        self.given = cut;
        let first = core::mem::take(&mut self.first);
        let mut text = crate::wire::text(&self.buf[..cut]);
        if !first {
            return Some(ReadNote { text, ..ReadNote::default() });
        }
        text = text.strip_prefix('\u{feff}').unwrap_or(text);
        Some(head(text).unwrap_or(ReadNote { text, ..ReadNote::default() }))
    }
}

/// Take a header off, if it is one of ours.
fn head(text: &str) -> Option<ReadNote<'_>> {
    let mut n = ReadNote::default();
    let mut rest = text.strip_prefix("---\n")?;
    loop {
        let (line, after) = rest.split_once('\n').unwrap_or((rest, ""));
        if line.trim_end() == "---" {
            n.text = after;
            return Some(n);
        }
        if after.is_empty() {
            return None;
        }
        let (key, value) = line.split_once(':')?;
        let value = value.trim();
        match key {
            "category" => n.category = value,
            "private" => {
                n.private |= !["false", "no", "0"].iter().any(|v| value.eq_ignore_ascii_case(v));
                n.public = !n.private;
            }
            "uid" => n.uid = value,
            // Written in another way, it is another program's header.
            "modified" => n.modified = Some(utc_stamp(value)?),
            _ => return None,
        }
        rest = after;
    }
}

pub fn write<W: Write>(out: &mut W, meta: &Meta, text: &str, category: &str, uid: &str) -> fmt::Result {
    // Up to the first control character: only the header's own lines may be in it.
    let line = |s: &'_ str| s.find(|c: char| c.is_control() && c != '\t').unwrap_or(s.len());
    let (category, uid) = (&category[..line(category)], &uid[..line(uid)]);
    if !category.is_empty() || !uid.is_empty() || meta.private || text.starts_with("---") {
        out.write_str("---\n")?;
        if !category.is_empty() {
            writeln!(out, "category: {category}")?;
        }
        if meta.private {
            writeln!(out, "private: true")?;
        }
        if !uid.is_empty() {
            // Only of use to know the note again.
            writeln!(out, "uid: {uid}\nmodified: {}", UtcStamp(meta.modified.into()))?;
        }
        out.write_str("---\n")?;
    }
    out.write_str(text)
}

/// Writes a file name for a note into `buf`: its title, without what file
/// systems refuse. The caller adds a number if the name is taken.
pub fn file_name<'b>(title: &str, buf: &'b mut [u8]) -> &'b str {
    let mut n = 0;
    let chars = title.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { ' ' } else { c });
    let end = buf.len().saturating_sub(3);
    for c in chars.skip_while(|c| *c == ' ' || *c == '.') {
        if n + c.len_utf8() > end.min(80) {
            break;
        }
        n += c.encode_utf8(&mut buf[n..]).len();
    }
    while n > 0 && matches!(buf[n - 1], b' ' | b'.') {
        n -= 1;
    }
    let (name, n) = if n == 0 { (&b"Note"[..], 4) } else { (&[][..], n) };
    if let Some(to) = buf.get_mut(..name.len()) {
        to.copy_from_slice(name);
    }
    if let Some(to) = buf.get_mut(n..n + 3) {
        to.copy_from_slice(b".md");
    }
    crate::wire::text(buf.get(..n + 3).unwrap_or(&[]))
}

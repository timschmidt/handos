//! The text: UTF-8 in one buffer with a gap at the last change, and a table of
//! the lines, which has its own gap.
//!
//! Typing moves nothing. A change somewhere else first moves the bytes between
//! the old place and the new one, at most the whole text once.

use core::ops::Range;

use crate::lex::State;

/// Largest text: positions are stored in three bytes in the undo steps.
pub const TEXT_MAX: usize = 0xff_ffff;

/// The memory is used up; nothing was changed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Full;

/// An entry of the line table. 8 bytes.
#[derive(Clone, Copy, Debug)]
pub struct Line {
    /// Start of the line: from the start of the text for lines before the
    /// gap, from its end for those behind. So a change moves no other entry.
    at: u32,
    state: State,
}

impl Line {
    pub const NEW: Line = Line { at: 0, state: State::UNKNOWN };
}

pub struct Text<'m> {
    buf: &'m mut [u8],
    /// The gap in `buf`.
    gap: Range<usize>,
    lines: &'m mut [Line],
    /// The gap in `lines`.
    hole: Range<usize>,
}

impl<'m> Text<'m> {
    /// `None` without room for a single line.
    pub fn new(buf: &'m mut [u8], lines: &'m mut [Line]) -> Option<Text<'m>> {
        let size = buf.len().min(TEXT_MAX);
        let buf = &mut buf[..size];
        *lines.first_mut()? = Line { at: 0, state: State::START };
        let (gap, hole) = (0..size, 1..lines.len());
        Some(Text { buf, gap, lines, hole })
    }

    /// Bytes of text.
    pub fn len(&self) -> usize {
        self.buf.len() - self.gap.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Bytes and lines that still fit.
    pub fn room(&self) -> (usize, usize) {
        (self.gap.len(), self.hole.len())
    }

    /// The byte at `at`, 0 behind the end.
    #[inline]
    pub fn byte(&self, at: usize) -> u8 {
        let i = if at < self.gap.start { at } else { at + self.gap.len() };
        self.buf.get(i).copied().unwrap_or(0)
    }

    /// The character that starts at `at`.
    #[inline]
    pub fn char_at(&self, at: usize) -> Option<char> {
        let b = self.byte(at);
        if b < 0x80 {
            return (at < self.len()).then_some(b as char);
        }
        let more = |i: usize| (self.byte(at + i) & 0x3f) as u32;
        char::from_u32(match b {
            0x80..0xe0 => (b as u32 & 0x1f) << 6 | more(1),
            0xe0..0xf0 => (b as u32 & 0x0f) << 12 | more(1) << 6 | more(2),
            _ => (b as u32 & 0x07) << 18 | more(1) << 12 | more(2) << 6 | more(3),
        })
    }

    /// The character that ends at `at`.
    pub fn char_before(&self, at: usize) -> Option<char> {
        if at == 0 { None } else { self.char_at(self.floor(at - 1)) }
    }

    /// The nearest start of a character at or before `at`.
    pub fn floor(&self, at: usize) -> usize {
        let mut at = at.min(self.len());
        while self.byte(at) & 0xc0 == 0x80 {
            at -= 1;
        }
        at
    }

    /// Start of the next character, or the end.
    pub fn next(&self, at: usize) -> usize {
        at + self.char_at(at).map_or(0, char::len_utf8)
    }

    /// Start of the character before.
    pub fn prev(&self, at: usize) -> usize {
        if at == 0 { 0 } else { self.floor(at - 1) }
    }

    fn clip(&self, r: Range<usize>) -> Range<usize> {
        let start = self.floor(r.start);
        start..self.floor(r.end).max(start)
    }

    /// The bytes of a range, in two parts.
    pub(crate) fn bytes(&self, r: Range<usize>) -> [&[u8]; 2] {
        let r = r.start.min(self.len())..r.end.min(self.len()).max(r.start.min(self.len()));
        let front = r.start.min(self.gap.start)..r.end.min(self.gap.start);
        let shift = self.gap.len();
        let back = r.start.max(self.gap.start) + shift..r.end.max(self.gap.start) + shift;
        [&self.buf[front], &self.buf[back]]
    }

    /// The characters of a range in at most two parts, the second often empty.
    pub fn parts(&self, r: Range<usize>) -> [&str; 2] {
        // The gap is always between two characters.
        self.bytes(self.clip(r)).map(|b| str::from_utf8(b).unwrap_or(""))
    }

    /// Copies a range if it fits.
    pub fn copy<'b>(&self, r: Range<usize>, to: &'b mut [u8]) -> Option<&'b str> {
        let [a, b] = self.bytes(self.clip(r));
        let to = to.get_mut(..a.len() + b.len())?;
        to[..a.len()].copy_from_slice(a);
        to[a.len()..].copy_from_slice(b);
        str::from_utf8(to).ok()
    }

    pub fn is_at(&self, at: usize, s: &str) -> bool {
        at + s.len() <= self.len() && s.bytes().enumerate().all(|(i, b)| self.byte(at + i) == b)
    }

    // Lines, counted from 0. There is always at least one.

    pub fn lines(&self) -> usize {
        self.lines.len() - self.hole.len()
    }

    /// Where a line starts; the end of the text for lines that do not exist.
    pub fn start(&self, line: usize) -> usize {
        if line < self.hole.start {
            self.lines[line].at as usize
        } else {
            self.lines.get(line + self.hole.len()).map_or(self.len(), |l| self.len() - l.at as usize)
        }
    }

    /// Where a line ends, without its line feed.
    pub fn end(&self, line: usize) -> usize {
        if line + 1 < self.lines() { self.start(line + 1) - 1 } else { self.len() }
    }

    pub fn line_of(&self, at: usize) -> usize {
        let (mut lo, mut hi) = (0, self.lines());
        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            if self.start(mid) <= at { lo = mid } else { hi = mid }
        }
        lo
    }

    pub(crate) fn state(&self, line: usize) -> State {
        let i = if line < self.hole.start { line } else { line + self.hole.len() };
        self.lines.get(i).map_or(State::UNKNOWN, |l| l.state)
    }

    pub(crate) fn set_state(&mut self, line: usize, state: State) {
        let i = if line < self.hole.start { line } else { line + self.hole.len() };
        if let Some(l) = self.lines.get_mut(i) {
            l.state = state;
        }
    }

    /// Bytes and lines that a replacement would need beyond those there are.
    pub(crate) fn fits(&self, r: &Range<usize>, new: &str) -> bool {
        let old = self.line_of(r.end) - self.line_of(r.start);
        new.len() <= self.gap.len() + r.len()
            && (new.len() <= self.hole.len() + old
                || new.bytes().filter(|&b| b == b'\n').count() <= self.hole.len() + old)
    }

    /// Replaces a range. Returns how many lines went and came.
    pub(crate) fn replace(&mut self, r: Range<usize>, new: &str) -> Result<(usize, usize), Full> {
        let r = self.clip(r);
        if !self.fits(&r, new) {
            return Err(Full);
        }
        let (first, last) = (self.line_of(r.start), self.line_of(r.end));
        self.split_lines(first + 1);
        self.hole.end += last - first;
        self.move_gap(r.start);
        self.gap.end += r.len();
        self.buf[r.start..r.start + new.len()].copy_from_slice(new.as_bytes());
        self.gap.start += new.len();
        let mut came = 0;
        for (i, _) in new.bytes().enumerate().filter(|&(_, b)| b == b'\n') {
            self.lines[self.hole.start] = Line { at: (r.start + i + 1) as u32, state: State::UNKNOWN };
            self.hole.start += 1;
            came += 1;
        }
        Ok((last - first, came))
    }

    /// Puts the gap of the line table before `line`.
    fn split_lines(&mut self, line: usize) {
        let len = self.len() as u32;
        while self.hole.start < line {
            let l = self.lines[self.hole.end];
            self.lines[self.hole.start] = Line { at: len - l.at, ..l };
            self.hole = self.hole.start + 1..self.hole.end + 1;
        }
        while self.hole.start > line {
            self.hole = self.hole.start - 1..self.hole.end - 1;
            let l = self.lines[self.hole.start];
            self.lines[self.hole.end] = Line { at: len - l.at, ..l };
        }
    }

    pub(crate) fn move_gap(&mut self, to: usize) {
        let Range { start, end } = self.gap;
        if to < start {
            self.buf.copy_within(to..start, end - (start - to));
        } else {
            self.buf.copy_within(end..end + (to - start), start);
        }
        self.gap = to..to + (end - start);
    }

    /// How far the next change at `at` would have to move bytes.
    pub(crate) fn gap_from(&self, at: usize) -> usize {
        self.gap.start.abs_diff(at)
    }

    /// Moves the gap towards `at` by at most `most` bytes.
    pub(crate) fn near(&mut self, at: usize, most: usize) {
        let to = at.clamp(self.gap.start.saturating_sub(most), self.gap.start.saturating_add(most)).min(self.len());
        let to = self.floor(to);
        self.move_gap(to);
    }
}

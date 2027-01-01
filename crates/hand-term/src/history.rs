//! Scrollback: rows that left the screen, packed into a byte ring.
//!
//! Each record is one row at the present width:
//!
//! ```text
//! u16  payload length (bits 0-11), wrapped (bit 12), wide characters (bit 13)
//! ...  payload
//! u8   columns
//! u16  the first field again, for walking back
//! ```
//!
//! The payload is UTF-8 in which bytes that UTF-8 never uses carry the rest:
//! `F8 s` sets the style, `F9 n` is a run of n unwritten positions and `FA n`
//! a run of n spaces. A row starts plain. So a typical line of a shell session
//! costs its text plus five to nine bytes.
//!
//! When the width changes, the whole ring is wrapped anew, see
//! [`History::rewrap`]. That keeps everything else simple: row `n` is record
//! `n`.

use core::cell::Cell as Shared;

use crate::cell::{Cell, MAX_COLS, ROW_MARKS, Row, Style};
use crate::width::width;

const OVERHEAD: usize = 5;
const LEN: u16 = 0x0fff;
const WRAPPED: u16 = 0x1000;
const WIDE: u16 = 0x2000;

const SET_STYLE: u8 = 0xf8;
const UNWRITTEN: u8 = 0xf9;
const SPACES: u8 = 0xfa;

/// The longest payload: every cell with a character of four bytes and a style
/// of its own, and all marks.
const PAYLOAD_MAX: usize = MAX_COLS * 6 + ROW_MARKS * 4;
const _: () = assert!(PAYLOAD_MAX <= LEN as usize);

/// Largest record, for callers that size the ring.
pub const RECORD_MAX: usize = PAYLOAD_MAX + OVERHEAD;

pub(crate) struct History<'a> {
    buf: &'a mut [u8],
    /// Position of the oldest record.
    tail: usize,
    used: usize,
    rows: usize,
    /// Rows dropped since the start, so that rows keep their number.
    dropped: u64,
    /// Where row `.0` starts, to find its neighbours quickly.
    hint: Shared<(usize, usize)>,
}

/// Where the cursor's position went when the lines were wrapped anew.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct Anchor {
    /// Row, counted from the newest (0) before and from the oldest after.
    pub row: usize,
    pub col: usize,
}

struct Header {
    len: usize,
    cols: usize,
    wrapped: bool,
    wide: bool,
}

impl<'a> History<'a> {
    pub fn new(buf: &'a mut [u8]) -> Self {
        History { buf, tail: 0, used: 0, rows: 0, dropped: 0, hint: Shared::new((0, 0)) }
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub fn used(&self) -> usize {
        self.used
    }

    pub fn clear(&mut self) {
        self.dropped += self.rows as u64;
        (self.tail, self.used, self.rows) = (0, 0, 0);
        self.hint.set((0, 0));
    }

    /// Overwrites what lies in the memory, once it is cleared.
    pub fn wipe(&mut self) {
        self.buf.fill(0);
    }

    pub fn lend(&mut self) -> &mut [u8] {
        self.clear();
        self.buf
    }

    pub fn lent(&self) -> &[u8] {
        self.buf
    }

    /// Position `by` bytes after `at`; both at most the ring's size.
    fn after(&self, at: usize, by: usize) -> usize {
        let p = at + by;
        if p >= self.buf.len() { p - self.buf.len() } else { p }
    }

    fn before(&self, at: usize, by: usize) -> usize {
        if at >= by { at - by } else { at + self.buf.len() - by }
    }

    fn u16_at(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.buf[at], self.buf[self.after(at, 1)]])
    }

    fn header(&self, start: usize) -> Header {
        let h = self.u16_at(start);
        let len = (h & LEN) as usize;
        let cols = self.buf[self.after(start, 2 + len)] as usize;
        Header { len, cols, wrapped: h & WRAPPED != 0, wide: h & WIDE != 0 }
    }

    /// Start of the record that ends before `end`.
    fn previous(&self, end: usize) -> usize {
        let h = self.u16_at(self.before(end, 2));
        self.before(end, (h & LEN) as usize + OVERHEAD)
    }

    fn head(&self) -> usize {
        self.after(self.tail, self.used)
    }

    fn drop_oldest(&mut self) {
        if self.rows == 0 {
            return;
        }
        let size = self.header(self.tail).len + OVERHEAD;
        self.tail = self.after(self.tail, size);
        self.used -= size;
        self.rows -= 1;
        self.dropped += 1;
        // The hint counts from the oldest row.
        let (row, at) = self.hint.get();
        self.hint.set(if row == 0 { (0, self.tail) } else { (row - 1, at) });
    }

    /// Append a row, dropping the oldest ones as needed. False if the ring is
    /// too small for this row at all.
    pub fn push(&mut self, row: &Row) -> bool {
        let mut p = Packer { buf: [0; _], len: 0, wide: false };
        p.pack(row);
        let size = p.len + OVERHEAD;
        if size > self.buf.len() {
            return false;
        }
        while self.used + size > self.buf.len() {
            self.drop_oldest();
        }
        let mut at = self.head();
        if self.rows == 0 {
            self.hint.set((0, at));
        }
        let h = p.len as u16 | if row.wrapped { WRAPPED } else { 0 } | if p.wide { WIDE } else { 0 };
        let [lo, hi] = h.to_le_bytes();
        for part in [&[lo, hi][..], &p.buf[..p.len], &[row.len as u8, lo, hi]] {
            let (first, second) = part.split_at(part.len().min(self.buf.len() - at));
            self.buf[at..at + first.len()].copy_from_slice(first);
            self.buf[..second.len()].copy_from_slice(second);
            at = self.after(at, part.len());
        }
        self.used += size;
        self.rows += 1;
        true
    }

    /// Take the newest row.
    pub fn pop(&mut self, row: &mut Row) -> bool {
        if self.rows == 0 {
            return false;
        }
        let start = self.previous(self.head());
        self.unpack(start, row);
        self.used -= self.header(start).len + OVERHEAD;
        self.rows -= 1;
        if self.hint.get().0 >= self.rows {
            self.hint.set((0, self.tail));
        }
        true
    }

    /// Read row `n`, counted from the oldest.
    pub fn read(&self, n: usize, row: &mut Row) -> bool {
        if n >= self.rows {
            return false;
        }
        let (mut i, mut at) = self.hint.get();
        // Start from the nearest known row: the hint, the oldest or the newest.
        if n < i.abs_diff(n) {
            (i, at) = (0, self.tail);
        }
        if self.rows - n < i.abs_diff(n) {
            (i, at) = (self.rows, self.head());
        }
        while i < n {
            at = self.after(at, self.header(at).len + OVERHEAD);
            i += 1;
        }
        while i > n {
            at = self.previous(at);
            i -= 1;
        }
        self.hint.set((n, at));
        self.unpack(at, row);
        true
    }

    fn unpack(&self, start: usize, row: &mut Row) {
        let h = self.header(start);
        row.clear();
        row.wrapped = h.wrapped;
        let mut at = self.after(start, 2);
        let mut left = h.len;
        let mut style = Style::PLAIN;
        let mut next = || {
            let b = self.buf[at];
            at = self.after(at, 1);
            b
        };
        while left > 0 {
            let b = next();
            match b {
                SET_STYLE => {
                    style = Style(next());
                    left = left.saturating_sub(2);
                }
                UNWRITTEN | SPACES => {
                    let cell = if b == SPACES { Cell::new(' ', style) } else { Cell::blank(style) };
                    for _ in 0..next() {
                        row.push(cell);
                    }
                    left = left.saturating_sub(2);
                }
                0..0x80 => {
                    row.push(Cell::new(b as char, style));
                    left -= 1;
                }
                _ => {
                    let n = (b.leading_ones() as usize).clamp(2, 4);
                    let mut code = b as u32 & (0x7f >> n);
                    for _ in 1..n {
                        code = code << 6 | next() as u32 & 0x3f;
                    }
                    left = left.saturating_sub(n);
                    let ch = char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER);
                    match width(ch) {
                        Some(0) if row.len > 0 => {
                            let col = row.len - 1;
                            row.push_mark(if row.cells[col].is_spacer() { col - 1 } else { col }, ch);
                        }
                        Some(2) => {
                            row.push(Cell::new(ch, style).wide());
                            row.push(Cell::spacer(style));
                        }
                        _ => row.push(Cell::new(ch, style)),
                    }
                }
            }
        }
    }

    /// Wrap all lines for `cols` columns. `anchors` are positions that move
    /// with their text; their rows count from the newest before and from the
    /// oldest after. What no longer fits is dropped from the old end.
    pub fn rewrap(&mut self, cols: usize, anchors: &mut [Anchor]) {
        self.make_room(cols);
        let rows = self.rows;
        let mut from = Row::new();
        let mut to = Row::new();
        let mut done = 0;
        let mut found = [false; 4];
        for i in 0..rows {
            self.unpack(self.tail, &mut from);
            let size = self.header(self.tail).len + OVERHEAD;
            self.tail = self.after(self.tail, size);
            self.used -= size;
            let newest = rows - 1 - i;
            for col in 0..from.len {
                let cell = from.cells[col];
                let needs = if cell.is_wide() { 2 } else { 1 };
                if to.len + needs > cols && !cell.is_spacer() {
                    to.wrapped = true;
                    self.append(&to);
                    to.clear();
                    done += 1;
                }
                for (a, f) in anchors.iter_mut().zip(&mut found) {
                    if !*f && (a.row, a.col) == (newest, col) {
                        (*a, *f) = (Anchor { row: done, col: to.len }, true);
                    }
                }
                to.push(cell);
                for m in from.marks(col) {
                    to.push_mark(to.len - 1, m);
                }
            }
            for (a, f) in anchors.iter_mut().zip(&mut found) {
                if !*f && a.row == newest {
                    (*a, *f) = (Anchor { row: done, col: to.len + (a.col - from.len) }, true);
                }
            }
            if !from.wrapped {
                self.append(&to);
                to.clear();
                done += 1;
            }
        }
        if to.len > 0 {
            // The newest line was still open.
            to.wrapped = true;
            self.append(&to);
            done += 1;
        }
        self.rows = done;
        for (a, f) in anchors.iter_mut().zip(found) {
            if !f {
                *a = Anchor::default();
            }
        }
        self.hint.set((0, self.tail));
    }

    /// Append during a rewrap, where old and new records share the ring and
    /// `rows` still counts the old ones.
    fn append(&mut self, row: &Row) {
        // `make_room` saw to it that nothing has to be dropped.
        debug_assert!(self.used + RECORD_MAX <= self.buf.len());
        let rows = core::mem::replace(&mut self.rows, 0);
        self.push(row);
        self.rows = rows;
    }

    /// Drop the oldest rows until the rest fits when wrapped for `cols`.
    fn make_room(&mut self, cols: usize) {
        // A split can repeat a style and break a run: two bytes each.
        const SPLIT: usize = 4;
        let mut end = self.head();
        let mut left = self.rows;
        let (mut total, mut keep) = (0, 0);
        // One line at a time, from the newest.
        while left > 0 {
            let (mut payload, mut old, mut cells, mut wide, mut n) = (0, 0, 0, false, 0);
            loop {
                let start = self.previous(end);
                let h = self.header(start);
                payload += h.len;
                old += h.len + OVERHEAD;
                cells += h.cols;
                wide |= h.wide;
                n += 1;
                end = start;
                let open = left > n && self.header(self.previous(start)).wrapped;
                let rows = (cells / if wide { cols - 1 } else { cols }) + 1;
                let new = payload + rows * OVERHEAD + (rows - 1) * SPLIT;
                // Halfway through, a line can need its old and its new size.
                if total + new.max(old) + RECORD_MAX > self.buf.len() {
                    // Cut inside the line if it is all there is.
                    if total == 0 {
                        keep = n - 1;
                    }
                    while self.rows > keep {
                        self.drop_oldest();
                    }
                    return;
                }
                if !open {
                    total += new.max(old);
                    break;
                }
            }
            left -= n;
            keep += n;
        }
    }
}

/// A row being packed.
struct Packer {
    buf: [u8; PAYLOAD_MAX],
    len: usize,
    wide: bool,
}

impl Packer {
    fn byte(&mut self, b: u8) {
        // The size is that of the worst row.
        if let Some(to) = self.buf.get_mut(self.len) {
            *to = b;
            self.len += 1;
        }
    }

    fn char(&mut self, ch: char) {
        ch.encode_utf8(&mut [0; 4]).bytes().for_each(|b| self.byte(b));
    }

    fn pack(&mut self, row: &Row) {
        let cells = row.cells();
        let marked = row.has_marks();
        let mut style = Style::PLAIN;
        let mut i = 0;
        while i < cells.len() {
            let c = cells[i];
            if c.is_spacer() {
                i += 1;
                continue;
            }
            if c.style() != style {
                style = c.style();
                self.byte(SET_STYLE);
                self.byte(style.0);
            }
            let blank = match c.written() {
                None => Some(UNWRITTEN),
                Some(' ') if !marked => Some(SPACES),
                Some(ch) => {
                    self.char(ch);
                    None
                }
            };
            if let Some(kind) = blank {
                let run = cells[i..].iter().take_while(|&&d| d == c).count();
                if kind == SPACES && run <= 2 {
                    (0..run).for_each(|_| self.byte(b' '));
                } else {
                    self.byte(kind);
                    self.byte(run as u8);
                }
                i += run;
                continue;
            }
            self.wide |= c.is_wide();
            if marked {
                row.marks(i).for_each(|m| self.char(m));
            }
            i += 1;
        }
    }
}

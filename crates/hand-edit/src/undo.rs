//! Steps to undo and redo, packed into one buffer. The oldest are forgotten
//! when it is full.
//!
//! A record is one replacement, and a step is one or more of them:
//!
//! ```text
//! u8   1: first of its step
//! u24  where, bytes removed, bytes put there
//! u24  anchor and caret before the step and after it (first record only)
//! ...  the removed bytes, then the new ones
//! u24  size of the whole record, for walking back
//! ```

use core::ops::Range;

/// Anchor and caret.
pub type Spot = (usize, usize);

const PLAIN: usize = 10;
const FIRST: usize = PLAIN + 12;
const TAIL: usize = 3;

pub(crate) struct Journal<'m> {
    buf: &'m mut [u8],
    /// Records before this are done, those after it are undone.
    top: usize,
    end: usize,
    /// The first record of the newest step.
    step: usize,
    /// `top` when the text was saved, if that can still be reached.
    saved: Option<usize>,
    /// The step under way did not fit: no part of it is kept.
    lost: bool,
}

/// A record that was read.
#[derive(Clone, Debug)]
pub(crate) struct Record {
    pub at: usize,
    pub first: bool,
    pub old: Range<usize>,
    pub new: Range<usize>,
    pub before: Spot,
    pub after: Spot,
}

fn put(buf: &mut [u8], at: usize, v: usize) {
    if let Some(b) = buf.get_mut(at..at + 3) {
        b.copy_from_slice(&(v as u32).to_le_bytes()[..3]);
    }
}

fn get(buf: &[u8], at: usize) -> usize {
    buf.get(at..at + 3).map_or(0, |b| usize::from(b[0]) | usize::from(b[1]) << 8 | usize::from(b[2]) << 16)
}

impl<'m> Journal<'m> {
    pub fn new(buf: &'m mut [u8]) -> Self {
        let size = buf.len().min(crate::text::TEXT_MAX);
        Journal { buf: &mut buf[..size], top: 0, end: 0, step: 0, saved: Some(0), lost: false }
    }

    /// Forgets everything; the text as it is counts as saved or not.
    pub fn clear(&mut self, saved: bool) {
        (self.top, self.end, self.step, self.lost) = (0, 0, 0, false);
        self.saved = saved.then_some(0);
    }

    pub fn is_saved(&self) -> bool {
        self.saved == Some(self.top) && !self.lost
    }

    pub fn set_saved(&mut self) {
        self.saved = Some(self.top);
        self.lost = false;
    }

    pub fn can_undo(&self) -> bool {
        self.top > 0
    }

    pub fn can_redo(&self) -> bool {
        self.end > self.top
    }

    pub fn bytes(&self, r: Range<usize>) -> &[u8] {
        self.buf.get(r).unwrap_or(&[])
    }

    fn read(&self, at: usize) -> Record {
        let first = self.buf.get(at) == Some(&1);
        let n = |i: usize| get(self.buf, at + 1 + 3 * i);
        let body = at + if first { FIRST } else { PLAIN };
        let (old, new) = (body..body + n(1), body + n(1)..body + n(1) + n(2));
        let (before, after) = if first { ((n(3), n(4)), (n(5), n(6))) } else { ((0, 0), (0, 0)) };
        Record { at: n(0), first, old, new, before, after }
    }

    /// Makes room for `size` bytes at the top. False, and nothing is left, if
    /// they can never fit.
    fn room(&mut self, size: usize, first: bool) -> bool {
        // What was undone is replaced by the new change.
        self.end = self.top;
        if self.saved.is_some_and(|s| s > self.top) {
            self.saved = None;
        }
        let over = (self.top + size).saturating_sub(self.buf.len());
        if over == 0 {
            return true;
        }
        // A quarter at once, so that this does not happen at every key.
        let want = over.max(self.buf.len() / 4);
        let last = if first { self.top } else { self.step };
        let mut cut = 0;
        while cut < last && (cut < want || !self.read(cut).first) {
            cut = self.read(cut).new.end + TAIL;
        }
        // Whole steps only, and never the one that is being made.
        if cut < over {
            self.clear(false);
            return false;
        }
        self.buf.copy_within(cut..self.top, 0);
        self.top -= cut;
        self.step = self.step.saturating_sub(cut);
        self.end = self.top;
        self.saved = self.saved.and_then(|s| s.checked_sub(cut));
        true
    }

    /// Adds a replacement: a new step if `spot` says where the caret was.
    pub fn push(&mut self, spot: Option<Spot>, at: usize, old: [&[u8]; 2], new: &[u8]) {
        let first = spot.is_some();
        if first {
            self.lost = false;
        } else if self.lost {
            return;
        }
        let old_len = old[0].len() + old[1].len();
        let head = if first { FIRST } else { PLAIN };
        let size = head + old_len + new.len() + TAIL;
        if !self.room(size, first) {
            self.lost = true;
            return;
        }
        let from = self.top;
        self.buf[from] = first as u8;
        for (i, v) in [at, old_len, new.len()].into_iter().enumerate() {
            put(self.buf, from + 1 + 3 * i, v);
        }
        if let Some((anchor, caret)) = spot {
            self.step = from;
            put(self.buf, from + 10, anchor);
            put(self.buf, from + 13, caret);
        }
        let mut to = from + head;
        for part in [old[0], old[1], new] {
            self.buf[to..to + part.len()].copy_from_slice(part);
            to += part.len();
        }
        put(self.buf, to, size);
        self.top = from + size;
        self.end = self.top;
    }

    /// Makes the newest record longer, if this replacement goes on where it
    /// ended: typing, or deleting to the left or to the right.
    pub fn extend(&mut self, r: &Range<usize>, old: [&[u8]; 2], new: &[u8]) -> bool {
        if self.lost || self.top == 0 || self.end != self.top || self.saved == Some(self.top) {
            return false;
        }
        let size = get(self.buf, self.top - TAIL);
        let from = self.top - size;
        let last = self.read(from);
        let (at, field, more) = if r.is_empty() && r.start == last.at + last.new.len() {
            (last.new.end, 2, [new, &[]])
        } else if new.is_empty() && last.new.is_empty() && r.end == last.at {
            put(self.buf, from + 1, r.start);
            (last.old.start, 1, old)
        } else if new.is_empty() && last.new.is_empty() && r.start == last.at {
            (last.old.end, 1, old)
        } else {
            return false;
        };
        let n = more[0].len() + more[1].len();
        // Every byte added to a long record would move all of it.
        if self.top + n > self.buf.len() || size > 512 {
            put(self.buf, from + 1, last.at);
            return false;
        }
        self.buf.copy_within(at..self.top, at + n);
        self.buf[at..at + more[0].len()].copy_from_slice(more[0]);
        self.buf[at + more[0].len()..at + n].copy_from_slice(more[1]);
        let len = get(self.buf, from + 1 + 3 * field);
        put(self.buf, from + 1 + 3 * field, len + n);
        self.top += n;
        self.end = self.top;
        put(self.buf, self.top - TAIL, size + n);
        true
    }

    /// Notes where the caret is after the newest step.
    pub fn settle(&mut self, (anchor, caret): Spot) {
        if !self.lost && self.top > 0 && self.end == self.top {
            put(self.buf, self.step + 16, anchor);
            put(self.buf, self.step + 19, caret);
        }
    }

    /// Steps back over one record.
    pub fn back(&mut self) -> Option<Record> {
        if self.top == 0 {
            return None;
        }
        self.top -= get(self.buf, self.top - TAIL).clamp(1, self.top);
        self.step = self.top;
        Some(self.read(self.top))
    }

    /// Steps forward over one record. `within`: only if it belongs to the
    /// step of the one before.
    pub fn forward(&mut self, within: bool) -> Option<Record> {
        if self.top >= self.end {
            return None;
        }
        let r = self.read(self.top);
        if within && r.first {
            return None;
        }
        if r.first {
            self.step = self.top;
        }
        self.top = r.new.end + TAIL;
        Some(r)
    }
}

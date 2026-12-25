//! Changes that are not on the card yet, for [`project`](crate::project).
//!
//! A record is `u24` where, removed and added bytes, then the added ones.

pub(crate) const HEAD: usize = 9;

pub(crate) struct Log<'m> {
    buf: &'m mut [u8],
    len: usize,
    /// Start of the newest record.
    last: Option<usize>,
    /// Something did not fit: only the whole text will do.
    pub lost: bool,
}

pub(crate) fn number(b: &[u8]) -> usize {
    b.iter().take(3).rev().fold(0, |n, &b| n << 8 | usize::from(b))
}

impl<'m> Log<'m> {
    pub fn new(buf: &'m mut [u8]) -> Self {
        Log { buf, len: 0, last: None, lost: false }
    }

    pub fn clear(&mut self) {
        (self.len, self.last, self.lost) = (0, None, false);
    }

    pub fn bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    pub fn add(&mut self, at: usize, old: usize, new: &str) {
        if self.lost {
            return;
        }
        let new = new.as_bytes();
        if let Some(r) = self.last {
            let n = |i: usize| number(&self.buf[r + 3 * i..]);
            let (from, removed, added) = (n(0), n(1), n(2));
            if old == 0 && at == from + added && self.len + new.len() <= self.buf.len() {
                self.buf[self.len..self.len + new.len()].copy_from_slice(new);
                self.len += new.len();
                return self.set(r, 2, added + new.len());
            }
            if added == 0 && new.is_empty() && (at + old == from || at == from) {
                self.set(r, 0, at);
                return self.set(r, 1, removed + old);
            }
        }
        let size = HEAD + new.len();
        if self.len + size > self.buf.len() {
            self.clear();
            self.lost = true;
            return;
        }
        let r = self.len;
        self.last = Some(r);
        self.len += size;
        self.set(r, 0, at);
        self.set(r, 1, old);
        self.set(r, 2, new.len());
        self.buf[r + HEAD..r + size].copy_from_slice(new);
    }

    fn set(&mut self, record: usize, field: usize, v: usize) {
        let at = record + 3 * field;
        self.buf[at..at + 3].copy_from_slice(&(v as u32).to_le_bytes()[..3]);
    }
}

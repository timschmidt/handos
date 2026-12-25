//! Writing and reading the fields of a message.
//!
//! Everything is little-endian and packed. A text is its length in two bytes
//! and then UTF-8. The writer remembers that it ran out of room, so only the
//! end has to be checked; the reader gives `None` for anything that does not
//! fit, and never panics.

/// Puts fields into a buffer.
#[derive(Debug)]
pub struct Writer<'a> {
    buf: &'a mut [u8],
    len: usize,
    full: bool,
}

macro_rules! numbers {
    ($($name:ident: $ty:ty),*) => {
        $(pub fn $name(&mut self, v: $ty) -> &mut Self {
            self.raw(&v.to_le_bytes())
        })*
    };
}

impl<'a> Writer<'a> {
    pub fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, len: 0, full: false }
    }

    numbers!(u8: u8, u16: u16, u32: u32, u64: u64, i16: i16, i32: i32, i64: i64, f64: f64);

    /// Bytes as they are, without a length.
    pub fn raw(&mut self, b: &[u8]) -> &mut Self {
        match self.buf.get_mut(self.len..self.len + b.len()) {
            Some(room) if !self.full => {
                room.copy_from_slice(b);
                self.len += b.len();
            }
            _ => self.full = true,
        }
        self
    }

    pub fn bool(&mut self, v: bool) -> &mut Self {
        self.u8(v.into())
    }

    /// A length and as many bytes.
    pub fn bytes(&mut self, b: &[u8]) -> &mut Self {
        let Ok(n) = u16::try_from(b.len()) else {
            self.full = true;
            return self;
        };
        self.u16(n).raw(b)
    }

    pub fn text(&mut self, s: &str) -> &mut Self {
        self.bytes(s.as_bytes())
    }

    /// A text of at most `most` bytes: a longer one is cut between letters.
    pub fn text_cut(&mut self, s: &str, most: usize) -> &mut Self {
        self.text(cut(s, most))
    }

    /// Where the next field goes.
    #[must_use]
    pub fn at(&self) -> usize {
        self.len
    }

    /// Goes back to an earlier [`Writer::at`], also after running full.
    pub fn back_to(&mut self, at: usize) {
        self.len = at.min(self.len);
        self.full = false;
    }

    /// Undoes [`Writer::back_to`], after a field of the same size was written
    /// in the middle.
    pub fn forward_to(&mut self, at: usize) {
        self.len = at.clamp(self.len, self.buf.len());
    }

    /// Changes a number written before with [`Writer::u16`].
    pub fn set_u16(&mut self, at: usize, v: u16) {
        if let Some(b) = self.buf.get_mut(at..at + 2)
            && at + 2 <= self.len
        {
            b.copy_from_slice(&v.to_le_bytes());
        }
    }

    /// Writes something whose length comes first.
    pub fn sized(&mut self, f: impl FnOnce(&mut Self)) -> &mut Self {
        let at = self.len;
        self.u16(0);
        f(self);
        match u16::try_from(self.len.saturating_sub(at + 2)) {
            Ok(n) => self.set_u16(at, n),
            Err(_) => self.full = true,
        }
        self
    }

    #[must_use]
    pub fn is_full(&self) -> bool {
        self.full
    }

    /// Bytes left.
    #[must_use]
    pub fn room(&self) -> usize {
        self.buf.len() - self.len
    }

    /// What was written, unless it did not fit.
    #[must_use]
    pub fn done(&self) -> Option<&[u8]> {
        if self.full { None } else { self.buf.get(..self.len) }
    }
}

/// The start of `s`, at most `most` bytes, ending between two letters.
#[must_use]
pub fn cut(s: &str, most: usize) -> &str {
    let mut n = most.min(s.len());
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    s.get(..n).unwrap_or("")
}

/// Takes fields out of a message.
#[derive(Clone, Copy, Debug, Default)]
pub struct Reader<'a> {
    buf: &'a [u8],
}

macro_rules! read_numbers {
    ($($name:ident: $ty:ty),*) => {
        $(pub fn $name(&mut self) -> Option<$ty> {
            let (head, rest) = self.buf.split_first_chunk()?;
            self.buf = rest;
            Some(<$ty>::from_le_bytes(*head))
        })*
    };
}

impl<'a> Reader<'a> {
    #[must_use]
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf }
    }

    read_numbers!(u8: u8, u16: u16, u32: u32, u64: u64, i16: i16, i32: i32, i64: i64, f64: f64);

    pub fn raw(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.buf.split_at_checked(n)?;
        self.buf = rest;
        Some(head)
    }

    /// Only 0 and 1 are allowed.
    pub fn bool(&mut self) -> Option<bool> {
        match self.u8()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    pub fn bytes(&mut self) -> Option<&'a [u8]> {
        let n = self.u16()?;
        self.raw(n.into())
    }

    pub fn text(&mut self) -> Option<&'a str> {
        core::str::from_utf8(self.bytes()?).ok()
    }

    /// What was not read yet.
    #[must_use]
    pub fn rest(&self) -> &'a [u8] {
        self.buf
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
}

/// A short text without allocation. What does not fit is cut off.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Text<const N: usize> {
    buf: [u8; N],
    len: u16,
}

impl<const N: usize> Text<N> {
    #[must_use]
    pub fn new(s: &str) -> Self {
        let mut t = Self::default();
        t.push(s);
        t
    }

    pub fn push(&mut self, s: &str) {
        let at = usize::from(self.len);
        let s = cut(s, N.min(usize::from(u16::MAX)) - at);
        if let Some(room) = self.buf.get_mut(at..at + s.len()) {
            room.copy_from_slice(s.as_bytes());
            self.len += s.len() as u16;
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.buf.get(..self.len.into()).and_then(|b| core::str::from_utf8(b).ok()).unwrap_or("")
    }
}

impl<const N: usize> Default for Text<N> {
    fn default() -> Self {
        Self { buf: [0; N], len: 0 }
    }
}

impl<const N: usize> core::ops::Deref for Text<N> {
    type Target = str;
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl<const N: usize> From<&str> for Text<N> {
    fn from(s: &str) -> Self {
        Self::new(s)
    }
}

impl<const N: usize> core::fmt::Write for Text<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.push(s);
        Ok(())
    }
}

impl<const N: usize> core::fmt::Debug for Text<N> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.as_str().fmt(f)
    }
}

impl<const N: usize> core::fmt::Display for Text<N> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.as_str().fmt(f)
    }
}

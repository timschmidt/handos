//! The byte form of record contents: a version byte, then fields of tag,
//! length and value. A reader skips tags it does not know, so newer data
//! stays readable by older code and the other way round. Numbers are
//! variable-length, seven bits at a time, lowest first.

/// The space given does not hold the result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoSpace;

/// Appends to a caller's buffer.
pub struct Out<'b> {
    buf: &'b mut [u8],
    len: usize,
}

pub fn zigzag(v: i32) -> u32 {
    ((v << 1) ^ (v >> 31)) as u32
}

pub fn unzigzag(v: u32) -> i32 {
    (v >> 1) as i32 ^ -((v & 1) as i32)
}

impl<'b> Out<'b> {
    pub fn new(buf: &'b mut [u8]) -> Self {
        Out { buf, len: 0 }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn left(&self) -> usize {
        self.buf.len() - self.len
    }

    pub fn finish(self) -> &'b [u8] {
        self.buf.get(..self.len).unwrap_or(&[])
    }

    pub fn bytes(&mut self, b: &[u8]) -> Result<(), NoSpace> {
        let to = self.buf.get_mut(self.len..self.len + b.len()).ok_or(NoSpace)?;
        to.copy_from_slice(b);
        self.len += b.len();
        Ok(())
    }

    pub fn byte(&mut self, b: u8) -> Result<(), NoSpace> {
        self.bytes(&[b])
    }

    pub fn uint(&mut self, mut v: u32) -> Result<(), NoSpace> {
        while v >= 0x80 {
            self.byte(v as u8 | 0x80)?;
            v >>= 7;
        }
        self.byte(v as u8)
    }

    pub fn int(&mut self, v: i32) -> Result<(), NoSpace> {
        self.uint(zigzag(v))
    }

    /// A field with text or bytes; nothing is written for an empty one.
    pub fn field(&mut self, tag: u8, b: &[u8]) -> Result<(), NoSpace> {
        if b.is_empty() {
            return Ok(());
        }
        self.byte(tag)?;
        self.uint(b.len() as u32)?;
        self.bytes(b)
    }

    /// A short field whose bytes `f` writes. Its length must stay below 128.
    pub fn small(&mut self, tag: u8, f: impl FnOnce(&mut Self) -> Result<(), NoSpace>) -> Result<(), NoSpace> {
        self.bytes(&[tag, 0])?;
        let start = self.len;
        f(self)?;
        let n = self.len - start;
        if n >= 0x80 {
            return Err(NoSpace);
        }
        if let Some(b) = self.buf.get_mut(start - 1) {
            *b = n as u8;
        }
        Ok(())
    }
}

/// So that a file can be written into a buffer.
impl core::fmt::Write for Out<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.bytes(s.as_bytes()).map_err(|NoSpace| core::fmt::Error)
    }
}

/// Reads what [`Out`] wrote. Every read ends in `None` at the end of the data.
#[derive(Clone, Copy, Debug)]
pub struct In<'a>(pub &'a [u8]);

impl<'a> In<'a> {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn byte(&mut self) -> Option<u8> {
        let (&b, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(b)
    }

    pub fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let (b, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(b)
    }

    pub fn uint(&mut self) -> Option<u32> {
        let mut v = 0u32;
        for shift in (0..35).step_by(7) {
            let b = self.byte()?;
            v |= u32::from(b & 0x7f).checked_shl(shift)?;
            if b < 0x80 {
                return Some(v);
            }
        }
        None
    }

    pub fn int(&mut self) -> Option<i32> {
        self.uint().map(unzigzag)
    }

    /// The next field. A field cut short by the end of the data is given as
    /// far as it goes: list screens read only the start of long records.
    pub fn field(&mut self) -> Option<(u8, &'a [u8])> {
        let tag = self.byte()?;
        let n = self.uint()? as usize;
        let n = n.min(self.0.len());
        Some((tag, self.bytes(n)?))
    }
}

/// Text from bytes; anything after the first bad byte is left out. A cut in
/// the middle of a character is the normal case.
pub fn text(b: &[u8]) -> &str {
    match core::str::from_utf8(b) {
        Ok(s) => s,
        Err(e) => b.get(..e.valid_up_to()).and_then(|b| core::str::from_utf8(b).ok()).unwrap_or(""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        let mut b = [0; 16];
        for v in [0, 1, 127, 128, 16_383, 16_384, 0x7fff_ffff, u32::MAX] {
            let mut o = Out::new(&mut b);
            o.uint(v).unwrap();
            o.int(unzigzag(v)).unwrap();
            let mut i = In(o.finish());
            assert_eq!((i.uint(), i.int(), i.is_empty()), (Some(v), Some(unzigzag(v)), true));
        }
        assert_eq!(In(&[0xff; 9]).uint(), None);
        assert_eq!((zigzag(-1), zigzag(1), unzigzag(zigzag(i32::MIN))), (1, 2, i32::MIN));
    }

    #[test]
    fn fields() {
        let mut b = [0; 9];
        let mut o = Out::new(&mut b);
        o.field(1, b"abc").unwrap();
        o.field(2, b"").unwrap();
        o.small(3, |o| o.uint(5)).unwrap();
        assert_eq!(o.field(4, b"x"), Err(NoSpace));
        let mut i = In(o.finish());
        assert_eq!((i.field(), i.field()), (Some((1, &b"abc"[..])), Some((3, &[5][..]))));
        assert_eq!(In(&[1, 9, b'x']).field(), Some((1, &b"x"[..])));
        assert_eq!(text("aé".as_bytes().split_last().unwrap().1), "a");
    }
}

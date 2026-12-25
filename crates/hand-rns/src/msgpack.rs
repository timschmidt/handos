//! The part of MessagePack these protocols use.

use crate::Error;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value<'a> {
    Nil,
    Bool(bool),
    Int(i64),
    /// Above the range of `i64`.
    Big(u64),
    Float(f64),
    Str(&'a [u8]),
    Bin(&'a [u8]),
    /// Followed by that many values.
    Array(u32),
    /// Followed by that many pairs of values.
    Map(u32),
    Ext(i8, &'a [u8]),
}

impl<'a> Value<'a> {
    /// Text or bytes: senders use either for the same field.
    pub fn bytes(self) -> Option<&'a [u8]> {
        match self {
            Self::Str(b) | Self::Bin(b) => Some(b),
            _ => None,
        }
    }

    pub fn number(self) -> Option<f64> {
        match self {
            Self::Float(f) => Some(f),
            Self::Int(i) => Some(i as f64),
            Self::Big(u) => Some(u as f64),
            _ => None,
        }
    }
}

/// Reads one value after another.
#[derive(Clone, Copy, Debug)]
pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let (head, rest) = self.0.split_at_checked(n).ok_or(Error::Malformed)?;
        self.0 = rest;
        Ok(head)
    }

    fn uint(&mut self, n: usize) -> Result<u64, Error> {
        Ok(self.take(n)?.iter().fold(0, |v, &b| v << 8 | u64::from(b)))
    }

    /// The next value. Arrays and maps only say how many values follow.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Value<'a>, Error> {
        let sized = |r: &mut Self, n: usize| {
            let len = r.uint(n)? as usize;
            r.take(len)
        };
        let tag = self.uint(1)? as u8;
        Ok(match tag {
            0..=0x7f => Value::Int(tag.into()),
            0x80..=0x8f => Value::Map((tag & 15).into()),
            0x90..=0x9f => Value::Array((tag & 15).into()),
            0xa0..=0xbf => Value::Str(self.take((tag & 31).into())?),
            0xc0 => Value::Nil,
            0xc1 => return Err(Error::Malformed),
            0xc2 | 0xc3 => Value::Bool(tag == 0xc3),
            0xc4..=0xc6 => Value::Bin(sized(self, 1 << (tag - 0xc4))?),
            0xc7..=0xc9 => {
                let len = self.uint(1 << (tag - 0xc7))? as usize;
                let kind = self.uint(1)? as i8;
                Value::Ext(kind, self.take(len)?)
            }
            0xca => Value::Float(f32::from_bits(self.uint(4)? as u32).into()),
            0xcb => Value::Float(f64::from_bits(self.uint(8)?)),
            0xcc..=0xcf => {
                let v = self.uint(1 << (tag - 0xcc))?;
                i64::try_from(v).map_or(Value::Big(v), Value::Int)
            }
            0xd0 => Value::Int((self.uint(1)? as i8).into()),
            0xd1 => Value::Int((self.uint(2)? as i16).into()),
            0xd2 => Value::Int((self.uint(4)? as i32).into()),
            0xd3 => Value::Int(self.uint(8)? as i64),
            0xd4..=0xd8 => {
                let kind = self.uint(1)? as i8;
                Value::Ext(kind, self.take(1 << (tag - 0xd4))?)
            }
            0xd9..=0xdb => Value::Str(sized(self, 1 << (tag - 0xd9))?),
            0xdc => Value::Array(self.uint(2)? as u32),
            0xdd => Value::Array(self.uint(4)? as u32),
            0xde => Value::Map(self.uint(2)? as u32),
            0xdf => Value::Map(self.uint(4)? as u32),
            0xe0..=0xff => Value::Int((tag as i8).into()),
        })
    }

    /// Steps over one value with everything in it and returns its bytes.
    pub fn skip(&mut self) -> Result<&'a [u8], Error> {
        let start = self.0;
        // Values still to come. Counting instead of recursion: depth costs no stack.
        let mut left = 1u64;
        while left > 0 {
            left -= 1;
            left += match self.next()? {
                Value::Array(n) => n.into(),
                Value::Map(n) => 2 * u64::from(n),
                _ => 0,
            };
        }
        Ok(&start[..start.len() - self.0.len()])
    }

    pub fn array(&mut self) -> Result<u32, Error> {
        if let Value::Array(n) = self.next()? { Ok(n) } else { Err(Error::Malformed) }
    }

    pub fn map(&mut self) -> Result<u32, Error> {
        if let Value::Map(n) = self.next()? { Ok(n) } else { Err(Error::Malformed) }
    }

    pub fn bytes(&mut self) -> Result<&'a [u8], Error> {
        self.next()?.bytes().ok_or(Error::Malformed)
    }
}

/// Writes into a fixed buffer. After an overflow all further writes do
/// nothing and [`Writer::finish`] reports it.
pub struct Writer<'a> {
    out: &'a mut [u8],
    len: usize,
    full: bool,
}

impl<'a> Writer<'a> {
    pub fn new(out: &'a mut [u8]) -> Self {
        Self { out, len: 0, full: false }
    }

    pub fn raw(&mut self, b: &[u8]) -> &mut Self {
        match self.out.get_mut(self.len..self.len + b.len()) {
            Some(room) if !self.full => {
                room.copy_from_slice(b);
                self.len += b.len();
            }
            _ => self.full = true,
        }
        self
    }

    fn sized(&mut self, tags: [u8; 3], n: usize) -> &mut Self {
        match n {
            0..=0xff => self.raw(&[tags[0], n as u8]),
            0x100..=0xffff => self.raw(&[tags[1]]).raw(&(n as u16).to_be_bytes()),
            _ => self.raw(&[tags[2]]).raw(&(n as u32).to_be_bytes()),
        }
    }

    pub fn nil(&mut self) -> &mut Self {
        self.raw(&[0xc0])
    }

    pub fn uint(&mut self, v: u32) -> &mut Self {
        if v < 0x80 { self.raw(&[v as u8]) } else { self.sized([0xcc, 0xcd, 0xce], v as usize) }
    }

    pub fn float(&mut self, v: f64) -> &mut Self {
        self.raw(&[0xcb]).raw(&v.to_bits().to_be_bytes())
    }

    pub fn bin(&mut self, b: &[u8]) -> &mut Self {
        self.sized([0xc4, 0xc5, 0xc6], b.len()).raw(b)
    }

    pub fn str(&mut self, s: &str) -> &mut Self {
        match s.len() {
            n @ 0..=31 => self.raw(&[0xa0 | n as u8]),
            n => self.sized([0xd9, 0xda, 0xdb], n),
        }
        .raw(s.as_bytes())
    }

    pub fn array(&mut self, n: u16) -> &mut Self {
        if n < 16 { self.raw(&[0x90 | n as u8]) } else { self.raw(&[0xdc]).raw(&n.to_be_bytes()) }
    }

    pub fn map(&mut self, n: u16) -> &mut Self {
        if n < 16 { self.raw(&[0x80 | n as u8]) } else { self.raw(&[0xde]).raw(&n.to_be_bytes()) }
    }

    /// Bytes written.
    pub fn finish(&self) -> Result<usize, Error> {
        if self.full { Err(Error::Full) } else { Ok(self.len) }
    }
}

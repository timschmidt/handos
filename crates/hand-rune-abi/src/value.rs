//! Plain data: what an app keeps, and what functions take and give.
//!
//! A value is a tag and its content; lists and objects say how many parts
//! follow. The numbers of the tags are part of the interface and of saved
//! states: never change one.

use crate::bytes::{Reader, Writer};

/// How deeply values may nest.
pub const MAX_DEPTH: u32 = 16;

/// The start of a value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item<'a> {
    Unit,
    Bool(bool),
    Int(i64),
    Float(f64),
    Char(char),
    Text(&'a str),
    Bytes(&'a [u8]),
    /// So many values follow.
    List(u16),
    Tuple(u16),
    /// So many pairs follow: a key as a bare text, and a value.
    Record(u16),
    None,
    /// One value follows.
    Some,
    Ok,
    Err,
}

impl Writer<'_> {
    pub fn item(&mut self, i: Item<'_>) -> &mut Self {
        match i {
            Item::Unit => self.u8(0),
            Item::Bool(v) => self.u8(1 + u8::from(v)),
            Item::Int(v) => self.u8(3).i64(v),
            Item::Float(v) => self.u8(4).f64(v),
            Item::Char(c) => self.u8(5).u32(c.into()),
            Item::Text(s) => self.u8(6).text(s),
            Item::Bytes(b) => self.u8(7).bytes(b),
            Item::List(n) => self.u8(8).u16(n),
            Item::Tuple(n) => self.u8(9).u16(n),
            Item::Record(n) => self.u8(10).u16(n),
            Item::None => self.u8(11),
            Item::Some => self.u8(12),
            Item::Ok => self.u8(13),
            Item::Err => self.u8(14),
        }
    }

    /// `Err` with a sentence.
    pub fn refusal(&mut self, why: &str) -> &mut Self {
        self.item(Item::Err).item(Item::Text(why))
    }

    /// One pair of a record.
    pub fn pair(&mut self, key: &str, v: Item<'_>) -> &mut Self {
        self.text(key).item(v)
    }
}

impl<'a> Reader<'a> {
    pub fn item(&mut self) -> Option<Item<'a>> {
        Some(match self.u8()? {
            0 => Item::Unit,
            1 => Item::Bool(false),
            2 => Item::Bool(true),
            3 => Item::Int(self.i64()?),
            4 => Item::Float(self.f64()?),
            5 => Item::Char(char::from_u32(self.u32()?)?),
            6 => Item::Text(self.text()?),
            7 => Item::Bytes(self.bytes()?),
            8 => Item::List(self.u16()?),
            9 => Item::Tuple(self.u16()?),
            10 => Item::Record(self.u16()?),
            11 => Item::None,
            12 => Item::Some,
            13 => Item::Ok,
            14 => Item::Err,
            _ => return None,
        })
    }

    /// Reads over one whole value. `None` if it is damaged or nests too
    /// deeply.
    pub fn skip(&mut self) -> Option<()> {
        self.skip_from(0)
    }

    fn skip_from(&mut self, depth: u32) -> Option<()> {
        if depth > MAX_DEPTH {
            return None;
        }
        match self.item()? {
            Item::List(n) | Item::Tuple(n) => (0..n).try_for_each(|_| self.skip_from(depth + 1)),
            Item::Record(n) => (0..n).try_for_each(|_| {
                self.text()?;
                self.skip_from(depth + 1)
            }),
            Item::Some | Item::Ok | Item::Err => self.skip_from(depth + 1),
            _ => Some(()),
        }
    }

    pub fn int(&mut self) -> Option<i64> {
        match self.item()? {
            Item::Int(v) => Some(v),
            _ => None,
        }
    }

    /// A whole or a decimal number.
    pub fn number(&mut self) -> Option<f64> {
        match self.item()? {
            Item::Int(v) => Some(v as f64),
            Item::Float(v) => Some(v),
            _ => None,
        }
    }

    pub fn string(&mut self) -> Option<&'a str> {
        match self.item()? {
            Item::Text(s) => Some(s),
            _ => None,
        }
    }

    /// Calls `f` with each key of a record, and a reader at its value.
    pub fn record(&mut self, mut f: impl FnMut(&'a str, Reader<'a>)) -> Option<()> {
        let Item::Record(n) = self.item()? else { return None };
        for _ in 0..n {
            let key = self.text()?;
            f(key, *self);
            self.skip()?;
        }
        Some(())
    }
}

/// Whether `b` is exactly one sound value.
#[must_use]
pub fn is_value(b: &[u8]) -> bool {
    let mut r = Reader::new(b);
    r.skip().is_some() && r.is_empty()
}

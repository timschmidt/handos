//! Questions and answers over a link. Data is one MessagePack value, which the
//! caller encodes and decodes with [`crate::msgpack`].

use crate::crypto::hash16;
use crate::msgpack::{Reader, Value, Writer};
use crate::{Address, Error};

#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    /// Unix time at the asking side.
    pub time: f64,
    pub path: Address,
    /// One MessagePack value; nil if there is none.
    pub data: &'a [u8],
}

/// Paths travel as hashes, so the receiver compares with the paths it serves.
pub fn path_hash(path: &str) -> Address {
    hash16(&[path.as_bytes()])
}

/// Id of a request that came as a resource. In a packet it is [`crate::packet::Packet::short_hash`].
pub fn id_of_large(plain: &[u8]) -> Address {
    hash16(&[plain])
}

impl<'a> Request<'a> {
    pub fn write(&self, out: &mut [u8]) -> Result<usize, Error> {
        let data = if self.data.is_empty() { &[0xc0] } else { self.data };
        Writer::new(out).array(3).float(self.time).bin(&self.path).raw(data).finish()
    }

    pub fn parse(plain: &'a [u8]) -> Result<Self, Error> {
        let mut r = Reader(plain);
        if r.array()? != 3 {
            return Err(Error::Malformed);
        }
        let time = r.next()?.number().ok_or(Error::Malformed)?;
        let path = r.bytes()?.try_into().map_err(|_| Error::Malformed)?;
        Ok(Self { time, path, data: r.skip()? })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Response<'a> {
    /// Id of the request it answers.
    pub id: Address,
    /// One MessagePack value.
    pub data: &'a [u8],
}

impl<'a> Response<'a> {
    pub fn write(&self, out: &mut [u8]) -> Result<usize, Error> {
        let data = if self.data.is_empty() { &[0xc0] } else { self.data };
        Writer::new(out).array(2).bin(&self.id).raw(data).finish()
    }

    pub fn parse(plain: &'a [u8]) -> Result<Self, Error> {
        let mut r = Reader(plain);
        if r.array()? != 2 {
            return Err(Error::Malformed);
        }
        let id = r.bytes()?.try_into().map_err(|_| Error::Malformed)?;
        Ok(Self { id, data: r.skip()? })
    }
}

impl Request<'_> {
    /// Text data, the most common case.
    pub fn text(&self) -> Option<&[u8]> {
        match Reader(self.data).next() {
            Ok(Value::Str(b) | Value::Bin(b)) => Some(b),
            _ => None,
        }
    }
}

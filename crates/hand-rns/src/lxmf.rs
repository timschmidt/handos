//! LXMF messages: text with title and further fields, signed by the sender.
//!
//! Three ways to send one: *opportunistic*, as one encrypted packet; *direct*,
//! in one packet on a link; and as a resource on a link when it is longer.

use crate::crypto::sha256;
use crate::identity::{Identity, MAX_SEALED, Public};
use crate::msgpack::{Reader, Value, Writer};
use crate::packet::{NameHash, address, name_hash};
use crate::stamp::{self, Work};
use crate::{Address, Error, Random};

/// Destination, source and signature in front of the content.
pub const HEAD: usize = 96;
/// Bytes that [`Draft::write`] and [`Message::check`] need after the message.
pub const SPARE: usize = 32;
/// Longest message, as written by [`Draft::write`], that can be sent opportunistically.
pub const MAX_OPPORTUNISTIC: usize = MAX_SEALED + 16;
/// Stamps are sent with this length; other lengths are accepted. The reference
/// program sends 32 bytes, but with these a try takes one block of SHA-256 and not two,
/// and whoever makes the stamps of packets makes these too.
pub const STAMP: usize = stamp::STAMP;

pub fn name() -> NameHash {
    name_hash("lxmf.delivery")
}

/// Where the owner of a public key receives messages.
pub fn delivery_address(public: &Public) -> Address {
    address(&name(), &public.hash())
}

/// A message to be sent.
#[derive(Clone, Copy)]
pub struct Draft<'a> {
    pub to: Address,
    /// Unix time.
    pub time: f64,
    pub title: &'a [u8],
    pub content: &'a [u8],
    /// A MessagePack map with further content, or empty.
    pub fields: &'a [u8],
}

/// The field with a picture: the name of its format, and its bytes. From the public list of fields, as in
/// `docs/RNS-NOTES.md`.
const PICTURE: f64 = 6.0;

/// The fields of a message that has one PNG and nothing else, up to its first byte: the picture follows, and ends them.
/// The same picture gives the same bytes each time.
pub fn png_field(len: u16) -> [u8; 10] {
    let [a, b] = len.to_be_bytes();
    [0x81, PICTURE as u8, 0x92, 0xa3, b'p', b'n', b'g', 0xc5, a, b]
}

/// The bytes of the picture in the fields of a message. What their format is, they say better than its name.
pub fn picture(fields: &[u8]) -> Option<&[u8]> {
    let mut r = Reader(fields);
    for _ in 0..r.map().ok()? {
        // Key and value, whatever they are.
        let (key, value) = (r.skip().ok()?, r.skip().ok()?);
        if Reader(key).next().ok()?.number() != Some(PICTURE) {
            continue;
        }
        let mut r = Reader(value);
        r.array().ok().filter(|n| *n >= 2)?;
        r.bytes().ok()?;
        return r.bytes().ok().filter(|b| !b.is_empty());
    }
    None
}

/// Id of a message, the same on both sides.
pub type Id = [u8; 32];

impl Draft<'_> {
    /// Writes the signed message to `out`, which needs [`SPARE`] bytes more than
    /// the message has. Returns the message's length and its id.
    ///
    /// For opportunistic sending, leave out the first 16 bytes: the packet's address says the same.
    pub fn write(&self, from: &Identity, out: &mut [u8]) -> Result<(usize, Id), Error> {
        let (head, list) = out.split_at_mut_checked(HEAD).ok_or(Error::Full)?;
        let mut w = Writer::new(list);
        w.array(4).float(self.time).bin(self.title).bin(self.content);
        w.raw(if self.fields.is_empty() { &[0x80] } else { self.fields });
        let n = w.finish()?;
        let source = delivery_address(from.public());
        let id = sha256(&[&self.to, &source, &list[..n]]);
        list.get_mut(n..n + SPARE).ok_or(Error::Full)?.copy_from_slice(&id);
        // What is signed: addresses, list, id. Arranged where it already is, so no second buffer is needed.
        head[64..80].copy_from_slice(&self.to);
        head[80..].copy_from_slice(&source);
        let signature = from.sign(&out[64..HEAD + n + SPARE]);
        out[..16].copy_from_slice(&self.to);
        out[16..32].copy_from_slice(&source);
        out[32..HEAD].copy_from_slice(&signature);
        Ok((HEAD + n, id))
    }
}

/// Adds a stamp to a written message, if its receiver asks for one. Returns the new length.
pub fn add_stamp(message: &mut [u8], len: usize, stamp: &[u8; STAMP]) -> Result<usize, Error> {
    let room = message.get_mut(HEAD..).ok_or(Error::Full)?;
    let mut w = Writer::new(room.get_mut(len.wrapping_sub(HEAD)..).ok_or(Error::Full)?);
    let n = w.bin(stamp).finish()?;
    // From four elements to five. The id stays that of the four.
    message[HEAD] = 0x95;
    Ok(len + n)
}

/// Work for a message to a receiver that asks for stamps.
pub fn stamp_search(id: &Id, work: Work, rng: &mut impl Random) -> stamp::Search<STAMP> {
    stamp::Search::new(&[id], work, rng)
}

/// A received message. Not to be trusted before [`Message::check`].
#[derive(Clone, Copy, Debug)]
pub struct Message<'a> {
    pub to: Address,
    pub from: Address,
    pub id: Id,
    pub time: f64,
    pub title: &'a [u8],
    pub content: &'a [u8],
    /// A MessagePack map.
    pub fields: &'a [u8],
    /// Work shown by the stamp.
    pub work: Work,
    signature: [u8; 64],
    list: &'a [u8],
}

impl<'a> Message<'a> {
    /// Reads a complete message, as it comes over a link.
    pub fn parse(raw: &'a [u8]) -> Result<Self, Error> {
        let (to, rest) = raw.split_first_chunk::<16>().ok_or(Error::Malformed)?;
        Self::parse_opportunistic(*to, rest)
    }

    /// Reads a message that came as a single packet to `to`.
    pub fn parse_opportunistic(to: Address, raw: &'a [u8]) -> Result<Self, Error> {
        let (from, rest) = raw.split_first_chunk::<16>().ok_or(Error::Malformed)?;
        let (signature, list) = rest.split_first_chunk::<64>().ok_or(Error::Malformed)?;
        let mut r = Reader(list);
        let items = r.array()?;
        if items < 4 {
            return Err(Error::Malformed);
        }
        let start = r;
        let time = r.next()?.number().ok_or(Error::Malformed)?;
        let (title, content) = (r.bytes()?, r.bytes()?);
        let fields = r.skip()?;
        let four = &start.0[..start.0.len() - r.0.len()];
        let id = sha256(&[&to, from, &[0x94], four]);
        let stamp = if items > 4 { r.next()?.bytes() } else { None };
        let work = stamp.map_or(Work::NONE, |s| Work::of(&sha256(&[&id, s])));
        Ok(Self { to, from: *from, id, time, title, content, fields, work, signature: *signature, list: four })
    }

    /// Checks who wrote it. `scratch` needs the message's length.
    pub fn check(&self, sender: &Public, scratch: &mut [u8]) -> Result<(), Error> {
        if delivery_address(sender) != self.from {
            return Err(Error::Forged);
        }
        let mut w = Writer::new(scratch);
        let n = w.raw(&self.to).raw(&self.from).raw(&[0x94]).raw(self.list).raw(&self.id).finish()?;
        sender.verify(&scratch[..n], &self.signature)
    }
}

/// What a messaging client tells in its announce.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Profile<'a> {
    /// Name to show, or empty. Anyone can claim any name.
    pub name: &'a [u8],
    /// Work the client asks for in each message.
    pub cost: Work,
}

impl<'a> Profile<'a> {
    pub fn write(&self, out: &mut [u8]) -> Result<usize, Error> {
        let mut w = Writer::new(out);
        w.array(2);
        if self.name.is_empty() {
            w.nil()
        } else {
            w.bin(self.name)
        };
        if self.cost == Work::NONE {
            w.nil()
        } else {
            w.uint((self.cost.0 >> 8).into())
        };
        w.finish()
    }

    /// Reads the announce data. Anything that is not a list is taken as a name.
    pub fn parse(data: &'a [u8]) -> Self {
        let mut r = Reader(data);
        let Ok(n) = r.array() else { return Self { name: data, cost: Work::NONE } };
        let name = r.next().ok().filter(|_| n > 0).and_then(Value::bytes).unwrap_or(&[]);
        let cost = r.next().ok().filter(|_| n > 1).and_then(Value::number).unwrap_or(0.0);
        // The cast saturates, so nonsense becomes work nobody can do rather than none.
        Self { name, cost: Work((cost * 256.0) as u16) }
    }
}

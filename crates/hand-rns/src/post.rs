//! LXMF propagation nodes, seen from a client: they keep messages for people
//! who are not there. Made for devices that sleep.
//!
//! **Leaving a message.** Write it with [`crate::lxmf::Draft`], close it with
//! [`Parcel::pack`], find the stamp the node asks for, add it with
//! [`Parcel::stamp`]. Open a link to the node, send the parcel as a plain
//! packet if it fits and as a resource otherwise; its confirmation means that the
//! node has it. A node answers a parcel it does not want with a [`Refusal`] and closes the link.
//! One parcel per packet or resource: several at once are for nodes only.
//!
//! **Collecting ours.** Open a link, identify, and send [`list`] to [`PATH`];
//! [`Held::parse`] reads the answer. Then [`fetch`] those not seen before, as many as
//! there is room for, read them with [`parcels`] and [`open`], and tell the node with the next
//! [`fetch`] which can be deleted. It keeps messages until then, so nothing is lost if the link breaks.
//!
//! Anybody can leave parcels for us, and this module stores none. So set a limit to
//! what is kept; when it is reached, leave the rest at the node, which has limits of its own.
//! Have the node delete a parcel that is too large, or that does not open, or it will be offered every time.

use crate::crypto::{sha256, token_len};
use crate::identity::{Identity, Public, Ratchet};
use crate::lxmf::delivery_address;
use crate::msgpack::{Reader, Value, Writer};
use crate::packet::{NameHash, name_hash};
use crate::request::{Request, path_hash};
use crate::stamp::{Job, Work};
use crate::{Error, Random};

/// Where to ask for messages.
pub const PATH: &str = "/get";
/// Unlike other stamps in LXMF these must have this length.
pub const STAMP: usize = 32;
/// Identifies a parcel, for whom ever it may be.
pub type Id = [u8; 32];

pub fn name() -> NameHash {
    name_hash("lxmf.propagation")
}

/// What a propagation node tells in its announce.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Office<'a> {
    /// It takes messages at present.
    pub open: bool,
    /// Largest parcel it takes, in units of 1000 bytes.
    pub limit: u32,
    /// Work it asks for in each parcel.
    pub cost: Work,
    pub name: &'a [u8],
}

impl<'a> Office<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, Error> {
        let mut r = Reader(data);
        let n = r.array()?;
        if n < 7 {
            return Err(Error::Malformed);
        }
        // An unknown first field and the node's time.
        r.skip()?;
        r.skip()?;
        let open = r.next()? == Value::Bool(true);
        let limit = r.next()?.number().ok_or(Error::Malformed)? as u32;
        r.skip()?;
        let first = |list: &'a [u8]| {
            let mut l = Reader(list);
            if l.array()? == 0 { Err(Error::Malformed) } else { l.next()?.number().ok_or(Error::Malformed) }
        };
        let mut cost = first(r.skip()?)?;
        let mut about = Reader(r.skip()?);
        let mut name: &[u8] = &[];
        for _ in 0..about.map()? {
            let key = about.next()?.number();
            let value = Reader(about.skip()?).next()?;
            if key == Some(1.0) {
                name = value.bytes().unwrap_or(&[]);
            }
        }
        // The same costs once more, exact to the fraction.
        if n > 7 {
            cost = first(r.skip()?)?;
        }
        // The cast saturates, so nonsense becomes work nobody can do rather than none.
        Ok(Self { open, limit, cost: Work((cost * 256.0) as u16), name })
    }
}

/// A message closed so that only its receiver can open it, not the node.
pub struct Parcel<'b> {
    buf: &'b mut [u8],
    len: usize,
    id: Id,
}

/// Packs one element of up to 64 kB in a list with the time in front.
const HEAD: usize = 1 + 9 + 1 + 3;

/// Most bytes that a parcel takes with a message of `n` bytes, as written by [`crate::lxmf::Draft::write`].
pub const fn parcel_len(n: usize) -> usize {
    HEAD + 16 + 32 + token_len(n) + STAMP
}

impl<'b> Parcel<'b> {
    /// Encrypts a written message. If the receiver has announced a ratchet, use
    /// it only if it is recent: it may take days until the message is collected,
    /// and the receiver has to have the key still. `time` is unix time.
    pub fn pack(
        message: &[u8],
        to: &Public,
        ratchet: Option<&[u8; 32]>,
        time: f64,
        buf: &'b mut [u8],
        rng: &mut impl Random,
    ) -> Result<Self, Error> {
        let (address, text) = message.split_at_checked(16).ok_or(Error::Malformed)?;
        let size = 16 + 32 + token_len(text.len()) + STAMP;
        let mut w = Writer::new(buf);
        w.array(2).float(time).array(1);
        match size {
            0..=0xff => w.raw(&[0xc4, size as u8]),
            _ => w.raw(&[0xc5]).raw(&u16::try_from(size).map_err(|_| Error::Full)?.to_be_bytes()),
        };
        let at = w.raw(address).finish()?;
        let sealed = to.seal(ratchet, rng, &[text], &mut buf[at..])?;
        let end = at + sealed;
        let id = sha256(&[&buf[at - 16..end]]);
        buf.get_mut(end..end + STAMP).ok_or(Error::Full)?.fill(0);
        Ok(Self { buf, len: end + STAMP, id })
    }

    pub fn id(&self) -> &Id {
        &self.id
    }

    /// The work to be done for a node that asks this much. Any PC can do it: the
    /// job says nothing about the message.
    pub fn job(&self, cost: Work, rng: &mut impl Random) -> Job<STAMP> {
        Job::new(&[&self.id], cost, rng)
    }

    /// Puts the stamp in. The returned bytes go to the node.
    pub fn stamp(self, stamp: &[u8; STAMP]) -> &'b [u8] {
        self.buf[self.len - STAMP..self.len].copy_from_slice(stamp);
        &self.buf[..self.len]
    }
}

/// Why a node did not do what we asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The stamp is missing or shows too little work.
    Stamp,
    /// The link has not been identified.
    WhoAreYou,
    Other(u8),
    /// The answer makes no sense.
    Garbled,
}

impl Refusal {
    fn of(code: f64) -> Self {
        match code as u8 {
            0xf0 => Self::WhoAreYou,
            0xf5 => Self::Stamp,
            c => Self::Other(c),
        }
    }

    /// Reads a refusal of a parcel, which comes as a plain packet on the link.
    pub fn parse(data: &[u8]) -> Result<Self, Error> {
        let mut r = Reader(data);
        if r.array()? != 1 {
            return Err(Error::Malformed);
        }
        r.next()?.number().map(Self::of).ok_or(Error::Malformed)
    }
}

/// Asks which parcels wait for us. The request goes out on an identified link.
pub fn list(time: f64, out: &mut [u8]) -> Result<usize, Error> {
    Request { time, path: path_hash(PATH), data: &[0x92, 0xc0, 0xc0] }.write(out)
}

/// Asks for parcels, and tells which we have, so that the node deletes them.
/// It leaves out what goes beyond `limit` units of 1000 bytes in all: choose
/// that by the room there is for the answer. Either list may be empty.
pub fn fetch(time: f64, want: &[Id], have: &[Id], limit: u32, out: &mut [u8]) -> Result<usize, Error> {
    let mut w = Writer::new(out);
    w.array(3).float(time).bin(&path_hash(PATH)).array(if want.is_empty() { 2 } else { 3 });
    for ids in [want, have] {
        if ids.is_empty() && want.is_empty() {
            w.nil();
            continue;
        }
        w.array(u16::try_from(ids.len()).map_err(|_| Error::Full)?);
        ids.iter().for_each(|id| _ = w.bin(id));
    }
    if !want.is_empty() {
        w.uint(limit);
    }
    w.finish()
}

/// The answer to [`list`]: parcels that wait for us.
#[derive(Clone, Copy, Debug)]
pub struct Held<'a>(Elements<'a>);

impl<'a> Held<'a> {
    /// `data` is that of the [`crate::request::Response`].
    pub fn parse(data: &'a [u8]) -> Result<Self, Refusal> {
        parcels(data).map(Self)
    }

    /// As the node says, but not more than there can be.
    pub fn len(&self) -> usize {
        // Each id takes 34 bytes with its length.
        (self.0.left as usize).min(self.0.r.0.len() / 34)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn ids(self) -> impl Iterator<Item = Id> + 'a {
        self.0.filter_map(|b| b.try_into().ok())
    }
}

/// The answer to [`fetch`]: the parcels themselves, for [`open`].
pub fn parcels(data: &[u8]) -> Result<Elements<'_>, Refusal> {
    let mut r = Reader(data);
    match r.next().map_err(|_| Refusal::Garbled)? {
        Value::Array(left) => Ok(Elements { left, r }),
        v => Err(v.number().map_or(Refusal::Garbled, Refusal::of)),
    }
}

/// Byte strings in a list. Ends early if the rest is damaged.
#[derive(Clone, Copy, Debug)]
pub struct Elements<'a> {
    left: u32,
    r: Reader<'a>,
}

impl<'a> Iterator for Elements<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        self.left = self.left.checked_sub(1)?;
        let b = self.r.bytes().ok();
        if b.is_none() {
            self.left = 0;
        }
        b
    }
}

/// Id of a received parcel, to tell the node that we have it, or do not want it.
pub fn id(parcel: &[u8]) -> Id {
    sha256(&[parcel])
}

/// Opens a parcel for us into `out`, which needs its size. The result is read with
/// [`crate::lxmf::Message::parse_opportunistic`] and our own address. Once the
/// message is stored safely, put the parcel's [`id`] into the next [`fetch`].
pub fn open<'a, 'r>(
    parcel: &[u8],
    identity: &Identity,
    ratchets: impl IntoIterator<Item = &'r Ratchet>,
    out: &'a mut [u8],
) -> Result<&'a [u8], Error> {
    let (to, sealed) = parcel.split_first_chunk::<16>().ok_or(Error::Malformed)?;
    if *to != delivery_address(identity.public()) {
        return Err(Error::Unexpected);
    }
    identity.open(ratchets, sealed, out).map(|b| &*b)
}

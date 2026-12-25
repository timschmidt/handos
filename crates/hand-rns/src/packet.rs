//! One packet: `flags | hops | [transport id] | address | context | data`.

use crate::crypto::{hash16, sha256, short};
use crate::{Address, Error, MTU};

/// Header with one address, and with two.
pub const HEADER: usize = 19;
pub const HEADER_VIA: usize = 35;
/// Most data in a packet that may be forwarded with two addresses.
pub const MAX_DATA: usize = MTU - HEADER_VIA;
/// Packets that have come this far are refused, as the reference does.
pub const MAX_HOPS: u8 = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Data = 0,
    Announce = 1,
    LinkRequest = 2,
    Proof = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum To {
    Single = 0,
    Group = 1,
    Plain = 2,
    Link = 3,
}

/// What a packet is for, within its kind.
pub mod context {
    pub const NONE: u8 = 0x00;
    pub const RESOURCE_PART: u8 = 0x01;
    pub const RESOURCE_OFFER: u8 = 0x02;
    pub const RESOURCE_REQUEST: u8 = 0x03;
    pub const RESOURCE_MAP: u8 = 0x04;
    pub const RESOURCE_PROOF: u8 = 0x05;
    pub const RESOURCE_CANCEL: u8 = 0x06;
    pub const RESOURCE_REFUSE: u8 = 0x07;
    /// Asks for a packet again, by its hash. Used for resource proofs.
    pub const REPEAT: u8 = 0x08;
    pub const REQUEST: u8 = 0x09;
    pub const RESPONSE: u8 = 0x0a;
    pub const PATH_RESPONSE: u8 = 0x0b;
    pub const CHANNEL: u8 = 0x0e;
    pub const KEEP_ALIVE: u8 = 0xfa;
    pub const IDENTIFY: u8 = 0xfb;
    pub const CLOSE: u8 = 0xfc;
    pub const ROUND_TRIP: u8 = 0xfe;
    pub const LINK_PROOF: u8 = 0xff;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub kind: Kind,
    pub to: To,
    /// On an announce: a ratchet key is included.
    pub flag: bool,
    pub hops: u8,
    /// The transport node that shall take the packet on, or that repeated it.
    pub via: Option<Address>,
    pub address: Address,
    pub context: u8,
}

impl Header {
    pub fn new(kind: Kind, to: To, address: Address, context: u8) -> Self {
        Self { kind, to, flag: false, hops: 0, via: None, address, context }
    }
}

/// A received packet. Borrows the bytes it came in.
#[derive(Clone, Copy, Debug)]
pub struct Packet<'a> {
    pub header: Header,
    pub data: &'a [u8],
}

fn array<const N: usize>(b: &[u8], at: usize) -> Option<[u8; N]> {
    b.get(at..at + N)?.try_into().ok()
}

impl<'a> Packet<'a> {
    /// Takes a packet apart. Longer packets than [`MTU`] are refused.
    pub fn parse(raw: &'a [u8]) -> Result<Self, Error> {
        let (&flags, &hops) = raw.first().zip(raw.get(1)).ok_or(Error::Malformed)?;
        if flags & 0x80 != 0 {
            return Err(Error::Unsupported);
        }
        if raw.len() > MTU || hops >= MAX_HOPS {
            return Err(Error::Malformed);
        }
        let two = flags & 0x40 != 0;
        let at = if two { HEADER_VIA } else { HEADER };
        let data = raw.get(at..).ok_or(Error::Malformed)?;
        let header = Header {
            kind: match flags & 3 {
                0 => Kind::Data,
                1 => Kind::Announce,
                2 => Kind::LinkRequest,
                _ => Kind::Proof,
            },
            to: match flags >> 2 & 3 {
                0 => To::Single,
                1 => To::Group,
                2 => To::Plain,
                _ => To::Link,
            },
            flag: flags & 0x20 != 0,
            hops,
            via: if two { array(raw, 2) } else { None },
            address: array(raw, at - 17).ok_or(Error::Malformed)?,
            context: raw[at - 1],
        };
        Ok(Self { header, data })
    }

    /// Identifies the packet wherever it travels: hop count and route are not part of it.
    pub fn hash(&self) -> [u8; 32] {
        self.hash_of(self.data)
    }

    pub(crate) fn hash_of(&self, data: &[u8]) -> [u8; 32] {
        let h = &self.header;
        sha256(&[&[h.kind as u8 | (h.to as u8) << 2], &h.address, &[h.context], data])
    }

    /// The first half of the hash: address of the proof, id of a request.
    pub fn short_hash(&self) -> Address {
        short(&self.hash())
    }
}

/// A packet ready to send. 502 bytes.
#[derive(Clone, Copy)]
pub struct PacketBuf {
    len: u16,
    bytes: [u8; MTU],
}

impl PacketBuf {
    pub const EMPTY: Self = Self { len: 0, bytes: [0; MTU] };

    /// Only the header; data follows with [`Self::push`] or [`Self::append`].
    pub fn new(h: &Header) -> Self {
        let mut p = Self::EMPTY;
        let two = h.via.is_some();
        // Bit 4, "in transport", goes with the second address.
        let flags = h.kind as u8 | (h.to as u8) << 2 | (h.flag as u8) << 5 | if two { 0x50 } else { 0 };
        p.bytes[..2].copy_from_slice(&[flags, h.hops]);
        let mut at = 2;
        if let Some(via) = &h.via {
            p.bytes[2..18].copy_from_slice(via);
            at = 18;
        }
        p.bytes[at..at + 16].copy_from_slice(&h.address);
        p.bytes[at + 16] = h.context;
        p.len = at as u16 + 17;
        p
    }

    pub fn with(h: &Header, parts: &[&[u8]]) -> Result<Self, Error> {
        let mut p = Self::new(h);
        parts.iter().try_for_each(|d| p.push(d))?;
        Ok(p)
    }

    pub fn push(&mut self, d: &[u8]) -> Result<(), Error> {
        self.append(|room| {
            room.get_mut(..d.len()).ok_or(Error::Full)?.copy_from_slice(d);
            Ok(d.len())
        })
    }

    /// Lets `f` write into the free room and say how much it used.
    pub fn append(&mut self, f: impl FnOnce(&mut [u8]) -> Result<usize, Error>) -> Result<(), Error> {
        let room = &mut self.bytes[self.len as usize..];
        let max = room.len();
        let n = f(room)?;
        if n > max {
            return Err(Error::Full);
        }
        self.len += n as u16;
        Ok(())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn packet(&self) -> Packet<'_> {
        // Always parses: `new` wrote a full header.
        Packet::parse(self.as_bytes())
            .unwrap_or(Packet { header: Header::new(Kind::Data, To::Plain, [0; 16], 0), data: &[] })
    }

    pub fn hash(&self) -> [u8; 32] {
        self.packet().hash()
    }

    /// Sends the packet by way of a transport node instead of directly.
    pub fn route(self, via: Option<Address>) -> Result<Self, Error> {
        let p = self.packet();
        Self::with(&Header { via, ..p.header }, &[p.data])
    }
}

impl core::fmt::Debug for PacketBuf {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.packet().fmt(f)
    }
}

/// First ten bytes of the hash of a dotted name such as `lxmf.delivery`.
pub type NameHash = [u8; 10];

pub fn name_hash(name: &str) -> NameHash {
    short(&sha256(&[name.as_bytes()]))
}

/// Address of a destination that belongs to an identity.
pub fn address(name: &NameHash, identity: &Address) -> Address {
    hash16(&[name, identity])
}

/// Address of a destination without encryption, the same for everybody.
pub fn plain_address(name: &NameHash) -> Address {
    hash16(&[name])
}

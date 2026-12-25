//! Packets as they go over the air.

use crate::crypto::{PublicKey, hash};

pub const MAX_PACKET: usize = 255;
pub(crate) const MAX_PAYLOAD: usize = 184;
pub(crate) const MAX_PATH: usize = 64;

/// Payload types.
pub(crate) mod kind {
    pub const REQUEST: u8 = 0;
    pub const RESPONSE: u8 = 1;
    pub const TEXT: u8 = 2;
    pub const ACK: u8 = 3;
    pub const ADVERT: u8 = 4;
    pub const GROUP_TEXT: u8 = 5;
    pub const GROUP_DATA: u8 = 6;
    pub const ANONYMOUS: u8 = 7;
    pub const PATH: u8 = 8;
    pub const TRACE: u8 = 9;
    pub const MULTIPART: u8 = 10;
    pub const CONTROL: u8 = 11;
}

/// How a packet finds its way. The numbers are those on the air.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    /// Everybody repeats it, but only within the region given by the codes.
    RegionFlood = 0,
    Flood = 1,
    /// Along the path in the packet.
    Direct = 2,
    RegionDirect = 3,
}

impl Route {
    pub fn is_flood(self) -> bool {
        matches!(self, Self::RegionFlood | Self::Flood)
    }

    fn has_codes(self) -> bool {
        matches!(self, Self::RegionFlood | Self::RegionDirect)
    }
}

/// The repeaters between two nodes, each by the first one to three bytes of its key.
#[derive(Clone, Copy)]
pub struct Path {
    /// Number of repeaters in the low six bits, bytes for each minus one in the high two.
    code: u8,
    bytes: [u8; MAX_PATH],
}

impl core::fmt::Debug for Path {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_list().entries(self.repeaters()).finish()
    }
}

impl PartialEq for Path {
    fn eq(&self, other: &Self) -> bool {
        self.code == other.code && self.bytes() == other.bytes()
    }
}
impl Eq for Path {}

impl Path {
    /// No repeater in between. `hash_size` is the number of bytes repeaters will add for themselves, 1 to 3.
    pub(crate) fn empty(hash_size: u8) -> Self {
        Self { code: (hash_size.clamp(1, 3) - 1) << 6, bytes: [0; MAX_PATH] }
    }

    /// Take a path off the front of `data`. Returns it and the rest.
    pub(crate) fn split(code: u8, data: &[u8]) -> Option<(Self, &[u8])> {
        let mut path = Self { code, bytes: [0; MAX_PATH] };
        if code >> 6 == 3 || path.byte_len() > MAX_PATH {
            return None;
        }
        let (bytes, rest) = data.split_at_checked(path.byte_len())?;
        path.bytes[..bytes.len()].copy_from_slice(bytes);
        Some((path, rest))
    }

    pub(crate) fn code(&self) -> u8 {
        self.code
    }

    pub fn hash_size(&self) -> usize {
        (self.code >> 6) as usize + 1
    }

    /// Number of repeaters.
    pub fn hops(&self) -> u8 {
        self.code & 63
    }

    fn byte_len(&self) -> usize {
        self.hops() as usize * self.hash_size()
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes[..self.byte_len()]
    }

    /// The repeaters in the order of travel. Compare each with the beginning of a contact's key.
    pub fn repeaters(&self) -> impl DoubleEndedIterator<Item = &[u8]> {
        self.bytes().chunks_exact(self.hash_size())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Packet {
    pub kind: u8,
    pub route: Route,
    pub codes: [u16; 2],
    pub path: Path,
    len: u8,
    payload: [u8; MAX_PAYLOAD],
}

impl Packet {
    /// `None` if the payload is too long.
    pub fn new(kind: u8, parts: &[&[u8]]) -> Option<Self> {
        let mut p =
            Self { kind, route: Route::Direct, codes: [0; 2], path: Path::empty(1), len: 0, payload: [0; MAX_PAYLOAD] };
        parts.iter().try_for_each(|part| p.append(part)).map(|()| p)
    }

    pub fn append(&mut self, part: &[u8]) -> Option<()> {
        let at = self.len as usize;
        self.payload.get_mut(at..at + part.len())?.copy_from_slice(part);
        self.len += part.len() as u8;
        Some(())
    }

    /// Add an encrypted part.
    pub fn seal(&mut self, secret: &[u8; 32], plain: &[u8]) -> Option<()> {
        let at = self.len as usize;
        self.len += crate::crypto::seal(secret, plain, &mut self.payload[at..])? as u8;
        Some(())
    }

    pub fn payload(&self) -> &[u8] {
        &self.payload[..self.len as usize]
    }

    pub fn parse(raw: &[u8]) -> Option<Self> {
        let (&header, rest) = raw.split_first()?;
        // The top two bits are a version; there is only one so far.
        if header >> 6 != 0 {
            return None;
        }
        let route = match header & 3 {
            0 => Route::RegionFlood,
            1 => Route::Flood,
            2 => Route::Direct,
            _ => Route::RegionDirect,
        };
        let (codes, rest) = if route.has_codes() {
            let ([a, b, c, d], rest) = rest.split_first_chunk()?;
            ([u16::from_le_bytes([*a, *b]), u16::from_le_bytes([*c, *d])], rest)
        } else {
            ([0; 2], rest)
        };
        let (&code, rest) = rest.split_first()?;
        let (path, payload) = Path::split(code, rest)?;
        let mut packet = Self::new(header >> 2 & 15, &[payload])?;
        (packet.route, packet.codes, packet.path) = (route, codes, path);
        Some(packet)
    }

    /// Length of the whole packet. At most 2 + 4 + 64 + 184 = 254 bytes.
    pub fn raw_len(&self) -> usize {
        2 + if self.route.has_codes() { 4 } else { 0 } + self.path.byte_len() + self.len as usize
    }

    pub fn write(&self, out: &mut [u8; MAX_PACKET]) -> usize {
        let mut len = 0;
        let mut put = |bytes: &[u8]| {
            out[len..len + bytes.len()].copy_from_slice(bytes);
            len += bytes.len();
        };
        put(&[self.kind << 2 | self.route as u8]);
        if self.route.has_codes() {
            put(&self.codes[0].to_le_bytes());
            put(&self.codes[1].to_le_bytes());
        }
        put(&[self.path.code()]);
        put(self.path.bytes());
        put(self.payload());
        len
    }

    /// The same for all copies of a packet, whichever way they came.
    pub fn hash(&self) -> [u8; 8] {
        if self.kind == kind::TRACE {
            // A trace may pass the same node twice; the growing path tells the copies apart.
            hash(&[&[self.kind, self.path.code(), 0], self.payload()])
        } else {
            hash(&[&[self.kind], self.payload()])
        }
    }
}

impl PublicKey {
    /// The byte that stands for this node in packets.
    pub(crate) fn short(&self) -> u8 {
        self.0[0]
    }
}

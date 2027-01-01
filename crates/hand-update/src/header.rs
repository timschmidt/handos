//! The signed header of an update file.

use crate::signature::{PublicKey, SIGNATURES_LEN, UPDATE, is_signed};
use crate::{Error, alike};

/// Bytes in front of the parts: what is signed, and both signatures.
pub const HEADER_LEN: usize = SIGNED_LEN + SIGNATURES_LEN;
/// The bytes in front of the signatures, which cover them.
pub const SIGNED_LEN: usize = 208;
/// No part is shorter. The installer keeps the first bytes of a part back, and
/// the record of the Rune image knows its last ones.
pub const PART_MIN: u32 = 64;

const MAGIC: [u8; 4] = *b"HUP3";
pub(crate) const VERSION_MAX: usize = 48;
/// Where the list of parts begins, and the bytes of an entry.
const PARTS: usize = 64;
const ENTRY: usize = 48;

/// What a part of an update is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Kind {
    /// HandOS itself, as it goes into a firmware slot.
    Firmware = 1,
    /// The Rune image, as `tools/rune_image.py` makes it.
    Rune = 2,
}

/// One part of an update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub len: u32,
    /// The version of the interface between HandOS and Rune that this part
    /// speaks, as in docs/RUNE-ABI.md. 0 for a firmware that speaks none.
    pub interface: u32,
    pub sha256: [u8; 32],
}

/// What an update file says about itself, without its signatures. Only
/// [`Header::open`] makes one that counts as signed, and the device installs no
/// other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// Which hardware the update is for.
    pub board: u32,
    /// Everything behind the header: the parts, one straight after the other.
    pub image_len: u32,
    /// Rises with every release, whatever is in it.
    pub build: u32,
    firmware: Option<Part>,
    rune: Option<Part>,
    version: [u8; VERSION_MAX],
    is_signed: bool,
}

pub(crate) fn word(b: &[u8], at: usize) -> u32 {
    let mut w = [0; 4];
    w.copy_from_slice(&b[at..at + 4]);
    u32::from_le_bytes(w)
}

/// A version as it is stored: with zeros up to the end.
pub(crate) fn pad(version: &str) -> Option<[u8; VERSION_MAX]> {
    let v = version.as_bytes();
    let mut padded = [0; VERSION_MAX];
    padded.get_mut(..v.len()).filter(|_| !v.contains(&0))?.copy_from_slice(v);
    Some(padded)
}

pub(crate) fn text(padded: &[u8]) -> &str {
    let n = padded.iter().position(|&b| b == 0).unwrap_or(padded.len());
    core::str::from_utf8(&padded[..n]).unwrap_or("")
}

impl Header {
    /// For the tool that makes update files, unsigned.
    /// `None` if there is no part, or together they are 4 GB, or `version` is
    /// longer than 48 bytes or holds a zero.
    #[must_use]
    pub fn of(board: u32, build: u32, version: &str, firmware: Option<Part>, rune: Option<Part>) -> Option<Header> {
        let version = pad(version).filter(|_| firmware.is_some() || rune.is_some())?;
        let len = |p: Option<Part>| p.map_or(0, |p| p.len);
        let image_len = len(firmware).checked_add(len(rune))?;
        Some(Header { board, image_len, build, firmware, rune, version, is_signed: false })
    }

    /// A firmware alone, one that speaks with no Rune image.
    #[must_use]
    pub fn new(board: u32, build: u32, version: &str, len: u32, sha256: [u8; 32]) -> Option<Header> {
        Header::of(board, build, version, Some(Part { len, interface: 0, sha256 }), None)
    }

    /// [`Header::open`] has found both signatures.
    #[must_use]
    pub fn is_signed(&self) -> bool {
        self.is_signed
    }

    /// The version for people.
    #[must_use]
    pub fn version(&self) -> &str {
        text(&self.version)
    }

    #[must_use]
    pub fn part(&self, kind: Kind) -> Option<Part> {
        match kind {
            Kind::Firmware => self.firmware,
            Kind::Rune => self.rune,
        }
    }

    /// Where the part begins, counted from the end of the header.
    #[must_use]
    pub fn start(&self, kind: Kind) -> u32 {
        match kind {
            Kind::Firmware => 0,
            Kind::Rune => self.firmware.map_or(0, |p| p.len),
        }
    }

    /// Bytes of the whole file.
    #[must_use]
    pub fn file_len(&self) -> u64 {
        HEADER_LEN as u64 + u64::from(self.image_len)
    }

    /// The bytes to sign.
    #[must_use]
    pub fn to_signed_bytes(&self) -> [u8; SIGNED_LEN] {
        let mut b = [0; SIGNED_LEN];
        b[..4].copy_from_slice(&MAGIC);
        b[4..8].copy_from_slice(&self.board.to_le_bytes());
        b[8..12].copy_from_slice(&self.image_len.to_le_bytes());
        b[12..16].copy_from_slice(&self.build.to_le_bytes());
        b[16..PARTS].copy_from_slice(&self.version);
        let parts = [(Kind::Firmware, self.firmware), (Kind::Rune, self.rune)];
        let there = parts.into_iter().filter_map(|(kind, p)| Some((kind, p?)));
        for ((kind, p), e) in there.zip(b[PARTS..].as_chunks_mut::<ENTRY>().0) {
            e[..4].copy_from_slice(&(kind as u32).to_le_bytes());
            e[4..8].copy_from_slice(&p.len.to_le_bytes());
            e[8..12].copy_from_slice(&p.interface.to_le_bytes());
            e[16..].copy_from_slice(&p.sha256);
        }
        b
    }

    /// Read the header at the start of `file`: signed twice by one of `keys`
    /// (several, so that a key can be replaced) and meant for `board`.
    ///
    /// Takes 24 KB of stack, and some 50 ms on the device.
    pub fn open(file: &[u8], keys: &[PublicKey], board: u32) -> Result<Header, Error> {
        // Something else altogether, however short it is.
        if !file.iter().zip(MAGIC).all(|(a, b)| *a == b) {
            return Err(Error::Format);
        }
        let b = file.first_chunk::<HEADER_LEN>().ok_or(Error::Short)?;
        let (signed, signatures) = b.split_first_chunk::<SIGNED_LEN>().ok_or(Error::Short)?;
        let signatures = signatures.first_chunk().ok_or(Error::Short)?;
        if !keys.iter().any(|k| is_signed(UPDATE, signed, signatures, k)) {
            return Err(Error::Signature);
        }
        let h = Header { is_signed: true, ..Header::parse(signed)? };
        if h.board != board {
            return Err(Error::Board);
        }
        if [h.firmware, h.rune].into_iter().flatten().any(|p| p.len < PART_MIN) {
            return Err(Error::Size);
        }
        if let (Some(f), Some(r)) = (h.firmware, h.rune)
            && !alike(f.interface, r.interface)
        {
            return Err(Error::Interface);
        }
        Ok(h)
    }

    /// Without a look at the signatures: only good for saying no.
    pub(crate) fn parse(b: &[u8; SIGNED_LEN]) -> Result<Header, Error> {
        let (mut firmware, mut rune) = (None, None);
        for e in &b[PARTS..].as_chunks::<ENTRY>().0[..2] {
            let mut sha256 = [0; 32];
            sha256.copy_from_slice(&e[16..]);
            let part = Some(Part { len: word(e, 4), interface: word(e, 8), sha256 });
            match word(e, 0) {
                k if k == Kind::Firmware as u32 => firmware = part,
                k if k == Kind::Rune as u32 => rune = part,
                _ => {}
            }
        }
        let mut version = [0; VERSION_MAX];
        version.copy_from_slice(&b[16..PARTS]);
        let (board, image_len, build) = (word(b, 4), word(b, 8), word(b, 12));
        let h = Header { board, image_len, build, firmware, rune, version, is_signed: false };
        // There is one way only to write a header. So this also refuses parts of
        // an unknown kind, twice the same or in another order, a wrong sum, and
        // anything in the reserved bytes or behind the version's end. A later
        // format may give them a meaning this one would miss.
        let known = Header::of(h.board, h.build, h.version(), firmware, rune).ok_or(Error::Format)?;
        if known.to_signed_bytes() != *b { Err(Error::Format) } else { Ok(h) }
    }
}

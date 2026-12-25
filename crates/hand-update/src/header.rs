//! The signed header of an update file.

use ed25519_dalek::{Signature, VerifyingKey};

use crate::{Error, alike};

/// Bytes of a header.
pub const HEADER_LEN: usize = 256;
/// The bytes in front of the signature, which it covers.
pub const SIGNED_LEN: usize = 192;
/// No part is shorter. The installer keeps the first bytes of a part back, and
/// the record of the Rune image knows its last ones.
pub const PART_MIN: u32 = 64;

const MAGIC: [u8; 4] = *b"HUP2";
const VERSION_MAX: usize = 48;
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

/// What an update file says about itself. Only [`Header::open`] makes one
/// from outside data, so on the device it is always a signed one.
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
    signature: [u8; 64],
}

fn word(b: &[u8], at: usize) -> u32 {
    let mut w = [0; 4];
    w.copy_from_slice(&b[at..at + 4]);
    u32::from_le_bytes(w)
}

impl Header {
    /// For the tool that makes update files, unsigned: see [`Header::signed`].
    /// `None` if there is no part, or together they are 4 GB, or `version` is
    /// longer than 48 bytes or holds a zero.
    #[must_use]
    pub fn of(board: u32, build: u32, version: &str, firmware: Option<Part>, rune: Option<Part>) -> Option<Header> {
        let v = version.as_bytes();
        if v.len() > VERSION_MAX || v.contains(&0) || (firmware.is_none() && rune.is_none()) {
            return None;
        }
        let mut padded = [0; VERSION_MAX];
        padded[..v.len()].copy_from_slice(v);
        let len = |p: Option<Part>| p.map_or(0, |p| p.len);
        let image_len = len(firmware).checked_add(len(rune))?;
        Some(Header { board, image_len, build, firmware, rune, version: padded, signature: [0; 64] })
    }

    /// A firmware alone, one that speaks with no Rune image.
    #[must_use]
    pub fn new(board: u32, build: u32, version: &str, len: u32, sha256: [u8; 32]) -> Option<Header> {
        Header::of(board, build, version, Some(Part { len, interface: 0, sha256 }), None)
    }

    /// The same with the signature of [`Header::to_signed_bytes`].
    #[must_use]
    pub fn signed(self, signature: [u8; 64]) -> Header {
        Header { signature, ..self }
    }

    /// The version for people.
    #[must_use]
    pub fn version(&self) -> &str {
        let n = self.version.iter().position(|&b| b == 0).unwrap_or(VERSION_MAX);
        core::str::from_utf8(&self.version[..n]).unwrap_or("")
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

    /// The first bytes of the file.
    #[must_use]
    pub fn to_bytes(&self) -> [u8; HEADER_LEN] {
        let mut b = [0; HEADER_LEN];
        b[..SIGNED_LEN].copy_from_slice(&self.to_signed_bytes());
        b[SIGNED_LEN..].copy_from_slice(&self.signature);
        b
    }

    /// Read the header at the start of `file`: signed by one of `keys`
    /// (several, so that a key can be replaced) and meant for `board`.
    pub fn open(file: &[u8], keys: &[[u8; 32]], board: u32) -> Result<Header, Error> {
        let b = file.first_chunk::<HEADER_LEN>().ok_or(Error::Short)?;
        if b[..4] != MAGIC {
            return Err(Error::Format);
        }
        let mut signature = [0; 64];
        signature.copy_from_slice(&b[SIGNED_LEN..]);
        let signature = Signature::from_bytes(&signature);
        // The strict check also refuses keys of small order, with which one
        // signature would fit many messages.
        let signed = keys.iter().filter_map(|k| VerifyingKey::from_bytes(k).ok());
        if !signed.into_iter().any(|k| k.verify_strict(&b[..SIGNED_LEN], &signature).is_ok()) {
            return Err(Error::Signature);
        }
        let h = Header::parse(b)?;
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

    /// Without a look at the signature: only good for saying no.
    pub(crate) fn parse(b: &[u8; HEADER_LEN]) -> Result<Header, Error> {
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
        let mut signature = [0; 64];
        signature.copy_from_slice(&b[SIGNED_LEN..]);
        let h =
            Header { board: word(b, 4), image_len: word(b, 8), build: word(b, 12), firmware, rune, version, signature };
        // There is one way only to write a header. So this also refuses parts of
        // an unknown kind, twice the same or in another order, a wrong sum, and
        // anything in the reserved bytes or behind the version's end. A later
        // format may give them a meaning this one would miss.
        let known = Header::of(h.board, h.build, h.version(), firmware, rune).ok_or(Error::Format)?;
        if known.to_signed_bytes() != b[..SIGNED_LEN] { Err(Error::Format) } else { Ok(h) }
    }
}

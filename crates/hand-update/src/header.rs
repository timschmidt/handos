//! The signed header of an update file.

use ed25519_dalek::{Signature, VerifyingKey};

use crate::Error;

/// Bytes of a header.
pub const HEADER_LEN: usize = 256;
/// The bytes in front of the signature, which it covers.
pub const SIGNED_LEN: usize = 192;

const MAGIC: [u8; 4] = *b"HUP1";
const VERSION_MAX: usize = 48;

/// What an update file says about itself. Only [`Header::open`] makes one
/// from outside data, so on the device it is always a signed one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// Which hardware the image is for.
    pub board: u32,
    pub image_len: u32,
    /// Rises with every release. Whether an older build may be installed is
    /// the caller's decision: the owner may want to go back.
    pub build: u32,
    pub sha256: [u8; 32],
    version: [u8; VERSION_MAX],
}

fn word(b: &[u8], at: usize) -> u32 {
    let mut w = [0; 4];
    w.copy_from_slice(&b[at..at + 4]);
    u32::from_le_bytes(w)
}

impl Header {
    /// For the tool that makes update files. `None` if `version` is longer
    /// than 48 bytes or holds a zero.
    #[must_use]
    pub fn new(board: u32, build: u32, version: &str, image_len: u32, sha256: [u8; 32]) -> Option<Header> {
        let v = version.as_bytes();
        if v.len() > VERSION_MAX || v.contains(&0) {
            return None;
        }
        let mut padded = [0; VERSION_MAX];
        padded[..v.len()].copy_from_slice(v);
        Some(Header { board, image_len, build, sha256, version: padded })
    }

    /// The version for people.
    #[must_use]
    pub fn version(&self) -> &str {
        let n = self.version.iter().position(|&b| b == 0).unwrap_or(VERSION_MAX);
        core::str::from_utf8(&self.version[..n]).unwrap_or("")
    }

    /// The bytes to sign; the file starts with them and the signature.
    #[must_use]
    pub fn to_signed_bytes(&self) -> [u8; SIGNED_LEN] {
        let mut b = [0; SIGNED_LEN];
        b[..4].copy_from_slice(&MAGIC);
        b[4..8].copy_from_slice(&self.board.to_le_bytes());
        b[8..12].copy_from_slice(&self.image_len.to_le_bytes());
        b[12..16].copy_from_slice(&self.build.to_le_bytes());
        b[16..64].copy_from_slice(&self.version);
        b[64..96].copy_from_slice(&self.sha256);
        b
    }

    /// Read the header at the start of `file`: signed by one of `keys`
    /// (several, so that a key can be replaced) and meant for `board`.
    pub fn open(file: &[u8], keys: &[[u8; 32]], board: u32) -> Result<Header, Error> {
        let b = file.get(..HEADER_LEN).ok_or(Error::Short)?;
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
        let mut version = [0; VERSION_MAX];
        version.copy_from_slice(&b[16..64]);
        let mut sha256 = [0; 32];
        sha256.copy_from_slice(&b[64..96]);
        let h = Header { board: word(b, 4), image_len: word(b, 8), build: word(b, 12), sha256, version };
        // Also refused: anything in the reserved bytes or behind the version's
        // end. A later format may give it a meaning this one would miss.
        let known = Header::new(h.board, h.build, h.version(), h.image_len, h.sha256);
        if known.is_none_or(|k| k.to_signed_bytes() != b[..SIGNED_LEN]) {
            return Err(Error::Format);
        }
        if h.board != board {
            return Err(Error::Board);
        }
        if h.image_len == 0 {
            return Err(Error::Size);
        }
        Ok(h)
    }
}

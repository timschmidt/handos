//! What a server says about its newest release: a small file beside the large
//! one, so that a device can show version, size and what is new before it
//! loads anything.
//!
//! It is signed like an update, by the same keys but for its own purpose, so
//! that nobody else can put words on the screen or send a device after a file.
//! It gives no right to install: that hangs on the update's own header alone.
//! A server can still keep a new release back, or show an older poster; then
//! the device hears of nothing new.
//!
//! | offset | size | field |
//! |---|---|---|
//! | 0 | 4 | `HPO1` |
//! | 4 | 4 | board |
//! | 8 | 4 | build |
//! | 12 | 4 | length of the notes, at most 400 |
//! | 16 | 48 | version, filled up with zeros |
//! | 64 | 8 | length of the update file |
//! | 72 | 32 | SHA-256 of the update file |
//! | 104 | 32 | SHA-256 of the notes |
//! | 136 | 72 | reserved, zero |
//! | 208 | 7,920 | both signatures of the above |
//! | 8,128 | | the notes, a text |
//!
//! Numbers are little-endian. The update file lies beside it as
//! `handos-BUILD.hup`.

use sha2::{Digest, Sha256};

use crate::header::{SIGNED_LEN, VERSION_MAX, pad, text, word};
use crate::signature::{POSTER, PublicKey, is_signed};
use crate::{Error, HEADER_LEN};

const MAGIC: [u8; 4] = *b"HPO1";
/// The notes have to fit one page of the device.
pub const NOTES_MAX: usize = 400;
/// The longest file.
pub const POSTER_MAX: usize = HEADER_LEN + NOTES_MAX;

/// A release that lies on a server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Poster {
    pub board: u32,
    pub build: u32,
    /// Bytes of the update file, and their SHA-256.
    pub file_len: u64,
    pub sha256: [u8; 32],
    version: [u8; VERSION_MAX],
    notes_len: u32,
    notes: [u8; 32],
}

/// Whether the notes may be shown: short, and only letters and line breaks.
fn are_notes(notes: &str) -> bool {
    notes.len() <= NOTES_MAX && !notes.chars().any(|c| c.is_control() && c != '\n')
}

impl Poster {
    /// For the tool. `None` if version or notes are too long, or hold what
    /// cannot be shown.
    #[must_use]
    pub fn of(board: u32, build: u32, version: &str, file_len: u64, sha256: [u8; 32], notes: &str) -> Option<Poster> {
        let fits = are_notes(notes) && !version.chars().any(char::is_control);
        let version = pad(version).filter(|_| fits)?;
        let (notes_len, notes) = (notes.len() as u32, Sha256::digest(notes).into());
        Some(Poster { board, build, file_len, sha256, version, notes_len, notes })
    }

    #[must_use]
    pub fn version(&self) -> &str {
        text(&self.version)
    }

    /// The bytes to sign.
    #[must_use]
    pub fn to_signed_bytes(&self) -> [u8; SIGNED_LEN] {
        let mut b = [0; SIGNED_LEN];
        b[..4].copy_from_slice(&MAGIC);
        b[4..8].copy_from_slice(&self.board.to_le_bytes());
        b[8..12].copy_from_slice(&self.build.to_le_bytes());
        b[12..16].copy_from_slice(&self.notes_len.to_le_bytes());
        b[16..64].copy_from_slice(&self.version);
        b[64..72].copy_from_slice(&self.file_len.to_le_bytes());
        b[72..104].copy_from_slice(&self.sha256);
        b[104..136].copy_from_slice(&self.notes);
        b
    }

    /// Reads a whole file, and its notes: signed twice by one of `keys`, and
    /// meant for `board`. Takes as much stack as [`Header::open`](crate::Header::open).
    pub fn open<'f>(file: &'f [u8], keys: &[PublicKey], board: u32) -> Result<(Poster, &'f str), Error> {
        if !file.iter().zip(MAGIC).all(|(a, b)| *a == b) {
            return Err(Error::Format);
        }
        let (head, notes) = file.split_first_chunk::<HEADER_LEN>().ok_or(Error::Short)?;
        let (signed, signatures) = head.split_first_chunk::<SIGNED_LEN>().ok_or(Error::Short)?;
        let signatures = signatures.first_chunk().ok_or(Error::Short)?;
        if !keys.iter().any(|k| is_signed(POSTER, signed, signatures, k)) {
            return Err(Error::Signature);
        }
        let notes = core::str::from_utf8(notes).map_err(|_| Error::Format)?;
        let mut sha256 = [0; 32];
        sha256.copy_from_slice(&signed[72..104]);
        let mut len = [0; 8];
        len.copy_from_slice(&signed[64..72]);
        let version = core::str::from_utf8(&signed[16..64]).map_err(|_| Error::Format)?.trim_end_matches('\0');
        let (theirs, build) = (word(signed, 4), word(signed, 8));
        let p = Poster::of(theirs, build, version, u64::from_le_bytes(len), sha256, notes).ok_or(Error::Format)?;
        // One way only to write it, as for a header. This compares the notes too.
        if p.to_signed_bytes() != *signed {
            return Err(Error::Format);
        }
        if p.board != board { Err(Error::Board) } else { Ok((p, notes)) }
    }
}

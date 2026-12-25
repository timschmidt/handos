//! Signed firmware updates.
//!
//! An update file is a 256-byte [`Header`] followed by the image exactly as
//! it goes into a firmware slot. The header holds the image's length and
//! SHA-256 and is signed, so one signature covers everything, and it is
//! checked before a single byte is written.
//!
//! [`Installer`] writes the image into the slot that is not running. The
//! image may come from the card, the network or a cable, in pieces of any
//! size. What this crate guarantees, at whatever point the power fails:
//!
//! * nothing outside the target slot is ever erased or written, so the
//!   running firmware stays whole;
//! * the caller gets a [`Verified`] only after the whole image was read back
//!   from flash and matched the signed hash. [`boot`] asks for one before it
//!   selects the slot for the next start.
//!
//! Until that selection the old firmware starts; an update that was cut off
//! begins again from the start. After it the new firmware has one start to
//! prove itself; [`boot`] tells how.
//!
//! Header, little-endian:
//!
//! | offset | size | field |
//! |---|---|---|
//! | 0 | 4 | magic `HUP1` |
//! | 4 | 4 | board: which hardware the image is for |
//! | 8 | 4 | image length |
//! | 12 | 4 | build number, rising with every release |
//! | 16 | 48 | version for people, UTF-8, padded with zeros |
//! | 64 | 32 | SHA-256 of the image |
//! | 96 | 96 | reserved, zero (refused otherwise) |
//! | 192 | 64 | Ed25519 signature of bytes 0 to 191 |

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

pub mod boot;
mod header;
mod install;

pub use header::{HEADER_LEN, Header, SIGNED_LEN};
pub use install::{Installer, SECTOR, Slot, Verified};

/// The board number of the LilyGO T-Deck Pro in update files.
pub const BOARD_T_DECK_PRO: u32 = u32::from_le_bytes(*b"TDP1");

/// Why an update was refused or stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Fewer bytes than a header.
    Short,
    /// Not an update file, or one of a later format.
    Format,
    /// Not signed by a key this device trusts, or damaged.
    Signature,
    /// For other hardware.
    Board,
    /// The image is empty or larger than the slot.
    Size,
    /// The slot or the work buffer does not suit the flash.
    Setup,
    /// A piece that leaves a gap, or lies beyond the image's end.
    Order,
    /// The image does not match its hash.
    Hash,
    /// The flash does not hold what was written.
    Verify,
    /// The flash driver reported an error.
    Flash,
    /// Not possible now: already failed, or not all of the image is there.
    State,
}

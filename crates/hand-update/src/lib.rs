//! Signed updates of the firmware and the Rune image.
//!
//! An update file is a [`Header`] with two signatures, followed by its parts: a
//! firmware, a Rune image, or both in this order, each exactly as it goes into
//! the flash. The header holds the length, the interface version and the SHA-256
//! of each part, so the signatures under it cover everything, and they are
//! checked before a single byte is written. Both have to be right: Ed25519, and
//! one that stays good when there are quantum computers. `signature` says which
//! and why.
//!
//! On the device, [`Device`] decides and [`Installer`] writes:
//!
//! 1. [`Header::open`] takes the first [`HEADER_LEN`] bytes of a file, and
//!    [`Device::plan`] says what of it may be installed, or why not.
//! 2. [`Check`] goes through a file that is on the card, before anything is
//!    erased for it.
//! 3. [`Device::installer`] begins with the part that is next. The bytes may
//!    come from the card, the network or a cable, in pieces of any size.
//! 4. [`Installer::verify`] reads the part back, and [`Device::finish`] makes it
//!    count. If the file brings a Rune image, [`Device::note`] keeps its header
//!    in the flash first ([`Plan::needs_note`]).
//! 5. At every start, and when a trial is passed, [`Device::waiting`] says
//!    whether a Rune image is still to come: back to step 2 with the same file.
//!
//! 6. Before Rune starts, [`Device::rune_start`] says whether and with which hash.
//!
//! What this crate guarantees, at whatever point the power fails:
//!
//! * nothing older than what is installed, and no firmware of the same build, is
//!   installed without [`Ask::OwnerAgreed`]: only a [`Plan`] leads to a
//!   [`Verified`] that can be selected;
//! * the running firmware is never erased, and the other one not while the
//!   running one is on trial: the device always starts;
//! * the Rune image is not touched before the firmware that it belongs to is
//!   confirmed. An old firmware that comes back after a trial finds its own;
//! * a part gets its first bytes only after everything else was read back and
//!   matched the signed hash. An unfinished one is not taken for an image.
//!
//! [`device`] says why in this order, [`boot`] how the slot is selected.
//!
//! Header, little-endian:
//!
//! | offset | size | field |
//! |---|---|---|
//! | 0 | 4 | magic `HUP3` |
//! | 4 | 4 | board: which hardware the update is for |
//! | 8 | 4 | length of everything behind the header |
//! | 12 | 4 | build number, rising with every release |
//! | 16 | 48 | version for people, UTF-8, padded with zeros |
//! | 64 | 48 | first part |
//! | 112 | 48 | second part, or zeros |
//! | 160 | 48 | reserved, zero (refused otherwise) |
//! | 208 | 64 | Ed25519 signature of `HandOS update 3`, a zero and bytes 0 to 207 |
//! | 272 | 7856 | SLH-DSA-SHA2-128s signature of bytes 0 to 207, with the first 16 of these as its context |
//!
//! A part; a firmware comes before a Rune image, and none twice:
//!
//! | offset | size | field |
//! |---|---|---|
//! | 0 | 4 | 1 firmware, 2 Rune image |
//! | 4 | 4 | length, at least 64 |
//! | 8 | 4 | version of the interface between HandOS and Rune |
//! | 12 | 4 | reserved, zero |
//! | 16 | 32 | SHA-256 |
//!
//! **Another key.** The keys that a firmware trusts are a list. So a release that
//! is signed with the old key and has old and new key built in brings the new
//! one, and later releases can be signed with that. The one after it may drop
//! the old key. This helps against a key that gets old, not against one that is
//! stolen: whoever has it can sign such a release, too.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

pub mod boot;
pub mod device;
mod header;
mod install;
mod old;
mod poster;
mod signature;
mod stamp;

pub use device::{Ask, Device, Done, Known, Layout, Plan, ROOM, RUNE_KEPT, placed};
pub use header::{HEADER_LEN, Header, Kind, PART_MIN, Part, SIGNED_LEN};
pub use install::{Check, Installer, SECTOR, Slot, Verified};
pub use old::Old;
pub use poster::{NOTES_MAX, POSTER_MAX, Poster};
#[cfg(feature = "sign")]
pub use signature::Secret;
pub use signature::{KEY_LEN, PublicKey};
pub use stamp::{Stamp, alike};

/// The board number of the LilyGO T-Deck Pro in update files.
pub const BOARD_T_DECK_PRO: u32 = u32::from_le_bytes(*b"TDP1");

/// Why an update was refused or stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The file ends too early.
    Short,
    /// Not an update file, or one of a later format.
    Format,
    /// Not signed by a key this device trusts, or damaged. Also a Rune image in
    /// place that came with no signed file.
    Signature,
    /// For other hardware.
    Board,
    /// A part is too short for an image, or larger than its place.
    Size,
    /// Older than what is installed, and the owner did not ask for that.
    Older,
    /// HandOS and Rune would not understand each other afterwards.
    Interface,
    /// Everything in the file is installed already; or there is no Rune image.
    Nothing,
    /// The layout or the work buffer does not suit the flash.
    Setup,
    /// A piece that leaves a gap, or lies beyond the file's end.
    Order,
    /// A part does not match its hash.
    Hash,
    /// The flash does not hold what was written.
    Verify,
    /// The flash driver reported an error.
    Flash,
    /// Not possible now: already failed, not all of a part is there, the running
    /// firmware is on trial, or a Rune image is still to come first.
    State,
}

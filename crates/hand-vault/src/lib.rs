#![doc = include_str!("../THREATS.md")]
//!
//! # The parts
//!
//! - [`lock`]: the PIN or passphrase, wrong tries, recovery code, in flash.
//! - [`keys`]: the keys in memory, one per purpose, and sealing with them.
//! - [`entry`]: what the vault holds, sealed so that a list needs no secrets.
//! - [`stamp`]: how a device knows its own backups.
//! - [`export`] and [`csv`]: files in and out. [`generate`]: new passwords.
//!
//! The forms in flash and in files are in `FORMAT.md` beside this crate.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod csv;
#[cfg(all(test, target_os = "linux"))]
mod depth_tests;
pub mod entry;
pub mod export;
pub mod generate;
pub mod kdf;
pub mod keys;
pub mod lock;
#[cfg(test)]
mod pim_tests;
pub mod secret;
pub mod stamp;
#[cfg(test)]
mod testing;
mod tries;

use embedded_storage_async::nor_flash::NorFlashErrorKind;

/// One unit of the memory that [`kdf`] works in.
pub use argon2::Block;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The flash driver reports an error, or what was written does not read back.
    Flash(NorFlashErrorKind),
    /// There is no lock in this partition yet.
    NotSetUp,
    /// There was a lock, and no copy of it is readable.
    Damaged,
    /// Too many wrong tries: milliseconds until the next one is taken.
    Wait(u64),
    /// Wrong PIN, passphrase or recovery code; milliseconds until the next try is taken.
    Wrong(u64),
    /// The lock was made on another device and is tied to it.
    OtherDevice,
    /// No key for this in memory.
    Locked,
    /// Sealed under another key, or changed since.
    Refused,
    /// A PIN or passphrase of a length that is not taken.
    Length,
    /// The working memory is smaller than the lock or the file asks for.
    Memory,
    /// The generator of random numbers has none, or repeats itself.
    NoRandom,
    /// The buffer given is too small, or the entry too long.
    NoSpace,
    /// Contents that no version of this code has written, or a newer one.
    Malformed,
}

/// The hardware generator has no entropy at the moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoRandom;

impl From<NoRandom> for Error {
    fn from(_: NoRandom) -> Self {
        Error::NoRandom
    }
}

/// The hardware generator. It must refuse while its entropy source is off.
pub trait Random {
    fn fill(&mut self, out: &mut [u8]) -> Result<(), NoRandom>;
}

/// The longest start of `s` that is at most `max` bytes.
pub(crate) fn cut(s: &str, max: usize) -> &str {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s.get(..end).unwrap_or("")
}

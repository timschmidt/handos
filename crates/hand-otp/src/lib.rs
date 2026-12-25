//! One-time codes: HOTP (RFC 4226) and TOTP (RFC 6238), base32 and `otpauth://` addresses as QR codes and
//! export files carry them. Storage and encryption of the secrets belong to the vault, not here.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

pub mod base32;
pub mod entry;
pub mod otp;
pub mod uri;

pub use entry::{Entry, Kind, Text};
pub use otp::{Algorithm, Code};

//! Bluetooth LE keyboards: the device is the central, a keyboard the
//! peripheral that speaks HID over GATT.
//!
//! | Module | What it does |
//! |---|---|
//! | [`line`] | what the interface orders, and what it hears |
//! | [`bond`] | what is kept of a paired keyboard |
//! | [`advert`] | what a device tells about itself before any connection |
//! | [`guard`] | stands between the controller and the host stack |
//! | [`gatt`] | finds the keys of a keyboard |
//! | [`host`] | looks, pairs, connects, and passes keys on |
//!
//! The last three need the feature `host`, and with it `trouble-host`. That does
//! connections, pairing and encryption. It never sees a message of the
//! attribute protocol, by which a keyboard says everything else: an empty one
//! would end it in a panic (`tests/plain.rs`), and what we need of that protocol
//! is less than what it would bring.
//!
//! # Who can type
//!
//! A key passes only if all of this holds: the link is encrypted; the key for
//! that came from a pairing with LE Secure Connections that the owner has begun
//! here, and has either typed the passkey for or said yes to without one; and the
//! report comes from a place of the keyboard's that was looked up over this
//! link or, encrypted with the same key, over the one before it.
#![no_std]
#![forbid(unsafe_code)]

pub mod advert;
pub mod bond;
#[cfg(feature = "host")]
pub mod gatt;
#[cfg(feature = "host")]
pub mod guard;
#[cfg(feature = "host")]
pub mod host;
pub mod line;
#[cfg(feature = "host")]
pub mod trace;

pub use bond::{Address, Bond, Name};
pub use line::Line;

//! The memory card as a USB drive, over any controller that has a driver for
//! `embassy-usb-driver`.
//!
//! | Module | What |
//! |---|---|
//! | [`scsi`] | what a command of the computer means: [`scsi::Plan`] |
//! | [`bot`] | moves a command, its data and its answer: Bulk-Only Transport |
//! | [`control`] | who we are, and the requests beside the data |
//! | [`watch`] | when it is over: [`watch::Judge`]; and whether a computer or a charger is there |
//! | [`session`] | all of it from the first to the last: [`lend`] |
//! | `fake` | with the feature `std`: a controller and a computer for tests |
//!
//! The computer is a stranger. Nothing it sends makes this code panic, touch a
//! sector outside the card, or write one that it may not. Nothing here allocates.
//!
//! The transport and the commands come from Orpheus; see `docs/VENDORED.md`.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(feature = "std")]
extern crate std;

pub mod bot;
pub mod control;
#[cfg(feature = "std")]
pub mod fake;
pub mod scsi;
pub mod session;
pub mod watch;

pub use control::Identity;
pub use session::{Look, Outside, Progress, Summary, lend};
pub use watch::End;

/// Bytes of a packet at full speed, the only speed of the ESP32-S3.
pub const PACKET: u16 = 64;

//! HandOS offline maps.
//!
//! One `.hmap` file holds an area: vector tiles at a few zoom levels, a name
//! index and the source's attribution. `cargo xtask maps build` makes it on a
//! PC; the device reads it from the card. The format is described in
//! `docs/MAP-FORMAT.md` and defined by [`format`].
//!
//! - [`format`]: header, tile addressing, feature encoding.
//! - [`draw`]: a tile to a 256 × 256 one-bit picture, with an 8 KiB scratch.
//! - [`names`]: search keys and the binary search over the name index.
//!
//! The crate allocates nothing and does no I/O. Callers read byte ranges and
//! pass them in, so the same code runs on the device and on a PC.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod draw;
pub mod format;
pub mod names;

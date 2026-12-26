//! What the decoders of sound, tags and pictures share.
//!
//! * [`source`]: [`ByteSource`], a decoder's view of a stream (peek across the wrap, consume, position),
//!   [`SeekSource`], and [`SliceSource`], an in-memory source that can imitate a ring for tests.
//! * [`ring`]: [`StreamRing`], the ring between the storage task and a decoder, with read-ahead into the
//!   next file for gapless play.
//! * [`arena`]: [`Arena`], a bump allocator over a lent byte slice. A decoder takes all its memory from it
//!   when it opens and fails cleanly when the slice is too small.
//! * [`bits`], [`crc`]: a bit reader over a ring view, and the checksums the formats use.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

pub mod arena;
pub mod bits;
pub mod crc;
pub mod ring;
pub mod source;

pub use arena::{Arena, ArenaFull};
pub use ring::{StreamRing, Want};
pub use source::{ByteSource, SeekSource, SliceSource, SourceError, View, WindowSource};

/// The most bytes a decoder may ask its source to hold at once. A ring must
/// be larger than this plus one read burst.
pub const MAX_PEEK: usize = 28 * 1024;

//! Sound files to samples: WAV, MP3, FLAC, Ogg Vorbis and Ogg Opus.
//!
//! * [`probe`]: what a file is, by content, with the extension as tie-break.
//! * [`Decoder`]: the trait every codec implements: inspect (how much memory),
//!   open, decode, seek. [`any`] picks the codec for a probed [`Format`].
//! * [`stream`]: what a decoder says about a stream, sample blocks, errors.
//! * [`wav`] (with AIFF, AU and ADPCM), [`mp3`], [`flac`], [`vorbis`], [`opus`]:
//!   the codecs, one Cargo feature each; [`ogg`] is shared by the last two.
//!
//! A decoder reads from a [`ByteSource`], usually the [`StreamRing`] the storage
//! task fills, and takes all of its memory from an [`Arena`] the caller lends.
//! It never waits: with too few bytes at hand it answers how many it needs.
//! Output is interleaved, `i16`, or `i32` at the top of the word for more than
//! 16 bits.
//!
//! Arena sizes for ordinary stereo files: WAV 3 KB, MP3 21 KB, FLAC 34 KB (67
//! KB at 8192-sample blocks), Opus 40 to 50 KB, Vorbis 50 to 55 KB (at most
//! 72). Opus, Vorbis and MP3 compute in `f32`.
//!
//! Origins and licences: the Opus decoder is a port of libopus 1.5.2
//! (BSD-3-Clause), the MP3 frame decoder is taken from mbop3 0.1.0 (MIT or
//! Apache-2.0), itself a port of minimp3 (CC0); see `licenses/`. One table of
//! the Vorbis decoder is lewton's copy (MIT or Apache-2.0) of the one in the
//! specification. Everything else was written for the crate itself.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

#[cfg(any(feature = "wav", feature = "mp3", feature = "flac", feature = "vorbis", feature = "opus"))]
pub mod any;
#[cfg(all(test, any(feature = "wav", feature = "vorbis", feature = "opus")))]
mod card;
pub mod decoder;
#[cfg(feature = "flac")]
pub mod flac;
#[cfg(feature = "mp3")]
pub mod mp3;
#[cfg(any(feature = "vorbis", feature = "opus"))]
pub mod ogg;
#[cfg(feature = "opus")]
pub mod opus;
pub mod probe;
pub mod stream;
#[cfg(feature = "vorbis")]
pub mod vorbis;
#[cfg(feature = "wav")]
pub mod wav;

pub use decoder::{Decoder, Plan, SeekStep};
/// The most bytes any decoder asks for at once: a frame of FLAC. The others
/// keep to [`MAX_PEEK`].
#[cfg(feature = "flac")]
pub const MAX_NEED: usize = flac::MAX_FRAME;
#[cfg(not(feature = "flac"))]
pub const MAX_NEED: usize = MAX_PEEK;
pub use hand_stream::{
    Arena, ArenaFull, ByteSource, MAX_PEEK, SeekSource, SliceSource, SourceError, StreamRing, View, WindowSource,
};
pub use hand_stream::{arena, bits, crc, ring, source};
pub use probe::{Format, OggCodec, Probe, probe};
pub use stream::{
    CodecId, ContainerInfo, DecodeError, Gapless, OpenError, PcmBlock, SampleKind, Step, StreamInfo, Unsupported,
};

//! Recording without hardware.
//!
//! ```text
//! mic ─DMA─► capture ring ─► [low-cut, AGC, meter, VOX] ─► encoder ─► write-behind ring ─► card
//!                              chain::Chain                 encoder    ring::WriteBehind
//! ```
//!
//! * [`encoder`]: WAV PCM 16-bit ([`wav`]), IMA ADPCM in WAV ([`adpcm`]) and
//!   FLAC levels 0–2 with a fixed block size ([`flac`]). Each produces
//!   whole blocks into a caller's buffer and a header that can be
//!   rewritten in place while the file grows (every 10 s, so a power loss
//!   costs at most that much).
//! * [`chain`]: the per-block processing: first-order low-cut, a slow
//!   feed-forward AGC with a limiter ([`agc`]), the peak meter with hold
//!   and clip ([`meter`]) and voice activation with a hang time ([`vox`]).
//! * [`ring`]: the write-behind buffer between the encoder and the card:
//!   index arithmetic only (the bytes are the caller's), writes in whole
//!   sectors at file offsets that are multiples of 512, a bounded latency,
//!   and blocks that do not fit counted as drops, never lost silently.
//! * [`session`]: the recorder's state machine (start, pause, marks,
//!   automatic split, the time limit, card full at 1 MiB free, header
//!   rewrites).
//! * [`probe`]: whether a slot of the microphone's line carries sound at all.
//! * [`name`]: `/Recordings/REC-YYYYMMDD-HHMMSS.ext`, or a counter when the
//!   clock is not set.
//! * [`fake`]: a fake ADC (tones, noise, speech-like bursts) for tests.
//!
//! `no_std`, no allocation, no `unsafe`: every buffer is the caller's.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

pub mod adpcm;
pub mod agc;
pub mod bits;
pub mod chain;
pub mod encoder;
pub mod fake;
pub mod flac;
pub mod meter;
pub mod name;
pub mod probe;
pub mod ring;
pub mod session;
pub mod vox;
pub mod wav;

pub use encoder::{Encoder, Format, Params};

/// Recording quality: the sample rate.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Quality {
    /// 16 kHz.
    Voice,
    /// 44.1 kHz.
    #[default]
    Standard,
    /// 48 kHz.
    High,
}

impl Quality {
    #[must_use]
    pub const fn rate(self) -> u32 {
        match self {
            Quality::Voice => 16_000,
            Quality::Standard => 44_100,
            Quality::High => 48_000,
        }
    }

    #[must_use]
    pub const fn from_index(i: i16) -> Quality {
        match i {
            0 => Quality::Voice,
            2 => Quality::High,
            _ => Quality::Standard,
        }
    }
}

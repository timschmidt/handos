//! Music: the card's library, the queue, and sound without gaps.
//!
//! ```text
//!  screens          card                 decoder            converter
//!  [`Music`]  ───►  [`Reader`]  ──────►  [`Engine`]  ────►  [`Speaker`]
//!   presses          files, library,      stream ring        frame ring
//!   what plays       queue, playlists     (bytes)            (samples)
//! ```
//!
//! Four pieces that share a [`Deck`], each for another task and none waiting
//! for another:
//!
//! * [`Music`] is what the screens see. It answers at once from what the reader
//!   has laid out, and only notes what is pressed.
//! * [`Reader`] goes along with whoever has the card and does one short piece
//!   of work at each [`step`](Reader::step): bytes for the decoder first, then
//!   everything that has more time. Between two steps the card is free.
//! * [`Engine`] decodes, whenever there is room for more sound.
//! * [`Speaker`] hands out samples, never waits, and makes volume, pause and
//!   fades, so that these act at once.
//!
//! How long the card may be silent is what lies in the two rings: with
//! [`STREAM`] and [`FRAMES`] 1.4 s of finished sound and the bytes of what
//! follows: the card may be silent for 1.8 s with WAV, 2.2 s with FLAC and
//! 4.6 s with the best MP3 (`tests/playback.rs`, `tests/codecs.rs`).
//!
//! On the ESP32-S3, built with `opt-level = "s"` (3 makes no codec but MP3
//! clearly faster): the engine's task needs 4 KB of stack with FLAC and MP3 and
//! 11 KB with Vorbis (its tables, while a song opens), Opus 8 KB; the reader's
//! task 13 KB; each plus what interrupts and a panic take. Counted in the
//! machine code without the calls through pointers, not measured.
//!
//! The memory is lent by the caller, all of it for PSRAM: see [`Memory`]. No
//! allocation, no `unsafe`, no floating point but in the decoders and for the
//! filters.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

mod engine;
mod front;
mod keep;
mod lists;
mod music;
mod reader;
mod shelf;
mod sound;

use core::cell::RefCell;
use core::fmt;
use core::sync::atomic::AtomicU32;
use embassy_sync::blocking_mutex::Mutex as Lock;
use embassy_sync::blocking_mutex::raw::RawMutex;
use embassy_sync::mutex::Mutex;
use embassy_sync::signal::Signal;
use hand_stream::StreamRing;

pub use engine::{Bench, Engine};
pub use front::{LISTS, Line, ROWS, Scan, Trouble};
pub use hand_library::List;
pub use hand_player::Repeat;
pub use music::Music;
pub use reader::{Did, Reader, Shelf};
pub use sound::{Out, Speaker};

/// Bytes of files that are read ahead.
pub const STREAM: usize = 128 * 1024;
/// Frames that are decoded ahead: 1.5 s at 44.1 kHz.
pub const FRAMES: usize = 64 * 1024;
/// The most memory that a decoder asks for: Vorbis with the largest blocks.
pub const ARENA: usize = 72 * 1024;
/// Songs in the queue at most. Of a longer list, a part is played.
pub const QUEUE: usize = hand_player::queue::EDIT_MAX;

/// Why something is not played or not done, as a sentence for people.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Complaint {
    Damaged,
    /// Not one of the kinds of sound file that can be played.
    Unknown,
    /// More than stereo.
    Channels,
    /// A sample rate far out of the usual.
    Rate,
    /// The file is not there any more.
    Gone,
    /// The card gives errors.
    Card,
    /// The card is full or protected.
    NotWritten,
    /// A list or a folder without anything to play.
    Empty,
}

impl Complaint {
    #[must_use]
    pub const fn sentence(self) -> &'static str {
        match self {
            Self::Damaged => "This file is damaged.",
            Self::Unknown => "This kind of file cannot be played.",
            Self::Channels => "Only mono and stereo can be played.",
            Self::Rate => "This sample rate cannot be played.",
            Self::Gone => "The file is no longer on the card.",
            Self::Card => "The card cannot be read.",
            Self::NotWritten => "Nothing can be saved on the card.",
            Self::Empty => "There is nothing to play here.",
        }
    }
}

impl fmt::Display for Complaint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.sentence())
    }
}

/// What the four pieces share.
pub struct Deck<'d, M: RawMutex> {
    pub(crate) sound: sound::Sound<'d, M>,
    pub(crate) stream: Mutex<M, engine::Stream<'d>>,
    pub(crate) front: Lock<M, RefCell<front::Front>>,
    /// The reader has something to do.
    pub(crate) card_wake: Signal<M, ()>,
}

/// Memory for the [`Deck`] and the pieces.
pub struct Memory<'d> {
    /// [`STREAM`] bytes; a power of two, at least 64 KB.
    pub stream: &'d mut [u8],
    /// [`FRAMES`] words; a power of two, at least 4096.
    pub frames: &'d [AtomicU32],
}

impl<'d, M: RawMutex> Deck<'d, M> {
    #[must_use]
    pub fn new(memory: Memory<'d>) -> Self {
        Self {
            sound: sound::Sound::new(memory.frames),
            stream: Mutex::new(engine::Stream { ring: StreamRing::new(memory.stream), now: None, next: None }),
            front: Lock::new(RefCell::new(front::Front::new())),
            card_wake: Signal::new(),
        }
    }

    #[must_use]
    pub fn music(&'d self) -> Music<'d, M> {
        Music::new(self)
    }

    /// There must be only one.
    pub fn reader(&'d self, shelf: &'d mut Shelf) -> Reader<'d, M> {
        Reader::new(self, shelf)
    }

    /// There must be only one. `arena` has [`ARENA`] bytes; with less, some
    /// files are refused.
    pub fn engine(&'d self, arena: &'d mut [u8], bench: &'d mut Bench) -> Engine<'d, M> {
        Engine::new(self, arena, bench)
    }

    /// There must be only one.
    pub fn speaker(&'d self) -> Speaker<'d, M> {
        Speaker::new(&self.sound)
    }

    pub(crate) fn with<R>(&self, f: impl FnOnce(&mut front::Front) -> R) -> R {
        self.front.lock(|x| f(&mut x.borrow_mut()))
    }
}

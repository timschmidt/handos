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
//! [`STREAM`] and [`FRAMES`] 0.7 s of finished sound and the bytes of what
//! follows: the card may be silent for 1.2 s with WAV, 1.6 s with FLAC and
//! 3.8 s with the best MP3 (`tests/playback.rs`, `tests/codecs.rs`).
//!
//! The memory is lent by the caller, all of it for PSRAM: see [`Memory`]. No
//! allocation, no `unsafe`, no floating point but in the decoders and for the
//! filters. A recorder can have [`STREAM`] bytes of it for as long as nothing
//! plays: see [`Loan`].
//!
//! # In the firmware
//!
//! Figures of code and stack are counted in the machine code for the
//! ESP32-S3, without interrupts and panics; times marked "about" are reckoned
//! from that. None is measured on the device.
//!
//! **Build.** Features `mp3` and `flac`, `opt-level = "s"`: about 261 KB; with
//! `vorbis` and `opus` too 420 KB. `M` is `CriticalSectionRawMutex`.
//!
//! **Memory**, all of it PSRAM, 440 KB: [`STREAM`] bytes, [`FRAMES`] words,
//! [`ARENA`] bytes (40 KB do for MP3 and FLAC), one [`Shelf`], [`Bench`],
//! [`Deck`] and [`Reader`]. Only the converter's buffer, below, is internal.
//!
//! **Threads.**
//!
//! | Piece | Where | Stack |
//! |---|---|---|
//! | [`Music`] | in `hand_system::Joined`, the interface's thread | |
//! | [`Reader`] | its own thread, core 0, priority 1 | 20 KB, PSRAM (needs 13) |
//! | [`Engine`] | its own thread, core 0, priority 2 | 8 KB, PSRAM (needs 4; Vorbis 11, Opus 8) |
//! | [`Speaker`] | a task of the hardware's thread, core 1, highest priority | (0.3 KB) |
//!
//! The engine takes about a quarter of a core at most, in pieces of some
//! milliseconds, and waits when the ring is full. It stands above the network
//! so that a TLS handshake does not stop the music.
//!
//! **The reader's loop.** Whoever mounts a card counts up a number.
//!
//! ```text
//! loop {
//!     lock the card's files
//!     another number than last time?  reader.set_card(files are there)
//!     keep asked for?                 reader.keep(card), then say it is done
//!     did = reader.step(card, ms)
//!     let go of the files
//!     did.changed: wake the interface
//!     did.urgent:  go on at once
//!     did.more:    sleep 1 ms, or nobody else ever gets the card
//!     else:        wait for reader.wanted(), 100 ms at most
//! }
//! ```
//!
//! A step takes 50 ms at most by the model of the tests (1 ms for an access,
//! 0.5 ms for a sector). Nobody may hold the card for more than a second while
//! music plays: installing an update pauses it.
//!
//! **Before the power goes and before the card is let go**: ask for `keep` and
//! wait for the answer, a second at most. It writes the place in the song; the
//! library and the queue are written as they arise. So the card must be mounted
//! for writing. From one that is not, single files play and a library that is
//! there already is used, but none is made and no place is kept.
//!
//! **The converter's task.** `hand_board::audio::START` when
//! [`Speaker::has_sound`] (wait for [`Speaker::ready`]), `STOP` after some seconds of [`Out::Silence`].
//! At [`Out::Rate`] play out, stop, set the clocks, go on.
//!
//! **Its buffer.** While the flash erases a sector (46 ms, measured on one
//! device; another or an older chip may take longer) both cores stand still and
//! PSRAM cannot be read. The DMA goes on, but only with what lies in internal
//! memory. With `d` the length of one descriptor, which is free only when
//! all of it was played:
//!
//! ```text
//! buffer  >=  46 ms  +  d  +  time to wake and to fill (10 ms allowed)
//!
//! 48 kHz, 2 x 16 bits = 192 bytes/ms;  d = 1024 bytes = 5.3 ms
//! 61.3 ms = 11.8 KB   ->  12 descriptors of 1024 bytes = 12,288 bytes = 64 ms
//! ```
//!
//! [`Speaker::fill`] makes 32 bits per sample, which would be twice as much. So
//! let it fill 64 frames on the stack, round them to 16 bits, and send
//! those in slots of 32 bits (`Data32Channel16`); there are 28 KB of internal
//! memory left. The price is noise at -98 dB, whatever the volume.
//!
//! **Several erases in a row** do not fit: each more takes 46 ms = 8.8 KB. And
//! that the task has the highest priority does not help it when the eraser is
//! on the other core and goes on at once. So the flash driver has to wait
//! after each erase, and after each 4 KB written, until the task says that its
//! buffer is full: 20 ms at most, and only while sound goes out. Then every
//! erase finds 64 ms. Meanwhile little is decoded: [`FRAMES`] last for some 12
//! erases. Before more than that (an update, erasing everything): pause.
//!
//! If the buffer runs dry all the same, the DMA stops at the end of its list
//! and must be started again; a circle would repeat the last 64 ms instead.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

mod adding;
mod engine;
mod front;
mod keep;
mod lists;
mod loan;
mod music;
mod reader;
mod shelf;
mod sound;
mod tempo;
mod words;

use core::cell::RefCell;
use core::sync::atomic::AtomicU32;
use embassy_sync::blocking_mutex::Mutex as Lock;
use embassy_sync::blocking_mutex::raw::RawMutex;
use embassy_sync::mutex::Mutex;
use embassy_sync::signal::Signal;
use hand_stream::StreamRing;

pub use engine::{Bench, Engine};
pub use front::{LISTS, Line, ROWS, Scan, Trouble};
/// Why something is not played or not done.
pub use hand_apps::services::MusicFault as Complaint;
pub use hand_library::List;
pub use hand_player::Repeat;
pub use loan::Loan;
pub use music::Music;
pub use reader::{Did, Reader, Shelf};
pub use sound::{Out, Speaker};

/// Bytes of files that are read ahead.
pub const STREAM: usize = 128 * 1024;
/// Frames that are decoded ahead: 0.7 s at 44.1 kHz.
pub const FRAMES: usize = 32 * 1024;
/// The most memory that a decoder asks for: Vorbis with the largest blocks. To
/// play slower or faster, 2.3 to 4 KB must be left.
pub const ARENA: usize = 72 * 1024;
/// Songs in the queue at most. Of a longer list, a part is played.
pub const QUEUE: usize = hand_player::queue::EDIT_MAX;

/// What the four pieces share.
pub struct Deck<'d, M: RawMutex> {
    pub(crate) sound: sound::Sound<'d, M>,
    /// `None` while somebody else has the memory: see [`Loan`].
    pub(crate) stream: Mutex<M, Option<engine::Stream<'d>>>,
    turn: Lock<M, RefCell<loan::Turn<'d>>>,
    lent: Signal<M, ()>,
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
            stream: Mutex::new(Some(engine::Stream { ring: StreamRing::new(memory.stream), now: None, next: None })),
            turn: Lock::new(RefCell::new(loan::Turn::Player)),
            lent: Signal::new(),
            front: Lock::new(RefCell::new(front::Front::new())),
            card_wake: Signal::new(),
        }
    }

    /// The song that can be heard, and the place in it in milliseconds.
    pub(crate) fn heard_ms(&self) -> Option<(u32, u32)> {
        let (start, frame) = self.sound.heard()?;
        Some((start.song, (frame * 1000 / u64::from(start.rate.max(1))) as u32))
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

    /// How often sound ran out in the middle of a song.
    #[must_use]
    pub fn starved(&self) -> u32 {
        self.sound.starved()
    }

    /// There must be only one.
    pub fn speaker(&'d self) -> Speaker<'d, M> {
        Speaker::new(&self.sound)
    }

    pub(crate) fn with<R>(&self, f: impl FnOnce(&mut front::Front) -> R) -> R {
        self.front.lock(|x| f(&mut x.borrow_mut()))
    }
}

/// The pieces work in threads of their own, on both cores.
const _: () = {
    use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex as M;
    const fn shared<T: Sync>() {}
    const fn moved<T: Send>() {}
    shared::<Deck<'static, M>>();
    moved::<(Music<'static, M>, Reader<'static, M>, Engine<'static, M>, Speaker<'static, M>)>();
};

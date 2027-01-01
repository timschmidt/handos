//! What the sound output plays, without the hardware.
//!
//! * [`tone`]: alarms, the sounds of a message, beeps. They are reckoned, not
//!   recorded, and need no card.
//! * [`rules`]: how loud each of them may be: volume, silent, night.
//! * [`line`]: what passes between the threads. The interface asks, a slow
//!   thread turns text and an app's files into samples, and the thread of the
//!   converter takes them.
//! * [`voice`]: that slow thread's work, a short piece at a time.
//! * [`output`]: all of it together, over the music, as the converter takes it.
//!
//! Nothing here ever reaches full level: headphones have no other limit.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod line;
pub mod output;
pub mod rules;
pub mod tone;
pub mod voice;

/// The converter's rate for all but music: the lowest at which it takes both a
/// clean alarm and speech, for its buffer lies in the scarce internal memory.
pub const RATE: u32 = 32_000;

pub use hand_speech::lexicon::Lexicon;
pub use line::Line;
pub use output::Output;
pub use rules::{Kind, Rules};
pub use tone::{Player, Tone};
pub use voice::Voice;

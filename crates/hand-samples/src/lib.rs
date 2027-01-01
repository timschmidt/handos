//! The apps of the folder `apps`, for owners who have no computer at hand. Each
//! gets a copy of their own, to use, read and change.
//!
//! The texts lie in flash packed with DEFLATE: 11 KB instead of 31.
//! `cargo xtask samples` packs them again when one has changed.

#![no_std]
#![forbid(unsafe_code)]

use hand_books::inflate::{Inflate, SCRATCH, Scratch, Status, WINDOW};

/// The memory that [`Sample::text`] needs.
pub const ROOM: usize = SCRATCH;
/// The longest text: all of it lies in the window of the unpacker.
pub const LONGEST: usize = WINDOW;

/// One app.
#[derive(Clone, Copy, Debug)]
pub struct Sample {
    /// Its `app.txt`.
    pub head: &'static str,
    /// 32 by 32, one bit each, as the launcher draws it.
    pub icon: &'static [u8; 128],
    packed: &'static [u8],
}

macro_rules! samples {
    ($($name:literal)*) => {
        &[$(Sample {
            head: include_str!(concat!("../../../apps/", $name, "/app.txt")),
            icon: include_bytes!(concat!("../../../apps/", $name, "/icon.bin")),
            packed: include_bytes!(concat!("../data/", $name, ".bin")),
        }),*]
    };
}

/// From the shortest to the longest text to read, but for the game.
pub static SAMPLES: &[Sample] = samples!["tip" "habits" "weather" "tables" "track" "mines"];

impl Sample {
    /// A line of its head, such as `name`; empty if there is none.
    #[must_use]
    pub fn says(&self, what: &str) -> &'static str {
        let mut lines = self.head.lines().filter_map(|l| l.split_once(':'));
        lines.find(|(k, _)| *k == what).map_or("", |(_, v)| v.trim())
    }

    /// The program, unpacked into `room` of [`ROOM`] bytes. `None` if that is
    /// smaller, or the flash is damaged.
    #[must_use]
    pub fn text<'a>(&self, room: &'a mut [u8]) -> Option<&'a str> {
        let run = Inflate::new().run(&mut Scratch::new(room)?, self.packed, true, LONGEST).ok()?;
        if run.status != Status::Done {
            return None;
        }
        core::str::from_utf8(room.get(..run.made)?).ok()
    }
}

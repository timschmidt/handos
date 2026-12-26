//! The games: one in memory, the others, the rules and the scores beside it,
//! and all of them in a `hand-settings` store of six flash sectors.
//!
//! **Wear.** A move writes nothing. A [`Shelf`] has news when a game is left,
//! ends, or was played for another [`KEEP_MS`](hand_games::shelf::KEEP_MS),
//! and [`Saves::work`] waits [`REST_MS`] between two rounds of writing. An hour
//! of one game without a break makes 12 records of some 300 bytes; games that
//! end after half a minute make some 130 (`hand-sim`'s tests measure it). Every
//! five or so of them cost an erased sector, one of six in turn.

use crate::finish;
use crate::kept::{Chip, Error};
use embedded_storage_async::nor_flash::NorFlash;
use hand_games::Shelf;
use hand_games::shelf::{PARTS, SLOT};
use hand_settings::Store;

const SECTORS: usize = 6;
/// Bytes of flash.
pub const SIZE: usize = SECTORS * hand_settings::SECTOR as usize;

/// Between two rounds of writing, however often somebody leaves a game. Less
/// than the 15 s for which the firmware goes on asking after the last touch.
const REST_MS: u64 = 10_000;
/// After a failure.
const FAILED_MS: u64 = 10 * 60_000;

/// The games of a device. The shelf takes 5 KB and belongs into PSRAM.
pub struct Saves<'m, F: NorFlash> {
    pub shelf: &'m mut Shelf,
    store: Store<Chip<F>, SECTORS, { PARTS as usize + 1 }>,
    /// Nothing is written before this time, ms.
    not_before: u64,
    /// The last writing failed, and nobody heard of it.
    failed: bool,
    /// Records written since the start, for the test of the wear.
    pub written: u32,
}

impl<'m, F: NorFlash> Saves<'m, F> {
    /// Fills an empty shelf with what was kept. An erased partition becomes an
    /// empty store.
    ///
    /// # Errors
    /// Those of the flash.
    pub fn mount(flash: F, shelf: &'m mut Shelf) -> Result<Self, Error<F>> {
        const { assert!(F::WRITE_SIZE <= 4 && F::ERASE_SIZE <= hand_settings::SECTOR as usize) };
        let mut store = finish(Store::mount(Chip::new(flash)))?;
        let mut buf = [0; SLOT];
        for part in 0..PARTS {
            // What cannot be read is a game less, not a system less.
            if let Ok(Some(n)) = finish(store.get(part.into(), &mut buf)) {
                shelf.load(part, &buf[..n.min(SLOT)]);
            }
        }
        Ok(Self { shelf, store, not_before: 0, failed: false, written: 0 })
    }

    /// Writes one part that has changed, if it is time. True if it did.
    pub fn work(&mut self, now: u64) -> bool {
        if now < self.not_before {
            return false;
        }
        let Some(part) = self.shelf.next_news() else { return false };
        if !self.write(part) {
            self.not_before = now + FAILED_MS;
        } else if self.shelf.next_news().is_none() {
            self.not_before = now + REST_MS;
        }
        true
    }

    /// Writes all that has changed now, before the device sleeps or switches
    /// off.
    pub fn keep(&mut self) {
        self.shelf.keep();
        while let Some(part) = self.shelf.next_news() {
            if !self.write(part) {
                return;
            }
        }
    }

    fn write(&mut self, part: u8) -> bool {
        let bytes = self.shelf.out(part);
        let done = if bytes.is_empty() {
            finish(self.store.remove(part.into())).is_ok()
        } else {
            finish(self.store.set(part.into(), bytes)).is_ok()
        };
        if done {
            self.shelf.stored(part);
            self.written += 1;
        }
        self.failed |= !done;
        done
    }

    /// True once if something could not be written.
    pub(crate) fn not_kept(&mut self) -> bool {
        core::mem::take(&mut self.failed)
    }
}

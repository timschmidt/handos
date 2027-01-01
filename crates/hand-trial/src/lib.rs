//! A new firmware that does not get well replaces itself by the old one.
//!
//! The boot loader that `espflash` brings starts a new image for ever: it is
//! built without `CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE`. But it does skip a
//! record of the boot data that says "invalid" (ESP-IDF 5.5.1,
//! `bootloader_common_loader.c`, `bootloader_common_ota_select_invalid`). So
//! the firmware on trial counts its own starts, and after [`TRIES`] that did
//! not get well it marks itself.
//!
//! The count is in the flash, in the same sector as the record and behind it,
//! where the boot loader does not look: one word for each start, written over
//! erased flash. So every kind of restart counts, also one by a watchdog or
//! after a power failure, and counting erases nothing. Storing any record
//! erases the count with it.
//!
//! What this cannot help against: a firmware that stops before it asks.
//! [`begin`] therefore comes as early as the flash can be used.
//!
//! [`fall`] is about how a firmware came to end itself, [`words`] about what it says then.
//! [`nap`] is the record of a trial of sleeping.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

pub mod fall;
pub mod nap;
pub mod words;

use embedded_storage_async::nor_flash::{MultiwriteNorFlash, NorFlash};
use hand_update::boot::{BootData, RECORD_LEN};
use hand_update::{Error, SECTOR};

/// So many starts may fail.
pub const TRIES: u32 = 3;

/// Where the count begins in the sector.
const TALLY: u32 = 64;
const _: () = assert!(TALLY as usize >= RECORD_LEN);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum Begin {
    /// This firmware is known to work.
    Settled,
    /// On trial, and this is start number `start`, from 1. Call [`healthy`]
    /// when all is well.
    Trial { start: u32 },
    /// It had its chances. The other firmware comes with the next restart:
    /// restart now.
    WentBack,
    /// It had its chances, but there is no other firmware.
    NoWayBack,
}

/// Counts this start, or gives up. `at` is where the partition `otadata`
/// begins in `flash`, `running` the number of the slot in use.
///
/// # Errors
/// Those of the flash. Go on then: nothing better is known.
pub async fn begin<F: MultiwriteNorFlash>(flash: &mut F, at: u32, running: u32) -> Result<Begin, Error> {
    let data = BootData::load(flash, at).await?;
    let Some(record) = data.confirm(running) else { return Ok(Begin::Settled) };
    let tally = at + record.sector * SECTOR as u32 + TALLY;
    let mut used = 0;
    while used < TRIES {
        let mut word = [0; 4];
        flash.read(tally + 4 * used, &mut word).await.map_err(|_| Error::Flash)?;
        // One that was cut off while it was written counts too.
        if word == [0xFF; 4] {
            flash.write(tally + 4 * used, &[0; 4]).await.map_err(|_| Error::Flash)?;
            return Ok(Begin::Trial { start: used + 1 });
        }
        used += 1;
    }
    let Ok(back) = data.reject(running) else { return Ok(Begin::NoWayBack) };
    back.store(flash, at).await?;
    Ok(Begin::WentBack)
}

/// The firmware works: from now on it is the one to go back to. True if that
/// was new.
///
/// # Errors
/// Those of the flash.
pub async fn healthy<F: NorFlash>(flash: &mut F, at: u32, running: u32) -> Result<bool, Error> {
    let Some(record) = BootData::load(flash, at).await?.confirm(running) else { return Ok(false) };
    record.store(flash, at).await?;
    Ok(true)
}

/// Somebody restarts the device on purpose, so this start was no failure: the
/// trial begins again. If the power fails here, the other firmware is next.
///
/// # Errors
/// Those of the flash.
pub async fn pardon<F: NorFlash>(flash: &mut F, at: u32, running: u32) -> Result<(), Error> {
    let Some(mut record) = BootData::load(flash, at).await?.confirm(running) else { return Ok(()) };
    // The same record as before: still on trial, nothing counted.
    let from = at + record.sector * SECTOR as u32;
    flash.read(from, &mut record.record).await.map_err(|_| Error::Flash)?;
    record.store(flash, at).await
}

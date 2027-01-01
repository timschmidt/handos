//! Back to the firmware in the other slot: the one from before the last update.
//!
//! It is still there, as an update writes only the slot that does not run. It
//! gets a trial as after an update, and if it does not get well this one is
//! back. The Rune image stays as it is, since there is one place for it: if it
//! does not fit the older firmware, apps wait until that one's file is
//! installed again.

use embedded_storage_async::nor_flash::{NorFlash, ReadNorFlash};
use sha2::{Digest, Sha256};

use crate::boot::BootData;
use crate::device::read;
use crate::header::{text, word};
use crate::{Device, Done, Error, SECTOR, Slot, Stamp};

/// Of Espressif's application image (ESP-IDF Programming Guide, "App Image
/// Format"): its first byte, the bytes of its header, and of that of a segment.
const MAGIC: u8 = 0xE9;
const HEAD: usize = 24;
const SEGMENT: u32 = 8;
const SEGMENTS_MAX: u8 = 16;
/// `esp_app_desc_t`, which begins the first segment: its mark, and where the
/// version lies in it.
const ABOUT: u32 = HEAD as u32 + SEGMENT;
const ABOUT_MAGIC: u32 = 0xABCD_5432;
const VERSION: usize = 16;
const VERSION_MAX: usize = 32;
/// So much of the last piece is looked at again: a stamp may lie across.
const TAIL: usize = Stamp::LEN;

/// A firmware that has worked on this device, and is whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Old {
    version: [u8; VERSION_MAX],
    pub stamp: Stamp,
    sha256: [u8; 32],
}

impl Old {
    /// The version for people.
    #[must_use]
    pub fn version(&self) -> &str {
        text(&self.version)
    }

    /// Reads the whole image in `slot`. `None` if it is not whole, or not a
    /// release of HandOS.
    async fn find<F: ReadNorFlash>(flash: &mut F, slot: Slot, buf: &mut [u8]) -> Result<Option<Old>, Error> {
        let buf = buf.get_mut(..TAIL + SECTOR).ok_or(Error::Setup)?;
        let mut head = [0; HEAD];
        read(flash, slot.start, &mut head).await?;
        // At 23 stands whether there is a hash behind it.
        if head[0] != MAGIC || head[23] != 1 || head[1] > SEGMENTS_MAX {
            return Ok(None);
        }
        let mut end = HEAD as u32;
        for _ in 0..head[1] {
            let mut segment = [0; SEGMENT as usize];
            if end.checked_add(SEGMENT).is_none_or(|e| e > slot.len) {
                return Ok(None);
            }
            read(flash, slot.start + end, &mut segment).await?;
            let after = (end + SEGMENT).checked_add(word(&segment, 4));
            // Whole words, as the chip wants them.
            let Some(after) = after.filter(|a| a.is_multiple_of(4) && *a < slot.len) else { return Ok(None) };
            end = after;
        }
        // Behind a sum of one byte, at the end of a block of 16.
        let end = (end + 1).next_multiple_of(16);
        if end + 32 > slot.len {
            return Ok(None);
        }
        let mut about = [0; VERSION + VERSION_MAX];
        read(flash, slot.start + ABOUT, &mut about).await?;
        if word(&about, 0) != ABOUT_MAGIC {
            return Ok(None);
        }

        let (mut hash, mut stamp, mut at) = (Sha256::new(), None, 0);
        buf.fill(0);
        while at < end {
            buf.copy_within(SECTOR.., 0);
            let n = (end - at).min(SECTOR as u32);
            let piece = &mut buf[..TAIL + n as usize];
            read(flash, slot.start + at, &mut piece[TAIL..]).await?;
            hash.update(&piece[TAIL..]);
            for s in Stamp::each(piece) {
                if *stamp.get_or_insert(s) != s {
                    return Ok(None);
                }
            }
            at += n;
        }
        let sha256: [u8; 32] = hash.finalize().into();
        let mut there = [0; 32];
        read(flash, slot.start + end, &mut there).await?;
        let mut version = [0; VERSION_MAX];
        version.copy_from_slice(&about[VERSION..]);
        Ok(stamp.filter(|s| s.build != 0 && there == sha256).map(|stamp| Old { version, stamp, sha256 }))
    }
}

impl Device<'_> {
    /// The firmware that can be gone back to. It has to have worked here, so
    /// one that failed its trial is none, and it has to be a release: what was
    /// built on somebody's desk may not know this layout of the flash.
    ///
    /// Reads all of it, some 5 MB. `buf` needs a sector and 32 bytes.
    /// [`Error::State`] while the running firmware is on trial.
    pub async fn old<F: ReadNorFlash>(&self, flash: &mut F, buf: &mut [u8]) -> Result<Option<Old>, Error> {
        self.layout.check(flash)?;
        self.settled(flash).await?;
        let other = 1u32.checked_sub(self.running).ok_or(Error::Setup)?;
        if !BootData::load(flash, self.layout.otadata).await?.has_worked(other) {
            return Ok(None);
        }
        Old::find(flash, self.free()?, buf).await
    }

    /// Selects it. The owner was asked before: with an older version old faults
    /// are back. It is read once more, and [`Error::State`] if it is not the
    /// same any longer. Until the last byte is written the running one counts.
    pub async fn go_back<F: NorFlash>(&self, flash: &mut F, old: &Old, buf: &mut [u8]) -> Result<Done, Error> {
        if self.old(flash, buf).await? != Some(*old) {
            return Err(Error::State);
        }
        for w in BootData::load(flash, self.layout.otadata).await?.swap(self.running)?.into_iter().flatten() {
            w.store(flash, self.layout.otadata).await?;
        }
        Ok(Done::Restart)
    }
}

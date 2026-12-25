//! The installer: writes the image into the unused slot, reads it back.

use embedded_storage_async::nor_flash::NorFlash;
use sha2::{Digest, Sha256};

use crate::{Error, Header};

/// The installer erases, writes and reads back this much at a time, and
/// needs a work buffer of this size.
pub const SECTOR: usize = 4096;

/// A firmware slot: an area of the flash. The caller must pass the one that
/// is not running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub start: u32,
    pub len: u32,
}

/// Proof that `slot` holds a complete image with a trusted signature. Only
/// [`Installer::verify`] makes one.
#[derive(Debug, PartialEq, Eq)]
pub struct Verified {
    slot: Slot,
    header: Header,
}

impl Verified {
    #[must_use]
    pub fn slot(&self) -> Slot {
        self.slot
    }
    #[must_use]
    pub fn header(&self) -> &Header {
        &self.header
    }
}

/// One update on its way into a slot: [`Installer::write`] for the pieces of
/// the image, then [`Installer::verify`] until it returns a [`Verified`].
///
/// An error of the flash or the hash ends the update; every later call then
/// answers [`Error::State`].
pub struct Installer<'b> {
    slot: Slot,
    header: Header,
    /// The sector being filled.
    buf: &'b mut [u8],
    received: u32,
    /// Bytes read back so far.
    checked: u32,
    hash: Sha256,
    failed: bool,
}

impl<'b> Installer<'b> {
    /// Writes nothing yet. `buf` must hold at least [`SECTOR`] bytes.
    pub fn new<F: NorFlash>(flash: &F, header: Header, slot: Slot, buf: &'b mut [u8]) -> Result<Self, Error> {
        let end = slot.start.checked_add(slot.len).ok_or(Error::Setup)?;
        let aligned = |v: u32| v.is_multiple_of(SECTOR as u32);
        let fits = SECTOR.is_multiple_of(F::ERASE_SIZE)
            && SECTOR.is_multiple_of(F::WRITE_SIZE)
            && SECTOR.is_multiple_of(F::READ_SIZE);
        if !fits || !aligned(slot.start) || !aligned(slot.len) || end as usize > flash.capacity() {
            return Err(Error::Setup);
        }
        if header.image_len == 0 || header.image_len > slot.len {
            return Err(Error::Size);
        }
        let buf = buf.get_mut(..SECTOR).ok_or(Error::Setup)?;
        Ok(Installer { slot, header, buf, received: 0, checked: 0, hash: Sha256::new(), failed: false })
    }

    #[must_use]
    pub fn header(&self) -> &Header {
        &self.header
    }

    /// Image bytes taken so far: where the next piece must start.
    #[must_use]
    pub fn received(&self) -> u32 {
        self.received
    }

    /// Progress in thousandths. Writing is the slow part and counts for 800.
    #[must_use]
    pub fn permille(&self) -> u16 {
        let len = u64::from(self.header.image_len.max(1));
        let p = (u64::from(self.received) * 800 + u64::from(self.checked) * 200) / len;
        p.min(1000) as u16
    }

    fn fail<T>(&mut self, e: Error) -> Result<T, Error> {
        self.failed = true;
        Err(e)
    }

    /// Take the image bytes `data`, which belong at `offset`. Bytes taken
    /// before are skipped, so a sender that missed an answer may repeat a
    /// piece. At most one sector is erased and written per 4096 bytes.
    pub async fn write<F: NorFlash>(&mut self, flash: &mut F, offset: u32, data: &[u8]) -> Result<(), Error> {
        if self.failed {
            return Err(Error::State);
        }
        let len = u32::try_from(data.len()).map_err(|_| Error::Order)?;
        let end = offset.checked_add(len).filter(|&e| e <= self.header.image_len).ok_or(Error::Order)?;
        if offset > self.received {
            return Err(Error::Order);
        }
        if end <= self.received {
            return Ok(());
        }
        let mut data = &data[(self.received - offset) as usize..];
        while !data.is_empty() {
            let at = self.received as usize % SECTOR;
            let n = data.len().min(SECTOR - at);
            self.buf[at..at + n].copy_from_slice(&data[..n]);
            self.hash.update(&data[..n]);
            let after = self.received + n as u32;
            if at + n == SECTOR || after == self.header.image_len {
                self.buf[at + n..].fill(0xFF);
                // Cleared once the sector is there: a call that failed or was
                // dropped in between must not be followed by another piece.
                self.failed = true;
                let from = self.slot.start + self.received - at as u32;
                if flash.erase(from, from + SECTOR as u32).await.is_err() {
                    return Err(Error::Flash);
                }
                if flash.write(from, self.buf).await.is_err() {
                    return Err(Error::Flash);
                }
                self.failed = false;
            }
            self.received = after;
            data = &data[n..];
        }
        if self.received == self.header.image_len {
            // What arrived must be right before reading it back is worth it.
            let digest: [u8; 32] = core::mem::take(&mut self.hash).finalize().into();
            if digest != self.header.sha256 {
                return self.fail(Error::Hash);
            }
        }
        Ok(())
    }

    /// Read back and hash the next sector; the result comes with the last.
    pub async fn verify<F: NorFlash>(&mut self, flash: &mut F) -> Result<Option<Verified>, Error> {
        if self.failed || self.received != self.header.image_len || self.checked == self.header.image_len {
            return Err(Error::State);
        }
        if flash.read(self.slot.start + self.checked, self.buf).await.is_err() {
            return self.fail(Error::Flash);
        }
        let n = (self.header.image_len - self.checked).min(SECTOR as u32);
        self.hash.update(&self.buf[..n as usize]);
        self.checked += n;
        if self.checked < self.header.image_len {
            return Ok(None);
        }
        let digest: [u8; 32] = core::mem::take(&mut self.hash).finalize().into();
        if digest != self.header.sha256 {
            return self.fail(Error::Verify);
        }
        Ok(Some(Verified { slot: self.slot, header: self.header }))
    }
}

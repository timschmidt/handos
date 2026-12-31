//! The installer: writes one part of an update to its place, reads it back.

use embedded_storage_async::nor_flash::NorFlash;
use sha2::{Digest, Sha256};

use crate::{Error, Header, Kind, Part};

/// The installer erases, writes and reads back this much at a time, and
/// needs a work buffer of this size.
pub const SECTOR: usize = 4096;
/// The first bytes of a part, which are written last of all. Until then it has
/// no beginning, and neither the boot loader nor HandOS takes it for an image.
pub(crate) const HEAD: usize = 32;

/// An area of the flash: a firmware slot that is not running, or the place of
/// the Rune image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub start: u32,
    pub len: u32,
}

/// Proof that `slot` holds a complete part with a trusted signature. Only
/// [`Installer::verify`] makes one.
#[derive(Debug, PartialEq, Eq)]
pub struct Verified {
    kind: Kind,
    slot: Slot,
    header: Header,
    planned: Option<bool>,
}

impl Verified {
    #[must_use]
    pub fn kind(&self) -> Kind {
        self.kind
    }
    #[must_use]
    pub fn slot(&self) -> Slot {
        self.slot
    }
    #[must_use]
    pub fn header(&self) -> &Header {
        &self.header
    }
    /// It began with a [`Plan`](crate::Plan), so it may be installed. The answer
    /// is that of [`Plan::needs_note`](crate::Plan::needs_note).
    pub(crate) fn needs_note(&self) -> Option<bool> {
        self.planned
    }
}

/// One part of an update on its way to its place: [`Installer::write`] for the
/// pieces, then [`Installer::verify`] until it returns a [`Verified`].
///
/// It counts from the end of the file's header and takes only what belongs to
/// its part. So the sender may go through the whole file, or begin at
/// [`Installer::received`] and stop when that says so.
///
/// An error of the flash or the hash ends the update; every later call then
/// answers [`Error::State`].
pub struct Installer<'b> {
    kind: Kind,
    slot: Slot,
    header: Header,
    part: Part,
    /// The sector being filled.
    buf: &'b mut [u8],
    head: [u8; HEAD],
    /// Bytes of the part taken so far.
    taken: u32,
    /// Bytes read back so far.
    checked: u32,
    hash: Sha256,
    failed: bool,
    planned: Option<bool>,
}

impl<'b> Installer<'b> {
    /// Writes the firmware in the file and reads it back, but it can never be
    /// selected: nobody asked whether it may be installed. For trying a sender
    /// on the PC. The device uses
    /// [`Device::installer`](crate::Device::installer).
    ///
    /// `buf` must hold at least [`SECTOR`] bytes.
    pub fn new<F: NorFlash>(flash: &F, header: Header, slot: Slot, buf: &'b mut [u8]) -> Result<Self, Error> {
        Installer::of(flash, header, Kind::Firmware, slot, buf, None)
    }

    pub(crate) fn of<F: NorFlash>(
        flash: &F,
        header: Header,
        kind: Kind,
        slot: Slot,
        buf: &'b mut [u8],
        planned: Option<bool>,
    ) -> Result<Self, Error> {
        let end = slot.start.checked_add(slot.len).ok_or(Error::Setup)?;
        let aligned = |v: u32| v.is_multiple_of(SECTOR as u32);
        let fits = SECTOR.is_multiple_of(F::ERASE_SIZE)
            && HEAD.is_multiple_of(F::WRITE_SIZE)
            && HEAD.is_multiple_of(F::READ_SIZE);
        if !fits || !aligned(slot.start) || !aligned(slot.len) || end as usize > flash.capacity() {
            return Err(Error::Setup);
        }
        let part = header.part(kind).ok_or(Error::Nothing)?;
        if part.len < crate::PART_MIN || part.len > slot.len {
            return Err(Error::Size);
        }
        let buf = buf.get_mut(..SECTOR).ok_or(Error::Setup)?;
        Ok(Installer {
            kind,
            slot,
            header,
            part,
            buf,
            head: [0; HEAD],
            taken: 0,
            checked: 0,
            hash: Sha256::new(),
            failed: false,
            planned,
        })
    }

    #[must_use]
    pub fn header(&self) -> &Header {
        &self.header
    }

    #[must_use]
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// Where the next piece must start, counted from the end of the header:
    /// everything before it is taken, or not needed. It is the header's
    /// `image_len` when nothing more is needed.
    #[must_use]
    pub fn received(&self) -> u32 {
        if self.taken == self.part.len { self.header.image_len } else { self.header.start(self.kind) + self.taken }
    }

    /// Progress in thousandths. Writing is the slow part and counts for 800.
    #[must_use]
    pub fn permille(&self) -> u16 {
        let len = u64::from(self.part.len.max(1));
        let p = (u64::from(self.taken) * 800 + u64::from(self.checked) * 200) / len;
        p.min(1000) as u16
    }

    fn fail<T>(&mut self, e: Error) -> Result<T, Error> {
        self.failed = true;
        Err(e)
    }

    /// Take the bytes `data` of the file, which lie at `offset` behind its
    /// header. Bytes taken before are skipped, so a sender that missed an
    /// answer may repeat a piece. At most one sector is erased and written per
    /// 4096 bytes.
    pub async fn write<F: NorFlash>(&mut self, flash: &mut F, offset: u32, data: &[u8]) -> Result<(), Error> {
        if self.failed {
            return Err(Error::State);
        }
        let len = u32::try_from(data.len()).map_err(|_| Error::Order)?;
        let end = offset.checked_add(len).filter(|&e| e <= self.header.image_len).ok_or(Error::Order)?;
        let next = self.received();
        if end <= next {
            return Ok(());
        }
        if offset > next {
            return Err(Error::Order);
        }
        let mut data = &data[(next - offset) as usize..];
        // The rest belongs to the next part.
        data = &data[..data.len().min((self.part.len - self.taken) as usize)];
        while !data.is_empty() {
            let at = self.taken as usize % SECTOR;
            let n = data.len().min(SECTOR - at);
            self.buf[at..at + n].copy_from_slice(&data[..n]);
            self.hash.update(&data[..n]);
            let after = self.taken + n as u32;
            if at + n == SECTOR || after == self.part.len {
                self.buf[at + n..].fill(0xFF);
                // Cleared once the sector is there: a call that failed or was
                // dropped in between must not be followed by another piece.
                self.failed = true;
                let from = self.slot.start + self.taken - at as u32;
                if flash.erase(from, from + SECTOR as u32).await.is_err() {
                    return Err(Error::Flash);
                }
                let mut skip = 0;
                if from == self.slot.start {
                    self.head.copy_from_slice(&self.buf[..HEAD]);
                    skip = HEAD;
                }
                if flash.write(from + skip as u32, &self.buf[skip..]).await.is_err() {
                    return Err(Error::Flash);
                }
                self.failed = false;
            }
            self.taken = after;
            data = &data[n..];
        }
        if self.taken == self.part.len {
            // What arrived must be right before reading it back is worth it.
            let digest: [u8; 32] = core::mem::take(&mut self.hash).finalize().into();
            if digest != self.part.sha256 {
                return self.fail(Error::Hash);
            }
        }
        Ok(())
    }

    /// Read back and hash the next sector; the result comes with the last,
    /// which also gives the part its beginning.
    pub async fn verify<F: NorFlash>(&mut self, flash: &mut F) -> Result<Option<Verified>, Error> {
        if self.failed || self.taken != self.part.len || self.checked == self.part.len {
            return Err(Error::State);
        }
        if flash.read(self.slot.start + self.checked, self.buf).await.is_err() {
            return self.fail(Error::Flash);
        }
        if self.checked == 0 {
            if self.buf[..HEAD] != [0xFF; HEAD] {
                return self.fail(Error::Verify);
            }
            self.buf[..HEAD].copy_from_slice(&self.head);
        }
        let n = (self.part.len - self.checked).min(SECTOR as u32);
        self.hash.update(&self.buf[..n as usize]);
        self.checked += n;
        if self.checked < self.part.len {
            return Ok(None);
        }
        let digest: [u8; 32] = core::mem::take(&mut self.hash).finalize().into();
        if digest != self.part.sha256 {
            return self.fail(Error::Verify);
        }
        self.failed = true;
        flash.write(self.slot.start, &self.head).await.map_err(|_| Error::Flash)?;
        let mut back = [0; HEAD];
        flash.read(self.slot.start, &mut back).await.map_err(|_| Error::Flash)?;
        if back != self.head {
            return Err(Error::Verify);
        }
        self.failed = false;
        Ok(Some(Verified { kind: self.kind, slot: self.slot, header: self.header, planned: self.planned }))
    }
}

/// Looks through a whole file before anything is erased for it. There is only
/// one place for the Rune image: once its first sector is gone, a file that
/// turns out damaged leaves the device without.
pub struct Check {
    header: Header,
    taken: u32,
    hash: Sha256,
    failed: bool,
}

impl Check {
    #[must_use]
    pub fn new(header: Header) -> Self {
        Check { header, taken: 0, hash: Sha256::new(), failed: false }
    }

    /// The next bytes behind the header, in pieces of any size.
    pub fn add(&mut self, mut data: &[u8]) -> Result<(), Error> {
        while !data.is_empty() && !self.failed {
            let kind = if self.taken < self.header.start(Kind::Rune) { Kind::Firmware } else { Kind::Rune };
            let end = self.header.part(kind).map_or(0, |p| self.header.start(kind) + p.len);
            let n = data.len().min(end.saturating_sub(self.taken) as usize);
            if n == 0 {
                self.failed = true;
                return Err(Error::Order);
            }
            self.hash.update(&data[..n]);
            self.taken += n as u32;
            data = &data[n..];
            if self.taken == end {
                let digest: [u8; 32] = core::mem::take(&mut self.hash).finalize().into();
                self.failed = self.header.part(kind).is_none_or(|p| p.sha256 != digest);
            }
        }
        if self.failed { Err(Error::Hash) } else { Ok(()) }
    }

    /// The file has ended.
    pub fn end(self) -> Result<(), Error> {
        match self.failed {
            true => Err(Error::Hash),
            false if self.taken < self.header.image_len => Err(Error::Short),
            false => Ok(()),
        }
    }
}

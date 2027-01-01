//! What may be installed on this device, and in which order.
//!
//! There are two places for the firmware and one for the Rune image. So Rune
//! must not be touched while anything can still bring the old firmware back:
//! it would come back to a Rune image that it does not understand, and the old
//! one is gone. Therefore:
//!
//! 1. The firmware goes into the free slot. The header of the file is kept as
//!    a note that its Rune image is still to come, and the slot is selected.
//! 2. The new firmware is on trial, with the old Rune image in place. It uses
//!    that if their interface versions fit, else Rune apps wait. If it does not
//!    get well, the old firmware is back and finds everything as it was: the
//!    note is for a later build, so it does not count.
//! 3. Once the new firmware is confirmed, [`Device::waiting`] reads the note,
//!    and the Rune image is installed from the same file.
//!
//! The last four sectors of Rune's place are not for the image:
//!
//! * The first two say which image is in place: the header of its file with
//!   both signatures, and the image's first and last 32 bytes. An image that was
//!   put there by other means, over USB, does not match them, and then nothing
//!   is known. They are erased before the image and written after it.
//! * The last two are the note, the header of the file whose Rune image is
//!   wanted. It is written before the image is touched, so an installation that
//!   was cut off is known as such, and erased when the image is in place.
//!
//! Both are signed, and checked again when they are read. [`Device::rune_start`]
//! is the gate before every use of the image.
//!
//! A header with its signatures has 8 KB. So whoever calls lends the room for
//! one, [`ROOM`] bytes, and nothing here keeps one.

use embedded_storage_async::nor_flash::{NorFlash, ReadNorFlash};
use sha2::{Digest, Sha256};

use crate::boot::{BOOT_DATA_LEN, BootData};
use crate::header::SIGNED_LEN;
use crate::install::HEAD;
use crate::{Error, HEADER_LEN, Header, Installer, Kind, Part, PublicKey, SECTOR, Slot, Stamp, Verified, alike};

/// This much at the end of Rune's place is not for the image.
pub const RUNE_KEPT: u32 = 4 * SECTOR as u32;
/// Bytes that must be lent for a header or a record.
pub const ROOM: usize = PLACED_LEN;

/// How the Rune image begins (docs/RUNE-ABI.md); its version follows.
const RUNE_MAGIC: [u8; 4] = *b"HRim";
/// A header, and the first and the last bytes of the image.
pub const PLACED_LEN: usize = HEADER_LEN + 2 * HEAD;
const _: () = assert!(PLACED_LEN <= RUNE_KEPT as usize / 2 && PLACED_LEN.is_multiple_of(32));

/// Where everything is, as offsets in the flash: from the partition table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub otadata: u32,
    /// `ota_0` and `ota_1`.
    pub slots: [Slot; 2],
    pub rune: Slot,
}

impl Layout {
    pub(crate) fn check<F: ReadNorFlash>(&self, flash: &F) -> Result<(), Error> {
        let boot = Slot { start: self.otadata, len: BOOT_DATA_LEN };
        let all = [boot, self.slots[0], self.slots[1], self.rune];
        let end = |s: &Slot| u64::from(s.start) + u64::from(s.len);
        let sector = SECTOR as u32;
        let good = |s: &Slot| {
            s.start.is_multiple_of(sector) && s.len.is_multiple_of(sector) && end(s) <= flash.capacity() as u64
        };
        let apart = |a: &Slot, b: &Slot| end(a) <= u64::from(b.start) || end(b) <= u64::from(a.start);
        let mut fits = all.iter().all(good) && self.rune.len > RUNE_KEPT && 4usize.is_multiple_of(F::READ_SIZE);
        for (i, a) in all.iter().enumerate() {
            fits &= all[i + 1..].iter().all(|b| apart(a, b));
        }
        if fits { Ok(()) } else { Err(Error::Setup) }
    }

    /// Where the image may be.
    fn image(&self) -> Slot {
        Slot { len: self.rune.len.saturating_sub(RUNE_KEPT), ..self.rune }
    }

    fn placed(&self) -> u32 {
        self.rune.start + self.image().len
    }

    fn note(&self) -> u32 {
        self.placed() + RUNE_KEPT / 2
    }
}

/// What the owner said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// Only what brings the device up to date. The one to begin with.
    Newer,
    /// The owner was asked on the device, and agreed to the file with this
    /// build number although it is not newer, or although Rune apps will have
    /// no image that fits. Never for a file from outside alone: a signature
    /// does not get old, so anybody can offer an old release with known faults.
    OwnerAgreed(u32),
}

/// What is to be done with a file. Only [`Device::plan`] and
/// [`Device::waiting`] make one, after all checks that need no data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    header: Header,
    firmware: bool,
    rune: bool,
    rests: bool,
}

impl Plan {
    #[must_use]
    pub fn header(&self) -> &Header {
        &self.header
    }

    /// The part to install now.
    #[must_use]
    pub fn next(&self) -> Kind {
        if self.firmware { Kind::Firmware } else { Kind::Rune }
    }

    /// [`Device::note`] is wanted: before [`Device::installer`] if a Rune image
    /// is next, else before [`Device::finish`].
    #[must_use]
    pub fn needs_note(&self) -> bool {
        self.rune
    }

    /// The Rune image follows once the new firmware is confirmed, and the file
    /// is needed again then.
    #[must_use]
    pub fn rune_follows(&self) -> bool {
        self.firmware && self.rune
    }

    /// Rune apps work now, and will not from the restart on until a fitting
    /// image is there: something to tell the owner before.
    #[must_use]
    pub fn rune_rests(&self) -> bool {
        self.rests
    }
}

/// What comes after [`Device::finish`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum Done {
    /// Restart: the new firmware begins its trial.
    Restart,
    /// The Rune image can be used.
    Rune,
}

/// Which Rune image was put in place by an update: a record from the flash whose
/// signatures are right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Known {
    header: Header,
    ends: [u8; 2 * HEAD],
}

/// The device as its running firmware knows it.
#[derive(Clone, Copy, Debug)]
pub struct Device<'k> {
    pub board: u32,
    /// The public keys that are trusted.
    pub keys: &'k [PublicKey],
    /// Of the running firmware.
    pub stamp: Stamp,
    /// The slot it runs from.
    pub running: u32,
    pub layout: Layout,
}

impl Device<'_> {
    /// Whether the file that `header` is from can and may be installed, and
    /// what of it. `len` is the length of the whole file, if it is known.
    /// Changes nothing.
    ///
    /// [`Error::State`] while the running firmware is on trial: the other slot
    /// holds what one goes back to.
    pub async fn plan<F: ReadNorFlash>(
        &self,
        flash: &mut F,
        header: &Header,
        len: Option<u64>,
        ask: Ask,
        room: &mut [u8],
    ) -> Result<Plan, Error> {
        self.layout.check(flash)?;
        let header = *header;
        if !header.is_signed() {
            return Err(Error::Signature);
        }
        match len.map(|l| l.cmp(&header.file_len())) {
            Some(core::cmp::Ordering::Less) => return Err(Error::Short),
            Some(core::cmp::Ordering::Greater) => return Err(Error::Format),
            _ => {}
        }
        let free = self.free()?;
        let (new, rune) = (header.part(Kind::Firmware), header.part(Kind::Rune));
        if new.is_some_and(|p| p.len > free.len) || rune.is_some_and(|p| p.len > self.layout.image().len) {
            return Err(Error::Size);
        }
        self.settled(flash).await?;

        let agreed = match ask {
            Ask::Newer => false,
            Ask::OwnerAgreed(build) if build == header.build => true,
            // To another file than this one.
            Ask::OwnerAgreed(_) => return Err(Error::Older),
        };
        if !agreed && header.build < self.stamp.build {
            return Err(Error::Older);
        }
        // The firmware's own build again is not installed either. Its Rune image
        // is, if it is missing.
        let firmware = new.is_some() && (agreed || header.build != self.stamp.build);
        self.read_known(flash, room).await?;
        let known = self.known(room);
        let placed = self.rune(flash, known).await?;
        let same = placed.is_some_and(|p| p.part(Kind::Rune) == rune);
        let wanted = rune.is_some() && (!same || (agreed && !firmware));
        if wanted && !agreed && placed.is_some_and(|p| p.build >= header.build) {
            return Err(Error::Older);
        }
        if !firmware && !wanted {
            return Err(Error::Nothing);
        }

        // Which interface HandOS speaks afterwards.
        let speaks = new.filter(|_| firmware).map_or(self.stamp.interface, |p| p.interface);
        if rune.is_some_and(|p| !alike(speaks, p.interface)) {
            return Err(Error::Interface);
        }
        let rests = firmware && !alike(speaks, self.stamp.interface) && self.rune_works(flash, known).await?;
        if firmware && !wanted && !agreed {
            // Nothing in this file would make Rune apps work again.
            if rests {
                return Err(Error::Interface);
            }
            // The next firmware would not know that this is still to come.
            if self.waiting(flash, room).await?.is_some() {
                return Err(Error::State);
            }
        }
        Ok(Plan { header, firmware, rune: wanted, rests })
    }

    /// The Rune image that is still to be installed, if there is one: after an
    /// update of the firmware, or after an installation that was cut off. Ask
    /// at every start, and once the trial is passed. The plan's header is that
    /// of the file which is needed again.
    pub async fn waiting<F: ReadNorFlash>(&self, flash: &mut F, room: &mut [u8]) -> Result<Option<Plan>, Error> {
        self.layout.check(flash)?;
        if self.settled(flash).await.is_err() {
            return Ok(None);
        }
        // First what is cheap, as this happens at every start.
        let mut b = [0; SIGNED_LEN];
        read(flash, self.layout.note(), &mut b).await?;
        let Ok(note) = Header::parse(&b) else { return Ok(None) };
        let Some(rune) = note.part(Kind::Rune) else { return Ok(None) };
        // The firmware that came with it has to run. After an update that did not
        // work it is another one, with its own Rune image in place.
        let ours = note.part(Kind::Firmware).is_none() || note.build == self.stamp.build;
        if !ours || !alike(self.stamp.interface, rune.interface) || rune.len > self.layout.image().len {
            return Ok(None);
        }
        let room = room.get_mut(..ROOM).ok_or(Error::Setup)?;
        read(flash, self.layout.note(), &mut room[..HEADER_LEN]).await?;
        let Ok(header) = Header::open(room, self.keys, self.board) else { return Ok(None) };
        self.read_known(flash, room).await?;
        let known = self.known(room);
        if self.rune(flash, known).await?.is_some_and(|p| p.part(Kind::Rune) == Some(rune)) {
            return Ok(None);
        }
        Ok(Some(Plan { header, firmware: false, rune: true, rests: false }))
    }

    /// Keeps the first [`HEADER_LEN`] bytes of the file of `plan`, as a note that
    /// its Rune image is to come: see [`Plan::needs_note`].
    pub async fn note<F: NorFlash>(&self, flash: &mut F, plan: &Plan, file: &[u8]) -> Result<(), Error> {
        self.layout.check(flash)?;
        self.settled(flash).await?;
        // The file could be another one by now.
        if Header::open(file, self.keys, self.board)? != plan.header {
            return Err(Error::State);
        }
        let head = &file[..HEADER_LEN];
        let is_there = holds(flash, self.layout.note(), head).await?;
        if is_there { Ok(()) } else { store(flash, self.layout.note(), head).await }
    }

    /// Begins with the part that is next. For Rune this erases the first
    /// things, and [`Device::note`] comes before; Rune must have ended, and must not start until all is done. A
    /// damaged file is better found before: see [`Check`](crate::Check).
    pub async fn installer<'b, F: NorFlash>(
        &self,
        flash: &mut F,
        plan: &Plan,
        buf: &'b mut [u8],
    ) -> Result<Installer<'b>, Error> {
        self.layout.check(flash)?;
        self.settled(flash).await?;
        let kind = plan.next();
        let place = match kind {
            Kind::Firmware => self.free()?,
            Kind::Rune => self.layout.image(),
        };
        let installer = Installer::of(flash, plan.header, kind, place, buf, Some(plan.rune))?;
        if kind == Kind::Rune {
            self.has_note(flash, &plan.header).await?;
            erase(flash, self.layout.placed(), PLACED_LEN).await?;
        }
        Ok(installer)
    }

    /// Makes the part count that was just read back. If the Rune image follows,
    /// [`Device::note`] comes before.
    pub async fn finish<F: NorFlash>(&self, flash: &mut F, part: &Verified, room: &mut [u8]) -> Result<Done, Error> {
        self.layout.check(flash)?;
        let needs_note = part.needs_note().ok_or(Error::State)?;
        let room = room.get_mut(..ROOM).ok_or(Error::Setup)?;
        let header = part.header();
        match part.kind() {
            Kind::Firmware => {
                let writes =
                    BootData::load(flash, self.layout.otadata).await?.select(part, &self.layout.slots, self.running)?;
                // The note first: the new firmware may run a moment later.
                if needs_note {
                    self.has_note(flash, header).await?;
                }
                for w in writes.into_iter().flatten() {
                    w.store(flash, self.layout.otadata).await?;
                }
                Ok(Done::Restart)
            }
            Kind::Rune => {
                let rune = header.part(Kind::Rune).ok_or(Error::State)?;
                if part.slot() != self.layout.image() {
                    return Err(Error::Setup);
                }
                // The signatures are in the note.
                self.has_note(flash, header).await?;
                read(flash, self.layout.note(), &mut room[..HEADER_LEN]).await?;
                self.ends(flash, rune.len, &mut room[HEADER_LEN..]).await?;
                store(flash, self.layout.placed(), room).await?;
                erase(flash, self.layout.note(), HEADER_LEN).await?;
                Ok(Done::Rune)
            }
        }
    }

    /// Reads the record of the Rune image in place, for [`Device::known`].
    pub async fn read_known<F: ReadNorFlash>(&self, flash: &mut F, room: &mut [u8]) -> Result<(), Error> {
        read(flash, self.layout.placed(), room.get_mut(..ROOM).ok_or(Error::Setup)?).await
    }

    /// What [`Device::read_known`] has read, if both signatures are right. This
    /// is the part that takes much stack ([`Header::open`]) and no flash.
    #[must_use]
    pub fn known(&self, room: &[u8]) -> Option<Known> {
        let ends = room.get(HEADER_LEN..)?.first_chunk()?;
        Some(Known { header: Header::open(room, self.keys, self.board).ok()?, ends: *ends })
    }

    /// The file that the Rune image in place came from. `None` if there is no
    /// image, or one of unknown origin.
    pub async fn rune<F: ReadNorFlash>(&self, flash: &mut F, known: Option<Known>) -> Result<Option<Header>, Error> {
        let Some(Known { header, ends }) = known else { return Ok(None) };
        let Some(rune) = header.part(Kind::Rune).filter(|p| p.len <= self.layout.image().len) else { return Ok(None) };
        let mut there = [0; 2 * HEAD];
        self.ends(flash, rune.len, &mut there).await?;
        Ok((there == ends).then_some(header))
    }

    /// The image in place turned out to be damaged. From now on the file that
    /// it came from may be installed again.
    pub async fn rune_is_damaged<F: NorFlash>(&self, flash: &mut F) -> Result<(), Error> {
        self.layout.check(flash)?;
        erase(flash, self.layout.placed(), PLACED_LEN).await
    }

    /// Whether the image in place may start, to be asked before its first start
    /// after each start of the device, and after each installation. `known` is
    /// what [`Device::known`] says about it.
    ///
    /// * `Some(part)`: only if the SHA-256 of `part.len` bytes from the
    ///   beginning of Rune's place is `part.sha256`. That is for the caller to
    ///   compute, as the chip has a unit for it. The image's own hash at its end
    ///   says nothing about who made it.
    /// * `None`: there is an image of unknown origin, and this firmware is no
    ///   release (build 0), so its own hash and version have to do.
    ///
    /// The image is native code to which all memory is open. So a release starts
    /// a signed one or none: [`Error::Signature`]. [`Error::Nothing`] if there is
    /// no image, [`Error::Interface`] if it is for another HandOS.
    pub async fn rune_start<F: ReadNorFlash>(
        &self,
        flash: &mut F,
        known: Option<Known>,
    ) -> Result<Option<Part>, Error> {
        self.layout.check(flash)?;
        let version = self.present(flash).await?.ok_or(Error::Nothing)?;
        let signed = self.rune(flash, known).await?.and_then(|h| h.part(Kind::Rune));
        if signed.is_none() && self.stamp.build != 0 {
            return Err(Error::Signature);
        }
        if !alike(self.stamp.interface, signed.map_or(version, |p| p.interface)) {
            return Err(Error::Interface);
        }
        Ok(signed)
    }

    async fn rune_works<F: ReadNorFlash>(&self, flash: &mut F, known: Option<Known>) -> Result<bool, Error> {
        match self.rune_start(flash, known).await {
            Ok(_) => Ok(true),
            Err(Error::Nothing | Error::Signature | Error::Interface) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// The version of the image in place, wherever it came from.
    async fn present<F: ReadNorFlash>(&self, flash: &mut F) -> Result<Option<u32>, Error> {
        let mut b = [0; 8];
        read(flash, self.layout.rune.start, &mut b[..4]).await?;
        read(flash, self.layout.rune.start + 4, &mut b[4..]).await?;
        Ok((b[..4] == RUNE_MAGIC).then(|| u32::from_le_bytes([b[4], b[5], b[6], b[7]])))
    }

    /// The first and the last bytes of an image of this length.
    async fn ends<F: ReadNorFlash>(&self, flash: &mut F, len: u32, out: &mut [u8]) -> Result<(), Error> {
        let (first, last) = out.split_at_mut(HEAD);
        let start = self.layout.rune.start;
        read(flash, start, first).await?;
        // Whole words. The image's own length is a multiple of four.
        read(flash, start + (len.saturating_sub(HEAD as u32) & !3), last).await
    }

    pub(crate) fn free(&self) -> Result<Slot, Error> {
        let other = 1u32.checked_sub(self.running).ok_or(Error::Setup)?;
        Ok(self.layout.slots[other as usize])
    }

    /// The running firmware is known to work, so the other one is not needed.
    pub(crate) async fn settled<F: ReadNorFlash>(&self, flash: &mut F) -> Result<(), Error> {
        let boot = BootData::load(flash, self.layout.otadata).await?;
        if boot.confirm(self.running).is_some() { Err(Error::State) } else { Ok(()) }
    }

    /// The note is that of this header. Its signatures were checked when it was
    /// written, and are again when it is read.
    async fn has_note<F: ReadNorFlash>(&self, flash: &mut F, header: &Header) -> Result<(), Error> {
        let is_there = holds(flash, self.layout.note(), &header.to_signed_bytes()).await?;
        if is_there { Ok(()) } else { Err(Error::State) }
    }
}

/// For the tool: the record of `image`, which came in this signed file with this
/// header. It goes [`RUNE_KEPT`] bytes before the end of Rune's place when both
/// are written over USB. `None` if the image is not the header's.
#[must_use]
pub fn placed(file: &[u8], header: &Header, image: &[u8]) -> Option<[u8; PLACED_LEN]> {
    let (head, part) = (file.first_chunk::<HEADER_LEN>()?, header.part(Kind::Rune)?);
    let hash: [u8; 32] = Sha256::digest(image).into();
    let good = hash == part.sha256 && image.len() == part.len as usize && image.len() >= crate::PART_MIN as usize;
    if !good || head[..SIGNED_LEN] != header.to_signed_bytes() {
        return None;
    }
    let mut b = [0; PLACED_LEN];
    let (to, ends) = b.split_at_mut(HEADER_LEN);
    to.copy_from_slice(head);
    ends[..HEAD].copy_from_slice(&image[..HEAD]);
    ends[HEAD..].copy_from_slice(&image[(image.len() - HEAD) & !3..][..HEAD]);
    Some(b)
}

pub(crate) async fn read<F: ReadNorFlash>(flash: &mut F, at: u32, out: &mut [u8]) -> Result<(), Error> {
    flash.read(at, out).await.map_err(|_| Error::Flash)
}

/// So many bytes from the start of a sector, and what else is in the last one.
async fn erase<F: NorFlash>(flash: &mut F, at: u32, len: usize) -> Result<(), Error> {
    flash.erase(at, at + len.next_multiple_of(SECTOR) as u32).await.map_err(|_| Error::Flash)
}

/// Whether these bytes are there.
async fn holds<F: ReadNorFlash>(flash: &mut F, at: u32, bytes: &[u8]) -> Result<bool, Error> {
    let mut there = [0; 256];
    for (i, want) in bytes.chunks(there.len()).enumerate() {
        let there = &mut there[..want.len()];
        read(flash, at + (i * 256) as u32, there).await?;
        if there != want {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A record at the start of a sector.
async fn store<F: NorFlash>(flash: &mut F, at: u32, record: &[u8]) -> Result<(), Error> {
    erase(flash, at, record.len()).await?;
    flash.write(at, record).await.map_err(|_| Error::Flash)?;
    if holds(flash, at, record).await? { Ok(()) } else { Err(Error::Verify) }
}

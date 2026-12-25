//! The flash chip and its partitions.
//!
//! The second half of the chip, from the partition `rune` to the end, is
//! mapped for as long as the device runs, at [`WINDOW`] plus its offset. So
//! reading is copying from memory and stops nobody. Writing and erasing stop
//! both cores until the chip is done, in small steps, and only on a stack in
//! internal memory: PSRAM cannot be reached meanwhile.
use core::cell::Cell;
use embassy_futures::yield_now;
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs},
    mutex::Mutex as Shared,
};
use embedded_storage_async::nor_flash::{
    ErrorType, MultiwriteNorFlash, NorFlash, NorFlashError, NorFlashErrorKind, ReadNorFlash,
};
use esp_hal::{
    Blocking,
    flash::{Config, Flash, flash_mmu_drom_entries, flash_mmu_entry_offset},
    peripherals::{FLASH, MMU_TABLE},
};
use esp_println::println;

pub const SECTOR: u32 = 4096;
const PAGE: u32 = 64 * 1024;
/// Where offset 0 would be mapped.
const WINDOW: u32 = 0x3d00_0000;
/// What is mapped: `rune` and everything behind it in partitions.csv.
const MAPPED: core::ops::Range<u32> = 0x81_0000..0x100_0000;
/// A page of the chip, which it writes in one go.
const PIECE: usize = 256;

struct Chip {
    flash: Flash<'static, Blocking>,
    /// In internal memory, as the driver wants it.
    piece: [u32; PIECE / 4],
}

static CHIP: Shared<Cs, Option<Chip>> = Shared::new(None);

/// A partition.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Area {
    kind: [u8; 2],
    start: u32,
    len: u32,
}

/// HandOS's own type of partition; the subtypes are in partitions.csv.
const OWN: u8 = 0x40;
pub const RUNE: [u8; 2] = [OWN, 1];
#[cfg(feature = "lab")]
pub const RECORDS: [u8; 2] = [OWN, 2];

static TABLE: Mutex<Cs, Cell<[Area; 12]>> = Mutex::new(Cell::new([Area { kind: [0; 2], start: 0, len: 0 }; 12]));

/// Reads the partition table and maps the second half of the chip. Before
/// core 1 runs, on a stack in internal memory.
pub fn start(flash: FLASH<'static>) {
    let mut flash = match Flash::new(flash, Config::default()) {
        Ok(f) => f,
        Err(e) => return println!("hand_error flash {e:?}"),
    };
    // What the chip really has: another table was flashed, perhaps, and then
    // nothing may be written where this firmware would like it.
    let mut raw = [0u32; 12 * 8];
    if flash.read(0x8000, &mut raw).is_err() {
        return println!("hand_error no partition table");
    }
    let mut table = [Area::default(); 12];
    for (area, e) in table.iter_mut().zip(raw.as_chunks::<8>().0) {
        // Magic 0x50aa, type, subtype; offset; size; a name.
        let [a, b, kind, sub] = e[0].to_le_bytes();
        if [a, b] == [0xaa, 0x50] {
            *area = Area { kind: [kind, sub], start: e[1], len: e[2] };
        }
    }
    TABLE.lock(|t| t.set(table));
    for page in MAPPED.step_by(PAGE as usize) {
        map((WINDOW + page) as usize, page / PAGE, false);
    }
    let id = flash.chip_info();
    // The page at the beginning of the data window comes from the slot.
    let slot = flash_mmu_entry_offset(flash_mmu_drom_entries().start).unwrap_or(0);
    println!("hand_flash id={:06x} bytes={} running_from={slot:#x}", id.chip_id, id.capacity);
    if let Ok(mut c) = CHIP.try_lock() {
        *c = Some(Chip { flash, piece: [0; PIECE / 4] });
    }
}

/// Shows one page of 64 KB of the flash, or of the PSRAM, at an address of
/// the data bus that nothing uses. The same page appears on the code bus,
/// 0x600_0000 higher.
pub fn map(at: usize, page: u32, psram: bool) {
    let entry = (at - 0x3c00_0000) / PAGE as usize;
    // SAFETY: a number; nobody has used this address before.
    MMU_TABLE::regs().entry(entry).write(|w| unsafe {
        w.paddr().bits(page as u16);
        w.access_spiram().bit(psram);
        w.invalid().clear_bit()
    });
}

/// Nothing is at this address any more.
pub fn unmap(at: usize) {
    MMU_TABLE::regs().entry((at - 0x3c00_0000) / PAGE as usize).write(|w| w.invalid().set_bit());
}

/// The partition of this kind, if it lies in the mapped half.
pub fn area(kind: [u8; 2]) -> Option<Area> {
    let a = TABLE.lock(Cell::get).into_iter().find(|a| a.kind == kind)?;
    let good = a.start >= MAPPED.start
        && a.len <= MAPPED.end
        && a.start + a.len <= MAPPED.end
        && a.start.is_multiple_of(SECTOR)
        && a.len.is_multiple_of(SECTOR);
    good.then_some(a)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Align,
    Range,
    Chip,
}

impl NorFlashError for Error {
    fn kind(&self) -> NorFlashErrorKind {
        match self {
            Error::Align => NorFlashErrorKind::NotAligned,
            Error::Range => NorFlashErrorKind::OutOfBounds,
            Error::Chip => NorFlashErrorKind::Other,
        }
    }
}

impl Area {
    pub fn len(&self) -> u32 {
        self.len
    }

    /// Where its first byte is mapped.
    pub fn address(&self) -> usize {
        (WINDOW + self.start) as usize
    }

    /// Its offset in the chip for `len` bytes at `from`.
    fn place(&self, from: u32, len: usize, align: u32) -> Result<u32, Error> {
        let len = u32::try_from(len).map_err(|_| Error::Range)?;
        if from.checked_add(len).is_none_or(|end| end > self.len) {
            return Err(Error::Range);
        }
        if !from.is_multiple_of(align) || !len.is_multiple_of(align) {
            return Err(Error::Align);
        }
        Ok(self.start + from)
    }
}

impl ErrorType for Area {
    type Error = Error;
}

impl ReadNorFlash for Area {
    const READ_SIZE: usize = 1;

    async fn read(&mut self, from: u32, out: &mut [u8]) -> Result<(), Error> {
        let at = self.place(from, out.len(), 1)?;
        // Not while somebody writes.
        let _chip = CHIP.lock().await;
        // SAFETY: a mapped place. It changes only under the lock.
        unsafe { core::ptr::copy_nonoverlapping((WINDOW + at) as *const u8, out.as_mut_ptr(), out.len()) };
        Ok(())
    }

    fn capacity(&self) -> usize {
        self.len as usize
    }
}

impl NorFlash for Area {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = SECTOR as usize;

    async fn erase(&mut self, from: u32, to: u32) -> Result<(), Error> {
        let len = to.checked_sub(from).ok_or(Error::Range)?;
        let at = self.place(from, len as usize, SECTOR)?;
        for sector in (at..at + len).step_by(SECTOR as usize) {
            let mut chip = CHIP.lock().await;
            let chip = chip.as_mut().ok_or(Error::Chip)?;
            // SAFETY: inside a partition of ours, which nothing borrows:
            // `read` copies, and rune.rs ends the image before.
            unsafe { chip.flash.erase(sector, sector + SECTOR) }.map_err(|_| Error::Chip)?;
            yield_now().await;
        }
        Ok(())
    }

    async fn write(&mut self, from: u32, data: &[u8]) -> Result<(), Error> {
        let mut at = self.place(from, data.len(), Self::WRITE_SIZE as u32)?;
        let mut left = data;
        while !left.is_empty() {
            let (now, rest) = left.split_at(left.len().min(PIECE - at as usize % PIECE));
            let mut chip = CHIP.lock().await;
            let Chip { flash, piece } = chip.as_mut().ok_or(Error::Chip)?;
            for (p, b) in piece.iter_mut().zip(now.as_chunks::<4>().0) {
                *p = u32::from_le_bytes(*b);
            }
            // SAFETY: as above.
            unsafe { flash.write(at, &piece[..now.len() / 4]) }.map_err(|_| Error::Chip)?;
            at += now.len() as u32;
            left = rest;
            yield_now().await;
        }
        Ok(())
    }
}

// The chip only ever turns ones into zeros. That it does so also in a page
// that was written before is measured: `measure flash`.
impl MultiwriteNorFlash for Area {}

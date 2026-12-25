//! The flash chip and its partitions.
//!
//! The second half of the chip, from the partition `rune` to the end, is
//! mapped for as long as the device runs, at [`WINDOW`] plus its offset, and
//! the first page just below the PSRAM. So reading is copying from memory and
//! stops nobody. Writing and erasing stop both cores until the chip is done, in small steps, and only on a stack in
//! internal memory: PSRAM cannot be reached meanwhile. A thread with another
//! stack asks [`help`] to do it.
use core::{
    cell::Cell,
    sync::atomic::{AtomicU32, Ordering},
};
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
    peripherals::{CPU_CTRL, FLASH, MMU_TABLE},
    time::Duration,
};
use esp_rtos::CurrentThreadHandle;

pub const SECTOR: u32 = 4096;
const PAGE: u32 = 64 * 1024;
/// Where offset 0 would be mapped.
const WINDOW: u32 = 0x3d00_0000;
/// What is mapped: `rune` and everything behind it in partitions.csv.
const MAPPED: core::ops::Range<u32> = 0x81_0000..0x100_0000;
/// The last page of it, and of the whole address space: see [`show`].
const LAST: u32 = MAPPED.end - PAGE;
/// And the first page, for the partitions `otadata` and `lock`. Its place also
/// makes esp-hal show the PSRAM where we want it: see [`crate::memory::start`].
const FIRST: core::ops::Range<u32> = 0..PAGE;
const FIRST_AT: u32 = crate::memory::START as u32 - PAGE;
/// A page of the chip, which it writes in one go.
const PIECE: usize = 256;

/// Sectors erased and bytes written since the start.
static CHANGED: Mutex<Cs, Cell<(u32, u32)>> = Mutex::new(Cell::new((0, 0)));

/// How often the flash was changed so far, to tell what somebody's work was.
pub fn changed() -> (u32, u32) {
    CHANGED.lock(Cell::get)
}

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
pub const LOCK: [u8; 2] = [OWN, 0];
/// Which slot starts, for the boot loader. Its number is Espressif's.
pub const OTADATA: [u8; 2] = [1, 0];
pub const RUNE: [u8; 2] = [OWN, 1];
pub const RECORDS: [u8; 2] = [OWN, 2];
pub const MESSAGES: [u8; 2] = [OWN, 3];
pub const SETTINGS: [u8; 2] = [OWN, 4];
/// Nothing keeps anything there yet.
#[cfg(feature = "lab")]
pub const LOG: [u8; 2] = [OWN, 5];

static TABLE: Mutex<Cs, Cell<[Area; 12]>> = Mutex::new(Cell::new([Area { kind: [0; 2], start: 0, len: 0 }; 12]));

/// Where the second firmware slot begins.
const SLOT_1: u32 = 0x41_0000;
static RUNNING: AtomicU32 = AtomicU32::new(0);

/// Which slot this firmware was started from: 0 or 1.
pub fn running() -> u32 {
    RUNNING.load(Ordering::Relaxed)
}

/// Reads the partition table and maps the first page. Nothing of ours comes
/// earlier, so that a bad firmware can still give up: see [`crate::trial`].
/// Before core 1 runs, on a stack in internal memory.
pub fn start(flash: FLASH<'static>, _alone: &CPU_CTRL<'static>) {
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
    map(FIRST_AT, FIRST.start / PAGE);
    let id = flash.chip_info();
    // The page at the beginning of the data window comes from the slot.
    let slot = flash_mmu_entry_offset(flash_mmu_drom_entries().start).unwrap_or(0);
    RUNNING.store((slot >= SLOT_1).into(), Ordering::Relaxed);
    println!("hand_flash id={:06x} bytes={} running_from={slot:#x}", id.chip_id, id.capacity);
    if let Ok(mut c) = CHIP.try_lock() {
        *c = Some(Chip { flash, piece: [0; PIECE / 4] });
    }
}

/// Maps the second half of the chip. After [`crate::memory::start`], which
/// needs the end of the address space empty, and before core 1 runs.
pub fn show(_alone: &CPU_CTRL<'static>) {
    // The boot loader leaves the first page of our own data in the last entry
    // of the table, on purpose, for apps that want to know their slot. The
    // address of this entry is also its window for reading the flash, so the
    // cache may still hold lines of the partition table or of `otadata`.
    let last = MMU_TABLE::regs().entry(entry_of(WINDOW + LAST));
    let old = last.read();
    println!("hand_flash last page showed {:#x} free={}", u32::from(old.paddr().bits()) * PAGE, old.invalid().bit());
    last.write(|w| w.invalid().set_bit());
    for page in MAPPED.step_by(PAGE as usize) {
        map(WINDOW + page, page / PAGE);
    }
}

/// The entry of the table that says what this address shows.
fn entry_of(at: u32) -> usize {
    (at - 0x3c00_0000) as usize / PAGE as usize
}

/// Shows one page of 64 KB at an address of the data bus that is free. The
/// page appears on the code bus too, 0x600_0000 higher.
///
/// Only at the start. To change a page that was written, the cache would have
/// to be written back and stopped, and core 1 with it; without that both cores
/// can stand still for ever.
fn map(at: u32, page: u32) {
    unsafe extern "C" {
        /// In the chip's ROM. Forgets what the data cache has of these bytes.
        fn Cache_Invalidate_Addr(addr: u32, size: u32);
    }
    let entry = MMU_TABLE::regs().entry(entry_of(at));
    if entry.read().invalid().bit_is_clear() {
        return println!("hand_error {at:#x} is in use");
    }
    // SAFETY: a number. The cache holds nothing of this page that would have
    // to be written: it was free, or showed the flash.
    unsafe {
        entry.write(|w| {
            w.paddr().bits(page as u16);
            w.access_spiram().clear_bit();
            w.invalid().clear_bit()
        });
        Cache_Invalidate_Addr(at, PAGE);
    }
}

/// Where the byte at this offset of the chip can be read.
fn shown(at: u32) -> usize {
    (if FIRST.contains(&at) { FIRST_AT + at } else { WINDOW + at }) as usize
}

/// The partition of this kind, if it lies in what is mapped.
pub fn area(kind: [u8; 2]) -> Option<Area> {
    let a = TABLE.lock(Cell::get).into_iter().find(|a| a.kind == kind)?;
    let inside =
        |r: core::ops::Range<u32>| a.start >= r.start && a.start.checked_add(a.len).is_some_and(|end| end <= r.end);
    let good = (inside(FIRST) || inside(MAPPED)) && a.start.is_multiple_of(SECTOR) && a.len.is_multiple_of(SECTOR);
    good.then_some(a)
}

impl Chip {
    /// Writes so many words from `piece`, or erases a sector for 0. The
    /// place must be in one of our partitions, and no code may run from it.
    fn change(&mut self, at: u32, words: usize) -> Result<(), Error> {
        // SAFETY: that is asked of the caller.
        let done = unsafe {
            if words == 0 { self.flash.erase(at, at + SECTOR) } else { self.flash.write(at, &self.piece[..words]) }
        };
        CHANGED.lock(|c| {
            let (erased, written) = c.get();
            c.set((erased + u32::from(words == 0), written + 4 * words as u32));
        });
        done.map_err(|_| Error::Chip)
    }
}

/// What a thread waits for whose stack is in PSRAM.
#[derive(Clone, Copy)]
struct Job {
    chip: *mut Chip,
    at: u32,
    words: usize,
    done: Option<Result<(), Error>>,
}
// SAFETY: who asks holds the lock of the chip, and waits.
unsafe impl Send for Job {}
static JOB: Mutex<Cs, Cell<Option<Job>>> = Mutex::new(Cell::new(None));

fn on_internal_stack(chip: &mut Chip, at: u32, words: usize) -> Result<(), Error> {
    let here = 0u8;
    if (0x3fc8_8000..0x3fd0_0000).contains(&(&raw const here as usize)) {
        return chip.change(at, words);
    }
    JOB.lock(|j| j.set(Some(Job { chip, at, words, done: None })));
    loop {
        CurrentThreadHandle::get().delay(Duration::from_millis(1));
        if let Some(done) = JOB.lock(Cell::get).and_then(|j| j.done) {
            JOB.lock(|j| j.set(None));
            return done;
        }
    }
}

/// Changes the flash for a thread that cannot, until `end`. On a stack in
/// internal memory.
pub fn help(end: impl Fn() -> bool) {
    while !end() {
        match JOB.lock(Cell::get).filter(|j| j.done.is_none()) {
            Some(j) => {
                // SAFETY: see `Job`.
                let done = unsafe { &mut *j.chip }.change(j.at, j.words);
                JOB.lock(|all| all.set(Some(Job { done: Some(done), ..j })));
                // A whole store may have to be erased, once. Only work counts:
                // if the other thread hangs, the dog has to notice.
                crate::dog::mark();
            }
            None => CurrentThreadHandle::get().delay(Duration::from_millis(1)),
        }
    }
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

    /// A piece of it.
    pub fn part(&self, from: u32, len: u32) -> Option<Self> {
        (from.checked_add(len)? <= self.len).then(|| Self { start: self.start + from, len, ..*self })
    }

    /// Where its first byte is mapped.
    pub fn address(&self) -> usize {
        shown(self.start)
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
        unsafe { core::ptr::copy_nonoverlapping(shown(at) as *const u8, out.as_mut_ptr(), out.len()) };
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
            // Inside a partition of ours, which nothing borrows: `read` copies,
            // and rune.rs ends the image before.
            on_internal_stack(chip, sector, 0)?;
            crate::dog::interface_goes_on();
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
            let chip = chip.as_mut().ok_or(Error::Chip)?;
            for (p, b) in chip.piece.iter_mut().zip(now.as_chunks::<4>().0) {
                *p = u32::from_le_bytes(*b);
            }
            on_internal_stack(chip, at, now.len() / 4)?;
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

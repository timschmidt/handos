//! The flash chip and its partitions.
//!
//! The end of the chip, from the partition `rune` on, is
//! mapped for as long as the device runs, at [`WINDOW`] plus its offset, and
//! the first page just below the PSRAM. So reading is copying from memory and
//! stops nobody. Writing and erasing stop both cores until the chip is done, in
//! small steps, and only on a stack in internal memory: PSRAM cannot be reached
//! meanwhile. A thread with another stack asks [`help`] or [`hands`] to do it.
//!
//! The two firmwares are not mapped. Only an update looks there: [`Whole`].
use core::{
    cell::Cell,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};
use embassy_futures::yield_now;
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs},
    mutex::Mutex as Shared,
    signal::Signal,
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
const MAPPED: core::ops::Range<u32> = 0xa1_0000..0x100_0000;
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
/// The two firmwares. These numbers are Espressif's too.
const SLOTS: [[u8; 2]; 2] = [[0, 0x10], [0, 0x11]];
pub const RUNE: [u8; 2] = [OWN, 1];
pub const RECORDS: [u8; 2] = [OWN, 2];
pub const MESSAGES: [u8; 2] = [OWN, 3];
pub const SETTINGS: [u8; 2] = [OWN, 4];
/// Nothing keeps anything there yet: the bench tries things in its last sector.
#[cfg(not(feature = "release"))]
pub const LOG: [u8; 2] = [OWN, 5];

static TABLE: Mutex<Cs, Cell<[Area; 12]>> = Mutex::new(Cell::new([Area { kind: [0; 2], start: 0, len: 0 }; 12]));

/// Where the second firmware slot begins.
const SLOT_1: u32 = 0x51_0000;
static RUNNING: AtomicU32 = AtomicU32::new(0);

/// Which slot this firmware was started from: 0 or 1.
pub fn running() -> u32 {
    RUNNING.load(Ordering::Relaxed)
}

static FOREIGN: AtomicBool = AtomicBool::new(false);

/// The partitions are not those of this firmware, so no store is opened.
pub fn is_foreign() -> bool {
    FOREIGN.load(Ordering::Relaxed)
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
    // Under another table our stores may lie across somebody else's. Then only
    // the start itself works, and nothing of HandOS's own is opened.
    let own = |k: [u8; 2]| table.iter().find(|a| a.kind == k).map(|a| (a.start, a.len));
    if (own(RUNE), own(RECORDS)) != (Some((MAPPED.start, 0x28_0000)), Some((MAPPED.start + 0x28_0000, 0x24_0000))) {
        println!("hand_flash another layout: the stores stay closed");
        FOREIGN.store(true, Ordering::Relaxed);
        for a in table.iter_mut().filter(|a| a.kind[0] == OWN) {
            *a = Area::default();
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
    let a = listed(kind)?;
    let inside =
        |r: core::ops::Range<u32>| a.start >= r.start && a.start.checked_add(a.len).is_some_and(|end| end <= r.end);
    let good = (inside(FIRST) || inside(MAPPED)) && a.start.is_multiple_of(SECTOR) && a.len.is_multiple_of(SECTOR);
    good.then_some(a)
}

fn listed(kind: [u8; 2]) -> Option<Area> {
    TABLE.lock(Cell::get).into_iter().find(|a| a.kind == kind)
}

/// The place of firmware 0 or 1.
pub fn slot(n: u32) -> Option<Area> {
    listed(*SLOTS.get(n as usize)?)
}

/// What the chip is to do. Words go from or to `piece`.
#[derive(Clone, Copy)]
enum Step {
    Erase,
    Write(usize),
    Read(usize),
}

impl Chip {
    /// The place must be in one of our partitions, and no code may run from
    /// it if it is to change.
    fn act(&mut self, at: u32, step: Step) -> Result<(), Error> {
        // SAFETY: that is asked of the caller.
        let done = match step {
            Step::Erase => unsafe { self.flash.erase(at, at + SECTOR) },
            Step::Write(n) => unsafe { self.flash.write(at, &self.piece[..n]) },
            Step::Read(n) => self.flash.read(at, &mut self.piece[..n]),
        };
        CHANGED.lock(|c| {
            let (erased, written) = c.get();
            c.set(match step {
                Step::Erase => (erased + 1, written),
                Step::Write(n) => (erased, written + 4 * n as u32),
                Step::Read(_) => (erased, written),
            });
        });
        done.map_err(|_| Error::Chip)
    }

    async fn erase_sector(&mut self, at: u32) -> Result<(), Error> {
        on_internal_stack(self, at, Step::Erase).await?;
        crate::dog::interface_goes_on();
        Ok(())
    }

    /// No more than what is left of the page.
    async fn write_page(&mut self, at: u32, data: &[u8]) -> Result<(), Error> {
        for (p, b) in self.piece.iter_mut().zip(data.as_chunks::<4>().0) {
            *p = u32::from_le_bytes(*b);
        }
        on_internal_stack(self, at, Step::Write(data.len() / 4)).await
    }
}

/// What a thread waits for whose stack is in PSRAM.
#[derive(Clone, Copy)]
struct Job {
    chip: *mut Chip,
    at: u32,
    step: Step,
    done: Option<Result<(), Error>>,
}
// SAFETY: who asks holds the lock of the chip, and waits.
unsafe impl Send for Job {}
static JOB: Mutex<Cs, Cell<Option<Job>>> = Mutex::new(Cell::new(None));
/// [`hands`] is there.
static HANDS: AtomicBool = AtomicBool::new(false);
static ASKED: Signal<Cs, ()> = Signal::new();
static DONE: Signal<Cs, ()> = Signal::new();

/// No local of an `async fn` can tell: it may lie in the future.
#[inline(never)]
fn stack_is_internal() -> bool {
    let here = 0u8;
    (0x3fc8_8000..0x3fd0_0000).contains(&(&raw const here as usize))
}

/// Must not be dropped before it is done.
async fn on_internal_stack(chip: &mut Chip, at: u32, step: Step) -> Result<(), Error> {
    if stack_is_internal() {
        return chip.act(at, step);
    }
    let hands = HANDS.load(Ordering::Acquire);
    DONE.reset();
    JOB.lock(|j| j.set(Some(Job { chip, at, step, done: None })));
    ASKED.signal(());
    loop {
        if hands {
            DONE.wait().await;
        } else {
            CurrentThreadHandle::get().delay(Duration::from_millis(1));
        }
        if let Some(done) = JOB.lock(Cell::get).and_then(|j| j.done) {
            JOB.lock(|j| j.set(None));
            return done;
        }
    }
}

/// Does what is asked for, if anything is.
fn lend_a_hand() -> bool {
    let Some(j) = JOB.lock(Cell::get).filter(|j| j.done.is_none()) else { return false };
    // SAFETY: see `Job`.
    let done = unsafe { &mut *j.chip }.act(j.at, j.step);
    JOB.lock(|all| all.set(Some(Job { done: Some(done), ..j })));
    true
}

/// Changes the flash for the thread of the network, whose stack is in PSRAM.
/// On core 0's main stack.
#[embassy_executor::task]
pub async fn hands() {
    HANDS.store(true, Ordering::Release);
    loop {
        ASKED.wait().await;
        if lend_a_hand() {
            DONE.signal(());
        }
    }
}

/// Changes the flash for a thread that cannot, until `end`. On a stack in
/// internal memory.
pub fn help(end: impl Fn() -> bool) {
    while !end() {
        if lend_a_hand() {
            // A whole store may have to be erased, once. Only work counts:
            // if the other thread hangs, the dog has to notice.
            crate::dog::mark();
        } else {
            CurrentThreadHandle::get().delay(Duration::from_millis(1));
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

    /// Its place in the chip.
    pub fn start(&self) -> u32 {
        self.start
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
            let mut guard = CHIP.lock().await;
            let chip = guard.as_mut().ok_or(Error::Chip)?;
            // Inside a partition of ours, which nothing borrows: `read` copies,
            // and rune.rs ends the image before.
            chip.erase_sector(sector).await?;
            drop(guard);
            crate::sound::let_it_fill().await;
        }
        Ok(())
    }

    async fn write(&mut self, from: u32, data: &[u8]) -> Result<(), Error> {
        let mut at = self.place(from, data.len(), Self::WRITE_SIZE as u32)?;
        let mut left = data;
        while !left.is_empty() {
            let (now, rest) = left.split_at(left.len().min(PIECE - at as usize % PIECE));
            let mut chip = CHIP.lock().await;
            chip.as_mut().ok_or(Error::Chip)?.write_page(at, now).await?;
            drop(chip);
            at += now.len() as u32;
            left = rest;
            crate::sound::let_it_fill().await;
        }
        Ok(())
    }
}

// The chip only ever turns ones into zeros. That it does so also in a page
// that was written before is measured: `measure flash`.
impl MultiwriteNorFlash for Area {}

/// The slot of the other firmware, for a backup that waits for the start.
#[derive(Clone)]
pub struct Spare(Area);

impl Spare {
    pub fn new() -> Option<Self> {
        slot(1 - running().min(1)).map(Self)
    }
}

impl ErrorType for Spare {
    type Error = Error;
}

impl ReadNorFlash for Spare {
    const READ_SIZE: usize = Whole::READ_SIZE;

    async fn read(&mut self, from: u32, out: &mut [u8]) -> Result<(), Error> {
        Whole.read(self.0.place(from, out.len(), 4)?, out).await
    }

    fn capacity(&self) -> usize {
        self.0.capacity()
    }
}

impl NorFlash for Spare {
    const WRITE_SIZE: usize = Area::WRITE_SIZE;
    const ERASE_SIZE: usize = Area::ERASE_SIZE;

    async fn erase(&mut self, from: u32, to: u32) -> Result<(), Error> {
        self.0.erase(from, to).await
    }

    async fn write(&mut self, from: u32, data: &[u8]) -> Result<(), Error> {
        self.0.write(from, data).await
    }
}

/// The whole chip, for `hand-update`, which reckons with offsets in it. Only
/// the three places that an update changes are open.
pub struct Whole;

impl Whole {
    /// The partition around these bytes, and where in it they begin.
    fn within(&self, at: u32, len: usize) -> Result<(Area, u32), Error> {
        let places = [area(OTADATA), area(RUNE), slot(1 - running().min(1))];
        let end = u32::try_from(len).ok().and_then(|n| at.checked_add(n)).ok_or(Error::Range)?;
        let found = places.into_iter().flatten().find(|a| at >= a.start && end <= a.start + a.len);
        found.map(|a| (a, at - a.start)).ok_or(Error::Range)
    }
}

impl ErrorType for Whole {
    type Error = Error;
}

impl ReadNorFlash for Whole {
    const READ_SIZE: usize = 4;

    async fn read(&mut self, from: u32, out: &mut [u8]) -> Result<(), Error> {
        let (mut area, inside) = self.within(from, out.len())?;
        if !SLOTS.contains(&area.kind) {
            return area.read(inside, out).await;
        }
        let mut at = area.place(inside, out.len(), 4)?;
        for part in out.chunks_mut(PIECE) {
            {
                let mut chip = CHIP.lock().await;
                let chip = chip.as_mut().ok_or(Error::Chip)?;
                on_internal_stack(chip, at, Step::Read(part.len() / 4)).await?;
                for (b, p) in part.as_chunks_mut::<4>().0.iter_mut().zip(&chip.piece) {
                    *b = p.to_le_bytes();
                }
            }
            at += part.len() as u32;
            yield_now().await;
        }
        Ok(())
    }

    fn capacity(&self) -> usize {
        MAPPED.end as usize
    }
}

impl NorFlash for Whole {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = SECTOR as usize;

    async fn erase(&mut self, from: u32, to: u32) -> Result<(), Error> {
        let len = to.checked_sub(from).ok_or(Error::Range)?;
        let (mut area, inside) = self.within(from, len as usize)?;
        area.erase(inside, inside + len).await
    }

    async fn write(&mut self, from: u32, data: &[u8]) -> Result<(), Error> {
        let (mut area, inside) = self.within(from, data.len())?;
        area.write(inside, data).await
    }
}

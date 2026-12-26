//! PSRAM, and how much of each stack was ever used.
//!
//! All of the PSRAM lies in one piece at [`START`], and no page of it ever
//! moves. Its end is Rune's window, whose address the Rune image was linked
//! for. Before Rune runs for the first time, the end is lent to one very large
//! stack: [`with_huge_stack`].
use crate::{charge::Guarded, flash, rune};
use core::{
    cell::Cell,
    mem::{MaybeUninit, size_of, size_of_val},
    pin::Pin,
    sync::atomic::AtomicU8,
};
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs},
    signal::Signal,
};
use esp_hal::{
    peripherals::{CPU_CTRL, PSRAM},
    psram::{FlashFreq, Psram, PsramConfig, PsramMode, SpiRamFreq},
    system::Cpu,
};
use esp_rtos::thread;
use hand_net::pick;
use hand_vault::{Block, kdf::Cost, secret};

/// What this board has.
const SIZE: usize = 8 * 1024 * 1024;
const END: usize = rune::RAM + rune::RAM_BYTES;
pub const START: usize = END - SIZE;

/// Next free byte and end of what is given out, once and for ever: all but
/// Rune's window.
static FREE: Mutex<Cs, Cell<(usize, usize)>> = Mutex::new(Cell::new((0, 0)));

/// After [`flash::start`] and before core 1 runs, whose accesses it would
/// disturb.
pub fn start(psram: PSRAM<'static>, _alone: &CPU_CTRL<'static>) {
    // Four data lines at 80 MHz, the most this board's chip allows.
    let config = PsramConfig {
        mode: PsramMode::QuadSpi,
        flash_frequency: FlashFreq::FlashFreq80m,
        ram_frequency: SpiRamFreq::Freq80m,
        ..PsramConfig::default()
    };
    let psram = Psram::new(psram, config);
    // esp-hal shows it behind the last page of the address space that is in
    // use, and `flash::start` has put one just below `START`.
    let (start, size) = psram.raw_parts();
    if (start as usize, size) == (START, SIZE) {
        FREE.lock(|f| f.set((START, rune::RAM)));
    } else {
        // Whoever wants some will panic, but the guard comes before them.
        println!("hand_error psram at={start:?} size={size}");
    }
}

/// A stack for things that are built on it and then moved to their places.
type Huge = thread::Stack<{ 3 * 1024 * 1024 + 512 * 1024 }>;
/// At the very end. It covers Rune's window and some of what is free.
const HUGE: usize = (END - size_of::<Huge>()) / 64 * 64;
const _: () = assert!(HUGE < rune::RAM);

/// Runs `f` on a very large stack at the end of the PSRAM, which is free again
/// afterwards, and waits for it. Meanwhile this thread, whose stack is in
/// internal memory, writes the flash for `f`. Once, and before Rune.
pub fn with_huge_stack<T: Send + 'static>(_: Guarded, f: impl FnOnce() -> T + Send + 'static) -> T {
    let set_end = |end| {
        FREE.lock(|f| {
            assert!(f.get().0 <= end, "PSRAM is full");
            f.set((f.get().0, end));
        });
    };
    set_end(HUGE);
    // SAFETY: inside the PSRAM, and nobody else gets this memory before the
    // thread has ended; a stack's bytes need no value.
    let stack = unsafe { &mut *(HUGE as *mut Huge) };
    let first = thread::ThreadSpawner::from_static(stack).with_name("first").with_pinned_to(Cpu::ProCpu).spawn(f);
    flash::help(|| first.is_finished());
    let (made, _) = first.join();
    // While no code is set the keys were there, and one that is set later
    // does not change them. Rune's window is emptied before Rune starts.
    // SAFETY: the thread has ended, and nobody else has got this memory yet.
    unsafe { core::ptr::write_bytes(HUGE as *mut u8, 0, rune::RAM - HUGE) };
    set_end(rune::RAM);
    made
}

/// Room for a `T` until the next reset. PSRAM is slower than internal
/// memory, and cannot be reached while the flash is written.
pub fn psram<T>() -> &'static mut MaybeUninit<T> {
    try_psram().expect("PSRAM is full")
}

/// The same, for somebody who can do without.
pub fn try_psram<T>() -> Option<&'static mut MaybeUninit<T>> {
    let at = take(size_of::<T>(), align_of::<T>())?;
    // SAFETY: inside the PSRAM, aligned, and never given out twice.
    Some(unsafe { &mut *(at as *mut MaybeUninit<T>) })
}

/// So many bytes, each `0xff` like erased flash.
pub fn erased(len: usize) -> &'static [AtomicU8] {
    let at = take(len, 4).expect("PSRAM is full");
    // SAFETY: as above; written before it is lent.
    unsafe {
        core::ptr::write_bytes(at as *mut u8, 0xff, len);
        core::slice::from_raw_parts(at as *const AtomicU8, len)
    }
}

fn take(size: usize, align: usize) -> Option<usize> {
    FREE.lock(|f| {
        let (free, end) = f.get();
        let at = free.next_multiple_of(align.max(16));
        let next = at.checked_add(size).filter(|n| *n <= end)?;
        f.set((next, end));
        Some(at)
    })
}

/// A `T` in PSRAM. Large values pass over the stack once: this has a frame of
/// its own, so that a caller who makes several needs room for one.
#[inline(never)]
pub fn place<T>(make: impl FnOnce() -> T) -> &'static mut T {
    psram().write(make())
}

/// What [`far`] runs.
pub type Far = Pin<&'static mut dyn Future<Output = ()>>;

/// What a task keeps between two steps, in PSRAM. For slow tasks: a task's own
/// place is in internal memory, which is short.
///
/// Not for one that uses the SPI bus: esp-hal keeps the descriptors of a
/// transfer in the future, and the hardware finds them in internal memory only.
pub fn far_away(work: impl Future<Output = ()> + 'static) -> Far {
    Pin::static_mut(place(|| work))
}

/// The task for one of those: network, its time, card, files for it, fetching, speech, two for
/// music, three for the USB port, the console, the motion sensor, the minutes,
/// the receiver, Rune's caretaker and who watches the network. One place too few
/// shows itself only on the device, so there is one to spare.
#[embassy_executor::task(pool_size = 17)]
pub async fn far(work: Far) {
    work.await;
}

/// How much was given out, for [`back_to`].
pub fn mark() -> usize {
    FREE.lock(|f| f.get().0)
}

/// Takes back all that was given out since.
///
/// # Safety
/// Nobody uses any of it any more, and nobody else has asked meanwhile.
pub unsafe fn back_to(mark: usize) {
    FREE.lock(|f| f.set((mark, f.get().1)));
}

/// What comparing a code needs, and more than cutting out a map needs.
const LARGE_ROOM: usize = Cost::UNLOCK.kib as usize * 1024;
const _: () = assert!(size_of::<pick::Memory>() <= LARGE_ROOM);
/// Where that is, once somebody has wanted it, and whether it is lent.
static ROOM: Mutex<Cs, Cell<(usize, bool)>> = Mutex::new(Cell::new((0, false)));

/// Two megabytes for one user at a time: PSRAM has no room for two of them.
/// Given back when it is dropped.
pub struct Lent {
    at: usize,
}

/// `None` while somebody else has it.
pub fn lend() -> Option<Lent> {
    let (at, lent) = ROOM.lock(|r| r.replace((r.get().0, true)));
    if lent {
        return None;
    }
    let at = if at == 0 { take(LARGE_ROOM, 16).unwrap_or(0) } else { at };
    ROOM.lock(|r| r.set((at, true)));
    if at == 0 {
        println!("hand_error no large room");
    }
    Some(Lent { at })
}

impl Lent {
    /// For comparing a code. Empty if there never was room.
    pub fn blocks(&mut self) -> &mut [Block] {
        if self.at == 0 {
            return &mut [];
        }
        // SAFETY: this is the only `Lent`, and a block is made of numbers.
        unsafe { core::slice::from_raw_parts_mut(self.at as *mut Block, LARGE_ROOM / size_of::<Block>()) }
    }

    /// For cutting out a map.
    pub fn maps(self) -> Option<LentToMaps> {
        if self.at == 0 {
            return None;
        }
        // SAFETY: large enough and aligned, see above. `pick::Memory::new`
        // makes nothing but zeros, on a stack that would have to be as large.
        unsafe { core::ptr::write_bytes(self.at as *mut u8, 0, size_of::<pick::Memory>()) };
        Some(LentToMaps(self))
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        ROOM.lock(|r| r.set((self.at, false)));
    }
}

pub struct LentToMaps(Lent);

impl core::ops::Deref for LentToMaps {
    type Target = pick::Memory;
    fn deref(&self) -> &pick::Memory {
        // SAFETY: made in `Lent::maps`, and nobody else has it.
        unsafe { &*(self.0.at as *const pick::Memory) }
    }
}

impl core::ops::DerefMut for LentToMaps {
    fn deref_mut(&mut self) -> &mut pick::Memory {
        // SAFETY: as above.
        unsafe { &mut *(self.0.at as *mut pick::Memory) }
    }
}

/// The same place for every call: only for one user at a time, and only until
/// the next call.
#[cfg(feature = "lab")]
pub fn scratch<T>() -> &'static mut MaybeUninit<T> {
    const SIZE: usize = 2 * 1024 * 1024 + 4096;
    static PLACE: Mutex<Cs, Cell<usize>> = Mutex::new(Cell::new(0));
    const { assert!(size_of::<T>() + 64 <= SIZE && align_of::<T>() <= 64) };
    let mut at = PLACE.lock(Cell::get);
    if at == 0 {
        at = psram::<[u8; SIZE]>().as_mut_ptr() as usize;
        PLACE.lock(|p| p.set(at));
    }
    // SAFETY: inside the place, aligned; the callers take turns.
    unsafe { &mut *(at.next_multiple_of(64) as *mut MaybeUninit<T>) }
}

/// The stack for [`with_large_stack`], when nobody uses it.
#[cfg(feature = "lab")]
static LARGE: Mutex<Cs, Cell<Option<thread::ThreadSpawner>>> = Mutex::new(Cell::new(None));

/// Forgets how much of the large stack was used before.
#[cfg(feature = "lab")]
pub fn repaint_large() {
    let large = STACKS.lock(|s| s.get().into_iter().flatten().find(|s| s.name == "large"));
    // Nobody uses it while its spawner lies here.
    if let (Some(p), true) = (large, LARGE.lock(|l| l.take().map(|s| l.set(Some(s))).is_some())) {
        // SAFETY: as in `paint`.
        unsafe { core::ptr::write_bytes(p.start as *mut u8, PAINT, p.size) };
    }
}

/// Runs `f` on a stack of 192 KB in PSRAM and waits for it, with everything
/// else on this executor. For things that are done once.
#[cfg(feature = "lab")]
pub fn with_large_stack(f: impl FnOnce() + Send + 'static) {
    let spawner = LARGE.lock(Cell::take).unwrap_or_else(|| {
        // SAFETY: the stack consists of bytes that need not be initialised.
        let stack = unsafe { psram::<thread::Stack<{ 192 * 1024 }>>().assume_init_mut() };
        paint("large", stack);
        thread::ThreadSpawner::from_static(stack).with_name("large").with_pinned_to(Cpu::ProCpu)
    });
    let ((), spawner) = spawner.spawn(f).join();
    LARGE.lock(|l| l.set(Some(spawner)));
}

const PAINT: u8 = 0xa5;

/// A stack that tells how much of it was used.
#[derive(Clone, Copy)]
struct Painted {
    name: &'static str,
    start: usize,
    size: usize,
    /// How much was used before it was painted anew.
    before: usize,
}

impl Painted {
    /// Where the stack may still be used: the first bytes hold a guard word.
    fn bottom(&self) -> usize {
        self.start + 128
    }

    /// The most that was ever used since the start.
    fn used(&self) -> usize {
        let words = (self.bottom()..self.start + self.size).step_by(4).map(|a| {
            // SAFETY: inside the stack; it may change while we look.
            unsafe { (a as *const u32).read_volatile() }
        });
        let unused = 128 + 4 * words.take_while(|w| *w == u32::from_ne_bytes([PAINT; 4])).count();
        (self.size - unused).max(self.before)
    }
}
static STACKS: Mutex<Cs, Cell<[Option<Painted>; 10]>> = Mutex::new(Cell::new([None; 10]));

fn note(p: Painted) {
    STACKS.lock(|s| {
        let mut all = s.get();
        // The same thread again, or a new one.
        if let Some(free) = all.iter_mut().find(|s| s.is_none_or(|s| s.name == p.name)) {
            *free = Some(p);
        }
        s.set(all);
    });
}

/// Paints a stack that nobody uses yet.
pub fn paint<T>(name: &'static str, stack: &mut T) {
    // SAFETY: a stack's bytes have no meaning before it is used.
    unsafe { core::ptr::write_bytes(core::ptr::from_mut(stack).cast::<u8>(), PAINT, size_of_val(stack)) };
    note(Painted { name, start: core::ptr::from_mut(stack) as usize, size: size_of::<T>(), before: 0 });
}

/// Paints the rest of the stack that we are on, which is the main stack of
/// core 0: all internal memory that nothing else was given.
///
/// Must have a frame of its own. Inlined into `main`, whose frame is larger
/// than 512 bytes, it painted over the variables of `main`, and whether the
/// device started depended on where the compiler had put them.
#[inline(never)]
pub fn paint_main() {
    unsafe extern "C" {
        static mut _stack_end_cpu0: u8;
        static _stack_start_cpu0: u8;
    }
    let here = 0u32;
    // SAFETY: the symbols come from the linker script. Between the guard word
    // at the end and a little below us nothing is in use.
    unsafe {
        let start = (&raw mut _stack_end_cpu0) as usize + 256;
        let free = (&raw const here) as usize - 512 - start;
        core::ptr::write_bytes(start as *mut u8, PAINT, free);
        note(Painted { name: "main", start, size: (&raw const _stack_start_cpu0) as usize - start, before: 0 });
    }
}

/// The interface has closed all secrets: the threads that saw some of them
/// wipe their stacks too. Network, hardware and sound.
pub static LOCKED: [Signal<Cs, ()>; 3] = [const { Signal::new() }; 3];

/// A task of its own on such a thread: between two steps of an executor
/// nothing but the executor itself is on the stack.
#[embassy_executor::task(pool_size = 3)]
pub async fn wiper(name: &'static str, locked: &'static Signal<Cs, ()>) {
    loop {
        locked.wait().await;
        wipe(name, |bottom| {
            secret::wipe_stack(bottom);
            true
        });
    }
}

/// For the thread with this stack, from as far up in it as possible: `f` may
/// overwrite what lies below us, down to the address that it gets, and says
/// whether it has. Then the rest is painted anew, so that [`report`] can go on
/// measuring; what was used before is not forgotten.
///
/// `f` goes down in steps, and an interrupt uses the stack below it. So it has
/// to stop a kilobyte earlier than it could; painting does not go down, and
/// covers that part too.
#[inline(never)]
pub fn wipe(name: &str, f: impl FnOnce(usize) -> bool) -> bool {
    let Some(mut p) = STACKS.lock(|s| s.get().into_iter().flatten().find(|s| s.name == name)) else { return false };
    // Some 30 us.
    p.before = p.used();
    if !f(p.bottom() + 1024) {
        return false;
    }
    let here = 0u32;
    // SAFETY: as in `paint_main`; this is the stack that we are on.
    unsafe {
        let free = ((&raw const here) as usize).saturating_sub(512 + p.bottom());
        core::ptr::write_bytes(p.bottom() as *mut u8, PAINT, free.min(p.size));
    }
    note(p);
    true
}

pub fn report() {
    for p in STACKS.lock(Cell::get).iter().flatten() {
        println!("hand_stack {} size={} used={} free={}", p.name, p.size, p.used(), p.size - p.used());
    }
    let (free, end) = FREE.lock(Cell::get);
    let heap = esp_alloc::HEAP.stats();
    println!("hand_heap size={} used={} most={}", heap.size, heap.current_usage, heap.max_usage);
    println!("hand_psram free={}", end - free);
}

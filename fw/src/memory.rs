//! PSRAM, and how much of each stack was ever used.
use core::{
    cell::Cell,
    mem::{MaybeUninit, size_of, size_of_val},
};
use embassy_sync::blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs};
use esp_hal::{
    peripherals::PSRAM,
    psram::{FlashFreq, Psram, PsramConfig, PsramMode, SpiRamFreq},
};
use esp_println::println;

/// Next free byte and end of the PSRAM, which is given out once and for ever.
static FREE: Mutex<Cs, Cell<(usize, usize)>> = Mutex::new(Cell::new((0, 0)));
/// Where the PSRAM begins, which is also its first page of 64 KB.
static FIRST: Mutex<Cs, Cell<usize>> = Mutex::new(Cell::new(0));

pub fn start(psram: PSRAM<'static>) {
    // Four data lines at 80 MHz, the most this board's chip allows.
    let config = PsramConfig {
        mode: PsramMode::QuadSpi,
        flash_frequency: FlashFreq::FlashFreq80m,
        ram_frequency: SpiRamFreq::Freq80m,
        ..PsramConfig::default()
    };
    let psram = Psram::new(psram, config);
    let (start, size) = psram.raw_parts();
    FREE.lock(|f| f.set((start as usize, start as usize + size)));
    FIRST.lock(|f| f.set(start as usize));
}

/// Cuts whole pages of 64 KB off the end, for somebody who shows them at
/// another address: where they are now, and the number of the first page.
pub fn take_end(size: usize) -> Option<(usize, usize)> {
    const PAGE: usize = 64 * 1024;
    FREE.lock(|f| {
        let (free, end) = f.get();
        let at = end.checked_sub(size)? / PAGE * PAGE;
        if at < free {
            return None;
        }
        f.set((free, at));
        Some((at, (at - FIRST.lock(Cell::get)) / PAGE))
    })
}

/// Room for a `T` until the next reset. PSRAM is slower than internal
/// memory, and cannot be reached while the flash is written.
pub fn psram<T>() -> &'static mut MaybeUninit<T> {
    let at = FREE.lock(|f| {
        let (free, end) = f.get();
        let at = free.next_multiple_of(align_of::<T>().max(16));
        assert!(at + size_of::<T>() <= end, "PSRAM is full");
        f.set((at + size_of::<T>(), end));
        at
    });
    // SAFETY: inside the mapped PSRAM, aligned, and never given out twice.
    unsafe { &mut *(at as *mut MaybeUninit<T>) }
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
static LARGE: Mutex<Cs, Cell<Option<esp_rtos::thread::ThreadSpawner>>> = Mutex::new(Cell::new(None));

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
    use esp_hal::system::Cpu;
    use esp_rtos::thread;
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
}
static STACKS: Mutex<Cs, Cell<[Option<Painted>; 7]>> = Mutex::new(Cell::new([None; 7]));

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
    note(Painted { name, start: core::ptr::from_mut(stack) as usize, size: size_of::<T>() });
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
        note(Painted { name: "main", start, size: (&raw const _stack_start_cpu0) as usize - start });
    }
}

pub fn report() {
    for p in STACKS.lock(Cell::get).iter().flatten() {
        // The first bytes hold the guard word.
        let bytes = (p.start + 128..p.start + p.size).map(|a| {
            // SAFETY: inside the stack; it may change while we look.
            unsafe { (a as *const u8).read_volatile() }
        });
        let unused = 128 + bytes.take_while(|b| *b == PAINT).count();
        println!("hand_stack {} size={} used={} free={unused}", p.name, p.size, p.size - unused);
    }
    let (free, end) = FREE.lock(Cell::get);
    let heap = esp_alloc::HEAP.stats();
    println!("hand_heap size={} used={} most={}", heap.size, heap.current_usage, heap.max_usage);
    println!("hand_psram free={}", end - free);
}

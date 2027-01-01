//! PSRAM, and how much of each stack was ever used.
//!
//! All of the PSRAM lies in one piece at [`START`], and no page of it ever
//! moves. Its end is Rune's window, whose address the Rune image was linked
//! for. In front of that lies the large room, see [`lend`]: without it no code
//! can be compared, so it has its place before anybody else gets one. Before
//! either is used for the first time, the end is lent to one very large stack:
//! [`with_huge_stack`].
//!
//! What is given out for ever has the rest. The linker adds that up, see
//! `fw/psram.x`, so that too much is seen before it runs.
use crate::{charge::Guarded, flash, rune};
use core::{
    cell::Cell,
    mem::{MaybeUninit, size_of, size_of_val},
    pin::Pin,
    sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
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
use hand_fs::DirEntry;
use hand_net::pick;
use hand_system::{
    exchange,
    gallery::Darkroom,
    listing::{NextList, SLOTS, Slot},
    map::{Easel, Map, Pictures},
    part::Part,
};
use hand_vault::{Block, kdf::Cost, secret};

/// What this board has.
const SIZE: usize = 8 * 1024 * 1024;
const END: usize = rune::RAM + rune::RAM_BYTES;
pub const START: usize = END - SIZE;

/// What comparing a code needs. The rest of the time its back holds the map's
/// pictures and the list that is being read, and its front is for whoever has
/// [`Lent`] it.
const LARGE_ROOM: usize = Cost::UNLOCK.kib as usize * 1024;
struct Back {
    pictures: Pictures,
    easel: Easel,
}
const BACK: usize = rune::RAM - size_of::<Back>().next_multiple_of(64);
const LISTS: usize = BACK - size_of::<[Slot; SLOTS]>().next_multiple_of(64);
const FRONT_ROOM: usize = LISTS - ROOM;
const _: () = assert!(size_of::<pick::Memory>() <= FRONT_ROOM && align_of::<Back>() <= 64);
const _: () = assert!(size_of::<exchange::Memory>() <= FRONT_ROOM && align_of::<exchange::Memory>() <= 64);
const _: () = assert!(size_of::<Darkroom>() <= FRONT_ROOM && align_of::<Darkroom>() <= 64);
const ROOM: usize = rune::RAM - LARGE_ROOM;
const _: () = assert!(ROOM.is_multiple_of(64));
const _: () = assert!(ROOM - START == 3840 * 1024, "psram.x and tools/check_psram.py count with this too");

/// Next free byte and end of what is given out, once and for ever: all in
/// front of the large room.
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
        FREE.lock(|f| f.set((START, ROOM)));
    } else {
        // Whoever wants some will panic, but the guard comes before them.
        println!("hand_error psram at={start:?} size={size}");
    }
}

/// A stack for things that are built on it and then moved to their places.
type Huge = thread::Stack<{ 3 * 1024 * 1024 + 512 * 1024 }>;
/// At the very end. It covers Rune's window and some of the large room.
const HUGE: usize = (END - size_of::<Huge>()) / 64 * 64;
const _: () = assert!(ROOM <= HUGE && HUGE < rune::RAM);

/// Runs `f` on a very large stack at the end of the PSRAM, which is free again
/// afterwards, and waits for it. Meanwhile this thread, whose stack is in
/// internal memory, writes the flash for `f`. Once, and before Rune.
pub fn with_huge_stack<T: Send + 'static>(_: Guarded, f: impl FnOnce() -> T + Send + 'static) -> T {
    let room = Whole::take().expect("a code is compared before the start");
    // SAFETY: inside the PSRAM. Rune does not run yet and the large room is
    // ours, so nobody else gets this memory before the thread has ended; a
    // stack's bytes need no value.
    let stack = unsafe { &mut *(HUGE as *mut Huge) };
    // If the last start ended while a code was compared, that is still there.
    // The rest of the room is wiped with the stack.
    // SAFETY: as above.
    unsafe { core::ptr::write_bytes(ROOM as *mut u8, 0, HUGE - ROOM) };
    let first = thread::ThreadSpawner::from_static(stack).with_name("first").with_pinned_to(Cpu::ProCpu).spawn(f);
    flash::help(|| first.is_finished());
    let (made, _) = first.join();
    // While no code is set the keys were there, and one that is set later
    // does not change them. Rune's window is emptied before Rune starts.
    // SAFETY: the thread has ended, and nobody else has got this memory yet.
    unsafe { core::ptr::write_bytes(HUGE as *mut u8, 0, rune::RAM - HUGE) };
    drop(room);
    made
}

/// A word of a stack, for whoever follows one that may be damaged. All stacks
/// lie in the internal memory below the cache or in the PSRAM, and reading
/// there never fails.
pub fn word(at: u32) -> Option<u32> {
    let at = at as usize;
    let there = (0x3fc8_8000..0x3fcf_0000).contains(&at) || (START..END).contains(&at);
    // SAFETY: there is memory, and any bytes are a number.
    (there && at.is_multiple_of(4)).then(|| unsafe { (at as *const u32).read_volatile() })
}

/// Room for a `T` until the next reset. PSRAM is slower than internal
/// memory, and cannot be reached while the flash is written.
#[inline(always)]
pub fn psram<T>() -> &'static mut MaybeUninit<T> {
    // `psram.x` has seen to it that this fits.
    try_psram().unwrap_or_else(|| panic!("no {} bytes of PSRAM", size_of::<T>()))
}

/// The same, for somebody who can do without.
#[inline(always)]
pub fn try_psram<T>() -> Option<&'static mut MaybeUninit<T>> {
    // Two marks in sections that never get to the device: `psram.x` lets no
    // firmware be linked that asks for too much, and `tools/check_psram.py`
    // says who asks. Inlined, or two who want the same type would count once.
    // SAFETY: no instruction.
    unsafe {
        core::arch::asm!(
            "77:",
            ".pushsection .hand_psram, \"\", @nobits",
            ".space {size}",
            ".popsection",
            ".pushsection .debug_hand_psram, \"\"",
            ".long 77b, {size}",
            ".popsection",
            size = const size_of::<T>().next_multiple_of(16),
            options(nomem, nostack, preserves_flags),
        );
    }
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

/// A `T` in PSRAM. Inlined for the marks of [`try_psram`]: the compiler makes
/// one function of two with the same code, such as those for 8 KB of zeros
/// each, and both would count once.
#[inline(always)]
pub fn place<T>(make: impl FnOnce() -> T) -> &'static mut T {
    put(psram(), make)
}

/// Large values pass over the stack once: this has a frame of its own, so that
/// a caller who makes several needs room for one.
#[inline(never)]
fn put<T>(room: &'static mut MaybeUninit<T>, make: impl FnOnce() -> T) -> &'static mut T {
    room.write(make())
}

/// What [`far`] runs.
pub type Far = Pin<&'static mut dyn Future<Output = ()>>;

/// What a task keeps between two steps, in PSRAM. For slow tasks: a task's own
/// place is in internal memory, which is short.
///
/// Not for one that uses the SPI bus: esp-hal keeps the descriptors of a
/// transfer in the future, and the hardware finds them in internal memory only.
#[inline(always)]
pub fn far_away(work: impl Future<Output = ()> + 'static) -> Far {
    Pin::static_mut(place(|| work))
}

/// The task for one of those. One place too few shows itself only on the
/// device, as a fall at the start; so `tools/test_places.py` counts who asks,
/// and wants one place to spare.
#[embassy_executor::task(pool_size = 28)]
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

/// So much of the large room was given away for ever, from its front on.
static LOST: AtomicUsize = AtomicUsize::new(0);

/// As [`erased`], but it takes the large room for it. For stores in place of
/// broken ones, while the services are built. The huge stack does not reach there.
pub fn erased_room(len: usize) -> &'static [AtomicU8] {
    let at = ROOM + LOST.fetch_add(len.next_multiple_of(16), Ordering::Relaxed);
    assert!(at + len <= HUGE.min(LISTS), "no room for stores in memory");
    // SAFETY: nobody gets the front of the room any more, see `is_room_lost`,
    // and this piece of it is given out once. Written before it is lent.
    unsafe {
        core::ptr::write_bytes(at as *mut u8, 0xff, len);
        core::slice::from_raw_parts(at as *const AtomicU8, len)
    }
}

/// No code can be compared, and no map be cut out, until the next start.
pub fn is_room_lost() -> bool {
    LOST.load(Ordering::Relaxed) > 0
}

/// Who has something of the large room.
struct Taken {
    front: AtomicBool,
    lists: AtomicBool,
    easel: AtomicBool,
    pictures: AtomicBool,
}
static TAKEN: Taken = Taken {
    front: AtomicBool::new(false),
    lists: AtomicBool::new(false),
    easel: AtomicBool::new(false),
    pictures: AtomicBool::new(false),
};

/// All of the large room, two megabytes, for comparing a code: PSRAM has no
/// room for them beside everything else.
pub struct Whole(#[expect(dead_code, reason = "gives it back when it is dropped")] [Part; 4]);

impl Whole {
    /// `None` while anybody has something of it.
    fn take() -> Option<Self> {
        let Taken { front, lists, easel, pictures } = &TAKEN;
        Some(Self([Part::take(front)?, Part::take(lists)?, Part::take(easel)?, Part::take(pictures)?]))
    }

    pub fn blocks(&mut self) -> &mut [Block] {
        // SAFETY: nobody else has any of it, and a block is made of numbers.
        unsafe { core::slice::from_raw_parts_mut(ROOM as *mut Block, LARGE_ROOM / size_of::<Block>()) }
    }
}

/// The map gives up its pictures for it, and whoever reads a folder begins
/// anew. They get their memory back with [`give_back`]. `None` while somebody
/// else has the rest; then they keep it.
pub fn lend_all(map: &mut Map<'static>, next: &mut NextList<'static>) -> Option<Whole> {
    let (front, easel) = (lend()?.0, Part::take(&TAKEN.easel)?);
    // There is no other reference to either from here on.
    // Those for experiments lie elsewhere and stay.
    if cfg!(not(feature = "lab")) && next.take_slots().is_some() {
        TAKEN.lists.store(false, Ordering::Release);
    }
    if map.take_pictures().is_some() {
        TAKEN.pictures.store(false, Ordering::Release);
    }
    Some(Whole([front, Part::take(&TAKEN.lists)?, easel, Part::take(&TAKEN.pictures)?]))
}

/// Memory for the pictures of the map and for the list that is being read,
/// unless somebody has it.
pub fn give_back(map: &mut Map<'static>, next: &mut NextList<'static>) {
    set_pictures(map);
    if let Some(slots) = slots() {
        // One by one, as no stack has room for all.
        slots.iter_mut().for_each(|s| _ = s.write(Slot::NEW));
        // SAFETY: each has just been written.
        next.set_slots(unsafe { slots.assume_init_mut() });
    }
}

#[cfg(not(feature = "lab"))]
fn slots() -> Option<&'static mut [MaybeUninit<Slot>]> {
    core::mem::forget(Part::take(&TAKEN.lists)?);
    // SAFETY: in the back of the room, aligned, and nobody else has it.
    Some(unsafe { &mut *(LISTS as *mut [MaybeUninit<Slot>; SLOTS]) })
}

/// Experiments want the room for themselves.
#[cfg(feature = "lab")]
fn slots() -> Option<&'static mut [MaybeUninit<Slot>]> {
    static GIVEN: AtomicBool = AtomicBool::new(false);
    let first = !GIVEN.swap(true, Ordering::Relaxed);
    // SAFETY: nothing is said about any of the slots.
    first.then(|| unsafe { psram::<[MaybeUninit<Slot>; SLOTS]>().assume_init_mut() }.as_mut_slice())
}

fn set_pictures(map: &mut Map<'static>) {
    // Experiments want the room for themselves.
    if cfg!(feature = "lab") {
        return;
    }
    if let Some(p) = Part::take(&TAKEN.pictures) {
        core::mem::forget(p);
        // SAFETY: in the back of the room, aligned, and nobody else has them;
        // they are made of numbers, whatever is there.
        map.set_pictures(unsafe { &mut (*(BACK as *mut Back)).pictures });
    }
}

/// What the painter of maps works in.
pub struct LentEasel(#[expect(dead_code, reason = "gives it back when it is dropped")] Part);

/// `None` while a code is compared.
pub fn easel() -> Option<LentEasel> {
    Part::take(&TAKEN.easel).map(LentEasel)
}

impl core::ops::Deref for LentEasel {
    type Target = Easel;
    fn deref(&self) -> &Easel {
        // SAFETY: as for the pictures; this is the only one.
        unsafe { &(*(BACK as *const Back)).easel }
    }
}

impl core::ops::DerefMut for LentEasel {
    fn deref_mut(&mut self) -> &mut Easel {
        // SAFETY: as above.
        unsafe { &mut (*(BACK as *mut Back)).easel }
    }
}

/// The front of the large room, for one user at a time.
pub struct Lent(Part);

/// `None` while somebody else has it.
pub fn lend() -> Option<Lent> {
    if is_room_lost() {
        return None;
    }
    Part::take(&TAKEN.front).map(Lent)
}

impl Lent {
    /// For cutting out a map.
    pub fn maps(self) -> LentToMaps {
        // SAFETY: large enough and aligned, see above. `pick::Memory::new`
        // makes nothing but zeros, on a stack that would have to be as large.
        unsafe { core::ptr::write_bytes(ROOM as *mut u8, 0, size_of::<pick::Memory>()) };
        LentToMaps(self)
    }

    /// For records that come from the card or go there.
    pub fn records(self) -> LentRecords {
        // SAFETY: large enough and aligned, see above. All of it is made of
        // numbers but the one that is written. No stack has room for all.
        unsafe {
            let m = ROOM as *mut exchange::Memory;
            core::ptr::write_bytes(m, 0, 1);
            (&raw mut (*m).put.entry).write(DirEntry::new());
        }
        LentRecords(self)
    }

    /// For making pictures.
    pub fn darkroom(self) -> LentDarkroom {
        LentDarkroom(self)
    }
}

pub struct LentDarkroom(#[expect(dead_code, reason = "gives it back when it is dropped")] Lent);

impl core::ops::Deref for LentDarkroom {
    type Target = Darkroom;
    fn deref(&self) -> &Darkroom {
        // SAFETY: inside the front of the room, aligned, and nobody else has
        // it; it is made of numbers, whatever is there.
        unsafe { &*(ROOM as *const Darkroom) }
    }
}

impl core::ops::DerefMut for LentDarkroom {
    fn deref_mut(&mut self) -> &mut Darkroom {
        // SAFETY: as above.
        unsafe { &mut *(ROOM as *mut Darkroom) }
    }
}

/// Wiped when it goes back, as private records were in it.
pub struct LentRecords(#[expect(dead_code, reason = "gives it back when it is dropped")] Lent);

impl core::ops::Deref for LentRecords {
    type Target = exchange::Memory;
    fn deref(&self) -> &exchange::Memory {
        // SAFETY: made in `Lent::records`, and nobody else has it.
        unsafe { &*(ROOM as *const exchange::Memory) }
    }
}

impl core::ops::DerefMut for LentRecords {
    fn deref_mut(&mut self) -> &mut exchange::Memory {
        // SAFETY: as above.
        unsafe { &mut *(ROOM as *mut exchange::Memory) }
    }
}

impl Drop for LentRecords {
    fn drop(&mut self) {
        self.wipe();
    }
}

pub struct LentToMaps(#[expect(dead_code, reason = "gives it back when it is dropped")] Lent);

impl core::ops::Deref for LentToMaps {
    type Target = pick::Memory;
    fn deref(&self) -> &pick::Memory {
        // SAFETY: made in `Lent::maps`, and nobody else has it.
        unsafe { &*(ROOM as *const pick::Memory) }
    }
}

impl core::ops::DerefMut for LentToMaps {
    fn deref_mut(&mut self) -> &mut pick::Memory {
        // SAFETY: as above.
        unsafe { &mut *(ROOM as *mut pick::Memory) }
    }
}

/// The large room for experiments, the same for every call: only for one user
/// at a time, and only until the next call. No code can be compared from then on.
#[cfg(feature = "measure")]
pub fn scratch<T>() -> &'static mut MaybeUninit<T> {
    const { assert!(size_of::<T>() <= LARGE_ROOM && align_of::<T>() <= 64) };
    static OURS: AtomicBool = AtomicBool::new(false);
    if !OURS.swap(true, Ordering::Relaxed) {
        core::mem::forget(Whole::take().expect("the large room is in use"));
    }
    // SAFETY: the room is aligned and ours for ever; the callers take turns.
    unsafe { &mut *(ROOM as *mut MaybeUninit<T>) }
}

/// The stack for [`with_large_stack`], when nobody uses it.
#[cfg(feature = "measure")]
static LARGE: Mutex<Cs, Cell<Option<thread::ThreadSpawner>>> = Mutex::new(Cell::new(None));

/// Forgets how much of the large stack was used before.
#[cfg(feature = "measure")]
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
#[cfg(feature = "measure")]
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

/// How much of the stack that was painted with this name was used so far.
pub fn used(name: &str) -> usize {
    STACKS.lock(|s| s.get().into_iter().flatten().find(|s| s.name == name)).map_or(0, |p| p.used())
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
/// wipe their stacks too. Network, hardware, sound and SSH.
pub static LOCKED: [Signal<Cs, ()>; 4] = [const { Signal::new() }; 4];

/// A task of its own on such a thread: between two steps of an executor
/// nothing but the executor itself is on the stack.
#[embassy_executor::task(pool_size = 4)]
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
    // Without the large room. That it is there was settled when this was built.
    let lent = TAKEN.front.load(Ordering::Relaxed);
    println!("hand_psram free={} room={LARGE_ROOM} lent={lent}", end - free);
}

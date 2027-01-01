//! The Rune image: a program of its own in the partition `rune`, which HandOS
//! checks, shows to the processor, starts on a thread and ends again. What
//! crosses the border is in docs/RUNE-ABI.md, and the image in fw-rune/.
//!
//! Rune's memory is a window of its own in PSRAM, at an address where it was
//! linked to. Nothing of HandOS lies there. So when Rune hangs,
//! its thread can be cut off anywhere and the window filled with zeros: no
//! lock, no list and no buffer of HandOS can be left half changed.
//!
//! Without a sound image HandOS runs as before, and [`state`] says why.
use crate::{
    flash, input, live, memory, parts,
    sha::{self, Long},
    sound, ui, update,
};
use core::{
    cell::Cell,
    ptr::NonNull,
    slice,
    sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering},
};
use embassy_futures::yield_now;
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs},
    once_lock::OnceLock,
    signal::Signal,
};
use embassy_time::{Instant, Timer, with_timeout};
use esp_hal::{system::Cpu, time::Duration};
use esp_radio_rtos_driver::{
    self as threads,
    semaphore::{SemaphoreHandle, SemaphoreKind},
};
use esp_rtos::{CurrentThreadHandle, thread};
use hand_apps::{
    services::{LANGUAGES, Reference},
    strings::{EN, Strings},
};
use hand_rune_abi::{
    image::{Header, Start},
    link::Link,
};
use hand_system::{pieces::Pieces, tongue};
use hand_update::{Device, Error, Known, ROOM};

/// The window, at the end of the PSRAM. The address is that of fw-rune/link.x.
pub const RAM: usize = match usize::from_str_radix(env!("RUNE_RAM"), 16) {
    Ok(at) => at,
    Err(_) => panic!("RUNE_RAM"),
};
/// Rune asks for 2 MB of heap. More would leave too little for the services and
/// for comparing a code.
const RAM_PAGES: usize = 36;
pub const RAM_BYTES: usize = RAM_PAGES * 64 * 1024;
/// More than any header may ask for.
const STACK: usize = 96 * 1024;
/// The interface's desk has a ring of its own.
#[cfg(feature = "lab")]
pub const LINK_WORDS: usize = hand_rune_abi::link::words(hand_rune_abi::msg::RING_WORDS);

/// At the end of the window, behind the image's own data and the heap.
#[repr(C, align(64))]
struct Top {
    start: Start,
    stack: thread::Stack<STACK>,
}
const TOP: usize = RAM + RAM_BYTES - size_of::<Top>();

/// The words of a language are at the end of the window, and [`Top`] is in
/// front of them. So whoever keeps English has lost nothing; with another
/// language Rune's heap is smaller, and still as large as Rune asks for.
static HAS_WORDS: AtomicBool = AtomicBool::new(false);

/// Where the words begin, or would. They stay until the device starts again.
const WORDS: usize = RAM + RAM_BYTES - tongue::ROOM;

/// Where [`Top`] is. It changes only while nothing of Rune runs.
fn top() -> usize {
    TOP - if HAS_WORDS.load(Ordering::Relaxed) { tongue::ROOM } else { 0 }
}

/// The first bytes of the partition. After the header that both sides know:
/// the length of the file, without the hash behind it, and what its own
/// variables take of the window.
#[repr(C)]
struct File {
    head: Header,
    len: u32,
    ram: u32,
}
const HASH: usize = 32;
/// The end of the partition says which image it is, for `hand-update`.
const NOTES: usize = hand_update::RUNE_KEPT as usize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    /// Nobody has asked for Rune yet, or it was ended.
    #[default]
    Off,
    /// No image in the partition, or no such partition.
    Missing,
    /// Its hash is wrong.
    Damaged,
    /// Made for another HandOS.
    Version,
    /// This is a release, and nobody it trusts has signed the image.
    Unsigned,
    /// A new image is being installed: see [`rest`].
    Resting,
    /// It wants more memory than there is.
    Size,
    /// This start is one without Rune.
    LeftOut,
    On,
}

static STATE: Mutex<Cs, Cell<State>> = Mutex::new(Cell::new(State::Off));
/// The image was looked at since the start, and is good.
static CHECKED: Mutex<Cs, Cell<bool>> = Mutex::new(Cell::new(false));
/// The window holds nothing but zeros.
static CLEAN: AtomicBool = AtomicBool::new(false);
/// Its thread, for the end.
static THREAD: AtomicUsize = AtomicUsize::new(0);

/// Signalled when Rune has written into the link.
pub static FROM_RUNE: Signal<Cs, ()> = Signal::new();
static TO_RUNE: OnceLock<SemaphoreHandle> = OnceLock::new();

pub fn state() -> State {
    STATE.lock(Cell::get)
}

/// HandOS's end of the link, while Rune is [`State::On`].
#[cfg(feature = "lab")]
pub fn link() -> Option<Link<'static>> {
    CURRENT.lock(Cell::get)
}
static CURRENT: Mutex<Cs, Cell<Option<Link<'static>>>> = Mutex::new(Cell::new(None));

/// There is something for Rune in the link.
pub fn wake() {
    if let Some(s) = TO_RUNE.try_get() {
        s.give();
    }
}

fn file() -> Option<(flash::Area, &'static File)> {
    let area = flash::area(flash::RUNE)?;
    // SAFETY: mapped, aligned, and plain numbers; it only changes while
    // nobody runs it.
    Some((area, unsafe { &*(area.address() as *const File) }))
}

/// The pages about Rune, in the image. They are shown and never run, and have a
/// sum of their own, so this does not wait for [`check`], which takes long.
pub fn reference() -> Option<Reference<'static>> {
    let image = lasting()?;
    Reference::open(hand_rune_abi::image::reference(image)?).ok().filter(Reference::check)
}

/// The letters of books and the lexicon, which are in the image too. Each has a sum of its own.
pub fn pieces() -> Pieces {
    let start = Instant::now();
    let pieces = lasting().map_or(Pieces::NONE, Pieces::open);
    let Pieces { faces, lexicon } = &pieces;
    println!(
        "hand_rune pieces: faces={} lexicon={} ms={}",
        faces.is_some(),
        lexicon.is_some(),
        start.elapsed().as_millis()
    );
    pieces
}

/// The words of a language, by its place in the setting, out of the image into
/// the window. Only the interface calls this, and only while Rune is not wanted:
/// before its first start, or after [`end`] and before the next one. `None` if
/// there is no good table of these very words, or if one language is there
/// already.
pub fn words(language: usize) -> Option<&'static Strings> {
    let code = LANGUAGES.get(language.checked_sub(1)?)?;
    if should_rest() || state() == State::On || HAS_WORDS.load(Ordering::Relaxed) {
        return None;
    }
    let start = Instant::now();
    let table = hand_system::pieces::words(lasting()?, code)?;
    CLEAN.store(false, Ordering::Relaxed);
    // SAFETY: both are inside the window, apart from each other, and nobody
    // uses it now. The first is never given out again. They are bytes, which
    // need no value.
    let (room, scratch) = unsafe {
        (
            slice::from_raw_parts_mut(WORDS as *mut u8, tongue::ROOM),
            slice::from_raw_parts_mut(RAM as *mut u8, hand_words::SCRATCH),
        )
    };
    // Rune can read here, and what the start left is not for it.
    room.fill(0);
    let words = hand_words::load(table, &EN, room, scratch);
    HAS_WORDS.store(words.is_ok(), Ordering::Relaxed);
    println!("hand_rune words: {code} {:?} ms={}", words.as_ref().err(), start.elapsed().as_millis());
    words.ok()
}

/// The image for those who keep something that points into it: the interface
/// and the voice. Nobody else, as [`rest`] asks these two to let go of it.
fn lasting() -> Option<&'static [u8]> {
    let (area, file) = file()?;
    let len = (file.len as usize).min(area.len() as usize - NOTES - HASH);
    // SAFETY: inside the mapped partition. It changes only after both have let
    // go: see `rest`.
    Some(unsafe { slice::from_raw_parts(area.address() as *const u8, len) })
}

/// The program of the motion sensor, which is in the image too. It is copied
/// out in small pieces, and not after somebody wants to write a new image: that
/// one waits for nobody but the interface.
pub struct Sensor {
    at: usize,
    pub left: usize,
}

/// `None`: there is no image, or an older one without it.
pub fn sensor() -> Option<Sensor> {
    if RESTING.load(Ordering::Acquire) {
        return None;
    }
    let (area, file) = file()?;
    let len = (file.len as usize).min(area.len() as usize - NOTES - HASH);
    // SAFETY: inside the mapped partition, and gone at the end of this function.
    let image = unsafe { slice::from_raw_parts(area.address() as *const u8, len) };
    hand_rune_abi::image::sensor(image).map(|b| Sensor { at: b.as_ptr() as usize, left: b.len() })
}

impl embedded_io_async::ErrorType for Sensor {
    type Error = embedded_io_async::ErrorKind;
}

impl embedded_io_async::Read for Sensor {
    async fn read(&mut self, out: &mut [u8]) -> Result<usize, Self::Error> {
        if RESTING.load(Ordering::Acquire) {
            return Err(embedded_io_async::ErrorKind::Interrupted);
        }
        let n = out.len().min(self.left);
        // SAFETY: inside the mapped partition. Should it change just now, wrong
        // bytes arrive, and the sensor refuses them: it checks a signature.
        unsafe { core::ptr::copy_nonoverlapping(self.at as *const u8, out.as_mut_ptr(), n) };
        (self.at, self.left) = (self.at + n, self.left - n);
        Ok(n)
    }
}

/// For [`known`], where Rune's own stack is before Rune runs.
#[repr(C, align(64))]
struct Checking {
    record: [u8; ROOM],
    stack: thread::Stack<{ 64 * 1024 }>,
}
const _: () = assert!(size_of::<Checking>() <= size_of::<Top>());

/// What the record of the image says, if both its signatures are right. One of
/// them takes 24 KB of stack, which core 0's main one does not have to spare.
/// But nothing of Rune runs yet, so there is a large one in its window: only
/// [`start`] calls this, after [`end`], and the image runs only after all of
/// [`check`]. Meanwhile, some 100 ms, nothing else runs on this executor.
async fn known(device: Device<'static>) -> Result<Option<Known>, State> {
    // `end` empties the window again if Rune does not start now. If it does, it
    // finds zeros everywhere but in its stack, and `launch` paints that anew.
    CLEAN.store(false, Ordering::Relaxed);
    // SAFETY: inside the window, aligned, and nobody else uses it: see above.
    // It consists of bytes that need no value.
    let place = unsafe { &mut *(top() as *mut Checking) };
    device.read_known(&mut flash::Whole, &mut place.record).await.map_err(|_| State::Missing)?;
    let start = Instant::now();
    memory::paint("rune", &mut place.stack);
    let record: &'static [u8; ROOM] = &place.record;
    let thread = thread::ThreadSpawner::from_static(&mut place.stack).with_name("check").with_pinned_to(Cpu::ProCpu);
    let (known, _) = thread.spawn(move || device.known(record)).join();
    let used = memory::used("rune");
    println!("hand_rune known={} ms={} stack={used}", known.is_some(), start.elapsed().as_millis());
    Ok(known)
}

/// Looks at the whole image, 2.5 MB: once after each start of the device,
/// when Rune is wanted for the first time.
async fn check() -> Result<&'static File, State> {
    let (area, file) = file().ok_or(State::Missing)?;
    let len = file.len as usize;
    if file.head.magic != hand_rune_abi::image::MAGIC
        || len < size_of::<File>()
        || len > area.len() as usize - NOTES - HASH
    {
        return Err(State::Missing);
    }
    if !file.head.fits() {
        return Err(State::Version);
    }
    if file.head.stack as usize > STACK
        || (file.ram as usize).saturating_add(file.head.heap as usize) > top() - RAM - 64
    {
        return Err(State::Size);
    }
    if CHECKED.lock(Cell::get) {
        return Ok(file);
    }
    let device = update::device().ok_or(State::Missing)?;
    let known = known(device).await?;
    let signed = device.rune_start(&mut flash::Whole, known).await.map_err(|e| match e {
        Error::Signature => State::Unsigned,
        Error::Interface => State::Version,
        _ => State::Missing,
    })?;
    if signed.is_some_and(|p| p.len as usize != len + HASH) {
        return Err(State::Damaged);
    }
    // SAFETY: inside the mapped partition: `len` was compared above.
    let bytes = unsafe { slice::from_raw_parts(area.address() as *const u8, len + HASH) };
    // Of an image that is not signed only its own hash can be asked. It says
    // nothing about who made it.
    let (image, expected) = match &signed {
        Some(part) => (bytes, &part.sha256[..]),
        None => bytes.split_at(len),
    };
    let mut hash = Long::new();
    let (blocks, rest) = image.as_chunks::<64>();
    for part in blocks.chunks(256) {
        {
            let mut unit = sha::UNIT.lock().await;
            hash.add(unit.as_mut().ok_or(State::Damaged)?, part);
        }
        yield_now().await;
    }
    let mut unit = sha::UNIT.lock().await;
    let hash = hash.end(unit.as_mut().ok_or(State::Damaged)?, rest);
    drop(unit);
    if hash[..] != *expected {
        if signed.is_some() {
            // So that the same file can be installed again.
            println!("hand_rune damaged {:?}", device.rune_is_damaged(&mut flash::Whole).await);
        }
        return Err(State::Damaged);
    }
    CHECKED.lock(|c| c.set(true));
    Ok(file)
}

/// Starts Rune, or starts it again with all its memory as new. Only on core
/// 0, where its thread is. `ring` has `words(RING_WORDS)` words. If it is not made
/// `new`, it has to hold a link that no Rune has used, and what lies in there
/// already reaches this one.
pub async fn start(ring: &'static [AtomicU32], new: bool) -> State {
    if !parts::has(parts::RUNE) {
        return State::LeftOut;
    }
    end().await;
    if should_rest() {
        return State::Resting;
    }
    let state = match check().await {
        Ok(file) => {
            let link = if new { Link::create(ring) } else { Link::join(ring).ok() };
            CURRENT.lock(|c| c.set(link));
            launch(file, ring);
            State::On
        }
        Err(s) => s,
    };
    STATE.lock(|s| s.set(state));
    state
}

fn launch(file: &'static File, ring: &'static [AtomicU32]) {
    TO_RUNE.get_or_init(|| SemaphoreHandle::new(SemaphoreKind::Counting { max: 1, initial: 0 }));
    let heap = (RAM + file.ram as usize).next_multiple_of(16);
    // SAFETY: the window belongs to Rune, and `end` has made sure that no
    // thread uses it. Both parts are written before they are used.
    let at = self::top();
    let top = unsafe { &mut *(at as *mut Top) };
    CLEAN.store(false, Ordering::Relaxed);
    memory::paint("rune", &mut top.stack);
    top.start = Start {
        version: hand_rune_abi::VERSION,
        link_words: ring.len() as u32,
        link: ring.as_ptr(),
        heap: heap as *mut u8,
        heap_bytes: (at - heap) as u32,
        now,
        clock,
        wait,
        wake: news,
        give_way,
    };
    let entry = file.head.entry;
    FROM_RUNE.reset();
    thread::ThreadSpawner::from_static(&mut top.stack)
        .with_name("rune")
        // Below everything else of core 0.
        .with_priority(0)
        .with_pinned_to(Cpu::ProCpu)
        .spawn(move || {
            THREAD.store(threads::current_task().as_ptr() as usize, Ordering::Release);
            // SAFETY: written above, at the beginning of `Top`, and left
            // alone until this thread has ended.
            entry(unsafe { &*(at as *const Start) })
        })
        .detach();
}

static RESTING: AtomicBool = AtomicBool::new(false);
/// The interface has ended Rune for [`rest`].
pub static RESTS: Signal<Cs, ()> = Signal::new();

/// Somebody changes the image.
pub fn should_rest() -> bool {
    RESTING.load(Ordering::Acquire)
}

/// While it is kept, nobody reads or runs the image.
pub struct Rest(());

impl Drop for Rest {
    fn drop(&mut self) {
        CHECKED.lock(|c| c.set(false));
        RESTING.store(false, Ordering::Release);
        // Rune is made ready again.
        input::offer(input::What::Services);
    }
}

/// Asks the interface to end Rune and to let go of the reference and the [`pieces`], and then the voice to give the
/// lexicon back, for a new image. `None` if an app is open, or if somebody does not answer. One at a time.
pub async fn rest() -> Option<Rest> {
    RESTS.reset();
    RESTING.store(true, Ordering::Release);
    let rest = Rest(());
    if parts::has(parts::RUNE) {
        input::send(input::What::Services).await;
        with_timeout(embassy_time::Duration::from_secs(5), RESTS.wait()).await.ok()?;
        // The interface has taken it away already; the voice may be in the middle of a word.
        with_timeout(embassy_time::Duration::from_secs(5), sound::lexicon_is_back()).await.ok()?;
    }
    Some(rest)
}

/// Ends Rune wherever it is, and leaves nothing of what it knew.
pub async fn end() {
    CURRENT.lock(|c| c.set(None));
    if state() == State::On {
        // It may not have run at all yet.
        while THREAD.load(Ordering::Acquire) == 0 {
            Timer::after_millis(1).await;
        }
        let thread = THREAD.swap(0, Ordering::AcqRel);
        // SAFETY: a thread of this core that is not the one we are on. It
        // holds nothing of HandOS: see above.
        unsafe { threads::schedule_task_deletion(NonNull::new(thread as *mut ()).map(|p| p.cast())) };
        STATE.lock(|s| s.set(State::Off));
    }
    if CLEAN.load(Ordering::Relaxed) {
        return;
    }
    // In parts: all of it would hold up core 0 for a tenth of a second.
    let end = if HAS_WORDS.load(Ordering::Relaxed) { WORDS } else { RAM + RAM_BYTES };
    for at in (RAM..end).step_by(32 * 1024) {
        // SAFETY: the window but for the words, which nobody uses now.
        unsafe { core::ptr::write_bytes(at as *mut u8, 0, 32 * 1024) };
        yield_now().await;
    }
    CLEAN.store(true, Ordering::Relaxed);
}

/// Survives a restart: whether Rune took the device down with it, which can
/// only happen by a wild access or a full stack.
#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut LAST: u32 = 0;
const FELL: u32 = 0x5275_6e65;
static HAS_FALLEN: AtomicBool = AtomicBool::new(false);

/// For the panic handler: was it Rune?
pub fn note_fall() {
    let thread = THREAD.load(Ordering::Relaxed);
    let here = thread != 0 && threads::current_task().as_ptr() as usize == thread;
    // SAFETY: nothing else runs any more that would use it.
    unsafe { (&raw mut LAST).write(if here { FELL } else { 0 }) };
}

/// Once, before core 1 runs.
pub fn learn_fall() {
    // SAFETY: there is only this thread yet.
    let last = unsafe { (&raw mut LAST).replace(0) };
    HAS_FALLEN.store(last == FELL, Ordering::Relaxed);
}

/// The device had to start again because of Rune.
pub fn fell() -> bool {
    HAS_FALLEN.load(Ordering::Relaxed)
}

// What the image may call. Nothing here keeps a lock that the end of the
// thread could leave closed, except inside critical sections, which nobody
// interrupts.

extern "C" fn now() -> u64 {
    Instant::now().as_millis()
}

/// Seconds that the owner's clock is ahead of UTC, also with summer time.
static AHEAD: AtomicI32 = AtomicI32::new(0);

/// From the interface, which knows the owner's time zone, whenever it looks at
/// the time.
pub fn set_ahead(seconds: i64) {
    AHEAD.store(seconds as i32, Ordering::Relaxed);
}

extern "C" fn clock() -> i64 {
    // 0 while the time is unknown.
    live::unix().map_or(0, |utc| utc + i64::from(AHEAD.load(Ordering::Relaxed)))
}

extern "C" fn wait(ms: u32) {
    if let Some(s) = TO_RUNE.try_get() {
        s.take((ms != u32::MAX).then(|| ms.saturating_mul(1000)));
    }
}

extern "C" fn news() {
    FROM_RUNE.signal(());
    #[cfg(feature = "lab")]
    crate::rune_lab::NEWS.signal(());
}

/// Whoever sends RUN sets this, and takes it back at COMPILED or ENDED.
pub static COMPILING: AtomicBool = AtomicBool::new(false);

/// Rune asks this about once a millisecond. While core 1 draws, both would
/// fight for the caches and the PSRAM, and the picture has to win. A compiler
/// can also wait between two pictures of a movement; a running app cannot, as
/// it may be what draws them.
extern "C" fn give_way() {
    #[cfg(feature = "lab")]
    crate::rune_lab::maybe_crash();
    while ui::wants_all() || (COMPILING.load(Ordering::Relaxed) && ui::is_moving()) {
        CurrentThreadHandle::get().delay(Duration::from_millis(1));
    }
}

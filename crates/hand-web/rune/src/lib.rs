//! Rune in a worker of the page: `site/try/rune.js`.
//!
//! Rune waits in the middle of its work, for the owner or for an answer. A
//! worker cannot do that and hear messages at the same time, so [`pause`] is a
//! function that the browser suspends: with "JavaScript Promise Integration"
//! the whole stack of [`serve`] rests until a promise is kept. While it rests,
//! the worker may call [`put`] and [`take`]: they come and go on the same stack
//! in the module's memory, below what rests there.
//!
//! Messages lie in the same kind of link that HandOS and Rune share on the
//! device. The kinds from [`STOP`] on are words of the link itself, the same as
//! in `hand_rune::pc::pipe`.
#![no_std]

use core::{
    alloc::{GlobalAlloc, Layout},
    arch::wasm32,
    cell::{Cell, UnsafeCell},
    fmt::Write,
    panic::PanicInfo,
    ptr::{self, NonNull},
    sync::atomic::AtomicU32,
};
use hand_rune::{Port, Setup};
use hand_rune_abi::link::{Link, words};
use hand_rune_abi::msg::MESSAGE_MAX;
use rlsf::Tlsf;

const STOP: u32 = 0xFFF0;
const GO_ON: u32 = 0xFFF1;
const CLOCK: u32 = 0xFFF2;

/// Bytes for all of Rune: four times those of the device, as pointers are as
/// large here and nobody else needs them.
const HEAP: usize = 8 << 20;
/// What programs may believe to have as a stack. That of the module is larger,
/// see `xtask/src/web.rs`, and so is the browser's own.
const STACK: usize = 128 * 1024;
/// So long Rune works at most before it lets the worker hear its messages, in
/// milliseconds.
const BREATH: f64 = 30.0;
const RING: usize = 64 * 1024;

#[link(wasm_import_module = "page")]
unsafe extern "C" {
    /// Rests until something was [`put`], or for so many milliseconds.
    safe fn pause(ms: u32);
    /// Milliseconds since some start.
    safe fn now() -> f64;
    /// There are messages to [`take`].
    safe fn wake();
}

struct One<T>(T);
// SAFETY: the module has one thread.
unsafe impl<T> Sync for One<T> {}

static WORDS: [AtomicU32; words(RING)] = [const { AtomicU32::new(0) }; words(RING)];
/// The bytes of a message on their way in or out.
static BUFFER: One<UnsafeCell<[u8; MESSAGE_MAX]>> = One(UnsafeCell::new([0; MESSAGE_MAX]));
static HAND: One<Cell<Option<Link<'static>>>> = One(Cell::new(None));
/// Seconds by which the owner's clock is ahead of [`now`].
static AHEAD: One<Cell<f64>> = One(Cell::new(0.));
/// When Rune last rested.
static RESTED: One<Cell<f64>> = One(Cell::new(0.));

struct Heap(UnsafeCell<Tlsf<'static, u32, u32, 22, 32>>);
// SAFETY: one thread.
unsafe impl Sync for Heap {}
#[global_allocator]
static HEAP_OF_RUNE: Heap = Heap(UnsafeCell::new(Tlsf::new()));

// SAFETY: rlsf keeps the rules, and nobody enters it twice at once: it never
// rests.
unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        unsafe { (*self.0.get()).allocate(l) }.map_or(ptr::null_mut(), NonNull::as_ptr)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { (*self.0.get()).deallocate(NonNull::new_unchecked(p), l.align()) }
    }
    unsafe fn realloc(&self, p: *mut u8, old: Layout, size: usize) -> *mut u8 {
        // SAFETY: the caller promises that the new size is a valid one.
        let new = unsafe { Layout::from_size_align_unchecked(size, old.align()) };
        unsafe { (*self.0.get()).reallocate(NonNull::new_unchecked(p), new) }.map_or(ptr::null_mut(), NonNull::as_ptr)
    }
}

struct Page(Link<'static>);

impl Page {
    fn rest(ms: u32) {
        pause(ms);
        RESTED.0.set(now());
    }
}

impl Port for Page {
    fn link(&self) -> Link<'_> {
        self.0
    }
    fn now(&self) -> u64 {
        now() as u64
    }
    fn clock(&self) -> i64 {
        (AHEAD.0.get() + now() / 1000.) as i64
    }
    fn wait(&self, ms: u32) {
        Self::rest(ms);
    }
    fn wake(&self) {
        wake();
    }
    fn give_way(&self) {
        if now() - RESTED.0.get() >= BREATH {
            Self::rest(0);
        }
    }
}

/// Makes the link. Once, before everything else. False without memory.
#[unsafe(no_mangle)]
extern "C" fn begin() -> bool {
    const PAGE: usize = 64 * 1024;
    let first = wasm32::memory_grow::<0>(HEAP / PAGE);
    let Some(block) = (first != usize::MAX).then(|| NonNull::new((first * PAGE) as *mut u8)).flatten() else {
        return false;
    };
    // SAFETY: these pages are new, and nobody else knows them.
    unsafe {
        (*HEAP_OF_RUNE.0.get()).insert_free_block_ptr(NonNull::slice_from_raw_parts(block, HEAP));
    }
    HAND.0.set(Link::create(&WORDS));
    HAND.0.get().is_some()
}

/// Runs programs. It rests again and again, and returns only if the link is
/// broken.
#[unsafe(no_mangle)]
extern "C" fn serve() {
    if let Ok(link) = Link::join(&WORDS) {
        hand_rune::serve(&Page(link), Setup { keep: true, stack: STACK, ..Setup::default() });
    }
}

/// Where the bytes of a message belong before [`put`], and lie after [`take`].
#[unsafe(no_mangle)]
extern "C" fn buffer() -> *mut u8 {
    BUFFER.0.get().cast()
}

/// A message for Rune, of so many bytes in the buffer. False if there is no
/// room now.
#[unsafe(no_mangle)]
extern "C" fn put(kind: u32, len: usize) -> bool {
    let Some(link) = HAND.0.get() else { return false };
    // SAFETY: the page has written them, and does not do so while this runs.
    let all: &[u8; MESSAGE_MAX] = unsafe { &*BUFFER.0.get() };
    let Some(bytes) = all.get(..len) else { return true };
    match kind {
        STOP => link.stop(bytes.first_chunk().map_or(0, |b| u32::from_le_bytes(*b))),
        GO_ON => link.go_on(),
        CLOCK => {
            let local = bytes.first_chunk().map_or(0, |b| i64::from_le_bytes(*b));
            AHEAD.0.set(local as f64 - now() / 1000.);
        }
        _ => return link.send(kind as u16, &[bytes]).is_ok(),
    }
    true
}

/// The next message from Rune: its kind in the upper half and its length in
/// the lower one, or -1.
#[unsafe(no_mangle)]
extern "C" fn take() -> i64 {
    let Some(link) = HAND.0.get() else { return -1 };
    // SAFETY: as in `put`.
    let all: &mut [u8; MESSAGE_MAX] = unsafe { &mut *BUFFER.0.get() };
    match link.receive(all) {
        Ok(Some((kind, len))) => i64::from(kind) << 32 | len as i64,
        _ => -1,
    }
}

/// The beginning of a message, without memory from the heap.
struct Text {
    bytes: [u8; 300],
    len: usize,
}

impl Write for Text {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for c in s.chars() {
            let Some(to) = self.bytes.get_mut(self.len..self.len + c.len_utf8()) else { break };
            c.encode_utf8(to);
            self.len += c.len_utf8();
        }
        Ok(())
    }
}

/// The page hears what happened, and then that this worker is at its end.
#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    static AGAIN: One<Cell<bool>> = One(Cell::new(false));
    if !AGAIN.0.replace(true) {
        let mut text = Text { bytes: [0; 300], len: 0 };
        _ = write!(text, "{info}");
        hand_rune::last_words(core::str::from_utf8(&text.bytes[..text.len]).unwrap_or(""));
    }
    wasm32::unreachable()
}

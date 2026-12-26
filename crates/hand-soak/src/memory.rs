//! Counts what is allocated, and ends the process when one case wants too much.
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// The bodies keep their buffers and what they compare with on the heap; no reader itself needs so much.
const MOST: usize = 256 << 20;

struct Counting;

#[global_allocator]
static ALLOCATOR: Counting = Counting;

static NOW: AtomicUsize = AtomicUsize::new(0);
static MAXIMUM: AtomicUsize = AtomicUsize::new(0);
/// What there was when the case began.
static BEFORE: AtomicUsize = AtomicUsize::new(usize::MAX);

pub fn start() {
    BEFORE.store(NOW.load(Relaxed), Relaxed);
}

/// The most that any case had.
pub fn most() -> usize {
    MAXIMUM.load(Relaxed)
}

fn count(more: usize) {
    let now = NOW.fetch_add(more, Relaxed) + more;
    let own = now.saturating_sub(BEFORE.load(Relaxed));
    MAXIMUM.fetch_max(own, Relaxed);
    if own > MOST {
        // Only once: the message needs memory as well.
        BEFORE.store(usize::MAX, Relaxed);
        eprintln!("the case wants more than {} MB", MOST >> 20);
        std::process::abort();
    }
}

// SAFETY: everything is passed on to the system's allocator as it is.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        // SAFETY: the caller promises what `System` asks for.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        NOW.fetch_sub(layout.size(), Relaxed);
        // SAFETY: as above; `at` came from `System`.
        unsafe { System.dealloc(at, layout) }
    }
}

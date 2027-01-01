//! The samples in the memory that Rune has on the device, with the same way of
//! giving it out. On a PC of 64 bits everything is larger, and there is more
//! of it; `cargo xtask gate bits32` counts as the device does.

use hand_rune::heap::Heap;
use hand_rune::pc::run;
use hand_rune::sample::Hand;
use hand_rune::{Set, Setup};
use hand_rune_abi::msg::Trouble;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, UnsafeCell};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Some less than the image asks for at least, which is 2 MB (`HEADER` in `fw-rune`): on the device numbers of 64 bits
/// begin at multiples of 8, so that lists are a little longer there.
const ROOM: usize = 2_000_000;
const WIDE: usize = if size_of::<usize>() == 8 { ROOM * 3 / 2 } else { ROOM };
const MOST: usize = 8 * 1024 * 1024;

/// Rune's thread gets its memory here, and all others theirs as usual.
struct Shared {
    heap: UnsafeCell<Heap>,
    lock: AtomicBool,
    on: AtomicBool,
    begin: AtomicUsize,
}
// SAFETY: `with` lets one in at a time.
unsafe impl Sync for Shared {}

thread_local!(static OTHER: Cell<bool> = const { Cell::new(false) });

impl Shared {
    fn with<T>(&self, f: impl FnOnce(&mut Heap) -> T) -> T {
        while self.lock.swap(true, Ordering::Acquire) {
            std::hint::spin_loop();
        }
        // SAFETY: the lock.
        let t = f(unsafe { &mut *self.heap.get() });
        self.lock.store(false, Ordering::Release);
        t
    }

    fn is_here(&self, p: *mut u8) -> bool {
        let begin = self.begin.load(Ordering::Relaxed);
        begin > 0 && (begin..begin + MOST).contains(&(p as usize))
    }
}

// SAFETY: both keep the rules, and a piece goes back to where it came from.
unsafe impl GlobalAlloc for Shared {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if !self.on.load(Ordering::Relaxed) || OTHER.with(Cell::get) {
            return unsafe { System.alloc(l) };
        }
        self.with(|h| unsafe { h.take(l) })
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if self.is_here(p) { self.with(|h| unsafe { h.give(p, l) }) } else { unsafe { System.dealloc(p, l) } }
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        if self.is_here(p) {
            self.with(|h| unsafe { h.change(p, l, size) })
        } else {
            unsafe { System.realloc(p, l, size) }
        }
    }
}

#[global_allocator]
static MEMORY: Shared = Shared {
    heap: UnsafeCell::new(Heap::new()),
    lock: AtomicBool::new(false),
    on: AtomicBool::new(false),
    begin: AtomicUsize::new(0),
};

/// One test, as there is one memory.
#[test]
fn every_sample_has_room() {
    OTHER.with(|o| o.set(true));
    let room = std::env::var("ROOM").map_or(WIDE, |r| r.parse().unwrap());
    let block = Box::leak(vec![0_u64; MOST / 8].into_boxed_slice()).as_mut_ptr().cast::<u8>();
    // SAFETY: the block is for nothing else.
    MEMORY.with(|h| unsafe { h.start(block, room) });
    MEMORY.begin.store(block as usize, Ordering::SeqCst);
    MEMORY.on.store(true, Ordering::SeqCst);
    let apps = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    let names = ["tip", "weather", "mines", "habits", "track", "tables"];
    let read = |n: &str| std::fs::read_to_string(apps.join(n).join("main.rn")).unwrap();
    let free = || MEMORY.with(|h| h.free());
    let setup = Setup { set: Set::Hand, keep: true, room: free, ..Setup::default() };
    run(setup, Hand::trusting(), |s| {
        let mut before = None;
        let mut go = |source: &str| {
            s.hand.state.clear();
            s.hand.problems.clear();
            s.start(source).unwrap();
            assert!(s.until(|s| s.is_over() || s.session.page().is_some()));
            let (peak, now) = (s.hand.compiled.map_or(0, |c| c.peak / 1024), s.now());
            s.session.close(now);
            assert!(s.until(|s| s.is_over()));
            // What is free in a page of small pieces counts as taken, so this is not exact.
            let left = free();
            assert!(left + 24 * 1024 > *before.get_or_insert(left), "something was left behind: {left} of {before:?}");
            (std::mem::take(&mut s.hand.problems), peak)
        };
        // Twice, as the first ones could leave holes for those behind.
        for n in names.iter().chain(&names) {
            let (problems, peak) = go(&read(n));
            println!("{n}: {peak} KB at most, {} KB free in between", free() / 1024);
            assert_eq!(problems, [], "{n}");
        }
        // What is too large is told so, and leaves no trace.
        let app = read("track");
        let helpers = &app[app.find("// ---- The statistics").unwrap()..];
        let mut large = app.clone();
        for i in 0.. {
            let more = helpers.replace("fn ", &format!("fn a{i}_"));
            // One message has to hold it.
            if large.len() + more.len() > 60_000 {
                break;
            }
            large += &more;
        }
        let (problems, _) = go(&large);
        assert!(problems.len() == 1 && problems[0].trouble == Trouble::Memory, "{problems:?}");
        assert!(problems[0].text.contains("too large"), "{problems:?}");
        assert_eq!(go(&read("tip")).0, []);
    });
}

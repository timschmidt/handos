//! Rune as a second flash image.
//!
//! It is compiled and linked alone, lies in a partition of its own, and
//! begins with the header that HandOS looks at (`docs/RUNE-ABI.md`). HandOS
//! maps it and calls [`entry`] on a thread of core 0. Everything here works on
//! that one thread, with memory from the window that HandOS gives to Rune.
//!
//! After an accident HandOS ends the thread and calls [`entry`] again, which
//! begins with all memory as new.
#![no_std]
#![no_main]
#![feature(asm_experimental_arch)]

mod atomic;

use core::{
    alloc::{GlobalAlloc, Layout},
    cell::{Cell, UnsafeCell},
    fmt::Write,
    panic::PanicInfo,
    ptr::{self, NonNull},
};
use hand_rune_abi::{
    VERSION,
    image::{Header, MAGIC, Start},
};
use rlsf::Tlsf;

#[used]
#[unsafe(link_section = ".header")]
static HEADER: Header = Header { magic: MAGIC, version: VERSION, stack: 64 * 1024, heap: 2 * 1024 * 1024, entry };

/// The reference that HandOS shows. It lies here because it belongs to this
/// Rune, and because the firmware has little room. `../link.x` writes down
/// where it is.
#[used]
#[unsafe(link_section = ".reference")]
static REFERENCE: [u8; include_bytes!("../../crates/hand-reference/data/reference.bin").len()] =
    *include_bytes!("../../crates/hand-reference/data/reference.bin");

/// The program of the motion sensor. Rune has no use for it: it lies here for
/// the same reasons, and comes with an update the same way.
#[used]
#[unsafe(link_section = ".sensor")]
static SENSOR: [u8; include_bytes!("../../crates/hand-board/firmware/BHI260AP.fw").len()] =
    *include_bytes!("../../crates/hand-board/firmware/BHI260AP.fw");

/// All of Rune's memory. Rune may ask for thousands of small pieces for one
/// line of a program, so taking and giving back must be quick.
struct Heap(UnsafeCell<Tlsf<'static, u32, u32, 20, 32>>);
// SAFETY: one thread runs this image.
unsafe impl Sync for Heap {}

#[global_allocator]
static HEAP: Heap = Heap(UnsafeCell::new(Tlsf::new()));

// SAFETY: rlsf keeps the rules, and nobody enters it twice at once.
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

/// For the panic handler.
struct Started(Cell<Option<&'static Start>>);
// SAFETY: one thread runs this image.
unsafe impl Sync for Started {}
static STARTED: Started = Started(Cell::new(None));

unsafe extern "C" {
    static mut _data: u32;
    static _data_end: u32;
    static _data_from: u32;
    static mut _bss: u32;
    static _ram_end: u32;
}

#[unsafe(no_mangle)]
extern "C" fn entry(start: &'static Start) -> ! {
    // SAFETY: the symbols come from link.x. No `static` is in use yet.
    unsafe {
        let words = |from: *const u32, to: *const u32| (to as usize - from as usize) / 4;
        ptr::copy_nonoverlapping(&raw const _data_from, &raw mut _data, words(&raw const _data, &raw const _data_end));
        ptr::write_bytes(&raw mut _bss, 0, words(&raw const _bss, &raw const _ram_end));
    }
    STARTED.0.set(Some(start));
    // SAFETY: HandOS gives the block to this image alone.
    unsafe {
        let block = ptr::slice_from_raw_parts_mut(start.heap, start.heap_bytes as usize);
        if let Some(block) = NonNull::new(block) {
            (*HEAP.0.get()).insert_free_block_ptr(block);
        }
        // SAFETY: the contract of RUNE-ABI.md, and this is the only thread.
        // Keeping the language takes 1.3 MB and saves 0.7 s at each start.
        hand_rune::device::serve(start, hand_rune::Setup { keep: true, ..Default::default() });
    }
    rest(start)
}

/// Nothing more to do until HandOS ends the thread.
fn rest(start: &Start) -> ! {
    loop {
        (start.wait)(u32::MAX);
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

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    let mut text = Text { bytes: [0; 300], len: 0 };
    _ = write!(text, "{info}");
    // A second panic in here must not come back to `last_words`.
    let Some(start) = STARTED.0.take() else {
        loop {
            // SAFETY: waits for an interrupt; HandOS ends the thread.
            unsafe { core::arch::asm!("waiti 0") }
        }
    };
    hand_rune::last_words(core::str::from_utf8(&text.bytes[..text.len]).unwrap_or(""));
    rest(start)
}

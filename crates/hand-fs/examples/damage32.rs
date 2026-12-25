//! `tests/repaired.rs` with a `usize` of 32 bits, as on the device. WebAssembly has that and node runs it:
//!
//! ```sh
//! cargo build -p hand-fs --features std --target wasm32-unknown-unknown
//! rustc --edition 2024 --target wasm32-unknown-unknown --crate-type cdylib -Copt-level=1 -Coverflow-checks=on \
//!     --extern hand_fs=target/wasm32-unknown-unknown/debug/libhand_fs.rlib -o target/damage32.wasm \
//!     crates/hand-fs/examples/damage32.rs
//! node crates/hand-fs/examples/damage32.mjs target/damage32.wasm 3000
//! ```
//!
//! Not `cargo build --example`: that also builds what the tests need, and `getrandom` refuses this target.

#[path = "../tests/common/damage.rs"]
mod damage;

use std::sync::Mutex;

use damage::{Base, Tally};

/// What the last panic said; it ends the instance, and node reads this after that.
static TEXT: Mutex<String> = Mutex::new(String::new());

#[unsafe(no_mangle)]
pub extern "C" fn setup() -> *mut Vec<Base> {
    std::panic::set_hook(Box::new(|i| *TEXT.lock().unwrap() = i.to_string()));
    assert_eq!(usize::BITS, 32, "this is for a 32-bit target");
    let bases = damage::bases();
    let (before, after) = damage::remove_with_size(&bases, 1 << 41);
    assert_eq!(before, after, "clusters of other files were freed");
    Box::into_raw(Box::new(bases))
}

/// Number of mounts.
///
/// # Safety
/// `bases` comes from [`setup`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn case(bases: *const Vec<Base>, seed: u32) -> u32 {
    let mut tally = Tally::default();
    // SAFETY: as the caller promises.
    damage::case(unsafe { &*bases }, seed.into(), &mut tally);
    tally.mounted
}

/// # Safety
/// `bases` comes from [`setup`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn entries(bases: *const Vec<Base>, first: u32, bits: u32) -> u32 {
    let mut tally = Tally::default();
    // SAFETY: as the caller promises.
    damage::every_entry(unsafe { &*bases }, first, u64::MAX >> (64 - bits), &mut tally);
    tally.mounted
}

#[unsafe(no_mangle)]
pub extern "C" fn text() -> *const u8 {
    TEXT.lock().unwrap().as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn text_len() -> usize {
    TEXT.lock().unwrap().len()
}

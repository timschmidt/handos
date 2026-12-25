//! What the compiler calls instead of atomic instructions, see
//! .cargo/config.toml.
//!
//! One thread runs this image and no interrupt handler enters it, so plain
//! loads and stores are enough for its own memory. The only memory shared
//! with the rest of HandOS is the link, whose words are just loaded and
//! stored: for these the order counts, which `memw` keeps.
#![allow(clippy::missing_safety_doc)]
use core::arch::asm;

#[inline(always)]
fn order() {
    // SAFETY: waits until all loads and stores before it are done.
    unsafe { asm!("memw", options(nostack, preserves_flags)) }
}

macro_rules! atomics {
    ($t:ty, $load:ident, $store:ident, $swap:ident, $compare:ident, $($name:ident = $f:expr),*) => {
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $load(p: *const $t, _: i32) -> $t {
            let x = unsafe { p.read_volatile() };
            order();
            x
        }

        #[unsafe(no_mangle)]
        unsafe extern "C" fn $store(p: *mut $t, x: $t, _: i32) {
            order();
            unsafe { p.write_volatile(x) };
            order();
        }

        #[unsafe(no_mangle)]
        unsafe extern "C" fn $swap(p: *mut $t, x: $t, _: i32) -> $t {
            unsafe { p.replace(x) }
        }

        #[unsafe(no_mangle)]
        unsafe extern "C" fn $compare(p: *mut $t, expected: *mut $t, new: $t, _: i32, _: i32) -> bool {
            let old = unsafe { p.read() };
            if old == unsafe { expected.read() } {
                unsafe { p.write(new) };
                return true;
            }
            unsafe { expected.write(old) };
            false
        }

        $(
            #[unsafe(no_mangle)]
            unsafe extern "C" fn $name(p: *mut $t, x: $t, _: i32) -> $t {
                let f: fn($t, $t) -> $t = $f;
                unsafe { p.replace(f(p.read(), x)) }
            }
        )*
    };
}

atomics!(
    u32,
    __atomic_load_4,
    __atomic_store_4,
    __atomic_exchange_4,
    __atomic_compare_exchange_4,
    __atomic_fetch_add_4 = |a, b| a.wrapping_add(b),
    __atomic_fetch_sub_4 = |a, b| a.wrapping_sub(b),
    __atomic_fetch_and_4 = |a, b| a & b,
    __atomic_fetch_or_4 = |a, b| a | b,
    __atomic_fetch_xor_4 = |a, b| a ^ b
);
atomics!(
    u8,
    __atomic_load_1,
    __atomic_store_1,
    __atomic_exchange_1,
    __atomic_compare_exchange_1,
    __atomic_fetch_and_1 = |a, b| a & b,
    __atomic_fetch_or_1 = |a, b| a | b,
    __atomic_fetch_xor_1 = |a, b| a ^ b
);

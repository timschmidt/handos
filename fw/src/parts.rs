//! Which of the larger parts this start brings up.
//!
//! Normally all. A build with the feature `steps` starts with none of them
//! while it is on trial: then there are the charger's guard, keys, display and
//! the USB port. `start dice services` on the port restarts with those two,
//! for that one start. Whatever stops the device then, the next start is a
//! small one again, and `boot` tells how far the last one came.
use core::sync::atomic::{AtomicU32, Ordering};

/// Random numbers from the ADC's noise.
pub const DICE: u32 = 1;
/// The services and the screens, built on the very large stack.
pub const SERVICES: u32 = 2;
/// The stores in the flash. Without this they are empty and in memory.
pub const STORES: u32 = 4;
/// Rune in its window.
pub const RUNE: u32 = 8;
/// The thread of the network, which also keeps the card's file system. The
/// radio does nothing before somebody asks. Its stack also serves the sync.
pub const NET: u32 = 16;
/// The sync with a computer over the USB port. Without `stores` it has the
/// empty ones in memory, and the owner's stay out of it.
pub const SYNC: u32 = 32;
pub const ALL: u32 = 63;

/// And what each cannot do without. Keys made from poor numbers must never
/// reach the flash.
const NAMES: [(&str, u32); 7] = [
    ("dice", DICE),
    ("services", SERVICES),
    ("stores", STORES | DICE | SERVICES),
    ("rune", RUNE | SERVICES),
    ("net", NET | SERVICES),
    ("sync", SYNC | NET | DICE | SERVICES),
    ("all", ALL),
];

static ON: AtomicU32 = AtomicU32::new(0);

/// A mark and the parts for the next start.
#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut NEXT: [u32; 2] = [0; 2];
const ASKED: u32 = 0x7061_7274;

pub fn has(part: u32) -> bool {
    ON.load(Ordering::Relaxed) & part != 0
}

pub fn on() -> u32 {
    ON.load(Ordering::Relaxed)
}

pub fn is_all() -> bool {
    on() == ALL
}

/// Once, before core 1 runs.
pub fn choose(on_trial: bool) {
    // SAFETY: there is only this thread yet.
    let [mark, asked] = unsafe { (&raw mut NEXT).replace([0; 2]) };
    let on = match mark {
        ASKED if cfg!(not(feature = "release")) => asked & ALL,
        _ if cfg!(feature = "steps") && on_trial => 0,
        _ => ALL,
    };
    ON.store(on, Ordering::Relaxed);
    println!("hand_boot parts={on:#08b}");
}

/// For the next start only. No word: none of them. False for a word that is
/// no part.
pub fn ask<'a>(words: impl Iterator<Item = &'a str>) -> bool {
    let mut next = 0;
    for w in words {
        let Some((_, part)) = NAMES.iter().find(|n| n.0 == w) else { return false };
        next |= part;
    }
    // SAFETY: only the console asks, and `choose` is over.
    unsafe { (&raw mut NEXT).write([ASKED, next]) };
    true
}

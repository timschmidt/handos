//! The console's `panic`: ends the firmware on purpose, to see whether the way
//! there is told right. Not in a release.
use crate::hardware;
use core::hint::black_box;
use esp_hal::{
    interrupt::{Priority, software::SoftwareInterrupt},
    peripherals::FROM_CPU_INTR2,
};

pub async fn command(what: Option<&str>) {
    match what {
        Some("here") => here(),
        Some("core1") => hardware::ASK.send(hardware::Ask::Panic).await,
        Some("interrupt") => interrupt(),
        Some("fault") => fault(),
        Some("deep") => _ = black_box(deep(black_box(3))),
        _ => println!("hand_error panic here | core1 | interrupt | fault | deep"),
    }
}

#[inline(never)]
pub fn here() {
    if black_box(true) {
        panic!("wanted");
    }
}

/// The first two are the same function in the firmware's code, and the third
/// calls the fourth as the last thing it does.
#[inline(never)]
fn deep(n: u32) -> u32 {
    inlined(n) + 1
}

#[inline(always)]
fn inlined(n: u32) -> u32 {
    if n == 0 { last_call(n) } else { deep(black_box(n - 1)) ^ 1 }
}

#[inline(never)]
fn last_call(n: u32) -> u32 {
    index(black_box(&[1, 2, 3]), n + 3)
}

/// The panic is in the core library here.
#[inline(never)]
fn index(all: &[u32], at: u32) -> u32 {
    all[at as usize]
}

/// Reads where there is no memory: the processor stops it, not the program.
#[inline(never)]
fn fault() {
    // SAFETY: none. This is what it is for, and nothing goes on after it.
    black_box(unsafe { black_box(16 as *const u32).read_volatile() });
}

#[inline(never)]
fn interrupt() {
    // SAFETY: nobody else uses this one.
    let mut line = SoftwareInterrupt::new(unsafe { FROM_CPU_INTR2::steal() });
    line.set_interrupt_handler(interrupted);
    line.raise();
}

#[esp_hal::handler(priority = Priority::Priority1)]
fn interrupted() {
    here();
}

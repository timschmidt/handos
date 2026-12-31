//! In place of `nap.rs`, for a build without the trial: nobody writes down
//! anything, and nobody plays that USB is unplugged.
#![allow(clippy::missing_const_for_fn, dead_code, reason = "the same names as in `nap.rs`")]
use hand_system::doze::Reasons;

pub enum Fault {
    I2c,
    Card,
    Lora,
    Packet,
}

pub fn runs() -> bool {
    false
}
pub fn plays_unplugged() -> bool {
    false
}
pub fn keeps_awake() -> bool {
    false
}
pub fn is_overdue() -> bool {
    false
}
pub fn note(_: Fault) {}
pub fn shown(_: i64, _: i64) {}
pub fn turn(_: usize) {}
pub fn mended(_: i64) {}
pub fn rang(_: embassy_time::Instant) {}
pub fn charger_changed() {}
pub fn bus(_: bool) {}
pub fn panel_was_busy() {}
pub fn sleeps() {}
pub fn wakes(_: u32, _: u64) {}
pub fn reasons(_: Reasons) {}
#[cfg(feature = "doze")]
pub fn compared(_: crate::doze::Heard, _: hand_system::doze::Tick) {}
pub fn allowed() {}

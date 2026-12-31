//! Locks that keep the chip awake, with the name of who holds them: `esp-hal`
//! only counts. A device that should sleep and does not can say why then.
use core::sync::atomic::{AtomicU32, Ordering};
use esp_hal::rtc_cntl::WakeLock;

/// In the order of `hand_trial::nap::HOLDERS`. Each holds one at a time.
#[derive(Clone, Copy)]
pub enum Who {
    Panel,
    Light,
    Spi,
    Gps,
}

static HOLDERS: AtomicU32 = AtomicU32::new(0);

pub fn acquire(who: Who) {
    WakeLock::acquire();
    HOLDERS.fetch_or(1 << who as u32, Ordering::Relaxed);
}

pub fn release(who: Who) {
    HOLDERS.fetch_and(!(1 << who as u32), Ordering::Relaxed);
    WakeLock::release();
}

/// Held until it is dropped.
pub struct Awake(Who);

impl Awake {
    pub fn new(who: Who) -> Self {
        acquire(who);
        Self(who)
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        release(self.0);
    }
}

/// One bit for each who holds one now. `None`: nobody does.
#[cfg(feature = "doze-trial")]
pub fn holders() -> Option<u32> {
    /// A driver of `esp-hal`.
    const OTHER: u32 = 1 << 4;
    let known = HOLDERS.load(Ordering::Relaxed);
    WakeLock::is_active().then_some(if known == 0 { OTHER } else { known })
}

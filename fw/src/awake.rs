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

/// On battery, and nobody has touched the device for some seconds. What only
/// saves somebody a moment, or looks after things that can wait, rests then.
/// Without `doze` the processor never sleeps, and it would save next to nothing.
pub fn is_alone() -> bool {
    #[cfg(feature = "doze")]
    return !crate::live::on_usb()
        && crate::ui::last_input().is_none_or(|t| t.elapsed().as_millis() >= hand_system::doze::Rules::DEVICE.quiet);
    #[cfg(not(feature = "doze"))]
    false
}

/// One bit for each who holds one now. `None`: nobody does.
#[cfg(feature = "doze-trial")]
pub fn holders() -> Option<u32> {
    /// A driver of `esp-hal`.
    const OTHER: u32 = 1 << 4;
    let known = HOLDERS.load(Ordering::Relaxed);
    WakeLock::is_active().then_some(if known == 0 { OTHER } else { known })
}

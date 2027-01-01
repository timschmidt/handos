//! Locks that keep the chip awake, with the name of who holds them: `esp-hal`
//! only counts. A device that should sleep and does not can say why then.
use core::sync::atomic::{AtomicU32, Ordering};
use embassy_time::{Instant, Timer};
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

#[cfg(feature = "doze")]
pub fn holds(who: Who) -> bool {
    HOLDERS.load(Ordering::Relaxed) & 1 << who as u32 != 0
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

/// Who comes round by themselves while the device lies there, in the order of
/// `hand_trial::nap::TURNS`.
#[derive(Clone, Copy)]
#[cfg_attr(not(feature = "doze-trial"), expect(dead_code, reason = "some are for the trial only"))]
pub enum Turn {
    Panel,
    Interface,
    Beat,
    Guard,
    Gauge,
    Motion,
    Music,
    Rules,
    Alarms,
    Looks,
}

/// A trial of sleeping counts them: each ends a sleep.
pub fn turn(who: Turn) {
    crate::nap::turn(who as usize);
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

/// Until the next multiple of so many milliseconds since the start. Whoever only
/// looks after something waits like this, so that all of them come round in the
/// same wake and not in one each.
pub fn round(every_ms: u64) -> Timer {
    Timer::at(Instant::from_millis(hand_system::doze::next_round(Instant::now().as_millis(), every_ms)))
}

/// One bit for each who holds one now. `None`: nobody does.
#[cfg(feature = "doze-trial")]
pub fn holders() -> Option<u32> {
    /// A driver of `esp-hal`.
    const OTHER: u32 = 1 << 4;
    let known = HOLDERS.load(Ordering::Relaxed);
    WakeLock::is_active().then_some(if known == 0 { OTHER } else { known })
}

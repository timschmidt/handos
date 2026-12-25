//! The hardware watchdog: restarts the device if it stands still.
//!
//! It runs from the beginning. The task that guards the charger feeds it, so a
//! device whose guard has stopped, or never came to work, restarts and sets
//! the limits again. That task runs on core 1; it feeds only while core 0
//! beats too.
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use embassy_time::{Instant, Timer};
use esp_hal::{
    peripherals::{LPWR, RTC_TIMER},
    rtc_cntl::{Rtc, Rwdt, RwdtStage},
    time::Duration,
};
use esp_println::println;

/// The charger is checked every few seconds.
const HUNGRY: Duration = Duration::from_secs(15);
/// Reading an image or a store takes a second at most.
const CORE_0_SECS: u32 = 20;

static RUNS: AtomicBool = AtomicBool::new(false);
/// Never again before the next start.
static GONE: AtomicBool = AtomicBool::new(false);
static BEAT: AtomicU32 = AtomicU32::new(0);

fn dog() -> Rwdt {
    // SAFETY: nobody else in this firmware uses the watchdog; each access is
    // one write to it between lifting and setting its protection.
    Rtc::new(unsafe { RTC_TIMER::steal() }).rwdt
}

fn secs() -> u32 {
    Instant::now().as_secs() as u32
}

fn within(time: Duration) {
    let mut dog = dog();
    dog.set_timeout(RwdtStage::Stage0, time);
    dog.enable();
    dog.feed();
}

/// As early as the clocks are known.
pub fn start() {
    // The hardware counts in ticks of this length, in 1/2^19 us. Without
    // it the time would be nonsense.
    let tick = LPWR::regs().store1().read().bits();
    println!("hand_dog tick={tick}");
    critical_section::with(|_| {
        if tick != 0 && !GONE.load(Ordering::Relaxed) {
            within(HUNGRY);
            RUNS.store(true, Ordering::Relaxed);
        }
    });
}

/// Called by the guard of the charger whenever it has looked.
pub fn feed() {
    if !RUNS.load(Ordering::Relaxed) {
        return start();
    }
    critical_section::with(|_| {
        let beats = secs().saturating_sub(BEAT.load(Ordering::Relaxed)) < CORE_0_SECS;
        if beats && RUNS.load(Ordering::Relaxed) {
            dog().feed();
        }
    });
}

/// Stops it until the next [`feed`], or for good.
pub fn let_go(for_good: bool) {
    critical_section::with(|_| {
        RUNS.store(false, Ordering::Relaxed);
        GONE.store(for_good, Ordering::Relaxed);
        dog().disable();
    });
}

/// The device is about to restart: so it does even if that fails.
pub fn hurry() {
    if RUNS.load(Ordering::Relaxed) {
        within(Duration::from_secs(3));
    }
}

/// Core 0 works.
pub fn mark() {
    BEAT.store(secs(), Ordering::Relaxed);
}

#[embassy_executor::task]
pub async fn beat() {
    loop {
        mark();
        crate::last::lives(secs());
        Timer::after_secs(2).await;
    }
}

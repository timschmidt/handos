//! The hardware watchdog: restarts the device if it stands still.
//!
//! The task that guards the charger feeds it, so a device whose guard has
//! stopped restarts and sets the limits again. That task runs on core 1; it
//! feeds only while core 0 beats too.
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

/// Called by the guard of the charger, for the first time when the limits are
/// set. Not earlier: whatever goes wrong with the watchdog, the battery is safe.
pub fn feed() {
    if !RUNS.load(Ordering::Relaxed) {
        // The hardware counts in ticks of this length, in 1/2^19 us. Without
        // it the time would be nonsense.
        let tick = LPWR::regs().store1().read().bits();
        println!("hand_dog tick={tick}");
        if tick != 0 {
            within(HUNGRY);
            RUNS.store(true, Ordering::Relaxed);
        }
    } else if secs().saturating_sub(BEAT.load(Ordering::Relaxed)) < CORE_0_SECS {
        dog().feed();
    }
}

/// The device is about to restart: so it does even if that fails.
pub fn hurry() {
    if RUNS.load(Ordering::Relaxed) {
        within(Duration::from_secs(3));
    }
}

#[embassy_executor::task]
pub async fn beat() {
    loop {
        BEAT.store(secs(), Ordering::Relaxed);
        Timer::after_secs(2).await;
    }
}

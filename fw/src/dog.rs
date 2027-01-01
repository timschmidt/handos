//! The hardware watchdog: restarts the device if it stands still.
//!
//! It runs from the beginning. The task that guards the charger feeds it, so a
//! device whose guard has stopped, or never came to work, restarts and sets
//! the limits again. That task runs on core 1; it feeds only while core 0
//! beats too, and while the interface does not work on one thing for ever.
//!
//! It is the watchdog of the low-power part: its clock, the slow oscillator,
//! runs in light sleep too. After a reset, and after `Rwdt::enable` of
//! `esp-hal`, it stands still in sleep all the same (Technical Reference Manual
//! 1.8, `RTC_CNTL_WDT_PAUSE_IN_SLP`), so a sleep without an end would never be
//! noticed. [`within`] takes that back. The guard wakes the device often enough
//! to feed it.
use crate::awake::{Turn, turn};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use embassy_time::{Instant, Timer};
use esp_hal::{
    peripherals::{LPWR, RTC_TIMER},
    rtc_cntl::{Rtc, Rwdt, RwdtStage},
    time::Duration,
};

/// The charger is checked every few seconds.
const HUNGRY: Duration = Duration::from_secs(15);
/// Reading an image or a store takes a second at most.
const CORE_0_SECS: u32 = 20;

/// The interface may work so long on one round. Its longest honest work is
/// waiting for the panel while that cleans itself, some 5 s, and changing the
/// code with a new recovery phrase, which compares three times, 1 s each.
/// Storing before a restart takes 2 s. Together with [`HUNGRY`] a picture
/// without an end stops the device for some 35 s.
const INTERFACE_SECS: u32 = 20;

static RUNS: AtomicBool = AtomicBool::new(false);
/// Never again before the next start.
static GONE: AtomicBool = AtomicBool::new(false);
static BEAT: AtomicU32 = AtomicU32::new(0);
/// Since when the interface works on something, in seconds since the start
/// and one more; 0: it waits for the next event.
static BUSY: AtomicU32 = AtomicU32::new(0);
/// The dog went hungry, and the reason was written down.
static SAID: AtomicBool = AtomicBool::new(false);

fn dog() -> Rwdt {
    // SAFETY: nobody else in this firmware uses the watchdog; each access is
    // one write to it between lifting and setting its protection.
    Rtc::new(unsafe { RTC_TIMER::steal() }).rwdt
}

fn secs() -> u32 {
    Instant::now().as_secs() as u32
}

/// From now on a sleep does not stop it. `esp-hal` has no function for this.
fn count_in_sleep() {
    /// Lifts the protection of these registers.
    const KEY: u32 = 0x50D8_3AA1;
    let r = LPWR::regs();
    // SAFETY: the key and 0 are what the manual wants here.
    unsafe {
        r.wdtwprotect().write(|w| w.bits(KEY));
        r.wdtconfig0().modify(|_, w| w.wdt_pause_in_slp().clear_bit());
        r.wdtwprotect().write(|w| w.bits(0));
    }
}

fn within(time: Duration) {
    let mut dog = dog();
    dog.set_timeout(RwdtStage::Stage0, time);
    dog.enable();
    count_in_sleep();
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
    turn(Turn::Guard);
    if !RUNS.load(Ordering::Relaxed) {
        return start();
    }
    if crate::nap::is_overdue() {
        return crate::last::keep_reason("a trial of sleeping had no end");
    }
    #[cfg(feature = "card-reader")]
    if crate::reader::is_overdue() {
        return crate::last::keep_reason("the card reader had no end");
    }
    let beats = secs().saturating_sub(BEAT.load(Ordering::Relaxed)) < CORE_0_SECS;
    let busy = BUSY.load(Ordering::Relaxed);
    let draws = busy == 0 || (secs() + 1).saturating_sub(busy) < INTERFACE_SECS;
    if !beats || !draws {
        SAID.store(true, Ordering::Relaxed);
        crate::last::keep_reason(if draws { "core 0 stood still" } else { "the interface stood still" });
        return;
    }
    if SAID.swap(false, Ordering::Relaxed) {
        crate::last::forget_reason();
    }
    critical_section::with(|_| {
        if RUNS.load(Ordering::Relaxed) {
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

/// The interface begins to work on something, or waits again.
pub fn interface(works: bool) {
    BUSY.store(if works { secs() + 1 } else { 0 }, Ordering::Relaxed);
}

/// A task beside the interface, on the same thread, works on something: the dog
/// watches it as well. Afterwards all is as before, as the interface may be in
/// the middle of its own work, or of waiting for the panel.
pub fn beside_interface<T>(f: impl FnOnce() -> T) -> T {
    let before = BUSY.swap(secs() + 1, Ordering::Relaxed);
    let done = f();
    BUSY.store(before, Ordering::Relaxed);
    done
}

/// Erasing goes on. A whole store takes longer than [`INTERFACE_SECS`], and
/// each sector is honest work.
pub fn interface_goes_on() {
    if BUSY.load(Ordering::Relaxed) != 0 {
        interface(true);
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
        turn(Turn::Beat);
        crate::last::lives(secs());
        // Each beat ends a sleep, so the slow ones come with the guard of the
        // charger. Three of them fit into the time that it waits for one.
        if crate::awake::is_alone() {
            crate::awake::round(5_000).await;
        } else {
            Timer::after_secs(2).await;
        }
    }
}

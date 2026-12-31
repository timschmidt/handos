//! Doze: the processor sleeps between two events while nobody does anything.
//!
//! `esp-rtos` puts the chip into light sleep whenever no task has anything to
//! do and nobody holds a [`WakeLock`]. Drivers hold one while they need the
//! clocks: for a transfer, for the receiver's line, for USB. The panel's task
//! holds one during each refresh: a sleep in the middle of it would drive the
//! pixels longer than they may be. We hold one too, until all
//! of [`may`] is true. The picture stays, memory stays, and a key, a
//! finger, the side key or the next timer wakes it.
//!
//! Only without USB. In light sleep the chip does not answer the computer, so
//! it is taken off the bus before the first sleep, and comes back when the
//! charger sees USB again: a computer never meets a device that is silent.
//!
//! Compiled only. The bench unit cannot leave USB, so nobody has seen it sleep.
use crate::{cable, card, charge, live, mic, net, sound, ui, update};
use core::cell::RefCell;
use embassy_futures::select::select;
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs},
    signal::Signal,
};
use embassy_time::{Duration, Instant, Timer};
use esp_hal::{
    peripherals::{LPWR, TIMG0},
    rtc_cntl::WakeLock,
};

/// After the last key or finger.
const QUIET: Duration = Duration::from_secs(3);
/// After a start nothing sleeps for so long: the trial of a new firmware ends
/// meanwhile, and the charger has been asked about USB several times.
const YOUNG: Duration = Duration::from_secs(90);
/// While it sleeps, time is counted by an oscillator that changes with the
/// temperature. So often it is compared with the crystal.
const COMPARE: Duration = Duration::from_secs(60);
/// While something else keeps it awake.
const LOOK: Duration = Duration::from_secs(1);

/// A release keeps its port closed anyway.
const HAS_PORT: bool = cfg!(not(feature = "release"));

static LOCK: Mutex<Cs, RefCell<Option<WakeLock>>> = Mutex::new(RefCell::new(None));

/// Something has happened: stay awake for a while.
pub static STIR: Signal<Cs, ()> = Signal::new();

/// Before the scheduler starts.
pub fn start() {
    hold(true);
}

fn hold(on: bool) {
    LOCK.lock(|l| {
        let mut l = l.borrow_mut();
        match (on, l.is_some()) {
            (true, false) => *l = Some(WakeLock::new()),
            (false, true) => *l = None,
            _ => {}
        }
    });
}

/// Until when it has to stay awake at least.
fn awake_until() -> Instant {
    ui::last_input().map_or(Instant::MIN, |t| t + QUIET).max(Instant::MIN + YOUNG)
}

/// Whether nothing speaks against sleeping.
fn may() -> bool {
    // The radio could sleep too. That is a step of its own.
    !live::on_usb()
        && charge::state().is_ok()
        && !net::has_radio()
        && !sound::is_playing()
        && !mic::is_recording()
        && !update::is_at_work()
        && !card::is_formatting()
        && !ui::is_playing()
}

/// How many cycles are compared: 8 ms, good to some 5 millionths.
const CYCLES: u32 = 1024;

/// Measures the slow oscillator, as `esp-hal` does it at the start only, and
/// tells `esp-hal` the length of a tick. False if the hardware gives up.
/// (Technical Reference Manual, timer group, `RTCCALICFG`.)
async fn compare() -> bool {
    let r = TIMG0::regs();
    // SAFETY: 0 stands for the slow oscillator, and all counts are allowed.
    r.rtccalicfg().modify(|_, w| unsafe {
        w.rtc_cali_start_cycling().clear_bit().rtc_cali_clk_sel().bits(0).rtc_cali_max().bits(CYCLES as u16)
    });
    r.rtccalicfg().modify(|_, w| w.rtc_cali_start().clear_bit());
    r.rtccalicfg().modify(|_, w| w.rtc_cali_start().set_bit());
    for _ in 0..10 {
        Timer::after_millis(2).await;
        if r.rtccalicfg().read().rtc_cali_rdy().bit_is_set() {
            let crystal = u64::from(r.rtccalicfg1().read().rtc_cali_value().bits());
            r.rtccalicfg().modify(|_, w| w.rtc_cali_start().clear_bit());
            // Microseconds for a tick, with 19 bits behind the point. The
            // crystal has 40 MHz.
            let period = (crystal << 19) / (40 * u64::from(CYCLES));
            let before = u64::from(LPWR::regs().store1().read().bits());
            // Some 136 kHz. What is far from the last value is a mistake.
            if period == 0 || period.abs_diff(before) > before / 10 {
                return false;
            }
            // SAFETY: a plain word, that `esp-hal` keeps for this.
            LPWR::regs().store1().write(|w| unsafe { w.bits(period as u32) });
            return true;
        }
    }
    r.rtccalicfg().modify(|_, w| w.rtc_cali_start().clear_bit());
    false
}

#[embassy_executor::task]
pub async fn watch() {
    let mut on_bus = HAS_PORT;
    loop {
        hold(true);
        // Before anything is said to a computer that waits.
        if HAS_PORT && live::on_usb() && !on_bus {
            cable::open();
            on_bus = true;
        }
        let until = awake_until();
        if Instant::now() < until {
            select(STIR.wait(), Timer::at(until)).await;
            continue;
        }
        if !may() || !compare().await {
            select(STIR.wait(), Timer::after(LOOK)).await;
            continue;
        }
        if on_bus {
            cable::close();
            on_bus = false;
        }
        STIR.reset();
        if Instant::now() < awake_until() || !may() {
            continue;
        }
        hold(false);
        select(STIR.wait(), Timer::after(COMPARE)).await;
    }
}

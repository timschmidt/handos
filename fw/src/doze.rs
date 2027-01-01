//! Doze: the processor sleeps between two events while nobody does anything.
//!
//! `esp-rtos` puts the chip into light sleep whenever no task has anything to
//! do and nobody holds a [`WakeLock`]. Drivers hold one while they need the
//! clocks: for a transfer, for the receiver's line, for USB. The panel's task
//! holds one during each refresh: a sleep in the middle of it would drive the
//! pixels longer than they may. We hold one too, until [`Rules`] allows a
//! sleep. The picture stays, memory stays, and a key, a finger, the side key,
//! the motion sensor, a packet of the mesh or the next timer wakes it.
//!
//! The charger's guard goes on: it looks every 5 s, as always, and its timer
//! wakes the chip for that. It also feeds the watchdog, which counts on in
//! sleep ([`crate::dog`]): a sleep that never ends ends in a restart.
//!
//! Only without USB. In light sleep the chip does not answer the computer, so
//! it is taken off the bus before the first sleep, and comes back when the
//! charger sees USB again: a computer never meets a device that is silent.
//! [`crate::nap`] tries all this on a unit that cannot leave USB.
use crate::awake::{Turn, Who, turn};
use crate::{cable, card, charge, input, live, mic, nap, net, panel, port, sound, ui, update};
use core::{
    cell::{Cell, RefCell},
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};
use embassy_futures::select::select;
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs},
    signal::Signal,
};
use embassy_time::{Instant, Timer};
#[cfg(not(feature = "release"))]
use esp_hal::peripherals::USB_DEVICE;
use esp_hal::{
    peripherals::{GPIO, LPWR, TIMG0},
    rtc_cntl::{WakeLock, WakeupSource, sleep::WrappedSleepConfig},
};
use hand_board::pins;
use hand_system::doze::{Next, Pace, Reasons, Rounds, Rules, Tick, Why, judge, tick};

/// A time, for more than one task and both cores. The processor has no atomic
/// numbers of 64 bits.
pub struct Time(Mutex<Cs, Cell<u64>>);

impl Time {
    pub const fn new(t: u64) -> Self {
        Self(Mutex::new(Cell::new(t)))
    }
    pub fn get(&self) -> u64 {
        self.0.lock(Cell::get)
    }
    /// Returns the last one.
    pub fn set(&self, t: u64) -> u64 {
        self.0.lock(|l| l.replace(t))
    }
}

/// A release keeps its port closed anyway.
const HAS_PORT: bool = cfg!(not(feature = "release"));

static LOCK: Mutex<Cs, RefCell<Option<WakeLock>>> = Mutex::new(RefCell::new(None));

/// Something has happened: look again.
pub static STIR: Signal<Cs, ()> = Signal::new();

/// The device is on the bus. A computer sees it come and go once each time
/// that somebody unplugs it, however often it sleeps.
static ON_BUS: AtomicBool = AtomicBool::new(HAS_PORT);

/// Who has to come round while the device sleeps.
#[derive(Clone, Copy)]
pub enum Round {
    /// [`live::minutes`], on core 0.
    Minute,
    /// The interface, which hears of each minute.
    Interface,
}
/// Each comes once a minute.
const LATE: u64 = 75_000;
static ROUNDS: Mutex<Cs, Cell<Option<Rounds<2>>>> = Mutex::new(Cell::new(None));

/// When the next alarm rings, in milliseconds since the start.
static ALARM: Time = Time::new(u64::MAX);

pub fn came(r: Round) {
    ROUNDS.lock(|all| {
        if let Some(mut now) = all.get() {
            now.came(r as usize, ms());
            all.set(Some(now));
        }
    });
}

/// The interface knows the next alarm.
pub fn plan(alarm: Instant) {
    let to = alarm.as_millis();
    if ALARM.set(to) > to {
        STIR.signal(());
    }
}

/// Before the scheduler starts.
pub fn start() {
    // The unit for USB keeps its state over a restart of the rest. A device
    // that fell while it was off the bus could not be reached otherwise.
    #[cfg(not(feature = "release"))]
    if USB_DEVICE::regs().conf0().read().usb_pad_enable().bit_is_clear() {
        cable::open();
    }
    hold(true);
    // A source of the chip's second processor, which never runs here. It is
    // the only way to be called before and after each sleep.
    WakeupSource::UlpRiscv.enable_with_hooks(Some(before), Some(after));
}

/// Before the deep sleep of a device that is switched off.
pub fn over() {
    WakeupSource::UlpRiscv.disable();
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

/// Leaves the bus.
pub fn leave() {
    if HAS_PORT && ON_BUS.swap(false, Ordering::Relaxed) {
        cable::close();
        nap::bus(false);
    }
}

fn come_back() {
    if HAS_PORT && !ON_BUS.swap(true, Ordering::Relaxed) {
        cable::open();
        nap::bus(true);
    }
}

fn ms() -> u64 {
    Instant::now().as_millis()
}

const GLASS: u32 = 1 << pins::TOUCH_INT;

/// The panel drives its pixels, so says its own line. Without its supply the
/// line says nothing.
fn panel_works() -> bool {
    /// Pin 37, among those from 32 on. Low: busy.
    const BUSY: u32 = 1 << (37 - 32);
    panel::has_supply() && GPIO::regs().in1().read().bits() & BUSY == 0
}

/// Between [`before`] and [`after`], unless something spoke against the sleep.
static ASLEEP: AtomicBool = AtomicBool::new(false);
/// When this sleep began, in microseconds, and how long all were since the last
/// comparison of the slow oscillator.
static BEGAN: Time = Time::new(0);
static SLEPT_US: AtomicU32 = AtomicU32::new(0);

/// The pin of the glass moves to the low-power part for a sleep, and back after
/// it, which looks like an edge. A true one that goes with it is not missed: as
/// long as there is a finger, the glass pulses every few milliseconds.
fn forget_edge() {
    // SAFETY: each bit stands for one pin, and 0 changes nothing.
    GPIO::regs().status_w1tc().write(|w| unsafe { w.bits(GLASS) });
}

/// Before each sleep, with interrupts off and the other core parked.
fn before(config: &mut WrappedSleepConfig<'_>) {
    if config.is_deep_sleep() {
        return;
    }
    // The panel's task holds a lock then, so this never happens. If it does
    // all the same, nothing is harmed: the chip stays awake.
    if panel_works() {
        nap::panel_was_busy();
        return config.reject_sleep();
    }
    forget_edge();
    ASLEEP.store(true, Ordering::Relaxed);
    BEGAN.set(Instant::now().as_micros());
    nap::sleeps();
}

/// After each sleep, also after one that did not come about.
fn after() {
    if !ASLEEP.swap(false, Ordering::Relaxed) {
        return;
    }
    let slept = Instant::now().as_micros().saturating_sub(BEGAN.get());
    SLEPT_US.fetch_add(slept as u32, Ordering::Relaxed);
    let sources = LPWR::regs().slp_wakeup_cause().read().wakeup_cause().bits();
    let low_power = LPWR::regs().ext_wakeup1_status().read().ext_wakeup1_status().bits();
    // With the pins that wake by the ordinary way: their interrupt waits.
    let mut called =
        u64::from(GPIO::regs().status().read().bits() & !GLASS) | u64::from(GPIO::regs().status1().read().bits()) << 32;
    forget_edge();
    /// See table 10.4-3 of the manual.
    const EXT1: u32 = 1 << 1;
    if sources & EXT1 != 0 {
        called |= u64::from(low_power);
        if low_power & GLASS != 0 {
            input::TOUCHED.signal(());
        }
    }
    nap::wakes(sources, called);
}

/// What speaks against sleeping.
fn reasons() -> Reasons {
    let stopped = ROUNDS.lock(|r| r.get().is_some_and(|r| r.missing(ms()).is_some()));
    // Its ring line does not wake the chip yet.
    #[cfg(feature = "cellular")]
    let modem = crate::cell::is_on();
    #[cfg(not(feature = "cellular"))]
    let modem = false;
    Reasons::NONE
        .with(Why::Usb, live::on_usb() || nap::keeps_awake())
        .with(Why::Charger, charge::state().is_err())
        .with(Why::Radio, net::has_radio() || crate::bluetooth::is_running())
        .with(Why::Sound, sound::is_playing())
        .with(Why::Microphone, mic::is_recording())
        .with(Why::Update, update::is_at_work())
        .with(Why::Format, card::is_at_work() || has_drive())
        .with(Why::Game, ui::is_playing())
        .with(Why::Sync, port::is_busy())
        .with(Why::Stopped, stopped)
        .with(Why::Modem, modem)
    // The lights, the receiver and the panel hold locks of their own.
}

/// The same for the owner's eyes, with those that hold locks of their own.
pub fn why() -> Reasons {
    let held = |who| crate::awake::holds(who);
    reasons().with(Why::Light, held(Who::Light)).with(Why::Receiver, held(Who::Gps))
}

/// A computer has the card. It is off the serial port's bus already.
fn has_drive() -> bool {
    #[cfg(feature = "card-reader")]
    return crate::reader::is_on();
    #[cfg(not(feature = "card-reader"))]
    false
}

fn next() -> Next {
    let r = reasons();
    let due = ROUNDS.lock(|r| r.get().map_or(u64::MAX, |r| r.due()));
    let next = Rules::DEVICE.next(ms(), ui::last_input().map(|t| t.as_millis()), r, &[ALARM.get(), due]);
    nap::reasons(r);
    next
}

/// How many cycles are compared: 5 to 15 ms, good to some 5 millionths.
const CYCLES: u32 = 1024;
/// The hardware gives up after so many of the crystal, 25 ms. It keeps the
/// limit of the last measurement, and the one that `esp-hal` leaves behind at
/// the start is 3.7 ms: with that no comparison of ours was ever over in time.
const LIMIT: u32 = 25 * 40_000;

/// What the hardware said.
#[derive(Clone, Copy)]
pub enum Heard {
    /// So many cycles of the crystal.
    Crystal(u32),
    GaveUp,
    Silent,
}

/// The clock went by a tick of unknown length for a while.
pub static ROUGH: AtomicBool = AtomicBool::new(false);

/// Measures the slow oscillator, as `esp-hal` does it at the start only.
/// (Technical Reference Manual, timer group, `RTCCALICFG`.)
async fn measure() -> Heard {
    let r = TIMG0::regs();
    // SAFETY: the field has 25 bits, and the limit fewer.
    r.rtccalicfg2().modify(|_, w| unsafe { w.rtc_cali_timeout_thres().bits(LIMIT) });
    // SAFETY: 0 stands for the slow oscillator, and all counts are allowed.
    r.rtccalicfg().modify(|_, w| unsafe {
        w.rtc_cali_start_cycling().clear_bit().rtc_cali_clk_sel().bits(0).rtc_cali_max().bits(CYCLES as u16)
    });
    let start = || {
        r.rtccalicfg().modify(|_, w| w.rtc_cali_start().clear_bit());
        r.rtccalicfg().modify(|_, w| w.rtc_cali_start().set_bit());
    };
    let gave_up = || r.rtccalicfg2().read().rtc_cali_timeout().bit_is_set();
    start();
    // A new start clears what is left of the last one, says `esp-hal`.
    for _ in 0..3 {
        if gave_up() {
            start();
        }
    }
    let mut heard = Heard::Silent;
    // Never at once: it may still say that the last one is ready.
    for _ in 0..8 {
        Timer::after_millis(4).await;
        if r.rtccalicfg().read().rtc_cali_rdy().bit_is_set() {
            heard = Heard::Crystal(r.rtccalicfg1().read().rtc_cali_value().bits());
            break;
        }
        if gave_up() {
            heard = Heard::GaveUp;
            break;
        }
    }
    r.rtccalicfg().modify(|_, w| w.rtc_cali_start().clear_bit());
    heard
}

/// Compares the slow oscillator with the crystal and tells `esp-hal` the length
/// of a tick. False if nobody knows it, so that no sleep would end in time, and
/// the tick if it was measured.
async fn compare() -> (bool, Option<u32>) {
    let before = LPWR::regs().store1().read().bits();
    let mut ticks = [None; 3];
    let mut result = Tick::Old;
    for i in 0..ticks.len() {
        let heard = measure().await;
        if let Heard::Crystal(n) = heard {
            ticks[i] = tick(n, CYCLES);
        }
        result = judge(&ticks[..=i], before);
        nap::compared(heard, result);
        if let Tick::New(t) = result {
            // SAFETY: a plain word, that `esp-hal` keeps for this.
            LPWR::regs().store1().write(|w| unsafe { w.bits(t) });
            return (true, Some(t));
        }
    }
    if !ROUGH.swap(true, Ordering::Relaxed) {
        println!("hand_error the slow oscillator could not be compared");
    }
    (result == Tick::Old, None)
}

/// By how much the clock was put right since the start, in microseconds, as an
/// `i64`.
static MENDED: Time = Time::new(0);

#[cfg(feature = "doze-trial")]
pub fn mended_us() -> i64 {
    MENDED.get().cast_signed()
}

/// Compares, and puts the clock right for the time slept since the last time.
/// False as in [`compare`].
async fn mend(pace: &mut Pace) -> bool {
    let (goes, tick) = compare().await;
    let by = pace.compared(ms(), tick, SLEPT_US.swap(0, Ordering::Relaxed).into());
    if by != 0 {
        MENDED.set(MENDED.get().wrapping_add_signed(by));
        live::mend(by);
        nap::mended(by);
    }
    goes
}

/// Whether anybody else keeps the chip awake now.
#[cfg(feature = "doze-trial")]
pub fn others() -> Option<u32> {
    // Nothing sleeps in here: whoever asks is at work.
    LOCK.lock(|l| {
        let mut l = l.borrow_mut();
        let mine = l.take().is_some();
        let others = crate::awake::holders();
        if mine {
            *l = Some(WakeLock::new());
        }
        others
    })
}

pub async fn watch() {
    ROUNDS.lock(|r| r.set(Some(Rounds::new(ms(), [LATE; 2]))));
    let (mut pace, mut goes) = (Pace::new(), false);
    loop {
        hold(true);
        turn(Turn::Rules);
        // Before anything is said to a computer that waits.
        if live::on_usb() || nap::keeps_awake() {
            come_back();
        }
        #[cfg(feature = "doze-trial")]
        if nap::wants_comparison() {
            for _ in 0..5 {
                goes = mend(&mut pace).await;
            }
            nap::tell_locks().await;
        }
        let until = match next() {
            Next::Stay { until } => {
                if SLEPT_US.load(Ordering::Relaxed) > 0 {
                    // Before the chip is warm again.
                    goes = mend(&mut pace).await;
                }
                pace.awake();
                until
            }
            Next::Sleep { .. }
                if (!goes || pace.due() <= ms()) && {
                    goes = mend(&mut pace).await;
                    !goes
                } =>
            {
                ms() + Rules::DEVICE.look
            }
            Next::Sleep { .. } => {
                leave();
                STIR.reset();
                // Something may have come meanwhile.
                let Next::Sleep { until } = next() else { continue };
                nap::allowed();
                hold(false);
                until.min(pace.due())
            }
        };
        select(STIR.wait(), Timer::at(Instant::from_millis(until))).await;
    }
}

const _: () = {
    // The bit clock of the sound on the audio model, the ring of the modem on
    // the other: nobody arms it before a driver knows the model.
    let mut i = 0;
    while i < hand_trial::nap::PINS.len() {
        assert!(hand_trial::nap::PINS[i].0 != pins::I2S_BCLK);
        i += 1;
    }
};

//! The lights of the screen and of the keys: pulses from the chip's LED
//! controller. It makes them alone, from its own counter: no task runs for
//! them, and no interrupt comes. Its rules are in [`hand_board::light`].
//!
//! Pin 45 also tells the chip at a reset which voltage the flash wants, and it
//! must be low then. Nothing can go wrong there: only a reset of the whole chip
//! asks the pin, and that switches our output off first. The chip's own
//! resistor and 100 kOhm on the board pull it down (data sheet 2.2, 3.3; V1.1
//! schematic, R39).
use crate::awake::{Awake, Who};
use core::cell::Cell;
use embassy_futures::select::select;
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs},
    signal::Signal,
};
use embassy_time::{Instant, Timer};
use embedded_hal::pwm::SetDutyCycle;
use esp_hal::{
    gpio::DriveMode,
    ledc::{
        LSGlobalClkSource, Ledc, LowSpeed,
        channel::{self, ChannelIFace},
        timer::{self, LSClockSource, TimerIFace},
    },
    peripherals::{GPIO42, GPIO45, LEDC},
    time::Rate,
};
use hand_board::light::{Lights, PERIOD, Wish, pulse};

pub struct Parts {
    pub ledc: LEDC<'static>,
    pub screen: GPIO45<'static>,
    pub keys: GPIO42<'static>,
}

#[derive(Clone, Copy, PartialEq)]
struct State {
    lights: Lights,
    locked: bool,
    /// From the bench: percent of both, whatever the settings say.
    fixed: Option<[u8; 2]>,
    /// The device is being switched off.
    over: bool,
}

static STATE: Mutex<Cs, Cell<State>> =
    Mutex::new(Cell::new(State { lights: Lights::new(), locked: true, fixed: None, over: false }));
static NEWS: Signal<Cs, ()> = Signal::new();

fn change(f: impl FnOnce(&mut State)) {
    let news = STATE.lock(|s| {
        let mut v = s.get();
        f(&mut v);
        s.replace(v) != v
    });
    if news {
        NEWS.signal(());
    }
}

/// What the interface knows. The key that locks lights nothing.
pub fn follow(wish: Wish, pressed: bool, locked: bool) {
    let now = Instant::now().as_millis();
    change(|s| {
        s.lights.set(wish);
        if locked && !core::mem::replace(&mut s.locked, locked) {
            s.lights.lock();
        } else if pressed {
            s.lights.touch(now);
        }
        s.locked = locked;
    });
}

/// As with a key, but nobody has pressed one.
pub fn stir() {
    let now = Instant::now().as_millis();
    change(|s| s.lights.touch(now));
}

/// For the bench: `None` gives them back to the settings.
pub fn fix(percent: Option<[u8; 2]>) {
    change(|s| s.fixed = percent);
}

/// Dark for good.
pub fn end() {
    change(|s| s.over = true);
}

fn now() -> ([u8; 2], Instant) {
    let s = STATE.lock(Cell::get);
    match s.fixed {
        _ if s.over => ([0; 2], Instant::MAX),
        Some(percent) => (percent, Instant::MAX),
        None => {
            let (percent, due) = s.lights.at(Instant::now().as_millis());
            (percent, due.map_or(Instant::MAX, Instant::from_millis))
        }
    }
}

/// Only after the board was recognised: on another one pin 45 resets the touch
/// controller.
#[embassy_executor::task]
pub async fn run(parts: Parts) {
    let mut ledc = Ledc::new(parts.ledc);
    ledc.set_global_slow_clock(LSGlobalClkSource::APBClk);
    let mut clock = ledc.timer::<LowSpeed>(timer::Number::Timer0);
    let done = clock.configure(timer::config::Config {
        duty: timer::config::Duty::Duty14Bit,
        clock_source: LSClockSource::APBClk,
        // Rounded down, or its divider would have to be less than one.
        frequency: Rate::from_hz(80_000_000 / u32::from(PERIOD)),
    });
    let mut pins = [
        ledc.channel::<LowSpeed>(channel::Number::Channel0, parts.screen),
        ledc.channel(channel::Number::Channel1, parts.keys),
    ];
    let config = channel::config::Config { timer: &clock, duty_pct: 0, drive_mode: DriveMode::PushPull };
    if done.is_err() || pins.iter_mut().any(|p| p.configure(config).is_err()) {
        println!("hand_error no light");
        return;
    }
    // Each has its own half of the period.
    // SAFETY: the counter reaches this number.
    LEDC::regs().ch(1).hpoint().write(|w| unsafe { w.hpoint().bits(PERIOD / 2) });

    let mut shown = [0; 2];
    // In light sleep the counter stands still, perhaps within a pulse.
    let mut awake = None;
    loop {
        let (want, due) = now();
        if want != shown {
            if awake.is_none() {
                awake = Some(Awake::new(Who::Light));
            }
            for (i, (pin, percent)) in pins.iter_mut().zip(want).enumerate() {
                let counts = pulse(percent);
                _ = pin.set_duty_cycle(counts);
                // Off is a steady low, not a pulse of no length.
                LEDC::regs()
                    .ch(i)
                    .conf0()
                    .modify(|_, w| w.sig_out_en().bit(counts != 0).idle_lv().clear_bit().para_up().set_bit());
            }
            shown = want;
            if want == [0; 2] {
                // The controller does it at the end of its period.
                Timer::after_millis(1).await;
                awake = None;
            }
        }
        select(NEWS.wait(), Timer::at(due)).await;
    }
}

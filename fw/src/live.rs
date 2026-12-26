//! What is known about the real device: battery, charger and time. The tasks
//! that find out write here; the interface copies it into its services.
use crate::{
    charge::Bus,
    input::{EVENTS, Event, What, send},
};
use core::cell::Cell;
use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_futures::select::{Either, Either3, select, select3};
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs},
    signal::Signal,
};
use embassy_time::{Delay, Duration, Instant, Timer};
use esp_hal::{
    Async,
    gpio::{Input, Output},
    uart::Uart,
};
use hand_apps::services::{Battery, DateTime, Moment};
use hand_board::{
    charger::Phase,
    gauge::{DEADBAND_MA, Gauge},
    gps::{Clock, ClockSample, Gps, Message, Utc, config},
};
use hand_system::bare::Bare;

#[derive(Clone, Copy, Default)]
struct Live {
    battery: Option<Battery>,
    charging: bool,
    usb: bool,
    clock: Option<ClockSample>,
}

static LIVE: Mutex<Cs, Cell<Live>> =
    Mutex::new(Cell::new(Live { battery: None, charging: false, usb: false, clock: None }));

fn change(f: impl FnOnce(&mut Live)) {
    LIVE.lock(|l| {
        let mut v = l.get();
        f(&mut v);
        l.set(v);
    });
}

/// From the guard of the charger, who must never wait.
pub fn set_charger(phase: Phase, usb: bool) {
    change(|l| {
        // Until charging is allowed this is never true, also on a full battery.
        l.charging = matches!(phase, Phase::Precharge | Phase::Charging);
        l.usb = usb;
    });
    _ = EVENTS.try_send(Event { at: Instant::now(), what: What::Live });
}

/// Seconds since 1970, UTC. `None` until a source has told.
pub fn unix() -> Option<i64> {
    let c = LIVE.lock(Cell::get).clock?;
    let us = c.utc.unix_ns / 1000 + Instant::now().as_micros() as i64 - c.at_us as i64;
    Some(us.div_euclid(1_000_000))
}

/// The moment of a time in seconds since 1970. Without a clock those count
/// from now. One that is over comes in a second: whoever still waits for it
/// asks again then.
pub fn until(at: i64) -> Instant {
    let now = Instant::now();
    let here = |c: ClockSample| c.utc.unix_ns / 1000 + now.as_micros() as i64 - c.at_us as i64;
    let us = at.saturating_mul(1_000_000) - LIVE.lock(Cell::get).clock.map_or(0, here);
    // A day is far enough: the interface asks again long before.
    now + Duration::from_micros(if us > 0 { us.min(86_400_000_000) as u64 } else { 1_000_000 })
}

/// What the owner has set by hand, UTC. The receiver knows better.
pub fn set_clock(t: DateTime) {
    let m = t.moment();
    let secs = i64::from(m.day) * 86_400 + i64::from(m.minute) * 60;
    let at_us = Instant::now().as_micros();
    let utc = Utc { unix_ns: secs * 1_000_000_000 };
    change(|l| l.clock = Some(ClockSample { utc, at_us, uncertainty_ns: 60_000_000_000 }));
}

/// Copies what is known into the interface's services. True if the minute
/// has changed.
pub fn apply(sys: &mut Bare) -> bool {
    let live = LIVE.lock(Cell::get);
    // Nothing invented: without a reading the battery is empty, not 72 %.
    sys.battery = Battery { charging: live.charging, ..live.battery.unwrap_or_default() };
    sys.plugged = live.usb;
    sys.knows_time = live.clock.is_some();
    // In UTC. The services add the owner's time zone.
    let minutes = unix().unwrap_or(0).div_euclid(60);
    let now = DateTime::at(Moment { day: minutes.div_euclid(1440) as i32, minute: minutes.rem_euclid(1440) as u16 });
    core::mem::replace(&mut sys.now, now) != now
}

/// How full the battery is, once the gauge has answered.
pub fn percent() -> Option<u8> {
    let mut p = None;
    change(|l| p = l.battery.map(|b| b.percent));
    p
}

/// Wakes the interface at each full minute.
#[embassy_executor::task]
pub async fn minutes() {
    loop {
        match unix() {
            Some(s) => Timer::after_secs(60 - s.rem_euclid(60) as u64).await,
            None => {
                Timer::after_secs(5).await;
                continue;
            }
        }
        send(What::Live).await;
    }
}

#[embassy_executor::task]
pub async fn battery(bus: &'static Bus) {
    let mut gauge = Gauge::new(I2cDevice::new(bus), Delay);
    let mut last = Battery::default();
    loop {
        match gauge.read().await {
            Ok(r) => {
                let empty_in = |ma: u16| r.remaining_mah.checked_div(ma).unwrap_or(0);
                let now = Battery {
                    percent: r.percent,
                    charging: false,
                    millivolts: r.battery_mv,
                    milliamps: r.current_ma,
                    // On USB nothing is drawn from the battery, and then
                    // nobody can say.
                    hours_left: if r.current_ma < -(DEADBAND_MA as i16) {
                        empty_in(r.current_ma.unsigned_abs())
                    } else {
                        0
                    },
                };
                change(|l| l.battery = Some(now));
                if now.percent != last.percent || now.millivolts.abs_diff(last.millivolts) > 20 {
                    last = now;
                    send(What::Live).await;
                }
            }
            Err(e) => println!("hand_gauge {e:?}"),
        }
        Timer::after_secs(10).await;
    }
}

static WISH: Signal<Cs, bool> = Signal::new();

/// Whether the person has switched the receiver on.
pub fn wish_gps(on: bool) {
    static LAST: Mutex<Cs, Cell<bool>> = Mutex::new(Cell::new(false));
    if LAST.lock(|l| l.replace(on)) != on {
        WISH.signal(on);
    }
}

/// After a start the receiver may take this long to tell the time; its own
/// battery often knows it at once.
const TIME_SECS: u64 = 180;

/// Gets the time after every start, then switches the receiver off unless
/// somebody wants it. Positions are not used and never written anywhere.
#[embassy_executor::task]
pub async fn gps(uart: Uart<'static, Async>, mut supply: Output<'static>, mut pulse: Input<'static>) {
    let mut gps = Gps::new(uart, Delay);
    let mut wished = false;
    let mut until = Instant::now() + Duration::from_secs(TIME_SECS);
    loop {
        supply.set_high();
        Timer::after_millis(500).await;
        let settings = config::Settings { tracking: config::Tracking::default(), satellites_every: 0 };
        let mut set = gps.configure(&settings, |_| {}).await;
        for _ in 0..3 {
            // Mostly: it talked while we were busy, and the buffer ran over.
            if !matches!(set, Err(hand_board::gps::Error::Uart(_))) {
                break;
            }
            set = gps.configure(&settings, |_| {}).await;
        }
        println!("hand_gps on, settings {set:?}");
        let mut clock = Clock::default();
        let (mut heard, mut satellites) = (0, 0);
        while wished || Instant::now() < until {
            let mut sample = None;
            let arrived = Instant::now().as_micros();
            let read = gps.receive(|m| {
                if let Message::Fix(p) = m {
                    heard += 1;
                    satellites = satellites.max(p.satellites);
                    {
                        sample = clock.time(&p, arrived);
                    }
                }
            });
            match select3(read, pulse.wait_for_rising_edge(), select_wish(until, wished)).await {
                Either3::First(Err(e)) => println!("hand_gps {e:?}"),
                Either3::First(Ok(())) => {}
                Either3::Second(()) => clock.pulse(Instant::now().as_micros()),
                Either3::Third(w) => wished = w.unwrap_or(wished),
            }
            if let Some(s) = sample {
                let first = LIVE.lock(Cell::get).clock.is_none();
                change(|l| l.clock = Some(s));
                if first {
                    println!("hand_gps time known, good to {} us", s.uncertainty_ns / 1000);
                    send(What::Live).await;
                }
                until = Instant::now();
            }
        }
        supply.set_low();
        println!("hand_gps off, messages={heard} satellites={satellites} time={}", unix().is_some());
        while !wished {
            wished = WISH.wait().await;
        }
    }
}

async fn select_wish(until: Instant, wished: bool) -> Option<bool> {
    let end = if wished { Instant::MAX } else { until };
    match select(WISH.wait(), Timer::at(end)).await {
        Either::First(w) => Some(w),
        _ => None,
    }
}

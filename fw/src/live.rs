//! What is known about the real device: battery, charger and time. The tasks
//! that find out write here; the interface copies it into its services.
#[cfg(feature = "doze")]
use crate::doze;
use crate::{
    awake::{Awake, Turn, Who, is_alone, turn},
    charge::Bus,
    input::{What, offer, send},
    memory, nap,
};
use core::{
    cell::Cell,
    sync::atomic::{AtomicBool, AtomicU8, Ordering},
};
use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_futures::select::{Either, Either3, Either4, select, select3, select4};
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs},
    once_lock::OnceLock,
    signal::Signal,
};
use embassy_time::{Delay, Duration, Instant, Timer};
use esp_hal::{
    Async,
    gpio::{Input, Output},
    peripherals::{LPWR, RTC_TIMER},
    uart::Uart,
};
use hand_apps::services::{Battery, DateTime, Fix, LatLon, Moment, Satellite};
use hand_board::{
    Error as Fault,
    charger::Phase,
    gauge::{self, DESIGN_MAH, Gauge, Written},
    gps::{self, Clock, ClockSample, Gps, Message, Pvt, System, Utc, assist, config},
    power::Budget,
};
use hand_net::sntp::Time;
use hand_system::{
    bare::{Bare, ClockNews, Source},
    clock::{Reading, Trust, Verdict},
    drift::{Drift, Told},
    map::Map,
    saver::Charge,
};

#[derive(Clone, Copy, Default)]
struct Live {
    battery: Option<Battery>,
    budget: Budget,
    charging: bool,
    usb: bool,
    clock: Option<ClockSample>,
    trust: Trust,
    /// When it was set, in seconds since 1970.
    set: i64,
    /// How it goes, see [`Drift`].
    rate: i16,
    /// The receiver is on for the time; and when it last found none.
    looking: bool,
    tried: Option<Instant>,
}

static LIVE: Mutex<Cs, Cell<Live>> = Mutex::new(Cell::new(Live {
    battery: None,
    budget: Budget::Normal,
    charging: false,
    usb: false,
    clock: None,
    trust: Trust::NEW,
    set: 0,
    rate: 0,
    looking: false,
    tried: None,
}));

fn change(f: impl FnOnce(&mut Live)) {
    LIVE.lock(|l| {
        let mut v = l.get();
        f(&mut v);
        l.set(v);
    });
}

/// From the guard of the charger, who must never wait.
pub fn set_charger(phase: Phase, usb: bool) {
    nap::charger_changed();
    change(|l| {
        // Until charging is allowed this is never true, also on a full battery.
        l.charging = matches!(phase, Phase::Precharge | Phase::Charging);
        if core::mem::replace(&mut l.usb, usb) != usb {
            // The receiver may look more often now.
            GPS_CLOCK.signal(());
            #[cfg(feature = "doze")]
            doze::STIR.signal(());
        }
    });
    offer(What::Live);
}

/// The charger sees USB. A trial of sleeping plays that it does not.
pub fn on_usb() -> bool {
    has_supply() && !nap::plays_unplugged()
}

/// The same, whatever is played: nothing is taken from the battery.
fn has_supply() -> bool {
    LIVE.lock(Cell::get).usb
}

/// Seconds since 1970, UTC. `None` until a source has told.
pub fn unix() -> Option<i64> {
    now_us().map(|us| us.div_euclid(1_000_000))
}

fn now_us() -> Option<i64> {
    let l = LIVE.lock(Cell::get);
    l.clock.map(|c| unix_us(c, l.rate))
}

fn unix_us(c: ClockSample, rate: i16) -> i64 {
    let now = Instant::now().as_micros();
    c.utc.unix_ns / 1000 + now as i64 - c.at_us as i64 + Drift::adds(rate, now.saturating_sub(c.at_us))
}

/// A crystal is wrong by up to 50 millionths. In light sleep an oscillator
/// counts, compared with the crystal at least once a minute, and what is put
/// right then adds to the doubt, see [`mend`]. Ten times that of a crystal is a
/// guess for the rest.
const ONE_OFF_IN: u64 = if cfg!(feature = "doze") { 2_000 } else { 20_000 };
/// The same if that comparison has failed since the clock was set. The length of
/// a tick is one from the start then: a guess too.
#[cfg(feature = "doze")]
const ONE_OFF_IN_ROUGH: u64 = 50;

/// How far the clock may be off now, in microseconds.
fn doubt(c: ClockSample) -> u64 {
    #[cfg(feature = "doze")]
    let one_in = if doze::ROUGH.load(Ordering::Relaxed) { ONE_OFF_IN_ROUGH } else { ONE_OFF_IN };
    #[cfg(not(feature = "doze"))]
    let one_in = ONE_OFF_IN;
    c.uncertainty_ns / 1000 + Instant::now().as_micros().saturating_sub(c.at_us) / one_in
}

/// The day before the one on which this was built: no time is earlier.
/// `build.rs` counts it in days since 1970.
const EARLIEST: i64 = match i64::from_str_radix(env!("HANDOS_DAY"), 10) {
    Ok(day) => day * 86_400,
    Err(_) => panic!("HANDOS_DAY: a whole number"),
};

fn set(trust: Trust, c: ClockSample) {
    #[cfg(feature = "doze")]
    doze::ROUGH.store(false, Ordering::Relaxed);
    change(|l| (l.clock, l.trust, l.set) = (Some(c), trust, unix_us(c, l.rate) / 1_000_000));
    carry();
    // The receiver may be looking in vain meanwhile.
    GPS_CLOCK.signal(());
}

const CARRIED: u32 = 0x636c_6f63;

/// The clock over a restart: a mark, who set it ([`Trust::to_word`]), the
/// counter, the time in microseconds, its doubt in milliseconds, when it was
/// set, and a sum. This memory and the counter outlive everything but a loss of
/// power. The board has no clock chip, and the receiver does not keep the time
/// either.
#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut OVER: [u32; 9] = [0; 9];

/// The counter of the RTC. It runs through every restart, at some 136 kHz.
pub fn ticks() -> u64 {
    critical_section::with(|_| {
        let r = RTC_TIMER::regs();
        // As esp-hal does it. Its own function gives microseconds since the
        // power came, by a rate that it measures anew at each start: days would
        // change by minutes then.
        for _ in 0..10 {
            r.time_update().write(|w| w.time_update().set_bit());
            esp_hal::rom::ets_delay_us(1);
        }
        u64::from(r.time_high0().read().timer_value0_high().bits()) << 32
            | u64::from(r.time_low0().read().timer_value0_low().bits())
    })
}

fn sum(words: &[u32]) -> u32 {
    words.iter().fold(CARRIED, |s, w| s.rotate_left(5) ^ w)
}

/// Leaves the time for the next start.
pub fn carry() {
    let l = LIVE.lock(Cell::get);
    let Some(c) = l.clock else { return };
    let (now, t) = (unix_us(c, l.rate), ticks());
    let mut w = [
        CARRIED,
        l.trust.to_word(),
        t as u32,
        (t >> 32) as u32,
        now as u32,
        (now >> 32) as u32,
        u32::try_from(doubt(c) / 1000).unwrap_or(u32::MAX),
        l.set as u32,
        0,
    ];
    w[8] = sum(&w[..8]);
    // SAFETY: plain words, and nobody else touches them meanwhile. One that is
    // cut off half-way does not match its sum.
    critical_section::with(|_| unsafe { (&raw mut OVER).write_volatile(w) });
}

/// Takes over the time from the start before. Once.
pub fn start() {
    // SAFETY: as in `carry`.
    let w = critical_section::with(|_| unsafe { (&raw const OVER).read_volatile() });
    let [CARRIED, trust, t0, t1, u0, u1, doubt_ms, was_set, check] = w else { return };
    let two = |low: u32, high: u32| u64::from(high) << 32 | u64::from(low);
    let Some(gone) = ticks().checked_sub(two(t0, t1)).filter(|_| check == sum(&w[..8])) else { return };
    // Microseconds for each tick, with 19 bits behind the point.
    let period = u64::from(LPWR::regs().store1().read().bits());
    let gone = ((u128::from(gone) * u128::from(period)) >> 19) as u64;
    let clock = ClockSample {
        utc: Utc { unix_ns: (two(u0, u1).cast_signed() + gone as i64) * 1000 },
        at_us: Instant::now().as_micros(),
        // The counter has no crystal.
        uncertainty_ns: u64::from(doubt_ms) * 1_000_000 + gone * 1000 / 20,
    };
    let trust = Trust::of_word(trust);
    // What the owner has set is theirs.
    if trust.by != Source::Hand && unix_us(clock, 0) < EARLIEST * 1_000_000 {
        return println!("hand_time carried over from before the build: left out");
    }
    change(|l| (l.clock, l.trust, l.set) = (Some(clock), trust, was_set.into()));
    println!("hand_time carried over, {trust:?} gone_ms={} doubt_ms={}", gone / 1000, clock.uncertainty_ns / 1_000_000);
}

/// The moment of a time in seconds since 1970. Without a clock those count
/// from now. One that is over comes in a second: whoever still waits for it
/// asks again then.
pub fn until(at: i64) -> Instant {
    let now = Instant::now();
    let us = at.saturating_mul(1_000_000) - now_us().unwrap_or(0);
    // A day is far enough: the interface asks again long before.
    now + Duration::from_micros(if us > 0 { us.min(86_400_000_000) as u64 } else { 1_000_000 })
}

/// What the owner has set by hand, UTC. The receiver knows better.
pub fn set_clock(t: DateTime) {
    let m = t.moment();
    let secs = i64::from(m.day) * 86_400 + i64::from(m.minute) * 60;
    let at_us = Instant::now().as_micros();
    let utc = Utc { unix_ns: secs * 1_000_000_000 };
    set(Trust::proven(Source::Hand), ClockSample { utc, at_us, uncertainty_ns: 60_000_000_000 });
}

/// The owner was asked whether the clock or the servers are right.
pub fn choose_time(other: bool) {
    let l = LIVE.lock(Cell::get);
    let mut trust = l.trust;
    let ahead = trust.answer(other);
    let Some(c) = l.clock else { return };
    if let Some(ahead) = ahead {
        let ns = unix_us(c, l.rate).saturating_add(ahead.saturating_mul(1_000_000)).saturating_mul(1000);
        let at_us = Instant::now().as_micros();
        set(trust, ClockSample { utc: Utc { unix_ns: ns }, at_us, uncertainty_ns: 60_000_000_000 });
    } else {
        change(|l| l.trust = trust);
        carry();
    }
    offer(What::Live);
}

/// `Pref::TimeFrom`: 0 network and receiver, 1 the network, 2 the owner, 3 the
/// receiver.
/// Until the settings are read nobody looks.
static CLOCK_FROM: AtomicU8 = AtomicU8::new(2);
/// Something has changed for whoever looks for the time: the receiver, and the
/// network.
static GPS_CLOCK: Signal<Cs, ()> = Signal::new();
pub static NET_CLOCK: Signal<Cs, ()> = Signal::new();

pub fn wish_clock(from: i32) {
    let from = u8::try_from(from).unwrap_or(0);
    if CLOCK_FROM.swap(from, Ordering::Relaxed) != from {
        GPS_CLOCK.signal(());
        NET_CLOCK.signal(());
    }
}

/// Whether servers may be asked. `sntp` says how often.
pub fn wants_network_time() -> bool {
    matches!(CLOCK_FROM.load(Ordering::Relaxed), 0 | 1)
}

/// What becomes of it is for [`Trust::network`] to say.
pub fn set_network_time(t: &Time) -> Verdict {
    let l = LIVE.lock(Cell::get);
    let secs = |us: u64| us.div_ceil(1_000_000);
    let clock = l.clock.map(|c| Reading { at: unix_us(c, l.rate).div_euclid(1_000_000), doubt: secs(doubt(c)) });
    let told = Reading { at: (t.now() / 1_000_000) as i64, doubt: secs(t.doubt_now()) };
    let mut trust = l.trust;
    let verdict = trust.network(clock, told, EARLIEST);
    if verdict == Verdict::Take {
        let utc = Utc { unix_ns: i64::try_from(t.unix_us.saturating_mul(1000)).unwrap_or(i64::MAX) };
        set(trust, ClockSample { utc, at_us: t.at.as_micros(), uncertainty_ns: t.doubt_us * 1000 });
    } else {
        change(|l| l.trust = trust);
        // It looks now if it may.
        GPS_CLOCK.signal(());
    }
    offer(What::Live);
    verdict
}

/// The mobile network's time, and when it came: only for a clock that knows none, as any transmitter can say anything.
#[cfg(feature = "cellular")]
pub fn hint_time(unix: u32, at: Instant) {
    if wants_network_time() && LIVE.lock(Cell::get).clock.is_none() {
        _ = set_network_time(&Time { unix_us: u64::from(unix) * 1_000_000, at, doubt_us: 60_000_000 });
    }
}

/// Copies what is known into the interface's services. True if the time has
/// changed, or what the page of the clock says about it; and true if something
/// was learned that is to be kept.
pub fn apply(sys: &mut Bare) -> (bool, bool) {
    let live = LIVE.lock(Cell::get);
    // Nothing invented: without a reading the battery is empty, not 72 %.
    sys.battery = Battery { charging: live.charging, ..live.battery.unwrap_or_default() };
    sys.plugged = on_usb();
    sys.knows_time = live.clock.is_some();
    // In UTC. The services add the owner's time zone.
    let minutes = unix().unwrap_or(0).div_euclid(60);
    let date = |m: i64| DateTime::at(Moment { day: m.div_euclid(1440) as i32, minute: m.rem_euclid(1440) as u16 });
    let now = date(minutes);
    sys.other_time = live.trust.question().map(|ahead| date((unix().unwrap_or(0) + ahead).div_euclid(60)));
    let mins = |s: i64| u32::try_from(s / 60).unwrap_or(0);
    let news = ClockNews {
        by: live.trust.by,
        ago: mins(unix().unwrap_or(0) - live.set),
        looking: live.looking,
        tried: live.tried.map(|t| mins(t.elapsed().as_secs() as i64)),
    };
    let mut learned = false;
    if let Some(c) = live.clock {
        let (utc, at, doubt) = (c.utc.unix_ns / 1000, c.at_us, c.uncertainty_ns / 1000);
        learned = sys.drift.heard(Told { utc, at, doubt, by: live.trust.by });
    }
    // Also what was kept over the restart.
    let rate = sys.drift.rate();
    if rate != live.rate {
        println!("hand_time goes wrong by {rate} hundredths of a millionth, which is put right");
        // That comes with a new time, so nothing has gone by at the old rate.
        change(|l| l.rate = rate);
    }
    let same = core::mem::replace(&mut sys.now, now) == now;
    (core::mem::replace(&mut sys.clock, news) != news || !same, learned)
}

/// The time that [`apply`] shows, in microseconds since 1970, and when the clock
/// was set.
pub fn shown() -> Option<(i64, i64)> {
    let l = LIVE.lock(Cell::get);
    l.clock.map(|c| (unix_us(c, l.rate), l.set))
}

/// The clock went by a slow oscillator in sleep, whose length of a tick is
/// known better now: forward by so many microseconds, or back. As much is a
/// doubt from now on, as nobody knows how the tick changed in between.
#[cfg(feature = "doze")]
pub fn mend(us: i64) {
    change(|l| {
        if let Some(c) = &mut l.clock {
            c.utc.unix_ns = c.utc.unix_ns.saturating_add(us * 1000);
            c.uncertainty_ns = c.uncertainty_ns.saturating_add(us.unsigned_abs() * 1000);
        }
    });
}

/// How full the battery is, once the gauge has answered.
pub fn percent() -> Option<u8> {
    let mut p = None;
    change(|l| p = l.battery.map(|b| b.percent));
    p
}

/// Wakes the interface at each full minute.
pub async fn minutes() {
    let mut told = Instant::now();
    loop {
        match now_us() {
            Some(us) => Timer::after_micros(hand_system::doze::to_minute(us)).await,
            None => {
                crate::awake::round(5_000).await;
                #[cfg(feature = "doze")]
                doze::came(doze::Round::Minute);
                // How long ago the receiver has tried is on a page.
                if unix().is_none() && told.elapsed() < Duration::from_secs(60) {
                    continue;
                }
            }
        }
        told = Instant::now();
        #[cfg(feature = "doze")]
        doze::came(doze::Round::Minute);
        carry();
        send(What::Live).await;
    }
}

/// The battery as the saver sees it, and its percent.
pub fn charge() -> (Charge, u8) {
    let l = LIVE.lock(Cell::get);
    let charge = match l.budget {
        Budget::Normal => Charge::Good,
        Budget::Saving => Charge::Low,
        Budget::Empty => Charge::Empty,
    };
    (charge, l.battery.map_or(0, |b| b.percent))
}

/// From the bench: a battery that is not on USB and so full. None there is.
static PLAYED: AtomicU8 = AtomicU8::new(REAL);
const REAL: u8 = u8::MAX;
static LOOK: Signal<Cs, ()> = Signal::new();

/// `None`: the real one again.
pub fn play_battery(percent: Option<u8>) {
    PLAYED.store(percent.map_or(REAL, |p| p.min(100)), Ordering::Relaxed);
    LOOK.signal(());
}

/// That the gauge has not taken the size of the cell, and by which way of
/// writing. It outlives a restart, but not a loss of power, after which the
/// gauge has nothing to lose either.
#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut REFUSED: u32 = 0;
/// Another number for another way: a new firmware may try again.
const THIS_WAY: u32 = 0x6761_7502;

/// What came of telling the gauge, for the bench: what is said at the start
/// comes before anybody reads the port.
#[derive(Clone, Copy, Debug)]
#[expect(dead_code, reason = "it is only printed")]
enum Lesson {
    /// It knew.
    Knows,
    /// An earlier start has failed.
    Refused,
    /// Nobody could read it, so nothing was tried.
    Silent,
    Given {
        taken: bool,
        design_before: u16,
        report: gauge::Report,
    },
}

/// Tells the gauge how much the cell holds, if it does not know: it forgets
/// that without a battery, and then believes in one of twice the size. This
/// goes to its RAM only, see [`hand_board::gauge`].
async fn teach(bus: &'static Bus, lesson: &'static Mutex<Cs, Cell<Lesson>>) {
    let mut gauge = Gauge::new(I2cDevice::new(bus), Delay);
    // SAFETY: only this task comes here.
    let refused = unsafe { (&raw const REFUSED).read() } == THIS_WAY;
    let now = match gauge.read().await {
        Ok(r) if refused && r.design_mah != DESIGN_MAH => Lesson::Refused,
        Ok(r) => {
            // The gauge does not like to be asked too often.
            Timer::after_secs(1).await;
            let done = gauge.set_design_capacity().await;
            println!("hand_gauge taught {done:?}");
            // A fault of the bus may be gone the next time.
            let refuses = matches!(done, Err(Fault::State | Fault::Damaged));
            // SAFETY: as above.
            unsafe { (&raw mut REFUSED).write(if refuses { THIS_WAY } else { 0 }) };
            match done {
                // Asked all the same: a restart in between may have left it in
                // the mode in which it does not count, and this ends that.
                Ok(Written::Before) => Lesson::Knows,
                _ => Lesson::Given { taken: done.is_ok(), design_before: r.design_mah, report: gauge.report() },
            }
        }
        Err(_) => Lesson::Silent,
    };
    println!("hand_gauge {now:x?}");
    lesson.lock(|l| l.set(now));
}

/// From the bench: once more, although it was refused.
pub fn teach_again() {
    AGAIN.store(true, Ordering::Relaxed);
    LOOK.signal(());
}

static AGAIN: AtomicBool = AtomicBool::new(false);

pub async fn battery(bus: &'static Bus) {
    let mut gauge = Gauge::new(I2cDevice::new(bus), Delay);
    let lesson = &*memory::place(|| Mutex::new(Cell::new(Lesson::Silent)));
    // Only once, but a place in internal memory would be kept for ever.
    memory::far_away(teach(bus, lesson)).await;
    Timer::after_secs(1).await;
    let mut last = Battery::default();
    let mut budget = Budget::default();
    loop {
        turn(Turn::Gauge);
        let played = Some(PLAYED.load(Ordering::Relaxed)).filter(|p| *p != REAL);
        match gauge.read().await {
            Ok(r) => {
                let now = Battery {
                    percent: played.unwrap_or(r.percent),
                    charging: false,
                    millivolts: r.battery_mv,
                    milliamps: r.current_ma,
                    // A gauge that believes in another cell counts all the same,
                    // but what it says is left means nothing.
                    left_mah: if r.design_mah == DESIGN_MAH { r.remaining_mah } else { 0 },
                    full_mah: r.full_mah,
                    // `hand_system::drain` says how long it lasts.
                    ..Battery::default()
                };
                let before = budget;
                budget = match played {
                    Some(p) => budget.next(p, false),
                    None => budget.next(Budget::trusted(r.percent, r.battery_mv), has_supply()),
                };
                change(|l| (l.battery, l.budget) = (Some(now), budget));
                if budget != before {
                    println!("hand_battery {before:?} -> {budget:?} percent={} mv={}", now.percent, now.millivolts);
                }
                if budget != before || now.percent != last.percent || now.millivolts.abs_diff(last.millivolts) > 20 {
                    last = now;
                    send(What::Live).await;
                }
            }
            Err(e) => {
                nap::note(nap::Fault::I2c);
                println!("hand_gauge {e:?}");
            }
        }
        // A percent of the cell lasts for hours in sleep.
        let rest = async {
            // The gauge does not like to be asked too often.
            Timer::after_secs(1).await;
            if is_alone() { crate::awake::round(60_000).await } else { Timer::after_secs(10).await }
        };
        if let Either::Second(()) = select(rest, LOOK.wait()).await {
            Timer::after_secs(1).await;
            if AGAIN.swap(false, Ordering::Relaxed) {
                // SAFETY: only this task comes here.
                unsafe { (&raw mut REFUSED).write(0) };
                // It takes some memory each time, which nobody gets back.
                memory::far_away(teach(bus, lesson)).await;
                Timer::after_secs(1).await;
            }
            println!("hand_gauge {:?}\nhand_gauge {:x?}", gauge.read().await, lesson.lock(Cell::get));
        }
    }
}

static WISH: Signal<Cs, bool> = Signal::new();
static AFRESH: Signal<Cs, ()> = Signal::new();

pub fn restart_gps() {
    AFRESH.signal(());
}

/// As many as the services keep.
const SKY: usize = 24;

/// What the receiver has found, for an owner who has switched it on. It never
/// goes to the port or into a file of ours.
#[derive(Clone, Copy)]
struct Place {
    /// With its time in seconds since 1970.
    fix: Option<(Fix, u32)>,
    sky: [Satellite; SKY],
    count: usize,
}

const NOWHERE: Place =
    Place { fix: None, sky: [Satellite { number: 0, up: 0, around: 0, signal: 0, used: false }; SKY], count: 0 };

/// In PSRAM.
static PLACE: OnceLock<&'static Mutex<Cs, Cell<Place>>> = OnceLock::new();

/// Passes it on to the services.
pub fn locate(map: &mut Map<'_>) {
    let Some(p) = PLACE.try_get().map(|p| p.lock(Cell::get)) else { return };
    let (fix, utc) = p.fix.unzip();
    map.set_fix(fix, utc.unwrap_or(0));
    map.set_satellites(&p.sky[..p.count]);
}

/// Metres, km/h and degrees from what the receiver says. `None` without a
/// position, or without a time for it.
fn fix_of(p: &Pvt, took: Duration) -> Option<(Fix, u32)> {
    let utc = p.utc_nearly.filter(|_| p.has_position())?;
    let fix = Fix {
        at: LatLon { lat: p.latitude_e7, lon: p.longitude_e7 },
        accuracy: p.accuracy_mm.div_ceil(1000),
        height: (p.fix == gps::Fix::Full).then_some(p.height_mm.div_euclid(1000)),
        speed: p.speed_kmh_e1(),
        course: p.course(),
        satellites: p.satellites,
        took: took.as_secs().min(u64::from(u16::MAX)) as u16,
    };
    Some((fix, u32::try_from(utc.unix_ns / 1_000_000_000).ok()?))
}

/// Those in use first, then the others that are heard, those with a place in
/// the sky before those without.
fn sky_of(all: &gps::Satellites<'_>, place: &mut Place) {
    place.count = 0;
    for rank in 0..3 {
        for s in all.iter() {
            let its = match (s.used, s.elevation.is_some()) {
                _ if s.signal == 0 => continue,
                (true, _) => 0,
                (_, true) => 1,
                _ => 2,
            };
            let Some(to) = place.sky.get_mut(place.count).filter(|_| its == rank) else { continue };
            // As others number them too, where a byte allows it.
            let number = match s.system {
                System::Glonass => s.number.saturating_add(64),
                System::Qzss => s.number.saturating_add(192),
                System::Galileo => s.number.saturating_add(200),
                System::BeiDou => s.number.saturating_add(100),
                _ => s.number,
            };
            let up = s.elevation.map_or(0, |e| e.max(0).unsigned_abs());
            *to = Satellite { number, up, around: s.azimuth.unwrap_or(0), signal: s.signal, used: s.used };
            place.count += 1;
        }
    }
}

/// Whether the person has switched the receiver on.
pub fn wish_gps(on: bool) {
    static LAST: Mutex<Cs, Cell<bool>> = Mutex::new(Cell::new(false));
    if LAST.lock(|l| l.replace(on)) != on {
        WISH.signal(on);
    }
}

/// The satellites change slowly, and their message is long.
const SKY_SECS: u8 = 3;
/// It speaks once a second. After this its last position is not true any more.
const SILENT: Duration = Duration::from_secs(5);

/// So long the receiver looks for the time. With a clear sky it needs half a
/// minute, less if it was given the time.
const TIME_SECS: u64 = 180;
/// Its last place is told without height and accuracy: in metres, none is so wrong.
const ANY_HEIGHT: u32 = 9_000;
/// Then it is off for so many minutes, the last one again and again. Each try
/// takes some 0.7 mAh, so a day without reception 16 mAh.
const PAUSES: [u64; 3] = [15, 30, 60];
/// While USB feeds it.
const PAUSE_USB: u64 = 10;
/// The clock is corrected once a day: until then it goes wrong by 4 s at most.
const DAY: u64 = 86_400;

/// Somebody has opened a page that needs the time, and that was not tried yet.
static ASKED: AtomicBool = AtomicBool::new(false);

pub fn watch_clock(watched: bool) {
    static LAST: AtomicBool = AtomicBool::new(false);
    if !LAST.swap(watched, Ordering::Relaxed) && watched {
        ASKED.store(true, Ordering::Relaxed);
        GPS_CLOCK.signal(());
    }
}

fn allows_receiver() -> bool {
    matches!(CLOCK_FROM.load(Ordering::Relaxed), 0 | 3)
}

/// From when on the receiver is needed for the time, if nothing was tried yet.
/// `None`: the owner does not want it.
fn receiver_due(l: &Live) -> Option<Instant> {
    if !allows_receiver() {
        return None;
    }
    // Servers that contradict the clock are a reason to look at once.
    let sure = l.trust.by != Source::Hand && !l.trust.doubts();
    let Some(c) = l.clock.filter(|_| sure) else { return Some(Instant::MIN) };
    let age = u64::try_from(unix_us(c, l.rate) / 1_000_000 - l.set).unwrap_or(0);
    Some(Instant::now() + Duration::from_secs(DAY.saturating_sub(age)))
}

/// When the receiver should look for the time again, after so many tries in
/// vain.
fn next_try(tries: usize) -> Option<Instant> {
    let l = LIVE.lock(Cell::get);
    let due = receiver_due(&l)?;
    let Some(last) = l.tried else { return Some(due) };
    let minutes = if due > Instant::MIN {
        DAY / 60
    } else if ASKED.load(Ordering::Relaxed) {
        1
    } else {
        let pause = PAUSES[tries.saturating_sub(1).min(PAUSES.len() - 1)];
        if l.usb { pause.min(PAUSE_USB) } else { pause }
    };
    Some(due.max(last + Duration::from_secs(minutes * 60)))
}

fn needs_receiver() -> bool {
    receiver_due(&LIVE.lock(Cell::get)).is_some_and(|d| d <= Instant::now())
}

/// Gets the time after a start and then once a day, and switches the receiver
/// off in between unless somebody wants it. If the network knows the time, the
/// receiver need not. A position goes to the services only, see [`Place`].
pub async fn gps(uart: Uart<'static, Async>, mut supply: Output<'static>, mut pulse: Input<'static>) {
    let mut gps = Gps::new(uart, Delay);
    let place = &*memory::place(|| Mutex::new(Cell::new(NOWHERE)));
    _ = PLACE.init(place);
    let mut wished = false;
    let mut tries = 0;
    // Where the device was while its owner had the receiver on. Only in memory,
    // and told to nobody but the receiver.
    // With the second since the start.
    let mut last: Option<((i32, i32), u32)> = None;
    loop {
        while !wished {
            let due = next_try(tries).unwrap_or(Instant::MAX);
            if due <= Instant::now() {
                break;
            }
            if let Either3::First(w) = select3(WISH.wait(), GPS_CLOCK.wait(), Timer::at(due)).await {
                wished = w;
            }
        }
        let mut looks = needs_receiver();
        if looks {
            ASKED.store(false, Ordering::Relaxed);
            change(|l| l.looking = true);
            send(What::Live).await;
        }
        let _awake = Awake::new(Who::Gps);
        supply.set_high();
        Timer::after_millis(500).await;
        let settings = config::Settings { tracking: config::Tracking::default(), satellites_every: SKY_SECS };
        let mut configured = gps.configure(&settings, |_| {}).await;
        for _ in 0..3 {
            // Mostly: it talked while we were busy, and the buffer ran over.
            if !matches!(configured, Err(hand_board::gps::Error::Uart(_))) {
                break;
            }
            configured = gps.configure(&settings, |_| {}).await;
        }
        println!("hand_gps on, looks for the time={looks} settings {configured:?}");
        // It has kept its orbits, but not the time, and cannot use them
        // without. The owner may be wrong by more than a minute, and so may be a
        // clock that servers contradict.
        let sure = |l: &Live| l.trust.by != Source::Hand && !l.trust.doubts();
        if let Some((c, us)) =
            LIVE.lock(|l| Some(l.get()).filter(sure).and_then(|l| Some((l.clock?, unix_us(l.clock?, l.rate)))))
        {
            let doubt_ms = u32::try_from(doubt(c) / 1000).unwrap_or(u32::MAX);
            if let Some(m) = assist::time(us / 1000, doubt_ms, &mut [0; 32]) {
                _ = gps.send(m).await;
            }
        }
        // It keeps its last place itself, as long as its cell is good.
        if let Some((at, when)) = last
            && let Some(reach) = assist::reach(ANY_HEIGHT, Instant::now().as_secs().saturating_sub(when.into()))
            && let Some(m) = assist::position(at, 0, reach, &mut [0; 28])
        {
            _ = gps.send(m).await;
        }
        _ = gps.send(config::orbits_ahead(&mut [0; 17])).await;
        let start = Instant::now();
        // When it was last heard, as long as its news are with the services.
        let mut told: Option<Instant> = None;
        let mut took = None;
        let mut clock = Clock::default();
        let (mut heard, mut satellites) = (0, 0);
        let mut until = Instant::now() + Duration::from_secs(TIME_SECS);
        loop {
            let now = Instant::now();
            let needed = needs_receiver();
            if needed && !looks {
                // It was on already when the time became old, or somebody asks.
                (looks, until) = (true, now + Duration::from_secs(TIME_SECS));
                change(|l| l.looking = true);
            }
            if looks && (!needed || now >= until) {
                looks = false;
                tries = if needed { tries + 1 } else { 0 };
                change(|l| (l.looking, l.tried) = (false, needed.then_some(now)));
                println!("hand_gps time found={} messages={heard} satellites={satellites}", !needed);
                send(What::Live).await;
            }
            if !looks && !wished {
                break;
            }
            let mut sample = None;
            let arrived = now.as_micros();
            let mut news = false;
            let read = gps.receive(|m| match m {
                Message::Fix(p) => {
                    heard += 1;
                    satellites = satellites.max(p.satellites);
                    sample = clock.time(&p, arrived);
                    news = wished;
                    if p.has_position() {
                        took.get_or_insert(start.elapsed());
                        if wished {
                            last = Some(((p.latitude_e7, p.longitude_e7), now.as_secs() as u32));
                        }
                    }
                    let fix = fix_of(&p, took.unwrap_or_default()).filter(|_| wished);
                    place.lock(|c| c.set(Place { fix, ..c.get() }));
                }
                Message::Satellites(all) if wished => place.lock(|c| {
                    let mut p = c.get();
                    sky_of(&all, &mut p);
                    c.set(p);
                }),
                Message::Answer { accepted: false, .. } => println!("hand_gps refuses to reckon orbits ahead"),
                _ => {}
            });
            let end = if looks { until } else { Instant::MAX };
            let end = end.min(told.map_or(Instant::MAX, |t| t + SILENT));
            let changed = select4(WISH.wait(), GPS_CLOCK.wait(), Timer::at(end), AFRESH.wait());
            match select3(read, pulse.wait_for_rising_edge(), changed).await {
                Either3::First(Err(e)) => println!("hand_gps {e:?}"),
                Either3::First(Ok(())) => {}
                Either3::Second(()) => clock.pulse(Instant::now().as_micros()),
                Either3::Third(Either4::First(w)) => wished = w,
                Either3::Third(Either4::Fourth(())) => break,
                Either3::Third(_) => {}
            }
            if news {
                told = Some(now);
                send(What::Place).await;
            } else if told.is_some_and(|t| !wished || t.elapsed() >= SILENT) {
                told = None;
                place.lock(|c| c.set(NOWHERE));
                send(What::Place).await;
            }
            // While it is on for something else, it also proves what servers said.
            let proves = || LIVE.lock(Cell::get).trust.by == Source::Network && allows_receiver();
            if let Some(s) = sample.filter(|s| s.utc.unix_ns / 1_000_000_000 >= EARLIEST && (looks || proves())) {
                println!("hand_gps time known, good to {} us", s.uncertainty_ns / 1000);
                set(Trust::proven(Source::Gps), s);
            }
        }
        supply.set_low();
        println!("hand_gps off");
        if told.is_some() {
            place.lock(|c| c.set(NOWHERE));
            send(What::Place).await;
        }
        if wished {
            // It was asked to start afresh.
            Timer::after_secs(1).await;
        }
    }
}

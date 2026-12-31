//! A trial of sleeping, for a unit that never leaves its computer.
//!
//! `doze SECONDS` on the console acts as if USB were unplugged for so long.
//! The device leaves the bus once, sleeps and wakes, comes back once and stays
//! awake. Meanwhile nobody can reach it, so it has to end by itself:
//!
//! 1. A timer ends it.
//! 2. If that does not come, [`is_overdue`] keeps the watchdog hungry, by the
//!    counter of the low-power part, which no sleep stops.
//! 3. A sleep that never ends is ended by the watchdog, see [`crate::dog`].
//! 4. If no computer sees the device afterwards, it restarts, once.
//!
//! What it saw lies in memory that outlives a restart, see
//! [`hand_trial::nap`]. Nothing here begins a trial but the console: after a
//! restart the record is only read. Never in a release.
use crate::{
    awake::Turn,
    cable, card, charge, dog,
    doze::{self, Heard, Time},
    input, live, panel, port,
    restart::{self, How},
    trial, update,
};
use core::{
    cell::Cell,
    sync::atomic::{AtomicBool, Ordering},
};
use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_futures::select::{Either3, select, select3};
use embassy_sync::{
    blocking_mutex::{
        Mutex,
        raw::{CriticalSectionRawMutex as Cs, NoopRawMutex},
    },
    signal::Signal,
};
use embassy_time::{Delay, Duration, Instant, Timer, with_timeout};
use esp_hal::{
    Async,
    i2c::master::I2c,
    peripherals::{LPWR, USB_DEVICE},
    rtc_cntl::{WakeLock, sleep::LowPower},
};
use hand_board::charger::{Charger, Limits};
use hand_system::doze::{Face, Reasons, Tick};
use hand_trial::nap::{Count, Kind, MOST_SECS, Names, Nap, Stage, WORDS};

/// Other words for a test than for a person: what went wrong.
#[derive(Clone, Copy)]
pub enum Fault {
    I2c,
    Card,
    Lora,
    /// No fault: the mesh was heard.
    Packet,
}

#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut RECORD: [u32; WORDS] = [0; WORDS];

/// This start has a trial. What a record says does not matter for that.
static RUNS: AtomicBool = AtomicBool::new(false);
static UNPLUGGED: AtomicBool = AtomicBool::new(false);
/// The next sleep is one for the watchdog.
static STUCK: AtomicBool = AtomicBool::new(false);
static ASK: Signal<Cs, (Kind, u32)> = Signal::new();
static STOP: Signal<Cs, Stage> = Signal::new();
/// When the low-power counter says that the trial is long over.
static OVER_AT: Time = Time::new(u64::MAX);
/// When it went to sleep and when it woke, in microseconds.
static SLEPT_AT: Time = Time::new(0);
static WOKE_AT: Time = Time::new(0);

/// The end by the watchdog's trial if there is no watchdog.
const NOT_BITTEN: Duration = Duration::from_secs(120);
/// So long after the end somebody else ends it.
const OVERDUE_SECS: u64 = 30;
/// Until a computer that is there has found the device.
const FOUND: Duration = Duration::from_secs(20);
/// How often it looks at the charger, beside the guard.
const LOOK: Duration = Duration::from_secs(5);
/// The motion sensor speaks only so long after somebody has asked.
const ASK_MOTION: Duration = Duration::from_secs(2);

fn read() -> [u32; WORDS] {
    // SAFETY: plain words, and whoever writes them is in a critical section.
    critical_section::with(|_| unsafe { (&raw const RECORD).read_volatile() })
}

fn write(n: &Nap) {
    // SAFETY: as in `read`.
    critical_section::with(|_| unsafe { (&raw mut RECORD).write_volatile(n.0) });
}

/// Changes the record of the trial that runs now.
fn change(f: impl FnOnce(&mut Nap)) {
    if !RUNS.load(Ordering::Relaxed) {
        return;
    }
    critical_section::with(|_| {
        let mut n = Nap(read());
        f(&mut n);
        write(&n);
    });
}

fn us() -> u64 {
    Instant::now().as_micros()
}

pub fn runs() -> bool {
    RUNS.load(Ordering::Relaxed)
}

pub fn plays_unplugged() -> bool {
    UNPLUGGED.load(Ordering::Relaxed)
}

/// This firmware sleeps in a trial only, and is on the bus otherwise, also
/// where no computer is.
pub fn keeps_awake() -> bool {
    !plays_unplugged()
}

/// The trial should have ended long ago: nobody feeds the dog any more.
pub fn is_overdue() -> bool {
    let over = runs() && live::ticks() > OVER_AT.get();
    if over {
        change(|n| n.end(Stage::Overdue));
    }
    over
}

pub fn note(f: Fault) {
    let count = match f {
        Fault::I2c => Count::I2cFaults,
        Fault::Card => Count::CardFaults,
        Fault::Lora => Count::LoraFaults,
        Fault::Packet => Count::LoraPackets,
    };
    change(|n| n.add(count, 1));
}

/// The interface shows this time now, of a clock that was set then.
pub fn shown(unix_us: i64, set: i64) {
    static FACE: Mutex<Cs, Cell<Face>> = Mutex::new(Cell::new(Face::new()));
    let late = FACE.lock(|f| {
        let mut face = f.get();
        let late = face.shows(unix_us, set);
        f.set(face);
        late
    });
    if let Some(late) = late {
        change(|n| {
            n.add(Count::Minutes, 1);
            n.most(Count::MinuteLatestUs, u32::try_from(late).unwrap_or(u32::MAX));
        });
    }
}

pub fn turn(who: usize) {
    change(|n| n.turn(who));
}

/// The clock was put right by so much.
pub fn mended(us: i64) {
    let us = i32::try_from(us).unwrap_or(i32::MAX);
    change(|n| n.set(Count::Mended, n.get(Count::Mended).wrapping_add_signed(us)));
}

/// An alarm of the clock has rung that was due then.
pub fn rang(due: Instant) {
    let late = due.elapsed().as_micros();
    change(|n| {
        n.add(Count::Clock, 1);
        n.most(Count::ClockLatestUs, u32::try_from(late).unwrap_or(u32::MAX));
    });
}

/// The guard has told something else than the last time. It does that when it
/// had to put the limits back, but also for a fault or another state: whatever
/// it is, the trial is over.
pub fn charger_changed() {
    if runs() {
        change(|n| n.add(Count::ChargerNews, 1));
        STOP.signal(Stage::Charger);
    }
}

pub fn bus(back: bool) {
    change(|n| n.add(if back { Count::Back } else { Count::Left }, 1));
}

pub fn panel_was_busy() {
    change(|n| n.add(Count::PanelBusy, 1));
}

pub fn reasons(r: Reasons) {
    // At the end it is back on USB, which is no news.
    if plays_unplugged() {
        change(|n| n.set(Count::Reasons, n.get(Count::Reasons) | r.bits()));
    }
}

/// One measurement of the slow oscillator, and what is made of it.
pub fn compared(heard: Heard, now: Tick) {
    if COMPARES.load(Ordering::Relaxed) {
        match heard {
            Heard::Crystal(n) => println!("hand_doze compare crystal={n} {now:?}"),
            Heard::GaveUp => println!("hand_doze compare gave_up {now:?}"),
            Heard::Silent => println!("hand_doze compare silent {now:?}"),
        }
    }
    change(|n| {
        n.add(Count::Compared, 1);
        match (heard, now) {
            (_, Tick::New(t)) => n.compared(t),
            (Heard::Crystal(c), _) => {
                n.add(Count::Odd, 1);
                n.set(Count::OddCrystal, c);
            }
            (Heard::GaveUp, _) => n.add(Count::GaveUp, 1),
            (Heard::Silent, _) => n.add(Count::Silent, 1),
        }
    });
}

pub fn allowed() {
    change(|n| n.add(Count::Allowed, 1));
}

/// The console has asked for a comparison, awake and on USB.
static COMPARES: AtomicBool = AtomicBool::new(false);

pub fn wants_comparison() -> bool {
    COMPARES.load(Ordering::Relaxed)
}

/// How often a driver keeps the chip awake, and who. Awake and on USB this is
/// the same as in a trial.
pub async fn tell_locks() {
    let (looks, locked, by) = locks().await;
    println!("hand_doze locks looks={looks} locked={locked} by{}\nhand_done", Names(by));
    COMPARES.store(false, Ordering::Relaxed);
}

/// Looks for the locks of others for 100 ms: how often, with one, and whose.
async fn locks() -> (u32, u32, u32) {
    const LOOKS: u32 = 20;
    let (mut locked, mut by) = (0, 0);
    for _ in 0..LOOKS {
        if let Some(who) = doze::others() {
            locked += 1;
            by |= who;
        }
        Timer::after_millis(5).await;
    }
    (LOOKS, locked, by)
}

/// Before a sleep, with interrupts off and the other core parked.
pub fn sleeps() {
    if !runs() {
        return;
    }
    let now = us();
    SLEPT_AT.set(now);
    change(|n| n.sleeps(now.saturating_sub(WOKE_AT.get())));
    // Not while the panel has its voltages: it would keep them until the end.
    if STUCK.load(Ordering::Relaxed) && panel::is_resting() {
        // All timers of the firmware come too late now, also the one that
        // feeds the dog. If the dog sleeps as well, this one ends it.
        // SAFETY: nobody else puts this chip to sleep, and it is about to.
        let mut chip = LowPower::new(unsafe { LPWR::steal() });
        chip.set_wakeup_deadline(
            esp_hal::time::Instant::now() + esp_hal::time::Duration::from_micros(NOT_BITTEN.as_micros()),
        );
    }
}

/// And after it. The clock is right again.
pub fn wakes(sources: u32, pins: u64) {
    if !runs() {
        return;
    }
    let now = us();
    let slept = now.saturating_sub(SLEPT_AT.get());
    WOKE_AT.set(now);
    change(|n| n.wakes(slept, sources, pins));
    if STUCK.load(Ordering::Relaxed) && slept + 1_000_000 > NOT_BITTEN.as_micros() {
        STUCK.store(false, Ordering::Relaxed);
        STOP.signal(Stage::NotBitten);
    }
}

// ------------------------------------------------------------- the charger

static WANT_LIMITS: Signal<Cs, ()> = Signal::new();
static LIMITS: Signal<Cs, Option<Limits>> = Signal::new();

type Chip = Charger<I2cDevice<'static, NoopRawMutex, I2c<'static, Async>>, Delay>;

/// Looks at the charger for the trial. It only reads: the guard alone writes,
/// and has set its limits before this begins.
pub async fn watch_charger(bus: &'static charge::Bus) {
    let mut charger = Charger::new(I2cDevice::new(bus), Delay);
    after_a_restart(&mut charger).await;
    loop {
        WANT_LIMITS.wait().await;
        LIMITS.signal(charger.look().await.ok());
    }
}

async fn look() -> Option<Limits> {
    LIMITS.reset();
    WANT_LIMITS.signal(());
    with_timeout(Duration::from_secs(2), LIMITS.wait()).await.ok().flatten()
}

/// As it was before the trial, over a restart.
#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut BEFORE: [u32; 2] = [0; 2];

/// A short sum of the limits: enough to say "the same".
fn sum(l: &Limits) -> u32 {
    let mut s = 0x6c69_6d69u32;
    for b in l.bytes() {
        s = (s.rotate_left(5) ^ u32::from(*b)).wrapping_mul(0x0100_0193);
    }
    s
}

/// If a restart has ended the trial: what the charger is like. The guard comes
/// first in every start, so this shows that its limits are the same as before
/// the trial, not that they were never lost.
async fn after_a_restart(charger: &mut Chip) {
    let Some(mut n) = Nap::read(read()) else { return };
    if n.get(Count::After) != 0 {
        return;
    }
    let found = with_timeout(Duration::from_secs(1), charger.look()).await;
    // SAFETY: plain words, written before the trial only.
    let [was, not] = unsafe { (&raw const BEFORE).read_volatile() };
    n.set(
        Count::After,
        match found {
            Ok(Ok(l)) if was == !not && l.rests() && sum(&l) == was => 1,
            Ok(Ok(_)) => 2,
            _ => 3,
        },
    );
    write(&n);
}

// --------------------------------------------------------------- the trial

/// `doze` tells what the last trial came to, `doze clock` what time the device
/// has, for a computer that compares it, `doze compare` how the slow oscillator
/// and the locks are, without a sleep. The rest begins a trial.
pub fn command<'a>(mut words: impl Iterator<Item = &'a str>) {
    let kind = match (words.next(), words.next()) {
        (None, _) => return tell(),
        (Some("clock"), _) => {
            let (us, ticks) = critical_section::with(|_| (us(), live::ticks()));
            let period = LPWR::regs().store1().read().bits();
            // As the clock on the screen goes, which is put right after sleeping.
            let mended = doze::mended_us();
            let us = us.saturating_add_signed(mended);
            return println!("hand_doze clock us={us} mended={mended} ticks={ticks} period={period}\nhand_done");
        }
        (Some("compare"), _) => {
            COMPARES.store(true, Ordering::Relaxed);
            return doze::STIR.signal(());
        }
        (Some("stuck"), _) => Some((Kind::Stuck, NOT_BITTEN.as_secs() as u32 + 40)),
        (Some(n), what) => n.parse().ok().filter(|n| (10..=MOST_SECS).contains(n)).and_then(|n| match what {
            None => Some((Kind::Plain, n)),
            Some("motion") => Some((Kind::Motion, n)),
            Some(_) => None,
        }),
    };
    let Some(kind) = kind else {
        return println!("hand_error doze [SECONDS [motion] | stuck | clock | compare], 10 to {MOST_SECS} seconds");
    };
    match can() {
        Ok(()) => ASK.signal(kind),
        Err(why) => println!("hand_error {why}"),
    }
}

fn tell() {
    match Nap::read(read()) {
        // Line by line: nothing else runs while one leaves.
        Some(n) => {
            n.lines().for_each(|l| println!("{l}"));
            println!("hand_doze runs={}\nhand_done", runs());
        }
        None => println!("hand_doze no trial\nhand_done"),
    }
}

fn can() -> Result<(), &'static str> {
    charge::state()?;
    if runs() {
        Err("A trial runs")
    } else if trial::is_on() {
        Err("This firmware is on trial itself, wait")
    } else if Instant::now().as_secs() < 100 {
        Err("Too soon after the start, wait")
    } else if port::is_busy() || update::is_at_work() || card::is_formatting() {
        Err("Something else is at work")
    } else {
        Ok(())
    }
}

pub async fn run() {
    loop {
        let (kind, secs) = ASK.wait().await;
        let before = look().await;
        let Some(before) = before.filter(Limits::rests) else {
            println!("hand_error the charger does not rest");
            continue;
        };
        println!("hand_doze begins, {secs} s\nhand_ok");
        // For these lines to leave.
        Timer::after_millis(300).await;
        let was = sum(&before);
        // SAFETY: plain words, read after a restart only.
        unsafe { (&raw mut BEFORE).write_volatile([was, !was]) };
        begin(kind, secs);
        let end = Instant::now() + Duration::from_secs(secs.into());
        let why = match select(watch(end, before), alarms(end)).await {
            embassy_futures::select::Either::First(why) => why,
            embassy_futures::select::Either::Second(()) => Stage::Done,
        };
        finish(why, before).await;
    }
}

fn begin(kind: Kind, secs: u32) {
    let period = u64::from(LPWR::regs().store1().read().bits()).max(1);
    let all = (u64::from(secs) + OVERDUE_SECS) * 1_000_000;
    OVER_AT.set(live::ticks() + (all << 19) / period);
    write(&Nap::begin(kind, secs));
    STOP.reset();
    WOKE_AT.set(us());
    port::hush(true);
    RUNS.store(true, Ordering::Relaxed);
    STUCK.store(kind == Kind::Stuck, Ordering::Relaxed);
    UNPLUGGED.store(true, Ordering::Relaxed);
    doze::leave();
    input::offer(input::What::Live);
    doze::STIR.signal(());
}

/// Looks around until it is over.
async fn watch(end: Instant, before: Limits) -> Stage {
    let panel = panel::counts();
    let mut slept = 0;
    loop {
        turn(Turn::Looks as usize);
        let moves = Nap(read()).kind() == Some(Kind::Motion);
        if moves {
            crate::motion::watch();
        }
        let look = if moves { ASK_MOTION } else { LOOK };
        let next = (Instant::now() + look).min(end);
        match select3(Timer::at(end), STOP.wait(), Timer::at(next)).await {
            Either3::First(()) => return Stage::Done,
            Either3::Second(why) => return why,
            Either3::Third(()) => {}
        }
        let n = Nap(read());
        let now = panel::counts();
        let sleeps = n.get(Count::Sleeps);
        let held = sleeps == slept && n.get(Count::Reasons) == 0;
        slept = sleeps;
        change(|n| {
            n.set(Count::Refreshes, now[0].wrapping_sub(panel[0]));
            n.set(Count::Missed, now[1].wrapping_sub(panel[1]));
            n.set(Count::PanelFaults, now[2].wrapping_sub(panel[2]));
            n.add(Count::Held, if held { look.as_secs() as u32 } else { 0 });
        });
        if held {
            // It may sleep and does not. Who is it?
            let (looks, locked, by) = locks().await;
            change(|n| {
                n.add(Count::Looks, looks);
                n.add(Count::Locked, locked);
                n.set(Count::Holders, n.get(Count::Holders) | by);
            });
        }
        if !is_same(before).await {
            return Stage::Charger;
        }
    }
}

async fn is_same(before: Limits) -> bool {
    let found = look().await;
    change(|n| {
        n.add(Count::ChargerLooks, 1);
        match found {
            None => n.add(Count::ChargerSilent, 1),
            Some(l) if l != before => n.add(Count::ChargerWrong, 1),
            Some(_) => {}
        }
    });
    found.is_none_or(|l| l == before)
}

/// Times that a timer has to keep, near and far, one after the other.
async fn alarms(end: Instant) {
    const GAPS_MS: [u64; 8] = [700, 3_300, 40, 7_900, 1_100, 31_000, 250, 64_000];
    let mut at = Instant::now() + Duration::from_secs(1);
    for gap in GAPS_MS.into_iter().cycle() {
        if at + Duration::from_secs(1) >= end {
            break;
        }
        change(|n| n.add(Count::Planned, 1));
        Timer::at(at).await;
        turn(Turn::Alarms as usize);
        let (now, woke) = (us(), WOKE_AT.get());
        change(|n| {
            n.rang(now.cast_signed() - at.as_micros().cast_signed());
            // If it was this timer that woke it.
            if now.saturating_sub(woke) < 500_000 && woke + 5_000 > at.as_micros() {
                n.most(Count::LongestStepUs, (now - woke) as u32);
            }
        });
        at = at.max(Instant::now()) + Duration::from_millis(gap);
    }
    core::future::pending().await
}

async fn finish(why: Stage, before: Limits) {
    let awake = WakeLock::new();
    STUCK.store(false, Ordering::Relaxed);
    // The charger first of all.
    let found = look().await;
    let after = found.map_or(3, |l| if l == before { 1 } else { 2 });
    change(|n| {
        n.set(Count::After, after);
        n.end(why);
    });
    OVER_AT.set(u64::MAX);
    UNPLUGGED.store(false, Ordering::Relaxed);
    input::offer(input::What::Live);
    doze::STIR.signal(());
    // It comes back to the bus now, and once.
    let there = async { while !is_marked().await {} };
    let found = with_timeout(FOUND, there).await.is_ok();
    if !found {
        // The last thing of this trial, and nothing begins another one.
        change(|n| n.set(Count::Restarted, 1));
    }
    RUNS.store(false, Ordering::Relaxed);
    port::hush(false);
    drop(awake);
    if found {
        return println!("hand_doze over");
    }
    dog::mark();
    input::offer(input::What::Restart(How::Again));
    Timer::after_secs(4).await;
    // The next start opens it again, and the computer sees a new device.
    cable::close();
    _ = restart::go(How::Again).await;
}

/// A computer numbers each millisecond on the line.
async fn is_marked() -> bool {
    static LAST: Mutex<Cs, Cell<u16>> = Mutex::new(Cell::new(0));
    let number = || USB_DEVICE::regs().fram_num().read().sof_frame_index().bits();
    LAST.lock(|l| l.set(number()));
    Timer::after_millis(50).await;
    number() != LAST.lock(Cell::get)
}

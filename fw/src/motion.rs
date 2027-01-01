//! The motion sensor: steps, gravity for whoever looks at it, and a hand that
//! picks the device up.
//!
//! It is a small computer that keeps its program in memory. It has no switch of
//! its own on this board, so it loses it only with the battery's voltage; after
//! every restart of ours it is still at work and goes on counting. Only then is
//! the program loaded, in pieces of 64 bytes: keys and touch get the bus in
//! between, after 1.5 ms at most. It lies in the Rune image; with none, or an
//! older one, there is no motion sensor, and the page Sensors says so.
use crate::{
    awake::{Turn, turn},
    charge::Bus,
    light, rune,
};
use core::cell::Cell;
use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_futures::select::{Either3, select3};
use embassy_sync::{
    blocking_mutex::{
        Mutex,
        raw::{CriticalSectionRawMutex as Cs, NoopRawMutex},
    },
    signal::Signal,
};
use embassy_time::{Delay, Duration, Instant, Timer};
use esp_hal::{Async, gpio::Input, i2c::master::I2c};
use hand_apps::services::Device as _;
use hand_board::motion::{CHECK_MS, Event, Motion, Sensor};
use hand_system::{
    bare::Bare,
    motion::{Walk, When},
};

/// The start of the device is busy enough.
const QUIET: Duration = Duration::from_secs(4);
/// The sensor may keep steps for itself so long, unless somebody looks.
const STEPS_MS: u32 = 10_000;
/// Without anything to wait for, only to see that it still works.
const RARELY_MS: u64 = 60_000;
/// Somebody who looked at the numbers does not look any more.
const LOOKED: Duration = Duration::from_secs(3);
/// More often than the chart needs a value.
const HERTZ: f32 = 12.5;
/// So often it may fail in a row before it is left alone until the next start.
const TRIES: u32 = 3;

#[derive(Clone, Copy, Default, PartialEq)]
struct Wish {
    /// Somebody looks at the numbers.
    watched: bool,
    /// Light it when it is picked up.
    raise: bool,
}

#[derive(Clone, Copy, Default)]
struct Seen {
    works: bool,
    /// It counts from 0, as it has a new program.
    fresh: bool,
    steps: Option<u32>,
    g: Option<([i16; 3], Instant)>,
    /// Which edge is up, as the sensor numbers them.
    turn: Option<u8>,
    /// The Rune image has no program for it.
    lacks: bool,
    /// For the bench: whether it had to be given its program, and how many
    /// milliseconds its start took.
    began: Option<(bool, u32)>,
}

#[derive(Clone, Copy)]
struct State {
    /// When somebody last looked at the numbers.
    asked: Option<Instant>,
    raise: bool,
    /// What the interface has not fetched yet, and all there was.
    seen: Seen,
    all: Seen,
}

impl State {
    fn wish(&self) -> Wish {
        Wish { watched: self.asked.is_some_and(|t| t.elapsed() < LOOKED), raise: self.raise }
    }
}

const NOTHING: Seen = Seen { works: false, fresh: false, steps: None, g: None, turn: None, lacks: false, began: None };
static STATE: Mutex<Cs, Cell<State>> =
    Mutex::new(Cell::new(State { asked: None, raise: false, seen: NOTHING, all: NOTHING }));
static NEWS: Signal<Cs, ()> = Signal::new();

fn change<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.lock(|s| {
        let mut v = s.get();
        let t = f(&mut v);
        s.set(v);
        t
    })
}

/// The steps of the day, over a restart.
#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut WALK: [u32; Walk::WORDS] = [0; Walk::WORDS];

/// Once, before the interface runs.
pub fn remember(rest: &mut Bare) {
    // SAFETY: only the interface comes here, and it does not run yet.
    let words = unsafe { (&raw const WALK).read() };
    rest.motion.walk = Walk::from_words(&words).unwrap_or_default();
}

/// For the bench: looks, and tells what the sensor says.
pub async fn show() {
    change(|s| s.asked = Some(Instant::now()));
    NEWS.signal(());
    Timer::after_millis(500).await;
    let s = STATE.lock(Cell::get);
    let g = s.all.g.map(|(g, at)| (g, at.elapsed().as_millis()));
    let (loaded, ms) = s.all.began.unzip();
    println!(
        "hand_motion loaded={loaded:?} ms={ms:?} works={} g,ms={g:?} turn={:?} steps={:?}",
        s.seen.works, s.all.turn, s.all.steps
    );
}

/// For a trial of sleeping: it speaks all the time, for some seconds.
#[cfg(feature = "doze-trial")]
pub fn watch() {
    change(|s| s.asked = Some(Instant::now()));
    NEWS.signal(());
}

/// Trades news with the services. Only the interface calls it.
pub fn trade(rest: &mut Bare, raise: bool) {
    let asked = rest.motion.take_asked();
    let (seen, news) = change(|s| {
        let before = s.wish();
        s.raise = raise;
        if asked {
            s.asked = Some(Instant::now());
        }
        let news = s.wish() != before;
        let seen = s.seen;
        (s.seen.fresh, s.seen.steps, s.seen.g) = (false, None, None);
        (seen, news)
    });
    if news {
        NEWS.signal(());
    }
    (rest.motion.works, rest.motion.lacks) = (seen.works, seen.lacks);
    if let Some((g, at)) = seen.g {
        rest.motion.feel(g, at.as_millis());
    }
    let when = rest.knows_time.then(|| {
        let m = rest.now().moment();
        When { day: m.day, minute: m.minute }
    });
    let before = rest.motion.walk;
    rest.motion.walk.at(when);
    if seen.fresh {
        rest.motion.walk.begin();
    }
    if let Some(n) = seen.steps {
        rest.motion.walk.count(n, when);
    }
    if rest.motion.walk != before {
        // SAFETY: nobody else writes here, and it is read at the start only.
        unsafe { (&raw mut WALK).write(rest.motion.walk.to_words()) };
    }
}

type Chip = Motion<I2cDevice<'static, NoopRawMutex, I2c<'static, Async>>, Delay>;
type Fault =
    hand_board::Error<<I2cDevice<'static, NoopRawMutex, I2c<'static, Async>> as embedded_hal::i2c::ErrorType>::Error>;

/// For [`crate::memory::far`]: it is slow, and what it keeps lies in PSRAM.
pub async fn run(bus: &'static Bus, mut line: Input<'static>) {
    Timer::after(QUIET).await;
    let mut chip = Motion::new(I2cDevice::new(bus), Delay);
    let mut left = TRIES;
    while left > 0 {
        let began = Instant::now();
        let end = match begin(&mut chip).await {
            Ok(()) => work(&mut chip, &mut line).await,
            Err(e) => e,
        };
        change(|s| s.seen.works = false);
        println!("hand_motion {end:?}");
        // One that worked for long begins with all its tries again.
        left = if began.elapsed() > Duration::from_secs(600) { TRIES } else { left - 1 };
        Timer::after_secs(5).await;
    }
}

async fn begin(chip: &mut Chip) -> Result<(), Fault> {
    let start = Instant::now();
    let there = chip.resume().await?;
    if !there {
        let program = rune::sensor();
        change(|s| s.seen.lacks = program.is_none());
        let Some(program) = program else {
            println!("hand_motion the Rune image has no program for it");
            return Err(hand_board::Error::Refused);
        };
        let len = program.left;
        chip.boot(program, len).await?;
        change(|s| s.seen.fresh = true);
    }
    let all = chip.sensors().await?;
    let ms = start.elapsed().as_millis() as u32;
    change(|s| s.all.began = Some((!there, ms)));
    println!(
        "hand_motion loaded={} ms={ms} steps={} raise={}",
        !there,
        all.has(Sensor::StepsQuiet),
        all.has(Sensor::PickUp)
    );
    chip.enable(Sensor::StepsQuiet, 12.5, STEPS_MS).await
}

/// Until something goes wrong.
async fn work(chip: &mut Chip, line: &mut Input<'static>) -> Fault {
    let mut now = None;
    let (mut first, began) = (true, Instant::now());
    loop {
        // A first look at g, so that there are numbers when somebody asks.
        let mut wish = STATE.lock(Cell::get).wish();
        wish.watched |= first && began.elapsed() < LOOKED;
        if now != Some(wish) {
            if let Err(e) = follow(chip, now, wish).await {
                return e;
            }
            now = Some(wish);
        }
        // The line has 1.8 V where the chip wants 2.5: it may not be seen.
        let check = async {
            match wish {
                _ if wish == Wish::default() => crate::awake::round(RARELY_MS).await,
                Wish { watched: true, .. } => Timer::after_millis(u64::from(CHECK_MS) / 10).await,
                _ => Timer::after_millis(CHECK_MS.into()).await,
            }
        };
        let by_line = matches!(select3(line.wait_for_high(), check, NEWS.wait()).await, Either3::First(()));
        turn(Turn::Motion);
        let mut raised = false;
        let done = chip
            .service(|e| match e {
                Event::Acceleration(g) => {
                    first = false;
                    let g = Some((g, Instant::now()));
                    change(|s| (s.seen.g, s.all.g) = (g, g));
                }
                Event::Steps(n) => change(|s| (s.seen.steps, s.all.steps) = (Some(n), Some(n))),
                Event::Orientation(n) => change(|s| s.all.turn = Some(n)),
                Event::Seen(Sensor::PickUp) => raised = true,
                _ => {}
            })
            .await;
        if let Err(e) = done {
            return e;
        }
        change(|s| s.seen.works = true);
        if raised {
            println!("hand_motion picked up, line={by_line}");
            light::stir();
            // It tells it once.
            if let Err(e) = chip.enable(Sensor::PickUp, HERTZ, 0).await {
                return e;
            }
        }
        // A line that stays up must not keep the processor.
        if by_line {
            Timer::after_millis(5).await;
        }
    }
}

/// Switches what has changed.
async fn follow(chip: &mut Chip, before: Option<Wish>, wish: Wish) -> Result<(), Fault> {
    // After a restart of ours it still does what it was told before.
    if before.is_none_or(|b| b.watched != wish.watched) {
        for sensor in [Sensor::Acceleration, Sensor::Orientation] {
            match wish.watched {
                true => chip.enable(sensor, HERTZ, 0).await?,
                false => chip.disable(sensor).await?,
            }
        }
        // Whoever looks wants to see each step.
        let late = if wish.watched { 0 } else { STEPS_MS };
        chip.enable(Sensor::StepsQuiet, HERTZ, late).await?;
    }
    if before.is_none_or(|b| b.raise != wish.raise) {
        match wish.raise {
            true => chip.enable(Sensor::PickUp, HERTZ, 0).await?,
            false => chip.disable(Sensor::PickUp).await?,
        }
    }
    Ok(())
}

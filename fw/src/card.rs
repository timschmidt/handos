//! The SD card. One that is locked, or that does not look at check sums, is only
//! read, and the file system is told so.
//!
//! Four threads share the work. That of the hardware owns the bus, brings
//! single sectors and takes them: [`run`]. The network's keeps the file system, looks for
//! maps and draws them ([`desk`]), and makes pictures ([`darkroom`]). The
//! interface lets the services have the file system for one short step at a
//! time: [`Desk`]. The player's reads ahead: [`crate::music`].
//!
//! No pin tells whether there is a card: the socket's contact goes to the modem only (schematic of V1.1, page 6). So
//! [`run`] asks, as long as somebody uses the device. Each start of a card has a number, and whoever wants sectors says
//! which start it means: what was read from one card cannot get onto the next.
use crate::{
    dice, flash, input, memory, mic, music, nap, net, panel, put as sent, spi,
    system::{self, System},
    trial, ui, update,
};
use core::{
    cell::{Cell, RefCell},
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};
use embassy_futures::{
    block_on,
    join::join,
    select::{Either4, select4},
};
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs},
    mutex::{Mutex as Shared, MutexGuard},
    signal::Signal,
};
use embassy_time::{Duration, Instant, Timer};
use esp_hal::gpio::Output;
#[cfg(feature = "card-reader")]
use hand_apps::services::{Back, Health};
use hand_apps::{Notice, Slot, services::Action};
use hand_board::card::{Away, Card, Error, Info, READ_KHZ, SECTOR, START_KHZ, STORE_MS, WAKE_MS, Waits};
use hand_fs::{BlockDevice, CacheSlot, DirEntry, File, MountOptions, OpenMode, Sector, Volume};
#[cfg(feature = "card-reader")]
use hand_system::lend;
use hand_system::{
    Work, backup,
    care::{self, NotFormatted},
    fetch, gallery, map,
    put::{self, Cards},
    tiles, updates,
};
use hand_ui::Str;
use hand_update::{Ask, Done, Old};

type Spi = esp_hal::spi::Error;

/// The card and the bus it hangs on, which it holds for 2 ms at most as long as
/// the card answers in time, so that the display never waits long.
pub struct Reader {
    bus: &'static spi::Bus,
    card: Card<Output<'static>>,
    /// This card does not like several sectors in one transfer.
    single: bool,
    /// So many of the sectors in work are there, and nothing more came since then.
    sent: usize,
    since: Instant,
    /// The longest that a card was busy.
    longest: Duration,
    /// The first and the last of so many. Nobody hears what is printed while a session with a computer has the port,
    /// so `card` tells them afterwards.
    faults: [Option<Fault>; 2],
    count: u32,
}

/// What went wrong with the card.
#[derive(Clone, Copy)]
struct Fault {
    when: Instant,
    /// Reading, sending, storing, or the look whether it is there.
    what: &'static str,
    first: u32,
    count: usize,
    sent: usize,
    busy: Duration,
    /// `None`: it is not the same any more.
    error: Option<Error<Spi>>,
    /// See [`Card::trace`].
    trace: (u8, u8, Waits),
}

/// After so long nothing more begins on the bus: one more sector takes 0.25 ms.
const HOLD: Duration = Duration::from_micros(1500);
/// Twice what a card may take to find a sector.
const LATE: Duration = Duration::from_millis(200);
/// The same for its name after it was let go of, which comes at once.
const BRIEF: Duration = Duration::from_micros(500);
/// How often to ask whether something is stored.
const ASK: Duration = Duration::from_micros(200);

impl Reader {
    /// Call it before the display uses the bus.
    pub async fn new(bus: &'static spi::Bus, select: Output<'static>) -> Self {
        let mut card = Card::new(select);
        let b = &mut *spi::take(bus).await;
        let _ = b.apply_config(&spi::config(START_KHZ));
        let _ = card.quiet(b).await;
        let _ = b.apply_config(&spi::config(spi::FAST_KHZ));
        Self {
            bus,
            card,
            single: false,
            sent: 0,
            since: Instant::now(),
            longest: Duration::MIN,
            faults: [None; 2],
            count: 0,
        }
    }

    /// Before anything else is done with the card.
    fn note(&mut self, what: &'static str, first: u32, count: usize, error: Option<Error<Spi>>) {
        let (sent, busy, trace) = (self.sent, self.since.elapsed(), self.card.trace());
        let fault = Some(Fault { when: Instant::now(), what, first, count, sent, busy, error, trace });
        self.count += 1;
        nap::note(nap::Fault::Card);
        self.faults[usize::from(self.faults[0].is_some())] = fault;
    }

    /// For the console.
    fn tell(&self) {
        println!("hand_card faults={} longest_busy_ms={}", self.count, self.longest.as_millis());
        for f in self.faults.iter().flatten() {
            let Fault { what, first, count, sent, error, .. } = f;
            let (command, answer, waits) = f.trace;
            println!(
                "hand_card fault at_ms={} {what} sector={first} count={count} sent={sent} {error:?} \
                 command={command} answer={answer:#04x} card_waits={waits:?} since_ms={}",
                f.when.as_millis(),
                f.busy.as_millis()
            );
        }
    }

    /// Without a card this takes the bus for 3 ms; with one it is free most of
    /// the time.
    async fn start(&mut self) -> Result<Info, Error<Spi>> {
        self.single = false;
        let mut start = Instant::now();
        let modern = loop {
            let result = {
                let b = &mut *spi::take(self.bus).await;
                let _ = b.apply_config(&spi::config(START_KHZ));
                let result = self.card.begin(b).await;
                let _ = b.apply_config(&spi::config(spi::FAST_KHZ));
                result
            };
            match result {
                // It may still store something of before a restart.
                Err(Error::Busy) if start.elapsed() < Duration::from_millis(WAKE_MS as u64) => {
                    Timer::after_millis(10).await;
                }
                other => break other?,
            }
        };
        start = Instant::now();
        loop {
            {
                let b = &mut *spi::take(self.bus).await;
                let _ = b.apply_config(&spi::config(START_KHZ));
                let result = match self.card.ready(b, modern).await {
                    Ok(false) => None,
                    Ok(true) => {
                        let _ = b.apply_config(&spi::config_for_card(READ_KHZ));
                        Some(self.card.describe(b, modern).await)
                    }
                    Err(e) => Some(Err(e)),
                };
                let _ = b.apply_config(&spi::config(spi::FAST_KHZ));
                if let Some(result) = result {
                    return result;
                }
            }
            if start.elapsed() > Duration::from_millis(WAKE_MS as u64) {
                return Err(Error::Timeout);
            }
            Timer::after_millis(10).await;
        }
    }

    /// Whether the card is there as it was started. The bus is taken for
    /// 0.2 ms.
    async fn is_same(&mut self) -> bool {
        let (begin, mut tries) = (Instant::now(), 0);
        while tries < TRIES {
            let start = Instant::now();
            let result = {
                let b = &mut *spi::take(self.bus).await;
                let _ = b.apply_config(&spi::config_for_card(READ_KHZ));
                let result = self.card.is_same(b, || start.elapsed() > LATE).await;
                let _ = b.apply_config(&spi::config(spi::FAST_KHZ));
                result
            };
            if result == Err(Error::Busy) && patience(begin).await.is_ok() {
                continue;
            }
            tries += 1;
            if result != Ok(true) {
                self.since = start;
                self.note("look", 0, 0, result.err());
            }
            match result {
                Ok(same) => return same,
                // It was spoiled on its way.
                Err(Error::Damaged) => {}
                Err(_) => return false,
            }
        }
        false
    }

    /// Whether the card that was let go of was taken out. The bus is taken for
    /// 0.2 ms, and for [`BRIEF`] and one ms more at most, whatever it answers.
    async fn is_out(&mut self) -> Result<bool, Error<Spi>> {
        let b = &mut *spi::take(self.bus).await;
        let start = Instant::now();
        let _ = b.apply_config(&spi::config_for_card(READ_KHZ));
        let result = self.card.is_out(b, || start.elapsed() > BRIEF).await;
        let _ = b.apply_config(&spi::config(spi::FAST_KHZ));
        result
    }

    async fn read(&mut self, first: u32, out: &mut [Sector]) -> Result<(), Error<Spi>> {
        let (mut done, mut tries) = (0, 0);
        (self.sent, self.since) = (0, Instant::now());
        while done < out.len() {
            if self.sent != done {
                (self.sent, self.since) = (done, Instant::now());
            }
            let result = {
                let b = &mut *spi::take(self.bus).await;
                let _ = b.apply_config(&spi::config_for_card(READ_KHZ));
                let start = Instant::now();
                let late = || start.elapsed() > LATE;
                let (at, rest) = (first + done as u32, &mut out[done..]);
                let result = if self.single {
                    self.card.read(b, at, &mut rest[0], late).await.map(|()| 1)
                } else {
                    self.card.read_many(b, at, rest, late, || start.elapsed() > HOLD).await
                };
                let _ = b.apply_config(&spi::config(spi::FAST_KHZ));
                result
            };
            match result {
                Ok(n) => (done, tries) = (done + n, 0),
                Err(Error::Busy) if patience(self.since).await.is_ok() => {}
                Err(e) => {
                    self.note("read", first, out.len(), Some(e));
                    match may_go_on(e, &mut tries) {
                        Err(Error::Refused(..) | Error::Damaged) if !self.single => {
                            println!("hand_card {e:?}: from now on sector by sector");
                            (self.single, tries) = (true, 0);
                        }
                        other => other?,
                    }
                }
            }
        }
        Ok(())
    }

    async fn write(&mut self, first: u32, data: &[Sector]) -> Result<(), Error<Spi>> {
        for (at, sector) in (first..).zip(data) {
            let mut tries = 0;
            loop {
                (self.sent, self.since) = (0, Instant::now());
                let mut sent = {
                    let b = &mut *spi::take(self.bus).await;
                    let _ = b.apply_config(&spi::config_for_card(READ_KHZ));
                    let sent = self.card.write(b, at, sector).await;
                    let _ = b.apply_config(&spi::config(spi::FAST_KHZ));
                    sent
                };
                if let Err(e) = sent {
                    self.note("send", at, 1, Some(e));
                }
                // Also after an error the card may be busy, and what it says
                // then is about the sector before.
                let stored = self.stored().await;
                if let Err(e) = stored {
                    self.note("store", at, 1, Some(e));
                } else if matches!(sent, Err(Error::Missing | Error::Busy)) {
                    // It is there and done now, or only an answer got lost.
                    sent = Err(Error::Refused(0, LOST));
                }
                match sent.and(stored) {
                    Ok(()) => break,
                    Err(e) => may_go_on(e, &mut tries)?,
                }
            }
        }
        Ok(())
    }

    /// Waits until the card has stored what it got.
    async fn stored(&mut self) -> Result<(), Error<Spi>> {
        self.since = Instant::now();
        loop {
            let stored = {
                let b = &mut *spi::take(self.bus).await;
                let _ = b.apply_config(&spi::config_for_card(READ_KHZ));
                let stored = self.card.stored(b).await;
                let _ = b.apply_config(&spi::config(spi::FAST_KHZ));
                stored?
            };
            self.longest = self.longest.max(self.since.elapsed());
            if stored {
                return Ok(());
            }
            patience(self.since).await?;
        }
    }
}

/// Waits a little for a card that has been busy since `start`, but not for
/// ever: 3 s. A card may take [`STORE_MS`], but some take longer when they
/// tidy up, and one that is given up has lost what it was to store.
async fn patience(start: Instant) -> Result<(), Error<Spi>> {
    if start.elapsed() > Duration::from_millis(6 * STORE_MS as u64) {
        return Err(Error::Timeout);
    }
    Timer::after(ASK).await;
    Ok(())
}

/// After this error the same is tried again, or it is passed on.
fn may_go_on(e: Error<Spi>, tries: &mut u32) -> Result<(), Error<Spi>> {
    *tries += 1;
    match e {
        // It was spoiled on its way, or its answer was.
        Error::Damaged | Error::Refused(_, LOST) if *tries < TRIES => Ok(()),
        _ => Err(e),
    }
}

/// So often a sector is sent, if it does not arrive whole.
const TRIES: u32 = 3;
/// Instead of an answer: the line as it is when nobody speaks.
const LOST: u8 = 0xFF;

pub enum Want {
    /// Start the card anew and, for a number above 0, measure the time to read
    /// so many sectors.
    Look(u32),
    /// The owner takes it out. It is not started again before it was away, or
    /// before [`Want::Look`].
    LetGo,
}
pub static LOOK: Signal<Cs, Want> = Signal::new();

/// Somebody begins to use the device again. A card may have come or gone.
pub static USED: Signal<Cs, ()> = Signal::new();
/// How often to look for a card, and whether it is still there, for so long
/// after [`USED`]. Whoever puts one in looks at the screen.
const EVERY: Duration = Duration::from_secs(3);
const USE: Duration = Duration::from_secs(120);
/// A card that answers but does not work is tried again after this.
const REST: Duration = Duration::from_secs(30);
/// After a card that was let go of may have been taken out it is asked again,
/// two times.
const AGAIN: Duration = Duration::from_millis(500);
/// Then it is asked again if the display had something to do.
const LATER: Duration = Duration::from_millis(200);
/// What was not used for so long is looked at before it is written.
const TRUSTED: Duration = Duration::from_millis(100);

/// So many sectors are brought or taken in one go.
const PIECE: usize = 16;

/// One wish for sectors, to read or to write them, and its answer. Whoever gives up waiting must not
/// take an old answer for a new one, so each has a number.
struct Slip {
    serial: u32,
    first: u32,
    count: usize,
    write: bool,
    /// The number of the start that it means: see [`Found`].
    card: u32,
    result: Option<Result<(), Failed>>,
    /// In PSRAM. Whoever fills it, empties it or works with it takes it out
    /// for so long: nothing may be copied while the lock keeps out interrupts.
    data: Option<&'static mut [Sector; PIECE]>,
}
static SLIP: Mutex<Cs, RefCell<Slip>> =
    Mutex::new(RefCell::new(Slip { serial: 0, first: 0, count: 0, write: false, card: 0, result: None, data: None }));
static ASKED: Signal<Cs, ()> = Signal::new();
static BROUGHT: Signal<Cs, ()> = Signal::new();
/// What is in the slot now.
#[derive(Clone, Copy)]
enum Found {
    Nothing,
    /// It answers, but does not work.
    Broken,
    /// It is busy for ever, and nothing but a loss of power helps.
    Stuck,
    /// It was started; each start has another number.
    Card(u32, Info),
}
static FOUND: Signal<Cs, Found> = Signal::new();

/// After so many failures without a success in between a card that is still
/// there is given up for [`REST`]. Each may have taken 0.2 s, or some seconds to write.
const GIVE_UP: u32 = 8;

/// The part of the hardware's thread.
#[embassy_executor::task]
pub async fn run(mut reader: Reader) {
    // The number of the card that is there.
    let (mut card, mut starts) = (None, 0);
    let (mut failed, mut wanted) = (0, 0);
    // When it was last known to be there, or not to be. When to try again one
    // that does not work, and until when somebody uses the device.
    let (mut seen, mut again, mut used) = (Instant::now(), Instant::MIN, Instant::now() + USE);
    // The interface was told of one that does not work.
    let mut broken = false;
    // The card in the slot was let go of.
    let mut away: Option<Away> = None;
    // Somebody waits for the answer: at the start, and on the console.
    let mut asked = true;
    loop {
        if card.is_none() && away.is_none() && Instant::now() >= again {
            let start = Instant::now();
            let result = reader.start().await;
            seen = Instant::now();
            match result {
                Ok(info) => {
                    println!("hand_card {} MB {info:?} ready_ms={}", info.sectors / 2048, start.elapsed().as_millis());
                    speed(&mut reader, wanted.min(info.sectors)).await;
                    (starts, failed, broken) = (starts + 1, 0, false);
                    card = Some(starts);
                    FOUND.signal(Found::Card(starts, info));
                }
                Err(e) => {
                    let before = core::mem::replace(&mut broken, e != Error::Missing);
                    if asked || broken {
                        println!("hand_card {e:?} after_ms={}", start.elapsed().as_millis());
                    }
                    if asked || broken != before {
                        FOUND.signal(match e {
                            Error::Missing => Found::Nothing,
                            Error::Busy => Found::Stuck,
                            _ => Found::Broken,
                        });
                    }
                    if broken {
                        again = seen + REST;
                    }
                }
            }
            if asked {
                reader.tell();
                println!("hand_card done");
            }
            (asked, wanted) = (false, 0);
        }
        let next = if seen < used { seen + EVERY } else { Instant::MAX };
        // Of what comes at the same time, the sectors are first.
        let is_there = match select4(ASKED.wait(), LOOK.wait(), USED.wait(), Timer::at(next)).await {
            Either4::First(()) => match carry(&mut reader, card, seen.elapsed() > TRUSTED).await {
                Some(true) => {
                    (failed, seen) = (0, Instant::now());
                    true
                }
                None => card.is_some(),
                Some(false) => {
                    failed += 1;
                    let is_there = reader.is_same().await;
                    seen = Instant::now();
                    if is_there && failed == GIVE_UP {
                        println!("hand_error card given up");
                        again = seen + REST;
                    }
                    is_there && failed < GIVE_UP
                }
            },
            Either4::Second(Want::Look(n)) => {
                (wanted, asked, again, away) = (n, true, Instant::MIN, None);
                false
            }
            Either4::Second(Want::LetGo) => {
                // If it went a moment before, that was told already.
                away = card.take().map(|_| Away::default());
                seen = Instant::now();
                continue;
            }
            Either4::Third(()) => {
                used = Instant::now() + USE;
                continue;
            }
            Either4::Fourth(()) if away.is_some() => {
                // Nobody is in a hurry here, and the display is.
                let rest = if panel::is_resting() {
                    let answer = reader.is_out().await;
                    if away.as_mut().is_some_and(|a| a.hears(answer)) {
                        println!("hand_card taken out");
                        away = None;
                        FOUND.signal(Found::Nothing);
                    }
                    if away.as_ref().is_some_and(Away::is_near) { AGAIN } else { EVERY }
                } else {
                    LATER
                };
                seen = Instant::now() + rest - EVERY;
                continue;
            }
            Either4::Fourth(()) => {
                let is_there = card.is_some() && reader.is_same().await;
                seen = Instant::now();
                is_there
            }
        };
        if !is_there && card.take().is_some() {
            println!("hand_card gone");
            broken = failed >= GIVE_UP;
            FOUND.signal(if broken { Found::Broken } else { Found::Nothing });
        }
    }
}

/// Does what the slip asks for. Whether the card could; `None` if it was not
/// asked, because the slip means another one than `card`. `look` before
/// anything is written.
async fn carry(reader: &mut Reader, card: Option<u32>, look: bool) -> Option<bool> {
    let (serial, first, count, write, means) = SLIP.lock(|s| {
        let s = s.borrow();
        (s.serial, s.first, s.count, s.write, s.card)
    });
    let is_ours = card == Some(means);
    let mut result = Err(Failed);
    if is_ours && let Some(data) = SLIP.lock(|s| s.borrow_mut().data.take()) {
        let part = &mut data[..count];
        let done = if !write {
            reader.read(first, part).await
        } else if look && !reader.is_same().await {
            Err(Error::Missing)
        } else {
            reader.write(first, part).await
        };
        SLIP.lock(|s| s.borrow_mut().data = Some(data));
        result = done.map_err(|e| {
            println!("hand_error card write={write} {e:?}");
            Failed
        });
    }
    SLIP.lock(|s| {
        let s = &mut *s.borrow_mut();
        if s.serial == serial {
            s.result = Some(result);
        }
    });
    BROUGHT.signal(());
    is_ours.then_some(result.is_ok())
}

/// Reads this many sectors in pieces and prints how long that takes.
async fn speed(reader: &mut Reader, sectors: u32) {
    if sectors == 0 {
        return;
    }
    let data = SLIP.lock(|s| {
        let s = &mut *s.borrow_mut();
        // Whoever has not fetched the last answer must not find these sectors.
        s.result = s.result.map(|_| Err(Failed));
        s.data.take()
    });
    let Some(data) = data else { return };
    let (start, mut worst, mut at) = (Instant::now(), 0, 0);
    while at < sectors {
        let n = (sectors - at).min(PIECE as u32);
        let one = Instant::now();
        if let Err(e) = reader.read(at, &mut data[..n as usize]).await {
            println!("hand_card sector {at}: {e:?}");
            break;
        }
        worst = worst.max(one.elapsed().as_micros());
        at += n;
    }
    SLIP.lock(|s| s.borrow_mut().data = Some(data));
    BROUGHT.signal(());
    let us = start.elapsed().as_micros().max(1);
    let single = reader.single;
    println!("hand_card read_kB_s={} worst_{PIECE}_us={worst} single={single}", u64::from(at) * 512_000 / us);
}

/// The card could not do it, or may not.
#[derive(Clone, Copy, Debug)]
pub struct Failed;

/// The card as other threads see it. There is one, inside [`FILES`].
pub struct Far {
    sectors: u32,
    /// See [`Found`].
    card: u32,
}

impl Far {
    /// Puts one wish on the slip and waits for the answer: `data` is to be
    /// written.
    async fn ask(&mut self, first: u32, count: usize, data: Option<&[Sector]>) -> Result<(), Failed> {
        if Instant::now() > STEP_ENDS.lock(Cell::get) {
            println!("hand_error card too slow");
            return Err(Failed);
        }
        // It is away while the last wish is worked at, which nobody waits for
        // any more.
        let to = loop {
            match SLIP.lock(|s| s.borrow_mut().data.take()) {
                Some(to) => break to,
                None => BROUGHT.wait().await,
            }
        };
        if let Some(from) = data {
            to[..count].copy_from_slice(from);
        }
        let serial = SLIP.lock(|s| {
            let s = &mut *s.borrow_mut();
            s.serial = s.serial.wrapping_add(1);
            (s.first, s.count, s.write, s.card, s.result) = (first, count, data.is_some(), self.card, None);
            s.data = Some(to);
            s.serial
        });
        ASKED.signal(());
        loop {
            BROUGHT.wait().await;
            if let Some(result) = SLIP.lock(|s| s.borrow().result.filter(|_| s.borrow().serial == serial)) {
                return result;
            }
        }
    }
}

/// A step of the interface ends with an error when it has taken so long: a
/// slow or dying card must not look like an interface that hangs, for which
/// the whole device would be started anew ([`crate::dog`]). What has begun
/// then still takes some seconds at most: a card that is silent for 3 s
/// gets no more sectors.
const STEP: Duration = Duration::from_secs(5);
/// When the present step ends. Whoever has [`FILES`] sets it.
static STEP_ENDS: Mutex<Cs, Cell<Instant>> = Mutex::new(Cell::new(Instant::MAX));

/// Sets the end for as long as `f` runs.
// Each in a frame of its own: three of them in one took 18 of the 36 KB that
// the interface has.
#[inline(never)]
fn in_time<T>(f: impl FnOnce() -> T) -> T {
    let _due = Due::after(STEP);
    f()
}

/// There is an end as long as this is there.
pub struct Due;

impl Due {
    fn after(time: Duration) -> Self {
        STEP_ENDS.lock(|e| e.set(Instant::now() + time));
        Self
    }

    /// For the other threads that have [`FILES`]. The interface goes on without the card, but not for long.
    pub fn soon() -> Self {
        Self::after(STEP * 2)
    }
}

impl Drop for Due {
    fn drop(&mut self) {
        STEP_ENDS.lock(|e| e.set(Instant::MAX));
    }
}

impl BlockDevice for Far {
    type Error = Failed;

    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), Failed> {
        for (i, part) in buf.chunks_mut(PIECE).enumerate() {
            self.ask(lba + (i * PIECE) as u32, part.len(), None).await?;
            // Nobody else asks before we do so again, but see `speed`.
            let from = SLIP.lock(|s| {
                let s = &mut *s.borrow_mut();
                s.result.and_then(|r| r.ok()).and_then(|()| s.data.take())
            });
            let from = from.ok_or(Failed)?;
            part.copy_from_slice(&from[..part.len()]);
            SLIP.lock(|s| s.borrow_mut().data = Some(from));
        }
        Ok(())
    }

    /// Each sector is stored when this is over, so there is nothing to do for
    /// `sync`.
    async fn write(&mut self, lba: u32, buf: &[Sector]) -> Result<(), Failed> {
        for (i, part) in buf.chunks(PIECE).enumerate() {
            self.ask(lba + (i * PIECE) as u32, part.len(), Some(part)).await?;
        }
        Ok(())
    }

    fn sector_count(&self) -> u32 {
        self.sectors
    }
}

pub type Files = Volume<'static, Far>;
pub static FILES: Shared<Cs, Option<Files>> = Shared::new(None);
/// Counts up when another card is there, or none.
pub static MOUNTED: AtomicU32 = AtomicU32::new(0);

/// The interface found the files in use. It does not wait for them but comes
/// again, and might never hit upon the moment when the player lets them go.
static ASKS: AtomicBool = AtomicBool::new(false);

/// For the player, between two steps: lets the interface have its turn.
pub async fn give_way() {
    for _ in 0..15 {
        if !ASKS.load(Ordering::Relaxed) {
            return;
        }
        Timer::after_millis(2).await;
    }
    // It does not come any more: something else keeps it busy.
    ASKS.store(false, Ordering::Relaxed);
}

/// The card for somebody who comes again and again, as long as it is the one of
/// the first time, or the one with this number: what is open on it means
/// nothing on another one.
#[derive(Default)]
pub struct Lent(Option<u32>);

impl Cards for Lent {
    type Device = Far;

    async fn with<T>(
        &mut self,
        f: impl AsyncFnOnce(&mut Volume<'_, Far>) -> Result<T, put::Failed>,
    ) -> Result<T, put::Failed> {
        give_way().await;
        let mut files = FILES.lock().await;
        let now = MOUNTED.load(Ordering::Relaxed);
        if *self.0.get_or_insert(now) != now {
            return Err(put::Failed::NoCard);
        }
        let _due = Due::soon();
        f(files.as_mut().ok_or(put::Failed::NoCard)?).await
    }

    fn letter(&mut self, number: u32, at: usize, out: &mut [u8]) -> Option<usize> {
        crate::post::LINE.try_get()?.picture(number, at, out)
    }
}

/// The card for the maps' painter. It keeps it, but for the times when the way to a place in a file is long.
struct Held(Option<MutexGuard<'static, Cs, Option<Files>>>, u32);

impl Held {
    async fn new() -> Self {
        let files = FILES.lock().await;
        Self(Some(files), MOUNTED.load(Ordering::Relaxed))
    }

    fn card(&mut self) -> Option<&mut Files> {
        self.0.as_mut()?.as_mut()
    }
}

impl map::Loan for &mut Held {
    async fn read(&mut self, f: &mut File, buf: &mut [u8]) -> Result<usize, map::ReadFailed> {
        loop {
            let card = self.card().ok_or(map::ReadFailed)?;
            let due = Due::soon();
            let n = card.read_step(f, buf).await;
            drop(due);
            if !matches!(n, Err(hand_fs::Error::Again)) {
                return n.map_err(|_| map::ReadFailed);
            }
            self.0 = None;
            give_way().await;
            // Whether it is still the same card is known once we have it.
            let files = FILES.lock().await;
            self.0 = (MOUNTED.load(Ordering::Relaxed) == self.1).then_some(files);
        }
    }
}

static CHANGED: AtomicBool = AtomicBool::new(false);

/// There are new files that the services do not know of.
pub fn has_changed() {
    CHANGED.store(true, Ordering::Relaxed);
    input::offer(input::What::Services);
}

/// A picture to make, from the card with this number: see [`MOUNTED`].
static DEVELOP: Signal<Cs, (gallery::Job, u32)> = Signal::new();
static DEVELOPED: Signal<Cs, Print> = Signal::new();
static TAKEN: Signal<Cs, ()> = Signal::new();
/// Nobody wants the picture any more that is being made, or the room for it is
/// wanted for comparing a code.
static DROPPED: AtomicBool = AtomicBool::new(false);

/// What became of a picture: `None` if the card did not give it, and in it
/// `None` if it cannot be shown.
struct Print(Option<Option<&'static gallery::Darkroom>>);

/// Makes pictures, in the network's thread as [`desk`]: a photograph takes
/// seconds. The card is free between two pieces of at most 16 KB, and the work
/// between them is short.
async fn darkroom() {
    loop {
        let (job, card) = DEVELOP.wait().await;
        let start = Instant::now();
        // An area of a map that is being fetched makes room first.
        let mut room = loop {
            match memory::lend() {
                Some(r) => break Some(r.darkroom()),
                None if memory::is_room_lost() || DROPPED.load(Ordering::Relaxed) => break None,
                None => Timer::after_millis(10).await,
            }
        };
        let last = Cell::new(start);
        let pause = async || {
            // Both would fight for the PSRAM, and the screen has to win.
            while ui::wants_all() {
                Timer::after_millis(1).await;
            }
            // Rune has a lower priority, and would get no time at all. A step
            // may be a single row, which is too little for a pause of its own.
            if last.get().elapsed() >= Duration::from_millis(10) {
                Timer::after_millis(1).await;
                last.set(Instant::now());
            }
            DROPPED.load(Ordering::Relaxed)
        };
        let ok = match &mut room {
            Some(r) => r.develop(&mut Lent(Some(card)), &job, pause).await,
            None => None,
        };
        println!("hand_picture ok={ok:?} ms={}", start.elapsed().as_millis());
        TAKEN.reset();
        // SAFETY: the interface only reads it, and nothing changes it, or gives
        // the room back, before the interface says that it is done.
        let print = room.as_deref().filter(|_| ok == Some(true)).map(|r| unsafe { &*core::ptr::from_ref(r) });
        DEVELOPED.signal(Print(ok.map(|_| print)));
        input::send(input::What::Services).await;
        TAKEN.wait().await;
    }
}

/// [`desk`] and [`darkroom`], for one place among the tasks.
pub async fn both() {
    join(desk(), darkroom()).await;
}

/// Work for [`desk`].
enum Errand {
    /// Look for maps, after this one was deleted.
    Look(Option<usize>),
    Map(map::Job),
    /// The services have let go of the card: everybody else does, and then it
    /// can be taken out.
    Eject,
    /// The same, but it is made empty, and used again.
    Format,
    /// The same, but a computer gets it for a while.
    #[cfg(feature = "card-reader")]
    Lend,
    Update(updates::Errand),
    /// It lies in there.
    Backup(&'static backup::Line),
}
/// What became of it.
enum Outcome {
    /// Another card is there, or none. With the value of [`MOUNTED`].
    Card(Slot, u32),
    /// It can be taken out. With the value of [`MOUNTED`].
    Out(u32),
    /// It is looked for anew, whatever became of it.
    Formatted(Result<(), NotFormatted>, u32),
    /// A computer gets it now. With the value of [`MOUNTED`].
    #[cfg(feature = "card-reader")]
    Lent(u32),
    /// It does not see it any more. What comes next is the card itself.
    #[cfg(feature = "card-reader")]
    Ended,
    /// Why, and how the card is.
    #[cfg(feature = "card-reader")]
    Back(Back, Health),
    /// It stays in use; true if not everything could be written.
    Stays(bool),
    /// There is a part of an update still to come: of this version.
    Waits(Option<Str<48>>),
    Found(Result<updates::Found, updates::Failed>),
    Installed(Result<Done, updates::Broken>),
    /// What became of it is in the [`backup::Line`].
    Backup,
    /// The version from before the last update.
    Old(Option<Old>),
    /// There was no card for the map.
    NoMap,
    Maps(&'static map::Catalog),
    Map(&'static map::Done<'static>),
}
// SAFETY: what it points to is made of numbers and characters, and lies still
// until the interface says `SEEN`.
unsafe impl Send for Outcome {}

/// An update file on the card, and the build that the owner agreed to although
/// it is not newer.
pub static UPDATE: Signal<Cs, (heapless::String<96>, Option<u32>)> = Signal::new();

/// From the start, for [`desk`].
pub static PAINTER: Signal<Cs, &'static mut map::Painter> = Signal::new();

/// What the bench wants.
pub enum Try {
    /// Write a file, compare it, remove it and tell the times.
    Speed,
    /// The card reader, without the card.
    #[cfg(feature = "card-reader")]
    Reader,
}
pub static TRY: Signal<Cs, Try> = Signal::new();

/// The card in the slot is another one, or none, and [`desk`] does not know yet.
#[cfg(feature = "card-reader")]
pub fn is_lost() -> bool {
    FOUND.signaled()
}

/// The longest that a card is looked through after a computer had it.
#[cfg(feature = "card-reader")]
const LOOK_OVER: Duration = Duration::from_secs(10);

/// Never both at once: for the one the services have let go of the card.
static IS_AT_WORK: AtomicBool = AtomicBool::new(false);

/// The card is being formatted, or records come from it or go there, so
/// nobody sleeps.
#[cfg(feature = "doze")]
pub fn is_at_work() -> bool {
    IS_AT_WORK.load(Ordering::Relaxed)
}

/// How far an update has come.
static PROGRESS: Signal<Cs, updates::Step> = Signal::new();
static ERRAND: Signal<Cs, Errand> = Signal::new();
static RESULT: Signal<Cs, Outcome> = Signal::new();
static SEEN: Signal<Cs, ()> = Signal::new();

/// Hands a result to the interface, and waits until it has taken it over.
async fn tell(r: Outcome) {
    SEEN.reset();
    RESULT.signal(r);
    input::send(input::What::Services).await;
    SEEN.wait().await;
}

/// For the bench: a file of 256 KB in the root of the card.
async fn try_out(card: &mut Files) -> Result<(), hand_fs::Error<Failed>> {
    const NAME: &str = "/handos-trial.tmp";
    const PIECES: u32 = 64;
    fn fill(piece: u32, to: &mut [u8]) {
        // No two sectors are alike.
        for (b, at) in to.iter_mut().zip(piece * 4096..) {
            *b = (at.wrapping_mul(0x9E37_79B1) >> 24) as u8;
        }
    }
    let mut data = [0; 4096];
    let mut worst = 0;
    let start = Instant::now();
    let mut f = card.open(NAME, OpenMode::Truncate).await?;
    for i in 0..PIECES {
        fill(i, &mut data);
        let one = Instant::now();
        card.write(&mut f, &data).await?;
        worst = worst.max(one.elapsed().as_millis());
    }
    card.close(f).await?;
    card.flush().await?;
    let wrote = start.elapsed().as_millis().max(1);
    let start = Instant::now();
    let mut f = card.open(NAME, OpenMode::Read).await?;
    let mut wrong = 0;
    for i in 0..PIECES {
        let mut wanted = [0; 4096];
        fill(i, &mut wanted);
        let n = card.read_exact_or_eof(&mut f, &mut data).await?;
        wrong += u32::from(n != data.len() || data != wanted);
    }
    let read = start.elapsed().as_millis().max(1);
    card.remove(NAME).await?;
    card.flush().await?;
    let bytes = u64::from(PIECES) * 4096;
    println!("hand_card write_kB_s={} worst_4k_ms={worst} read_kB_s={} wrong={wrong}", bytes / wrote, bytes / read);
    Ok(())
}

const CACHE: usize = 16;

/// The part of the network's thread, whose stack is large. A map takes some
/// 30 ms to draw, more than a picture of the interface may wait.
async fn desk() {
    let data = memory::place(|| [[0; SECTOR]; PIECE]);
    SLIP.lock(|s| s.borrow_mut().data = Some(data));
    let cache: *mut [CacheSlot; CACHE] = memory::place(|| [CacheSlot::EMPTY; CACHE]);
    let mut painter = None;
    let maps = memory::place(map::Files::new);
    let entry = memory::place(DirEntry::new);
    let room = memory::place(|| updates::Room::NEW);
    // The one in the slot, though there may be no file system on it.
    let mut last = None;
    // The other firmware is the next one to start.
    let mut is_installed = false;
    // A computer had it, and it was not looked at since then.
    #[cfg(feature = "card-reader")]
    let mut lent: Option<hand_usb::Summary> = None;
    loop {
        match select4(FOUND.wait(), ERRAND.wait(), UPDATE.wait(), TRY.wait()).await {
            Either4::Third((path, agreed)) => {
                let mut files = FILES.lock().await;
                let ask = agreed.map_or(Ask::Newer, Ask::OwnerAgreed);
                let done = match &mut *files {
                    Some(card) => {
                        update::install(card, updates::Wish { path: &path, ask, only: None }, room, |_| {}).await
                    }
                    None => Err((updates::Failed::Card, false)),
                };
                is_installed |= done.is_ok();
                println!("hand_update done {done:?}");
            }
            #[cfg(all(feature = "card-reader", not(feature = "release")))]
            Either4::Fourth(Try::Reader) => crate::reader::without_card(room.sectors()).await,
            #[cfg(all(feature = "card-reader", feature = "release"))]
            Either4::Fourth(Try::Reader) => {}
            Either4::Fourth(Try::Speed) => match &mut *FILES.lock().await {
                Some(card) => match try_out(card).await {
                    Ok(()) => {}
                    Err(e) => println!("hand_error card {e:?}"),
                },
                None => println!("hand_error no card"),
            },
            Either4::First(found) => {
                let mut files = FILES.lock().await;
                // Its cache is free again after this.
                *files = None;
                *maps = map::Files::new();
                let mut slot = match found {
                    Found::Nothing => Slot::Gone,
                    Found::Stuck => Slot::Stuck,
                    Found::Broken | Found::Card(..) => Slot::Unreadable,
                };
                last = None;
                if let Found::Card(number, info) = found {
                    last = Some((number, info.sectors, info.writable));
                    let options = MountOptions { read_only: !info.writable, ..MountOptions::default() };
                    let sectors = info.sectors;
                    // SAFETY: only the file system uses it, and the last one
                    // is gone.
                    match Volume::mount(Far { sectors, card: number }, unsafe { &mut *cache }, options).await {
                        Ok(v) => {
                            println!(
                                "hand_card format={:?} cluster_bytes={} read_only={}",
                                v.kind(),
                                v.cluster_size(),
                                v.is_read_only()
                            );
                            slot = if v.is_read_only() { Slot::Locked } else { Slot::Ready };
                            *files = Some(v);
                            music::come_back();
                        }
                        Err(e) => println!("hand_card no file system: {e:?}"),
                    }
                }
                // Nobody else has the files yet, so nothing of ours is in what it finds.
                #[cfg(feature = "card-reader")]
                let back = match lent.take() {
                    Some(s) => {
                        let (start, p) = (Instant::now(), s.progress);
                        let health = match &mut *files {
                            Some(card) => {
                                let stop = || start.elapsed() > LOOK_OVER;
                                lend::look_over(card, p.written > 0, p.is_ejected, entry, stop).await
                            }
                            None => Health::Missing,
                        };
                        println!("hand_reader {health:?} looked_ms={}", start.elapsed().as_millis());
                        Some(Outcome::Back(crate::reader::back(&s), health))
                    }
                    None => None,
                };
                let count = MOUNTED.fetch_add(1, Ordering::Relaxed) + 1;
                drop(files);
                music::CARD.signal(());
                tell(Outcome::Card(slot, count)).await;
                #[cfg(feature = "card-reader")]
                if let Some(back) = back {
                    tell(back).await;
                }
            }
            Either4::Second(Errand::Eject) => {
                let quiet = music::let_go().await;
                let mut files = FILES.lock().await;
                // Something may have begun since the services were asked.
                let is_held = !quiet || mic::is_recording() || sent::takes_a_file();
                let outcome = match files.take() {
                    Some(card) if is_held => {
                        *files = Some(card);
                        music::come_back();
                        Outcome::Stays(false)
                    }
                    card => {
                        *maps = map::Files::new();
                        let done = match card {
                            Some(card) => card.unmount().await.1,
                            None => Ok(()),
                        };
                        let count = MOUNTED.fetch_add(1, Ordering::Relaxed) + 1;
                        println!("hand_card ejected {done:?}");
                        // What is lost is lost, but the rest of the card is
                        // there after a new start.
                        LOOK.signal(if done.is_ok() { Want::LetGo } else { Want::Look(0) });
                        if done.is_ok() { Outcome::Out(count) } else { Outcome::Stays(true) }
                    }
                };
                drop(files);
                tell(outcome).await;
            }
            #[cfg(feature = "card-reader")]
            Either4::Second(Errand::Lend) => {
                let quiet = music::let_go().await;
                let mut files = FILES.lock().await;
                let is_held = !quiet || mic::is_recording() || sent::takes_a_file() || crate::reader::is_hindered();
                let (card, sectors, writable) = match last {
                    Some(l) if !is_held => l,
                    _ => {
                        crate::reader::forget_trial();
                        music::come_back();
                        drop(files);
                        tell(Outcome::Stays(false)).await;
                        continue;
                    }
                };
                *maps = map::Files::new();
                let done = match files.take() {
                    Some(card) => card.unmount().await.1,
                    None => Ok(()),
                };
                let count = MOUNTED.fetch_add(1, Ordering::Relaxed) + 1;
                // The others find no card, and do not wait for it.
                drop(files);
                if let Err(e) = done {
                    println!("hand_error card {e:?}");
                    crate::reader::forget_trial();
                    LOOK.signal(Want::Look(0));
                    tell(Outcome::Stays(true)).await;
                    continue;
                }
                tell(Outcome::Lent(count)).await;
                let (limits, only_reads) = crate::reader::terms();
                let unit = hand_usb::scsi::Unit::new(sectors, !writable || only_reads);
                let over = crate::reader::run(Far { sectors, card }, unit, limits, room.sectors()).await;
                tell(Outcome::Ended).await;
                lent = Some(over);
                // Whatever was found meanwhile: it is started anew.
                FOUND.reset();
                LOOK.signal(Want::Look(0));
            }
            Either4::Second(Errand::Format) => {
                let quiet = music::let_go().await;
                let mut files = FILES.lock().await;
                let outcome = if !quiet || mic::is_recording() || sent::takes_a_file() {
                    music::come_back();
                    Outcome::Stays(false)
                } else {
                    // What cannot be written now would be erased in a moment.
                    if let Some(card) = files.take() {
                        _ = card.unmount().await;
                    }
                    *maps = map::Files::new();
                    let start = Instant::now();
                    IS_AT_WORK.store(true, Ordering::Relaxed);
                    let done = match last.take() {
                        None => Err(NotFormatted::Card),
                        Some((_, _, false)) => Err(NotFormatted::Locked),
                        Some((card, sectors, true)) => {
                            let mut serial = [0; 4];
                            dice::fill(&mut serial);
                            care::format(&mut Far { sectors, card }, u32::from_le_bytes(serial), room.sectors()).await
                        }
                    };
                    IS_AT_WORK.store(false, Ordering::Relaxed);
                    println!("hand_card formatted {done:?} ms={}", start.elapsed().as_millis());
                    let count = MOUNTED.fetch_add(1, Ordering::Relaxed) + 1;
                    LOOK.signal(Want::Look(0));
                    Outcome::Formatted(done, count)
                };
                drop(files);
                tell(outcome).await;
            }
            Either4::Second(Errand::Update(updates::Errand::Waits)) => {
                tell(Outcome::Waits(update::waiting(room).await)).await;
            }
            Either4::Second(Errand::Update(updates::Errand::Look)) => {
                let found = match &mut *FILES.lock().await {
                    Some(card) => update::look(card, entry, room).await,
                    None => Err(updates::Failed::Card),
                };
                tell(Outcome::Found(found)).await;
            }
            Either4::Second(Errand::Update(updates::Errand::Old)) => {
                tell(Outcome::Old(update::old(room).await)).await;
            }
            Either4::Second(Errand::Update(updates::Errand::GoBack(old))) => {
                let done = update::go_back(&old, room).await;
                println!("hand_update back {done:?}");
                tell(Outcome::Installed(done)).await;
            }
            // Nobody else has the card until this is over.
            Either4::Second(Errand::Update(updates::Errand::Install(path, ask, build))) => {
                let done = match &mut *FILES.lock().await {
                    Some(card) => {
                        let shows = |step| {
                            PROGRESS.signal(step);
                            input::offer(input::What::Services);
                        };
                        let wish = updates::Wish { path: &path, ask, only: Some(build) };
                        update::install(card, wish, room, shows).await
                    }
                    None => Err((updates::Failed::Card, false)),
                };
                println!("hand_update done {done:?}");
                is_installed |= done.is_ok();
                tell(Outcome::Installed(done)).await;
            }
            // Others have the card in between.
            Either4::Second(Errand::Backup(line)) => {
                if let Some((e, mut parts)) = line.take().zip(system::parts()) {
                    let start = Instant::now();
                    let mut spare = flash::Spare::new().filter(|_| !is_installed && !trial::is_on());
                    let tell = |n| {
                        if line.tell(n) {
                            input::offer(input::What::Services);
                        }
                    };
                    let stop = || line.is_stopped();
                    let mut card = Lent::default();
                    let mut room = backup::Room { pieces: room.pieces(), entry: &mut *entry, list: &line.list };
                    let done = backup::serve(e, &mut card, &mut parts, spare.as_mut(), &mut room, tell, stop).await;
                    println!("hand_backup done {:?} ms={}", done.failed(), start.elapsed().as_millis());
                    line.answer(done);
                }
                tell(Outcome::Backup).await;
            }
            Either4::Second(Errand::Look(delete)) => {
                let painter = match &mut painter {
                    Some(p) => p,
                    none => none.insert(PAINTER.wait().await),
                };
                let mut held = Held::new().await;
                let mut found = map::Catalog::default();
                if let Some(card) = held.card() {
                    if let Some(i) = delete {
                        let _due = Due::soon();
                        println!("hand_card deleted={}", maps.delete(card, i).await);
                    }
                    let due = Due::soon();
                    maps.look(card, entry).await;
                    drop(due);
                    found = painter.open(&mut maps.on(&mut held)).await;
                }
                drop(held);
                // SAFETY: `found` stays where it is until `tell` is over.
                tell(Outcome::Maps(unsafe { &*core::ptr::from_ref(&found) })).await;
            }
            Either4::Second(Errand::Map(job)) => {
                let painter = match &mut painter {
                    Some(p) => p,
                    none => none.insert(PAINTER.wait().await),
                };
                // Whoever waits for one of the two holds the other up for nobody.
                let (mut files, mut easel) = loop {
                    let files = Held::new().await;
                    match (job, memory::easel()) {
                        (map::Job::Forget, _) => break (files, None),
                        // Names alone can be found without it.
                        (map::Job::Names { .. }, easel) => break (files, easel),
                        (_, Some(e)) => break (files, Some(e)),
                        (_, None) => drop(files),
                    }
                    Timer::after_millis(20).await;
                };
                let done = match (files.card().is_some(), job, &mut easel) {
                    // Without a card there is nothing to find, and nothing to forget.
                    (_, map::Job::Forget, _) => {
                        if let Some(card) = files.card() {
                            _ = tiles::forget(card).await;
                        }
                        Some(map::Done::Forgotten)
                    }
                    (_, map::Job::Kept(p), Some(easel)) => Some(match files.card() {
                        Some(card) => painter.kept(easel, card, p).await,
                        None => map::Done::Kept(p, None),
                    }),
                    (_, map::Job::Arrived(a), Some(easel)) => {
                        // It takes the processor for a while, and needs no card.
                        drop(files);
                        let start = Instant::now();
                        let is_good = match net::LINE.try_get() {
                            Some(line) => painter.develop(easel, line).await,
                            None => false,
                        };
                        println!("hand_tile good={is_good} ms={}", start.elapsed().as_millis());
                        files = Held::new().await;
                        let _due = Due::soon();
                        Some(match is_good {
                            true => painter.keep(easel, files.card(), a).await,
                            false => map::Done::Developed(a.place, None),
                        })
                    }
                    (true, map::Job::Picture(p, look), Some(easel)) => {
                        Some(painter.paint(easel, &mut maps.on(&mut files), p, look).await)
                    }
                    (true, map::Job::Names { what, near, words }, easel) => {
                        Some(painter.look_up(easel.as_deref_mut(), &mut maps.on(&mut files), what, near, words).await)
                    }
                    _ => None,
                };
                drop(files);
                match &done {
                    // SAFETY: as above; the painter waits with it.
                    Some(done) => tell(Outcome::Map(unsafe { &*core::ptr::from_ref(done).cast() })).await,
                    None => tell(Outcome::NoMap).await,
                }
            }
        }
    }
}

/// The part of the interface's thread.
#[derive(Default)]
pub struct Desk {
    /// [`desk`] is at work for us.
    busy: bool,
    downloads: fetch::Desk,
    /// The value of [`MOUNTED`] that the services know. Until they hear of
    /// another card, what they have open belongs to the last one.
    knows: u32,
    slot: Option<Slot>,
    /// The services have let go of the card, and [`desk`] is to hear of it.
    leaves: bool,
    /// Whether an update still has a part to come was asked, once.
    asked: bool,
    /// [`darkroom`] makes this picture for us.
    develops: Option<gallery::Job>,
    /// While an import or export runs.
    records: Option<memory::LentRecords>,
}

impl Desk {
    /// Gives out the next piece of work for a map, and takes the last one. As
    /// often as something happened. What there is to say about it. `used`: when
    /// the device was touched last, in milliseconds.
    pub fn trade(&mut self, sys: &mut System, used: u64) -> Option<Notice> {
        let mut news = mic::trade(sys).then_some(Notice::Changed);
        if let Some(r) = RESULT.try_take() {
            match r {
                Outcome::Card(slot, count) => {
                    self.downloads.close();
                    sys.set_card(matches!(slot, Slot::Ready | Slot::Locked));
                    sys.care.is_unreadable = slot == Slot::Unreadable;
                    self.knows = count;
                    // What was there at the start is no news. A good card after
                    // a good one is another one, or was away.
                    let before = self.slot.replace(slot);
                    let good = matches!(slot, Slot::Ready | Slot::Locked);
                    let is_news = before.is_some_and(|b| b != slot || good);
                    news = Some(if is_news { Notice::Card(slot) } else { Notice::Changed });
                }
                Outcome::Out(count) => {
                    sys.card_is_out();
                    (self.knows, self.slot, self.leaves) = (count, Some(Slot::Gone), false);
                    news = Some(Notice::Changed);
                }
                Outcome::Formatted(done, count) => {
                    sys.card_is_formatted(done);
                    // The next one is a new one, and what became of this one
                    // is said already.
                    (self.knows, self.slot, self.leaves) = (count, None, false);
                    news = Some(Notice::Changed);
                }
                #[cfg(feature = "card-reader")]
                Outcome::Lent(count) => {
                    sys.card_is_lent();
                    // The one that comes back is not news: the page says it.
                    (self.knows, self.slot, self.leaves) = (count, None, false);
                    news = Some(Notice::Changed);
                }
                #[cfg(feature = "card-reader")]
                Outcome::Ended => {
                    sys.card_comes_back();
                    news = Some(Notice::Changed);
                }
                #[cfg(feature = "card-reader")]
                Outcome::Back(why, health) => {
                    sys.card_is_back(why, health);
                    news = Some(Notice::Changed);
                }
                Outcome::Stays(failed) => {
                    sys.card_stays(failed);
                    self.leaves = false;
                    news = Some(Notice::Changed);
                }
                Outcome::Waits(version) => news = sys.updates.waits(version, sys.words).or(news),
                Outcome::Found(f) => {
                    sys.updates.found(f, sys.words);
                    news = Some(Notice::Changed);
                }
                Outcome::Installed(done) => {
                    sys.updates.ended(done, sys.words);
                    news = Some(Notice::Changed);
                }
                Outcome::Backup => {
                    update::is_working(false);
                    if let Some(done) = sys.backups.line.and_then(backup::Line::answered) {
                        let (told, restarts) = sys.backup_went(done);
                        if restarts {
                            sys.rest.action = Some(Action::Restart);
                        }
                        news = Some(told);
                    }
                }
                Outcome::Old(old) => {
                    sys.updates.set_old(old);
                    news = Some(Notice::Changed);
                }
                Outcome::Maps(m) => {
                    sys.map.set_catalog(*m);
                    news = Some(Notice::Changed);
                }
                Outcome::Map(done) => news = sys.map.deliver(done).then_some(Notice::Changed).or(news),
                Outcome::NoMap => {}
            }
            // A new card stops nothing that waits for its turn.
            let goes_on = matches!(r, Outcome::Card(Slot::Ready | Slot::Locked, _));
            // Nor does a computer that has it: nothing else is done until then.
            #[cfg(feature = "card-reader")]
            let goes_on = goes_on || matches!(r, Outcome::Lent(_) | Outcome::Ended);
            self.busy &= goes_on;
            SEEN.signal(());
        }
        sys.care.takes_a_file = sent::takes_a_file();
        sys.care.is_typed = input::is_typed();
        #[cfg(feature = "card-reader")]
        if self.trade_reader(sys) {
            news = news.or(Some(Notice::Changed));
        }
        if self.leaves && !self.busy {
            self.busy = true;
            let errand = if sys.care.formats() { Errand::Format } else { Errand::Eject };
            #[cfg(feature = "card-reader")]
            let errand = if sys.care.lends() { Errand::Lend } else { errand };
            ERRAND.signal(errand);
        }
        news = news.or_else(|| sys.updates.take_notice());
        if let Some(step) = PROGRESS.try_take()
            && sys.updates.goes_on(step)
        {
            news = news.or(Some(Notice::Changed));
        }
        if !self.asked && !trial::is_on() {
            self.asked = true;
            sys.updates.begin();
        }
        if !self.busy
            && let Some(e) = sys.updates.take_errand()
        {
            self.busy = true;
            ERRAND.signal(Errand::Update(e));
        }
        if let Some(line) = sys.backups.line {
            line.stop(sys.backup_stops(used));
            if sys.backups.goes_on(line.far()) {
                news = news.or(Some(Notice::Changed));
            }
            if !self.busy
                && let Some(e) = sys.backups.take_errand()
            {
                self.busy = true;
                line.give(e);
                update::is_working(true);
                ERRAND.signal(Errand::Backup(line));
            }
        }
        // The room where maps are drawn is wanted for comparing a code.
        if !self.busy && !sys.code_waits() && net::LINE.try_get().is_some() {
            let w = sys.map.take_wishes();
            if w.restart_gps {
                crate::live::restart_gps();
            }
            let errand = if w.look { Some(Errand::Look(w.delete)) } else { sys.map.next_job().map(Errand::Map) };
            if let Some(e) = errand {
                self.busy = true;
                ERRAND.signal(e);
            }
        }
        if CHANGED.swap(false, Ordering::Relaxed) {
            sys.files_changed();
        }
        if self.trade_pictures(sys) {
            // What there is to say about a card says more.
            news = news.or(Some(Notice::Changed));
        }
        news
    }

    /// What the computer with the card and the interface have to say to each other.
    /// True if there is something new to see.
    #[cfg(feature = "card-reader")]
    fn trade_reader(&mut self, sys: &mut System) -> bool {
        // For the bench the console may do what it cannot do for the owner.
        #[cfg(not(feature = "release"))]
        if crate::reader::is_called() {
            use hand_apps::services::{Request, Settings as _};
            sys.care.is_typed = false;
            sys.request(Request::CardToUsb);
            if sys.lent() != hand_apps::services::Lent::Closing {
                println!("hand_error the card is in use, see the page Storage");
                crate::reader::forget_trial();
            }
        }
        crate::reader::wish(sys.lend.wish().map(lend::end));
        let Some(p) = crate::reader::news() else { return false };
        sys.card_is_used(p.read, p.written, p.is_used);
        true
    }

    /// The same for [`darkroom`]. True if there is a new picture.
    fn trade_pictures(&mut self, sys: &mut System) -> bool {
        let want = sys.gallery.want();
        let mut new = false;
        if let Some(Print(made)) = DEVELOPED.try_take() {
            // One that was given up is not one that cannot be read.
            let dropped = DROPPED.load(Ordering::Relaxed);
            if let Some(job) = self.develops.take().filter(|_| !dropped)
                && want == Some(job)
            {
                match made {
                    Some(made) => sys.gallery.done(&job, made),
                    None => sys.gallery.missed(&job),
                }
                new = true;
            }
            TAKEN.signal(());
        }
        // The room is wanted for comparing a code. It is made afterwards.
        let want = sys.gallery.want().filter(|_| !sys.code_waits());
        match (self.develops, want) {
            (None, Some(job)) => {
                DROPPED.store(false, Ordering::Relaxed);
                DEVELOP.signal((job, self.knows));
                self.develops = want;
            }
            (Some(_), _) if want != self.develops => DROPPED.store(true, Ordering::Relaxed),
            _ => {}
        }
        new
    }

    /// One short step of the services on the card. `None` while the file
    /// system is in use: come again soon.
    pub fn work(&mut self, sys: &mut System) -> Option<Work> {
        // Also without a card, and before somebody compares a code.
        if !sys.exchange_wants() && self.records.take().is_some() {
            IS_AT_WORK.store(false, Ordering::Relaxed);
        }
        let files = FILES.try_lock();
        ASKS.store(files.is_err(), Ordering::Relaxed);
        let mut files = files.ok()?;
        if self.knows != MOUNTED.load(Ordering::Relaxed) {
            return Some(Work::Idle);
        }
        let Some(card) = &mut *files else {
            // One without a file system can still get one.
            let formats = sys.care.formats();
            #[cfg(feature = "card-reader")]
            let formats = formats || sys.care.lends();
            let formats = formats && sys.care.is_closed();
            let new = formats && !core::mem::replace(&mut self.leaves, true);
            return Some(if new { Work::Changed } else { Work::Idle });
        };
        // The hardware's thread has the higher priority on this core, so it
        // goes on while we wait.
        let done = in_time(|| block_on(sys.card_step(card)));
        if done != Work::Idle {
            return Some(done);
        }
        if sys.care.is_closed() {
            if !core::mem::replace(&mut self.leaves, true) {
                in_time(|| block_on(self.downloads.leave(card)));
                return Some(Work::Changed);
            }
            return Some(Work::Idle);
        }
        if sys.exchange_wants() {
            if memory::is_room_lost() {
                sys.exchange_has_no_memory();
                return Some(Work::Changed);
            }
            if self.records.is_none() {
                self.records = memory::lend().map(memory::Lent::records);
                IS_AT_WORK.store(self.records.is_some(), Ordering::Relaxed);
            }
            // Somebody else who has the memory gives it back soon.
            if let Some(m) = &mut self.records {
                return Some(in_time(|| block_on(sys.exchange_step(card, m))));
            }
        }
        let Some(line) = net::LINE.try_get() else { return Some(Work::Idle) };
        Some(in_time(|| block_on(sys.serve_net(line, &mut self.downloads, card))))
    }
}

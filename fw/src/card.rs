//! The SD card. One that is locked, or that does not look at check sums, is only
//! read, and the file system is told so.
//!
//! Four threads share the work. That of the hardware owns the bus, brings
//! single sectors and takes them: [`run`]. The network's keeps the file system, looks for
//! maps and draws them: [`desk`]. The interface lets the services have the
//! file system for one short step at a time: [`Desk`]. The player's reads ahead:
//! [`crate::music`].
//!
//! No pin tells whether there is a card: the socket's contact goes to the modem only (schematic of V1.1, page 6). So
//! [`run`] asks, as long as somebody uses the device. Each start of a card has a number, and whoever wants sectors says
//! which start it means: what was read from one card cannot get onto the next.
use crate::{input, memory, music, net, spi, system::System, update};
use core::{
    cell::{Cell, RefCell},
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};
use embassy_futures::{
    block_on,
    select::{Either4, select4},
};
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs},
    mutex::Mutex as Shared,
    signal::Signal,
};
use embassy_time::{Duration, Instant, Timer};
use esp_hal::gpio::Output;
use hand_apps::{Notice, Slot};
use hand_board::card::{Card, Error, Info, READ_KHZ, SECTOR, START_KHZ, STORE_MS, WAKE_MS};
use hand_fs::{BlockDevice, CacheSlot, DirEntry, MountOptions, OpenMode, Sector, Volume};
use hand_system::{Work, dictaphone::Ended, fetch, map};
use hand_update::Ask;

type Spi = esp_hal::spi::Error;

/// The card and the bus it hangs on, which it holds for one sector at a time,
/// 0.5 ms, so that the display never waits long.
pub struct Reader {
    bus: &'static spi::Bus,
    card: Card<Output<'static>>,
}

impl Reader {
    /// Call it before the display uses the bus.
    pub async fn new(bus: &'static spi::Bus, select: Output<'static>) -> Self {
        let mut card = Card::new(select);
        let b = &mut *bus.lock().await;
        let _ = b.apply_config(&spi::config(START_KHZ));
        let _ = card.quiet(b).await;
        let _ = b.apply_config(&spi::config(spi::FAST_KHZ));
        Self { bus, card }
    }

    /// Without a card this takes the bus for 2 ms; with one it is free most of
    /// the time.
    async fn start(&mut self) -> Result<Info, Error<Spi>> {
        let modern = {
            let b = &mut *self.bus.lock().await;
            let _ = b.apply_config(&spi::config(START_KHZ));
            let result = self.card.begin(b).await;
            let _ = b.apply_config(&spi::config(spi::FAST_KHZ));
            result?
        };
        let start = Instant::now();
        loop {
            {
                let b = &mut *self.bus.lock().await;
                let _ = b.apply_config(&spi::config(START_KHZ));
                let result = match self.card.ready(b, modern).await {
                    Ok(false) => None,
                    Ok(true) => {
                        let _ = b.apply_config(&spi::config(READ_KHZ));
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
        for _ in 0..TRIES {
            let b = &mut *self.bus.lock().await;
            let _ = b.apply_config(&spi::config(READ_KHZ));
            let start = Instant::now();
            let result = self.card.is_same(b, || start.elapsed() > Duration::from_millis(200)).await;
            let _ = b.apply_config(&spi::config(spi::FAST_KHZ));
            match result {
                Ok(same) => return same,
                // It was spoiled on its way.
                Err(Error::Damaged) => {}
                Err(_) => return false,
            }
        }
        false
    }

    async fn read(&mut self, sector: u32, out: &mut Sector) -> Result<(), Error<Spi>> {
        let b = &mut *self.bus.lock().await;
        let _ = b.apply_config(&spi::config(READ_KHZ));
        let start = Instant::now();
        // Twice what a card may take. The display waits for the bus.
        let result = self.card.read(b, sector, out, || start.elapsed() > Duration::from_millis(200)).await;
        let _ = b.apply_config(&spi::config(spi::FAST_KHZ));
        result
    }

    async fn write(&mut self, sector: u32, data: &Sector) -> Result<(), Error<Spi>> {
        let mut result = Err(Error::Missing);
        for _ in 0..TRIES {
            result = self.send(sector, data).await;
            // It was spoiled on its way, and the card has not stored it.
            if result != Err(Error::Damaged) {
                break;
            }
        }
        result?;
        let start = Instant::now();
        loop {
            let stored = {
                let b = &mut *self.bus.lock().await;
                let _ = b.apply_config(&spi::config(READ_KHZ));
                let stored = self.card.stored(b).await;
                let _ = b.apply_config(&spi::config(spi::FAST_KHZ));
                stored?
            };
            if stored {
                return Ok(());
            }
            // Twice what a card may take. Meanwhile the display has the bus.
            if start.elapsed() > Duration::from_millis(2 * STORE_MS as u64) {
                return Err(Error::Timeout);
            }
            Timer::after_micros(500).await;
        }
    }

    async fn send(&mut self, sector: u32, data: &Sector) -> Result<(), Error<Spi>> {
        let b = &mut *self.bus.lock().await;
        let _ = b.apply_config(&spi::config(READ_KHZ));
        let result = self.card.write(b, sector, data).await;
        let _ = b.apply_config(&spi::config(spi::FAST_KHZ));
        result
    }
}

/// So often a sector is sent, if it does not arrive whole.
const TRIES: u32 = 3;

/// Start the card anew and, for a number above 0, measure the time to read so
/// many sectors.
pub static LOOK: Signal<Cs, u32> = Signal::new();

/// Somebody begins to use the device again. A card may have come or gone.
pub static USED: Signal<Cs, ()> = Signal::new();
/// How often to look for a card, and whether it is still there, for so long
/// after [`USED`]. Whoever puts one in looks at the screen.
const EVERY: Duration = Duration::from_secs(3);
const USE: Duration = Duration::from_secs(120);
/// A card that answers but does not work is tried again after this.
const REST: Duration = Duration::from_secs(30);
/// What was not used for so long is looked at before it is written.
const TRUSTED: Duration = Duration::from_millis(100);

/// So many sectors are brought or taken in one go.
const PIECE: usize = 8;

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
    /// In PSRAM.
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
    /// It was started; each start has another number.
    Card(u32, Info),
}
static FOUND: Signal<Cs, Found> = Signal::new();

/// After so many failures without a success in between a card that is still
/// there is given up for [`REST`]. Each may have taken 0.2 s, or 1 s to write.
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
    // Somebody waits for the answer: at the start, and on the console.
    let mut asked = true;
    loop {
        if card.is_none() && Instant::now() >= again {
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
                        FOUND.signal(if broken { Found::Broken } else { Found::Nothing });
                    }
                    if broken {
                        again = seen + REST;
                    }
                }
            }
            if asked {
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
            Either4::Second(n) => {
                (wanted, asked, again) = (n, true, Instant::MIN);
                false
            }
            Either4::Third(()) => {
                used = Instant::now() + USE;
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
    let mut result = if is_ours && (!write || !look || reader.is_same().await) { Ok(()) } else { Err(Failed) };
    for i in 0..if result.is_ok() { count } else { 0 } {
        let mut sector = [0; SECTOR];
        let at = first + i as u32;
        let done = if write {
            let is_there = SLIP.lock(|s| {
                let s = s.borrow();
                let from = s.data.as_ref().filter(|_| s.serial == serial).and_then(|d| d.get(i));
                from.inspect(|from| sector = **from).is_some()
            });
            if !is_there {
                break;
            }
            reader.write(at, &sector).await
        } else {
            reader.read(at, &mut sector).await
        };
        if let Err(e) = done {
            println!("hand_error card write={write} {e:?}");
            result = Err(Failed);
            break;
        }
        if write {
            continue;
        }
        SLIP.lock(|s| {
            let s = &mut *s.borrow_mut();
            if let Some(to) = s.data.as_mut().filter(|_| s.serial == serial).and_then(|d| d.get_mut(i)) {
                *to = sector;
            }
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

async fn speed(reader: &mut Reader, sectors: u32) {
    if sectors == 0 {
        return;
    }
    let (start, mut worst) = (Instant::now(), 0);
    for s in 0..sectors {
        let one = Instant::now();
        if let Err(e) = reader.read(s, &mut [0; SECTOR]).await {
            println!("hand_card sector {s}: {e:?}");
            return;
        }
        worst = worst.max(one.elapsed().as_micros());
    }
    let us = start.elapsed().as_micros().max(1);
    println!("hand_card read_kB_s={} worst_sector_us={worst}", u64::from(sectors) * 512_000 / us);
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
        let serial = SLIP.lock(|s| {
            let s = &mut *s.borrow_mut();
            s.serial = s.serial.wrapping_add(1);
            (s.first, s.count, s.write, s.card, s.result) = (first, count, data.is_some(), self.card, None);
            if let (Some(to), Some(from)) = (&mut s.data, data) {
                to[..count].copy_from_slice(from);
            }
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
/// then still takes 8 s at most, a second for each sector of a [`PIECE`].
const STEP: Duration = Duration::from_secs(5);
/// When the present step ends. Whoever has [`FILES`] sets it.
static STEP_ENDS: Mutex<Cs, Cell<Instant>> = Mutex::new(Cell::new(Instant::MAX));

/// Sets the end for as long as `f` runs.
fn in_time<T>(f: impl FnOnce() -> T) -> T {
    STEP_ENDS.lock(|e| e.set(Instant::now() + STEP));
    let done = f();
    STEP_ENDS.lock(|e| e.set(Instant::MAX));
    done
}

impl BlockDevice for Far {
    type Error = Failed;

    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), Failed> {
        for (i, part) in buf.chunks_mut(PIECE).enumerate() {
            self.ask(lba + (i * PIECE) as u32, part.len(), None).await?;
            // Nobody else asks before we do so again.
            SLIP.lock(|s| {
                if let Some(from) = &s.borrow().data {
                    part.copy_from_slice(&from[..part.len()]);
                }
            });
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

/// Work for [`desk`].
enum Errand {
    /// Look for maps, after this one was deleted.
    Look(Option<usize>),
    Map(map::Job),
}
/// What became of it.
enum Outcome {
    /// Another card is there, or none. With the value of [`MOUNTED`].
    Card(Slot, u32),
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

/// Write a file, compare it, remove it and tell the times.
pub static TRY: Signal<Cs, ()> = Signal::new();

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
pub async fn desk() {
    let data = memory::place(|| [[0; SECTOR]; PIECE]);
    SLIP.lock(|s| s.borrow_mut().data = Some(data));
    let cache: *mut [CacheSlot; CACHE] = memory::place(|| [CacheSlot::EMPTY; CACHE]);
    let mut painter = None;
    let maps = memory::place(map::Files::new);
    let entry = memory::place(DirEntry::new);
    let room = memory::place(|| update::Room::NEW);
    loop {
        match select4(FOUND.wait(), ERRAND.wait(), UPDATE.wait(), TRY.wait()).await {
            Either4::Third((path, agreed)) => {
                let mut files = FILES.lock().await;
                let ask = agreed.map_or(Ask::Newer, Ask::OwnerAgreed);
                let done = match &mut *files {
                    Some(card) => update::install(card, &path, ask, room).await,
                    None => Err(update::Failed::Card),
                };
                println!("hand_update done {done:?}");
            }
            Either4::Fourth(()) => match &mut *FILES.lock().await {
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
                let mut slot = if matches!(found, Found::Nothing) { Slot::Gone } else { Slot::Unreadable };
                if let Found::Card(number, info) = found {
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
                        }
                        Err(e) => println!("hand_card no file system: {e:?}"),
                    }
                }
                let count = MOUNTED.fetch_add(1, Ordering::Relaxed) + 1;
                drop(files);
                music::CARD.signal(());
                tell(Outcome::Card(slot, count)).await;
            }
            Either4::Second(Errand::Look(delete)) => {
                let painter = match &mut painter {
                    Some(p) => p,
                    none => none.insert(PAINTER.wait().await),
                };
                let mut files = FILES.lock().await;
                let mut found = map::Catalog::default();
                if let Some(card) = &mut *files {
                    if let Some(i) = delete {
                        println!("hand_card deleted={}", maps.delete(card, i).await);
                    }
                    maps.look(card, entry).await;
                    found = painter.open(&mut maps.on(card)).await;
                }
                drop(files);
                // SAFETY: `found` stays where it is until `tell` is over.
                tell(Outcome::Maps(unsafe { &*core::ptr::from_ref(&found) })).await;
            }
            Either4::Second(Errand::Map(job)) => {
                let painter = match &mut painter {
                    Some(p) => p,
                    none => none.insert(PAINTER.wait().await),
                };
                let mut files = FILES.lock().await;
                let done = match &mut *files {
                    Some(card) => Some(painter.run(&mut maps.on(card), job).await),
                    None => None,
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
}

impl Desk {
    /// Gives out the next piece of work for a map, and takes the last one. As
    /// often as something happened. What there is to say about it.
    pub fn trade(&mut self, sys: &mut System) -> Option<Notice> {
        let mut news = None;
        if let Some(r) = RESULT.try_take() {
            match r {
                Outcome::Card(slot, count) => {
                    self.downloads.close();
                    sys.set_card(matches!(slot, Slot::Ready | Slot::Locked));
                    self.knows = count;
                    // What was there at the start is no news. A good card after
                    // a good one is another one, or was away.
                    let before = self.slot.replace(slot);
                    let good = matches!(slot, Slot::Ready | Slot::Locked);
                    let is_news = before.is_some_and(|b| b != slot || good);
                    news = Some(if is_news { Notice::Card(slot) } else { Notice::Changed });
                }
                Outcome::Maps(m) => {
                    sys.map.set_catalog(*m);
                    news = Some(Notice::Changed);
                }
                Outcome::Map(done) => news = sys.map.deliver(done).then_some(Notice::Changed),
                Outcome::NoMap => {}
            }
            // A new card stops nothing that waits for its turn.
            self.busy &= matches!(r, Outcome::Card(Slot::Ready | Slot::Locked, _));
            SEEN.signal(());
        }
        if !self.busy && net::LINE.try_get().is_some() {
            let w = sys.map.take_wishes();
            let errand = if w.look { Some(Errand::Look(w.delete)) } else { sys.map.next_job().map(Errand::Map) };
            if let Some(e) = errand {
                self.busy = true;
                ERRAND.signal(e);
            }
        }
        news
    }

    /// One short step of the services on the card. `None` while the file
    /// system is in use: come again soon.
    pub fn work(&mut self, sys: &mut System) -> Option<Work> {
        while sys.dictaphone.take_order().is_some() {
            // Nothing listens to the microphone yet.
            sys.set_recording(None, Some(Ended::CardFailed));
        }
        let files = FILES.try_lock();
        ASKS.store(files.is_err(), Ordering::Relaxed);
        let mut files = files.ok()?;
        if self.knows != MOUNTED.load(Ordering::Relaxed) {
            return Some(Work::Idle);
        }
        let Some(card) = &mut *files else { return Some(Work::Idle) };
        // The hardware's thread has the higher priority on this core, so it
        // goes on while we wait.
        let done = in_time(|| block_on(sys.card_step(card)));
        if done != Work::Idle {
            return Some(done);
        }
        let Some(line) = net::LINE.try_get() else { return Some(Work::Idle) };
        Some(in_time(|| block_on(sys.serve_net(line, &mut self.downloads, card))))
    }
}

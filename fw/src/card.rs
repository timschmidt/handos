//! The SD card, read only: [`hand_board::card`] has no way to write, and the
//! file system is told not to try. A download to the card ends with an error,
//! therefore.
//!
//! Three threads share the work. That of the hardware owns the bus and brings
//! single sectors: [`run`]. The network's keeps the file system, looks for
//! maps and draws them: [`desk`]. The interface lets the services have the
//! file system for one short step at a time: [`Desk`].
use crate::{input, memory, net, spi, system::System, update};
use core::cell::{Cell, RefCell};
use embassy_futures::{
    block_on,
    select::{Either, Either3, select, select3},
};
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs},
    mutex::Mutex as Shared,
    signal::Signal,
};
use embassy_time::{Delay, Duration, Instant};
use esp_hal::gpio::Output;
use hand_board::card::{Card, Error, READ_KHZ, SECTOR, START_KHZ};
use hand_fs::{BlockDevice, CacheSlot, DirEntry, MountOptions, Sector, Volume};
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

    async fn start(&mut self) -> Result<hand_board::card::Info, Error<Spi>> {
        let b = &mut *self.bus.lock().await;
        let _ = b.apply_config(&spi::config(START_KHZ));
        let result = self.card.start(b, &mut Delay).await;
        let _ = b.apply_config(&spi::config(spi::FAST_KHZ));
        result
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
}

/// Look at the card again and, for a number above 0, measure the time to read
/// so many sectors.
pub static LOOK: Signal<Cs, u32> = Signal::new();

/// So many sectors are brought in one go.
const PIECE: usize = 8;

/// One wish for sectors, and its answer. Whoever gives up waiting must not
/// take an old answer for a new one, so each has a number.
struct Slip {
    serial: u32,
    first: u32,
    count: usize,
    result: Option<Result<(), Failed>>,
    /// In PSRAM.
    data: Option<&'static mut [Sector; PIECE]>,
}
static SLIP: Mutex<Cs, RefCell<Slip>> =
    Mutex::new(RefCell::new(Slip { serial: 0, first: 0, count: 0, result: None, data: None }));
static ASKED: Signal<Cs, ()> = Signal::new();
static BROUGHT: Signal<Cs, ()> = Signal::new();
/// How many sectors the card has that was just started; 0 without one.
static STARTED: Signal<Cs, u32> = Signal::new();

/// After so many failures without a success in between there is no card any
/// more, until somebody looks again. Each may have taken 0.2 s.
const GIVE_UP: u32 = 8;

/// The part of the hardware's thread.
#[embassy_executor::task]
pub async fn run(mut reader: Reader) {
    let mut wanted = 0;
    loop {
        let start = Instant::now();
        match reader.start().await {
            Ok(info) => {
                println!("hand_card {} MB {info:?} ready_ms={}", info.sectors / 2048, start.elapsed().as_millis());
                speed(&mut reader, wanted.min(info.sectors)).await;
            }
            Err(e) => println!("hand_card {e:?} after_ms={}", start.elapsed().as_millis()),
        }
        let info = reader.card.info();
        STARTED.signal(info.map_or(0, |i| i.sectors));
        println!("hand_card done");
        let mut failed = 0;
        loop {
            match select(LOOK.wait(), ASKED.wait()).await {
                Either::First(n) => {
                    wanted = n;
                    break;
                }
                Either::Second(()) => {
                    failed = if bring(&mut reader).await { 0 } else { failed + 1 };
                    if failed == GIVE_UP {
                        println!("hand_error card given up");
                        STARTED.signal(0);
                    }
                }
            }
        }
    }
}

/// Brings what the slip asks for. False if the card failed.
async fn bring(reader: &mut Reader) -> bool {
    let (serial, first, count) = SLIP.lock(|s| {
        let s = s.borrow();
        (s.serial, s.first, s.count)
    });
    let mut result = Ok(());
    for i in 0..count {
        let mut sector = [0; SECTOR];
        if let Err(e) = reader.read(first + i as u32, &mut sector).await {
            println!("hand_error card {e:?}");
            result = Err(Failed);
            break;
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
    result.is_ok()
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
}

/// A step of the interface ends with an error when it has taken so long: a
/// slow or dying card must not look like an interface that hangs, for which
/// the whole device would be started anew ([`crate::dog`]).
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
            if Instant::now() > STEP_ENDS.lock(Cell::get) {
                println!("hand_error card too slow");
                return Err(Failed);
            }
            let serial = SLIP.lock(|s| {
                let s = &mut *s.borrow_mut();
                s.serial = s.serial.wrapping_add(1);
                (s.first, s.count, s.result) = (lba + (i * PIECE) as u32, part.len(), None);
                s.serial
            });
            ASKED.signal(());
            loop {
                BROUGHT.wait().await;
                let done = SLIP.lock(|s| {
                    let s = s.borrow();
                    let result = s.result.filter(|_| s.serial == serial)?;
                    if let Some(from) = &s.data {
                        part.copy_from_slice(&from[..part.len()]);
                    }
                    Some(result)
                });
                if let Some(result) = done {
                    result?;
                    break;
                }
            }
        }
        Ok(())
    }

    async fn write(&mut self, _: u32, _: &[Sector]) -> Result<(), Failed> {
        Err(Failed)
    }

    fn sector_count(&self) -> u32 {
        self.sectors
    }
}

type Files = Volume<'static, Far>;
static FILES: Shared<Cs, Option<Files>> = Shared::new(None);

/// Work for [`desk`].
enum Errand {
    /// Look for maps, after this one was deleted.
    Look(Option<usize>),
    Map(map::Job),
}
/// What became of it.
enum Outcome {
    /// Whether there is a card with files now.
    Card(bool),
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
        match select3(STARTED.wait(), ERRAND.wait(), UPDATE.wait()).await {
            Either3::Third((path, agreed)) => {
                let mut files = FILES.lock().await;
                let ask = agreed.map_or(Ask::Newer, Ask::OwnerAgreed);
                let done = match &mut *files {
                    Some(card) => update::install(card, &path, ask, room).await,
                    None => Err(update::Failed::Card),
                };
                println!("hand_update done {done:?}");
            }
            Either3::First(sectors) => {
                let mut files = FILES.lock().await;
                // Its cache is free again after this.
                *files = None;
                *maps = map::Files::new();
                if sectors != 0 {
                    let options = MountOptions { read_only: true, ..MountOptions::default() };
                    // SAFETY: only the file system uses it, and the last one
                    // is gone.
                    match Volume::mount(Far { sectors }, unsafe { &mut *cache }, options).await {
                        Ok(v) => {
                            println!("hand_card format={:?} cluster_bytes={}", v.kind(), v.cluster_size());
                            *files = Some(v);
                        }
                        Err(e) => println!("hand_card no file system: {e:?}"),
                    }
                }
                let there = files.is_some();
                drop(files);
                tell(Outcome::Card(there)).await;
            }
            Either3::Second(Errand::Look(delete)) => {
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
            Either3::Second(Errand::Map(job)) => {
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
                    None => tell(Outcome::Card(false)).await,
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
}

impl Desk {
    /// Gives out the next piece of work for a map, and takes the last one. As
    /// often as something happened. True if there is something else to see.
    pub fn trade(&mut self, sys: &mut System) -> bool {
        let mut seen = false;
        if let Some(r) = RESULT.try_take() {
            match r {
                Outcome::Card(there) => {
                    self.downloads.close();
                    sys.set_card(there);
                    seen = true;
                }
                Outcome::Maps(m) => {
                    sys.map.set_catalog(*m);
                    seen = true;
                }
                Outcome::Map(done) => seen = sys.map.deliver(done),
            }
            self.busy &= matches!(r, Outcome::Card(true));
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
        seen
    }

    /// One short step of the services on the card. `None` while the file
    /// system is in use: come again soon.
    pub fn work(&mut self, sys: &mut System) -> Option<Work> {
        while sys.dictaphone.take_order().is_some() {
            // Neither sound nor writing yet.
            sys.set_recording(None, Some(Ended::CardFailed));
        }
        let mut files = FILES.try_lock().ok()?;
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

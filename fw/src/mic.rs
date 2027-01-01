//! The microphone and the recorder. The chip turns the microphone's single bits
//! into samples and lays them into internal memory; from there they go into a
//! long buffer in PSRAM, and from that one [`Tape`] writes a file. That PSRAM
//! is the player's, which pauses for so long: see [`music::lend`].
//!
//! Its pins are the same on both models. Nothing is heard unless the owner
//! began a recording: only then the microphone gets a clock, and without one
//! it sleeps.
use crate::{card, input, memory, music, system::System, ui};
use core::{
    alloc::{GlobalAlloc, Layout},
    cell::{Cell, RefCell},
    ptr::NonNull,
    sync::atomic::{AtomicBool, Ordering},
};
use embassy_futures::{
    select::{Either, select, select3},
    yield_now,
};
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs},
    channel::Channel,
    once_lock::OnceLock,
    signal::Signal,
};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_hal::{
    dma::{DmaDescriptor, DmaRxStreamBuf, aligned::DmaAlignedMut},
    i2s::{
        master::I2s,
        pdm::{PdmConfig, PdmDownsampleRate, PdmRxConfig, PdmSlotMask, PdmSlotMode},
    },
    peripherals::{DMA_CH2, GPIO17, GPIO18, I2S0},
    time::Rate,
};
use hand_apps::{Id, Notice};
use hand_music::STREAM;
use hand_recorder::{encoder::Params, name::Stamp, probe::Probe};
use hand_system::{
    Work,
    dictaphone::{Ended, Order, Progress, ROOM, Tape},
};

pub struct Parts {
    pub i2s: I2S0<'static>,
    pub dma: DMA_CH2<'static>,
    pub clock: GPIO18<'static>,
    pub data: GPIO17<'static>,
}
pub static PARTS: Signal<Cs, Parts> = Signal::new();

/// Bytes that arrive in one go.
const PIECE: usize = 1024;
/// An erased sector stops everything for 46 ms, and the sound goes on. The
/// pieces last for 128 ms with speech and 85 ms with 48 kHz.
const fn pieces(rate: u32) -> usize {
    if rate > 16_000 { 8 } else { 4 }
}
/// The radio stops the whole device if it finds no memory: see `sound`.
const RESERVE: usize = 8 * 1024;
/// Longer than any piece takes: no clock runs.
const LATE: Duration = Duration::from_millis(200);

/// Samples that wait for the card, in what the [`Tape`] leaves: 0.6 s at 48 kHz,
/// 1.8 s for speech. A slow card takes half a second for a sector, and others
/// use it too.
const WAITING: usize = (STREAM - ROOM) / 2;
const _: () = assert!(WAITING >= 28 * 1024, "too little of the player's memory is left");
/// The player gives its memory away between two steps with the card, which may be slow.
const LENDS: Duration = Duration::from_secs(8);
/// Samples that the recorder takes at once: 20 ms or less.
const TASTE: usize = 320;

/// How long the interface waits for the end of a recording before it switches
/// off.
const END: Duration = Duration::from_secs(4);

/// Between the interface and the recorder, in PSRAM.
struct Hub {
    orders: Channel<Cs, Order, 4>,
    /// The time of day, as the interface knows it.
    stamp: Mutex<Cs, Cell<Option<Stamp>>>,
    news: Mutex<Cs, RefCell<Option<News>>>,
}
#[derive(Clone, Copy)]
struct News {
    now: Option<Progress>,
    ended: Option<Ended>,
}

static HUB: OnceLock<&'static Hub> = OnceLock::new();
/// The same for the task, which sleeps until it is there: in a start without
/// the player it never is.
static FOR_TASK: Signal<Cs, &'static Hub> = Signal::new();
static RUNS: AtomicBool = AtomicBool::new(false);

/// What it needs for ever: little.
pub fn make() {
    let hub = memory::place(|| Hub {
        orders: Channel::new(),
        stamp: Mutex::new(Cell::new(None)),
        news: Mutex::new(RefCell::new(None)),
    });
    _ = HUB.init(hub);
    FOR_TASK.signal(hub);
}

/// It must not sleep now.
pub fn is_recording() -> bool {
    RUNS.load(Ordering::Relaxed)
}

// ------------------------------------------------------------- the interface

/// Passes on what the owner pressed and what the recorder says. True if there
/// is something new.
pub fn trade(sys: &mut System) -> bool {
    let Some(hub) = HUB.try_get() else { return false };
    let mut any = false;
    while let Some(o) = sys.dictaphone.take_order() {
        any = true;
        if let Order::Start(_) = o {
            // From now on [`finish`] has something to wait for.
            RUNS.store(true, Ordering::Relaxed);
        }
        if hub.orders.try_send(o).is_err() {
            println!("hand_error recorder: too many orders");
        }
    }
    if any || RUNS.load(Ordering::Relaxed) {
        let stamp = sys.stamp();
        hub.stamp.lock(|s| s.set(Some(stamp)));
    }
    let Some(n) = hub.news.lock(|n| n.borrow_mut().take()) else { return false };
    sys.set_recording(n.now, n.ended);
    true
}

/// Ends a recording before the device goes off or starts anew.
pub async fn finish(sys: &mut System) {
    trade(sys);
    let Some(hub) = HUB.try_get() else { return };
    if !RUNS.load(Ordering::Relaxed) && hub.orders.is_empty() {
        return;
    }
    _ = with_timeout(END, async {
        hub.orders.send(Order::Stop).await;
        while RUNS.load(Ordering::Relaxed) || !hub.orders.is_empty() {
            Timer::after_millis(10).await;
        }
    })
    .await;
}

// -------------------------------------------------------------- the recorder

const NO_ROOM: &str = "Too little memory now";

/// Why there is no recording, or not any more.
enum Why {
    Card(Ended),
    /// In words for the owner.
    Ear(&'static str),
}

/// What was heard and is not recorded yet. Both sides are in one task.
struct Heard<'m> {
    /// Two bytes for each.
    samples: &'m mut [[u8; 2]],
    from: usize,
    len: usize,
    lost: u64,
    /// Nothing more comes.
    end: Option<&'static str>,
}

impl Heard<'_> {
    fn put(&mut self, sound: &[i16]) {
        let n = sound.len().min(WAITING - self.len);
        self.lost += (sound.len() - n) as u64;
        let at = (self.from + self.len) % WAITING;
        let first = n.min(WAITING - at);
        let (before, behind) = self.samples.split_at_mut(at);
        for (to, s) in behind.iter_mut().take(first).chain(before).zip(&sound[..n]) {
            *to = s.to_le_bytes();
        }
        self.len += n;
    }

    fn take(&mut self, to: &mut [i16; TASTE]) -> usize {
        let n = self.len.min(TASTE).min(WAITING - self.from);
        for (to, s) in to.iter_mut().zip(&self.samples[self.from..self.from + n]) {
            *to = i16::from_le_bytes(*s);
        }
        (self.from, self.len) = ((self.from + n) % WAITING, self.len - n);
        n
    }
}

/// The task's work: one recording after another.
pub async fn record() {
    let mut parts = PARTS.wait().await;
    let hub = FOR_TASK.wait().await;
    let came = Signal::new();
    let mut right = false;
    loop {
        // The others belong to a recording that has ended by itself.
        let Order::Start(params) = hub.orders.receive().await else { continue };
        came.reset();
        let (why, lost) = one(&mut parts, params, &came, &mut right, hub).await;
        let ended = match why {
            Some(Why::Card(e)) => Some(e),
            _ => None,
        };
        println!("hand_recorder end={ended:?} lost={lost}");
        hub.news.lock(|n| *n.borrow_mut() = Some(News { now: None, ended }));
        RUNS.store(false, Ordering::Relaxed);
        input::send(input::What::Services).await;
        if let Some(Why::Ear(words)) = why {
            println!("hand_error microphone: {words}");
            input::send(input::What::Notice(Notice::Refused(words))).await;
        }
    }
}

/// One recording: why it ended if nobody stopped it, and how many samples were
/// lost.
async fn one(
    parts: &mut Parts,
    params: Params,
    came: &Signal<Cs, ()>,
    right: &mut bool,
    hub: &Hub,
) -> (Option<Why>, u64) {
    let Some(mut loan) = music::lend() else { return (Some(Why::Ear(NO_ROOM)), 0) };
    let Ok(room) = with_timeout(LENDS, loan.memory()).await else { return (Some(Why::Ear(NO_ROOM)), 0) };
    let (room, samples) = room.split_at_mut(ROOM);
    let samples = &mut samples.as_chunks_mut().0[..WAITING];
    let Some(mut tape) = Tape::new(room) else { return (Some(Why::Ear(NO_ROOM)), 0) };
    let heard = RefCell::new(Heard { samples, from: 0, len: 0, lost: 0, end: None });
    // The second one ends, and never in the middle of a write; the first
    // one lets the microphone go wherever it is.
    let why = {
        let listening = listen(parts, params.rate, &heard, came, right);
        let writing = write(&mut tape, Order::Start(params), &heard, came, hub);
        match select(listening, writing).await {
            Either::First(never) => match never {},
            Either::Second(why) => why,
        }
    };
    (why, heard.into_inner().lost)
}

/// Somebody looks at the level: on its page, or while it records for an app.
fn is_shown((screen, sheet): (Id, Option<Id>)) -> bool {
    screen == Id::Recorder || sheet == Some(Id::AppAsks)
}

fn ms() -> u64 {
    Instant::now().as_millis()
}

/// Records until the owner stops it, or something else does.
async fn write(
    tape: &mut Tape<'_>,
    start: Order,
    heard: &RefCell<Heard<'_>>,
    came: &Signal<Cs, ()>,
    hub: &Hub,
) -> Option<Why> {
    // A file only for a microphone that is there.
    loop {
        came.wait().await;
        let h = heard.borrow();
        if let Some(words) = h.end {
            return Some(Why::Ear(words));
        }
        if h.len > 0 {
            break;
        }
    }
    let stamp = || hub.stamp.lock(Cell::get);
    let mounted;
    loop {
        card::give_way().await;
        let mut files = card::FILES.lock().await;
        let Some(files) = &mut *files else { return Some(Why::Card(Ended::CardFailed)) };
        // The room is counted only once on a card, but that can take seconds.
        if matches!(files.free_bytes_step().await, Err(hand_fs::Error::Again)) {
            continue;
        }
        mounted = card::MOUNTED.load(Ordering::Relaxed);
        if let Err(e) = tape.order(files, start, stamp(), ms()).await {
            return Some(Why::Card(e));
        }
        break;
    }
    let (mut told, mut told_at, mut stopped, mut known) = (None, Instant::MIN, false, 0);
    loop {
        let mut sound = [0; TASTE];
        loop {
            // It must be free again before anybody waits.
            let n = heard.borrow_mut().take(&mut sound);
            if n == 0 {
                break;
            }
            tape.feed(&mut sound[..n], ms());
            yield_now().await;
        }
        let (lost, end) = {
            let h = heard.borrow();
            (h.lost, h.end)
        };
        tape.lost(lost - core::mem::replace(&mut known, lost));
        let more = {
            card::give_way().await;
            let mut files = card::FILES.lock().await;
            let same = mounted == card::MOUNTED.load(Ordering::Relaxed);
            let Some(files) = files.as_mut().filter(|_| same) else {
                return Some(Why::Card(Ended::CardFailed));
            };
            while let Ok(o) = hub.orders.try_receive() {
                stopped |= o == Order::Stop;
                if let Err(e) = tape.order(files, o, stamp(), ms()).await {
                    return Some(Why::Card(e));
                }
            }
            if end.is_some() && !stopped {
                stopped = true;
                _ = tape.order(files, Order::Stop, stamp(), ms()).await;
            }
            match tape.step(files, stamp(), ms()).await {
                Ok(Work::Idle) => false,
                Ok(_) => true,
                Err(e) => return Some(Why::Card(e)),
            }
        };
        let now = tape.progress();
        if now.is_none() {
            return end.map(Why::Ear);
        }
        // Its page shows the level five times a second; elsewhere the time is
        // enough.
        let pause = Duration::from_millis(if is_shown(ui::open()) { 150 } else { 1000 });
        if now != told && told_at.elapsed() >= pause {
            (told, told_at) = (now, Instant::now());
            hub.news.lock(|n| *n.borrow_mut() = Some(News { now, ended: None }));
            // One that is busy asks for it later, and must not hold us up.
            _ = with_timeout(Duration::from_millis(5), input::send(input::What::Services)).await;
        }
        if more {
            // Or nobody else ever gets the card.
            Timer::after_millis(1).await;
        } else {
            _ = select3(came.wait(), hub.orders.ready_to_receive(), Timer::after_millis(100)).await;
        }
    }
}

// ------------------------------------------------------------ the microphone

/// Internal memory for what arrives: the descriptors, and behind them the
/// bytes. It is given back when this ends, so whatever writes into it has to
/// end before.
struct Room {
    block: NonNull<u8>,
    layout: Layout,
}

impl Room {
    fn take(pieces: usize) -> Option<(Self, DmaRxStreamBuf)> {
        let head = Layout::array::<DmaDescriptor>(pieces).ok()?;
        let (layout, at) = head.extend(Layout::array::<u8>(pieces * PIECE).ok()?).ok()?;
        let layout = layout.align_to(4).ok()?.pad_to_align();
        if esp_alloc::HEAP.free() < layout.size() + RESERVE {
            return None;
        }
        // SAFETY: the size is not zero.
        let block = NonNull::new(unsafe { esp_alloc::HEAP.alloc_zeroed(layout) })?;
        let room = Self { block, layout };
        // SAFETY: two parts of the block, each as long and as aligned as it was
        // asked for; zeros are an empty descriptor and silence. `listen` ends
        // the transfer before it lets the room go.
        let (descriptors, bytes) = unsafe {
            (
                core::slice::from_raw_parts_mut(block.cast::<DmaDescriptor>().as_ptr(), pieces),
                core::slice::from_raw_parts_mut(block.add(at).as_ptr(), pieces * PIECE),
            )
        };
        let parts = DmaAlignedMut::new(descriptors).ok().zip(DmaAlignedMut::new(bytes).ok());
        let buffer = parts.and_then(|(d, b)| DmaRxStreamBuf::new(d, b).ok())?;
        Some((room, buffer))
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        // SAFETY: from `alloc_zeroed` with the same layout, and nobody borrows
        // it any more.
        unsafe { esp_alloc::HEAP.dealloc(self.block.as_ptr(), self.layout) };
    }
}

/// Fills `heard` until it is dropped. `right` is the slot in which a microphone
/// was found: the pin that chooses it is not connected on this board (V1.1
/// schematic, page 4).
async fn listen(
    p: &mut Parts,
    rate: u32,
    heard: &RefCell<Heard<'_>>,
    came: &Signal<Cs, ()>,
    right: &mut bool,
) -> core::convert::Infallible {
    let words = match hear(p, rate, heard, came, right).await {
        Fault::Memory => NO_ROOM,
        Fault::Silent => "The microphone does not answer",
    };
    heard.borrow_mut().end = Some(words);
    came.signal(());
    core::future::pending().await
}

enum Fault {
    Memory,
    Silent,
}

async fn hear(p: &mut Parts, rate: u32, heard: &RefCell<Heard<'_>>, came: &Signal<Cs, ()>, right: &mut bool) -> Fault {
    let mut probe = Some(Probe::new(rate));
    let mut tried = 0;
    loop {
        // First, so that it goes last.
        let room = crate::bluetooth::with_room(|| Room::take(pieces(rate))).await;
        // Declared in this order, they go in the other.
        let Some((room, _resting)) = room else { return Fault::Memory };
        let (_room, buffer) = room;
        let mut rx = PdmRxConfig::new_pcm_default(Rate::from_hz(rate), PdmSlotMode::Mono);
        rx.slot.slot_mask = if *right { PdmSlotMask::RIGHT } else { PdmSlotMask::LEFT };
        // The microphone wants 1 to 3.25 MHz; the faster, the less noise.
        rx.clock.downsample_rate = if rate > 16_000 { PdmDownsampleRate::Dsr8s } else { PdmDownsampleRate::Dsr16s };
        let i2s = match I2s::new_pdm(p.i2s.reborrow(), p.dma.reborrow(), PdmConfig::rx_only(rx)) {
            Ok(i) => i,
            Err(e) => {
                println!("hand_error microphone {e:?}");
                return Fault::Silent;
            }
        };
        let rx = i2s.into_async().i2s_rx.with_clk(p.clock.reborrow()).with_din(p.data.reborrow()).build();
        let mut run = match rx.read(buffer) {
            Ok(run) => run,
            Err((e, ..)) => {
                println!("hand_error microphone {e:?}");
                return Fault::Silent;
            }
        };
        let (start, mut frames) = (Instant::now(), 0);
        loop {
            // An error says that the buffer was full once, and that it does not
            // go on by itself.
            let full = match with_timeout(LATE, run.wait_for_available_async()).await {
                Ok(result) => result.is_err(),
                Err(_) => return Fault::Silent,
            };
            loop {
                let mut sound = [0; 64];
                let n = {
                    let bytes = run.peek();
                    let n = (bytes.len() / 2).min(sound.len());
                    for (to, b) in sound.iter_mut().zip(bytes.as_chunks().0) {
                        *to = i16::from_le_bytes(*b);
                    }
                    n
                };
                if n == 0 {
                    break;
                }
                run.consume(n * 2);
                frames += n as u64;
                let mut sound = &sound[..n];
                if let Some(look) = &mut probe {
                    let (used, answer) = look.feed(sound);
                    sound = &sound[used..];
                    if let Some(there) = answer {
                        println!("hand_microphone right={right} there={there} loudest={}", look.loudest());
                        if !there {
                            break;
                        }
                        probe = None;
                    }
                }
                if probe.is_none() {
                    heard.borrow_mut().put(sound);
                }
            }
            if probe.is_none() {
                came.signal(());
            }
            if full {
                let meant = start.elapsed().as_micros() * u64::from(rate) / 1_000_000;
                heard.borrow_mut().lost += meant.saturating_sub(frames);
                break;
            }
            if probe.is_some_and(|p| p.is_over()) {
                // Nobody there: the other slot, once.
                tried += 1;
                if tried == 2 {
                    return Fault::Silent;
                }
                *right = !*right;
                probe = Some(Probe::new(rate));
                break;
            }
        }
    }
}

//! The player's threads: one reads the card, one decodes. What is played goes
//! on to [`crate::sound`], and what is pressed comes from the interface: see
//! `hand_music`, whose plan this follows.
use crate::{
    awake::{Turn, is_alone, round, turn},
    card, input, memory, mic, ui,
};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use embassy_futures::{
    join::join,
    select::{Either4, select4},
};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex as Cs, once_lock::OnceLock, signal::Signal};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_hal::system::Cpu;
use esp_rtos::{embassy::Executor, thread};
use hand_apps::{Id, Notice};
use hand_music::{Bench, Deck, Did, Engine, FRAMES, Loan, Memory, Music, Reader, STREAM, Shelf, Speaker};
use static_cell::StaticCell;

/// The model with the modem has no converter for sound, and the trials with
/// Bluetooth need the room: 180 KB of flash and 270 of PSRAM. What is left
/// here is the memory that the recorder borrows, and its thread.
pub const PLAYER: bool = !cfg!(any(feature = "cellular", feature = "bluetooth"));

/// Enough for MP3 and FLAC.
const ARENA: usize = 40 * 1024;

static DECK: OnceLock<&'static Deck<'static, Cs>> = OnceLock::new();
// Both take kilobytes, of which internal memory has none to spare.
static READER: Signal<Cs, &'static mut Reader<'static, Cs>> = Signal::new();
static ENGINE: Signal<Cs, &'static mut Engine<'static, Cs>> = Signal::new();

/// There is another card, or none.
pub static CARD: Signal<Cs, ()> = Signal::new();
/// The owner takes the card out: the player has none, though it is there.
static LEFT: AtomicBool = AtomicBool::new(false);
static KEEP: Signal<Cs, ()> = Signal::new();
static KEPT: Signal<Cs, ()> = Signal::new();

/// Everything it needs, 410 KB in PSRAM. On the large stack of the start.
pub fn make() -> Music<'static, Cs> {
    let deck: &'static Deck<'static, Cs> = memory::place(|| {
        let stream = memory::psram::<[u8; STREAM]>();
        let frames = memory::psram::<[AtomicU32; FRAMES]>();
        // SAFETY: PSRAM from `psram`; zeros are valid for both. Made in place,
        // for they would be a large part of any stack.
        let (stream, frames) = unsafe {
            stream.as_mut_ptr().write_bytes(0, 1);
            frames.as_mut_ptr().write_bytes(0, 1);
            (stream.assume_init_mut(), frames.assume_init_mut())
        };
        Deck::new(Memory { stream, frames })
    });
    if PLAYER {
        READER.signal(memory::place(|| deck.reader(memory::place(Shelf::default))));
        ENGINE.signal(memory::place(|| deck.engine(memory::place(|| [0; ARENA]), memory::place(Bench::new))));
    }
    _ = DECK.init(deck);
    deck.music()
}

/// The end of its way, for the converter. Once.
pub fn speaker() -> Option<Speaker<'static, Cs>> {
    DECK.try_get().map(|d| d.speaker())
}

/// Pauses it, for the bench.
#[cfg(not(feature = "release"))]
pub fn pause() {
    if let Some(d) = DECK.try_get() {
        d.music().pause();
    }
}

/// The memory for the bytes of songs, for the recorder. Nothing plays until it is dropped.
pub fn lend() -> Option<Loan<'static, Cs>> {
    DECK.try_get().and_then(|d| d.lend())
}

/// How often the sound ran out in the middle of a song.
pub fn starved() -> u32 {
    DECK.try_get().map_or(0, |d| d.starved())
}

type Work = core::pin::Pin<&'static mut dyn Future<Output = ()>>;

// Functions of their own: a future is made on the stack before it goes to PSRAM,
// and would take that room as long as the thread runs.
#[inline(never)]
fn reading() -> Work {
    // The recorder is here because it needs the card in the same way, and one
    // more thread or task would cost internal memory.
    if PLAYER {
        memory::far_away(async {
            join(read(), mic::record()).await;
        })
    } else {
        memory::far_away(mic::record())
    }
}

#[inline(never)]
fn decoding() -> Work {
    memory::far_away(async {
        ENGINE.wait().await.run().await;
    })
}

/// Starts both threads. The decoder stands above the network, so that a
/// handshake does not stop the music; it takes a quarter of the core at most.
pub fn start() {
    run::<{ 28 * 1024 }>("music", 1, reading);
    if PLAYER {
        run::<{ 10 * 1024 }>("decoder", 2, decoding);
    }
}

fn run<const STACK: usize>(name: &'static str, priority: usize, work: fn() -> Work) {
    static TASKS: [StaticCell<Executor>; 2] = [const { StaticCell::new() }; 2];
    // SAFETY: the bytes of a stack need not be initialised.
    let stack = unsafe { memory::psram::<thread::Stack<STACK>>().assume_init_mut() };
    memory::paint(name, stack);
    thread::ThreadSpawner::from_static(stack)
        .with_name(name)
        .with_priority(priority)
        .with_pinned_to(Cpu::ProCpu)
        .spawn(move || TASKS[priority - 1].init(Executor::new()).run(|s| s.spawn(memory::far(work()).unwrap())))
        .detach();
}

/// The part that has to do with the card.
async fn read() {
    let reader = READER.wait().await;
    let (mut mounted, mut second) = ((0, false), 0);
    loop {
        card::give_way().await;
        let did = {
            let mut files = card::FILES.lock().await;
            let _due = card::Due::soon();
            let left = LEFT.load(Ordering::Relaxed);
            let now = (card::MOUNTED.load(Ordering::Relaxed), left);
            if now != mounted {
                // The place in the song first, and no file of the library
                // stays open.
                if left
                    && now.0 == mounted.0
                    && let Some(card) = &mut *files
                {
                    reader.keep(card).await;
                }
                mounted = now;
                reader.set_card(files.is_some() && !left);
                if left {
                    KEPT.signal(());
                }
            }
            let keep = KEEP.try_take().is_some();
            let did = match files.as_mut().filter(|_| !left) {
                Some(card) if keep => {
                    reader.keep(card).await;
                    Did::default()
                }
                Some(card) => reader.step(card, Instant::now().as_millis() as u32).await,
                None => {
                    reader.share().await;
                    Did::default()
                }
            };
            if keep {
                KEPT.signal(());
            }
            did
        };
        // The time that has passed is on the player's screen only.
        let now = Instant::now().as_secs();
        let ticks = reader.plays() && now != second && ui::open().0 == Id::Music;
        if did.changed || ticks {
            second = now;
            input::send(input::What::Notice(Notice::Changed)).await;
        }
        if did.urgent {
            continue;
        }
        if did.more {
            // Or nobody else ever gets the card.
            Timer::after_millis(1).await;
            continue;
        }
        turn(Turn::Music);
        let plays = reader.plays();
        let rest = async {
            match () {
                () if plays => Timer::after_millis(100).await,
                () if is_alone() => round(60_000).await,
                () => Timer::after_secs(10).await,
            }
        };
        let woken = select4(reader.wanted(), KEEP.wait(), CARD.wait(), rest).await;
        if let Either4::Second(()) = woken {
            // It was taken out of there, and is wanted above.
            KEEP.signal(());
        }
    }
}

/// Before the power goes: writes down the place in the song. The sound may go
/// on.
pub async fn keep() {
    if PLAYER && DECK.is_set() {
        KEPT.reset();
        KEEP.signal(());
        _ = with_timeout(Duration::from_secs(1), KEPT.wait()).await;
    }
}

/// Writes the place down, stops, and leaves the card alone. False if that
/// takes too long.
pub async fn let_go() -> bool {
    if !PLAYER || !DECK.is_set() {
        return true;
    }
    KEPT.reset();
    LEFT.store(true, Ordering::Relaxed);
    CARD.signal(());
    with_timeout(Duration::from_secs(5), KEPT.wait()).await.is_ok()
}

/// The player may use the card again.
pub fn come_back() {
    LEFT.store(false, Ordering::Relaxed);
    CARD.signal(());
}

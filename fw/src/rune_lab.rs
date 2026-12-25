//! `rune WHAT` on the bench: runs programs in the image without the
//! interface and prints what comes back. `work N` looks for N stamps, one
//! after the other. Both beside the console, so that it can scroll meanwhile.
use crate::{
    console::Line,
    measure::Dice,
    rune,
    stamp::{self, Outcome},
};
use core::{
    cell::Cell,
    str::SplitWhitespace,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};
use embassy_futures::select::{Either, select};
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex},
    channel::Channel,
    signal::Signal,
};
use embassy_time::{Duration, Instant, Timer};
use esp_println::println;
use hand_rns::stamp::{Job, Work};
use hand_rune_abi::{
    bytes::Writer,
    host,
    link::Link,
    msg::{Compiled, MESSAGE_MAX, Problem, Purpose, Run, from_rune, to_rune},
};

const PROGRAMS: [(&str, &str); 10] = [
    ("tip", include_str!("../../crates/hand-rune/apps/tip/main.rn")),
    ("habits", include_str!("../../crates/hand-rune/apps/habits/main.rn")),
    ("track", include_str!("../../crates/hand-rune/apps/track/main.rn")),
    ("snake", include_str!("../../crates/hand-rune/apps/snake/main.rn")),
    ("weather", include_str!("../../crates/hand-rune/apps/weather/main.rn")),
    ("sum", "pub fn main() { let n = 0; for i in 0..100000 { n += i; } println!(\"{n}\"); }"),
    ("endless", "pub fn main() { loop { } }"),
    ("deep", "fn f(n) { 1 + f(n + 1) } pub fn main() { println!(\"{}\", f(0)); }"),
    ("sorting", "pub fn main() { d(0); } fn d(n) { let v = [3, 1, 2]; v.sort_by(|a, b| { d(n + 1); a.cmp(b) }); }"),
    ("nested", "pub fn main() { f(1); } fn f(n) { let v = [2, 1]; v.sort_by(|a, b| { f(n); a.cmp(b) }); }"),
];

pub static ASK: Channel<CriticalSectionRawMutex, Line, 2> = Channel::new();

#[embassy_executor::task]
pub async fn task() {
    loop {
        let line = ASK.receive().await;
        let mut words = line.text().split_whitespace();
        match words.next() {
            Some("work") => work(words.next().and_then(|w| w.parse().ok()).unwrap_or(1)).await,
            _ => run(words).await,
        }
        println!("hand_rune done");
    }
}

static CRASH: AtomicBool = AtomicBool::new(false);

/// In Rune's thread: a wild access, as a fault in the image would make it.
pub fn maybe_crash() {
    if CRASH.load(Ordering::Relaxed) {
        // SAFETY: none, this is the test of the fall.
        unsafe { core::ptr::read_volatile(core::hint::black_box(4) as *const u32) };
    }
}

pub static NEWS: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// With a link of the bench's own: the interface's apps are cut off from now
/// on, until the device starts again.
async fn start() -> rune::State {
    static RING: Mutex<CriticalSectionRawMutex, Cell<Option<&'static [AtomicU32]>>> = Mutex::new(Cell::new(None));
    let ring = RING.lock(Cell::get).unwrap_or_else(|| {
        let new: &'static [AtomicU32] =
            crate::memory::psram::<[AtomicU32; rune::LINK_WORDS]>().write([const { AtomicU32::new(0) }; _]);
        RING.lock(|r| r.set(Some(new)));
        new
    });
    rune::start(ring, true).await
}

async fn work(n: u32) {
    let start = Instant::now();
    for _ in 0..n {
        // 2^17 tries on average, two thirds of a second.
        stamp::begin(Job::new(&[&[7; 90]], Work(17 * 256), &mut Dice));
        if !matches!(stamp::OUTCOME.wait().await, Outcome::Found(_)) {
            println!("hand_error no stamp");
        }
    }
    println!("hand_work stamps={n} ms={}", start.elapsed().as_millis());
    // And one that is put away.
    stamp::begin(Job::new(&[&[7; 90]], Work(60 * 256), &mut Dice));
    Timer::after_millis(50).await;
    stamp::pause();
    let kept = matches!(stamp::OUTCOME.wait().await, Outcome::Paused(j) if j.least() == Work(60 * 256));
    println!("hand_work paused={kept}");
}

/// `rune start`, `end`, `state`; `rune NAME [MS]` runs a program for so long;
/// `rune cut` ends the thread in the middle of compiling and starts again.
async fn run(mut words: SplitWhitespace<'_>) {
    let what = words.next().unwrap_or("state");
    let before = Instant::now();
    match what {
        "state" => {}
        "start" => _ = start().await,
        "end" => rune::end().await,
        "crash" => {
            CRASH.store(true, Ordering::Relaxed);
            _ = send(PROGRAMS[1].1);
        }
        "cut" => {
            _ = send(PROGRAMS[1].1);
            Timer::after_millis(200).await;
            _ = start().await;
        }
        name => match PROGRAMS.iter().find(|p| p.0 == name) {
            Some((_, source)) => {
                let ms = words.next().and_then(|w| w.parse().ok()).unwrap_or(1500);
                program(source, Duration::from_millis(ms)).await;
            }
            None => println!("hand_error no such program"),
        },
    }
    println!("hand_rune {what} state={:?} ms={}", rune::state(), before.elapsed().as_millis());
}

/// The same for sending and receiving: only until the next call.
fn buffer() -> &'static mut [u8] {
    // SAFETY: bytes, which are valid with any value.
    unsafe { crate::memory::scratch::<[u8; MESSAGE_MAX]>().assume_init_mut() }
}

/// The link remembers which run was stopped, so no number comes twice.
static RUN: AtomicU32 = AtomicU32::new(0);

fn send(source: &str) -> Option<(Link<'static>, u32)> {
    let link = rune::link()?;
    let run = RUN.fetch_add(1, Ordering::Relaxed) + 1;
    let mut w = Writer::new(buffer());
    Run { run, file: "main.rn", source, ..host::usual(Purpose::Open) }.write(&mut w);
    rune::COMPILING.store(true, Ordering::Relaxed);
    link.send(to_rune::RUN, &[w.done()?]).ok()?;
    rune::wake();
    Some((link, run))
}

async fn program(source: &str, time: Duration) {
    if rune::state() != rune::State::On {
        start().await;
    }
    let start = Instant::now();
    let Some((link, run)) = send(source) else { return println!("hand_error rune takes nothing") };
    let ms = || start.elapsed().as_millis();
    let (mut pages, mut calls) = (0, 0);
    let mut end = Timer::at(start + time);
    let mut last = false;
    loop {
        let inbox = buffer();
        while let Ok(Some((kind, len))) = link.receive(inbox) {
            let b = &inbox[..len];
            if matches!(kind, from_rune::COMPILED | from_rune::ENDED) {
                rune::COMPILING.store(false, Ordering::Relaxed);
            }
            match kind {
                from_rune::PAGE => {
                    if pages == 0 {
                        println!("hand_rune page ms={} bytes={len}", ms());
                    }
                    pages += 1;
                    // As if it were on the screen at once.
                    _ = link.send(to_rune::SHOWN, &[&run.to_le_bytes()]);
                    rune::wake();
                }
                from_rune::COMPILED => println!("hand_rune compiled ms={} {:?}", ms(), Compiled::read(b)),
                from_rune::PROBLEM => println!("hand_rune problem ms={} {:?}", ms(), Problem::read(b)),
                from_rune::PRINT => println!("hand_rune print ms={} {:?}", ms(), b.get(10..).map(str::from_utf8)),
                from_rune::CALL => calls += 1,
                from_rune::ENDED => {
                    return println!("hand_rune ended ms={} well={:?} pages={pages} calls={calls}", ms(), b.get(4));
                }
                other => println!("hand_rune message={other} ms={} bytes={len}", ms()),
            }
        }
        match select(NEWS.wait(), &mut end).await {
            Either::First(()) => {}
            Either::Second(()) if last => return println!("hand_rune does not end pages={pages}"),
            Either::Second(()) => {
                // First politely, as the interface does it.
                _ = link.send(to_rune::CLOSE, &[&run.to_le_bytes()]);
                rune::wake();
                Timer::after_millis(500).await;
                if !link.has_news() {
                    link.stop(run);
                }
                (last, end) = (true, Timer::after_secs(2));
            }
        }
    }
}

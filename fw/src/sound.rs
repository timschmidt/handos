//! Sound: the headphone converter on its three lines, and what it is fed with.
//!
//! What sounds, and how loud, is worked out in `hand-sound`. Here is a task on
//! the thread of the hardware that carries it to the converter by DMA, and a
//! thread below everybody's notice that turns text into speech.
//!
//! The converter is off unless something sounds: its half with the amplifier
//! has no supply, no clock runs, and the buffer is back in the heap. Internal
//! memory is short, and only that can be read while the flash is erased, which
//! stops both processors for 46 ms.
//!
//! Only for the audio model: on the other one the modem hangs on these pins.
//! The board does not say which it is.
use crate::{memory, system::System};
use core::{
    alloc::{GlobalAlloc as _, Layout},
    cell::Cell,
    ptr::NonNull,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};
use embassy_futures::yield_now;
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs},
    once_lock::OnceLock,
    signal::Signal,
};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_hal::{
    dma::{DmaDescriptor, DmaTxStreamBuf, aligned::DmaAlignedMut},
    gpio::Output,
    i2s::master::{Channels, DataFormat, I2s, TdmConfig},
    peripherals::{DMA_CH1, GPIO7, GPIO8, GPIO9, I2S0},
    system::Cpu,
    time::Rate,
};
use esp_rtos::{embassy::Executor, thread};
use hand_apps::{
    Narrator,
    services::{Device as _, Flag, Level, Pref, Settings as _},
    strings::EN,
};
use hand_board::audio::{Action, START, STOP};
use hand_dsp::meter::{Levels, db10};
use hand_sound::{Kind, Output as Sum, RATE, Rules, Tone, Voice, output::to_16};
use static_cell::StaticCell;

type Line = hand_sound::Line<Cs>;

pub struct Parts {
    pub i2s: I2S0<'static>,
    pub dma: DMA_CH1<'static>,
    pub bit_clock: GPIO7<'static>,
    pub data: GPIO8<'static>,
    pub left_right: GPIO9<'static>,
    /// Low: the 4.2 V converter is off.
    pub power: Output<'static>,
}

/// Bytes of a piece: 16 ms, as one sample of 16 bits serves both sides.
const PIECE: usize = 1024;
/// 96 ms: an erased sector takes 46, and the piece that is being played does
/// not count.
const PIECES: usize = 6;
const BUFFER: usize = PIECE * PIECES;
/// Bytes that sound in a millisecond.
const PER_MS: usize = RATE as usize * 2 / 1000;
/// The radio stops the whole device if it finds none, so it keeps so much.
const RESERVE: usize = 8 * 1024;
/// The converter stays on so long after the last sound: a sentence may follow.
const LINGER_MS: usize = 2000;
/// No memory, or a fault: when to try again.
const AGAIN: Duration = Duration::from_secs(1);
/// Longer than any piece takes: something is wrong with the interrupt.
const LATE: Duration = Duration::from_millis(24);

/// The buffer would be empty twice by then.
const STUCK_MS: u32 = 200;

static LINE: OnceLock<&'static Line> = OnceLock::new();
static VOICE: Signal<Cs, &'static mut Voice> = Signal::new();
static SUM: Signal<Cs, &'static mut Sum> = Signal::new();

/// The converter's clocks ran and the DMA took its bytes, once.
static WORKS: AtomicBool = AtomicBool::new(false);
static SOUNDS: AtomicBool = AtomicBool::new(false);
/// When the buffer was filled last, in milliseconds since the start.
static FILLED_AT: AtomicU32 = AtomicU32::new(0);
static FILLED: Signal<Cs, ()> = Signal::new();

/// Since the last [`report`].
#[derive(Clone, Copy)]
struct Counts {
    /// The converter was switched on.
    starts: u32,
    /// The buffer ran empty while something sounded.
    underruns: u32,
    /// No memory for the buffer.
    refused: u32,
    /// The longest time between two fillings, and the least that was left.
    longest_ms: u32,
    low_ms: u32,
    /// The longest filling, in microseconds.
    work_us: u32,
    levels: Levels,
}
const NONE: Counts = Counts {
    starts: 0,
    underruns: 0,
    refused: 0,
    longest_ms: 0,
    low_ms: (BUFFER / PER_MS) as u32,
    work_us: 0,
    levels: Levels { peak: [0; 2], rms: [0; 2], clipped: 0, frames: 0 },
};
static COUNTS: Mutex<Cs, Cell<Counts>> = Mutex::new(Cell::new(NONE));

fn count(f: impl FnOnce(&mut Counts)) {
    COUNTS.lock(|c| {
        let mut all = c.get();
        f(&mut all);
        c.set(all);
    });
}

/// The large things, 110 KB. Made on the large stack of the start, before
/// anybody can want a sound.
pub fn prepare() {
    VOICE.signal(memory::place(Voice::new));
    SUM.signal(memory::place(|| Sum::new(RATE)));
    _ = LINE.init(memory::place(Line::new));
}

// ------------------------------------------------------------ the converter

/// What lies in internal memory while something sounds.
#[repr(C, align(4))]
struct Block {
    descriptors: [DmaDescriptor; PIECES],
    bytes: [u8; BUFFER],
}
const BLOCK: Layout = Layout::new::<Block>();

/// A [`Block`] of the heap, and the buffer that borrows it.
struct Room {
    block: NonNull<Block>,
}

impl Room {
    fn take() -> Option<(Self, DmaTxStreamBuf)> {
        if esp_alloc::HEAP.free() < BLOCK.size() + RESERVE {
            return None;
        }
        // SAFETY: the size is not zero.
        let block = NonNull::new(unsafe { esp_alloc::HEAP.alloc_zeroed(BLOCK) }.cast::<Block>())?;
        let room = Self { block };
        // SAFETY: large enough and aligned, for the heap was asked for that;
        // zeros are an empty descriptor and silence. It lives until `back`,
        // which wants the buffer that holds these borrows.
        let Block { descriptors, bytes } = unsafe { &mut *block.as_ptr() };
        let parts = DmaAlignedMut::new(descriptors).ok().zip(DmaAlignedMut::new(bytes).ok());
        let buffer = parts.and_then(|(d, b)| DmaTxStreamBuf::new(d.unsize(), b.unsize()).ok());
        match buffer {
            Some(b) => Some((room, b)),
            None => {
                room.free();
                None
            }
        }
    }

    /// Gives the memory back. The buffer that borrows it ends here, and no
    /// transfer runs any more: that would hold the buffer.
    fn back(self, _: DmaTxStreamBuf) {
        self.free();
    }

    fn free(self) {
        // SAFETY: from `alloc_zeroed` with the same layout, and nobody borrows
        // it any more.
        unsafe { esp_alloc::HEAP.dealloc(self.block.as_ptr().cast(), BLOCK) };
    }
}

/// The frames of silence in one of the two sequences, and the milliseconds in
/// which nothing may happen.
const fn sequence(all: &[Action]) -> (usize, u64) {
    let (mut frames, mut ms, mut i) = (0, 0, 0);
    while i < all.len() {
        match all[i] {
            Action::Silence { frames: n } => frames += n as usize,
            Action::Wait { ms: n } => ms += n as u64,
            // Every sound begins and ends softly by itself.
            Action::Power(_) | Action::Clocks(_) | Action::Fade { .. } => {}
        }
        i += 1;
    }
    (frames, ms)
}
const BEFORE: (usize, u64) = sequence(&START);
const AFTER: (usize, u64) = sequence(&STOP);

/// Makes the bytes for the converter.
struct Feed<'a> {
    /// Nothing for silence. What is wanted meanwhile then waits, and does not
    /// get lost.
    sum: Option<&'a mut Sum>,
    line: &'static Line,
    /// Frames of silence that come first.
    first: usize,
    /// Bytes of silence since the last sound.
    quiet: usize,
}

impl Feed<'_> {
    /// Fills at most one piece.
    fn fill(&mut self, out: &mut [u8]) -> usize {
        let start = Instant::now();
        let n = out.len().min(PIECE) / 2 * 2;
        // The stack of this thread is small.
        for part in out[..n].chunks_mut(2 * 64) {
            let frames = part.len() / 2;
            if self.first >= frames {
                self.first -= frames;
                part.fill(0);
                continue;
            }
            let mut all = [[0; 2]; 64];
            let sounds = self.sum.as_mut().is_some_and(|s| s.fill(self.line, &mut all[..frames], false));
            self.quiet = if sounds { 0 } else { self.quiet + part.len() };
            for (to, f) in part.as_chunks_mut::<2>().0.iter_mut().zip(&all) {
                *to = to_16(f[0]).to_le_bytes();
            }
        }
        let us = start.elapsed().as_micros() as u32;
        count(|c| c.work_us = c.work_us.max(us));
        n
    }

    /// The converter can go.
    fn is_over(&self) -> bool {
        self.first == 0 && self.quiet > LINGER_MS * PER_MS + AFTER.0 * 2
    }
}

/// On the thread of the hardware.
#[embassy_executor::task]
pub async fn run(mut p: Parts) {
    let line = *LINE.get().await;
    let sum = SUM.wait().await;
    // In silence and without the amplifier's supply, only to know whether it
    // works. The interface shows no volume before.
    for _ in 0..5 {
        let mut feed = Feed { sum: None, line, first: BEFORE.0 + BUFFER / 2, quiet: usize::MAX / 2 };
        let room = Room::take();
        if let Some(room) = room
            && play(&mut p, room, &mut feed).await
        {
            WORKS.store(true, Ordering::Relaxed);
            println!("hand_sound ready");
            crate::input::send(crate::input::What::Services).await;
            break;
        }
        Timer::after(AGAIN).await;
    }
    if !WORKS.load(Ordering::Relaxed) {
        println!("hand_error sound: the converter does not start");
    }
    loop {
        while !sum.is_wanted(line) {
            line.wake.wait().await;
        }
        let mut done = false;
        if let Some(room) = Room::take() {
            count(|c| c.starts += 1);
            p.power.set_high();
            Timer::after_millis(BEFORE.1).await;
            done = play(&mut p, room, &mut Feed { sum: Some(&mut *sum), line, first: BEFORE.0, quiet: 0 }).await;
            Timer::after_millis(AFTER.1).await;
            p.power.set_low();
        }
        if !done {
            // An alarm still wants to be heard, later; a click does not.
            println!("hand_error sound: not now, heap free={}", esp_alloc::HEAP.free());
            count(|c| c.refused += 1);
            sum.give_up(line);
            Timer::after(AGAIN).await;
        }
        let levels = sum.take_levels();
        count(|c| c.levels = levels);
    }
}

/// Runs the clocks until nothing sounds any more. False if they do not start.
async fn play(p: &mut Parts, (room, mut buffer): (Room, DmaTxStreamBuf), feed: &mut Feed<'_>) -> bool {
    let config = TdmConfig::new_tdm_philips()
        .with_sample_rate(Rate::from_hz(RATE))
        .with_data_format(DataFormat::Data32Channel16)
        .with_channels(Channels::MONO);
    // Set up anew each time: without it no clock runs in the chip either.
    let Ok(i2s) = I2s::new(p.i2s.reborrow(), p.dma.reborrow(), config) else {
        room.back(buffer);
        return false;
    };
    let mut tx = i2s
        .into_async()
        .i2s_tx
        .with_bclk(p.bit_clock.reborrow())
        .with_ws(p.left_right.reborrow())
        .with_dout(p.data.reborrow())
        .build();
    let mut good = true;
    while good && !feed.is_over() {
        while buffer.push_with(|b| feed.fill(b)) > 0 {}
        let mut run = match tx.write(buffer) {
            Ok(run) => run,
            Err((e, back, b)) => {
                println!("hand_error sound {e:?}");
                (tx, buffer, good) = (back, b, false);
                continue;
            }
        };
        filled();
        SOUNDS.store(true, Ordering::Relaxed);
        let mut last = Instant::now();
        while !feed.is_over() {
            // An error says that it came to the end of what it had. Afterwards
            // it does not go on by itself.
            let ended = matches!(with_timeout(LATE, run.wait_for_available_async()).await, Ok(Err(_)));
            let free = run.available_bytes();
            let waited = last.elapsed().as_millis() as u32;
            if free == 0 && !ended {
                // Nothing was taken. If that goes on, no clock runs.
                good = waited < STUCK_MS;
                if good { continue } else { break }
            }
            last = Instant::now();
            count(|c| {
                c.longest_ms = c.longest_ms.max(waited);
                c.low_ms = c.low_ms.min((BUFFER.saturating_sub(free) / PER_MS) as u32);
            });
            if ended || free >= BUFFER {
                count(|c| c.underruns += 1);
                break;
            }
            while run.available_bytes() > 0 && run.push_with(|b| feed.fill(b)) > 0 {
                // For the display and the keys, which are on this thread too.
                yield_now().await;
            }
            filled();
        }
        SOUNDS.store(false, Ordering::Relaxed);
        FILLED.signal(());
        (tx, buffer) = run.stop();
    }
    drop(tx);
    room.back(buffer);
    good
}

fn filled() {
    FILLED_AT.store(Instant::now().as_millis() as u32, Ordering::Relaxed);
    FILLED.signal(());
}

/// For whoever changes the flash, between two steps and without holding the
/// chip: both processors stood still, and the buffer may need its turn before
/// they do so again. It lets other tasks run in any case.
pub async fn let_it_fill() {
    yield_now().await;
    let since = || (Instant::now().as_millis() as u32).wrapping_sub(FILLED_AT.load(Ordering::Relaxed));
    if SOUNDS.load(Ordering::Relaxed) && since() > (PIECE / PER_MS) as u32 + 2 {
        FILLED.reset();
        _ = with_timeout(LATE, FILLED.wait()).await;
    }
}

// ------------------------------------------------------------------ the voice

type Stack = thread::Stack<{ 24 * 1024 }>;

/// The thread that speaks. It has the priority of the network and of the main
/// thread, which share the time with it, and half a second in hand.
pub fn start() {
    static TASKS: StaticCell<Executor> = StaticCell::new();
    // SAFETY: the bytes of a stack need not be initialised.
    let stack = unsafe { memory::psram::<Stack>().assume_init_mut() };
    memory::paint("sound", stack);
    thread::ThreadSpawner::from_static(stack)
        .with_name("sound")
        .with_priority(1)
        .with_pinned_to(Cpu::ProCpu)
        .spawn(|| {
            TASKS.init(Executor::new()).run(|s| {
                s.spawn(memory::far(memory::far_away(speak())).unwrap());
                s.spawn(memory::wiper("sound", &memory::LOCKED[2]).unwrap());
            })
        })
        .detach();
}

async fn speak() {
    let (line, voice) = (*LINE.get().await, VOICE.wait().await);
    voice.run(line, async || Timer::after_millis(20).await).await;
}

// -------------------------------------------------------------- the interface

/// Something sounds now.
#[cfg(feature = "doze")]
pub fn is_playing() -> bool {
    SOUNDS.load(Ordering::Relaxed)
}

/// Sound comes out of this device, as far as it can tell.
pub fn works() -> bool {
    WORKS.load(Ordering::Relaxed)
}

fn gain(sys: &System, kind: Kind) -> Option<f32> {
    let volume = sys.level(Level::Volume).clamp(0, 100) as u8;
    Rules { volume, silent: sys.flag(Flag::Silent), night: sys.flag(Flag::Night) }.gain(kind)
}

fn line() -> Option<&'static Line> {
    LINE.try_get().copied().filter(|_| works())
}

/// An alarm rings until this is called with `false`, or for five minutes.
pub fn alarm(sys: &System, rings: bool) {
    let Some(line) = LINE.try_get() else { return };
    let tone = Tone::alarm(sys.pref(Pref::AlarmSound));
    line.alarm(gain(sys, Kind::Alarm).filter(|_| rings).map(|g| (tone, g)));
}

/// A message came.
pub fn message(sys: &System) {
    if let (Some(line), Some(tone), Some(g)) =
        (line(), Tone::message(sys.pref(Pref::MessageSound)), gain(sys, Kind::Message))
    {
        line.play(tone, g);
    }
}

/// What the settings have chosen: the sound of a message, and one round of an
/// alarm. The first at its volume by day: it is to be judged.
pub fn try_both(sys: &System) {
    let Some(line) = line() else { return };
    let message = Tone::message(sys.pref(Pref::MessageSound)).zip(gain(sys, Kind::App));
    let alarm = Some(Tone::alarm(sys.pref(Pref::AlarmSound))).zip(gain(sys, Kind::Alarm));
    line.play_two([message, alarm]);
}

/// A program's beep.
pub fn beep(sys: &System, hertz: u16, ms: u16) {
    if let (Some(line), Some(g)) = (line(), gain(sys, Kind::App)) {
        line.play(Tone::Beep { hertz, ms }, g);
    }
}

/// A program's file.
pub fn file(sys: &System, program: u32, name: &str) {
    if let (Some(line), Some(g)) = (line(), gain(sys, Kind::App)) {
        _ = sys.sound(program, name, |wav| line.file(wav, g));
    }
}

/// The screen reader's turn, when nothing has moved for a moment.
pub fn say(sys: &System, narrator: &mut Narrator, now: u64) {
    let Some(text) = narrator.say(now, &EN) else { return };
    let Some(line) = line() else { return };
    match gain(sys, Kind::Speech) {
        Some(g) => line.say(text, sys.pref(Pref::SpeechRate), g),
        None => line.hush(),
    }
}

/// Nothing more is said, and nothing of it stays in memory.
pub fn hush() {
    if let Some(line) = LINE.try_get() {
        line.hush();
    }
}

// ------------------------------------------------------------------ the bench

/// Above this a test is short: nobody knows yet how loud it is in an ear.
const LONG_PERCENT: u32 = 10;
const SHORT_MS: u32 = 2000;

/// `sound`: what was counted since the last call. `sound tone HERTZ MS
/// PERCENT`: a sine of so much of full scale, whatever the volume is.
#[cfg(not(feature = "release"))]
pub fn command<'a>(mut words: impl Iterator<Item = &'a str>) {
    match words.next() {
        None => report(),
        Some("off") => {
            if let Some(line) = LINE.try_get() {
                line.alarm(None);
                line.quiet();
                line.hush();
            }
            println!("hand_ok");
        }
        Some("tone") => {
            let mut number = |or: u32| words.next().map_or(Some(or), |w| w.parse().ok());
            let (Some(hertz), Some(ms), Some(percent)) = (number(440), number(1000), number(LONG_PERCENT)) else {
                return println!("hand_error sound tone HERTZ MS PERCENT");
            };
            let Some(line) = line() else { return println!("hand_error the converter has not started") };
            let hertz = hertz.min(u16::MAX.into()) as u16;
            let percent = percent.min(hand_sound::tone::TEST_MOST.into());
            let ms = if percent > LONG_PERCENT { ms.min(SHORT_MS) } else { ms };
            println!("hand_ok {hertz} Hz, {ms} ms, {percent} %");
            line.play(Tone::Test { hertz, ms, percent: percent as u8 }, 1.);
        }
        Some(_) => println!("hand_error sound, sound tone, or sound off"),
    }
}

/// Levels in tenths of a decibel below full scale: those of the last time that
/// the converter was on, from its start to its end.
#[cfg(not(feature = "release"))]
fn report() {
    let c = COUNTS.lock(|c| {
        let all = c.get();
        c.set(Counts { levels: all.levels, ..NONE });
        all
    });
    let gaps = LINE.try_get().map_or(0, |l| l.take_gaps());
    println!(
        "hand_sound works={} on={} starts={} underruns={} speech_gaps={gaps} refused={} longest_ms={} low_ms={} of={} \
         work_us={}",
        works(),
        SOUNDS.load(Ordering::Relaxed),
        c.starts,
        c.underruns,
        c.refused,
        c.longest_ms,
        c.low_ms,
        BUFFER / PER_MS,
        c.work_us
    );
    let l = c.levels;
    println!(
        "hand_sound peak_db10={} rms_db10={} clipped={} ms={}",
        db10(l.peak[0]),
        db10(l.rms[0]),
        l.clipped,
        l.frames / (RATE / 1000)
    );
}

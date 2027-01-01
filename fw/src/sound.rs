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
use crate::{memory, music, system::System};
use core::{
    alloc::{GlobalAlloc as _, Layout},
    cell::Cell,
    ptr::NonNull,
    sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering},
};
use embassy_futures::{select::select, yield_now};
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
    peripherals::{DMA_CH1, GPIO7, GPIO8, GPIO9, I2S1},
    system::Cpu,
    time::Rate,
};
use esp_rtos::{embassy::Executor, thread};
use hand_apps::{
    Narrator,
    services::{Device as _, Flag, Level, MODEL_4G, MODEL_AUDIO, Pref, Settings as _},
    strings::EN,
};
use hand_board::audio::{Action, START, STOP};
use hand_dsp::meter::{Levels, db10};
use hand_music::Out;
use hand_sound::{Kind, Lexicon, Output as Sum, RATE, Rules, Tone, Voice, output::to_16};
use static_cell::StaticCell;

type Line = hand_sound::Line<Cs>;

pub struct Parts {
    pub i2s: I2S1<'static>,
    pub dma: DMA_CH1<'static>,
    pub bit_clock: GPIO7<'static>,
    pub data: GPIO8<'static>,
    pub left_right: GPIO9<'static>,
    /// Low: the 4.2 V converter is off.
    pub power: Output<'static>,
}

/// Bytes of a piece: what is played in one go, and is free again after that.
const PIECE: usize = 1024;

/// How the converter runs.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Shape {
    rate: u32,
    /// With music, left and right differ. Everything else is one sample for
    /// both, which takes half the memory.
    music: bool,
}

/// 6 KB last for 96 ms: an erased sector takes 46, and the piece that is being
/// played does not count.
const TONES: Shape = Shape { rate: RATE, music: false };

impl Shape {
    const fn frame(self) -> usize {
        if self.music { 4 } else { 2 }
    }

    /// For how long so many bytes last.
    const fn ms(self, bytes: usize) -> u32 {
        (bytes * 1000 / self.frame()) as u32 / self.rate
    }

    /// How many pieces the buffer has, and how many do if memory is short: with
    /// 8, music at 44.1 kHz just lasts while one sector is erased.
    const fn pieces(self) -> [usize; 2] {
        if self.music { [12, 8] } else { [6, 6] }
    }
}

// What internal memory there is for the radios, the converter and https: the
// heap of 102 KB. Measured on the unit, in KB: Wi-Fi 42, with Bluetooth 77. A
// connection with https needs up to 28, music 12.2, all else 6.1. With Wi-Fi
// alone everything fits together; with Bluetooth too, not even https alone. So
// Bluetooth rests for whoever finds too little: see `bluetooth`.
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
/// See [`allow`].
static MAY: AtomicBool = AtomicBool::new(false);
static ALLOWED: Signal<Cs, ()> = Signal::new();
static SOUNDS: AtomicBool = AtomicBool::new(false);
/// The buffer has been taken: nothing, or for what.
static HOLDS: AtomicU8 = AtomicU8::new(FREE);
const FREE: u8 = 0;
const FOR_TONES: u8 = 1;
const FOR_MUSIC: u8 = 2;
/// Somebody waits for that memory.
static HASTE: AtomicBool = AtomicBool::new(false);
/// The length of a piece, in milliseconds.
static PIECE_MS: AtomicU32 = AtomicU32::new(16);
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
/// Nothing sounded.
const NO_LOW: u32 = u32::MAX;
const NONE: Counts = Counts {
    starts: 0,
    underruns: 0,
    refused: 0,
    longest_ms: 0,
    low_ms: NO_LOW,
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
    // Whoever waits for one of the others takes this too.
    _ = LINE.init(memory::place(Line::new));
    VOICE.signal(memory::place(Voice::new));
    SUM.signal(memory::place(|| Sum::new(RATE)));
}

// ------------------------------------------------------------ the converter

/// What lies in internal memory while something sounds: the descriptors, and
/// behind them the bytes.
struct Room {
    block: NonNull<u8>,
    layout: Layout,
}

impl Room {
    fn take(shape: Shape) -> Option<(Self, DmaTxStreamBuf)> {
        shape.pieces().into_iter().find_map(|n| Self::of(n, if shape.music { FOR_MUSIC } else { FOR_TONES }))
    }

    fn of(pieces: usize, what: u8) -> Option<(Self, DmaTxStreamBuf)> {
        let head = Layout::array::<DmaDescriptor>(pieces).ok()?;
        let (layout, at) = head.extend(Layout::array::<u8>(pieces * PIECE).ok()?).ok()?;
        let layout = layout.align_to(4).ok()?.pad_to_align();
        if esp_alloc::HEAP.free() < layout.size() + RESERVE {
            return None;
        }
        // SAFETY: the size is not zero.
        let block = NonNull::new(unsafe { esp_alloc::HEAP.alloc_zeroed(layout) })?;
        let room = Self { block, layout };
        HOLDS.store(what, Ordering::Relaxed);
        // SAFETY: two parts of the block, each as long and as aligned as it was
        // asked for; zeros are an empty descriptor and silence. They live until
        // `back`, which wants the buffer that holds these borrows.
        let (descriptors, bytes) = unsafe {
            (
                core::slice::from_raw_parts_mut(block.cast::<DmaDescriptor>().as_ptr(), pieces),
                core::slice::from_raw_parts_mut(block.add(at).as_ptr(), pieces * PIECE),
            )
        };
        let parts = DmaAlignedMut::new(descriptors).ok().zip(DmaAlignedMut::new(bytes).ok());
        match parts.and_then(|(d, b)| DmaTxStreamBuf::new(d, b).ok()) {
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
        unsafe { esp_alloc::HEAP.dealloc(self.block.as_ptr(), self.layout) };
        HOLDS.store(FREE, Ordering::Relaxed);
    }
}

/// For whoever is about to need so much of the heap: waits until the converter
/// has given its buffer back, if it only holds it for a tone or a sentence, or
/// because more could follow. Music and alarms are not ended for this. False if
/// there is not enough even so; then the caller has to say that it was memory
/// and not, say, the network.
pub async fn make_room(bytes: usize) -> bool {
    let start = Instant::now();
    let enough = || esp_alloc::HEAP.free() >= bytes;
    // Music that has ended lets go at once, and other music not at all.
    let patience = || match HOLDS.load(Ordering::Relaxed) {
        FREE => Duration::MIN,
        FOR_TONES => PATIENCE,
        _ => Duration::from_millis(300),
    };
    while !enough() && start.elapsed() < patience() {
        HASTE.store(true, Ordering::Relaxed);
        Timer::after_millis(20).await;
    }
    HASTE.store(false, Ordering::Relaxed);
    enough()
}
/// As long as the longest of the short tones, but no more: somebody waits for
/// an answer from the network.
const PATIENCE: Duration = Duration::from_secs(5);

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

type Speaker = hand_music::Speaker<'static, Cs>;

/// Makes the bytes for the converter.
struct Feed<'a> {
    shape: Shape,
    /// Nothing for silence. What is wanted meanwhile then waits, and does not
    /// get lost.
    sum: Option<&'a mut Sum>,
    line: &'static Line,
    speaker: Option<&'a mut Speaker>,
    /// Frames of silence that come first.
    first: usize,
    /// Bytes of silence since the last sound.
    quiet: usize,
    /// Bytes since the music wanted another rate.
    change: Option<usize>,
    /// The size of the buffer, which has to be played before the end.
    buffer: usize,
}

impl Feed<'_> {
    /// Fills at most one piece.
    fn fill(&mut self, out: &mut [u8]) -> usize {
        let start = Instant::now();
        let frame = self.shape.frame();
        let n = out.len().min(PIECE) / frame * frame;
        // The stack of this thread is small.
        for part in out[..n].chunks_mut(frame * 64) {
            let frames = part.len() / frame;
            if self.first >= frames {
                self.first -= frames;
                part.fill(0);
                continue;
            }
            let mut all = [[0; 2]; 64];
            let all = &mut all[..frames];
            let sounds = self.make(all);
            self.quiet = if sounds { 0 } else { self.quiet.saturating_add(part.len()) };
            if self.shape.music {
                for (to, f) in part.as_chunks_mut::<2>().0.iter_mut().zip(all.as_flattened()) {
                    *to = to_16(*f).to_le_bytes();
                }
            } else {
                for (to, f) in part.as_chunks_mut::<2>().0.iter_mut().zip(&*all) {
                    *to = to_16(f[0]).to_le_bytes();
                }
            }
        }
        let us = start.elapsed().as_micros() as u32;
        count(|c| c.work_us = c.work_us.max(us));
        n
    }

    /// Music, and all else above it. False for silence.
    fn make(&mut self, all: &mut [[i32; 2]]) -> bool {
        let mut plays = false;
        if let Some(bytes) = &mut self.change {
            *bytes += all.len() * self.shape.frame();
        } else if let Some(s) = self.speaker.as_mut().filter(|_| self.shape.music) {
            match s.fill(all.as_flattened_mut(), self.shape.rate) {
                Out::Sound => plays = true,
                Out::Silence => {}
                Out::Rate(_) => self.change = Some(0),
            }
        }
        let Some(sum) = &mut self.sum else { return false };
        sum.fill(self.line, all, self.shape.music) || plays
    }

    /// The converter can go, or has to run otherwise. Everything that sounded
    /// has been played by then.
    fn is_over(&self) -> bool {
        if let Some(bytes) = self.change {
            return bytes > self.buffer;
        }
        if !MAY.load(Ordering::Relaxed) {
            return true;
        }
        let linger = if HASTE.load(Ordering::Relaxed) || self.has_music() && !self.shape.music { 0 } else { LINGER_MS };
        let linger = linger * self.shape.rate as usize / 1000 + AFTER.0;
        self.first == 0 && self.quiet > linger * self.shape.frame() + self.buffer
    }

    fn has_music(&self) -> bool {
        self.speaker.as_ref().is_some_and(|s| s.has_sound())
    }
}

async fn until_allowed() {
    while !MAY.load(Ordering::Relaxed) {
        ALLOWED.wait().await;
    }
}

/// On the thread of the hardware.
#[embassy_executor::task]
pub async fn run(mut p: Parts) {
    let sum = SUM.wait().await;
    let Some(line) = LINE.try_get().copied() else { return };
    let mut speaker = music::speaker();
    // In silence and without the amplifier's supply, only to know whether it
    // works. The interface shows no volume before.
    for _ in 0..5 {
        until_allowed().await;
        if let Some(room) = Room::take(TONES) {
            let quiet = usize::MAX / 2;
            let mut feed =
                Feed { shape: TONES, sum: None, line, speaker: None, first: 0, quiet, change: None, buffer: 0 };
            feed.first = BEFORE.0 + 3 * PIECE / TONES.frame();
            if play(&mut p, room, &mut feed).await {
                WORKS.store(true, Ordering::Relaxed);
                println!("hand_sound ready");
                crate::input::send(crate::input::What::Services).await;
                break;
            }
        }
        Timer::after(AGAIN).await;
    }
    if !WORKS.load(Ordering::Relaxed) {
        println!("hand_error sound: the converter does not start");
    }
    let mut is_on = false;
    loop {
        if !MAY.load(Ordering::Relaxed) {
            p.power.set_low();
            is_on = false;
            until_allowed().await;
        }
        // One kind of buffer serves all that sounds at once.
        let shape = loop {
            if let Some(s) = speaker.as_ref().filter(|s| s.has_sound()) {
                break Shape { rate: s.rate(), music: true };
            }
            if sum.is_wanted(line) {
                break TONES;
            }
            if is_on {
                Timer::after_millis(AFTER.1).await;
                p.power.set_low();
                is_on = false;
                let levels = sum.take_levels();
                count(|c| c.levels = levels);
                continue;
            }
            match &speaker {
                Some(s) => _ = select(line.wake.wait(), s.ready()).await,
                None => line.wake.wait().await,
            }
        };
        let mut done = false;
        if let Some((room, _resting)) = crate::bluetooth::with_room(|| Room::take(shape)).await {
            if !is_on {
                count(|c| c.starts += 1);
                p.power.set_high();
                is_on = true;
                Timer::after_millis(BEFORE.1).await;
            }
            sum.set_rate(shape.rate);
            let speaker = speaker.as_mut();
            let sum = Some(&mut *sum);
            let mut feed = Feed { shape, sum, line, speaker, first: BEFORE.0, quiet: 0, change: None, buffer: 0 };
            done = play(&mut p, room, &mut feed).await;
        }
        if !done {
            // An alarm still wants to be heard, later; a click does not.
            println!("hand_error sound: not now, heap free={}", esp_alloc::HEAP.free());
            count(|c| c.refused += 1);
            sum.give_up(line);
            Timer::after(AGAIN).await;
        }
    }
}

/// Runs the clocks until nothing sounds any more. False if they do not start.
async fn play(p: &mut Parts, (room, mut buffer): (Room, DmaTxStreamBuf), feed: &mut Feed<'_>) -> bool {
    let shape = feed.shape;
    let size = room.layout.size() / PIECE * PIECE;
    feed.buffer = size;
    PIECE_MS.store(shape.ms(PIECE), Ordering::Relaxed);
    let config = TdmConfig::new_tdm_philips()
        .with_sample_rate(Rate::from_hz(shape.rate))
        .with_data_format(DataFormat::Data32Channel16)
        .with_channels(if shape.music { Channels::STEREO } else { Channels::MONO });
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
                c.low_ms = c.low_ms.min(shape.ms(size.saturating_sub(free)));
            });
            if ended || free >= size {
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
    if SOUNDS.load(Ordering::Relaxed) && since() > PIECE_MS.load(Ordering::Relaxed) + 2 {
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
    let voice = VOICE.wait().await;
    let Some(line) = LINE.try_get().copied() else { return };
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
    WORKS.load(Ordering::Relaxed) && MAY.load(Ordering::Relaxed)
}

/// Its pins may be driven: for the interface, whenever it looks after things.
///
/// On the 4G model a modem hangs on the same three pins (7, 8 and 9: its ring,
/// DTR and reset), and nothing in the firmware can tell yet which model this
/// is. So a released firmware waits until its owner has said it. That of the
/// bench runs on the audio model, unless somebody says otherwise.
///
/// What a check could look at, before these pins are touched:
///
/// * the modem itself: supply on (pin 41), its key pressed (pin 40), and within
///   15 s an answer to `AT` at pins 10 and 11. No answer may also mean an empty
///   battery or a modem that is off, so only an answer is proof;
/// * pins 7, 8 and 9 as inputs, once with the weak pull-up and once with the
///   pull-down of the chip: the converter's inputs follow both, while a modem
///   with power should hold its reset up. Without power it may look like the
///   converter, so its supply has to be on for this too.
///
/// Both need a 4G unit to be tried on before anybody relies on them.
pub fn allow(sys: &System) {
    let may = match sys.pref(Pref::Model) {
        MODEL_AUDIO => true,
        MODEL_4G => false,
        _ => cfg!(not(any(feature = "release", feature = "cellular"))),
    };
    #[cfg(feature = "cellular")]
    let may = may && crate::cell::leaves_pins();
    if MAY.swap(may, Ordering::Relaxed) != may {
        ALLOWED.signal(());
    }
}

fn gain(sys: &System, kind: Kind) -> Option<f32> {
    let volume = sys.level(Level::Volume).clamp(0, 100) as u8;
    let speech = sys.pref(Pref::SpeechVolume).clamp(0, 100) as u8;
    Rules { volume, speech, silent: sys.flag(Flag::Silent), night: sys.flag(Flag::Night) }.gain(kind)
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
    if let (Some(line), Some(g)) = (line(), gain(sys, Kind::Speech)) {
        line.say(text, sys.pref(Pref::SpeechRate), g);
    }
    narrator.wipe();
}

/// The words that the rules of speech get wrong: see [`crate::rune::pieces`].
pub fn set_lexicon(lexicon: Option<Lexicon<'static>>) {
    if let Some(line) = LINE.try_get() {
        line.set_lexicon(lexicon);
    }
}

/// Waits until the voice reads in none, after `set_lexicon(None)`: a tenth of
/// a second, unless the other threads leave it no time.
pub async fn lexicon_is_back() {
    while LINE.try_get().is_some_and(|l| l.has_lexicon_out()) {
        Timer::after_millis(5).await;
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
/// PERCENT`: a sine of so much of full scale, whatever the volume is. `sound
/// erase`: a quiet tone while a spare sector is written and erased.
#[cfg(not(feature = "release"))]
pub async fn command<'a>(mut words: impl Iterator<Item = &'a str>) {
    match words.next() {
        None => report(),
        Some("off") => {
            if let Some(line) = LINE.try_get() {
                line.alarm(None);
                line.quiet();
                line.hush();
            }
            music::pause();
            // The page of the player shows it.
            crate::input::send(crate::input::What::Notice(hand_apps::Notice::Changed)).await;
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
        Some("erase") => erase().await,
        Some(_) => println!("hand_error sound, sound tone, sound erase, or sound off"),
    }
}

/// Erasing stops both processors for as long as anything ever does. What the
/// counters say after it is about this tone alone. Only the last sector of the
/// partition `log` is changed, which nothing uses, and only if nothing is in it.
#[cfg(not(feature = "release"))]
async fn erase() {
    use crate::flash;
    use embedded_storage_async::nor_flash::{NorFlash as _, ReadNorFlash as _};
    let Some(line) = line() else { return println!("hand_error the converter has not started") };
    let Some(mut area) = flash::area(flash::LOG) else { return println!("hand_error no partition log") };
    let at = area.len() - flash::SECTOR;
    let mut piece = [0; 64];
    for from in (at..area.len()).step_by(piece.len()) {
        // Zeros are from a try that was cut short.
        if area.read(from, &mut piece).await.is_err() || !piece.iter().all(|b| [0, 255].contains(b)) {
            return println!("hand_error the spare sector is in use");
        }
    }
    report();
    line.play(Tone::Test { hertz: 440, ms: 1500, percent: LONG_PERCENT as u8 }, 1.);
    Timer::after_millis(300).await;
    for _ in 0..4 {
        // An empty sector may take less time.
        let mut result = Ok(());
        for from in (at..area.len()).step_by(piece.len()) {
            result = result.and(area.write(from, &[0; 64]).await);
        }
        let start = Instant::now();
        result = result.and(area.erase(at, at + flash::SECTOR).await);
        println!("hand_sound erase={result:?} us={}", start.elapsed().as_micros());
        Timer::after_millis(100).await;
    }
    // Until the converter is off: only then are the levels known.
    Timer::after_millis(4000).await;
    report();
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
        "hand_sound works={} on={} starts={} underruns={} speech_gaps={gaps} music_gaps={} refused={} longest_ms={} \
         low_ms={:?} work_us={}",
        works(),
        SOUNDS.load(Ordering::Relaxed),
        c.starts,
        c.underruns,
        music::starved(),
        c.refused,
        c.longest_ms,
        Some(c.low_ms).filter(|l| *l != NO_LOW),
        c.work_us
    );
    let l = c.levels;
    println!(
        "hand_sound peak_db10={} rms_db10={} clipped={} thousand_frames={}",
        db10(l.peak[0]),
        db10(l.rms[0]),
        l.clipped,
        l.frames / 1000
    );
}

//! Takes finished pictures and brings them to the panel, 30 times a second
//! while something changes. The interface draws into a buffer of its own.
use crate::{
    awake::{self, Turn, Who, turn},
    memory,
    spi::EpdSpi,
    ui,
};
use core::{
    cell::{Cell, RefCell},
    pin::pin,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};
use embassy_futures::select::{Either, Either4, select, select4};
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs},
    channel::Channel,
    signal::Signal,
};
use embassy_time::{Delay, Duration, Instant, Timer, with_timeout};
use esp_hal::{
    gpio::{Input, Output},
    rtc_cntl::SocResetReason,
    system::reset_reason,
};
use static_cell::ConstStaticCell;
use uc8253::{Engine, FastDisplay, Frame, Preset, Uc8253, driver::Mode, engine::Kind, frame::WORDS};

pub type Display = FastDisplay<'static, EpdSpi, Output<'static>, Input<'static>, Delay>;

const SLOT_US: u64 = 33_333;
/// The supply of the panel stays on for this many slots after the last
/// change. Switching it on again would add 40 ms to the next answer.
const POWER_SLOTS: u16 = 30 * 10;
/// The same if nobody is there to give the next answer to, after a minute of the
/// clock, for instance, and if the engine has finished the picture: the last
/// refreshes, which clean and deepen it, begin after eight slots.
const ALONE_SLOTS: u16 = 12;
/// And so much later, without a look in between. Something that changes once a
/// second keeps the supply on: whoever watches that would wait for it each time.
const ALONE_REST: Duration = Duration::from_millis(1100);
const WAIT_SLOTS: u8 = 30;
/// The interface starts the next picture so long before a stride ends. If it
/// started with the stride, the picture would be old when its turn comes.
const DRAW_US: u32 = 40_000;

/// A picture with so many changed pixels is a page or a list that moves. A
/// typed letter, the caret and a stroke of the pen change far fewer.
const MANY: u32 = 1000;
/// Black pulses that such a picture gets in one go, with the ordinary voltage.
const PULSES: u8 = 4;
/// For a game that moves by itself. A ball of 12 px at 90 px/s gets half of the
/// black that a still one has, and with fewer pulses a third; with short
/// refreshes it is not seen at all. So says the model in `uc8253`.
const GAME_PULSES: u8 = 8;
/// Up to this many px/s of the finger each picture stays for two refreshes:
/// that is darker, and at this pace it can be read. Above it the list
/// should rather follow.
const READABLE: u32 = 200;

/// How moving pictures are driven.
#[derive(Clone, Copy)]
pub enum Strides {
    /// Large changes in long refreshes, small ones at once in short ones.
    Auto,
    /// [`Engine::stride`], and how many refreshes each picture stays.
    Fixed(Option<u8>, u8),
}

// All zeros, as everything else would lie in the image, too: 49 KB and 10 KB.
static ENGINE: ConstStaticCell<Engine> = ConstStaticCell::new(Engine::blank());
static FRAME: ConstStaticCell<Frame> = ConstStaticCell::new(Frame::blank());

struct Next {
    /// In PSRAM: internal memory is short, and a copy takes 0.2 ms.
    frame: Option<&'static mut Frame>,
    news: bool,
    /// When the oldest key or touch happened that this picture answers.
    since: Option<Instant>,
    /// When it was finished.
    drawn: Instant,
}

static NEXT: Mutex<Cs, RefCell<Next>> =
    Mutex::new(RefCell::new(Next { frame: None, news: false, since: None, drawn: Instant::MIN }));
static NEWS: Signal<Cs, ()> = Signal::new();
/// The last picture was taken: there is room for another.
pub static TAKEN: Signal<Cs, ()> = Signal::new();
/// A key or finger has come: a picture will follow soon. The supply takes
/// 40 ms, and can start while the picture is still being drawn.
pub static WAKE: Signal<Cs, ()> = Signal::new();
/// The factory refresh at the start is over, and the glass is black.
pub static STARTED: Signal<Cs, ()> = Signal::new();

/// [`Order::Off`] is done: whether the panel's supply is off.
pub static OFF: Signal<Cs, bool> = Signal::new();

pub enum Order {
    /// The factory waveform, which flashes.
    Clean,
    /// [`Engine::motion_slots`]: 0 takes boosted black back as before, in long
    /// refreshes of its own, also while something moves.
    Motion(u8),
    Stride(Strides),
    /// The factory waveform, then all black, then the picture: every pixel has
    /// the same past then, see [`even`].
    Even,
    /// So many balanced shakes of white, against shadows. Does not flash.
    Shake(u8),
    /// The newest picture stays, and the supply goes: [`OFF`] tells when. Only
    /// a restart brings the panel back.
    Off,
    /// Experiments and measurements of the panel alone.
    #[cfg(feature = "glass")]
    Lab(crate::port::Line),
}
pub static ORDERS: Channel<Cs, Order, 4> = Channel::new();

/// Counted since the last [`take_stats`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub refreshes: u32,
    /// Slots of 1/30 s without a refresh between two refreshes of one
    /// movement, also when only the picture came late.
    pub missed: u32,
    pub cpu_max_us: u32,
    pub cpu_sum_us: u32,
    /// Refreshes with boosted black, which take longer than a slot.
    pub long: u32,
    /// Those of them that take boosted black back, because something moves
    /// there now. They come between the others until all of it is gone.
    pub undone: u32,
    /// Long refreshes for moving pictures, see [`Order::Stride`].
    pub strides: u32,
    /// Refreshes that the controller did not begin or end.
    pub errors: u32,
    pub answers: Answers,
}

/// The last answers to keys and touches, each as the time in ms from the
/// event to the finished picture and to the start of its refresh. The first
/// pixels have changed when that refresh ends, 25 ms later.
pub type Answers = [(u16, u16); 8];
static STATS: Mutex<Cs, RefCell<Stats>> = Mutex::new(RefCell::new(Stats {
    refreshes: 0,
    missed: 0,
    cpu_max_us: 0,
    cpu_sum_us: 0,
    long: 0,
    undone: 0,
    strides: 0,
    errors: 0,
    answers: [(0, 0); 8],
}));

/// The supply is off, and no picture waits: the bus is not wanted soon.
pub fn is_resting() -> bool {
    RESTS.load(Ordering::Relaxed) && NEXT.lock(|n| !n.borrow().news)
}
static RESTS: AtomicBool = AtomicBool::new(false);

/// The panel can drive its pixels.
#[cfg(feature = "doze")]
pub fn has_supply() -> bool {
    !RESTS.load(Ordering::Relaxed)
}

pub fn take_stats() -> Stats {
    STATS.lock(|s| s.take())
}

/// Refreshes, missed ones and faults since the start, whoever has taken the
/// others: for a trial of sleeping.
#[cfg(feature = "doze-trial")]
pub fn counts() -> [u32; 3] {
    ALL.each_ref().map(|n| n.load(Ordering::Relaxed))
}
#[cfg(feature = "doze-trial")]
static ALL: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
#[cfg(feature = "doze-trial")]
fn count(which: usize, n: u32) {
    ALL[which].fetch_add(n, Ordering::Relaxed);
}
#[cfg(not(feature = "doze-trial"))]
fn count(_: usize, _: u32) {}

/// Needs the PSRAM, and comes before everything else here.
pub fn start() {
    STOOD_THERE.lock(|s| s.set(read_stood()));
    let frame = memory::psram().write(Frame::white());
    NEXT.lock(|n| n.borrow_mut().frame = Some(frame));
}

/// Gives a finished picture to the panel. One that was not taken yet is
/// replaced; wait for [`TAKEN`] to avoid that.
pub fn publish(frame: &Frame, since: Option<Instant>) {
    TAKEN.reset();
    NEXT.lock(|n| {
        let n = &mut *n.borrow_mut();
        if let Some(f) = &mut n.frame {
            f.words_mut().copy_from_slice(frame.words());
        }
        n.since = n.since.filter(|_| n.news).or(since);
        n.news = true;
        n.drawn = Instant::now();
    });
    NEWS.signal(());
}

/// A copy of what was published last.
pub fn copy(out: &mut Frame) {
    NEXT.lock(|n| {
        if let Some(f) = &n.borrow().frame {
            out.copy_from(f);
        }
    });
}

/// What the next start must know about the page that stays on the glass while
/// the device is off: a mark, the charge of its black pixels, and a sum over
/// the page itself. With that the glass needs no cleaning, which takes 3 s and
/// flashes. Only a start that wakes from that very sleep believes it: after
/// any other, a picture may have been cut short, or somebody else have drawn.
#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut STOOD: [u32; 3] = [0; 3];
const STANDS: u32 = 0x7061_6765;
/// As it was left, read once by [`start`]. The interface gives that page first.
static STOOD_THERE: Mutex<Cs, Cell<Option<(u8, u32)>>> = Mutex::new(Cell::new(None));

fn leave(words: [u32; 3]) {
    // SAFETY: plain words, each written by one store, and by one task only.
    (0..3).for_each(|i| unsafe { (&raw mut STOOD).cast::<u32>().add(i).write_volatile(words[i]) });
}

fn read_stood() -> Option<(u8, u32)> {
    // SAFETY: as in `leave`; the start is the only one that reads.
    let [mark, charge, sum] = [0, 1, 2].map(|i| unsafe { (&raw const STOOD).cast::<u32>().add(i).read_volatile() });
    leave([0; 3]);
    let woke = reset_reason() == Some(SocResetReason::CoreDeepSleep);
    (woke && mark == STANDS).then_some((charge as u8, sum))
}

fn sum_of(frame: &Frame) -> u32 {
    frame.words().iter().fold(STANDS, |s, w| (s.rotate_left(5) ^ w).wrapping_mul(0x0100_0193))
}

/// Whether the page "is off" still stands there and is wanted as the first
/// picture.
pub fn is_stood() -> bool {
    STOOD_THERE.lock(|s| s.get().is_some())
}

/// The page that stood there is drawn to its end before the supply goes, so
/// every black pixel is as deep as it gets and the next start knows them all.
async fn lay_down(display: &mut Display, frame: &mut Frame) -> bool {
    display.engine_mut().stride = None;
    display.engine_mut().rested(u32::MAX);
    let done = display.sleep(frame).await;
    match display.engine().stands(frame) {
        Some(charge) if done.is_ok() => leave([STANDS, charge.into(), sum_of(frame)]),
        _ => println!("hand_display the page is not whole"),
    }
    done.map_err(failed).is_ok()
}

static WAY: AtomicU32 = AtomicU32::new(0);

/// How the glass was made ready at the start.
pub fn way() -> &'static str {
    ["cleaned", "stood", "cleaned, as another page stood"][WAY.load(Ordering::Relaxed) as usize % 3]
}

/// Goes on from the page that stood there. The interface draws it once more.
async fn get_up(display: &mut Display, frame: &mut Frame) -> bool {
    // The interface asks for it too, so it is not taken away here.
    let Some((charge, sum)) = STOOD_THERE.lock(Cell::get) else { return false };
    NEWS.wait().await;
    take(frame);
    let same = sum_of(frame) == sum;
    let known = same && display.take_up(frame, charge).await.unwrap_or(false);
    TAKEN.signal(());
    WAY.store(if known { 1 } else { 2 }, Ordering::Relaxed);
    known
}

#[embassy_executor::task]
pub async fn run(spi: EpdSpi, dc: Output<'static>, busy: Input<'static>) {
    // During a refresh the processor must not sleep: it would drive the pixels
    // longer than it may. Without the feature `doze` it never sleeps.
    awake::acquire(Who::Panel);
    let engine = ENGINE.take();
    engine.set_up(Preset::FPS30.ladder);
    // Read and written once in four refreshes, so it can lie in slow memory.
    engine.undo_in_motion(memory::psram().write([0; WORDS]));
    let mut display = FastDisplay::new(Uc8253::new(spi, dc, busy, Delay), engine, Preset::FPS30);
    display.temperature_compensation = true;
    display.clock = Some(|| Instant::now().as_micros());
    display.idle_power_off = POWER_SLOTS;
    let frame = FRAME.take();
    frame.clear(false);
    #[cfg(feature = "glass")]
    let mut lab = crate::lab::Lab::new();

    if get_up(&mut display, frame).await {
        STARTED.signal(());
    } else {
        if !begin(&mut display, frame).await {
            println!("hand_display failed");
        }
        seen_whole();
    }

    // The start of the last refresh of a movement, and of the next slot.
    let (mut last, mut next) = (None::<Instant>, Instant::now());
    // How long to wait for the picture after waking the supply.
    let mut woken = None::<u8>;
    let mut strides = Strides::Auto;
    // Refreshes that this picture still gets before the next one.
    let mut held = 0u8;
    // Slots without a change since the last one, and whether somebody was there
    // to see that.
    let (mut calm, mut left_alone) = (0u16, false);
    let mut asked = Instant::now();
    // The interface waits to hear that its picture was taken.
    let mut owed = false;
    // One has come since the start.
    let mut given = false;
    loop {
        // First the refresh that still runs, then the newest picture: one with
        // boosted black takes 44 ms, and a picture chosen before that would
        // be old.
        if let Err(e) = display.wait().await {
            failed(e);
            if let Err(e) = display.recover().await {
                failed(e);
            }
        }
        held = held.saturating_sub(1);
        // Only a large picture has to wait for its turn.
        let blocked = held > 0 && (matches!(strides, Strides::Fixed(..)) || changes(frame) >= MANY);
        let (news, since) = if blocked { (None, None) } else { take(frame) };
        if let Some(changed) = news {
            (owed, given) = (true, true);
            (display.engine_mut().stride, held) = match strides {
                Strides::Fixed(pulses, stay) => (pulses, stay),
                Strides::Auto if ui::is_playing() => (Some(GAME_PULSES), 1),
                Strides::Auto if changed < MANY => (None, 1),
                Strides::Auto => (Some(PULSES), if ui::pace().is_some_and(|p| p <= READABLE) { 2 } else { 1 }),
            };
        }
        if owed && display.engine().stride.is_none() {
            owed = false;
            TAKEN.signal(());
        }
        // Between two pictures of a movement the driver would think that this
        // is a still one and deepen its black. That takes 44 ms, and the next
        // picture would have to wait.
        let rest = news.is_none() && (ui::is_moving() || ui::is_playing()) && display.engine().settled();
        // Asleep nobody has asked the engine, and it counts how often.
        let slots = asked.elapsed().as_micros() / SLOT_US;
        display.engine_mut().rested(slots.saturating_sub(1) as u32);
        asked = Instant::now();
        let shown = if rest { Ok(None) } else { display.show(frame).await };
        let now = Instant::now();
        if owed && held <= 1 {
            if matches!(shown, Ok(Some(u)) if u.kind == Kind::Stride) {
                Timer::after_micros(display.stride_us().saturating_sub(DRAW_US).into()).await;
            }
            owed = false;
            TAKEN.signal(());
        }
        if given && display.engine().settled() {
            seen_whole();
        }
        calm = calm.saturating_add(1);
        let is_on = !matches!(display.driver().mode(), Mode::Off);
        let soon = left_alone && woken.is_none() && awake::is_alone() && display.engine().finished();
        match shown {
            Ok(Some(u)) => {
                woken = None;
                (calm, left_alone) = (0, awake::is_alone());
                STATS.lock(|s| {
                    let s = &mut *s.borrow_mut();
                    s.refreshes += 1;
                    count(0, 1);
                    if u.kind != Kind::Drive {
                        s.long += 1;
                        s.undone += u32::from(u.kind == Kind::Undo);
                        s.strides += u32::from(u.kind == Kind::Stride);
                    } else if let Some(last) = last {
                        // A refresh may start a little late, but not half a slot.
                        // After four empty slots it is another movement.
                        let slots = ((now - last).as_micros() + SLOT_US / 2) / SLOT_US;
                        let missed = if slots <= 4 { slots.saturating_sub(1) as u32 } else { 0 };
                        s.missed += missed;
                        count(1, missed);
                    }
                    s.cpu_max_us = s.cpu_max_us.max(u.cpu_us);
                    s.cpu_sum_us += u.cpu_us;
                    if let Some((since, drawn)) = since {
                        let ms = |t: Instant| (t - since).as_millis() as u16;
                        s.answers.rotate_right(1);
                        s.answers[0] = (ms(drawn), ms(now));
                    }
                });
                last = (u.kind == Kind::Drive).then_some(now);
                // Behind by more than a slot: start anew, do not catch up.
                next = (next + Duration::from_micros(SLOT_US)).max(now);
                Timer::at(next).await;
                continue;
            }
            Ok(None) if rest => {}
            Ok(None) if is_on && soon && calm > ALONE_SLOTS => {
                // The driver would do it later, and only counts until then.
                if let Err(e) = display.driver().power_off().await {
                    println!("hand_display error {e:?}");
                }
            }
            // Woken for nothing. The driver has forgotten to look after the
            // supply, because it had switched it off itself.
            Ok(None) => match &mut woken {
                Some(0) => {
                    woken = None;
                    if let Err(e) = display.driver().power_off().await {
                        println!("hand_display error {e:?}");
                    }
                }
                Some(left) => *left -= 1,
                None => {}
            },
            Err(e) => failed(e),
        }
        // Nothing to do now. The driver counts these calls: they earn the
        // deepening of black and end with the supply switched off.
        let off = matches!(display.driver().mode(), Mode::Off);
        next = if off {
            Instant::MAX
        } else if soon && calm <= ALONE_SLOTS {
            // All of it in one sleep: nothing is left to do but to wait.
            let left = u64::from(ALONE_SLOTS - calm) * SLOT_US;
            calm = ALONE_SLOTS;
            Instant::now() + ALONE_REST + Duration::from_micros(left)
        } else {
            Instant::now() + Duration::from_micros(SLOT_US)
        };
        // No refresh runs here: the last one was waited for, and none started.
        awake::release(Who::Panel);
        RESTS.store(off, Ordering::Relaxed);
        let news = select4(NEWS.wait(), ORDERS.receive(), Timer::at(next), WAKE.wait()).await;
        RESTS.store(false, Ordering::Relaxed);
        awake::acquire(Who::Panel);
        turn(Turn::Panel);
        match news {
            Either4::Second(Order::Clean) => {
                let done = display.cleanup(frame).await;
                println!("hand_clean ok={}", done.is_ok());
            }
            Either4::Second(Order::Motion(slots)) => display.engine_mut().motion_slots = slots,
            Either4::Second(Order::Stride(s)) => strides = s,
            Either4::Second(Order::Even) => println!("hand_even ok={}", even(&mut display, frame).await),
            Either4::Second(Order::Shake(n)) => {
                let done = display.fast_clean(frame, n).await;
                println!("hand_shake ok={}", done.is_ok());
            }
            Either4::Second(Order::Off) => {
                take(frame);
                OFF.signal(lay_down(&mut display, frame).await);
                core::future::pending().await
            }
            #[cfg(feature = "glass")]
            Either4::Second(Order::Lab(line)) => lab.run(&mut display, frame, line.text()).await,
            Either4::Fourth(()) if off => match display.driver().resume().await {
                Ok(true) => woken = Some(WAIT_SLOTS),
                Ok(false) => {}
                Err(e) => println!("hand_display error {e:?}"),
            },
            _ => {}
        }
        next = Instant::now();
    }
}

/// The factory waveform makes white a little lighter than ours does. A pixel
/// that is black for the first time after it stays darker than its neighbours
/// when it is white again, until the next factory refresh. So all of them are
/// black once, with ordinary balanced refreshes. On film the shadow of an old
/// page is 1.1 % of black after this, and 2.6 % without.
async fn even(display: &mut Display, frame: &mut Frame) -> bool {
    display.engine_mut().stride = Some(PULSES);
    frame.clear(true);
    // This begins with white.
    let black = display.cleanup(frame).await.is_ok();
    copy(frame);
    black && display.settle(frame).await.is_ok()
}

/// As [`even`], at the start. It takes 4 s and needs no picture before its
/// end, so the services and screens are built meanwhile, and the first
/// picture is that of Home, or the page for the PIN.
async fn begin(display: &mut Display, frame: &mut Frame) -> bool {
    display.engine_mut().stride = Some(PULSES);
    frame.clear(true);
    let mut any = false;
    let black = {
        let mut clean = pin!(display.cleanup(frame));
        loop {
            // The interface waits for each of its pictures to be taken.
            match select(&mut clean, NEWS.wait()).await {
                Either::First(done) => break done.is_ok(),
                Either::Second(()) => {
                    any = true;
                    TAKEN.signal(());
                }
            }
        }
    };
    if !any {
        NEWS.wait().await;
        TAKEN.signal(());
    }
    STARTED.signal(());
    // If nothing follows, the page that is there will do.
    _ = with_timeout(Duration::from_millis(500), NEWS.wait()).await;
    take(frame);
    TAKEN.signal(());
    black && display.settle(frame).await.is_ok()
}

/// When the first picture was whole, in milliseconds since the chip's timer
/// began. 0: not yet.
pub static ON_GLASS: AtomicU32 = AtomicU32::new(0);

fn seen_whole() {
    if ON_GLASS.load(Ordering::Relaxed) == 0 {
        ON_GLASS.store(Instant::now().as_millis() as u32, Ordering::Relaxed);
    }
}

/// How many pixels the waiting picture changes, if there is one.
fn changes(frame: &Frame) -> u32 {
    NEXT.lock(|n| match &*n.borrow() {
        Next { news: true, frame: Some(f), .. } => differing(frame, f),
        _ => 0,
    })
}

fn differing(a: &Frame, b: &Frame) -> u32 {
    a.words().iter().zip(b.words()).map(|(a, b)| (a ^ b).count_ones()).sum()
}

fn failed(e: impl core::fmt::Debug) {
    STATS.lock(|s| s.borrow_mut().errors += 1);
    count(2, 1);
    println!("hand_display error {e:?}");
}

/// Takes the newest picture. Returns how many pixels it changes, if there is
/// one, and when the event that it answers happened and when it was finished.
fn take(frame: &mut Frame) -> (Option<u32>, Option<(Instant, Instant)>) {
    NEXT.lock(|n| {
        let n = &mut *n.borrow_mut();
        let news = match &n.frame {
            Some(f) if n.news => {
                let changed = differing(frame, f);
                frame.copy_from(f);
                Some(changed)
            }
            _ => None,
        };
        n.news = false;
        (news, n.since.take().map(|s| (s, n.drawn)))
    })
}

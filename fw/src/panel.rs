//! Takes finished pictures and brings them to the panel, 30 times a second
//! while something changes. The interface draws into a buffer of its own.
use crate::{memory, spi::EpdSpi, ui};
use core::cell::RefCell;
use embassy_futures::select::{Either4, select4};
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs},
    channel::Channel,
    signal::Signal,
};
use embassy_time::{Delay, Duration, Instant, Timer};
use esp_hal::gpio::{Input, Output};
use static_cell::ConstStaticCell;
use uc8253::{Engine, FastDisplay, Frame, Preset, Uc8253, driver::Mode, engine::Kind, frame::WORDS};

#[cfg(feature = "lab")]
pub type Display = FastDisplay<'static, EpdSpi, Output<'static>, Input<'static>, Delay>;

const SLOT_US: u64 = 33_333;
/// The supply of the panel stays on for this many slots after the last
/// change. Switching it on again would add 40 ms to the next answer.
const POWER_SLOTS: u16 = 30 * 10;
const WAIT_SLOTS: u8 = 30;

static ENGINE: ConstStaticCell<Engine> = ConstStaticCell::new(Engine::new(Preset::FPS30.ladder));
static FRAME: ConstStaticCell<Frame> = ConstStaticCell::new(Frame::white());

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
/// The factory refresh at the start is over.
pub static STARTED: Signal<Cs, ()> = Signal::new();

pub enum Order {
    /// The factory waveform, which flashes.
    Clean,
    /// [`Engine::motion_slots`]: 0 takes boosted black back as before, in long
    /// refreshes of its own, also while something moves.
    Motion(u8),
    /// Experiments and measurements of the panel alone.
    #[cfg(feature = "lab")]
    Lab(crate::console::Line),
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
    answers: [(0, 0); 8],
}));

pub fn take_stats() -> Stats {
    STATS.lock(|s| s.take())
}

/// Needs the PSRAM, and comes before everything else here.
pub fn start() {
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

#[embassy_executor::task]
pub async fn run(spi: EpdSpi, dc: Output<'static>, busy: Input<'static>) {
    let engine = ENGINE.take();
    // Read and written once in four refreshes, so it can lie in slow memory.
    engine.undo_in_motion(memory::psram().write([0; WORDS]));
    let mut display = FastDisplay::new(Uc8253::new(spi, dc, busy, Delay), engine, Preset::FPS30);
    display.temperature_compensation = true;
    display.clock = Some(|| Instant::now().as_micros());
    display.idle_power_off = POWER_SLOTS;
    let frame = FRAME.take();
    #[cfg(feature = "lab")]
    let mut lab = crate::lab::Lab::new();

    NEWS.wait().await;
    take(frame);
    if let Err(e) = display.cleanup(frame).await {
        println!("hand_display failed {e:?}");
    }
    STARTED.signal(());

    // The start of the last refresh of a movement, and of the next slot.
    let (mut last, mut next) = (None::<Instant>, Instant::now());
    // How long to wait for the picture after waking the supply.
    let mut woken = None::<u8>;
    loop {
        // First the refresh that still runs, then the newest picture: one with
        // boosted black takes 44 ms, and a picture chosen before that would
        // be old.
        if display.wait().await.is_err()
            && let Err(e) = display.recover().await
        {
            println!("hand_display error {e:?}");
        }
        let (news, since) = take(frame);
        // Between two pictures of a movement the driver would think that this
        // is a still one and deepen its black. That takes 44 ms, and the next
        // picture would have to wait.
        let rest = !news && ui::is_moving() && display.engine().settled();
        let shown = if rest { Ok(None) } else { display.show(frame).await };
        match shown {
            Ok(Some(u)) => {
                woken = None;
                let now = Instant::now();
                STATS.lock(|s| {
                    let s = &mut *s.borrow_mut();
                    s.refreshes += 1;
                    if u.kind != Kind::Drive {
                        s.long += 1;
                        s.undone += u32::from(u.kind == Kind::Undo);
                    } else if let Some(last) = last {
                        // A refresh may start a little late, but not half a slot.
                        // After four empty slots it is another movement.
                        let slots = ((now - last).as_micros() + SLOT_US / 2) / SLOT_US;
                        s.missed += if slots <= 4 { slots.saturating_sub(1) as u32 } else { 0 };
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
            Err(e) => println!("hand_display error {e:?}"),
        }
        // Nothing to do now. The driver counts these calls: they earn the
        // deepening of black and end with the supply switched off.
        let off = matches!(display.driver().mode(), Mode::Off);
        next = if off { Instant::MAX } else { Instant::now() + Duration::from_micros(SLOT_US) };
        match select4(NEWS.wait(), ORDERS.receive(), Timer::at(next), WAKE.wait()).await {
            Either4::Second(Order::Clean) => {
                let done = display.cleanup(frame).await;
                println!("hand_clean ok={}", done.is_ok());
            }
            Either4::Second(Order::Motion(slots)) => display.engine_mut().motion_slots = slots,
            #[cfg(feature = "lab")]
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

/// Takes the newest picture. Returns whether there is one, and when the event
/// that it answers happened and when it was finished.
fn take(frame: &mut Frame) -> (bool, Option<(Instant, Instant)>) {
    let (news, since) = NEXT.lock(|n| {
        let n = &mut *n.borrow_mut();
        if let (true, Some(f)) = (n.news, &n.frame) {
            frame.copy_from(f);
        }
        (core::mem::take(&mut n.news), n.since.take().map(|s| (s, n.drawn)))
    });
    if news {
        TAKEN.signal(());
    }
    (news, since)
}

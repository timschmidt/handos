//! The interface: `hand-apps` on core 1, drawing into a picture of its own.
//!
//! Its data are still the design packet's inventions, except where
//! [`crate::live`] knows better.
use crate::{
    apps::{self, Apps},
    input::{EVENTS, Event, What},
    live, memory, panel, rune,
};
use core::{
    cell::Cell,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};
use embassy_futures::select::{Either3, select3};
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs},
    signal::Signal,
};
use embassy_time::{Duration, Instant, Timer};
use esp_println::println;
use hand_apps::{
    Notice, Shell,
    fake::Fake,
    services::{Action, Pref, Settings as _},
};
use hand_ui::{Panel, Point};
use static_cell::ConstStaticCell;
use uc8253::Frame;

/// The services and the screens, once there is a place for them.
static PARTS: Signal<Cs, (&'static mut Fake, &'static mut Shell)> = Signal::new();
static CANVAS: ConstStaticCell<Frame> = ConstStaticCell::new(Frame::white());

/// Counted since the last [`take_stats`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub draws: u32,
    pub draw_sum_us: u32,
    pub draw_max_us: u32,
    /// Handling an event, without drawing.
    pub event_max_us: u32,
    /// Pictures that followed the one before within [`MOVING`], how long
    /// that took together, and the longest time between two.
    pub moving: u32,
    pub moving_ms: u32,
    pub gap_max_ms: u32,
}

/// Two pictures closer together than this belong to one movement.
const MOVING: Duration = Duration::from_millis(250);

impl Stats {
    /// New pictures a second while something moves, in tenths. Not the same
    /// as the panel's missed slots: a late picture misses none.
    pub fn rate(&self) -> u32 {
        (self.moving * 10_000).checked_div(self.moving_ms).unwrap_or(0)
    }
}
static STATS: Mutex<Cs, Cell<Stats>> = Mutex::new(Cell::new(Stats {
    draws: 0,
    draw_sum_us: 0,
    draw_max_us: 0,
    event_max_us: 0,
    moving: 0,
    moving_ms: 0,
    gap_max_ms: 0,
}));
static DRAWING: AtomicBool = AtomicBool::new(false);
/// When the last finger or key came, in milliseconds since the start.
static INPUT: AtomicU32 = AtomicU32::new(0);
/// The screen that is open, for the bench.
static OPEN: Mutex<Cs, Cell<(hand_apps::Id, Option<hand_apps::Id>)>> =
    Mutex::new(Cell::new((hand_apps::Id::Boot, None)));

/// A picture is being drawn: whoever can wait on core 0 leaves the caches and
/// the PSRAM alone.
pub fn wants_all() -> bool {
    DRAWING.load(Ordering::Relaxed)
}

/// Somebody moves something, so the next picture is due soon.
pub fn is_moving() -> bool {
    let input = INPUT.load(Ordering::Relaxed);
    input != 0 && (Instant::now().as_millis() as u32).wrapping_sub(input) < 100
}

pub fn take_stats() -> Stats {
    STATS.lock(Cell::take)
}

pub fn open() -> (hand_apps::Id, Option<hand_apps::Id>) {
    OPEN.lock(Cell::get)
}

fn change(f: impl FnOnce(&mut Stats)) {
    STATS.lock(|s| {
        let mut v = s.get();
        f(&mut v);
        s.set(v);
    });
}

/// Makes the services and the screens. They are built on the stack and then
/// moved to their places, so this needs one of some 1.5 MB.
pub fn build() {
    let sys = memory::psram().write(Fake::new());
    sys.rune.desk = apps::desk();
    // Nobody can unlock what locked itself while the owner looks elsewhere.
    sys.set_pref(Pref::LockAfter, 3);
    // Invented radios would be the worst invention.
    (sys.wifi, sys.mesh) = (false, false);
    live::apply(sys);
    sys.started = 40;
    let shell = memory::psram().write(Shell::new(sys, Instant::now().as_millis()));
    PARTS.signal((sys, shell));
}

#[embassy_executor::task]
pub async fn run() {
    let (sys, shell) = PARTS.wait().await;
    let canvas = CANVAS.take();
    let ms = || Instant::now().as_millis();
    let mut apps = Apps::default();
    apps.prepare();
    let mut since = None;
    let mut last = Instant::MIN;
    loop {
        if shell.take_dirty() {
            let start = Instant::now();
            DRAWING.store(true, Ordering::Relaxed);
            shell.draw(sys, &mut Panel(canvas.words_mut()), start.as_millis());
            DRAWING.store(false, Ordering::Relaxed);
            apps.tell();
            let us = start.elapsed().as_micros() as u32;
            panel::publish(canvas, since.take());
            let gap = start - last;
            last = start;
            change(|s| {
                s.draws += 1;
                s.draw_sum_us += us;
                s.draw_max_us = s.draw_max_us.max(us);
                if gap < MOVING {
                    s.moving += 1;
                    s.moving_ms += gap.as_millis() as u32;
                    s.gap_max_ms = s.gap_max_ms.max(gap.as_millis() as u32);
                }
            });
            let now = (shell.screen(), shell.sheet());
            OPEN.lock(|o| o.set(now));
            // One picture ahead of the panel is enough.
            panel::TAKEN.wait().await;
        }
        let mut due = shell.due().map_or(Instant::MAX, Instant::from_millis);
        if apps.is_active() {
            // Somebody has to notice when it does not answer.
            due = due.min(Instant::now() + Duration::from_millis(500));
        }
        let event = match select3(EVENTS.receive(), Timer::at(due), rune::FROM_RUNE.wait()).await {
            Either3::First(e) => Some(e),
            _ => None,
        };
        let start = Instant::now();
        let mut waiting = event;
        while let Some(e) = waiting {
            // What came while we were drawing belongs into the same picture.
            waiting = EVENTS.try_receive().ok();
            // Of a finger's way only the last place counts: a screen takes
            // 5 ms to handle each.
            if moves(e.what) && waiting.is_some_and(|w| moves(w.what)) {
                since.get_or_insert(e.at);
                continue;
            }
            handle(shell, sys, e, &mut since);
        }
        if shell.due().is_some_and(|d| d <= ms()) {
            shell.tick(sys, ms());
        }
        if apps.step(sys, ms()) {
            shell.notify(sys, Notice::Changed, ms());
        }
        serve(sys).await;
        change(|s| s.event_max_us = s.event_max_us.max(start.elapsed().as_micros() as u32));
    }
}

/// One finger on the glass, whether it has just come or moved.
fn moves(what: What) -> bool {
    matches!(what, What::Touch([Some(_), None]))
}

fn handle(shell: &mut Shell, sys: &mut Fake, e: Event, since: &mut Option<Instant>) {
    let now = e.at.as_millis();
    if matches!(e.what, What::Key(..) | What::Touch(_)) {
        INPUT.store(Instant::now().as_millis() as u32, Ordering::Relaxed);
    }
    match e.what {
        What::Key(s, down) => {
            since.get_or_insert(e.at);
            shell.switch(sys, s, down, now);
        }
        What::Touch(fingers) => {
            since.get_or_insert(e.at);
            let mut all = [Point { x: 0, y: 0 }; 2];
            let n = all.iter_mut().zip(fingers.iter().flatten()).map(|(a, f)| *a = *f).count();
            shell.touch(sys, &all[..n], now);
        }
        What::Notice(n) => shell.notify(sys, n, now),
        What::Live => {
            let minute = live::apply(sys);
            shell.notify(sys, if minute { Notice::Minute } else { Notice::Changed }, now);
        }
    }
}

/// Does what the screens have asked the system for, as far as this firmware
/// can.
async fn serve(sys: &mut Fake) {
    live::wish_gps(sys.gps);
    match sys.action.take() {
        Some(Action::Clean) => panel::ORDERS.send(panel::Order::Clean).await,
        Some(Action::Restart) => esp_hal::system::software_reset(),
        Some(other) => println!("hand_todo {other:?}"),
        None => {}
    }
}

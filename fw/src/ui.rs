//! The interface: `hand-apps` on core 1, drawing into a picture of its own.
//!
//! What stands behind the screens is [`crate::system`], which works here
//! too, a short piece at a time, while nobody moves anything.
use crate::{
    apps::Apps,
    charge::Guarded,
    input::{EVENTS, Event, What},
    live, memory, panel,
    restart::{self, How},
    rune,
    system::{self, System},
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
use hand_apps::{Notice, Shell, services::Action};
use hand_pim::{store::Error, zone::Zone};
use hand_system::Work;
use hand_ui::{Panel, Point};
use static_cell::ConstStaticCell;
use uc8253::Frame;

/// The services and the screens, once there is a place for them.
static PARTS: Signal<Cs, (&'static mut System, &'static mut Shell)> = Signal::new();
static CANVAS: ConstStaticCell<Frame> = ConstStaticCell::new(Frame::white());

/// Counted since the last [`take_stats`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub draws: u32,
    pub draw_sum_us: u32,
    pub draw_max_us: u32,
    /// Handling an event, without drawing.
    pub event_max_us: u32,
    /// The longest piece of the services' own work.
    pub work_max_us: u32,
    /// Pictures that followed the one before within [`MOVING`], how long
    /// that took together, and the longest time between two.
    pub moving: u32,
    pub moving_ms: u32,
    pub gap_max_ms: u32,
}

/// The services want time so often after something happened, and for so long:
/// what was typed is stored a second later, an app's state after ten.
const BEAT: Duration = Duration::from_millis(250);
const BEATS: Duration = Duration::from_secs(15);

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
    work_max_us: 0,
    moving: 0,
    moving_ms: 0,
    gap_max_ms: 0,
}));
static DRAWING: AtomicBool = AtomicBool::new(false);
static DRAWN: AtomicBool = AtomicBool::new(false);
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

/// The panel has taken a picture of the interface.
pub fn has_drawn() -> bool {
    DRAWN.load(Ordering::Relaxed)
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
/// moved to their places, so this needs one of some 3 MB. The interface may
/// ask for memory at once, so it starts when that stack is gone again.
pub fn build(guarded: Guarded) {
    PARTS.signal(memory::with_huge_stack(guarded, || {
        let sys = memory::place(system::start);
        live::apply(&mut sys.rest);
        let shell = memory::place(|| Shell::new(sys, Instant::now().as_millis()));
        (sys, shell)
    }));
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
    // When the services want to go on, and when something last happened.
    let mut work = Instant::now();
    let mut touched = Instant::now();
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
            DRAWN.store(true, Ordering::Relaxed);
        }
        if sys.code_waits() {
            // The picture that says "One moment" is on its way.
            let start = Instant::now();
            sys.check_code(system::blocks());
            println!("hand_code ms={}", start.elapsed().as_millis());
            shell.notify(sys, Notice::Changed, ms());
            continue;
        }
        let mut due = shell.due().map_or(Instant::MAX, Instant::from_millis).min(work);
        if apps.is_active() {
            // Somebody has to notice when it does not answer.
            due = due.min(Instant::now() + Duration::from_millis(500));
        }
        let event = match select3(EVENTS.receive(), Timer::at(due), rune::FROM_RUNE.wait()).await {
            Either3::First(e) => Some(e),
            _ => None,
        };
        let start = Instant::now();
        sys.set_time(live::unix().unwrap_or(0), Zone::Floating, start.as_millis());
        if event.is_some() {
            touched = start;
        }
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
            if let What::Restart(how) = e.what {
                restart(shell, sys, how, ms()).await;
                continue;
            }
            handle(shell, sys, e, &mut since);
        }
        if shell.due().is_some_and(|d| d <= ms()) {
            shell.tick(sys, ms());
        }
        if apps.step(sys) {
            shell.notify(sys, Notice::Changed, ms());
        }
        if let Some(n) = news(sys) {
            shell.notify(sys, n, ms());
        }
        work = serve_stores(shell, sys, touched);
        serve(shell, sys).await;
        change(|s| s.event_max_us = s.event_max_us.max(start.elapsed().as_micros() as u32));
    }
}

/// What the services have to say.
fn news(sys: &mut System) -> Option<Notice> {
    if let Some(e) = sys.organiser.problem() {
        println!("hand_error records {e:?}");
        return Some(Notice::NotSaved { full: matches!(e, Error::Full(_)) });
    }
    if sys.not_kept() {
        return Some(Notice::NotSaved { full: false });
    }
    sys.organiser.rings().then_some(Notice::Alarm)
}

/// One piece of the services' own work, unless somebody moves something:
/// erasing a sector stops everything for 46 ms. Returns when to come again.
fn serve_stores(shell: &mut Shell, sys: &mut System, touched: Instant) -> Instant {
    let now = Instant::now();
    if is_moving() {
        return now + BEAT;
    }
    let done = sys.work();
    let us = now.elapsed().as_micros() as u32;
    change(|s| s.work_max_us = s.work_max_us.max(us));
    match done {
        Work::Idle if touched.elapsed() < BEATS => now + BEAT,
        Work::Idle => Instant::MAX,
        Work::More => now,
        Work::Changed => {
            shell.notify(sys, Notice::Changed, now.as_millis());
            now
        }
    }
}

/// One finger on the glass, whether it has just come or moved.
fn moves(what: What) -> bool {
    matches!(what, What::Touch([Some(_), None]))
}

fn handle(shell: &mut Shell, sys: &mut System, e: Event, since: &mut Option<Instant>) {
    let now = e.at.as_millis();
    if matches!(e.what, What::Key(..) | What::Touch(_)) {
        INPUT.store(Instant::now().as_millis() as u32, Ordering::Relaxed);
    }
    let time = sys.rest.now;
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
            let minute = live::apply(&mut sys.rest);
            shell.notify(sys, if minute { Notice::Minute } else { Notice::Changed }, now);
            return;
        }
        What::Restart(_) => return,
    }
    if sys.rest.now != time {
        live::set_clock(sys.rest.now);
    }
}

/// Does what the screens have asked the system for, as far as this firmware
/// can.
async fn serve(shell: &mut Shell, sys: &mut System) {
    live::wish_gps(sys.rest.gps);
    match sys.rest.action.take() {
        Some(Action::Clean) => panel::ORDERS.send(panel::Order::Clean).await,
        Some(Action::Restart) => restart(shell, sys, How::Again, Instant::now().as_millis()).await,
        Some(Action::Install) => restart(shell, sys, How::Install, Instant::now().as_millis()).await,
        Some(other) => println!("hand_todo {other:?}"),
        None => {}
    }
}

/// Stores what is open and restarts, or tells the owner why not.
async fn restart(shell: &mut Shell, sys: &mut System, how: How, now: u64) {
    sys.keep();
    if let Err(e) = sys.organiser.save() {
        println!("hand_error records {e:?}");
    }
    let why = restart::go(how).await;
    println!("hand_error {why}");
    shell.notify(sys, Notice::Refused(why), now);
}

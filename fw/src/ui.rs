//! The interface: `hand-apps` on core 1, drawing into a picture of its own.
//!
//! What stands behind the screens is [`crate::system`], which works here
//! too, a short piece at a time, while nobody moves anything.
#[cfg(feature = "cellular")]
use crate::cell;
use crate::{
    apps::Apps,
    awake::{Turn, is_alone, turn},
    bluetooth, card,
    charge::Guarded,
    dog, flash,
    hardware::{self, MOTOR, Motor},
    input::{self, Event, What},
    light, live, lora, memory, mic, motion, music, nap, net, off, panel, parts, port, post,
    restart::{self, How},
    rune, sound, ssh,
    system::{self, System},
    tunnel,
};
use core::{
    cell::Cell,
    sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering},
};
use embassy_futures::{
    join::join,
    select::{Either3, Either4, select, select3, select4},
};
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs},
    signal::Signal,
};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use hand_apps::{
    Id, Narrator, Notice, Shell,
    services::{
        Action, Console, Device as _, Flag, Level, Lock, Maps as _, Pref, Radio, Request, Settings as _, Test,
        Vault as _,
    },
};
use hand_board::light::{Keys, Wish};
use hand_pim::{store::Error, zone::Zone};
use hand_system::{Work, rune::Order, saver::Charge};
use hand_ui::{Panel, Point};
use static_cell::ConstStaticCell;
use uc8253::Frame;

/// The services and the screens, once there is a place for them.
static PARTS: Signal<Cs, (&'static mut System, &'static mut Shell, &'static mut Narrator)> = Signal::new();
static CANVAS: ConstStaticCell<Frame> = ConstStaticCell::new(Frame::blank());

/// Counted since the last [`take_stats`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub draws: u32,
    pub draw_sum_us: u32,
    pub draw_max_us: u32,
    /// Handling an event, without drawing.
    pub event_max_us: u32,
    /// The longest piece of the services' own work.
    pub work: Piece,
    /// Pictures that followed the one before within [`MOVING`], how long
    /// that took together, and the longest time between two.
    pub moving: u32,
    pub moving_ms: u32,
    pub gap_max_ms: u32,
    /// Rounds of [`run`] while something moves, and what they consist of.
    pub rounds: u32,
    pub spent: Spent,
}

/// One piece of the services' own work.
#[derive(Clone, Copy, Debug, Default)]
#[expect(dead_code, reason = "printed")]
pub struct Piece {
    pub max_us: u32,
    /// It was for the card or the network, and not for the stores.
    pub card: bool,
    /// Of the flash. An erased sector takes 46 ms, a written one some 14.
    pub sectors_erased: u32,
    pub bytes_written: u32,
    pub done: Option<Work>,
}

/// What a round of [`run`] consists of, in this order.
#[derive(Clone, Copy)]
enum Part {
    Draw,
    /// Waiting for the panel to take the picture.
    Panel,
    /// Waiting for a finger, a key or the time.
    Wait,
    Clock,
    Input,
    Tick,
    Rune,
    News,
    Stores,
    Serve,
}
const PARTS_OF_ROUND: usize = Part::Serve as usize + 1;

/// All rounds together and the longest, in microseconds, by [`Part`].
#[derive(Clone, Copy, Default)]
pub struct Spent([(u32, u32); PARTS_OF_ROUND]);

impl core::fmt::Debug for Spent {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        const NAMES: [&str; PARTS_OF_ROUND] =
            ["draw", "panel", "wait", "clock", "input", "tick", "rune", "news", "stores", "serve"];
        for (name, (sum, max)) in NAMES.iter().zip(self.0) {
            write!(f, " {name}={sum}/{max}")?;
        }
        Ok(())
    }
}

/// Measures the parts of one round.
struct Laps {
    last: Instant,
    us: [u32; PARTS_OF_ROUND],
}

impl Laps {
    fn new() -> Self {
        Self { last: Instant::now(), us: [0; PARTS_OF_ROUND] }
    }

    /// This part of the round is over.
    fn end(&mut self, p: Part) {
        let now = Instant::now();
        self.us[p as usize] = (now - self.last).as_micros() as u32;
        self.last = now;
    }
}

/// The services want time so often after something happened, and for so long:
/// what was typed is stored a second later, an app's state after ten.
const BEAT: Duration = Duration::from_millis(250);
const BEATS: Duration = Duration::from_secs(15);

/// How often to ask whether what waits for its time can go on.
const SLOWLY: Duration = Duration::from_secs(1);
/// Both while the device lies there and sleeps in between. Nobody types then:
/// what was typed is long stored, and an app's state is with the third time.
const RARELY: Duration = Duration::from_secs(5);
/// When somebody else has what the services need, for some hundredths of a
/// second.
const SOON: Duration = Duration::from_millis(10);
/// A restart waits for that, but not for ever: the next start goes on.
const ERASING: Duration = Duration::from_secs(2);

/// The name of our own stack.
pub const STACK: &str = "interface";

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
    work: Piece { max_us: 0, card: false, sectors_erased: 0, bytes_written: 0, done: None },
    moving: 0,
    moving_ms: 0,
    gap_max_ms: 0,
    rounds: 0,
    spent: Spent([(0, 0); PARTS_OF_ROUND]),
}));
static DRAWING: AtomicBool = AtomicBool::new(false);
static DRAWN: AtomicBool = AtomicBool::new(false);
/// When the last finger or key came, in milliseconds since the start.
static INPUT: AtomicU32 = AtomicU32::new(0);
/// The screen that is open, for the bench.
static OPEN: Mutex<Cs, Cell<(Id, Option<Id>)>> = Mutex::new(Cell::new((Id::Boot, None)));

/// A picture is being drawn: whoever can wait on core 0 leaves the caches and
/// the PSRAM alone.
pub fn wants_all() -> bool {
    DRAWING.load(Ordering::Relaxed)
}

/// The panel has taken a picture of the interface.
pub fn has_drawn() -> bool {
    DRAWN.load(Ordering::Relaxed)
}

/// When the last finger or key came.
#[cfg(feature = "doze")]
pub fn last_input() -> Option<Instant> {
    let (input, now) = (INPUT.load(Ordering::Relaxed), Instant::now());
    // It counts to 49 days and begins anew.
    let ago = (now.as_millis() as u32).wrapping_sub(input);
    (input != 0).then(|| now - Duration::from_millis(ago.into()))
}

/// Somebody moves something, so the next picture is due soon.
pub fn is_moving() -> bool {
    let input = INPUT.load(Ordering::Relaxed);
    input != 0 && (Instant::now().as_millis() as u32).wrapping_sub(input) < 100
}

/// A game moves something by itself, so the next picture is due soon.
pub fn is_playing() -> bool {
    PLAYING.load(Ordering::Relaxed)
}
static PLAYING: AtomicBool = AtomicBool::new(false);

/// When the panel had taken the first picture, and the first after the page
/// Starting, in milliseconds since the chip's timer began. 0: not yet.
static SEEN: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
pub fn seen() -> [u32; 2] {
    [0, 1].map(|i| SEEN[i].load(Ordering::Relaxed))
}

/// How fast one finger glides, in px/s. `None` if none does.
pub fn pace() -> Option<u32> {
    let pace = PACE.load(Ordering::Relaxed);
    (pace != 0 && is_moving()).then_some(pace)
}

/// Where the finger was, and when.
static WAY: Mutex<Cs, Cell<Option<(Point, Instant)>>> = Mutex::new(Cell::new(None));
static PACE: AtomicU32 = AtomicU32::new(0);

/// `Floating` stands for the time zone that the owner chose.
fn tell_time(sys: &mut System, now: Instant) {
    let utc = live::unix();
    sys.set_time(utc.unwrap_or(0), Zone::Floating, now.as_millis());
    crate::rune::set_ahead(utc.map_or(0, |t| sys.local(t) - t));
    #[cfg(feature = "doze")]
    {
        sys.rest.awake = Some(crate::doze::why());
    }
}

fn follow(finger: Option<Point>, at: Instant) {
    let before = WAY.lock(|w| w.replace(finger.map(|p| (p, at))));
    let pace = match (finger, before) {
        (Some(p), Some((q, then))) => {
            let ms = (at - then).as_millis().clamp(1, 1000) as u32;
            let now = p.x.abs_diff(q.x).max(p.y.abs_diff(q.y)) * 1000 / ms;
            // One place of the touch panel may be a few pixels off.
            (PACE.load(Ordering::Relaxed) + now).div_ceil(2)
        }
        _ => 0,
    };
    PACE.store(pace, Ordering::Relaxed);
}

pub fn take_stats() -> Stats {
    STATS.lock(Cell::take)
}

pub fn open() -> (Id, Option<Id>) {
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
        // Before the services, which have the lexicon for the voice.
        sound::prepare();
        let sys = memory::place(system::start);
        live::apply(&mut sys.rest);
        let shell = memory::place(|| Shell::new(sys, Instant::now().as_millis()));
        (sys, shell, memory::place(Narrator::new))
    }));
}

#[embassy_executor::task]
pub async fn run() {
    let (sys, shell, narrator) = PARTS.wait().await;
    // Now, as the stack that these were built on lay there too.
    memory::give_back(&mut sys.map, &mut sys.next_list);
    let ms = || Instant::now().as_millis();
    // Before anything is drawn: the first page is the one that still stands on
    // the glass, in the language of the owner.
    let mut apps = Apps::default();
    if apps.speak(sys) {
        shell.notify(sys, Notice::Changed, ms());
    }
    let canvas = CANVAS.take();
    canvas.clear(false);
    // Then Home comes at once, and the page Starting would only flash by.
    let at_once = panel::is_stood() && parts::has(parts::SERVICES);
    if panel::is_stood() {
        // Nobody sees this: the panel has to know what it shows already.
        shell.draw_off(&mut Panel(canvas.words_mut()));
        panel::publish(canvas, None);
        panel::TAKEN.wait().await;
    }
    apps.prepare();
    let mut since = None;
    let mut last = Instant::MIN;
    // When the services want to go on, and when something last happened.
    let mut work = Instant::now();
    let mut touched = Instant::now();
    // When the services were last asked for news, and when something rings.
    let mut asked = Instant::MIN;
    let mut alarm = Instant::MAX;
    let mut rings = false;
    let mut desk = card::Desk::default();
    // The line to the network, if there is one.
    let line = net::LINE.try_get().copied();
    let nets = net::NETS.try_get().copied();
    let vpn = tunnel::LINE.try_get().map(|l| &l.vpn);
    // And those of the terminal.
    let shell_lines = ssh::LINES.try_get();
    let letters = post::LINE.try_get().copied();
    let mut nets_due = Instant::MAX;
    let mut shell_due = Instant::MAX;
    let mut boards_due = Instant::MAX;
    loop {
        dog::interface(true);
        let mut laps = Laps::new();
        if shell.take_dirty() && !(at_once && shell.screen() == Id::Boot) {
            let at = shell.next_picture(sys.flag(Flag::Saver), last.as_millis());
            Timer::at(Instant::from_millis(at)).await;
            let start = Instant::now();
            DRAWING.store(true, Ordering::Relaxed);
            apart(|| draw(shell, sys, narrator, &mut Panel(canvas.words_mut()), start.as_millis()));
            DRAWING.store(false, Ordering::Relaxed);
            PLAYING.store(shell.moves(), Ordering::Relaxed);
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
            sys.look_at(shell.front());
            light_up(shell, sys, false);
            laps.end(Part::Draw);
            // One picture ahead of the panel is enough.
            // Experiments keep the panel for longer than the dog would wait.
            dog::interface(cfg!(not(feature = "glass")));
            panel::TAKEN.wait().await;
            DRAWN.store(true, Ordering::Relaxed);
            for at in &SEEN[..1 + usize::from(now.0 != Id::Boot)] {
                if at.load(Ordering::Relaxed) == 0 {
                    at.store(ms() as u32, Ordering::Relaxed);
                }
            }
        }
        // Somebody else may use the memory for it, and hears of it below: an
        // area of a map, or a picture that is being made.
        let code_waits = sys.code_waits();
        if code_waits && memory::is_room_lost() {
            sys.check_code(&mut []);
            shell.notify(sys, Notice::Changed, ms());
            continue;
        }
        if code_waits && let Some(mut room) = memory::lend_all(&mut sys.map, &mut sys.next_list) {
            // The picture that says "One moment" is on its way.
            let start = Instant::now();
            apart(|| sys.check_code(room.blocks()));
            drop(room);
            memory::give_back(&mut sys.map, &mut sys.next_list);
            println!("hand_code ms={}", start.elapsed().as_millis());
            shell.notify(sys, Notice::Changed, ms());
            continue;
        }
        let mut due = shell.due().map_or(Instant::MAX, Instant::from_millis).min(work).min(alarm).min(nets_due);
        due = due.min(shell_due).min(boards_due).min(narrator.due().map_or(Instant::MAX, Instant::from_millis));
        if apps.is_active() {
            // Somebody has to notice when it does not answer.
            let soon = if is_alone() { RARELY } else { Duration::from_millis(500) };
            due = due.min(Instant::now() + soon);
        }
        if code_waits || sys.updates.wants() {
            due = due.min(Instant::now() + SOON);
        }
        let next = sys.updates.due().into_iter().chain(sys.map.due()).min();
        due = due.min(next.map_or(Instant::MAX, Instant::from_millis));
        laps.end(Part::Panel);
        let news_of_net = async {
            match line {
                Some(l) => l.news().await,
                None => core::future::pending().await,
            }
        };
        let computers = port::SHARED.try_get();
        let news_of_sync = async {
            match computers {
                Some(c) => c.news().await,
                None => core::future::pending().await,
            }
        };
        let news_of_ssh = async {
            match shell_lines {
                Some(l) => ssh::news(l).await,
                None => core::future::pending().await,
            }
        };
        let news_of_post = async {
            match letters {
                Some(l) => l.news().await,
                None => core::future::pending().await,
            }
        };
        let news_of_vpn = async {
            match vpn {
                Some(l) => l.news().await,
                None => core::future::pending().await,
            }
        };
        let news_of_post = async {
            select3(news_of_post, news_of_vpn, bluetooth::news()).await;
        };
        #[cfg(feature = "cellular")]
        let news_of_post = async {
            select(news_of_post, cell::news()).await;
        };
        let told = select3(news_of_net, news_of_sync, select(news_of_ssh, news_of_post));
        port::listen(shell, sys.is_open(Lock::Device));
        dog::interface(false);
        let mut synced = false;
        let (event, called) =
            match select4(input::events().receive(), Timer::at(due), rune::FROM_RUNE.wait(), told).await {
                Either4::First(e) => (Some(e), false),
                Either4::Fourth(Either3::Second(())) => {
                    synced = true;
                    (None, false)
                }
                Either4::Second(()) | Either4::Fourth(_) => (None, false),
                Either4::Third(()) => (None, true),
            };
        dog::interface(true);
        turn(Turn::Interface);
        laps.end(Part::Wait);
        let start = Instant::now();
        tell_time(sys, start);
        if synced || computers.is_some_and(|c| c.take_news()) {
            shell.notify(sys, Notice::Changed, ms());
        }
        // A finger on its way changes nothing that the services would have to
        // tell at once.
        let mut glides = event.is_some_and(|e| moves(e.what)) && is_moving();
        laps.end(Part::Clock);
        let mut waiting = event;
        let mut pressed = false;
        while let Some(e) = waiting {
            // What came while we were drawing belongs into the same picture.
            waiting = input::events().try_receive().ok();
            // The receiver speaks every second, and nobody has done anything.
            // Nor at a full minute: what that changes is stored at the next.
            if !matches!(e.what, What::Place) && !(matches!(e.what, What::Live) && is_alone()) {
                touched = start;
            }
            // Of a finger's way only the last place counts: a screen takes
            // 5 ms to handle each.
            if moves(e.what) && waiting.is_some_and(|w| moves(w.what)) {
                since.get_or_insert(e.at);
                continue;
            }
            glides &= moves(e.what);
            pressed |= matches!(e.what, What::Key(_, true) | What::Touch([Some(_), _]));
            if let What::Restart(how) = e.what {
                restart(shell, sys, how, ms()).await;
                continue;
            }
            #[cfg(feature = "off-timer")]
            if let What::Off(wake) = e.what {
                switch_off(shell, sys, canvas, wake).await;
                continue;
            }
            if matches!(e.what, What::Live) {
                _ = sys.night((ms().saturating_sub(shell.used()) / 60_000) as u32);
            }
            handle(shell, sys, e, &mut since);
        }
        if apart(|| bluetooth::type_in(shell, sys, ms())) {
            (touched, pressed, glides) = (start, true, false);
            used();
        }
        laps.end(Part::Input);
        if shell.due().is_some_and(|d| d <= ms()) {
            apart(|| shell.tick(sys, ms()));
        }
        light_up(shell, sys, pressed);
        apart(|| sound::say(sys, narrator, ms()));
        laps.end(Part::Tick);
        let ask = !glides || asked.elapsed() >= BEAT;
        if (ask || called || apps.is_active())
            && let Some(n) = apart(|| apps.step(sys))
        {
            shell.notify(sys, n, ms());
        }
        laps.end(Part::Rune);
        if ask {
            asked = start;
            if let Some(n) = news(sys) {
                // The motor begins anew, also if the last alarm's page is open.
                rings &= !matches!(n, Notice::Alarm);
                if matches!(n, Notice::Alarm) && alarm <= Instant::now() {
                    nap::rang(alarm);
                }
                shell.notify(sys, n, ms());
            }
            alarm = sys.next_alarm().map_or(Instant::MAX, live::until);
            #[cfg(feature = "doze")]
            crate::doze::plan(alarm);
            if let Some(l) = nets {
                let watched = shell.screen() == Id::Wifi || shell.sheet() == Some(Id::WifiJoin);
                if apart(|| sys.exchange_nets(l, watched)) {
                    shell.notify(sys, Notice::Changed, ms());
                }
                nets_due = sys.nets_due().map_or(Instant::MAX, Instant::from_millis);
            }
            // Before those that want the network, since it decides whether they get it.
            if let Some(l) = vpn
                && apart(|| sys.exchange_vpn(l))
            {
                shell.notify(sys, Notice::Changed, ms());
            }
            boards_due = apart(|| bluetooth::trade(shell, sys, ms())).map_or(Instant::MAX, Instant::from_millis);
            if let Some(n) = lora::trade(sys) {
                shell.notify(sys, n, ms());
            }
            #[cfg(feature = "cellular")]
            cell::trade(shell, sys, ms());
            if let Some(l) = letters
                && let Some(n) = apart(|| sys.exchange_post(l, tunnel::is_open()))
            {
                // As above: only a message is a reason behind the lock.
                if n != Notice::Changed || !shell.is_locked(sys) {
                    shell.notify(sys, n, ms());
                }
            }
            if sys.code_waits() || sys.gallery.want().is_some() || sys.exchange_wants() {
                sys.make_room();
            }
            if let Some(l) = line
                && apart(|| sys.exchange_net(l, tunnel::is_open()))
            {
                shell.notify(sys, Notice::Changed, ms());
            }
            // What a host says behind the lock is no reason to draw that anew.
            let seen = shell.screen() == Id::Terminal;
            if let Some(l) = shell_lines
                && apart(|| sys.exchange(l, tunnel::is_open(), seen))
            {
                ssh::tell(&Console::link(sys));
                if !shell.is_locked(sys) {
                    shell.notify(sys, Notice::Changed, ms());
                }
            }
            shell_due = sys.console_due().map_or(Instant::MAX, Instant::from_millis);
        }
        // A map that is being moved wants its next piece soon.
        if (ask || shell.screen() == Id::Maps)
            && let Some(n) = apart(|| desk.trade(sys, shell.used()))
        {
            shell.notify(sys, n, ms());
        }
        laps.end(Part::News);
        work = serve_stores(shell, sys, &mut desk, touched);
        laps.end(Part::Stores);
        serve(shell, sys, canvas, &mut rings).await;
        // Up here nothing of the screens is on the stack any more. A finger on
        // its way locks nothing.
        if ask && memory::wipe(STACK, |bottom| sys.wipe_secrets(bottom, false)) {
            memory::LOCKED.iter().for_each(|l| l.signal(()));
            input::wipe();
            sound::hush();
            if narrator.has_spoken() {
                narrator.forget();
                // What is there now it has to hear anew.
                shell.notify(sys, Notice::Changed, ms());
            }
        }
        laps.end(Part::Serve);
        let moving = is_moving();
        change(|s| {
            s.event_max_us = s.event_max_us.max(start.elapsed().as_micros() as u32);
            if moving {
                s.rounds += 1;
                for ((sum, max), us) in s.spent.0.iter_mut().zip(laps.us) {
                    *sum += us;
                    *max = us.max(*max);
                }
            }
        });
    }
}

/// Keeps what `f` needs on the stack out of the frame of whoever calls it.
/// That of [`run`] lies below everything the interface ever does.
#[inline(never)]
fn apart<T>(f: impl FnOnce() -> T) -> T {
    f()
}

/// Draws, and lets the screen reader listen if the owner has one.
fn draw(shell: &mut Shell, sys: &mut System, narrator: &mut Narrator, panel: &mut Panel<'_>, now: u64) {
    if sys.pref(Pref::Speech) != 0 {
        return shell.draw(sys, &mut narrator.listen(panel, now), now);
    }
    shell.draw(sys, panel, now);
    if narrator.has_spoken() {
        narrator.forget();
        sound::hush();
    }
}

/// Tells the lights what they have to know: whether a key or a finger came,
/// and what the owner wants.
fn light_up(shell: &Shell, sys: &System, pressed: bool) {
    let keys = match sys.pref(Pref::KeyLight) {
        _ if sys.flag(Flag::Saver) => Keys::Never,
        0 => Keys::Never,
        2 => Keys::Always,
        _ => Keys::WithScreen,
    };
    let stay = usize::try_from(sys.pref(Pref::LightTime)).ok().and_then(|i| LIGHT_MS.get(i));
    // Where the screen has no light, this is the level of the keys.
    let screen = sys.level(Level::ScreenLight).clamp(0, 100) as u8;
    let has_screen = sys.has(hand_apps::services::Part::ScreenLight);
    let keys = if screen == 0 && !has_screen { Keys::Never } else { keys };
    // In the hardware test each shines as brightly as it may.
    static TESTED: AtomicBool = AtomicBool::new(false);
    let tested = sys.rest.testing == Some(Test::Lights);
    if TESTED.swap(tested, Ordering::Relaxed) != tested {
        light::fix(tested.then_some([if has_screen { 100 } else { 0 }, 100]));
    }
    let wish = Wish { screen, keys, stay_ms: stay.copied().unwrap_or(LIGHT_MS[1]) };
    light::follow(wish, pressed, shell.is_locked(sys));
}

/// The card's work comes at least so often while a track grows, which wants to
/// be written every ten seconds.
const TRACK: Duration = Duration::from_secs(5);

/// The choices of "Light stays on".
const LIGHT_MS: [u32; 5] = [5_000, 15_000, 30_000, 60_000, 300_000];

/// What the services have to say.
#[inline(never)]
fn news(sys: &mut System) -> Option<Notice> {
    if let Some(e) = sys.organiser.problem() {
        println!("hand_error records {e:?}");
        return Some(Notice::NotSaved { full: matches!(e, Error::Full(_)) });
    }
    if let Some(full) = sys.card_failed() {
        return Some(Notice::CardNotWritten { full });
    }
    if let Some(n) = sys.card_news() {
        return Some(n);
    }
    if sys.not_kept() {
        return Some(Notice::NotSaved { full: false });
    }
    sys.rings().then_some(Notice::Alarm)
}

/// One piece of the services' own work, unless somebody moves something:
/// erasing a sector stops everything for 46 ms. Returns when to come again.
#[inline(never)]
fn serve_stores(shell: &mut Shell, sys: &mut System, desk: &mut card::Desk, touched: Instant) -> Instant {
    let now = Instant::now();
    if is_moving() {
        return now + BEAT;
    }
    let before = flash::changed();
    let mut done = sys.work();
    let card = done == Work::Idle;
    if card {
        // The owner's own words come first, then the card.
        match desk.work(sys) {
            Some(w) => done = w,
            None => return now + SOON,
        }
    }
    let max_us = now.elapsed().as_micros() as u32;
    let after = flash::changed();
    change(|s| {
        if max_us > s.work.max_us {
            let (sectors_erased, bytes_written) = (after.0 - before.0, after.1 - before.1);
            s.work = Piece { max_us, card, sectors_erased, bytes_written, done: Some(done) };
        }
    });
    let next = match done {
        Work::Idle if touched.elapsed() < BEATS => now + if is_alone() { RARELY } else { BEAT },
        // Deleted things are not all erased yet, perhaps since before the
        // last start. It goes on when it may.
        // And a download that failed is tried again.
        Work::Idle if tunnel::is_open() => now + SLOWLY,
        Work::Idle if sys.organiser.has_remains() => now + if is_alone() { RARELY } else { SLOWLY },
        Work::Idle => Instant::MAX,
        Work::More => now,
        Work::Changed => {
            shell.notify(sys, Notice::Changed, now.as_millis());
            now
        }
    };
    // A track is written while it grows, also in the dark.
    let grows = sys.trip().is_some_and(|t| !t.paused);
    if grows { next.min(now + TRACK) } else { next }
}

/// One finger on the glass, whether it has just come or moved.
fn moves(what: What) -> bool {
    matches!(what, What::Touch([Some(_), None]))
}

/// Somebody is there.
fn used() {
    let now = Instant::now().as_millis() as u32;
    if now.wrapping_sub(INPUT.swap(now, Ordering::Relaxed)) > 1000 {
        card::USED.signal(());
    }
}

#[inline(never)]
fn handle(shell: &mut Shell, sys: &mut System, e: Event, since: &mut Option<Instant>) {
    let now = e.at.as_millis();
    if matches!(e.what, What::Key(..) | What::Touch(_)) {
        used();
    }
    let time = sys.rest.now;
    match e.what {
        What::Key(s, down) => {
            since.get_or_insert(e.at);
            shell.switch(sys, s, down, now);
        }
        What::Touch(fingers) => {
            follow(fingers[0].filter(|_| fingers[1].is_none()), e.at);
            since.get_or_insert(e.at);
            let mut all = [Point { x: 0, y: 0 }; 2];
            let n = all.iter_mut().zip(fingers.iter().flatten()).map(|(a, f)| *a = *f).count();
            shell.touch(sys, &all[..n], now);
        }
        What::Notice(n) => {
            if matches!(n, Notice::Message { .. }) {
                sound::message(sys);
            }
            shell.notify(sys, n, now);
        }
        What::Live => {
            let (time, learned) = live::apply(&mut sys.rest);
            if learned {
                sys.has_learned();
            }
            #[cfg(feature = "doze")]
            crate::doze::came(crate::doze::Round::Interface);
            if let Some((now, set)) = live::shown() {
                nap::shown(now, set);
            }
            shell.notify(sys, if time { Notice::Minute } else { Notice::Changed }, now);
            return;
        }
        What::Place => {
            live::locate(&mut sys.map);
            if !shell.is_locked(sys) {
                shell.notify(sys, Notice::Changed, now);
            }
            return;
        }
        What::Services | What::Restart(_) => return,
        #[cfg(feature = "off-timer")]
        What::Off(_) => return,
    }
    if sys.rest.now != time {
        live::set_clock(sys.rest.now);
    }
}

/// Does what the screens have asked the system for, as far as this firmware
/// can.
async fn serve(shell: &mut Shell, sys: &mut System, canvas: &mut Frame, rings: &mut bool) {
    sound::allow(sys);
    #[cfg(feature = "cellular")]
    cell::allow(sys);
    if core::mem::replace(&mut sys.rest.audio, sound::works()) != sound::works() {
        shell.notify(sys, Notice::Changed, Instant::now().as_millis());
    }
    hardware::let_shake(sys.rest.pref(Pref::Vibrate) != 0);
    let raise = sys.rest.pref(Pref::RaiseToWake) != 0;
    motion::trade(&mut sys.rest, raise);
    if let Some(other) = sys.rest.time_choice.take() {
        live::choose_time(other);
    }
    live::wish_gps(sys.rest.is_on(Radio::Gps));
    lora::wish(sys.rest.is_on(Radio::Mesh));
    let saves = sys.rest.flag(Flag::Saver);
    live::wish_clock(match sys.rest.pref(Pref::TimeFrom) {
        // The receiver takes more than all else then.
        0 if saves => 1,
        3 if saves => 2,
        from => from,
    });
    weigh(shell, sys).await;
    live::watch_clock(shell.shows_clock());
    // The page of the alarm is open until somebody answers.
    let rings_now = shell.screen() == Id::Alarm || shell.sheet() == Some(Id::Alarm);
    if core::mem::replace(rings, rings_now) != rings_now {
        MOTOR.signal(if rings_now { Motor::Alarm } else { Motor::Off });
        // A trial of sleeping goes on in an empty room: the motor is enough.
        sound::alarm(sys, rings_now && !nap::runs());
    }
    #[cfg(feature = "cellular")]
    cell::shake(sys, rings_now);
    while let Some(order) = sys.take_order() {
        match order {
            // The alarm is more important.
            _ if rings_now => {}
            Order::Buzz(times) => MOTOR.signal(Motor::Program(times)),
            Order::Beep { hertz, ms } => sound::beep(sys, hertz, ms),
            Order::Play { program, name } => sound::file(sys, program, &name),
        }
    }
    match sys.rest.action.take() {
        Some(Action::Clean) => panel::ORDERS.send(panel::Order::Clean).await,
        Some(Action::Restart) => restart(shell, sys, How::Again, Instant::now().as_millis()).await,
        Some(Action::Install) => restart(shell, sys, How::Install, Instant::now().as_millis()).await,
        Some(Action::SwitchOff) => switch_off(shell, sys, canvas, off::Wake::Key).await,
        Some(other) => println!("hand_todo {other:?}"),
        None => {}
    }
    match sys.rest.request.take() {
        Some(Request::TrySound) => sound::try_both(sys),
        Some(Request::TryShake) => MOTOR.signal(Motor::Test),
        Some(Request::UseCard) => card::LOOK.signal(card::Want::Look(0)),
        Some(r) => println!("hand_todo {r:?}"),
        None => {}
    }
}

/// Nothing of the device would break, but an update or the formatting of the
/// card would have to begin anew.
fn settled(sys: &System) -> Result<(), &'static str> {
    if sys.updates.is_at_work() {
        return Err(sys.words.eject_held[4]);
    }
    #[cfg(feature = "card-reader")]
    if sys.care.lends() || sys.card_use() == hand_apps::services::CardUse::Lent {
        return Err(sys.words.lend_first);
    }
    if sys.care.formats() { Err(sys.words.eject_busy) } else { Ok(()) }
}

/// Stores what is open and restarts, or tells the owner why not.
async fn restart(shell: &mut Shell, sys: &mut System, how: How, now: u64) {
    if let Err(why) = restart::can(how).and_then(|()| settled(sys)) {
        return refuse(shell, sys, why, now);
    }
    put_away(sys).await;
    refuse(shell, sys, restart::go(how).await, now);
}

/// Stores everything, wipes the keys, draws the last page and sleeps, or tells
/// the owner why not.
async fn switch_off(shell: &mut Shell, sys: &mut System, canvas: &mut Frame, wake: off::Wake) {
    if let Err(why) = off::can(wake).and_then(|()| settled(sys)) {
        return refuse(shell, sys, why, Instant::now().as_millis());
    }
    // A song would play on while the panel draws, and the card would be written
    // for it until the moment of sleep.
    sys.music.pause();
    put_away(sys).await;
    let _nobody_writes = with_timeout(Duration::from_secs(2), card::FILES.lock()).await;
    sound::hush();
    MOTOR.signal(Motor::Off);
    light::end();
    lora::wish(false);
    // From here on there is no way back but a restart. Nothing of the owner's
    // is on this page.
    shell.draw_off(&mut Panel(canvas.words_mut()));
    panel::publish(canvas, None);
    // Waiting is not work, and the guard goes on until the end.
    dog::interface(false);
    let end = async {
        panel::ORDERS.send(panel::Order::Off).await;
        input::BLIND.signal(());
        net::hush().await;
        // The panel must not lie there for days with its voltages on. The next
        // start puts it right.
        if with_timeout(Duration::from_secs(10), panel::OFF.wait()).await != Ok(true) {
            println!("hand_error the panel does not switch off");
            restart::now();
        }
        if with_timeout(Duration::from_secs(2), input::BLINDED.wait()).await.is_err() {
            println!("hand_error the glass does not sleep");
        }
        off::GO.signal(wake);
        // It waits for the key to be let go, for ten seconds at most.
        Timer::after_secs(30).await;
        println!("hand_error the device does not sleep");
        restart::now()
    };
    // With a full queue the task of the side key would wait for us.
    let nobody = async {
        loop {
            input::events().receive().await;
        }
    };
    join(end, nobody).await;
}

/// What the battery allows, and what the owner has to hear about it.
async fn weigh(shell: &mut Shell, sys: &mut System) {
    let (charge, percent) = live::charge();
    if let Some(n) = sys.rest.set_charge(charge) {
        shell.notify(sys, n, Instant::now().as_millis());
    }
    // Each percent may be the last. It does not switch itself off: nobody has
    // tried yet whether it comes back.
    static STORED: AtomicU8 = AtomicU8::new(u8::MAX);
    let now = if charge == Charge::Empty { percent } else { u8::MAX };
    if STORED.swap(now, Ordering::Relaxed) != now && charge == Charge::Empty {
        store(sys).await;
        println!("hand_battery stored percent={percent}");
    }
}

/// Writes down what is only in memory yet.
async fn store(sys: &mut System) {
    apart(|| {
        sys.keep();
        if let Err(e) = sys.organiser.save() {
            println!("hand_error records {e:?}");
        }
    });
    music::keep().await;
}

/// Stores what is open and wipes the keys.
async fn put_away(sys: &mut System) {
    mic::finish(sys).await;
    #[cfg(feature = "cellular")]
    {
        dog::interface(false);
        cell::end(sys).await;
        dog::interface(true);
    }
    store(sys).await;
    ssh::end().await;
    // Memory outlives a restart, so the keys must not. If the charger is
    // found unsafe a moment from now, the device stays on, and locked.
    memory::wipe(STACK, |bottom| sys.wipe_secrets(bottom, true));
    memory::LOCKED.iter().for_each(|l| l.signal(()));
    input::wipe();
    // Erasing needs no keys.
    let start = Instant::now();
    while sys.organiser.has_remains() && start.elapsed() < ERASING {
        tell_time(sys, Instant::now());
        if apart(|| sys.work()) == Work::Idle {
            break;
        }
    }
    // For the other threads to wipe their stacks.
    Timer::after_millis(20).await;
}

fn refuse(shell: &mut Shell, sys: &mut System, why: &'static str, now: u64) {
    println!("hand_error {why}");
    #[cfg(feature = "cellular")]
    cell::stay();
    shell.notify(sys, Notice::Refused(why), now);
}

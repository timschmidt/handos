//! What the glass shows while somebody goes through the screens: the pictures
//! of the interface go through the real driver, as `fw/src/panel.rs` calls it,
//! into a model of the controller and the panel.

mod panel;

use embassy_futures::block_on;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::script;
use hand_ui::{Point, WORDS};
use panel::{Dc, PALE, Pause, Tone, Wire};
use std::collections::VecDeque;
use uc8253::{Engine, FastDisplay, Frame, Kind, Preset, Uc8253, Update, driver::Mode};

type Display = FastDisplay<'static, Wire, Dc, Wire, Pause>;

const SLOT: u64 = 33_333;
/// As in `fw/src/panel.rs`.
const POWER_SLOTS: u16 = 300;
const MANY: u32 = 1000;
const PULSES: u8 = 4;
const READABLE: u32 = 200;
const DRAW_US: u64 = 40_000;

/// A sequence without a pattern, the same for the same start.
struct Dice(u64);
impl Dice {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
    fn between(&mut self, a: u64, b: u64) -> u64 {
        a + self.below(b - a)
    }
}

#[derive(Clone, Copy, Debug)]
enum What {
    Key(hand_ui::Switch, bool),
    Finger(Option<Point>),
}

/// The interface as `fw/src/ui.rs` runs it: it draws when something has
/// changed, and then waits until the panel has taken the picture.
struct Interface {
    sim: Sim<Real>,
    dice: Dice,
    /// What the person will do, and when, in µs.
    todo: VecDeque<(u64, What)>,
    last_input: u64,
    way: Option<(Point, u64)>,
    pace: u32,
    last_draw: u64,
    /// The next picture, and when it is finished.
    next: Option<(u64, Box<[u32; WORDS]>)>,
    waits: bool,
    from: u64,
    beat: u64,
    woken: bool,
}

impl Interface {
    fn is_moving(&self, us: u64) -> bool {
        self.last_input != 0 && us - self.last_input.min(us) < 100_000
    }

    fn follow(&mut self, finger: Option<Point>, us: u64) {
        let before = std::mem::replace(&mut self.way, finger.map(|p| (p, us)));
        self.pace = match (finger, before) {
            (Some(p), Some((q, then))) => {
                let ms = ((us - then) / 1000).clamp(1, 1000) as u32;
                (self.pace + p.x.abs_diff(q.x).max(p.y.abs_diff(q.y)) * 1000 / ms).div_ceil(2)
            }
            _ => 0,
        };
    }

    /// When something happens here next.
    fn due(&self) -> u64 {
        if let Some((at, _)) = self.next {
            return at;
        }
        if self.waits {
            return u64::MAX;
        }
        let tick = self.sim.stage.shell.due().map_or(u64::MAX, |ms| ms.saturating_mul(1000));
        let event = self.todo.front().map_or(u64::MAX, |e| e.0);
        tick.min(event).min(self.beat).max(self.from)
    }

    /// Lets it live until then.
    fn run(&mut self, until: u64) {
        while self.next.is_none() && !self.waits {
            let at = self.due();
            if at > until {
                return;
            }
            self.from = at;
            let s = &mut self.sim.stage;
            s.now = s.now.max(at / 1000);
            while let Some((_, what)) = self.todo.pop_front_if(|e| e.0 <= at) {
                (self.last_input, self.woken) = (at, true);
                match what {
                    What::Key(k, down) => self.sim.stage.shell.switch(&mut self.sim.stage.sys, k, down, at / 1000),
                    What::Finger(p) => {
                        self.follow(p, at);
                        let s = &mut self.sim.stage;
                        s.shell.touch(&mut s.sys, p.as_slice(), at / 1000);
                    }
                }
            }
            let s = &mut self.sim.stage;
            if s.shell.due().is_some_and(|d| d <= at / 1000) {
                s.shell.tick(&mut s.sys, at / 1000);
            }
            if at >= self.beat {
                self.beat = at + 100_000;
                self.sim.beat();
            }
            let s = &mut self.sim.stage;
            if s.shell.take_dirty() {
                s.now = s.now.max(s.shell.next_picture(false, self.last_draw / 1000));
                self.last_draw = s.now * 1000;
                let picture = Box::new(*s.frame());
                let takes = self.dice.between(3_000, 25_000);
                self.next = Some((self.last_draw + takes, picture));
                self.waits = true;
            }
        }
    }

    fn has_news(&mut self, us: u64) -> bool {
        self.run(us);
        self.next.as_ref().is_some_and(|n| n.0 <= us)
    }

    /// The panel has taken the picture.
    fn taken(&mut self, us: u64) {
        if self.next.is_none() {
            self.waits = false;
            self.from = self.from.max(us);
        }
    }
}

/// One refresh in the log.
#[derive(Clone, Debug)]
struct Line {
    us: u64,
    update: Update,
}

struct Unit {
    ui: Interface,
    display: Display,
    bus: Wire,
    frame: Box<Frame>,
    log: Vec<Line>,
    /// Pictures that the panel took, and when.
    pictures: Vec<(u64, Box<[u32; WORDS]>)>,
    // As the variables in `panel::run`.
    last: Option<u64>,
    next: u64,
    woken: Option<u8>,
    held: u8,
    owed: bool,
    asked: u64,
    /// How dark every pixel is, once somebody asks.
    tones: Vec<Tone>,
}

impl Unit {
    fn new(seed: u64) -> Self {
        let mut sim = Sim::new(start(Disk::new(), Vec::new()).unwrap());
        sim.started();
        let bus = Wire::default();
        let engine = Box::leak(Box::new(Engine::blank()));
        engine.set_up(Preset::FPS30.ladder);
        engine.undo_in_motion(Box::leak(Box::new([0; WORDS])));
        let driver = Uc8253::new(bus.clone(), Dc(bus.clone()), bus.clone(), Pause(bus.clone()));
        let mut display = FastDisplay::new(driver, engine, Preset::FPS30);
        display.idle_power_off = POWER_SLOTS;
        let mut frame = Box::new(Frame::black());
        // As `even` does it.
        display.engine_mut().stride = Some(PULSES);
        block_on(display.cleanup(&mut *frame)).unwrap();
        frame.words_mut().copy_from_slice(sim.stage.frame());
        block_on(display.settle(&mut *frame)).unwrap();
        let us = bus.0.borrow().us;
        let ui = Interface {
            sim,
            dice: Dice(seed * 2 + 1),
            todo: VecDeque::new(),
            last_input: 0,
            way: None,
            pace: 0,
            last_draw: 0,
            next: None,
            waits: false,
            from: us,
            beat: us,
            woken: false,
        };
        Self {
            ui,
            display,
            bus,
            frame,
            log: Vec::new(),
            pictures: Vec::new(),
            last: None,
            next: us,
            woken: None,
            held: 0,
            owed: false,
            asked: us,
            tones: vec![],
        }
    }

    fn now(&self) -> u64 {
        self.bus.0.borrow().us
    }

    fn sleep_until(&self, us: u64) {
        let b = &mut *self.bus.0.borrow_mut();
        b.us = b.us.max(us);
    }

    /// `panel::run`, until this time.
    fn run(&mut self, until: u64) {
        while self.now() < until {
            block_on(self.display.wait()).unwrap();
            let now = self.now();
            self.held = self.held.saturating_sub(1);
            let changed = match &self.ui.next {
                _ if !self.ui.has_news(now) => None,
                _ => self.ui.next.as_ref().map(|(_, p)| {
                    self.frame.words().iter().zip(p.iter()).map(|(a, b)| (a ^ b).count_ones()).sum::<u32>()
                }),
            };
            let news = changed.filter(|n| !(self.held > 0 && *n >= MANY));
            if let Some(changed) = news {
                let (_, picture) = self.ui.next.take().unwrap();
                self.frame.words_mut().copy_from_slice(&*picture);
                self.pictures.push((now, picture));
                self.owed = true;
                let slow = self.ui.is_moving(now) && self.ui.pace != 0 && self.ui.pace <= READABLE;
                (self.display.engine_mut().stride, self.held) =
                    if changed < MANY { (None, 1) } else { (Some(PULSES), if slow { 2 } else { 1 }) };
            }
            if self.owed && self.display.engine().stride.is_none() {
                self.owed = false;
                self.ui.taken(now);
            }
            let rest = news.is_none() && self.ui.is_moving(now) && self.display.engine().settled();
            let slots = (now - self.asked) / SLOT;
            self.display.engine_mut().rested(slots.saturating_sub(1) as u32);
            self.asked = now;
            let shown = if rest { None } else { block_on(self.display.show(&mut *self.frame)).unwrap() };
            let now = self.now();
            if self.owed && self.held <= 1 {
                if shown.is_some_and(|u| u.kind == Kind::Stride) {
                    self.sleep_until(now + u64::from(self.display.stride_us()).saturating_sub(DRAW_US));
                }
                self.owed = false;
                self.ui.taken(self.now());
            }
            if let Some(update) = shown {
                self.woken = None;
                for (t, net) in self.tones.iter_mut().zip(&self.bus.0.borrow().glass.net) {
                    t.follow(update.kind, PULSES, *net);
                }
                self.log.push(Line { us: now, update });
                self.last = Some(now);
                self.next = (self.next + SLOT).max(now);
                self.sleep_until(self.next);
                continue;
            }
            if !rest {
                match &mut self.woken {
                    Some(0) => {
                        self.woken = None;
                        block_on(self.display.driver().power_off()).unwrap();
                    }
                    Some(left) => *left -= 1,
                    None => {}
                }
            }
            let off = self.display.driver().mode() == Mode::Off;
            let next = if off { u64::MAX } else { self.now() + SLOT };
            // The first of: a picture, a key that wakes the supply, the slot.
            loop {
                let now = self.now();
                self.ui.woken &= off;
                if self.ui.has_news(now) || now >= next || now >= until {
                    break;
                }
                if std::mem::take(&mut self.ui.woken) {
                    if block_on(self.display.driver().resume()).unwrap() {
                        self.woken = Some(30);
                    }
                    break;
                }
                self.sleep_until(self.ui.due().max(now + 1).min(next).min(until));
            }
            self.next = self.now();
        }
    }

    fn wait(&mut self, ms: u64) {
        let us = self.now() + ms * 1000;
        self.run(us);
    }

    /// A pause as somebody at a script makes it, sometimes long enough for
    /// the panel's supply to go.
    fn pause(&mut self) {
        let ms = match self.ui.dice.below(12) {
            0 => self.ui.dice.between(9_000, 14_000),
            1..5 => self.ui.dice.between(100, 900),
            _ => self.ui.dice.between(900, 3_500),
        };
        self.wait(ms);
    }

    /// As `input::act` of the firmware.
    fn key(&mut self, names: &str) {
        let mut at = self.now();
        for k in names.split_whitespace().filter_map(script::switch) {
            self.ui.todo.push_back((at, What::Key(k, true)));
            self.ui.todo.push_back((at + 40_000 + self.ui.dice.below(3000), What::Key(k, false)));
            at += 80_000 + self.ui.dice.below(120_000);
        }
        self.run(at + 40_000);
    }

    fn drag(&mut self, a: (i32, i32), b: (i32, i32), ms: i32) {
        let mut at = self.now();
        let steps = ms / 12;
        for i in 0..=steps {
            let p = Point::new(a.0 + (b.0 - a.0) * i / steps, a.1 + (b.1 - a.1) * i / steps);
            if i == 0 || a != b {
                self.ui.todo.push_back((at, What::Finger(Some(p))));
            }
            at += 12_000 + self.ui.dice.below(1500);
        }
        self.ui.todo.push_back((at, What::Finger(None)));
        self.run(at + 20_000);
    }

    fn tap(&mut self, x: i32, y: i32) {
        self.drag((x, y), (x, y), 60);
        self.pause();
    }

    fn at(&self) -> hand_apps::Id {
        self.ui.sim.stage.shell.screen()
    }

    /// The bench's way to the top of the launcher.
    fn home(&mut self) {
        for _ in 0..8 {
            if self.at() == hand_apps::Id::Launcher {
                break;
            }
            self.key("backspace");
            self.pause();
        }
        assert_eq!(self.at(), hand_apps::Id::Launcher);
        self.drag((120, 80), (120, 260), 200);
        self.pause();
    }

    /// Taps an app of the launcher.
    fn go(&mut self, x: i32, y: i32, to: hand_apps::Id) {
        self.tap(x, y);
        assert_eq!(self.at(), to);
    }

    /// Lets the panel finish its work.
    fn rest(&mut self) {
        for _ in 0..200 {
            self.wait(500);
            if self.display.engine().finished() && self.ui.todo.is_empty() {
                return;
            }
        }
        panic!("the panel does not come to rest");
    }

    /// From here on it is known how dark every pixel is.
    fn look(&mut self) {
        self.rest();
        self.tones = self.bus.0.borrow().glass.net.iter().map(|n| Tone::settled(*n)).collect();
    }

    /// Pixels that have all the charge of black and are pale.
    fn pale(&self) -> Vec<(usize, usize)> {
        let all = self.tones.iter().enumerate().map(|(i, t)| ((i % 240, i / 240), t));
        let full = |(x, y): (usize, usize)| self.display.engine().charge(x, y) >= 28;
        all.filter(|(p, t)| full(*p) && t.dark < PALE).map(|(p, _)| p).collect()
    }

    /// Pixels where the glass has had another drive than the engine says, or
    /// is not what was drawn.
    fn wrong(&self) -> Vec<(usize, usize)> {
        let (bus, e) = (self.bus.0.borrow(), self.display.engine());
        let black = hand_sim::pixels(self.frame.words()).map(|white| !white);
        let all = (0..320).flat_map(|y| (0..240).map(move |x| (x, y)));
        let wrong = all.zip(black).filter(|((x, y), black)| {
            let net = bus.glass.net[y * 240 + x];
            net != 2 * e.net_drive(*x, *y) as i16 || *black != (net >= 40) || !black && net != 0
        });
        wrong.map(|(p, _)| p).collect()
    }
}

/// What was done on the unit between the two pictures of the webcam.
fn steps(u: &mut Unit) {
    use hand_apps::Id;
    // The quick panel, by a tap at the top right.
    u.tap(170, 8);
    u.pause();
    u.key("backspace");
    u.pause();
    u.home();
    u.go(210, 250, Id::Settings);
    u.tap(120, 236);
    assert_eq!(u.at(), Id::SettingsPage);
    u.tap(28, 304);
    u.pause();
    u.home();
    u.go(90, 185, Id::Music);
    u.home();
    u.go(150, 185, Id::Recorder);
    u.tap(40, 304);
    u.tap(120, 240);
    u.home();
    u.go(210, 250, Id::Settings);
    u.tap(120, 236);
    u.tap(50, 304);
    u.pause();
    u.home();
    u.go(90, 50, Id::Contacts);
    u.tap(25, 304);
    assert_eq!(u.at(), Id::ContactEdit);
    u.key("s t a r t e s t");
    u.pause();
    u.tap(167, 304);
    u.tap(30, 304);
    u.home();
}

#[test]
fn the_glass_has_the_drive_that_the_engine_counts() {
    let runs = std::env::var("GLASS_RUNS").map_or(3, |n| n.parse().unwrap());
    let from = std::env::var("GLASS_FROM").map_or(1, |n| n.parse().unwrap());
    let log = std::env::var("GLASS_LOG").is_ok();
    for seed in from..from + runs {
        let mut u = Unit::new(seed);
        steps(&mut u);
        u.rest();
        for l in &u.log {
            let (r, n) = (l.update.rows, l.update);
            if log {
                println!(
                    "{:9.3} {:?} rows {}..{} cols {}..{} rewritten {}",
                    l.us as f64 / 1e6,
                    n.kind,
                    r.0,
                    r.1,
                    n.cols.0,
                    n.cols.1,
                    n.rewritten
                );
            }
            // A window begins on an even byte and ends on an odd one.
            assert!(n.cols.0 % 2 == 0 && n.cols.1 % 2 == 1, "{n:?}");
            // VCOM swings only while every line is scanned.
            assert!(matches!(n.kind, Kind::Drive | Kind::Undo) || (r, n.cols) == ((0, 319), (0, 29)), "{n:?}");
        }
        assert_eq!(u.bus.0.borrow().glass.bare_swings, 0);
        assert_eq!(u.wrong(), [], "run {seed}");
        let end = u.now() as f64 / 1e6;
        println!("run {seed}: {} refreshes, {} pictures, {end:.0} s", u.log.len(), u.pictures.len());
        if std::env::var("GLASS_PNG").is_ok() {
            for (i, (at, p)) in u.pictures.iter().enumerate() {
                let path = format!("{}/{seed}-{i:04}-{}.png", std::env::var("GLASS_PNG").unwrap(), at / 1000);
                hand_sim::save_png(p, 1, path.as_ref()).unwrap();
            }
        }
    }
}

/// The line under the title and its tab are black on every page. What is pale
/// there stays so until the panel is cleaned; elsewhere the next page heals it.
#[test]
fn what_opens_over_a_page_leaves_no_grey_on_the_title() {
    use hand_apps::{Id, Notice};
    let banner = |u: &mut Unit| {
        let (s, now) = (&mut u.ui.sim.stage, u.bus.0.borrow().us / 1000);
        let news = Notice::Message { from: "Priya".into(), text: "At the hut".into(), chat: 0, stranger: false };
        s.shell.notify(&mut s.sys, news, now);
        // It goes by itself.
        u.wait(8000);
    };
    // Long enough to be read: what is covered for a moment only is pale too.
    let menu = |u: &mut Unit| {
        u.drag((20, 10), (20, 10), 60);
        u.wait(2000);
        u.key("backspace");
    };
    let quick = |u: &mut Unit| {
        u.drag((170, 8), (170, 8), 60);
        u.wait(2000);
        u.key("backspace");
    };
    let ways: [(&str, &dyn Fn(&mut Unit)); 3] = [("menu", &menu), ("quick panel", &quick), ("banner", &banner)];
    for (name, open) in ways {
        for seed in 1..=4 {
            let mut u = Unit::new(seed);
            u.go(150, 185, Id::Recorder);
            u.look();
            open(&mut u);
            u.rest();
            assert_eq!(u.at(), Id::Recorder);
            let pale = u.pale();
            assert!(pale.iter().all(|p| p.1 >= 22), "{name}: {} pale, from {:?}", pale.len(), pale[0]);
            assert!(pale.len() < 200, "{name}: {}", pale.len());
            assert_eq!(u.wrong(), []);
        }
    }
}

//! The panel as somebody sees it: the pictures of the interface go through the
//! real driver, called as `fw/src/panel.rs` calls it, into the model of the
//! controller and the glass that the simulator's tests use. So a page leaves
//! its ghosts here too, and black gets its depth only once nothing moves. Who
//! would rather not see that has [every picture clean](Glass::set_ghosts).

#[path = "../../hand-sim/tests/panel/mod.rs"]
#[allow(dead_code, reason = "the tests of the simulator use more of it")]
mod panel;

use embassy_futures::block_on;
use hand_ui::WORDS;
use panel::{Dc, H, Pause, Tone, W, Wire};
use std::collections::HashMap;
use uc8253::{Engine, FastDisplay, Frame, Kind, Preset, Uc8253, driver::Mode};

type Display = FastDisplay<'static, Wire, Dc, Wire, Pause>;

// As in `fw/src/panel.rs`.
const SLOT: u64 = 33_333;
const POWER_SLOTS: u16 = 300;
const MANY: u32 = 1000;
const PULSES: u8 = 4;
const READABLE: u32 = 200;
const DRAW_US: u64 = 40_000;
const WAIT_SLOTS: u8 = 30;

/// Paper and ink, as in the simulator's window.
const PAPER: [f32; 3] = [230., 228., 221.];
const INK: [f32; 3] = [34., 34., 34.];
/// The model's black that has all its depth.
const FULL: f32 = 0.82;
/// So many different pasts of pixels are kept apart before the list is tidied.
const PASTS: usize = 50_000;

/// What the panel asks of whoever draws.
pub trait Interface {
    /// Goes on until this time, in µs. True if a new picture is there.
    fn has_news(&mut self, us: u64) -> bool;
    /// The next picture, which stays until it is [taken](Self::take).
    fn picture(&self) -> Option<&[u32; WORDS]>;
    fn take(&mut self);
    /// The panel has room for another one from this time on.
    fn is_ready(&mut self, us: u64);
    /// When something happens there next.
    fn due(&self) -> u64;
    /// A finger or a key is at work, and how fast the finger moves.
    fn is_moving(&self, us: u64) -> bool;
    fn pace(&self) -> u32;
    /// Somebody has done something since the last call: a picture will follow.
    fn take_woken(&mut self) -> bool;
}

/// What each pixel has been through. Whole areas have the same past, so the
/// model reckons once for each past and not for each pixel.
struct Pasts {
    of: Vec<u16>,
    all: Vec<Tone>,
    colours: Vec<[u8; 4]>,
}

fn colour(t: &Tone) -> [u8; 4] {
    let depth = (t.dark / FULL).clamp(0., 1.);
    let [r, g, b] = [0, 1, 2].map(|i| (PAPER[i] + (INK[i] - PAPER[i]) * depth).round() as u8);
    [r, g, b, 255]
}

impl Pasts {
    fn settled(net: &[i16]) -> Self {
        let mut p = Self { of: vec![0; W * H], all: Vec::new(), colours: Vec::new() };
        let mut known = HashMap::new();
        for (to, n) in p.of.iter_mut().zip(net) {
            *to = *known.entry(*n).or_insert_with(|| {
                p.all.push(Tone::settled(*n));
                p.colours.push(colour(&p.all[p.all.len() - 1]));
                (p.all.len() - 1) as u16
            });
        }
        p
    }

    /// A refresh has changed the drive from `before` to `now`.
    fn follow(&mut self, kind: Kind, before: &[i16], now: &[i16]) {
        if self.all.len() > PASTS {
            self.tidy();
        }
        let mut next: HashMap<(u16, i16), u16> = HashMap::new();
        // Neighbours mostly go the same way.
        let mut last = ((0, 0), 0);
        for ((of, a), b) in self.of.iter_mut().zip(before).zip(now) {
            if a == b {
                continue;
            }
            let key = (*of, *b);
            if last.0 != key {
                let new = *next.entry(key).or_insert_with(|| {
                    let mut t = self.all[usize::from(key.0)];
                    t.follow(kind, PULSES, *b);
                    self.all.push(t);
                    self.colours.push(colour(&t));
                    (self.all.len() - 1) as u16
                });
                last = (key, new);
            }
            *of = last.1;
        }
    }

    /// Forgets the pasts that no pixel has any more.
    fn tidy(&mut self) {
        let mut places = vec![None; self.all.len()];
        let (all, colours) = (std::mem::take(&mut self.all), std::mem::take(&mut self.colours));
        for of in &mut self.of {
            *of = *places[usize::from(*of)].get_or_insert_with(|| {
                self.all.push(all[usize::from(*of)]);
                self.colours.push(colours[usize::from(*of)]);
                (self.all.len() - 1) as u16
            });
        }
    }
}

pub struct Glass {
    display: Display,
    bus: Wire,
    frame: Box<Frame>,
    pasts: Pasts,
    before: Vec<i16>,
    /// The bus is ahead of the page's clock by so much, in µs.
    ahead: u64,
    // As the variables in `panel::run`.
    next: u64,
    woken: Option<u8>,
    held: u8,
    owed: bool,
    asked: u64,
    changed: bool,
    ghosts: bool,
    /// Refreshes so far.
    pub refreshes: u32,
}

impl Glass {
    /// A panel that has just been cleaned and shows `first`, at this time.
    #[must_use]
    pub fn new(first: &[u32; WORDS], us: u64) -> Self {
        let bus = Wire::default();
        // For as long as the page is open, as in a `static`.
        let engine = Box::leak(Box::new(Engine::blank()));
        engine.set_up(Preset::FPS30.ladder);
        engine.undo_in_motion(Box::leak(Box::new([0; WORDS])));
        let driver = Uc8253::new(bus.clone(), Dc(bus.clone()), bus.clone(), Pause(bus.clone()));
        let mut display = FastDisplay::new(driver, engine, Preset::FPS30);
        display.idle_power_off = POWER_SLOTS;
        let mut g = Self {
            display,
            bus,
            frame: Box::new(Frame::black()),
            pasts: Pasts { of: Vec::new(), all: Vec::new(), colours: Vec::new() },
            before: Vec::new(),
            ahead: 0,
            next: 0,
            woken: None,
            held: 0,
            owed: false,
            asked: 0,
            changed: true,
            ghosts: true,
            refreshes: 0,
        };
        g.clean(first, us);
        g
    }

    /// The factory's refresh, as at each start. Nobody has to watch it flash
    /// for three seconds: the page shows its end.
    pub fn clean(&mut self, picture: &[u32; WORDS], us: u64) {
        self.display.engine_mut().stride = Some(PULSES);
        self.frame.clear(true);
        // The bus of the model has no errors.
        _ = block_on(self.display.cleanup(&mut *self.frame));
        self.frame.words_mut().copy_from_slice(picture);
        _ = block_on(self.display.settle(&mut *self.frame));
        self.before = self.bus.0.borrow().glass.net.clone();
        self.pasts = Pasts::settled(&self.before);
        let bus = self.bus.0.borrow().us;
        self.ahead = bus.saturating_sub(us);
        self.sleep_until_bus(us + self.ahead);
        (self.next, self.asked, self.changed) = (us, us, true);
    }

    fn now(&self) -> u64 {
        self.bus.0.borrow().us.saturating_sub(self.ahead)
    }

    fn sleep_until_bus(&self, us: u64) {
        let b = &mut *self.bus.0.borrow_mut();
        b.us = b.us.max(us);
    }

    fn sleep_until(&self, us: u64) {
        self.sleep_until_bus(us + self.ahead);
    }

    /// Something can be seen that was not there at the last call.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Every pixel is as it will stay.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.display.engine().finished()
    }

    /// Whether old pictures shine through for a while, as on paper. Without it
    /// each picture is there at once, in black and white alone.
    pub fn set_ghosts(&mut self, on: bool) {
        self.changed |= on != self.ghosts;
        self.ghosts = on;
    }

    /// What is to be seen, four bytes for each pixel.
    pub fn paint(&self, out: &mut [u8]) {
        if !self.ghosts {
            let [paper, ink] = [PAPER, INK].map(|c| [c[0] as u8, c[1] as u8, c[2] as u8, 255]);
            for (i, to) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let is_black = self.frame.get((i % W) as i32, (i / W) as i32);
                *to = if is_black { ink } else { paper };
            }
            return;
        }
        for (to, of) in out.as_chunks_mut::<4>().0.iter_mut().zip(&self.pasts.of) {
            *to = self.pasts.colours[usize::from(*of)];
        }
    }

    /// `panel::run` of the firmware, until this time. After a pause of the page
    /// nothing is made up for.
    pub fn run(&mut self, ui: &mut impl Interface, until: u64) {
        if self.now() + 500_000 < until {
            self.sleep_until(until - 50_000);
            (self.next, self.asked) = (self.now(), self.now());
        }
        while self.now() < until {
            _ = block_on(self.display.wait());
            let now = self.now();
            self.held = self.held.saturating_sub(1);
            // Only a large picture has to wait for its turn.
            let picture = if ui.has_news(now) { ui.picture() } else { None };
            let news = picture.and_then(|p| {
                let n = self.frame.words().iter().zip(p).map(|(a, b)| (a ^ b).count_ones()).sum::<u32>();
                (self.held == 0 || n < MANY).then(|| {
                    self.frame.words_mut().copy_from_slice(p);
                    n
                })
            });
            if let Some(changed) = news {
                ui.take();
                self.owed = true;
                let slow = ui.is_moving(now) && ui.pace() != 0 && ui.pace() <= READABLE;
                (self.display.engine_mut().stride, self.held) =
                    if changed < MANY { (None, 1) } else { (Some(PULSES), if slow { 2 } else { 1 }) };
            }
            if self.owed && self.display.engine().stride.is_none() {
                self.owed = false;
                ui.is_ready(now);
            }
            let rest = news.is_none() && ui.is_moving(now) && self.display.engine().settled();
            let slots = now.saturating_sub(self.asked) / SLOT;
            self.display.engine_mut().rested(slots.saturating_sub(1) as u32);
            self.asked = now;
            let shown = if rest { None } else { block_on(self.display.show(&mut *self.frame)).unwrap_or(None) };
            let now = self.now();
            if self.owed && self.held <= 1 {
                if shown.is_some_and(|u| u.kind == Kind::Stride) {
                    self.sleep_until(now + u64::from(self.display.stride_us()).saturating_sub(DRAW_US));
                }
                self.owed = false;
                ui.is_ready(self.now());
            }
            if let Some(update) = shown {
                self.woken = None;
                self.refreshes += 1;
                self.changed = true;
                let b = self.bus.0.borrow();
                self.pasts.follow(update.kind, &self.before, &b.glass.net);
                self.before.copy_from_slice(&b.glass.net);
                drop(b);
                self.next = (self.next + SLOT).max(now);
                self.sleep_until(self.next);
                continue;
            }
            if !rest {
                match &mut self.woken {
                    Some(0) => {
                        self.woken = None;
                        _ = block_on(self.display.driver().power_off());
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
                if ui.has_news(now) || now >= next || now >= until {
                    break;
                }
                if ui.take_woken() && off {
                    if block_on(self.display.driver().resume()).unwrap_or(false) {
                        self.woken = Some(WAIT_SLOTS);
                    }
                    break;
                }
                self.sleep_until(ui.due().max(now + 1).min(next).min(until));
            }
            self.next = self.now();
        }
    }
}

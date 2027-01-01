//! The device as the page drives it: it gives the time, keys and fingers, and
//! takes the picture, the sound, what the screen reader says, and what has to
//! be kept.

use crate::glass::{Glass, Interface};
use crate::owner;
use hand_apps::services::{Action, Battery, Device as _, Flag, Pref, Radio, Settings as _};
use hand_apps::{Id, Narrator, Notice, strings::EN, zones};
use hand_fs::{DirEntry, Sector, host::block_on};
use hand_sim::card::{Card, Watched, samples};
use hand_sim::flash::Flash;
use hand_sim::jukebox::Sound;
use hand_sim::machine::{Disk, Machine as _, Sim, Unit, start_unit_with};
use hand_sim::rune::{self, Engine, Frame};
use hand_sim::village;
use hand_system::Bare;
use hand_ui::{CONTENT, Key, Panel, Point, Switch, WORDS};
use std::collections::{BTreeSet, VecDeque};
use std::sync::atomic::AtomicU32;
use std::sync::mpsc::{Receiver, Sender};

/// The number of the card in the page's store. Nobody who was here before
/// loses what is theirs: no number ever gets another meaning.
pub const CARD: usize = 7;
/// Bytes of one piece in the page's store.
pub const PIECE: usize = 4096;
const SECTORS: usize = PIECE / 512;
/// How often the services are asked for news, in µs; as in `fw/src/ui.rs`.
const BEAT: u64 = 100_000;
/// A finger or key counts as at work so long after it was last heard of, in µs.
const MOVING: u64 = 100_000;

const HELLO: &str = "This card is in your browser. The files on it stay there until you delete them, or everything with \
                     the button of the page.\n\nDrop your own files on the page to put them here.\n";

/// Programs that work without the web, for a first visit.
const APPS: [(&str, &str, &[u8]); 4] = [
    (
        include_str!("../../../apps/habits/app.txt"),
        include_str!("../../../apps/habits/main.rn"),
        include_bytes!("../../../apps/habits/icon.bin"),
    ),
    (
        include_str!("../../../apps/mines/app.txt"),
        include_str!("../../../apps/mines/main.rn"),
        include_bytes!("../../../apps/mines/icon.bin"),
    ),
    (
        include_str!("../../../apps/tip/app.txt"),
        include_str!("../../../apps/tip/main.rn"),
        include_bytes!("../../../apps/tip/icon.bin"),
    ),
    (
        include_str!("../../../apps/track/app.txt"),
        include_str!("../../../apps/track/main.rn"),
        include_bytes!("../../../apps/track/icon.bin"),
    ),
];

/// What was kept of an earlier visit.
#[derive(Default)]
pub struct Saved {
    disk: Disk,
    card: Vec<(u32, Sector)>,
    any: bool,
}

impl Saved {
    /// One piece of 4 KB. False if it cannot be one of ours.
    pub fn put(&mut self, part: usize, piece: u32, bytes: &[u8]) -> bool {
        if bytes.len() != PIECE {
            return false;
        }
        self.any = true;
        if part == CARD {
            let Some(first) = piece.checked_mul(SECTORS as u32) else { return false };
            self.card.extend((first..).zip(bytes.as_chunks::<512>().0.iter().copied()));
            return true;
        }
        let at = (piece as usize).checked_mul(PIECE);
        let flash = partitions(&self.disk).into_iter().find(|p| p.0 == part);
        flash.zip(at).is_some_and(|((_, f), at)| f.restore(at, bytes))
    }
}

/// The partitions, each with its number in the page's store.
fn partitions(d: &Disk) -> [(usize, &Flash); 8] {
    let Disk { store, messages, lock, settings, hosts, games, keyboards, wall, .. } = d;
    [(0, store), (1, messages), (2, lock), (3, settings), (4, hosts), (5, games), (6, keyboards), (8, wall)]
}

/// What the page has to do, as [`Device::take_wish`] tells it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Wish {
    /// Keep everything, then start anew.
    Restart,
    /// Keep everything. The device is off until a key is pressed.
    Off,
    /// The one that runs Rune has to be ended, and another one started.
    Rune,
}

enum What {
    Key(Switch, bool),
    Press(Key),
    Fingers(Vec<Point>),
}

/// The interface, as `fw/src/ui.rs` runs it.
struct Ui {
    sim: Sim<Unit>,
    narrator: Narrator,
    /// What was said and not yet fetched.
    said: Option<String>,
    was_locked: bool,
    todo: VecDeque<(u64, What)>,
    last_input: u64,
    way: Option<(Point, u64)>,
    pace: u32,
    last_draw: u64,
    next: Option<Box<[u32; WORDS]>>,
    waits: bool,
    from: u64,
    beat: u64,
    woken: bool,
    is_off: bool,
}

impl Ui {
    fn follow(&mut self, finger: Option<Point>, us: u64) {
        let before = std::mem::replace(&mut self.way, finger.map(|p| (p, us)));
        self.pace = match (finger, before) {
            (Some(p), Some((q, then))) => {
                let ms = (us.saturating_sub(then) / 1000).clamp(1, 1000) as u32;
                (self.pace + p.x.abs_diff(q.x).max(p.y.abs_diff(q.y)) * 1000 / ms).div_ceil(2)
            }
            _ => 0,
        };
    }

    fn act(&mut self, what: What, us: u64) {
        let (ms, s) = (us / 1000, &mut self.sim.stage);
        match what {
            What::Key(k, down) => s.shell.switch(&mut s.sys, k, down, ms),
            What::Press(k) => s.shell.press(&mut s.sys, k.into(), ms),
            What::Fingers(all) => {
                s.shell.touch(&mut s.sys, &all, ms);
                self.follow(all.first().copied(), us);
            }
        }
    }

    fn draw(&mut self) -> Box<[u32; WORDS]> {
        let mut picture = Box::new([0; WORDS]);
        let s = &mut self.sim.stage;
        let mut panel = Panel(&mut picture);
        if self.is_off {
            s.shell.draw_off(&mut panel);
        } else {
            s.shell.draw(&mut s.sys, &mut self.narrator.listen(&mut panel, s.now), s.now);
        }
        picture
    }

    fn say(&mut self) {
        let s = &mut self.sim.stage;
        let locked = s.shell.is_locked(&s.sys);
        if locked && !self.was_locked {
            // What it heard before must not be said behind the lock.
            self.narrator.forget();
            self.said = None;
            s.shell.notify(&mut s.sys, Notice::Changed, s.now);
        }
        self.was_locked = locked;
        if let Some(words) = self.narrator.say(s.now, &EN) {
            self.said = Some(words.to_owned());
            self.narrator.wipe();
        }
    }

    fn beat(&mut self, us: u64) {
        self.beat = us + BEAT;
        self.sim.beat();
        // Neither a motor nor a loudspeaker for signals.
        while self.sim.stage.sys.order().is_some() {}
    }
}

impl Interface for Ui {
    fn has_news(&mut self, us: u64) -> bool {
        while self.next.is_none() && !self.waits {
            let at = self.due();
            if at > us {
                break;
            }
            self.from = at;
            self.sim.stage.now = self.sim.stage.now.max(at / 1000);
            while let Some((_, what)) = self.todo.pop_front_if(|e| e.0 <= at) {
                (self.last_input, self.woken) = (at, true);
                self.act(what, at);
            }
            let s = &mut self.sim.stage;
            if s.shell.due().is_some_and(|d| d <= s.now) {
                s.shell.tick(&mut s.sys, s.now);
            }
            if self.narrator.due().is_some_and(|d| d <= self.sim.stage.now) {
                self.say();
            }
            if at >= self.beat {
                self.beat(at);
            }
            let s = &mut self.sim.stage;
            if s.shell.take_dirty() {
                s.now = s.now.max(s.shell.next_picture(s.sys.flag(Flag::Saver), self.last_draw));
                self.last_draw = s.now;
                self.next = Some(self.draw());
                self.waits = true;
            }
        }
        self.next.is_some() && self.last_draw * 1000 <= us
    }

    fn picture(&self) -> Option<&[u32; WORDS]> {
        self.next.as_deref()
    }

    fn take(&mut self) {
        self.next = None;
    }

    fn is_ready(&mut self, us: u64) {
        if self.next.is_none() {
            self.waits = false;
            self.from = self.from.max(us);
        }
    }

    fn due(&self) -> u64 {
        if self.next.is_some() {
            return self.last_draw * 1000;
        }
        if self.waits {
            return u64::MAX;
        }
        let ms = |t: Option<u64>| t.map_or(u64::MAX, |ms| ms.saturating_mul(1000));
        let event = self.todo.front().map_or(u64::MAX, |e| e.0);
        let own = ms(self.sim.stage.shell.due()).min(ms(self.narrator.due()));
        own.min(event).min(self.beat).max(self.from)
    }

    fn is_moving(&self, us: u64) -> bool {
        self.last_input != 0 && us.saturating_sub(self.last_input) < MOVING
    }

    fn pace(&self) -> u32 {
        self.pace
    }

    fn take_woken(&mut self) -> bool {
        std::mem::take(&mut self.woken)
    }
}

/// The two ends of the line to whoever runs Rune.
struct Line {
    to: Receiver<Frame>,
    from: Sender<Frame>,
}

/// The wheel of a mouse, or two fingers on a pad beside the keyboard: a finger
/// that nobody sees moves what lies under the pointer. The device has no wheel.
#[derive(Default)]
struct Wheel {
    /// Where that finger came down, and the way it has gone since.
    from: Option<Point>,
    way: f64,
    /// For what moves by pages.
    turns: f64,
    sideways: f64,
    last: u64,
}

/// Pixels of a wheel for one page.
const TURN: f64 = 60.;
/// A wheel that has stood still for so long is done, in ms. By then a finger
/// that lifts is no swipe any more.
const STILL: u64 = 160;

pub struct Device {
    ui: Ui,
    glass: Glass,
    disk: Disk,
    card: Watched,
    rune: Option<Line>,
    /// The memory that HandOS shares with Rune, once there is one.
    ring: Option<&'static [AtomicU32]>,
    wish: Option<Wish>,
    wheel: Wheel,
    /// A real finger, or the button of a mouse.
    is_touched: bool,
    /// Nothing was kept from an earlier visit.
    is_new: bool,
}

/// What there is of the hardware: sound, a lamp, and a receiver whose
/// satellites are made up. No radio, no modem, no microphone.
fn equip(b: &mut Bare) {
    (b.lights, b.can_light, b.can_locate, b.audio, b.music) = (true, true, true, true, true);
    b.radios[Radio::Gps as usize] = Some(false);
    b.model = "a web page";
    b.lacks = &[Id::Recorder];
    b.battery = Battery { percent: 100, millivolts: 4170, ..Battery::default() };
    b.battery = Battery { percent: 100, millivolts: 4170, ..Battery::default() };
    b.plugged = true;
}

impl Device {
    /// Switches it on. `ms` is the page's clock, `unix` the time and `zone` its
    /// name for the place, as in "Europe/Oslo". On a first visit the device
    /// belongs to somebody made up.
    ///
    /// # Errors
    /// A sentence about what is wrong with what was kept.
    pub fn start(saved: Saved, ms: u64, unix: i64, zone: &str) -> Result<Self, String> {
        let map = village::build_as("Ferrow and the lake\nA made-up place");
        let Saved { mut disk, card, any } = saved;
        // Nobody takes this card home, and it takes memory.
        disk.slot = Flash::new(0);
        let card = Watched::new(card);
        if !any {
            partitions(&disk).iter().for_each(|p| p.1.watch());
        }
        let (sys, helpers) = start_unit_with(disk.clone(), vec![map], Card::Watched(card.clone()), equip)?;
        if any {
            partitions(&disk).iter().for_each(|p| p.1.watch());
        }
        let mut sim = Sim::at((sys, helpers), unix);
        sim.helpers.jukebox.sound = Some(Sound::default());
        sim.helpers.is_alone = true;
        sim.stage.now = sim.stage.now.max(ms);
        sim.set_clock(unix - (sim.stage.now / 1000).cast_signed());
        if zones::is_open(sim.stage.sys.pref(Pref::Zone))
            && let Some(zone) = zones::by_name(zone)
        {
            sim.stage.sys.set_pref(Pref::Zone, zone);
        }
        if !any {
            _ = sim.helpers.lay("/Read me.txt", HELLO.as_bytes());
            samples().iter().for_each(|(path, bytes)| _ = sim.helpers.lay(path, bytes));
            sim.stage.sys.files_changed();
            sim.beat();
            owner::move_in(&mut sim.stage.sys);
        }
        sim.started();
        let now = sim.stage.now;
        let mut ui = Ui {
            sim,
            narrator: Narrator::new(),
            said: None,
            was_locked: false,
            todo: VecDeque::new(),
            last_input: 0,
            way: None,
            pace: 0,
            last_draw: now,
            next: None,
            waits: false,
            from: now * 1000,
            beat: now * 1000,
            woken: false,
            is_off: false,
        };
        let first = ui.draw();
        let glass = Glass::new(&first, now * 1000);
        let mut d = Self {
            ui,
            glass,
            disk,
            card,
            rune: None,
            ring: None,
            wish: None,
            wheel: Wheel::default(),
            is_touched: false,
            is_new: !any,
        };
        if !any {
            d.hurry();
        }
        Ok(d)
    }

    /// Goes on until `ms`. True if the picture is another one.
    pub fn run(&mut self, ms: u64) -> bool {
        if !self.ui.todo.is_empty() {
            self.wheel.last = ms;
        } else if ms.saturating_sub(self.wheel.last) > STILL {
            self.lift_wheel(ms);
        }
        let had = self.ui.sim.engine.is_some();
        self.glass.run(&mut self.ui, ms * 1000);
        if had && self.ui.sim.engine.is_none() {
            // It has not answered, and the services have let go of it.
            self.wish = Some(Wish::Rune);
        }
        let rest = self.ui.sim.stage.sys.outside();
        match rest.action.take() {
            Some(Action::Clean) => {
                let picture = self.ui.draw();
                self.glass.clean(&picture, ms * 1000);
            }
            Some(Action::Restart | Action::Install) => self.wish = Some(Wish::Restart),
            Some(Action::SwitchOff) => {
                _ = self.ui.sim.switch_off();
                self.ui.is_off = true;
                let picture = self.ui.draw();
                self.glass.clean(&picture, ms * 1000);
                self.wish = Some(Wish::Off);
            }
            _ => {}
        }
        self.glass.take_changed()
    }

    /// See [`Glass::set_ghosts`].
    pub fn set_ghosts(&mut self, on: bool) {
        self.glass.set_ghosts(on);
    }

    /// See [`Glass::paint`].
    pub fn paint(&self, out: &mut [u8]) {
        self.glass.paint(out);
    }

    #[must_use]
    pub fn take_wish(&mut self) -> Option<Wish> {
        self.wish.take()
    }

    pub fn key(&mut self, ms: u64, k: Switch, down: bool) {
        self.ui.todo.push_back((ms * 1000, What::Key(k, down)));
    }

    /// Keys that the device reaches in two steps, for a keyboard that has them.
    pub fn press(&mut self, ms: u64, k: Key) {
        self.ui.todo.push_back((ms * 1000, What::Press(k)));
    }

    pub fn fingers(&mut self, ms: u64, all: Vec<Point>) {
        self.lift_wheel(ms);
        self.is_touched = !all.is_empty();
        self.ui.todo.push_back((ms * 1000, What::Fingers(all)));
    }

    /// The wheel was turned with the pointer at this place: so many pixels to
    /// the right and down in what is shown.
    pub fn wheel(&mut self, ms: u64, at: Point, right: f64, down: f64) {
        let shell = &self.ui.sim.stage.shell;
        let (screen, sheet) = (shell.screen(), shell.sheet().is_some());
        // There a finger moves cards and shots.
        if self.is_touched || screen == Id::Game && !sheet {
            return;
        }
        if ms.saturating_sub(self.wheel.last) > STILL {
            (self.wheel.turns, self.wheel.sideways) = (0., 0.);
        }
        self.wheel.last = ms;
        if right.abs() > down.abs() {
            self.wheel.sideways += right;
            if self.wheel.sideways.abs() >= TURN {
                let by = if self.wheel.sideways > 0. { -1 } else { 1 };
                self.wheel.sideways = 0.;
                self.flick(ms, at, by, 0);
            }
            return;
        }
        // What only turns whole pages does not follow a finger.
        if matches!(screen, Id::Page | Id::Licence | Id::Calendar) && !sheet {
            self.wheel.turns += down;
            if self.wheel.turns.abs() >= TURN {
                let on = self.wheel.turns > 0.;
                self.wheel.turns = 0.;
                match screen {
                    Id::Calendar => self.flick(ms, at, 0, if on { -1 } else { 1 }),
                    _ => self.press(ms, if on { Key::PageDown } else { Key::PageUp }),
                }
            }
            return;
        }
        let Some(from) = self.wheel.from else {
            // At the edge there is nothing that would take a finger for itself,
            // such as a slider. A sheet is narrower.
            let x = if sheet { at.x } else { 237 };
            let from = Point::new(x, at.y.clamp(CONTENT.y + 2, CONTENT.bottom() - 2));
            (self.wheel.from, self.wheel.way) = (Some(from), down);
            self.ui.todo.push_back((ms * 1000, What::Fingers(vec![from])));
            return self.move_wheel(ms, from);
        };
        self.wheel.way += down;
        self.move_wheel(ms, from);
    }

    fn move_wheel(&mut self, ms: u64, from: Point) {
        let to = Point::new(from.x, from.y - self.wheel.way as i32);
        self.ui.todo.push_back((ms * 1000, What::Fingers(vec![to])));
    }

    fn lift_wheel(&mut self, ms: u64) {
        if self.wheel.from.take().is_some() {
            self.ui.todo.push_back((ms * 1000, What::Fingers(Vec::new())));
        }
    }

    /// A quick finger over the middle, to the right and down.
    fn flick(&mut self, ms: u64, at: Point, x: i32, y: i32) {
        self.lift_wheel(ms);
        let from = Point::new(at.x.clamp(10, 229), at.y.clamp(CONTENT.y + 2, CONTENT.bottom() - 2));
        for i in 0..4 {
            let p = Point::new(from.x + 20 * i * x, from.y + 20 * i * y);
            self.ui.todo.push_back((ms * 1000, What::Fingers(vec![p])));
        }
        self.ui.todo.push_back((ms * 1000, What::Fingers(Vec::new())));
    }

    /// What the screen reader says, once it says something new.
    pub fn take_said(&mut self) -> Option<String> {
        self.ui.said.take()
    }

    /// The sound since the last call.
    pub fn take_sound(&mut self) -> Option<Sound> {
        let s = self.ui.sim.helpers.jukebox.sound.as_mut()?;
        let rate = s.rate;
        Some(std::mem::replace(s, Sound { rate, samples: Vec::new() })).filter(|s| !s.samples.is_empty())
    }

    /// The page was away for so many seconds more than its own clock has
    /// counted.
    pub fn slept(&mut self, seconds: i64) {
        self.ui.sim.skip(seconds);
    }

    /// The page may be gone in a moment: what waits for a quiet second is
    /// written now, for [`Device::take_changes`].
    pub fn hurry(&mut self) {
        let sys = &mut self.ui.sim.stage.sys;
        sys.keep();
        // A full or broken flash is told by the services themselves.
        _ = sys.organiser.save();
    }

    /// Pieces that have changed since the last call: the partition or the
    /// card, the number of the piece, and what is in it. All of them belong
    /// together, as the power could go between two.
    pub fn take_changes(&mut self) -> Vec<(usize, u32, Vec<u8>)> {
        let mut all = Vec::new();
        for (i, p) in partitions(&self.disk) {
            all.extend(p.take_changed().into_iter().map(|(at, b)| (i, (at / PIECE) as u32, b)));
        }
        let pieces: BTreeSet<u32> = self.card.take_written().iter().map(|lba| lba / SECTORS as u32).collect();
        for piece in pieces {
            let first = piece * SECTORS as u32;
            all.push((CARD, piece, (first..first + SECTORS as u32).flat_map(|lba| self.card.sector(lba)).collect()));
        }
        all
    }

    /// Programs run in a Rune that the page runs. What it has to be told comes
    /// from [`Device::rune_frame`], its answers go to [`Device::rune_says`].
    /// Called again after [`Wish::Rune`].
    ///
    /// # Errors
    /// Without memory.
    pub fn use_rune(&mut self) -> Result<(), String> {
        let sim = &mut self.ui.sim;
        let ring = match self.ring {
            Some(r) => r,
            None => *self.ring.insert(sim.stage.sys.join_rune(&mut sim.helpers)?),
        };
        let (engine, to, from) = Engine::elsewhere(ring);
        sim.engine = Some(engine);
        self.rune = Some(Line { to, from });
        if std::mem::take(&mut self.is_new) {
            for (app, source, icon) in APPS {
                rune::install_parts(&mut sim.stage.sys, app.as_bytes(), Some(icon), source.as_bytes())?;
            }
            sim.stage.shell.notify(&mut sim.stage.sys, Notice::Changed, sim.stage.now);
        }
        Ok(())
    }

    /// This browser cannot run it: no app shows that there could be one.
    ///
    /// # Errors
    /// Without memory.
    pub fn lack_rune(&mut self) -> Result<(), String> {
        let sim = &mut self.ui.sim;
        sim.stage.sys.join_rune(&mut sim.helpers)?;
        sim.stage.sys.outside().lacks = &[Id::Recorder, Id::Projects];
        self.ui.beat = 0;
        Ok(())
    }

    /// The next message for Rune.
    pub fn rune_frame(&mut self) -> Option<Frame> {
        self.rune.as_ref()?.to.try_recv().ok()
    }

    /// Rune has said something.
    pub fn rune_says(&mut self, frame: Frame) {
        if let Some(l) = &self.rune {
            // If nobody listens any more, a new one is on its way.
            _ = l.from.send(frame);
        }
        self.ui.beat = 0;
    }

    /// The one that ran Rune is at its end. HandOS notices and asks for another.
    pub fn rune_ended(&mut self) {
        self.rune = None;
        self.ui.beat = 0;
    }

    /// Puts a file on the card, in place of an older one.
    pub fn put_file(&mut self, path: &str, bytes: &[u8]) -> bool {
        let sim = &mut self.ui.sim;
        let done = sim.helpers.lay(path, bytes);
        sim.stage.sys.files_changed();
        if path.to_ascii_lowercase().ends_with(".hmap") {
            sim.helpers.new_maps(&mut sim.stage.sys);
        }
        self.ui.beat = 0;
        done
    }

    #[must_use]
    pub fn file(&mut self, path: &str) -> Option<Vec<u8>> {
        self.ui.sim.helpers.contents(path)
    }

    /// All files on the card and how long they are. Those that begin with a
    /// dot are HandOS' own.
    #[must_use]
    pub fn files(&mut self) -> Vec<(String, u64)> {
        let Some(card) = self.ui.sim.helpers.card() else { return Vec::new() };
        let (mut all, mut folders) = (Vec::new(), vec![String::new()]);
        while let Some(folder) = folders.pop() {
            let Ok(mut at) = block_on(card.open_dir(if folder.is_empty() { "/" } else { &folder })) else { continue };
            let mut e = DirEntry::new();
            while block_on(card.read_dir(&mut at, &mut e)).unwrap_or(false) {
                let path = format!("{folder}/{}", e.name());
                match () {
                    () if e.name().starts_with('.') => {}
                    () if e.is_dir() => folders.push(path),
                    () => all.push((path, e.size())),
                }
            }
        }
        all.sort();
        all
    }

    /// The name of the page that is open, for the tests.
    #[must_use]
    pub fn screen(&self) -> String {
        format!("{:?}", self.ui.sim.stage.shell.screen())
    }

    /// The factory's refresh, which ends all ghosts, for the tests.
    pub fn clean(&mut self) {
        let picture = self.ui.draw();
        self.glass.clean(&picture, self.ui.sim.stage.now * 1000);
    }

    /// The last picture as the interface has drawn it, for the tests.
    pub fn drawn(&mut self) -> Box<[u32; WORDS]> {
        self.ui.draw()
    }

    /// Nothing moves on the glass any more, and black has its depth.
    #[must_use]
    pub fn is_calm(&self) -> bool {
        self.ui.next.is_none() && self.glass.is_finished()
    }

    /// Every key and finger was dealt with. While the panel is busy they wait.
    #[must_use]
    pub fn has_heard_all(&self) -> bool {
        self.ui.todo.is_empty()
    }

    pub fn sim(&mut self) -> &mut Sim<Unit> {
        &mut self.ui.sim
    }
}

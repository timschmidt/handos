//! The whole system as the firmware puts it together: over flash, with
//! [`Bare`] for the rest and nothing invented anywhere.
#![allow(dead_code, reason = "each test uses a part of it")]

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embedded_storage_async::nor_flash::{ErrorType, NorFlash, ReadNorFlash};
use hand_apps::Notice;
use hand_apps::scenes::Stage;
use hand_apps::services::{DateTime, Moment, Pref, Settings as _};
use hand_apps::strings::EN;
use hand_apps::zones;
use hand_pim::zone::Zone;
use hand_sim::flash::{Failed, Flash};
use hand_system::bare::Rest;
use hand_system::listing::{SLOTS, Slot};
use hand_system::organiser::{Full, Organiser};
use hand_system::{Bare, Joined, Work};
use hand_system::{dictaphone, folder, gallery, games, keeper, kept, map, reader, remote, rune, talk};
use hand_vault::kdf::Cost;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::AtomicU32;

/// What was done to the flash.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Traffic {
    pub reads: u32,
    pub bytes_read: u32,
    pub writes: u32,
    pub bytes_written: u32,
    pub erases: u32,
}

/// How often the flash can still be changed before the power goes, for all partitions together.
type Fuse = Rc<Cell<Option<u32>>>;

/// A partition that counts.
#[derive(Clone)]
pub struct Metered(Flash, Rc<Cell<Traffic>>, Fuse);

impl Metered {
    fn burn(&self) {
        match self.2.get() {
            Some(0) => self.0.cut_after(Some(0)),
            left => self.2.set(left.map(|n| n - 1)),
        }
    }
}

impl ErrorType for Metered {
    type Error = Failed;
}

impl ReadNorFlash for Metered {
    const READ_SIZE: usize = 1;
    async fn read(&mut self, at: u32, bytes: &mut [u8]) -> Result<(), Failed> {
        let t = self.1.get();
        self.1.set(Traffic { reads: t.reads + 1, bytes_read: t.bytes_read + bytes.len() as u32, ..t });
        self.0.read(at, bytes).await
    }
    fn capacity(&self) -> usize {
        self.0.capacity()
    }
}

impl NorFlash for Metered {
    const WRITE_SIZE: usize = Flash::WRITE_SIZE;
    const ERASE_SIZE: usize = Flash::ERASE_SIZE;
    async fn erase(&mut self, from: u32, to: u32) -> Result<(), Failed> {
        self.burn();
        let t = self.1.get();
        self.1.set(Traffic { erases: t.erases + (to - from) / Self::ERASE_SIZE as u32, ..t });
        self.0.erase(from, to).await
    }
    async fn write(&mut self, at: u32, bytes: &[u8]) -> Result<(), Failed> {
        self.burn();
        let t = self.1.get();
        self.1.set(Traffic { writes: t.writes + 1, bytes_written: t.bytes_written + bytes.len() as u32, ..t });
        self.0.write(at, bytes).await
    }
}

pub type System = Joined<'static, Metered, Bare>;

/// The flash of a device, in the sizes of the firmware's table. A clone is
/// the same one.
#[derive(Clone)]
pub struct Parts {
    records: Metered,
    lock: Metered,
    messages: Metered,
    settings: Metered,
    hosts: Metered,
    networks: Metered,
    keyboards: Metered,
    games: Metered,
    past: Metered,
    pub traffic: Rc<Cell<Traffic>>,
    fuse: Fuse,
}

impl Parts {
    pub fn new() -> Self {
        let (traffic, fuse) = (Rc::new(Cell::new(Traffic::default())), Fuse::default());
        let make = |size| Metered(Flash::new(size), traffic.clone(), fuse.clone());
        Self {
            records: make(0x3c_0000),
            lock: make(keeper::LOCK),
            messages: make(0x10_0000),
            settings: make(kept::SIZE),
            hosts: make(kept::SIZE),
            networks: make(kept::SIZE),
            keyboards: make(kept::SIZE),
            games: make(games::SIZE),
            past: make(kept::SIZE),
            traffic: traffic.clone(),
            fuse: fuse.clone(),
        }
    }

    /// The power goes after so many changes, wherever they are; `None` brings
    /// it back. True if it had gone.
    pub fn cut_after(&self, changes: Option<u32>) -> bool {
        let all = [
            &self.records,
            &self.lock,
            &self.messages,
            &self.settings,
            &self.hosts,
            &self.networks,
            &self.keyboards,
            &self.games,
            &self.past,
        ];
        all.iter().for_each(|p| p.0.cut_after(None));
        self.fuse.replace(changes) == Some(0)
    }

    /// These partitions take no change any more, or do again.
    pub fn fail(&self, settings: bool, records: bool) {
        self.settings.0.cut_after(settings.then_some(0));
        self.records.0.cut_after(records.then_some(0));
    }

    /// Where the networks of Wi-Fi are kept.
    pub fn networks(&self) -> Metered {
        self.networks.clone()
    }

    /// Where the battery's last week is kept.
    pub fn past(&self) -> Metered {
        self.past.clone()
    }

    /// Where the Bluetooth keyboards are kept that were paired.
    pub fn keyboards(&self) -> Metered {
        self.keyboards.clone()
    }

    /// A device whose lock and messages an earlier version has written: for each
    /// sector that is not blank its partition, number, length and bytes.
    pub fn written(mut dump: &[u8]) -> Self {
        let parts = Self::new();
        while let Some((&[partition, s0, s1, l0, l1], rest)) = dump.split_first_chunk() {
            let (bytes, rest) = rest.split_at(u16::from_le_bytes([l0, l1]).into());
            let mut p = [&parts.lock, &parts.messages][usize::from(partition)].0.clone();
            let mut b = bytes.to_vec();
            b.resize(bytes.len().next_multiple_of(Flash::WRITE_SIZE), 0xff);
            hand_system::finish(p.write(u32::from(u16::from_le_bytes([s0, s1])) * 4096, &b)).unwrap();
            dump = rest;
        }
        parts
    }

    /// The settings alone, to put something in there.
    pub fn settings(&self) -> Metered {
        self.settings.clone()
    }
}

pub fn random(out: &mut [u8]) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SEED: AtomicU32 = AtomicU32::new(1);
    for b in out {
        *b = (SEED.fetch_add(1, Ordering::Relaxed).wrapping_mul(2_654_435_761) >> 24) as u8;
    }
}

/// Memory that no stack has to hold, given up for the length of the test.
fn keep<T: Send + 'static>(make: impl FnOnce() -> T + Send + 'static) -> &'static mut T {
    let make = std::thread::Builder::new().stack_size(32 << 20).spawn(move || Box::new(make()));
    Box::leak(make.unwrap().join().unwrap())
}

type Player = hand_music::Deck<'static, CriticalSectionRawMutex>;

/// A player that no decoder and no converter works for.
pub fn player() -> &'static Player {
    let stream = vec![0; hand_music::STREAM].leak();
    let frames = (0..hand_music::FRAMES).map(|_| AtomicU32::new(0)).collect::<Vec<_>>().leak();
    Box::leak(Box::new(Player::new(hand_music::Memory { stream, frames })))
}

/// Of comparing a code, so that a test can do it often.
const COST: Cost = Cost { kib: 64, passes: 1 };

/// No device has this one, so that it cannot be taken for a sample.
pub const VERSION: &str = "9.8.7";

/// The services over these parts, with `rest` for what they lack.
pub fn build<R: Rest>(p: &Parts, rest: R) -> Joined<'static, Metered, R> {
    assemble(p, rest, None)
}

pub type Session = hand_system::sync::Session<'static, Metered>;

/// The same with the sync, whose session goes to `session`.
fn assemble<R: Rest>(p: &Parts, rest: R, session: Option<&mut Option<Session>>) -> Joined<'static, Metered, R> {
    let mut records = p.records.clone();
    if hand_system::blank(&mut records, &mut [0; 64]).unwrap() {
        let mut work = hand_pim::store::Work::NEW;
        Organiser::format(&mut records, &mut work).unwrap();
    }
    let (mut organiser, _) = Organiser::mount(records, keep(Full::new), random, &EN).unwrap();
    if let Some(to) = session {
        let (shared, session) = organiser.share(Box::leak(Box::new(None)));
        (organiser, *to) = (shared, Some(session));
    }
    let safe = keep(keeper::Safe::new);
    let keeper = keeper::Keeper::mount(p.lock.clone(), safe, random, COST, &mut organiser);
    let mail = talk::Mail::mount(p.messages.clone(), keep(talk::Bag::new), random);
    let kept = kept_of(p);
    let timing = hand_meshcore::Timing { empty_us: 60_000, full_us: 1_000_000 };
    let mut talk = talk::Talk::new(keep(talk::Letters::new), "", timing, 7, random);
    talk.set_silent(true);
    let memory = keep(rune::Memory::new);
    let mut all = Joined::new(
        organiser,
        map::Map::new(keep(map::Shelf::new)),
        remote::Remote::new(keep(remote::Paper::new)),
        talk,
        mail.unwrap_or_else(|e| panic!("{e:?}")),
        keeper.unwrap_or_else(|e| panic!("{e:?}")),
        kept,
        games::Saves::mount(p.games.clone(), keep(hand_games::Shelf::new)).unwrap_or_else(|_| panic!("games")),
        folder::Folder::new(keep(folder::Rows::new), &[("Organiser", 0x3c_0000)]),
        reader::Reader::new(keep(reader::Desk::new)),
        gallery::Gallery::new(keep(gallery::Roll::new)),
        dictaphone::Dictaphone::new(keep(dictaphone::Takes::new), EN.recording),
        player().music(),
        keep(|| rune::Desk::new(memory, hand_apps::workshop::shipped())).as_mut().unwrap(),
        rest,
        &EN,
    );
    all.next_list.set_slots(keep(|| [Slot::NEW; SLOTS]));
    // Invented data has a past of its own.
    if all.rest.hour(0).is_none() {
        all.open_drain(p.past.clone()).unwrap_or_else(|_| panic!("the battery's past"));
    }
    all.load();
    all
}

fn kept_of(p: &Parts) -> hand_system::joined::Kept<Metered> {
    hand_system::joined::Kept::mount(p.settings.clone(), p.hosts.clone()).unwrap_or_else(|_| panic!("settings"))
}

/// The system, a shell in front of it, and a clock that somebody may set.
pub struct Unit {
    pub stage: Stage<System>,
    pub traffic: Rc<Cell<Traffic>>,
    /// Seconds since 1970 when the device started, if anybody knows.
    clock: Option<i64>,
    /// The traffic of each step of the system's own work, with its time.
    pub steps: Vec<(u64, Traffic)>,
}

impl Unit {
    /// With an owner who does not want to be asked for the time zone: UTC.
    pub fn start(p: &Parts, clock: Option<i64>) -> Self {
        let mut sys = build(p, Bare::new(&EN, VERSION));
        if zones::is_open(sys.pref(Pref::Zone)) {
            sys.rest.set_pref(Pref::Zone, zones::NONE);
        }
        Self::with(sys, p, clock)
    }

    /// One that computers can sync with.
    pub fn with_sync(p: &Parts, clock: Option<i64>) -> (Self, Session) {
        let mut session = None;
        let mut sys = assemble(p, Bare::new(&EN, VERSION), Some(&mut session));
        sys.rest.set_pref(Pref::Zone, zones::NONE);
        (Self::with(sys, p, clock), session.unwrap())
    }

    /// As it leaves the factory.
    pub fn new_one(p: &Parts, clock: Option<i64>) -> Self {
        Self::with(build(p, Bare::new(&EN, VERSION)), p, clock)
    }

    fn with(mut sys: System, p: &Parts, clock: Option<i64>) -> Self {
        set_time(&mut sys, clock, 0);
        sys.rest.started = 100;
        let mut d = Self { stage: Stage::with(sys), traffic: p.traffic.clone(), clock, steps: Vec::new() };
        d.stage.home();
        d.wait(1);
        d
    }

    /// The receiver has found out the time.
    pub fn learn_time(&mut self, utc: i64) {
        self.clock = Some(utc - (self.stage.now / 1000) as i64);
        self.wait(1);
        self.stage.shell.notify(&mut self.stage.sys, Notice::Minute, self.stage.now);
        self.wait(1);
    }

    /// Lets time pass as the firmware does it: all work that waits, one step
    /// after the other.
    pub fn wait(&mut self, ms: u64) {
        let end = self.stage.now + ms;
        loop {
            let s = &mut self.stage;
            // Somebody may have set the clock by hand.
            if self.clock.is_none() && s.sys.rest.knows_time {
                let m = s.sys.rest.now.moment();
                self.clock = Some(i64::from(m.day) * 86_400 + i64::from(m.minute) * 60 - (s.now / 1000) as i64);
            }
            set_time(&mut s.sys, self.clock, s.now);
            if s.sys.rings() {
                s.shell.notify(&mut s.sys, Notice::Alarm, s.now);
            }
            for _ in 0..50 {
                let before = self.traffic.get();
                let done = s.sys.work();
                let after = self.traffic.get();
                self.steps.push((
                    s.now,
                    Traffic {
                        reads: after.reads - before.reads,
                        bytes_read: after.bytes_read - before.bytes_read,
                        writes: after.writes - before.writes,
                        bytes_written: after.bytes_written - before.bytes_written,
                        erases: after.erases - before.erases,
                    },
                ));
                if done == Work::Idle {
                    break;
                }
            }
            s.shell.tick(&mut s.sys, s.now);
            if s.now >= end {
                break;
            }
            s.now = (s.now + 100).min(end);
        }
        self.stage.frame();
    }
}

/// As `live::apply` in the firmware.
fn set_time(sys: &mut System, clock: Option<i64>, ms: u64) {
    let utc = clock.map_or(0, |c| c + (ms / 1000) as i64);
    sys.rest.knows_time = clock.is_some();
    let minutes = utc.div_euclid(60);
    sys.rest.now =
        DateTime::at(Moment { day: minutes.div_euclid(1440) as i32, minute: minutes.rem_euclid(1440) as u16 });
    sys.set_time(utc, Zone::Floating, ms);
}

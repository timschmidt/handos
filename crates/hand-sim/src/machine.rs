//! What stands behind the shell in the simulator, and the time it lives in.
//!
//! Two things can: [`Fake`], which holds the design packet's invented data in
//! memory, and [`Real`], the services of `hand-system` over a file that
//! behaves like the device's flash.

use crate::flash::Flash;
use crate::neighbours::{Neighbours, TIMING};
use crate::pty::Shell;
use crate::village::HERE;
use hand_apps::fake::Fake;
use hand_apps::scenes::Stage;
use hand_apps::services::{
    Console as _, DateTime, Fix, Host, HostState, LatLon, Link, Maps as _, Moment, Settings as _, System,
};
use hand_apps::{Id, Notice};
use hand_meshcore::Identity;
use hand_pim::store::{Error, Work as StoreWork};
use hand_pim::zone::{Zone, ZoneRule};
use hand_system::joined::NotesKey;
use hand_system::map::{Map, Painter, ReadFailed, Shelf, Source};
use hand_system::organiser::{Full, Organiser};
use hand_system::remote::{Paper, Remote, Wish};
use hand_system::talk::{Letters, Talk};
use hand_system::{Joined, Work, finish};
use hand_ui::Str;
use std::ffi::OsString;
use std::io::Read;

/// The services of `hand-system`, and invented data for what they do not
/// cover yet.
pub type Real = Joined<'static, Flash, Fake>;

/// The size of the organiser's partition on the device.
pub const STORE: usize = 5 << 20;

/// Where the simulated satellites see us at a time, going north-east along
/// Station Road and back at 4.1 km/h.
#[must_use]
pub fn walk(utc: i64) -> Fix {
    // 1200 m there and back; a metre is so much of a degree here.
    let way = utc as f64 * 4.1 / 3.6 % 2400.;
    let (at, back) = if way < 1200. { (way, false) } else { (2400. - way, true) };
    let lon = HERE.lon + (at * 142.5) as i32;
    let lat = HERE.lat + (at * 4.4) as i32;
    let course = Some(if back { 267 } else { 87 });
    // Up the hill and down again.
    let height = Some(212 + (at / 20.) as i32);
    Fix { at: LatLon { lat, lon }, accuracy: 4, height, speed: 41, course, satellites: 6, took: 38 }
}

/// Map files for the painter.
pub struct Maps(Vec<Vec<u8>>);

impl Source for Maps {
    fn size(&self, map: usize) -> Option<u64> {
        self.0.get(map).map(|m| m.len() as u64)
    }
    async fn read(&mut self, map: usize, at: u32, buf: &mut [u8]) -> Result<usize, ReadFailed> {
        let m = self.0.get(map).ok_or(ReadFailed)?;
        let rest = m.get(at as usize..).unwrap_or(&[]);
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        Ok(n)
    }
}

/// What works beside the screens of [`Real`].
pub struct Helpers {
    painter: Box<Painter>,
    maps: Maps,
    /// The track as it goes to the card.
    pub gpx: String,
    second: i64,
    air: Neighbours,
    /// When we last told the others that we are here.
    introduced: Option<i64>,
    /// The program for the host "This PC", if that is wanted.
    program: Option<OsString>,
    shell: Option<Shell>,
}

impl Helpers {
    /// Lets the terminal use `program`, with all that it may do on this PC.
    pub fn allow_shell(&mut self, sys: &mut Real, program: OsString) {
        let detail = program.to_string_lossy().as_ref().into();
        sys.console.set_hosts([Host { name: "This PC".into(), detail, state: HostState::Plain }]);
        self.program = Some(program);
    }

    /// Brings bytes both ways between the terminal and the shell. True if
    /// there is something new to see.
    fn carry(&mut self, to: &mut Remote<'static>) -> bool {
        let mut news = false;
        match to.take_wish() {
            Some(Wish::Open(_)) => {
                let size = to.console_size();
                self.shell = self.program.as_ref().and_then(|p| Shell::start(p, size).ok());
                let failed = || Link::Closed("It does not start".into());
                to.set_link(self.shell.as_ref().map_or_else(failed, |_| Link::Open));
                news = true;
            }
            Some(Wish::Resize(columns, rows)) => {
                if let Some(s) = &self.shell {
                    s.resize((columns, rows));
                }
            }
            Some(Wish::Close) => self.shell = None,
            _ => {}
        }
        let Some(s) = &mut self.shell else { return news };
        if !to.outgoing().is_empty() {
            s.write(to.outgoing());
            to.sent(usize::MAX);
        }
        match s.read() {
            Some(b) => news |= to.feed(&b),
            None => {
                self.shell = None;
                to.set_link(Link::Closed(Str::new()));
                news = true;
            }
        }
        news
    }
}

/// A system that the simulator can run.
pub trait Machine: System + Sized {
    /// What runs in other tasks on the device.
    type Helpers;
    /// The part that is invented, where the outside world is changed.
    fn fake(&mut self) -> &mut Fake;
    /// The time in seconds since 1970, the zone, and milliseconds since the
    /// start. Returns what the shell should hear.
    fn set_time(&mut self, _: &mut Self::Helpers, _utc: i64, _zone: Zone, _ms: u64) -> Option<Notice> {
        None
    }
    fn work(&mut self, _: &mut Self::Helpers) -> Work {
        Work::Idle
    }
    /// A scene of the design packet.
    fn scene(_name: &str) -> Option<Stage<Self>> {
        None
    }
}

impl Machine for Fake {
    type Helpers = ();
    fn fake(&mut self) -> &mut Fake {
        self
    }
    fn scene(name: &str) -> Option<Stage<Self>> {
        let mut s = Stage::new();
        s.play(name).then_some(s)
    }
}

impl Machine for Real {
    type Helpers = Helpers;
    fn fake(&mut self) -> &mut Fake {
        &mut self.rest
    }
    fn set_time(&mut self, h: &mut Helpers, utc: i64, zone: Zone, ms: u64) -> Option<Notice> {
        self.organiser.set_time(utc, zone, ms);
        let mut news = None;
        // The receiver tells once a second.
        if utc != h.second {
            h.second = utc;
            let fix = self.rest.gps.then(|| walk(utc));
            if fix.is_some() || self.map.fix().is_some() {
                self.map.set_fix(fix, utc as u32);
                let sky: Vec<_> = (0..).map_while(|i| self.rest.satellite(i)).collect();
                self.map.set_satellites(&sky);
                news = Some(Notice::Changed);
            }
            if utc % 10 == 0 {
                // A String takes everything.
                _ = self.map.recorder.write("Track", &mut h.gpx);
            }
        }
        self.talk.set_silent(!self.rest.mesh);
        if h.introduced.is_none_or(|t| utc - t >= 1800) && self.talk.introduce(false) {
            h.introduced = Some(utc);
        }
        self.talk.set_position(self.map.fix().map(|f| f.at));
        for n in h.air.run(&mut self.talk, ms, utc, zone) {
            // A message is more than a change.
            news = Some(news.filter(|n| *n != Notice::Changed).unwrap_or(n));
            let pins: Vec<_> = self.talk.pins().collect();
            self.map.set_pins(pins);
        }
        if let Some(e) = self.organiser.problem() {
            return Some(Notice::NotSaved { full: matches!(e, Error::Full(_)) });
        }
        self.organiser.rings().then_some(Notice::Alarm).or(news)
    }
    fn work(&mut self, h: &mut Helpers) -> Work {
        if let Some(i) = self.map.take_wishes().delete {
            // Out of the list only: the file may be somebody's own.
            h.maps.0.remove(i);
            self.map.set_catalog(finish(h.painter.open(&mut h.maps)));
            return Work::Changed;
        }
        if h.carry(&mut self.console) {
            return Work::Changed;
        }
        if let Some(job) = self.map.next_job() {
            let done = finish(h.painter.run(&mut h.maps, job));
            return if self.map.deliver(&done) { Work::Changed } else { Work::More };
        }
        Joined::work(self)
    }
}

/// From the PC's generator.
pub(crate) fn random(out: &mut [u8]) {
    let done = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(out));
    done.expect("no random numbers from the PC");
}

/// Memory that is too large for a stack to hold, given up until the program
/// ends, as a `static` would be.
fn keep<T: Send + 'static>(make: fn() -> T) -> Result<&'static mut T, String> {
    // In a thread of its own, since it passes over the stack once.
    let make = std::thread::Builder::new().stack_size(32 << 20).spawn(move || Box::new(make()));
    make.map_err(|e| e.to_string())?.join().map(Box::leak).map_err(|_| "no memory".to_string())
}

/// Starts the services on `flash`, which gets an empty store if it is erased.
/// `maps` are the contents of map files.
///
/// # Errors
/// A sentence about what is wrong with the store.
pub fn start(flash: Flash, maps: Vec<Vec<u8>>) -> Result<(Real, Helpers), String> {
    let bad = |e: Error| format!("the store cannot be used: {e:?}");
    let memory = keep(Full::new)?;
    let words = &hand_apps::strings::EN;
    let mut work = StoreWork::NEW;
    let mut first = flash.clone();
    let mut empty = [0; 64];
    let blank = hand_system::blank(&mut first, &mut empty).map_err(|e| format!("the store cannot be read: {e:?}"))?;
    if blank {
        Organiser::format(&mut first, &mut work).map_err(bad)?;
    }
    let (organiser, _) = Organiser::mount(flash, memory, random, words).map_err(bad)?;
    let mut rest = Fake::new();
    rest.started = 100;
    // The vault gives this key once the PIN was right.
    let notes_key: NotesKey<Fake> = |_| Some([0x5a; 32]);
    let mut map = Map::new(keep(Shelf::new)?);
    // A few seeds are no good.
    let mut seed = [0; 32];
    let me = std::iter::repeat_with(|| {
        random(&mut seed);
        Identity::from_seed(&seed)
    });
    let me = me.take(100).flatten().next().ok_or("no key for the mesh")?;
    let mut talk = Talk::new(keep(Letters::new)?, me, &rest.mesh_name(), TIMING, 7, random);
    // The packet's day, which is the simulator's as well.
    let m = rest.now.moment();
    let air = Neighbours::new(&mut talk, (i64::from(m.day) * 86_400 + i64::from(m.minute) * 60) as u32);
    let mut helpers = Helpers {
        painter: Box::default(),
        maps: Maps(maps),
        gpx: String::new(),
        second: 0,
        air,
        introduced: None,
        program: None,
        shell: None,
    };
    map.set_catalog(finish(helpers.painter.open(&mut helpers.maps)));
    let console = Remote::new(keep(Paper::new)?);
    Ok((Joined { organiser, map, console, talk, rest, notes_key }, helpers))
}

/// A stage and the time on it.
pub struct Sim<S: Machine> {
    pub stage: Stage<S>,
    pub helpers: S::Helpers,
    /// Seconds since 1970 at the start.
    start: i64,
    zone: Zone,
    tenths: u64,
    minute: i64,
}

impl Sim<Fake> {
    #[must_use]
    pub fn fake() -> Self {
        Self::new((Fake::new(), ()))
    }
}

impl<S: Machine> Sim<S> {
    /// It is the time of the design packet, and no zone.
    #[must_use]
    pub fn new((mut sys, mut helpers): (S, S::Helpers)) -> Self {
        let m = sys.fake().now.moment();
        let start = i64::from(m.day) * 86_400 + i64::from(m.minute) * 60;
        let _ = sys.set_time(&mut helpers, start, Zone::Floating, 0);
        Self { stage: Stage::with(sys), helpers, start, zone: Zone::Floating, tenths: 0, minute: start / 60 }
    }

    /// Takes the PC's clock and zone.
    pub fn use_pc_clock(&mut self) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        self.start = now.map_or(self.start, |d| d.as_secs() as i64) - (self.stage.now / 1000) as i64;
        // Such as /usr/share/zoneinfo/Europe/Oslo
        let link = std::fs::read_link("/etc/localtime").unwrap_or_default();
        let name = link.to_str().and_then(|l| l.split_once("zoneinfo/")).map_or("", |l| l.1);
        self.zone = Zone::by_name(name).unwrap_or(Zone::Floating);
        self.minute = 0;
        self.beat();
    }

    /// The clock goes on, as if the device had slept.
    pub fn forward(&mut self, minutes: u32) {
        self.start += i64::from(minutes) * 60;
        self.beat();
    }

    /// Tells the system what time it is now, and lets it do what waits.
    pub fn beat(&mut self) {
        let s = &mut self.stage;
        let utc = self.start + (s.now / 1000) as i64;
        let local = self.zone.rule(&ZoneRule::UTC).to_local(utc);
        let fake = s.sys.fake();
        fake.now = DateTime::at(Moment { day: local.day, minute: (local.secs / 60) as u16 });
        fake.pass((s.now / 100 - self.tenths) as u32);
        self.tenths = s.now / 100;
        let mut news = s.sys.set_time(&mut self.helpers, utc, self.zone, s.now);
        if utc / 60 != self.minute {
            self.minute = utc / 60;
            s.shell.notify(&mut s.sys, Notice::Minute, s.now);
        }
        // A frame has room for a few steps.
        for _ in 0..8 {
            match s.sys.work(&mut self.helpers) {
                Work::Idle => break,
                Work::More => {}
                Work::Changed => news = news.or(Some(Notice::Changed)),
            }
        }
        if let Some(n) = news {
            s.shell.notify(&mut s.sys, n, s.now);
        }
    }

    /// Lets time pass as the device would see it.
    pub fn wait(&mut self, ms: u64) {
        let end = self.stage.now + ms;
        while self.stage.now < end {
            let s = &mut self.stage;
            let next = (s.now / 100 + 1) * 100;
            s.now = s.shell.due().unwrap_or(next).clamp(s.now + 1, next.min(end));
            s.shell.tick(&mut s.sys, s.now);
            s.frame();
            self.beat();
        }
    }

    /// The end of start-up.
    pub fn started(&mut self) {
        if self.stage.shell.screen() == Id::Boot {
            self.stage.home();
        }
    }
}

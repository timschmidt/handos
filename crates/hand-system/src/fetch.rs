//! Downloads: maps from the server that the owner has set, and what programs
//! ask for with `http`.
//!
//! No server for maps to keep is built in. Requests say no more than `HandOS/version`.
//!
//! Three sides work together, and none waits for another with a lock:
//!
//! - [`Downloads`] belongs to the screens. It knows the server, its list and
//!   what is to be fetched. That is kept in the settings, so that a download
//!   goes on after a restart.
//! - [`run`] is the task on the network. It needs a stack of its own, some
//!   65 KB while it connects with `https`. One thing is fetched at a time; a
//!   program's request goes first, and the download goes on after it.
//! - [`Joined::serve_net`](crate::Joined::serve_net) does the task's work on the card, a few KB at a time,
//!   wherever the card's file system lives.
//!
//! Single pictures of a map come this way too, if the owner wants that:
//! [`tiles`](crate::tiles). A new HandOS goes the same way, ordered by [`Updates`](crate::updates::Updates).
//!
//! Until a map is complete its file has another name, with `.part` at the
//! end, and a small file beside it says how far it is.

use core::cell::{Cell, RefCell};
use core::ops::DerefMut;
use core::pin::pin;
use embassy_futures::select::{Either, select};
use embassy_sync::blocking_mutex::{Mutex, raw::RawMutex};
use embassy_sync::mutex::Mutex as Shared;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Timer};
use embedded_nal_async::{Dns, TcpConnect};
use hand_apps::services::{AreaPlan, AreaWish, LatLon, MapServer, MapSource};
use hand_apps::strings::Strings;
use hand_fs::{BlockDevice, File, OpenMode, Volume};
use hand_net::http::{Client, Get};
use hand_net::maps::{self, Card, Failed, NOTE, Region};
use hand_net::pick::{self, Memory, Wish};
use hand_net::portal::{self, Probe, Verdict};
use hand_net::tiles::{self, Purpose, Purpose::Keep};
use hand_net::update;
use hand_net::url::{MAX, Text, Url, is_nearby};
use hand_net::{Apart, Certificate, Error};
use hand_ui::{Str, text};
use hand_update::{NOTES_MAX, POSTER_MAX, Poster, PublicKey};

use crate::folder::short;
use crate::{Work, updates};

/// Files of the server's list that are offered.
pub const SOURCES: usize = 24;
/// Downloads that can wait.
pub const JOBS: usize = 4;
/// The longest text that a program can get.
pub const LONGEST: usize = 56 << 10;
/// Bytes on their way to the card at once.
const PIECE: usize = 4096;
/// Where maps lie on the card.
pub(crate) const FOLDER: &str = "/Maps";
/// A list is asked for again after so long.
const OLD_MS: u64 = 10 * 60_000;
/// The first pause after something did not work; each one is twice as long.
const PAUSE_MS: u64 = 5_000;
const PAUSE_MAX_MS: u64 = 5 * 60_000;
/// So long after somebody else wanted the memory for it, an area goes on: after
/// one picture the next one is often wanted.
const ROOM_MS: u64 = 3_000;
/// After a program's request the download has at least so long, or one that asks
/// all the time would stop it.
const TURN: Duration = Duration::from_secs(10);
/// So long the task waits for the next request of a program.
const LINGER: Duration = Duration::from_millis(300);
/// A connection that nobody uses is closed.
const IDLE: Duration = Duration::from_secs(30);

/// A file's name, as long as in the server's list.
pub(crate) type Name = Str<96>;
type Address = Str<128>;

/// Why something did not work, in the few words that a row has room for.
#[must_use]
pub fn reason(e: Error, s: &Strings) -> &'static str {
    let w = &s.net_troubles;
    w[match e {
        Error::Address => 0,
        Error::Name => 1,
        Error::Connect | Error::Cut | Error::Timeout | Error::NoRandom => 2,
        Error::NotEncrypted => 3,
        Error::ClockNotSet | Error::Certificate(Certificate::NotYetValid) => 4,
        Error::Certificate(_) | Error::Tls => 5,
        Error::Status(404 | 410) => 6,
        Error::Status(_) | Error::TooManyRedirects => 7,
        Error::Forbidden => 8,
        Error::TooLarge => 9,
        Error::Full(_) => 10,
        Error::Storage => 11,
        Error::Damaged | Error::Changed => 12,
        Error::Answer | Error::NoRanges | Error::Unusable | Error::Update(_) => 13,
        Error::Memory => 14,
    }]
}

// -- what is to be fetched ----------------------------------------------------

/// How a map is made.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum What {
    /// This file of the list, as it is.
    Whole,
    /// An area out of the file `from`.
    Part { from: Name, min: LatLon, max: LatLon, zooms: u8 },
}

/// One download. It is kept until it is done or deleted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Job {
    /// The file's name on the card.
    pub file: Name,
    pub title: Str<48>,
    what: What,
    pub percent: u8,
    /// It has ended with this.
    failed: Option<Error>,
}

impl Job {
    pub(crate) const MAX: usize = 2 + 96 + 48 + 96 + 17;

    fn is_part(&self) -> bool {
        matches!(self.what, What::Part { .. })
    }

    fn encode(&self, out: &mut [u8; Self::MAX]) -> usize {
        let mut n = 0;
        let mut put = |b: &[u8]| {
            out[n..n + b.len()].copy_from_slice(b);
            n += b.len();
        };
        put(&[self.file.len() as u8, self.title.len() as u8]);
        put(self.file.as_bytes());
        put(self.title.as_bytes());
        if let What::Part { from, min, max, zooms } = &self.what {
            put(&[*zooms]);
            [min.lat, min.lon, max.lat, max.lon].iter().for_each(|v| put(&v.to_le_bytes()));
            put(from.as_bytes());
        }
        n
    }

    fn decode(b: &[u8]) -> Option<Self> {
        let (&[file, title], b) = b.split_first_chunk()?;
        let (file, b) = b.split_at_checked(file.into())?;
        let (title, b) = b.split_at_checked(title.into())?;
        let word = |b| core::str::from_utf8(b).ok();
        let what = match b.split_first() {
            None => What::Whole,
            Some((&zooms, b)) => {
                let (at, from) = b.split_first_chunk::<16>()?;
                let int = |i: usize| i32::from_le_bytes([at[i], at[i + 1], at[i + 2], at[i + 3]]);
                let (min, max) = (LatLon { lat: int(0), lon: int(4) }, LatLon { lat: int(8), lon: int(12) });
                What::Part { from: word(from)?.into(), min, max, zooms }
            }
        };
        let file = Name::from(word(file)?);
        is_name(&file).then_some(Self { file, title: word(title)?.into(), what, percent: 0, failed: None })
    }
}

/// Whether this can be the name of a map on the card.
fn is_name(s: &str) -> bool {
    let bad = |c: char| c.is_control() || "/\\:*?\"<>|".contains(c);
    s.ends_with(".hmap") && !s.starts_with(['.', ' ']) && !s.contains(bad)
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |n| n.0)
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Listed {
    Never,
    Asked,
    /// Since then.
    Yes(u64),
    No(Error, u64),
}

/// What the screens know about downloads, 7 KB. See the
/// [module's](self) description.
pub struct Downloads {
    server: Address,
    sources: [Option<Region>; SOURCES],
    listed: Listed,
    /// Of the connection that brought the list: [`Client::resists_quantum`].
    quantum: Option<bool>,
    /// A screen wants to show the list.
    wanted: Cell<bool>,
    jobs: [Option<Job>; JOBS],
    /// The one in the task.
    running: Option<u32>,
    serial: u32,
    /// The first job begins again then, after so many failures.
    again: (u64, u32),
    /// The half-made files of this one can go.
    leftover: Option<Name>,
    /// Until then no area is cut out.
    rests: u64,
    online: bool,
    /// It is the tunnel that does not work.
    blocked: bool,
    card: bool,
    ms: u64,
    /// The server or the jobs are not as they were stored.
    changed: bool,
    /// There is another map on the card.
    finished: bool,
}

impl Default for Downloads {
    fn default() -> Self {
        Self::new()
    }
}

impl Downloads {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            server: Str::new(),
            sources: [None; SOURCES],
            listed: Listed::Never,
            quantum: None,
            wanted: Cell::new(false),
            jobs: [None; JOBS],
            running: None,
            serial: 0,
            again: (0, 0),
            leftover: None,
            rests: 0,
            online: false,
            blocked: false,
            card: false,
            ms: 0,
            changed: false,
            finished: false,
        }
    }

    // -- for the screens ------------------------------------------------------

    pub(crate) fn server(&self, s: &Strings) -> MapServer {
        self.wanted.set(true);
        let trouble = match self.listed {
            _ if self.server.is_empty() => "",
            Listed::Yes(_) if self.sources[0].is_none() => s.net_troubles[6],
            Listed::Yes(_) => "",
            Listed::No(e, _) => reason(e, s),
            _ if !self.online => self.why_offline(s),
            _ => s.asking,
        };
        // An answer that is no list came over the same connection.
        let quantum = self.quantum.filter(|_| matches!(self.listed, Listed::Yes(_) | Listed::No(..)));
        MapServer { address: self.server, trouble, quantum }
    }

    pub(crate) fn set_server(&mut self, address: &str, s: &Strings) -> Result<(), &'static str> {
        let address = address.trim();
        let mut full = Text::<128>::new();
        if !address.is_empty() {
            let no = |e| reason(e, s);
            if !address.contains("://") {
                // Without encryption only where that is allowed at all.
                let host = Text::<MAX>::of("http://").and_then(|mut t| t.push(address).map(|()| t));
                let host = host.ok_or(no(Error::Address))?;
                let near = Url::parse(host.as_str()).map_err(no)?.ip().is_some_and(is_nearby);
                full.push(if near { "http://" } else { "https://" }).ok_or(no(Error::Address))?;
            }
            full.push(address).ok_or(no(Error::Address))?;
            let url = Url::parse(full.as_str()).map_err(no)?;
            tiles::check(&url, Keep).map_err(no)?;
            if !url.https && url.ip().is_some_and(|ip| !is_nearby(ip)) {
                return Err(no(Error::NotEncrypted));
            }
        }
        if self.server != full.as_str() {
            (self.server, self.changed) = (full.as_str().into(), true);
            (self.sources, self.listed, self.again) = ([None; SOURCES], Listed::Never, (0, 0));
            // What failed there may work here.
            self.jobs.iter_mut().flatten().for_each(|j| j.failed = None);
            self.running = None;
        }
        Ok(())
    }

    fn region(&self, name: &str) -> Option<&Region> {
        self.sources.iter().flatten().find(|r| r.name.as_str() == name)
    }

    pub(crate) fn source(&self, i: usize) -> Option<MapSource> {
        self.wanted.set(true);
        let r = self.sources.get(i)?.as_ref()?;
        Some(MapSource { name: stem(r.name.as_str()).into(), offline: true, whole: r.sha256.is_some() })
    }

    /// Bytes and name of what the wish comes to.
    pub(crate) fn plan(&self, w: &AreaWish) -> AreaPlan {
        let (min, max) = corners(w);
        match self.sources.get(w.source).and_then(Option::as_ref) {
            Some(r) if r.sha256.is_some() => {
                AreaPlan { name: stem(r.name.as_str()).into(), bytes: r.bytes, ..AreaPlan::default() }
            }
            _ => {
                let size = pick::estimate(min, max, w.detail + 1);
                AreaPlan {
                    name: name_of(min, max),
                    bytes: size.map_or(0, |s| s.1),
                    rough: true,
                    too_large: size.is_none(),
                }
            }
        }
    }

    /// Adds a download. `known` are the files on the card.
    pub(crate) fn fetch(&mut self, w: &AreaWish, known: impl Fn(&str) -> bool) {
        let Some(r) = self.sources.get(w.source).copied().flatten() else { return };
        let plan = self.plan(w);
        if plan.too_large {
            return;
        }
        let what = if r.sha256.is_some() {
            What::Whole
        } else {
            let (min, max) = corners(w);
            What::Part { from: r.name.as_str().into(), min, max, zooms: w.detail + 1 }
        };
        let (mut title, mut file) = (plan.name, Name::new());
        if what == What::Whole {
            file = r.name.as_str().into();
        } else {
            for n in 1..100 {
                title = if n == 1 { plan.name } else { text!("{} ({n})", plan.name) };
                file = text!("{title}.hmap");
                if !known(&file) && self.job_of(&file).is_none() {
                    break;
                }
            }
        }
        self.add(Job { file, title, what, percent: 0, failed: None });
    }

    fn add(&mut self, job: Job) -> bool {
        if let Some(j) = self.jobs.iter_mut().flatten().find(|j| j.file == job.file) {
            // The same again: go on, at once.
            j.failed = None;
            if j.what != job.what {
                *j = job;
                self.running = None;
            }
            (self.again, self.changed) = ((0, 0), true);
            return true;
        }
        let Some(free) = self.jobs.iter_mut().find(|j| j.is_none()) else { return false };
        (*free, self.changed) = (Some(job), true);
        true
    }

    /// Fetches the map in this file once more, as it was made. False if the
    /// server has nothing for it.
    pub(crate) fn update(&mut self, file: &str, title: &str, min: LatLon, max: LatLon, zooms: u8) -> bool {
        self.wanted.set(true);
        let job = Job { file: file.into(), title: title.into(), what: What::Whole, percent: 0, failed: None };
        if self.region(file).is_some_and(|r| r.sha256.is_some()) {
            return self.add(job);
        }
        let Some(from) = self.sources.iter().flatten().find(|r| r.sha256.is_none()) else { return false };
        let from = from.name.as_str().into();
        is_name(file) && self.add(Job { what: What::Part { from, min, max, zooms }, ..job })
    }

    /// Goes on with one that has ended.
    pub(crate) fn retry(&mut self, file: &str) -> bool {
        let Some(j) = self.job_of(file).copied() else { return false };
        self.add(j)
    }

    pub(crate) fn job_of(&self, file: &str) -> Option<&Job> {
        self.jobs().find(|j| j.file == file)
    }

    /// Whether a download goes on with this file of its folder, or, without a name, with the folder. Names are as Files
    /// shows them.
    pub(crate) fn needs(&self, name: Option<&str>) -> bool {
        let is_its = |j: &Job, name: &str| {
            [PART, NOTED].iter().any(|end| {
                let own: Path = text!("{}{end}", j.file);
                short(&own).eq_ignore_ascii_case(name)
            })
        };
        self.jobs().any(|j| name.is_none_or(|name| is_its(j, name)))
    }

    pub(crate) fn jobs(&self) -> impl Iterator<Item = &Job> {
        self.jobs.iter().flatten()
    }

    pub(crate) fn set_blocked(&mut self, blocked: bool) {
        self.blocked = blocked;
    }

    fn why_offline(&self, s: &Strings) -> &'static str {
        if self.blocked { s.vpn_waits } else { s.no_network }
    }

    /// Something is being fetched.
    pub(crate) fn works(&self) -> bool {
        self.running.is_some()
    }

    /// What stands in the way of this one.
    pub(crate) fn trouble(&self, j: &Job, s: &Strings) -> &'static str {
        match j.failed {
            Some(e) => reason(e, s),
            None if !self.card => s.no_card,
            None if !self.online => self.why_offline(s),
            None => match self.listed {
                Listed::No(e, _) => reason(e, s),
                _ if self.server.is_empty() => s.no_source,
                _ if self.again.1 > 0 => s.net_troubles[2],
                _ => "",
            },
        }
    }

    /// Takes one from the list; what is there of it goes too.
    pub(crate) fn drop_job(&mut self, file: &str) -> bool {
        let Some(i) = self.jobs.iter().position(|j| j.is_some_and(|j| j.file == file)) else { return false };
        self.jobs[i] = None;
        self.jobs[i..].rotate_left(1);
        (self.running, self.again) = (None, (0, 0));
        (self.leftover, self.changed) = (Some(file.into()), true);
        true
    }

    pub(crate) fn set_card(&mut self, there: bool) {
        self.card = there;
        self.running = None;
        (self.again, self.leftover) = ((0, 0), None);
    }

    /// Whether the maps on the card shall be looked for again.
    pub(crate) fn take_finished(&mut self) -> bool {
        core::mem::take(&mut self.finished)
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.finished
    }

    // -- for the settings -----------------------------------------------------

    pub(crate) fn is_changed(&self) -> bool {
        self.changed
    }

    /// Hands over what is to be kept: the server, then each job's place.
    pub(crate) fn store<E>(&mut self, mut put: impl FnMut(usize, &[u8]) -> Result<(), E>) -> Result<(), E> {
        put(0, self.server.as_bytes())?;
        for (i, j) in self.jobs.iter().enumerate() {
            let mut b = [0; Job::MAX];
            let n = j.map_or(0, |j| j.encode(&mut b));
            put(i + 1, &b[..n])?;
        }
        self.changed = false;
        Ok(())
    }

    pub(crate) fn load(&mut self, i: usize, b: &[u8]) {
        if i == 0 {
            let server = core::str::from_utf8(b).unwrap_or("");
            _ = self.set_server(server, &hand_apps::strings::EN);
        } else if let (Some(j), Some(free)) = (Job::decode(b), self.jobs.iter_mut().find(|j| j.is_none())) {
            *free = Some(j);
        }
        self.changed = false;
    }

    // -- for the task ---------------------------------------------------------

    /// Brings everything both ways between the screens and [`run`]. `online`:
    /// there is a network. True if there is something else to see.
    pub(crate) fn exchange<M: RawMutex>(&mut self, line: &Line<M>, online: bool, ms: u64) -> bool {
        self.ms = ms;
        let mut news = core::mem::replace(&mut self.online, online) != online;
        if !online {
            self.running = None;
            if self.listed == Listed::Asked {
                self.listed = Listed::Never;
            }
        }
        line.with(|s| {
            // A list or a job that nobody waits for any more is left alone.
            if let Some((list, done, quantum)) = s.listed.take()
                && self.listed == Listed::Asked
                && s.list_of == self.server
            {
                self.listed = match done {
                    Ok(()) => Listed::Yes(ms),
                    Err(e) => Listed::No(e, ms),
                };
                self.quantum = quantum;
                if done.is_ok() {
                    self.sources = list;
                }
                news = true;
            }
            if let Some((serial, percent)) = s.progress.take()
                && self.running == Some(serial)
                && let Some(j) = self.jobs.iter_mut().flatten().find(|j| j.failed.is_none())
            {
                news |= j.percent != percent;
                // It went on: the next break is a first one.
                (j.percent, self.again.1) = (percent, 0);
            }
            if let Some((serial, done)) = s.ended.take()
                && self.running == Some(serial)
            {
                self.ended(done);
                news = true;
            }
            if ms < self.rests && self.next().is_some_and(Job::is_part) {
                self.running = None;
            }
            if self.running.is_none() && s.map.take().is_some() | s.at_work {
                s.leave = true;
            }
        });
        if online {
            news |= self.order(line);
        }
        line.poke.signal(());
        news
    }

    /// Somebody else wants the memory in which areas are cut out. An area that
    /// is in work leaves, and goes on later where it was.
    pub(crate) fn make_room(&mut self, ms: u64) {
        self.rests = ms + ROOM_MS;
    }

    /// The job that is in work, or will be next.
    fn next(&self) -> Option<&Job> {
        self.jobs.iter().flatten().find(|j| j.failed.is_none())
    }

    fn ended(&mut self, done: Result<(), Error>) {
        self.running = None;
        let Some(i) = self.jobs.iter().position(|j| j.is_some_and(|j| j.failed.is_none())) else { return };
        match done {
            Ok(()) => {
                self.jobs[i] = None;
                self.jobs[i..].rotate_left(1);
                (self.again, self.finished, self.changed) = ((0, 0), true, true);
            }
            Err(e) if e.passes() || e == Error::Changed && self.again.1 == 0 => {
                let n = self.again.1;
                self.again = (self.ms + (PAUSE_MS << n.min(8)).min(PAUSE_MAX_MS), n + 1);
                if e == Error::Changed {
                    self.listed = Listed::Never;
                }
            }
            Err(e) => {
                if let Some(j) = &mut self.jobs[i] {
                    j.failed = Some(e);
                }
                self.again = (0, 0);
            }
        }
    }

    /// Asks for the list, or begins the next job.
    fn order<M: RawMutex>(&mut self, line: &Line<M>) -> bool {
        let next = self.next().copied().filter(|_| self.card);
        let wanted = self.wanted.take() || next.is_some();
        if self.server.is_empty() || self.running.is_some() {
            return false;
        }
        let due = match self.listed {
            Listed::Never => true,
            Listed::Asked => return false,
            Listed::Yes(at) => next.is_none() && self.ms.saturating_sub(at) >= OLD_MS,
            Listed::No(e, at) => {
                let pause = if e.passes() { PAUSE_MS << 2 } else { PAUSE_MAX_MS };
                self.ms.saturating_sub(at) >= pause
            }
        };
        if due {
            if wanted {
                self.listed = Listed::Asked;
                line.with(|s| (s.list, s.list_of) = (true, self.server));
            }
            return wanted;
        }
        let (Some(j), Listed::Yes(_)) = (next, self.listed) else { return false };
        let rests = self.ms < self.rests && j.is_part();
        if rests || self.ms < self.again.0 || line.with(|s| s.at_work) {
            return false;
        }
        let from = match &j.what {
            What::Whole => &j.file,
            What::Part { from, .. } => from,
        };
        let Some(region) = self.region(from).copied() else {
            self.ended(Err(Error::Status(404)));
            return true;
        };
        self.serial = self.serial.wrapping_add(1);
        self.running = Some(self.serial);
        line.with(|s| {
            (s.leave, s.progress, s.ended) = (false, None, None);
            s.map = Some(MapOrder { serial: self.serial, server: self.server, region, job: j });
        });
        true
    }
}

/// South-west and north-east.
fn corners(w: &AreaWish) -> (LatLon, LatLon) {
    let (a, b) = (w.from.lat_lon(), w.to.lat_lon());
    (LatLon { lat: a.lat.min(b.lat), lon: a.lon.min(b.lon) }, LatLon { lat: a.lat.max(b.lat), lon: a.lon.max(b.lon) })
}

/// The middle of an area; it can be a file's name too.
fn name_of(min: LatLon, max: LatLon) -> Str<48> {
    let part = |a: i32, b: i32, names: [char; 2]| -> Str<16> {
        let v = i32::midpoint(a, b);
        let hundredths = (v.unsigned_abs() + 50_000) / 100_000;
        text!("{}.{:02}° {}", hundredths / 100, hundredths % 100, names[usize::from(v < 0)])
    };
    text!("{} {}", part(min.lat, max.lat, ['N', 'S']), part(min.lon, max.lon, ['E', 'W']))
}

// -- a new HandOS -------------------------------------------------------------

/// What [`Updates`](crate::updates::Updates) wants from the network.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Seek {
    /// What the newest version is.
    Look,
    /// Its file, onto the card.
    Load(Poster),
}

#[derive(Clone, Copy)]
pub(crate) struct Order {
    pub serial: u32,
    /// Of the poster.
    pub url: Address,
    pub keys: &'static [PublicKey],
    pub board: u32,
    pub seek: Seek,
}

/// A picture of the map that the owner looks at now: see
/// [`tiles`](crate::tiles).
#[derive(Clone, Copy)]
pub(crate) struct TileOrder {
    pub serial: u32,
    pub url: Text<MAX>,
    pub purpose: Purpose,
}

/// What the task says about it.
#[derive(Clone, Copy)]
#[expect(clippy::large_enum_variant, reason = "there is one at a time")]
pub(crate) enum Heard {
    /// With the notes, and signed.
    Poster(Poster, Str<NOTES_MAX>),
    /// Per mille.
    Went(u16),
    /// The file is on the card.
    Whole,
    Failed(Error),
}

/// The name on the card, for people who look into the folder.
fn hup(p: &Poster) -> Name {
    text!("handos-{}.hup", p.build)
}

// -- between the sides --------------------------------------------------------

/// A download for the task.
#[derive(Clone, Copy)]
struct MapOrder {
    serial: u32,
    server: Address,
    region: Region,
    job: Job,
}

type List = [Option<Region>; SOURCES];

/// What a program asked for.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Web {
    Free,
    Asked(u32),
    Working(u32),
    Done(u32, Got),
}

/// The answer to a program; its text lies in [`WebText`].
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Got {
    Text {
        status: u16,
        len: usize,
    },
    /// It leads on to another server, whose name is the text.
    LeadsAway {
        len: usize,
    },
    TooLong,
    NoText,
    Failed(Error),
}

struct State {
    list: bool,
    list_of: Address,
    map: Option<MapOrder>,
    /// The task has taken a map.
    at_work: bool,
    leave: bool,
    web: Web,
    listed: Option<(List, Result<(), Error>, Option<bool>)>,
    progress: Option<(u32, u8)>,
    ended: Option<(u32, Result<(), Error>)>,
    update: Option<Order>,
    /// Nobody waits for it any more. What there is of this file goes too.
    update_ends: Option<Option<Name>>,
    heard: Option<(u32, Heard)>,
    tile: Option<TileOrder>,
    /// Where does this network lead? A number, and the page to ask for.
    test: Option<(u32, &'static str)>,
    /// True if it is the Internet, and false if somebody wants a sign-in.
    test_news: Option<(u32, Result<bool, Error>)>,
    /// For how many seconds the server lets it be used. The picture itself is
    /// where the text of a program would be.
    tile_news: Option<(u32, Result<Option<u32>, Error>)>,
    /// So many bytes of a picture are there.
    picture: Option<usize>,
}

/// The address with the text to send, then what came back.
struct WebText {
    url: Text<MAX>,
    body: Option<usize>,
    buf: [u8; LONGEST],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Ask {
    Nothing,
    /// Free bytes on the card.
    Room,
    Len,
    Read {
        at: u64,
        len: usize,
    },
    Write {
        at: u64,
        len: usize,
    },
    Flush,
    Note,
    SetNote,
    Discard,
    Finish,
}

/// One piece of work on the card.
struct Slip {
    file: Name,
    ask: Ask,
    serial: u32,
    /// The last one that was done, and how.
    done: (u32, Result<u64, Failed>),
    buf: [u8; PIECE],
}

/// What passes between the screens, the card and the network, 73 KB. For
/// PSRAM.
pub struct Line<M: RawMutex> {
    state: Mutex<M, RefCell<State>>,
    text: Shared<M, WebText>,
    slip: Shared<M, Slip>,
    /// For the task.
    poke: Signal<M, ()>,
    served: Signal<M, ()>,
    /// For the screens and the card.
    news: Signal<M, ()>,
}

impl<M: RawMutex> Default for Line<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: RawMutex> Line<M> {
    #[must_use]
    pub const fn new() -> Self {
        let state = State {
            list: false,
            list_of: Str::new(),
            map: None,
            at_work: false,
            leave: false,
            web: Web::Free,
            listed: None,
            progress: None,
            ended: None,
            update: None,
            update_ends: None,
            heard: None,
            tile: None,
            test: None,
            test_news: None,
            tile_news: None,
            picture: None,
        };
        Self {
            state: Mutex::new(RefCell::new(state)),
            text: Shared::new(WebText { url: Text::new(), body: None, buf: [0; LONGEST] }),
            slip: Shared::new(Slip {
                file: Str::new(),
                ask: Ask::Nothing,
                serial: 0,
                done: (0, Ok(0)),
                buf: [0; PIECE],
            }),
            poke: Signal::new(),
            served: Signal::new(),
            news: Signal::new(),
        }
    }

    fn with<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        self.state.lock(|s| f(&mut s.borrow_mut()))
    }

    /// Waits until the task has something for the screens or for the card.
    pub async fn news(&self) {
        self.news.wait().await;
    }

    /// Whether [`Joined::serve_net`](crate::joined::Joined::serve_net) has something to do.
    #[must_use]
    pub fn wants_card(&self) -> bool {
        self.slip.try_lock().is_ok_and(|s| s.ask != Ask::Nothing)
    }

    // -- the side of the programs ---------------------------------------------

    /// Hands a program's request to the task. False while another one is
    /// there.
    ///
    /// # Errors
    /// It can never be sent, for this reason.
    pub(crate) fn ask(&self, serial: u32, url: &str, body: Option<&str>) -> Result<bool, &'static str> {
        if body.is_some_and(|b| b.len() > LONGEST) {
            return Err("The text to send is longer than 56 KB");
        }
        let url = Text::of(url).ok_or("The address is too long")?;
        let free = self.with(|s| s.web == Web::Free && s.picture.is_none());
        let Some(mut t) = self.text.try_lock().ok().filter(|_| free) else { return Ok(false) };
        t.url = url;
        t.body = body.map(|b| {
            t.buf[..b.len()].copy_from_slice(b.as_bytes());
            b.len()
        });
        self.with(|s| s.web = Web::Asked(serial));
        self.poke.signal(());
        Ok(true)
    }

    /// Hands over the answer, if there is one. `take` says whether it could
    /// use it; otherwise it comes again.
    pub(crate) fn answer(&self, take: impl FnOnce(u32, Got, &str) -> bool) {
        let Web::Done(serial, got) = self.with(|s| s.web) else { return };
        let Ok(mut t) = self.text.try_lock() else { return };
        let len = match got {
            Got::Text { len, .. } | Got::LeadsAway { len } => len,
            _ => 0,
        };
        if take(serial, got, core::str::from_utf8(&t.buf[..len]).unwrap_or("")) {
            // It may be somebody's letter.
            t.buf[..len].fill(0);
            self.with(|s| s.web = Web::Free);
            self.poke.signal(());
        }
    }

    /// The program is gone, and nobody waits for the answer.
    pub(crate) fn forget(&self) {
        self.with(|s| {
            s.web = match s.web {
                Web::Working(_) => Web::Working(0),
                _ => Web::Free,
            }
        });
        self.poke.signal(());
    }

    // -- the side of a new HandOS ---------------------------------------------

    pub(crate) fn order(&self, o: Order) {
        self.with(|s| (s.update, s.heard) = (Some(o), None));
        self.poke.signal(());
    }

    /// Nobody waits for the last order, and what there is of this one's file
    /// goes.
    pub(crate) fn leave(&self, discard: Option<&Poster>) {
        self.with(|s| {
            let goes = discard.map(hup).or(s.update_ends.flatten());
            (s.update, s.heard, s.update_ends) = (None, None, Some(goes));
        });
        self.poke.signal(());
    }

    pub(crate) fn take_heard(&self) -> Option<(u32, Heard)> {
        self.with(|s| s.heard.take())
    }

    // -- the side of the Wi-Fi ------------------------------------------------

    pub(crate) fn order_test(&self, n: u32, page: &'static str) {
        self.with(|s| (s.test, s.test_news) = (Some((n, page)), None));
        self.poke.signal(());
    }

    pub(crate) fn test_news(&self) -> Option<(u32, Result<bool, Error>)> {
        self.with(|s| s.test_news.take())
    }

    // -- the side of the map --------------------------------------------------

    pub(crate) fn order_tile(&self, o: TileOrder) {
        self.with(|s| (s.tile, s.tile_news) = (Some(o), None));
        self.poke.signal(());
    }

    pub(crate) fn tile_news(&self) -> Option<(u32, Result<Option<u32>, Error>)> {
        self.with(|s| s.tile_news.take())
    }

    /// Lends the picture that came, and then makes room for the next. Empty
    /// without one.
    pub(crate) async fn with_tile<T>(&self, f: impl AsyncFnOnce(&[u8]) -> T) -> T {
        let room = self.text.lock().await;
        let n = self.with(|s| s.picture).unwrap_or(0);
        let done = f(&room.buf[..n]).await;
        drop(room);
        self.drop_tile();
        done
    }

    pub(crate) fn drop_tile(&self) {
        self.with(|s| s.picture = None);
        self.poke.signal(());
    }

    // -- the side of the card -------------------------------------------------

    /// The task has left the download that it had.
    pub(crate) fn is_free(&self) -> bool {
        self.with(|s| !s.at_work && s.map.is_none())
    }

    /// Does one piece of the task's work on the card.
    pub(crate) async fn serve<D: BlockDevice>(&self, desk: &mut Desk, card: &mut Volume<'_, D>) -> Work {
        let Ok(mut slip) = self.slip.try_lock() else { return Work::Idle };
        let slip = &mut *slip;
        if slip.ask == Ask::Nothing {
            return Work::Idle;
        }
        let done = match desk.serve(card, slip).await {
            // The same is asked with the next piece of work.
            Err(hand_fs::Error::Again) => return Work::More,
            done => done.map_err(|_| {
                desk.close();
                Failed
            }),
        };
        slip.ask = Ask::Nothing;
        slip.done = (slip.serial, done);
        self.served.signal(());
        Work::More
    }

    // -- the side of the network ----------------------------------------------

    async fn wait<T>(&self, mut f: impl FnMut(&mut State) -> Option<T>) -> T {
        loop {
            if let Some(t) = self.with(&mut f) {
                return t;
            }
            self.poke.wait().await;
        }
    }
}

fn is_asked(s: &mut State) -> Option<()> {
    matches!(s.web, Web::Asked(_)).then_some(())
}

/// The room of a program's text is for others, once the last one has its answer
/// and the last picture is taken.
fn is_room_free(s: &mut State) -> Option<()> {
    (!matches!(s.web, Web::Done(..)) && s.picture.is_none()).then_some(())
}

/// Something that goes before a map: the owner waits for it.
fn goes_first(s: &mut State) -> Option<()> {
    (is_asked(s).is_some() || s.test.is_some() || s.tile.is_some() || s.update.is_some()).then_some(())
}

/// The unfinished file, which stays open between two pieces.
#[derive(Default)]
pub struct Desk {
    open: Option<(Name, File)>,
}

type Path = Str<112>;

/// Where a file goes, by its kind.
fn folder(file: &str) -> &'static str {
    if file.ends_with(".hup") { updates::FOLDER } else { FOLDER }
}

fn path(file: &str, end: &str) -> Path {
    text!("{}/{file}{end}", folder(file))
}

const PART: &str = ".part";
const NOTED: &str = ".note";

impl Desk {
    #[must_use]
    pub const fn new() -> Self {
        Self { open: None }
    }

    /// The card is gone, or its file system was mounted again.
    pub fn close(&mut self) {
        self.open = None;
    }

    /// The card is about to go: the part of a map that is there can be gone on with later.
    pub async fn leave<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) {
        if let Some((_, f)) = self.open.take() {
            // If that fails, less of it counts.
            _ = card.close(f).await;
        }
    }

    async fn file<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        name: &str,
        make: bool,
    ) -> Result<Option<&mut File>, hand_fs::Error<D::Error>> {
        if self.open.as_ref().is_none_or(|o| o.0 != name) {
            self.open = None;
            let mode = if make { OpenMode::Create } else { OpenMode::ReadWrite };
            if make {
                have_folder(card, name).await?;
            }
            match card.open(&path(name, PART), mode).await {
                Ok(f) => self.open = Some((name.into(), f)),
                Err(hand_fs::Error::NotFound) if !make => return Ok(None),
                Err(e) => return Err(e),
            }
        }
        Ok(self.open.as_mut().map(|o| &mut o.1))
    }

    async fn serve<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        slip: &mut Slip,
    ) -> Result<u64, hand_fs::Error<D::Error>> {
        let name = &slip.file;
        match slip.ask {
            Ask::Nothing => {}
            Ask::Room => return card.free_bytes_step().await,
            Ask::Len => {
                let len = self.file(card, name, false).await?.map_or(0, |f| f.size());
                return Ok(len);
            }
            Ask::Read { at, len } => {
                let Some(f) = self.file(card, name, false).await? else { return Err(hand_fs::Error::NotFound) };
                f.set_position(at);
                if card.read_step(f, &mut slip.buf[..len]).await? != len {
                    return Err(hand_fs::Error::Corrupt);
                }
            }
            Ask::Write { at, len } => {
                let Some(f) = self.file(card, name, true).await? else { return Err(hand_fs::Error::NotFound) };
                f.set_position(at);
                if card.write(f, &slip.buf[..len]).await? != len {
                    return Err(hand_fs::Error::NoSpace);
                }
            }
            Ask::Flush => {
                if let Some(f) = self.file(card, name, false).await? {
                    card.flush_file(f).await?;
                }
            }
            Ask::Note => {
                let mut f = match card.open(&path(name, NOTED), OpenMode::Read).await {
                    Err(hand_fs::Error::NotFound) => return Ok(0),
                    f => f?,
                };
                let n = card.read_exact_or_eof(&mut f, &mut slip.buf[..NOTE]).await?;
                return Ok(u64::from(n == NOTE));
            }
            Ask::SetNote => {
                have_folder(card, name).await?;
                // Within one sector, so that a power cut leaves the old one or
                // the new one.
                let mut f = card.open(&path(name, NOTED), OpenMode::Create).await?;
                if f.size() != NOTE as u64 || !card.rewrite(&mut f, &slip.buf[..NOTE]).await? {
                    card.set_len(&mut f, 0).await?;
                    f.set_position(0);
                    card.write(&mut f, &slip.buf[..NOTE]).await?;
                }
                card.close(f).await?;
                card.flush().await?;
            }
            Ask::Discard => self.discard(card, name).await?,
            Ask::Finish => {
                if let Some((_, f)) = self.open.take() {
                    card.close(f).await?;
                }
                card.rename(&path(name, PART), &path(name, "")).await?;
                remove(card, &path(name, NOTED)).await?;
                card.flush().await?;
            }
        }
        Ok(0)
    }

    /// Removes what there is of an unfinished map.
    async fn discard<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        name: &str,
    ) -> Result<(), hand_fs::Error<D::Error>> {
        self.open = None;
        for end in [PART, NOTED] {
            remove(card, &path(name, end)).await?;
        }
        card.flush().await
    }

    /// Removes what is left of a download that was deleted.
    pub(crate) async fn tidy<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, d: &mut Downloads) -> Work {
        let Some(name) = d.leftover.take() else { return Work::Idle };
        // If that fails, the files can still be deleted by hand.
        _ = self.discard(card, &name).await;
        Work::Changed
    }
}

async fn have_folder<D: BlockDevice>(card: &mut Volume<'_, D>, file: &str) -> Result<(), hand_fs::Error<D::Error>> {
    if card.exists(folder(file)).await? { Ok(()) } else { card.create_dir(folder(file)).await }
}

async fn remove<D: BlockDevice>(card: &mut Volume<'_, D>, path: &str) -> Result<(), hand_fs::Error<D::Error>> {
    match card.remove(path).await {
        Err(hand_fs::Error::NotFound) => Ok(()),
        done => done,
    }
}

// -- the task -----------------------------------------------------------------

/// The card as `hand-net` sees it.
struct Far<'l, M: RawMutex> {
    line: &'l Line<M>,
    file: Name,
}

impl<M: RawMutex> Far<'_, M> {
    async fn call(&self, ask: Ask, data: &[u8], out: &mut [u8]) -> Result<u64, Failed> {
        let mine = {
            let mut s = self.line.slip.lock().await;
            s.buf[..data.len()].copy_from_slice(data);
            (s.file, s.ask, s.serial) = (self.file, ask, s.serial.wrapping_add(1));
            s.serial
        };
        self.line.news.signal(());
        loop {
            {
                let s = self.line.slip.lock().await;
                if s.done.0 == mine && s.ask == Ask::Nothing {
                    out.copy_from_slice(&s.buf[..out.len()]);
                    return s.done.1;
                }
            }
            self.line.served.wait().await;
        }
    }
}

impl<M: RawMutex> Card for Far<'_, M> {
    async fn free(&mut self) -> Result<u64, Failed> {
        self.call(Ask::Room, &[], &mut []).await
    }
    async fn len(&mut self) -> Result<u64, Failed> {
        self.call(Ask::Len, &[], &mut []).await
    }
    async fn read(&mut self, at: u64, out: &mut [u8]) -> Result<(), Failed> {
        let mut at = at;
        for part in out.chunks_mut(PIECE) {
            self.call(Ask::Read { at, len: part.len() }, &[], part).await?;
            at += part.len() as u64;
        }
        Ok(())
    }
    async fn write(&mut self, at: u64, data: &[u8]) -> Result<(), Failed> {
        let mut at = at;
        for part in data.chunks(PIECE) {
            self.call(Ask::Write { at, len: part.len() }, part, &mut []).await?;
            at += part.len() as u64;
        }
        Ok(())
    }
    async fn flush(&mut self) -> Result<(), Failed> {
        self.call(Ask::Flush, &[], &mut []).await.map(|_| ())
    }
    async fn note(&mut self, out: &mut [u8; NOTE]) -> Result<bool, Failed> {
        self.call(Ask::Note, &[], out).await.map(|n| n != 0)
    }
    async fn set_note(&mut self, note: &[u8; NOTE]) -> Result<(), Failed> {
        self.call(Ask::SetNote, note, &mut []).await.map(|_| ())
    }
    async fn discard(&mut self) -> Result<(), Failed> {
        self.call(Ask::Discard, &[], &mut []).await.map(|_| ())
    }
    async fn finish(&mut self) -> Result<(), Failed> {
        self.call(Ask::Finish, &[], &mut []).await.map(|_| ())
    }
}

/// Everything about a new HandOS.
async fn seek<'a, M: RawMutex, T: TcpConnect + 'a, D: Dns>(line: &Line<M>, client: &mut Client<'a, T, D>, o: &Order) {
    let tell = |heard| {
        line.with(|s| s.heard = Some((o.serial, heard)));
        line.news.signal(());
    };
    let heard = match &o.seek {
        Seek::Look => {
            line.wait(is_room_free).await;
            let mut room = line.text.lock().await;
            const { assert!(POSTER_MAX <= LONGEST) };
            let done = Apart(pin!(update::look(client, &o.url, o.keys, o.board, &mut room.buf))).await;
            done.map_or_else(Heard::Failed, |(p, notes)| Heard::Poster(p, notes.into()))
        }
        Seek::Load(p) => {
            let mut card = Far { line, file: hup(p) };
            let mut buf = [0; PIECE];
            let (all, mut last) = (p.file_len.max(1), None);
            let went = |n: u64| {
                let permille = (n * 1000 / all).min(999) as u16;
                if last.replace(permille / 10) != Some(permille / 10) {
                    tell(Heard::Went(permille));
                }
            };
            let done = Apart(pin!(update::load(client, &o.url, p, &mut card, &mut buf, went))).await;
            done.map_or_else(Heard::Failed, |()| Heard::Whole)
        }
    };
    tell(heard);
}

/// Fetches one picture of a map.
async fn tile<'a, M: RawMutex, T: TcpConnect + 'a, D: Dns>(
    line: &Line<M>,
    client: &mut Client<'a, T, D>,
    o: &TileOrder,
) -> Result<Option<u32>, Error> {
    line.wait(is_room_free).await;
    let mut room = line.text.lock().await;
    let get = Get::new(o.url.as_str(), o.purpose).up_to(LONGEST as u64);
    let mut reply = client.get(&get).await?;
    let age = reply.answer.max_age;
    let n = reply.read_all(&mut room.buf).await?.len();
    line.with(|s| s.picture = Some(n));
    Ok(age)
}

/// A whole map, or a part of a large one.
async fn fetch<'a, M: RawMutex, T: TcpConnect + 'a, D: Dns, B: DerefMut<Target = Memory>>(
    line: &Line<M>,
    client: &mut Client<'a, T, D>,
    memory: &mut impl FnMut() -> Option<B>,
    o: &MapOrder,
) -> Result<(), Error> {
    let mut card = Far { line, file: o.job.file };
    let mut last = None;
    let mut tell = |n: u64, all: u64| {
        let percent = (n * 100 / all.max(1)).min(99) as u8;
        if last.replace(percent) != Some(percent) {
            line.with(|s| s.progress = Some((o.serial, percent)));
            line.news.signal(());
        }
    };
    match &o.job.what {
        What::Whole => {
            let mut buf = [0; PIECE];
            let all = o.region.bytes;
            let tell = |n| tell(n, all);
            Apart(pin!(maps::download(client, &o.server, &o.region, &mut card, &mut buf, tell))).await
        }
        What::Part { min, max, zooms, .. } => {
            // Somebody else has it: a little later, as if nobody had answered.
            let mut m = memory().ok_or(Error::Connect)?;
            let url = o.region.url(&o.server)?;
            let wish = Wish { url: url.as_str(), title: &o.job.title, min: *min, max: *max, zooms: *zooms };
            let leaves = || line.with(|s| s.leave);
            let tell = |n, all| tell(n as u64, all as u64);
            // Not first into a variable: it would have its place there as well.
            Apart(pin!(pick::pick(client, &wish, &mut card, &mut m, tell, leaves))).await.map(|_| ())
        }
    }
}

/// Fetches the server's list.
async fn look<'a, M: RawMutex, T: TcpConnect + 'a, D: Dns>(line: &Line<M>, client: &mut Client<'a, T, D>, of: &str) {
    let (mut found, mut n): (List, _) = ([None; SOURCES], 0);
    let each = |r| {
        found[n] = Some(r);
        n += 1;
        n < SOURCES
    };
    let done = maps::list(client, of, each).await;
    let quantum = client.resists_quantum();
    line.with(|s| s.listed = Some((found, done, quantum)));
    line.news.signal(());
}

/// Does what a program asked for.
async fn browse<'a, M: RawMutex, T: TcpConnect + 'a, D: Dns>(line: &Line<M>, client: &mut Client<'a, T, D>) -> Got {
    let mut text = line.text.lock().await;
    let WebText { url, body, buf } = &mut *text;
    let get = match body {
        // It came in as a text. An empty one in its place would be a lie.
        Some(n) => match core::str::from_utf8(&buf[..*n]) {
            Ok(body) => Get::post(url.as_str(), body, Keep),
            Err(_) => return Got::Failed(Error::Damaged),
        },
        None => Get::new(url.as_str(), Keep),
    };
    // The owner has allowed this server and no other.
    let mut reply = match client.send(&get.stay()).await {
        Ok(r) => r,
        Err(e) => return Got::Failed(e),
    };
    if let Some(to) = reply.answer.leads_to() {
        // Without a host there is nothing that the owner could allow.
        let host = match Url::parse(to) {
            Ok(u) => u.host.as_bytes(),
            Err(e) => return Got::Failed(e),
        };
        buf[..host.len()].copy_from_slice(host);
        return Got::LeadsAway { len: host.len() };
    }
    let mut len = 0;
    loop {
        let full = len == LONGEST;
        let done = if full { reply.read(&mut [0]).await } else { reply.read(&mut buf[len..]).await };
        match done {
            Err(e) => return Got::Failed(e),
            Ok(0) => break,
            Ok(_) if full => return Got::TooLong,
            Ok(n) => len += n,
        }
    }
    let status = reply.answer.status;
    if core::str::from_utf8(&buf[..len]).is_ok() { Got::Text { status, len } } else { Got::NoText }
}

#[allow(clippy::large_enum_variant, reason = "there is one, for a moment")]
enum Next {
    Web(u32),
    Test(u32, &'static str),
    Tile(TileOrder),
    Update(Order),
    /// This file is not wanted any more.
    Away(Name),
    List(Address),
    Map(MapOrder),
}

/// Waits until nobody wants a download or the list any more, or until something
/// else should go before it. What goes on for long gets its turn too, or a
/// program that asks again and again would stop it for good.
async fn stopped<M: RawMutex>(
    line: &Line<M>,
    left: impl Fn(&mut State) -> Option<()>,
    first: impl Fn(&mut State) -> Option<()>,
) {
    if let Either::Second(()) = select(line.wait(&left), Timer::after(TURN)).await {
        line.wait(|s| left(s).or_else(|| first(s))).await;
    }
}

fn map_left(s: &mut State) -> Option<()> {
    s.leave.then_some(())
}

fn update_left(s: &mut State) -> Option<()> {
    (s.update_ends.is_some() || s.update.is_some()).then_some(())
}

/// Fetches whatever the screens and programs want. It never ends; run it in a
/// task of its own.
///
/// `memory` lends what cutting out an area needs, 1.7 MB, for the time of one
/// download; `None` if it is in use, and then it is tried again later.
pub async fn run<'a, M: RawMutex, T: TcpConnect + 'a, D: Dns, B: DerefMut<Target = Memory>>(
    line: &Line<M>,
    client: &mut Client<'a, T, D>,
    mut memory: impl FnMut() -> Option<B>,
) -> ! {
    // The present download, which goes on after a program had its turn.
    let mut held: Option<MapOrder> = None;
    // And that of a new HandOS, which goes before it.
    let mut update: Option<Order> = None;
    let mut connected = false;
    loop {
        let mut next = |s: &mut State| {
            if core::mem::take(&mut s.leave) {
                (s.at_work, held) = (false, None);
                // What it still wanted from the card would make its file anew.
                if let Ok(mut slip) = line.slip.try_lock() {
                    slip.ask = Ask::Nothing;
                }
            }
            if let Some(goes) = s.update_ends.take() {
                if let Some(Order { seek: Seek::Load(_), .. }) = update.take()
                    && let Ok(mut slip) = line.slip.try_lock()
                {
                    slip.ask = Ask::Nothing;
                }
                if let Some(file) = goes {
                    return Some(Next::Away(file));
                }
            }
            update = s.update.take().or(update.take());
            if let Some(o) = s.map.take() {
                (s.at_work, held) = (true, Some(o));
            }
            if let Web::Asked(n) = s.web {
                s.web = Web::Working(n);
                return Some(Next::Web(n));
            }
            if let Some((n, page)) = s.test.take() {
                return Some(Next::Test(n, page));
            }
            if let Some(o) = s.tile.take() {
                return Some(Next::Tile(o));
            }
            if let Some(o) = update {
                return Some(Next::Update(o));
            }
            if core::mem::take(&mut s.list) { Some(Next::List(s.list_of)) } else { held.map(Next::Map) }
        };
        let next = if connected {
            match select(line.wait(&mut next), Timer::after(IDLE)).await {
                Either::First(n) => n,
                Either::Second(()) => {
                    client.close().await;
                    connected = false;
                    continue;
                }
            }
        } else {
            line.wait(next).await
        };
        connected = true;
        match next {
            Next::Web(n) => {
                let gone = line.wait(|s| (s.web != Web::Working(n)).then_some(()));
                // In a block of its own, or its place is not used for anything else.
                let got = {
                    let browse = pin!(browse(line, client));
                    select(Apart(browse), gone).await
                };
                let got = match got {
                    Either::First(got) => Some(got),
                    Either::Second(()) => None,
                };
                line.with(|s| {
                    s.web = got.filter(|_| s.web == Web::Working(n)).map_or(Web::Free, |g| Web::Done(n, g));
                });
                line.news.signal(());
                if held.is_some() {
                    // Programs often ask for several things in a row.
                    _ = select(line.wait(is_asked), Timer::after(LINGER)).await;
                }
            }
            Next::Test(n, url) => {
                let verdict = {
                    let probe = Probe { url, page: b"" };
                    let check = pin!(portal::check(client, &probe));
                    Apart(check).await
                };
                line.with(|s| s.test_news = Some((n, verdict.map(|v| v == Verdict::Online))));
                line.news.signal(());
            }
            Next::Tile(o) => {
                let done = {
                    let tile = pin!(tile(line, client, &o));
                    Apart(tile).await
                };
                line.with(|s| s.tile_news = Some((o.serial, done)));
                line.news.signal(());
            }
            Next::Update(o) => {
                let first = |s: &mut State| is_asked(s).or((s.test.is_some() || s.tile.is_some()).then_some(()));
                if let Either::First(()) = select(seek(line, client, &o), stopped(line, update_left, first)).await {
                    update = None;
                }
            }
            Next::Away(file) => {
                // Without a card nobody does it, and nothing is lost by that.
                let mut card = Far { line, file };
                _ = select(Card::discard(&mut card), Timer::after(TURN)).await;
            }
            Next::List(server) => {
                // A slow server would hold up everything else for minutes.
                let done = {
                    let look = pin!(look(line, client, &server));
                    select(Apart(look), stopped(line, map_left, goes_first)).await
                };
                match done {
                    Either::First(()) => {}
                    // From the start again afterwards, unless another server
                    // was chosen meanwhile.
                    Either::Second(()) => line.with(|s| {
                        if !s.list {
                            (s.list, s.list_of) = (true, server);
                        }
                    }),
                }
            }
            Next::Map(o) => {
                match select(fetch(line, client, &mut memory, &o), stopped(line, map_left, goes_first)).await {
                    Either::First(done) => {
                        held = None;
                        line.with(|s| (s.at_work, s.ended) = (false, Some((o.serial, done))));
                        line.news.signal(());
                    }
                    // What was fetched is on the card, and it goes on there.
                    Either::Second(()) => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embassy_sync::blocking_mutex::raw::NoopRawMutex;

    /// The memory for an area is wanted for a code or a picture.
    #[test]
    fn an_area_leaves_and_comes_back_and_a_whole_map_stays() {
        for part in [true, false] {
            let line = Box::new(Line::<NoopRawMutex>::new());
            let mut d = Box::new(Downloads::new());
            (d.server, d.card, d.listed) = ("http://10.0.0.1".into(), true, Listed::Yes(0));
            d.sources[0] = Region::parse("5000 - planet.pmtiles");
            let from: Name = d.sources[0].unwrap().name.as_str().into();
            let (min, max) = (LatLon { lat: 0, lon: 0 }, LatLon { lat: 9, lon: 9 });
            let what = if part { What::Part { from, min, max, zooms: 5 } } else { What::Whole };
            let file = if part { "a.hmap".into() } else { from };
            d.jobs[0] = Some(Job { file, title: "A".into(), what, percent: 0, failed: None });
            // What the task does with it.
            let begins = |line: &Line<_>| line.with(|s| s.map.take().inspect(|_| s.at_work = true).is_some());
            let leaves =
                |line: &Line<_>| line.with(|s| core::mem::take(&mut s.leave).then(|| s.at_work = false).is_some());
            d.exchange(&line, true, 1000);
            assert!(begins(&line) && !leaves(&line));
            d.make_room(2000);
            d.exchange(&line, true, 2000);
            assert_eq!(leaves(&line), part);
            // Not a moment later, and not as something that failed.
            d.exchange(&line, true, 2000 + ROOM_MS - 1);
            assert!(!begins(&line));
            assert!(d.jobs[0].is_some_and(|j| j.failed.is_none()));
            d.exchange(&line, true, 2000 + ROOM_MS);
            assert_eq!(begins(&line), part);
        }
    }

    /// Not cut, and not left waiting for ever.
    #[test]
    fn what_can_never_be_sent_is_refused() {
        let line = Box::new(Line::<NoopRawMutex>::new());
        let text = "x".repeat(LONGEST - 1);
        assert!(line.ask(1, "https://a.org/", Some(&format!("{text}ä"))).is_err());
        assert!(line.ask(1, &format!("https://a.org/{}", "a".repeat(MAX)), None).is_err());
        assert_eq!(line.ask(1, "https://a.org/", Some(&format!("{text}x"))), Ok(true));
        assert_eq!(line.ask(2, "https://a.org/", None), Ok(false));
    }
}

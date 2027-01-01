//! Updates from a file on the card: it is found and described, and installed
//! after the owner has agreed. The file comes onto the card by hand, or from
//! the network ([`Updates`], and [`fetch`](crate::fetch) for the way there). What may be installed, and in which order, is
//! the matter of `hand-update`, which checks everything again at each step.
//!
//! An update may have two parts. The firmware comes first, and the device
//! restarts for its trial. The part for apps, Rune, follows from the same file
//! once the trial is passed; until then [`look`] offers the file again.

use crate::fetch::{self, Line, Order, Seek};
use crate::folder::below;
use core::cell::Cell;
use embassy_sync::blocking_mutex::raw::RawMutex;
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::Notice;
use hand_apps::services::{Age, Fresh, Offer, OldVersion, Shows, UpdateState};
use hand_apps::strings::Strings;
use hand_fs::{BlockDevice, DirEntry, File, OpenMode, Volume};
use hand_ui::Str;
use hand_update::{
    Ask, Check, Device, Done, Error, HEADER_LEN, Header, Kind, NOTES_MAX, Old, Plan, Poster, PublicKey, ROOM, SECTOR,
    Stamp, alike,
};

/// Where files for an update may lie: here, and beside all else in the root.
pub const FOLDER: &str = "/Updates";
/// How their names end.
const END: &str = ".hup";
/// More of them, and more entries of a folder, are not looked at: each costs a
/// check of a signature, and the folder may be anybody's.
const MOST: u32 = 16;
const ENTRIES: u32 = 4000;

/// The path of a file on the card.
pub type Path = Str<96>;

/// Why nothing was installed. What was there before still works.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failed {
    /// No such file, or the card failed.
    Card,
    /// The battery is low, or nobody knows how full it is.
    Battery,
    /// Rune is at work and does not end.
    Rune,
    Update(Error),
}

impl From<Error> for Failed {
    fn from(e: Error) -> Self {
        Self::Update(e)
    }
}

impl Failed {
    /// For the owner: a place in `Strings::update_failed`.
    fn place(self) -> usize {
        match self {
            Self::Card => 0,
            Self::Battery => 1,
            Self::Rune => 2,
            Self::Update(e) => match e {
                Error::Short | Error::Format | Error::Order | Error::Hash => 3,
                Error::Signature => 4,
                Error::Board => 5,
                Error::Size => 6,
                Error::Interface => 7,
                Error::Older | Error::Nothing => 8,
                Error::Setup | Error::Verify | Error::Flash => 9,
                Error::State => 10,
            },
        }
    }
}

/// What [`look`] found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Found {
    /// No file that could be one.
    Nothing,
    File(Offer, Path),
    /// There are only files that cannot be used, the first for this reason.
    Useless(Failed),
    /// None that is of use, but the part for apps of this version is still
    /// missing.
    Waits(Str<48>),
}

/// What an installation needs in memory.
pub struct Room([[u8; SECTOR]; 2]);

impl Room {
    pub const NEW: Self = Self([[0; SECTOR]; 2]);

    /// The same bytes for [`crate::care::format`], which never happens at the
    /// same time.
    pub fn sectors(&mut self) -> &mut [hand_fs::Sector] {
        self.0.as_flattened_mut().as_chunks_mut().0
    }

    /// The same for a backup.
    pub fn pieces(&mut self) -> &mut [[u8; SECTOR]; 2] {
        &mut self.0
    }

    /// For the start of a file with its two signatures, or a record of one.
    fn head(&mut self) -> &mut [u8] {
        const { assert!(ROOM <= 2 * SECTOR && HEADER_LEN <= ROOM) };
        self.0.as_flattened_mut()
    }
}

/// Goes through both folders for the newest file that is signed for this
/// device, and says what the owner may do with it. Changes nothing.
///
/// # Errors
/// Those of the flash, or that this firmware is on trial. What is wrong with a
/// file is in the answer.
pub async fn look<D: BlockDevice, F: NorFlash>(
    card: &mut Volume<'_, D>,
    flash: &mut F,
    device: &Device<'_>,
    e: &mut DirEntry,
    room: &mut Room,
) -> Result<Found, Failed> {
    let mut best: Option<(Header, u64, Path)> = None;
    let mut useless = None;
    let mut looked = 0;
    for folder in [FOLDER, ""] {
        let Ok(mut at) = card.open_dir(if folder.is_empty() { "/" } else { folder }).await else { continue };
        for _ in 0..ENTRIES {
            match card.read_dir(&mut at, e).await {
                Ok(true) => {}
                // A folder that is damaged from here on has shown what it has.
                Ok(false) | Err(_) => break,
            }
            let name = e.name();
            let ends = name.len().checked_sub(END.len()).and_then(|n| name.get(n..));
            if e.is_dir() || name.starts_with('.') || !ends.is_some_and(|x| x.eq_ignore_ascii_case(END)) {
                continue;
            }
            looked += 1;
            if looked > MOST {
                break;
            }
            // One that is too long for us would be cut off.
            let Some(path) = below(folder, name).map(|p| (Path::from(p.as_str()), p.len())) else { continue };
            if path.0.len() != path.1 {
                continue;
            }
            let head = &mut room.head()[..HEADER_LEN];
            let read = async {
                let mut f = card.open_entry(e).ok()?;
                let n = card.read_exact_or_eof(&mut f, head).await.ok()?;
                Some((n, f.size()))
            };
            let opened = match read.await {
                Some((n, size)) => {
                    Header::open(&head[..n], device.keys, device.board).map(|h| (h, size)).map_err(Failed::from)
                }
                None => Err(Failed::Card),
            };
            match opened {
                Ok((h, size)) => {
                    if best.as_ref().is_none_or(|b| b.0.build < h.build) {
                        best = Some((h, size, path.0));
                    }
                }
                Err(why) => useless = useless.or(Some(why)),
            }
        }
    }
    let offer = match &best {
        Some((h, size, path)) => match weigh(flash, device, h, *size, room).await {
            Ok(o) => return Ok(Found::File(o, *path)),
            Err(why @ Failed::Update(Error::State | Error::Flash | Error::Setup)) => return Err(why),
            Err(why) => Some(why),
        },
        None => useless,
    };
    if let Some(version) = waiting(flash, device, room).await {
        return Ok(Found::Waits(version));
    }
    Ok(offer.map_or(Found::Nothing, Found::Useless))
}

/// The version that runs and whose part for apps is still missing.
pub async fn waiting<F: NorFlash>(flash: &mut F, device: &Device<'_>, room: &mut Room) -> Option<Str<48>> {
    device.waiting(flash, room.head()).await.ok().flatten().map(|p| p.header().version().into())
}

/// What the owner is asked about this file.
async fn weigh<F: NorFlash>(
    flash: &mut F,
    device: &Device<'_>,
    h: &Header,
    size: u64,
    room: &mut Room,
) -> Result<Offer, Failed> {
    let (age, plan) = match device.plan(flash, h, Some(size), Ask::Newer, room.head()).await {
        Ok(p) => (Age::Newer, p),
        // Those are the owner's to decide.
        Err(e @ (Error::Older | Error::Nothing | Error::Interface)) => {
            let agreed = device.plan(flash, h, Some(size), Ask::OwnerAgreed(h.build), room.head()).await;
            let age = match e {
                Error::Older => Age::Older,
                Error::Nothing => Age::Same,
                _ => Age::Newer,
            };
            (age, agreed.map_err(|_| e)?)
        }
        Err(e) => return Err(e.into()),
    };
    let shows = match (plan.next(), plan.rune_follows()) {
        (Kind::Firmware, false) => Shows::System,
        (Kind::Firmware, true) => Shows::Both,
        // Of the build that runs, the rest is there.
        (Kind::Rune, _) => Shows::Apps,
    };
    let part = h.part(plan.next()).map_or(0, |p| p.len);
    Ok(Offer {
        version: h.version().into(),
        build: h.build,
        kb: part.div_ceil(1000),
        age,
        shows,
        apps_rest: plan.rune_rests(),
    })
}

/// How far an installation has come.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    /// The file is read once before anything is erased.
    Reads(u16),
    /// Per mille of writing.
    Writes(u16),
}

/// The start of the file, in [`Room::head`]. What comes after it is read next.
async fn begin<'r, D: BlockDevice>(
    card: &mut Volume<'_, D>,
    file: &mut File,
    room: &'r mut Room,
) -> Result<&'r [u8], Failed> {
    let head = &mut room.head()[..HEADER_LEN];
    file.set_position(0);
    let n = card.read_exact_or_eof(file, head).await.map_err(|_| Failed::Card)?;
    Ok(&head[..n])
}

/// Keeps the start of the file in the flash, so that its part for apps is not
/// forgotten.
async fn note<D: BlockDevice, F: NorFlash>(
    card: &mut Volume<'_, D>,
    flash: &mut F,
    device: &Device<'_>,
    file: &mut File,
    plan: &Plan,
    room: &mut Room,
) -> Result<(), Failed> {
    Ok(device.note(flash, plan, begin(card, file, room).await?).await?)
}

/// What is to be installed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Wish<'a> {
    pub path: &'a str,
    pub ask: Ask,
    /// The build that the owner was shown, if they were: no other one is
    /// installed, though it may be signed and newer too.
    pub only: Option<u32>,
}

/// Why it ended, and whether the part for apps is missing now.
pub type Broken = (Failed, bool);

/// Installs the part of the file that is next. Nothing is erased before the
/// signature was checked and the whole file read once. About two minutes for a
/// firmware; until the end a power cut leaves the device as it was. `rest`
/// stops Rune, and it cannot start before what it gives is dropped.
///
/// # Errors
/// The old version is there and works, but for one case: Rune's own part was
/// being written. Then apps do not start until [`install`] has worked, and
/// everything else does.
pub async fn install<D: BlockDevice, F: NorFlash, R>(
    card: &mut Volume<'_, D>,
    flash: &mut F,
    device: &Device<'_>,
    wish: Wish<'_>,
    room: &mut Room,
    rest: impl AsyncFnOnce() -> Option<R>,
    tell: impl FnMut(Step),
) -> Result<Done, Broken> {
    match put(card, flash, device, wish, room, rest, tell).await {
        Ok(done) => Ok(done),
        Err(why) => Err((why, waiting(flash, device, room).await.is_some())),
    }
}

async fn put<D: BlockDevice, F: NorFlash, R>(
    card: &mut Volume<'_, D>,
    flash: &mut F,
    device: &Device<'_>,
    wish: Wish<'_>,
    room: &mut Room,
    rest: impl AsyncFnOnce() -> Option<R>,
    mut tell: impl FnMut(Step),
) -> Result<Done, Failed> {
    let mut file = card.open(wish.path, OpenMode::Read).await.map_err(|_| Failed::Card)?;
    let header = Header::open(begin(card, &mut file, room).await?, device.keys, device.board)?;
    let plan: Plan = device.plan(flash, &header, Some(file.size()), wish.ask, room.head()).await?;
    if wish.only.is_some_and(|b| b != plan.header().build) {
        return Err(Failed::Card);
    }
    let mut check = Check::new(*plan.header());
    let len = u64::from(plan.header().image_len).max(1);
    let mut read = 0;
    loop {
        let n = card.read_exact_or_eof(&mut file, room.head()).await.map_err(|_| Failed::Card)?;
        if n == 0 {
            break;
        }
        check.add(&room.head()[..n])?;
        read += n as u64;
        tell(Step::Reads((read * 1000 / len).min(1000) as u16));
    }
    check.end()?;

    // From here to the end no Rune can start.
    let _rest = if plan.next() == Kind::Rune { Some(rest().await.ok_or(Failed::Rune)?) } else { None };
    if plan.next() == Kind::Rune {
        note(card, flash, device, &mut file, &plan, room).await?;
    }
    let Room([piece, sector]) = room;
    let mut installer = device.installer(flash, &plan, sector).await?;
    while installer.received() < plan.header().image_len {
        let at = installer.received();
        file.set_position(HEADER_LEN as u64 + u64::from(at));
        let n = card.read_exact_or_eof(&mut file, piece).await.map_err(|_| Failed::Card)?;
        if n == 0 {
            return Err(Error::Short.into());
        }
        installer.write(flash, at, &piece[..n]).await?;
        tell(Step::Writes(installer.permille()));
    }
    let part = loop {
        if let Some(part) = installer.verify(flash).await? {
            break part;
        }
        tell(Step::Writes(installer.permille()));
    };
    if plan.rune_follows() {
        note(card, flash, device, &mut file, &plan, room).await?;
    }
    Ok(device.finish(flash, &part, room.head()).await?)
}

/// The firmware that can be gone back to. Reads some 5 MB.
pub async fn old<F: NorFlash>(flash: &mut F, device: &Device<'_>, room: &mut Room) -> Option<Old> {
    device.old(flash, room.head()).await.ok().flatten()
}

/// Selects it for the next start, where it is on trial.
///
/// # Errors
/// It is not there any longer, or the flash failed. This version stays.
pub async fn go_back<F: NorFlash>(
    flash: &mut F,
    device: &Device<'_>,
    old: &Old,
    room: &mut Room,
) -> Result<Done, Broken> {
    device.go_back(flash, old, room.head()).await.map_err(|e| (e.into(), false))
}

// -- for the screens ----------------------------------------------------------

/// Work for whoever has the card and the flash.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Errand {
    /// [`waiting`].
    Waits,
    /// [`look`].
    Look,
    /// [`install`]: this file, of this build.
    Install(Path, Ask, u32),
    /// [`old`].
    Old,
    /// [`go_back`].
    GoBack(Old),
}

/// Whom this firmware trusts, what it is itself, and where it may ask for a
/// newer one.
#[derive(Clone, Copy, Debug)]
pub struct Trust {
    /// Without one there is nothing that it could install, and it does not
    /// even look.
    pub keys: &'static [PublicKey],
    pub board: u32,
    pub stamp: Stamp,
    /// The folder with the posters, with a slash at the end. Empty: nowhere.
    pub from: &'static str,
}

impl Trust {
    /// Nobody.
    pub const NONE: Self = Self { keys: &[], board: 0, stamp: Stamp { build: 0, interface: 0 }, from: "" };

    fn is_online(&self) -> bool {
        !self.keys.is_empty() && !self.from.is_empty()
    }
}

/// The posters: of the newest release, and of the newest of all, which may be
/// an early one. Whoever publishes keeps both.
const POSTERS: [&str; 2] = ["stable.hpo", "early.hpo"];

/// From the start to the first look by itself, and from one to the next; and
/// if it did not work.
const FIRST_MS: u64 = 2 * 60_000;
const DAY_MS: u64 = 24 * 60 * 60_000;
const SOON_MS: u64 = 60 * 60_000;
/// Between two tries of a download: this, and twice as long each time.
const PAUSE_MS: u64 = 5_000;
const PAUSE_MAX_MS: u64 = 5 * 60_000;

/// What is wanted from the network.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Phase {
    #[default]
    Rest,
    /// Not before this moment.
    Wanted(Seek, u64),
    Sent(Seek),
}

/// How things are with the network, for [`Updates::exchange`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Net {
    /// Why it cannot be used.
    pub offline: Option<&'static str>,
    /// The owner wants it to look by itself.
    pub by_itself: bool,
    /// And early versions too.
    pub early: bool,
}

/// What the page of the updates shows, and what it wishes for.
pub struct Updates {
    trust: Trust,
    state: UpdateState,
    path: Path,
    errand: Option<Errand>,
    /// What is on the card, and whether the network was asked or why not,
    /// while the other one is still out.
    card: Option<Result<Found, Failed>>,
    asked: Option<Result<(), &'static str>>,
    phase: Phase,
    /// Of the last order.
    serial: u32,
    tries: u32,
    /// The newest release that the network has told of.
    poster: Option<Poster>,
    notes: Str<NOTES_MAX>,
    /// Nobody has asked for the look that is out.
    is_quiet: bool,
    /// The task has an order, as far as we know.
    is_out: bool,
    /// The download of this one is given up.
    gives_up: Option<Poster>,
    /// When it looks by itself.
    next: u64,
    /// When [`Updates::exchange`] has something to do next.
    due: Option<u64>,
    /// The owner was told of this build.
    told: u32,
    notice: Option<Notice>,
    /// The part for apps is missing.
    waits: bool,
    /// `None` until it was looked for.
    old: Option<Option<Old>>,
    wants_old: Cell<bool>,
}

impl Updates {
    #[must_use]
    pub fn new(trust: Trust) -> Self {
        Self {
            state: if trust.keys.is_empty() { UpdateState::NoKey } else { UpdateState::Rest },
            trust,
            path: Path::new(),
            errand: None,
            card: None,
            asked: None,
            phase: Phase::Rest,
            serial: 0,
            tries: 0,
            poster: None,
            notes: Str::new(),
            is_quiet: false,
            is_out: false,
            gives_up: None,
            next: FIRST_MS,
            due: None,
            told: 0,
            notice: None,
            waits: false,
            old: None,
            wants_old: Cell::new(false),
        }
    }

    #[must_use]
    pub fn state(&self) -> UpdateState {
        self.state
    }

    /// Whether it can ask the network at all.
    #[must_use]
    pub fn looks_online(&self) -> bool {
        self.trust.is_online()
    }

    pub(crate) fn notes(&self) -> &str {
        &self.notes
    }

    /// Something is being written: nobody may take the card, or restart.
    #[must_use]
    pub fn is_at_work(&self) -> bool {
        matches!(self.state, UpdateState::Installing(..))
    }

    /// Whether [`Updates::take_errand`] has one.
    #[must_use]
    pub fn wants(&self) -> bool {
        self.errand.is_some() || self.wants_old.get()
    }

    /// Milliseconds since the start: when the next try is.
    #[must_use]
    pub fn due(&self) -> Option<u64> {
        self.due
    }

    pub fn take_errand(&mut self) -> Option<Errand> {
        let old = || self.wants_old.take().then_some(Errand::Old);
        self.errand.take().or_else(old)
    }

    /// What the owner should hear of though they did not ask.
    pub fn take_notice(&mut self) -> Option<Notice> {
        self.notice.take()
    }

    /// Another card, or none. What became of the last file is still worth to
    /// be read, and an installation says itself how it ended.
    pub(crate) fn set_card(&mut self) {
        use UpdateState::{Found, Loading, Looking, Newest, Nothing, Unreached};
        if matches!(self.state, Looking | Nothing | Newest | Unreached(_) | Found(_) | Loading(..)) {
            self.rest();
        }
    }

    /// Nothing is looked for any more, and nothing loaded.
    fn rest(&mut self) {
        (self.state, self.errand) = (UpdateState::Rest, None);
        (self.card, self.asked, self.phase) = (None, None, Phase::Rest);
    }

    /// Once after a start, when the trial is over: is a part still missing?
    pub fn begin(&mut self) {
        if self.state == UpdateState::Rest {
            self.errand = Some(Errand::Waits);
        }
    }

    /// The answer. What there is to say about it.
    pub fn waits(&mut self, version: Option<Str<48>>, s: &'static Strings) -> Option<Notice> {
        self.waits = version.is_some();
        let v = version.filter(|_| self.state == UpdateState::Rest)?;
        self.state = UpdateState::AppsWait(v);
        Some(Notice::Told(s.update_reminds))
    }

    pub(crate) fn look(&mut self) {
        use UpdateState::{Loading, Looking, NoKey, Restart};
        if !self.is_at_work() && !matches!(self.state, NoKey | Restart(_) | Looking | Loading(..)) {
            self.rest();
            (self.state, self.errand) = (Looking, Some(Errand::Look));
            if self.trust.is_online() {
                (self.phase, self.is_quiet) = (Phase::Wanted(Seek::Look, 0), false);
            } else {
                self.asked = Some(Ok(()));
            }
        }
    }

    /// The owner has agreed to the file that is shown, and to no other.
    pub(crate) fn install(&mut self, build: u32) {
        if let UpdateState::Found(o) = self.state
            && o.build == build
        {
            let ask = if o.age == Age::Newer && !o.apps_rest { Ask::Newer } else { Ask::OwnerAgreed(build) };
            (self.state, self.errand) = (UpdateState::Installing(o, 0), Some(Errand::Install(self.path, ask, build)));
            // It is written over, and after a failure there may be none.
            (self.old, self.phase) = (Some(None), Phase::Rest);
        }
    }

    // -- back to the version before -------------------------------------------

    pub(crate) fn old_version(&self) -> Option<OldVersion> {
        if self.state == UpdateState::NoKey {
            return None;
        }
        let Some(old) = self.old else {
            self.wants_old.set(true);
            return None;
        };
        let old = old?;
        let apps_rest = !alike(old.stamp.interface, self.trust.stamp.interface);
        Some(OldVersion { version: old.version().into(), apps_rest })
    }

    pub fn set_old(&mut self, old: Option<Old>) {
        self.old = Some(old);
    }

    /// The owner has agreed.
    pub(crate) fn go_back(&mut self) {
        use UpdateState::{Installing, NoKey, Restart};
        if let Some(Some(old)) = self.old
            && !matches!(self.state, NoKey | Installing(..) | Restart(_))
        {
            self.rest();
            let o = Offer { version: old.version().into(), build: old.stamp.build, ..Offer::default() };
            (self.state, self.errand) = (Installing(o, 0), Some(Errand::GoBack(old)));
        }
    }

    // -- the card -------------------------------------------------------------

    pub fn found(&mut self, r: Result<Found, Failed>, s: &Strings) {
        if self.state == UpdateState::Looking {
            self.card = Some(r);
            self.conclude(s);
        }
    }

    /// What the card and the network say together.
    fn conclude(&mut self, s: &Strings) {
        let (Some(card), Some(asked)) = (self.card, self.asked) else { return };
        (self.card, self.asked) = (None, None);
        if let Ok(Found::Waits(_)) = card {
            self.waits = true;
        }
        let news = self.news();
        let is_newer = |o: &Offer| o.age == Age::Newer || o.shows == Shows::Apps;
        self.state = match card {
            Ok(Found::File(o, path)) if is_newer(&o) && news.is_none_or(|p| p.build <= o.build) => {
                self.path = path;
                UpdateState::Found(o)
            }
            _ if let Some(p) = news => UpdateState::Online(fresh(&p)),
            // The file of this version stays on the card after an update.
            Ok(Found::File(o, _)) if o.age == Age::Same && self.looks_online() && asked.is_ok() => UpdateState::Newest,
            Ok(Found::File(o, path)) => {
                self.path = path;
                UpdateState::Found(o)
            }
            Ok(Found::Waits(version)) => UpdateState::AppsWait(version),
            // There may be no card at all, and then the network is enough.
            Ok(Found::Nothing) | Err(Failed::Card) if self.looks_online() => match asked {
                Ok(()) => UpdateState::Newest,
                Err(why) => UpdateState::Unreached(why),
            },
            Ok(Found::Nothing) => UpdateState::Nothing,
            Ok(Found::Useless(why)) | Err(why) => UpdateState::Failed(s.update_failed[why.place()], false),
        };
    }

    // -- the network ----------------------------------------------------------

    /// The release on the network, if this device could use it.
    fn news(&self) -> Option<Poster> {
        let own = self.trust.stamp.build;
        self.poster.filter(|p| p.build > own || p.build == own && self.waits)
    }

    /// The version that is shown comes onto the card.
    pub(crate) fn load(&mut self) {
        if let (UpdateState::Online(f), Some(p)) = (self.state, self.poster) {
            (self.state, self.phase, self.tries) = (UpdateState::Loading(f, 0), Phase::Wanted(Seek::Load(p), 0), 0);
        }
    }

    pub(crate) fn stop(&mut self) {
        if let UpdateState::Loading(..) = self.state {
            self.rest();
            self.gives_up = self.poster;
        }
    }

    /// Carries what is wanted to the task on the network, and its answers
    /// back. True if there is something else to see.
    pub(crate) fn exchange<M: RawMutex>(&mut self, line: &Line<M>, net: Net, ms: u64, s: &'static Strings) -> bool {
        if !self.trust.is_online() {
            return false;
        }
        let before = self.state;
        if let Some((serial, heard)) = line.take_heard()
            && serial == self.serial
            && let Phase::Sent(seek) = self.phase
        {
            self.is_out = matches!(heard, fetch::Heard::Went(_));
            self.hear(heard, seek, ms, s);
        }
        if net.by_itself && self.phase == Phase::Rest && ms >= self.next && net.offline.is_none() && self.may_look() {
            (self.phase, self.is_quiet) = (Phase::Wanted(Seek::Look, 0), true);
        }
        match (self.phase, net.offline) {
            (Phase::Wanted(Seek::Look, _) | Phase::Sent(Seek::Look), Some(why)) => self.looked(Err(why), ms, s),
            // It goes on when the network is back.
            (Phase::Sent(seek), Some(_)) => self.phase = Phase::Wanted(seek, 0),
            _ => {}
        }
        // Whatever the task is still at, nobody waits for it.
        let goes = self.gives_up.take();
        if goes.is_some() || self.is_out && !matches!(self.phase, Phase::Sent(_)) {
            line.leave(goes.as_ref());
            self.is_out = false;
        }
        if let Phase::Wanted(seek, from) = self.phase
            && net.offline.is_none()
            && ms >= from
        {
            self.serial = self.serial.wrapping_add(1);
            (self.phase, self.is_out) = (Phase::Sent(seek), true);
            let url = hand_ui::text!("{}{}", self.trust.from, POSTERS[usize::from(net.early)]);
            let Trust { keys, board, .. } = self.trust;
            line.order(Order { serial: self.serial, url, keys, board, seek });
        }
        self.due = match self.phase {
            _ if net.offline.is_some() => None,
            Phase::Wanted(_, from) => Some(from),
            Phase::Rest if net.by_itself && self.may_look() => Some(self.next),
            _ => None,
        };
        self.state != before
    }

    /// Nothing is shown now that a look by itself would take away.
    fn may_look(&self) -> bool {
        use UpdateState::{Newest, Nothing, Rest, Unreached};
        matches!(self.state, Rest | Nothing | Newest | Unreached(_))
    }

    fn hear(&mut self, heard: fetch::Heard, seek: Seek, ms: u64, s: &'static Strings) {
        match heard {
            fetch::Heard::Poster(p, notes) => {
                (self.poster, self.notes) = (Some(p), notes);
                self.looked(Ok(()), ms, s);
            }
            fetch::Heard::Went(permille) => {
                if let UpdateState::Loading(_, n) = &mut self.state {
                    // It went on: the next break is a first one.
                    (*n, self.tries) = (permille, 0);
                }
            }
            fetch::Heard::Whole => {
                // From here on it is a file on the card like any other.
                self.rest();
                (self.state, self.errand, self.asked) = (UpdateState::Looking, Some(Errand::Look), Some(Ok(())));
                self.poster = None;
            }
            fetch::Heard::Failed(e) if seek == Seek::Look => self.looked(Err(reason(e, s)), ms, s),
            fetch::Heard::Failed(e) if e.passes() => {
                let pause = (PAUSE_MS << self.tries.min(8)).min(PAUSE_MAX_MS);
                (self.phase, self.tries) = (Phase::Wanted(seek, ms + pause), self.tries + 1);
            }
            fetch::Heard::Failed(e) => {
                self.rest();
                self.state = UpdateState::Failed(reason(e, s), self.waits);
            }
        }
    }

    /// The network was asked.
    fn looked(&mut self, r: Result<(), &'static str>, ms: u64, s: &'static Strings) {
        self.phase = Phase::Rest;
        self.next = ms + if r.is_ok() { DAY_MS } else { SOON_MS };
        if !core::mem::take(&mut self.is_quiet) {
            self.asked = Some(r);
            return self.conclude(s);
        }
        if let Some(p) = self.news().filter(|_| r.is_ok() && self.may_look()) {
            self.state = UpdateState::Online(fresh(&p));
            if self.told != p.build {
                (self.told, self.notice) = (p.build, Some(Notice::Told(s.update_is_new)));
            }
        }
    }

    // -- an installation ------------------------------------------------------

    /// True if there is something new to see.
    pub fn goes_on(&mut self, step: Step) -> bool {
        let UpdateState::Installing(_, shown) = &mut self.state else { return false };
        // The first reading takes some seconds, the rest two minutes.
        let now = match step {
            Step::Reads(n) => n.min(1000) / 20,
            Step::Writes(n) => 50 + (u32::from(n.min(1000)) * 950 / 1000) as u16,
        };
        let new = now / 10 != *shown / 10;
        *shown = now;
        new
    }

    /// The installation is over.
    pub fn ended(&mut self, r: Result<Done, Broken>, s: &Strings) {
        let UpdateState::Installing(o, _) = self.state else { return };
        self.state = match r {
            Ok(Done::Restart) => UpdateState::Restart(o.version),
            Ok(Done::Rune) => {
                self.waits = false;
                UpdateState::Done(o.version)
            }
            Err((why, apps_wait)) => {
                (self.waits, self.old) = (apps_wait, None);
                UpdateState::Failed(s.update_failed[why.place()], apps_wait)
            }
        };
    }
}

fn fresh(p: &Poster) -> Fresh {
    Fresh { version: p.version().into(), kb: p.file_len.div_ceil(1000).try_into().unwrap_or(u32::MAX) }
}

/// Why the network had no answer that can be used.
fn reason(e: hand_net::Error, s: &Strings) -> &'static str {
    match e {
        hand_net::Error::Update(e) => s.update_failed[Failed::Update(e).place()],
        e => fetch::reason(e, s),
    }
}

//! Updates from a file on the card: it is found and described, and installed
//! after the owner has agreed. What may be installed, and in which order, is
//! the matter of `hand-update`, which checks everything again at each step.
//!
//! An update may have two parts. The firmware comes first, and the device
//! restarts for its trial. The part for apps, Rune, follows from the same file
//! once the trial is passed; until then [`look`] offers the file again.

use crate::folder::below;
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::Notice;
use hand_apps::services::{Age, Offer, Shows, UpdateState};
use hand_apps::strings::Strings;
use hand_fs::{BlockDevice, DirEntry, File, OpenMode, Volume};
use hand_ui::Str;
use hand_update::{Ask, Check, Device, Done, Error, HEADER_LEN, Header, Kind, Plan, ROOM, SECTOR};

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
}

/// What the page of the updates shows, and what it wishes for.
pub struct Updates {
    state: UpdateState,
    path: Path,
    errand: Option<Errand>,
}

impl Updates {
    /// `has_key`: whether this build trusts any key. Without one there is
    /// nothing that it could install, and it does not even look.
    #[must_use]
    pub fn new(has_key: bool) -> Self {
        let state = if has_key { UpdateState::Rest } else { UpdateState::NoKey };
        Self { state, path: Path::new(), errand: None }
    }

    #[must_use]
    pub fn state(&self) -> UpdateState {
        self.state
    }

    /// Something is being written: nobody may take the card, or restart.
    #[must_use]
    pub fn is_at_work(&self) -> bool {
        matches!(self.state, UpdateState::Installing(..))
    }

    /// Whether [`Updates::take_errand`] has one.
    #[must_use]
    pub fn wants(&self) -> bool {
        self.errand.is_some()
    }

    pub fn take_errand(&mut self) -> Option<Errand> {
        self.errand.take()
    }

    /// Another card, or none. What became of the last file is still worth to
    /// be read, and an installation says itself how it ended.
    pub(crate) fn set_card(&mut self) {
        if matches!(self.state, UpdateState::Looking | UpdateState::Nothing | UpdateState::Found(_)) {
            (self.state, self.errand) = (UpdateState::Rest, None);
        }
    }

    /// Once after a start, when the trial is over: is a part still missing?
    pub fn begin(&mut self) {
        if self.state == UpdateState::Rest {
            self.errand = Some(Errand::Waits);
        }
    }

    /// The answer. What there is to say about it.
    pub fn waits(&mut self, version: Option<Str<48>>, s: &'static Strings) -> Option<Notice> {
        let v = version.filter(|_| self.state == UpdateState::Rest)?;
        self.state = UpdateState::AppsWait(v);
        Some(Notice::Told(s.update_reminds))
    }

    pub(crate) fn look(&mut self) {
        if !self.is_at_work() && !matches!(self.state, UpdateState::NoKey | UpdateState::Restart(_)) {
            (self.state, self.errand) = (UpdateState::Looking, Some(Errand::Look));
        }
    }

    /// The owner has agreed to the file that is shown, and to no other.
    pub(crate) fn install(&mut self, build: u32) {
        if let UpdateState::Found(o) = self.state
            && o.build == build
        {
            let ask = if o.age == Age::Newer && !o.apps_rest { Ask::Newer } else { Ask::OwnerAgreed(build) };
            (self.state, self.errand) = (UpdateState::Installing(o, 0), Some(Errand::Install(self.path, ask, build)));
        }
    }

    pub fn found(&mut self, r: Result<Found, Failed>, s: &Strings) {
        self.state = match r {
            Ok(Found::Nothing) => UpdateState::Nothing,
            Ok(Found::File(o, path)) => {
                self.path = path;
                UpdateState::Found(o)
            }
            Ok(Found::Waits(version)) => UpdateState::AppsWait(version),
            Ok(Found::Useless(why)) | Err(why) => UpdateState::Failed(s.update_failed[why.place()], false),
        };
    }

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
            Ok(Done::Rune) => UpdateState::Done(o.version),
            Err((why, apps_wait)) => UpdateState::Failed(s.update_failed[why.place()], apps_wait),
        };
    }
}

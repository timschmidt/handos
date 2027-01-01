//! What stands behind the shell in the simulator, and the time it lives in.
//!
//! Two things can: [`Fake`], which holds the design packet's invented data in
//! memory, and [`Real`], the services of `hand-system` over a file that
//! behaves like the device's flash.

use crate::boards::Boards;
use crate::card::Card;
use crate::flash::Flash;
use crate::jukebox::Jukebox;
use crate::languages;
use crate::local::{Local, Start};
use crate::neighbours::{Neighbours, TIMING};
use crate::net::Fetcher;
use crate::rune::Engine;
use crate::ssh::Carrier;
use crate::sync::Dock;
use crate::usb::{self, Lending};
use crate::village::HERE;
use crate::wifi::Wifi;
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex as Raw, NoopRawMutex};
use embedded_storage_async::nor_flash::ReadNorFlash as _;
use hand_apps::fake::Fake;
use hand_apps::fake::rune::Far;
use hand_apps::scenes::Stage;
use hand_apps::services::{
    Books, DateTime, Fix, Health, Host, HostState, LatLon, Link, Maps as _, Moment, Pref, Programs as _, Radio,
    Request, SESSIONS, Satellite, Settings as _, System,
};
use hand_apps::{Id, Notice, zones};
use hand_fs::host::{HostError, block_on};
use hand_fs::{DirEntry, OpenMode, Volume};
use hand_music::Loan;
use hand_pim::store::{Error, Work as StoreWork};
use hand_pim::zone::{Zone, ZoneRule};
use hand_recorder::fake::{FakeAdc, Signal};
use hand_system::backup::restore::{self, Resumed};
use hand_system::backup::{self, Backups, Book, Memory, Part, Room, id};
use hand_system::bare::{Bare, Rest};
use hand_system::care;
use hand_system::dictaphone::{Dictaphone, Ended, Order, ROOM, Takes, Tape};
use hand_system::doze::{self, Next, Reasons, Rules};
use hand_system::exchange;
use hand_system::folder::{Folder, Rows};
use hand_system::gallery::{Darkroom, Gallery, Roll};
use hand_system::games::{self, Saves};
use hand_system::joined::Kept;
use hand_system::keeper::{self, Keeper, Safe};
use hand_system::kept;
use hand_system::keyboards::{self, Stroke};
use hand_system::lend;
use hand_system::listing::{SLOTS, Slot};
use hand_system::map::{Done, Easel, Files, Job, Map, OnCard, Painter, Pictures, ReadFailed, Shelf, Source};
use hand_system::organiser::{Full, Organiser};
use hand_system::put::{self, Cards, Held};
use hand_system::reader::{Desk, Reader};
use hand_system::remote::{Paper, Remote, Session, Wish};
use hand_system::rune::{self, Arrival};
use hand_system::talk::{self, Bag, Letters, Mail, Talk};
use hand_system::updates::{self, Trust, Updates};
use hand_system::{Joined, Work, ssh, tiles, wall};
use hand_ui::Str;
use hand_update::Device;
use hand_vault::Block;
use hand_vault::kdf::Cost;
#[cfg(not(target_family = "wasm"))]
use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::sync::atomic::AtomicU32;

/// The services of `hand-system`, and invented data for what they do not
/// cover yet.
pub type Real<R = Fake> = Joined<'static, Flash, R>;

/// The same with nothing invented: [`Bare`], which the device has too, for the
/// rest. The time is the owner's to set, and the outside world is quiet.
pub type Unit = Real<Bare>;

/// The size of the organiser's partition on the device.
pub const STORE: usize = 5 << 20;
/// The store here is larger than on the device, and so is this.
pub const SLOT: usize = STORE + (2 << 20);

/// The partitions of the device.
#[derive(Clone)]
pub struct Disk {
    pub store: Flash,
    pub messages: Flash,
    pub lock: Flash,
    pub settings: Flash,
    pub hosts: Flash,
    pub games: Flash,
    pub keyboards: Flash,
    pub networks: Flash,
    /// The slot of the other firmware, in which a backup waits for the start.
    /// Without room there, there are no backups.
    pub slot: Flash,
    /// The battery's last week.
    pub past: Flash,
    /// The picture on the lock page.
    pub wall: Flash,
}

impl Default for Disk {
    fn default() -> Self {
        Self::new()
    }
}

impl Disk {
    /// Erased flash in memory.
    #[must_use]
    pub fn new() -> Self {
        let small = || Flash::new(kept::SIZE);
        Self {
            store: Flash::new(STORE),
            messages: Flash::new(talk::SIZE),
            lock: Flash::new(keeper::LOCK),
            settings: small(),
            hosts: small(),
            games: Flash::new(games::SIZE),
            keyboards: small(),
            networks: small(),
            slot: Flash::new(SLOT),
            past: small(),
            wall: Flash::new(wall::SIZE),
        }
    }

    /// What a backup has of it.
    fn parts(&self) -> [Part<Flash>; 7] {
        [
            (id::RECORDS, &self.store),
            (id::MESSAGES, &self.messages),
            (id::SETTINGS, &self.settings),
            (id::HOSTS, &self.hosts),
            (id::NETWORKS, &self.networks),
            (id::GAMES, &self.games),
            (id::KEYBOARDS, &self.keyboards),
        ]
        .map(|(id, f)| Part { id, flash: f.clone() })
    }

    /// The store in this file, and the others in files beside it, with
    /// `-messages`, `-lock`, `-settings`, `-hosts`, `-games`, `-keyboards`,
    /// `-networks`, `-slot`, `-past` and `-wall` behind its name.
    ///
    /// # Errors
    /// Those of the files.
    pub fn open(path: &Path) -> io::Result<Self> {
        let beside = |end: &str, size| {
            let mut name = path.as_os_str().to_owned();
            name.push(end);
            Flash::open(Path::new(&name), size)
        };
        Ok(Self {
            store: beside("", STORE)?,
            messages: beside("-messages", talk::SIZE)?,
            lock: beside("-lock", keeper::LOCK)?,
            settings: beside("-settings", kept::SIZE)?,
            hosts: beside("-hosts", kept::SIZE)?,
            games: beside("-games", games::SIZE)?,
            keyboards: beside("-keyboards", kept::SIZE)?,
            networks: beside("-networks", kept::SIZE)?,
            slot: beside("-slot", SLOT)?,
            past: beside("-past", kept::SIZE)?,
            wall: beside("-wall", wall::SIZE)?,
        })
    }
}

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

const TALK: Signal = Signal::Bursts { hz: 180, amp: 9000, on_ms: 1300, off_ms: 700 };

#[cfg(not(target_family = "wasm"))]
const NO_SSH: &str = "The simulator was started without --ssh";
#[cfg(target_family = "wasm")]
const NO_SSH: &str = "A browser cannot reach hosts";

/// Pieces of card work in one go.
const CARD_STEPS: usize = 20;

/// Map files for the painter: some in memory, and behind them the card's.
#[derive(Default)]
struct Maps {
    own: Vec<Vec<u8>>,
    files: Files,
}

struct Shown<'a> {
    own: &'a [Vec<u8>],
    card: Option<OnCard<'a, &'a mut Volume<'static, Card>>>,
}

impl Maps {
    fn with<'a>(&'a mut self, card: Option<&'a mut Volume<'static, Card>>) -> Shown<'a> {
        Shown { own: &self.own, card: card.map(|c| self.files.on(c)) }
    }
}

impl Source for Shown<'_> {
    fn size(&self, map: usize) -> Option<u64> {
        match map.checked_sub(self.own.len()) {
            None => Some(self.own[map].len() as u64),
            Some(i) => self.card.as_ref()?.size(i),
        }
    }
    fn file(&self, map: usize) -> &str {
        map.checked_sub(self.own.len()).and_then(|i| Some(self.card.as_ref()?.file(i))).unwrap_or("")
    }
    async fn read(&mut self, map: usize, at: u32, buf: &mut [u8]) -> Result<usize, ReadFailed> {
        if let Some(i) = map.checked_sub(self.own.len()) {
            return self.card.as_mut().ok_or(ReadFailed)?.read(i, at, buf).await;
        }
        let m = &self.own[map];
        let rest = m.get(at as usize..).unwrap_or(&[]);
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        Ok(n)
    }
}

/// The card, if there is one.
struct Perhaps<'a>(Option<&'a mut Volume<'static, Card>>);

impl Cards for Perhaps<'_> {
    type Device = Card;
    async fn with<T>(
        &mut self,
        f: impl AsyncFnOnce(&mut Volume<'_, Card>) -> Result<T, put::Failed>,
    ) -> Result<T, put::Failed> {
        f(self.0.as_deref_mut().ok_or(put::Failed::NoCard)?).await
    }
}

/// What works beside the screens of [`Real`].
pub struct Helpers {
    painter: Box<Painter>,
    easel: Box<Easel>,
    maps: Maps,
    card: Option<Volume<'static, Card>>,
    /// For the backups.
    disk: Disk,
    book: &'static Book,
    /// A backup waits for the next start, which has to come now: the services
    /// have to be made anew, from the same disk and card.
    pub restarts: bool,
    /// The flash for updates, if they are wanted.
    chip: Option<Chip>,
    /// What there is to say about them.
    told: Option<Notice>,
    /// In the slot, but the owner has ejected it.
    ejected: Option<Card>,
    /// In the slot, but there is no file system on it.
    unreadable: Option<Card>,
    /// With a computer, by USB.
    lent: Option<Lending>,
    /// What the computer does with it, the next time. Without this it looks at it.
    pub computer: Option<usb::User>,
    darkroom: &'static mut Darkroom,
    /// Of the import and export. On the device it is borrowed while they run.
    records: &'static mut exchange::Memory,
    tape: Tape<'static>,
    /// On the device the recorder works in memory of the player's. Here it only takes its turn.
    loan: Option<Loan<'static, Raw>>,
    /// Somebody who talks with pauses.
    microphone: FakeAdc,
    /// Until when it was heard, in milliseconds.
    heard: u64,
    second: i64,
    /// The player.
    pub jukebox: Jukebox,
    pub air: Neighbours,
    /// There is no radio for a mesh, so nobody is heard.
    pub is_alone: bool,
    /// When we last told the others that we are here.
    introduced: Option<i64>,
    /// What is behind the host that needs no network, if one is wanted.
    program: Option<Start>,
    shells: [Option<Box<dyn Local>>; SESSIONS],
    /// SSH, if that is wanted.
    ssh: Option<Carrier>,
    /// Without it, for the shell of the device.
    lines: [Box<ssh::Line<NoopRawMutex>>; SESSIONS],
    /// Downloads, if they are wanted.
    net: Option<Fetcher>,
    /// A pretended Wi-Fi, for the terminal. It takes the place of the PC's net.
    pub wifi: Option<Wifi>,
    /// The sync, if it is wanted.
    pub dock: Option<Dock>,
    /// The picture that says "One moment…" was drawn.
    moment: bool,
    /// Plays the part of Rune while there is no real one.
    invented: Option<&'static mut Far>,
}

/// The flash that holds HandOS and Rune, and the version that runs from it.
pub struct Chip {
    pub flash: Flash,
    /// There is no key but those that a test brings.
    pub device: Device<'static>,
    /// Where it may ask for new versions, if anywhere.
    pub from: &'static str,
    /// Rune does not end.
    pub rune_stays: bool,
}

impl Helpers {
    /// The device can install updates into this from here on, as after a
    /// start.
    pub fn use_chip(&mut self, sys: &mut Real<impl Outside>, chip: Chip) {
        let Device { keys, board, stamp, .. } = chip.device;
        sys.updates = Updates::new(Trust { keys, board, stamp, from: chip.from });
        sys.updates.begin();
        self.chip = Some(chip);
    }

    /// What became of it.
    pub fn take_chip(&mut self) -> Option<Chip> {
        self.chip.take()
    }

    fn update(&mut self, sys: &mut Real<impl Outside>, errand: updates::Errand) -> Option<Notice> {
        let Chip { flash, device, rune_stays, .. } = self.chip.as_mut()?;
        let none = updates::Failed::Card;
        let mut room = Box::new(updates::Room::NEW);
        match errand {
            updates::Errand::Waits => {
                return sys.updates.waits(block_on(updates::waiting(flash, device, &mut room)), sys.words);
            }
            updates::Errand::Look => {
                let look = |c| block_on(updates::look(c, flash, device, &mut DirEntry::new(), &mut room));
                sys.updates.found(self.card.as_mut().map_or(Err(none), look), sys.words);
            }
            updates::Errand::Install(path, ask, build) => {
                let wish = updates::Wish { path: &path, ask, only: Some(build) };
                let mut last = None;
                let rest = async || (!*rune_stays).then_some(());
                let put = |c| block_on(updates::install(c, flash, device, wish, &mut room, rest, |s| last = Some(s)));
                let done = self.card.as_mut().map_or(Err((none, false)), put);
                if let Some(step) = last {
                    sys.updates.goes_on(step);
                }
                sys.updates.ended(done, sys.words);
            }
            updates::Errand::Old => sys.updates.set_old(block_on(updates::old(flash, device, &mut room))),
            updates::Errand::GoBack(old) => {
                sys.updates.ended(block_on(updates::go_back(flash, device, &old, &mut room)), sys.words);
            }
        }
        None
    }

    fn back_up(&mut self, sys: &mut Real<impl Outside>, errand: backup::Errand) -> backup::Outcome {
        let (mut parts, mut slot) = (self.disk.parts(), self.disk.slot.clone());
        let (mut pieces, mut entry) = (Box::new([[0; backup::SECTOR]; 2]), DirEntry::new());
        let mut room = Room { pieces: &mut pieces, entry: &mut entry, list: self.book };
        let tell = |n| _ = sys.backups.goes_on(n);
        let mut cards = Perhaps(self.card.as_mut());
        block_on(backup::serve(errand, &mut cards, &mut parts, Some(&mut slot), &mut room, tell, || false))
    }

    /// Puts another card into the slot, or takes it out.
    ///
    /// # Errors
    /// If there is no file system on it that the device knows. The slot is
    /// empty then.
    pub fn insert(
        &mut self,
        sys: &mut Real<impl Outside>,
        card: Option<Card>,
    ) -> Result<(), hand_fs::Error<HostError>> {
        (self.card, self.ejected, self.unreadable, self.lent) = (None, None, None, None);
        self.net.iter_mut().for_each(Fetcher::new_card);
        self.dock.iter_mut().for_each(Dock::new_card);
        sys.set_card(false);
        self.jukebox.reader.set_card(false);
        if let Some(mut c) = card {
            if let Err(e) = c.look() {
                self.unreadable = Some(c);
                sys.care.is_unreadable = true;
                return Err(e);
            }
            self.card = Some(c.mount()?);
            sys.set_card(true);
            self.jukebox.reader.set_card(true);
        }
        Ok(())
    }

    /// Somebody has put a map onto the card.
    pub fn new_maps(&mut self, sys: &mut Real<impl Outside>) {
        self.look_for_maps(&mut sys.map, None);
    }

    pub fn card(&mut self) -> Option<&mut Volume<'static, Card>> {
        self.card.as_mut()
    }

    /// The names in a folder of the card.
    pub fn names(&mut self, folder: &str) -> Vec<String> {
        let Some(c) = &mut self.card else { return Vec::new() };
        let Ok(mut at) = block_on(c.open_dir(folder)) else { return Vec::new() };
        let (mut all, mut e) = (Vec::new(), DirEntry::new());
        while block_on(c.read_dir(&mut at, &mut e)).unwrap_or(false) {
            all.push(e.name().to_owned());
        }
        all
    }

    /// Puts a file onto the card, with the folders on the way. False if that
    /// fails.
    pub fn lay(&mut self, path: &str, bytes: &[u8]) -> bool {
        let Some(c) = &mut self.card else { return false };
        for (i, _) in path.match_indices('/').skip(1) {
            _ = block_on(c.create_dir(&path[..i]));
        }
        let Ok(mut f) = block_on(c.open(path, OpenMode::Truncate)) else { return false };
        for piece in bytes.chunks(4096) {
            if block_on(c.write(&mut f, piece)).ok() != Some(piece.len()) {
                return false;
            }
        }
        block_on(c.close(f)).is_ok() && block_on(c.flush()).is_ok()
    }

    /// What is in a file of the card.
    pub fn contents(&mut self, path: &str) -> Option<Vec<u8>> {
        let c = self.card.as_mut()?;
        let mut f = block_on(c.open(path, OpenMode::Read)).ok()?;
        let mut b = vec![0; f.size() as usize];
        (block_on(c.read_exact_or_eof(&mut f, &mut b)).ok()? == b.len()).then_some(b)
    }

    /// Takes the card out, after what is still to be written.
    pub fn eject(&mut self, sys: &mut Real<impl Outside>) -> Option<Card> {
        let mut v = self.card.take()?;
        // The place in an open book is written down, and that in a song.
        block_on(self.jukebox.reader.keep(&mut v));
        self.jukebox.reader.set_card(false);
        sys.reader.close_book();
        while block_on(sys.card_step(&mut v)) != Work::Idle {}
        if self.tape.progress().is_some() {
            let ms = self.heard;
            _ = block_on(self.tape.order(&mut v, Order::Stop, None, ms));
            while matches!(block_on(self.tape.step(&mut v, None, ms)), Ok(Work::More)) {}
            sys.set_recording(None, None);
            self.loan = None;
        }
        sys.set_card(false);
        self.net.iter_mut().for_each(Fetcher::new_card);
        self.dock.iter_mut().for_each(Dock::new_card);
        Some(block_on(v.unmount()).0)
    }

    /// The services have let go of the card, as the owner wants: the others do
    /// so too.
    fn let_go(&mut self, sys: &mut Real<impl Outside>) {
        if let Some(card) = self.unreadable.take() {
            return if sys.care.lends() { self.lend(sys, card) } else { self.format(sys, card) };
        }
        let Some(mut v) = self.card.take() else { return sys.set_card(false) };
        if self.tape.progress().is_some() {
            self.card = Some(v);
            return sys.card_stays(false);
        }
        block_on(self.jukebox.reader.keep(&mut v));
        self.jukebox.reader.set_card(false);
        if let Some(n) = &mut self.net {
            n.leave(&mut v);
        }
        self.dock.iter_mut().for_each(Dock::new_card);
        let (card, done) = block_on(v.unmount());
        if sys.care.formats() {
            return self.format(sys, card);
        }
        if done.is_ok() && sys.care.lends() {
            return self.lend(sys, card);
        }
        if done.is_ok() {
            self.ejected = Some(card);
            return sys.card_is_out();
        }
        let is_there = self.insert(sys, Some(card)).is_ok();
        if is_there {
            sys.card_stays(true);
        }
    }

    fn format(&mut self, sys: &mut Real<impl Outside>, mut card: Card) {
        let done = block_on(care::format(&mut card, 0x4841_4E44, &mut [[0; 512]; 16]));
        sys.card_is_formatted(done);
        // What became of it is told already.
        let news = sys.card_news();
        _ = self.insert(sys, Some(card));
        self.told = news;
    }

    fn lend(&mut self, sys: &mut Real<impl Outside>, card: Card) {
        sys.card_is_lent();
        self.lent = Some(Lending::new(card, self.computer.take().unwrap_or_else(usb::looks)));
    }

    /// The computer and the card go on. True if there is something new to see.
    fn lending(&mut self, sys: &mut Real<impl Outside>) -> bool {
        let Some(lending) = &mut self.lent else { return false };
        let before = sys.lent();
        let over = lending.step(self.heard, sys.rest.on_usb(), sys.lend.wish());
        let p = lending.progress();
        sys.card_is_used(p.read, p.written, p.is_used);
        let Some(summary) = over else { return sys.lent() != before };
        sys.card_comes_back();
        let card = self.lent.take().map(Lending::into_card);
        let is_there = self.insert(sys, card).is_ok();
        let health = match &mut self.card {
            Some(v) if is_there => {
                let mut entry = DirEntry::new();
                let wrote = summary.progress.written > 0;
                block_on(lend::look_over(v, wrote, usb::is_ejected(&summary), &mut entry, || false))
            }
            _ => Health::Missing,
        };
        sys.card_is_back(lend::back(summary.end), health);
        true
    }

    /// The card without a file system leaves the slot.
    pub fn take_unreadable(&mut self) -> Option<Card> {
        self.unreadable.take()
    }

    /// The card that the owner has ejected leaves the slot.
    pub fn take_ejected(&mut self) -> Option<Card> {
        self.ejected.take()
    }

    /// Lets the recorder hear and write. True if there is something new.
    fn record(&mut self, sys: &mut Real<impl Outside>, ms: u64) -> bool {
        let since = ms - self.heard.min(ms);
        self.heard = ms;
        let Some(card) = &mut self.card else {
            // The card is gone, and with it the recording.
            let gone = self.tape.progress().is_some();
            if gone {
                self.tape.forget();
                self.loan = None;
                sys.set_recording(None, Some(Ended::CardFailed));
            }
            return gone;
        };
        let stamp = Some(sys.stamp());
        let (before, mut ended) = (self.tape.progress(), None);
        while let Some(o) = sys.dictaphone.take_order() {
            if self.loan.is_none() {
                self.loan = self.jukebox.deck.lend();
            }
            ended = block_on(self.tape.order(card, o, stamp, ms)).err().or(ended);
        }
        if let Some(rate) = self.tape.rate() {
            self.microphone.rate = rate;
            let mut sound = vec![0; (u64::from(rate) * since / 1000) as usize];
            self.microphone.fill(&mut sound);
            for part in sound.chunks_mut(rate as usize / 50) {
                self.tape.feed(part, ms);
            }
        }
        loop {
            match block_on(self.tape.step(card, stamp, ms)) {
                Ok(Work::Idle) => break,
                Ok(_) => {}
                Err(why) => ended = Some(why),
            }
        }
        let now = self.tape.progress();
        if now.is_none() {
            self.loan = None;
        }
        let news = now != before || ended.is_some();
        if news {
            sys.set_recording(now, ended);
        }
        news
    }

    /// Lets the terminal use `program`, with all that it may do on this PC.
    #[cfg(not(target_family = "wasm"))]
    pub fn allow_shell(&mut self, sys: &mut Real<impl Outside>, program: OsString) {
        let detail = program.to_string_lossy().into_owned();
        let start = move |size| Some(Box::new(crate::pty::Shell::start(&program, size).ok()?) as Box<dyn Local>);
        self.allow_local(sys, "This PC", &detail, Box::new(start));
    }

    /// Puts a host into the terminal's list that needs no network.
    pub fn allow_local(&mut self, sys: &mut Real<impl Outside>, name: &str, detail: &str, start: Start) {
        sys.console.set_plain([Host { name: name.into(), detail: detail.into(), state: HostState::Plain }]);
        self.program = Some(start);
    }

    /// Lets the terminal connect to real hosts.
    ///
    /// # Errors
    /// If the PC gives no network to this program.
    pub fn allow_ssh(&mut self) -> io::Result<()> {
        self.ssh = Some(Carrier::new()?);
        Ok(())
    }

    /// The connections, once they are allowed.
    pub fn ssh(&mut self) -> Option<&mut Carrier> {
        self.ssh.as_mut()
    }

    /// Lets maps be downloaded, and programs use `http`. `roots` are
    /// certificates (DER) that count like the usual ones.
    ///
    /// # Errors
    /// If the PC gives no network to this program.
    pub fn allow_net(&mut self, roots: &[&[u8]]) -> Result<(), String> {
        self.net = Some(Fetcher::new(roots)?);
        Ok(())
    }

    /// The maps are others. `delete` is one that goes.
    fn look_for_maps(&mut self, map: &mut Map<'static>, delete: Option<usize>) {
        let (own, files) = (&mut self.maps.own, &mut self.maps.files);
        match delete {
            // Out of the list only: the file may be somebody's own.
            Some(i) if i < own.len() => _ = own.remove(i),
            Some(i) => _ = self.card.as_mut().map(|c| block_on(files.delete(c, i - own.len()))),
            None => {}
        }
        match &mut self.card {
            Some(c) => block_on(files.look(c, &mut DirEntry::new())),
            None => *files = Files::new(),
        }
        map.set_catalog(block_on(self.painter.open(&mut self.maps.with(self.card.as_mut()))));
    }

    /// Brings bytes both ways between the terminal and what it is connected
    /// to. True if there is something new to see.
    fn carry(&mut self, sys: &mut Real<impl Outside>) -> bool {
        if let Some(w) = &mut self.wifi {
            return w.carry(sys);
        }
        let mut news = false;
        let plain = sys.console.hosts.len();
        for (k, shell) in self.shells.iter_mut().enumerate() {
            let inside = matches!(sys.console.of(k).wish(), Some(Wish::Open(i)) if sys.console.is_inside(i));
            if inside {
                // The exchange below opens that.
                *shell = None;
                continue;
            }
            let to = sys.console.of(k);
            if let Some(Wish::Open(i)) = to.wish() {
                *shell = None;
                if i >= plain {
                    // Something of our own, and no SSH.
                    _ = to.take_wish();
                    if let Some(s) = &self.ssh {
                        s.hang_up(k);
                    }
                    *shell = self.program.as_ref().and_then(|start| start(to.size()));
                    let failed = || Link::Closed("It does not start".into());
                    to.set_link(shell.as_ref().map_or_else(failed, |_| Link::Open));
                    news = true;
                } else if self.ssh.is_none() {
                    _ = to.take_wish();
                    to.set_link(Link::Closed(NO_SSH.into()));
                    news = true;
                }
            }
            news |= carry_shell(shell, to, self.card.as_mut());
        }
        news | match &mut self.ssh {
            Some(s) => s.carry(sys),
            // Nobody is at the other end of these.
            None => sys.exchange(&self.lines.each_ref().map(|l| &**l), false, true),
        }
    }
}

/// What the outside world is to the services: here it is changed.
pub trait Outside: Rest {
    /// The time that the clock starts with, UTC.
    fn first_time(&self) -> DateTime;
    /// What the owner has set the clock to, UTC, if it was `told` before.
    fn new_time(&self, _told: DateTime) -> Option<DateTime> {
        None
    }
    /// The time now, UTC and where the owner is.
    fn tell_time(&mut self, utc: DateTime, here: DateTime);
    fn set_started(&mut self, percent: u8);
    fn pass(&mut self, _tenths: u32) {}
    /// Whether the receiver is on, and what it hears.
    fn gps(&self) -> bool;
    fn sky(&self) -> Vec<Satellite>;
    /// Whether the radio of the mesh is on.
    fn mesh(&self) -> bool;
    /// Takes the last request if it is this one.
    fn take_request(&mut self, r: Request) -> bool;
    /// The cable is put in, or pulled.
    fn plug(&mut self, is_in: bool);
}

impl Outside for Fake {
    fn first_time(&self) -> DateTime {
        self.now
    }
    fn tell_time(&mut self, _: DateTime, here: DateTime) {
        self.now = here;
    }
    fn set_started(&mut self, percent: u8) {
        self.started = percent;
    }
    fn pass(&mut self, tenths: u32) {
        Fake::pass(self, tenths);
    }
    fn gps(&self) -> bool {
        self.gps
    }
    fn sky(&self) -> Vec<Satellite> {
        (0..).map_while(|i| self.satellite(i)).collect()
    }
    fn mesh(&self) -> bool {
        self.mesh
    }
    fn take_request(&mut self, r: Request) -> bool {
        self.tools.request.take_if(|a| *a == r).is_some()
    }
    fn plug(&mut self, is_in: bool) {
        (self.plugged, self.battery.charging) = (is_in, is_in);
    }
}

impl Outside for Bare {
    /// That of the design packet.
    fn first_time(&self) -> DateTime {
        Fake::new().now
    }
    fn new_time(&self, told: DateTime) -> Option<DateTime> {
        (self.knows_time && self.now != told).then_some(self.now)
    }
    fn tell_time(&mut self, utc: DateTime, _: DateTime) {
        // A clock that was never set counts from 1970.
        (self.now, self.knows_time) = (utc, utc.year > 2000);
    }
    fn set_started(&mut self, percent: u8) {
        self.started = percent;
    }
    fn gps(&self) -> bool {
        self.is_on(Radio::Gps)
    }
    fn sky(&self) -> Vec<Satellite> {
        Vec::new()
    }
    fn mesh(&self) -> bool {
        self.is_on(Radio::Mesh)
    }
    fn take_request(&mut self, r: Request) -> bool {
        self.request.take_if(|a| *a == r).is_some()
    }
    fn plug(&mut self, is_in: bool) {
        self.plugged = is_in;
    }
}

/// A system that the simulator can run.
pub trait Machine: System + Sized {
    /// What runs in other tasks on the device.
    type Helpers;
    type Outside: Outside;
    /// Where the outside world is changed.
    fn outside(&mut self) -> &mut Self::Outside;
    /// The time in seconds since 1970, the zone, and milliseconds since the
    /// start. Returns what the shell should hear.
    fn set_time(&mut self, _: &mut Self::Helpers, _utc: i64, _zone: Zone, _ms: u64) -> Option<Notice> {
        None
    }
    fn work(&mut self, _: &mut Self::Helpers) -> Work {
        Work::Idle
    }
    /// Orders and answers of the radio for keyboards.
    fn trade_keyboards(&mut self, _: &keyboards::Line<Raw>, _: keyboards::Now) -> Option<Notice> {
        None
    }
    /// The owner sees this screen.
    fn look_at(&mut self, _: Id) {}
    /// Once a minute: nobody has touched it for so many.
    fn night(&mut self, _still: u32) {}
    /// The device is switched off, in good order.
    ///
    /// # Errors
    /// A sentence about what could not be stored.
    fn switch_off(&mut self, _: &mut Self::Helpers) -> Result<(), String> {
        Ok(())
    }
    /// The next thing that a program wants of the board.
    fn order(&mut self) -> Option<rune::Order> {
        None
    }
    /// A scene of the design packet.
    fn scene(_name: &str) -> Option<Stage<Self>> {
        None
    }

    /// Makes room for a real Rune in place of the invented one, and gives the
    /// memory of its link.
    ///
    /// # Errors
    /// Without memory.
    fn join_rune(&mut self, _: &mut Self::Helpers) -> Result<&'static [AtomicU32], String>;
    /// Handles what Rune sent. True if something changed.
    fn poll_rune(&mut self, ms: u64) -> bool;
    fn rune_is_dead(&self) -> bool;
    fn bury_rune(&mut self);
    /// Takes in an app and shows it in the launcher.
    fn install(&mut self, app: &Arrival<'_>) -> Option<u32>;
}

impl Machine for Fake {
    type Helpers = ();
    type Outside = Self;
    fn outside(&mut self) -> &mut Fake {
        self
    }
    fn scene(name: &str) -> Option<Stage<Self>> {
        let mut s = Stage::new();
        s.sys.rune.desk = crate::rune::invented();
        s.play(name).then_some(s)
    }
    fn join_rune(&mut self, (): &mut ()) -> Result<&'static [AtomicU32], String> {
        let memory = keep(hand_apps::bench::Memory::new)?;
        let desk = keep(|| hand_apps::fake::rune::Desk::for_rune(memory))?;
        let (desk, ring) = desk.as_mut().ok_or("no desk")?;
        self.rune.desk = Some(desk);
        Ok(*ring)
    }
    fn poll_rune(&mut self, ms: u64) -> bool {
        Fake::poll_rune(self, ms)
    }
    fn rune_is_dead(&self) -> bool {
        Fake::rune_is_dead(self)
    }
    fn bury_rune(&mut self) {
        Fake::bury_rune(self);
    }
    fn install(&mut self, a: &Arrival<'_>) -> Option<u32> {
        let id = Fake::install(self, a.name, a.source, a.icon, a.uses, a.from.is_some())?;
        self.dress_program(id, a.name, a.icon, a.category);
        Some(id)
    }
}

impl<R: Outside> Machine for Real<R> {
    type Helpers = Helpers;
    type Outside = R;
    fn outside(&mut self) -> &mut R {
        &mut self.rest
    }
    fn trade_keyboards(&mut self, line: &keyboards::Line<Raw>, now: keyboards::Now) -> Option<Notice> {
        self.exchange_keyboards(line, now)
    }
    fn set_time(&mut self, h: &mut Helpers, utc: i64, zone: Zone, ms: u64) -> Option<Notice> {
        Joined::set_time(self, utc, zone, ms);
        let mut news =
            h.told.take().or_else(|| self.updates.take_notice()).or(h.record(self, ms).then_some(Notice::Changed));
        if h.jukebox.run(&self.music, h.card.as_mut(), ms) {
            news = Some(Notice::Changed);
        }
        // The receiver tells once a second.
        if utc != h.second {
            h.second = utc;
            let fix = self.rest.gps().then(|| walk(utc));
            if fix.is_some() || self.map.fix().is_some() {
                self.map.set_fix(fix, utc as u32);
                self.map.set_satellites(&self.rest.sky());
                news = Some(Notice::Changed);
            }
        }
        let on = self.rest.mesh();
        let plan = self.tune_mesh(on);
        h.air.tune(on, plan);
        if h.introduced.is_none_or(|t| utc - t >= 1800) && self.talk.introduce(false) {
            h.introduced = Some(utc);
        }
        self.talk.set_position(self.map.fix().map(|f| f.at));
        let zone = self.zone();
        let heard = if h.is_alone { Vec::new() } else { h.air.run(&mut self.talk, ms, utc, zone) };
        for n in heard {
            // A message is more than a change.
            news = Some(news.filter(|n| *n != Notice::Changed).unwrap_or(n));
            let pins: Vec<_> = self.talk.pins().collect();
            self.map.set_pins(pins);
        }
        if let Some(e) = self.organiser.problem() {
            return Some(Notice::NotSaved { full: matches!(e, Error::Full(_)) });
        }
        if let Some(full) = self.card_failed() {
            return Some(Notice::CardNotWritten { full });
        }
        if let Some(n) = self.card_news() {
            return Some(n);
        }
        if self.not_kept() {
            return Some(Notice::NotSaved { full: false });
        }
        self.rings().then_some(Notice::Alarm).or(news)
    }
    fn switch_off(&mut self, h: &mut Helpers) -> Result<(), String> {
        h.eject(self);
        self.keep();
        self.organiser.save().map_err(|e| format!("not stored: {e:?}"))
    }
    fn order(&mut self) -> Option<rune::Order> {
        self.take_order()
    }
    fn join_rune(&mut self, h: &mut Helpers) -> Result<&'static [AtomicU32], String> {
        h.invented = None;
        Ok(self.rune_ring())
    }
    fn poll_rune(&mut self, _: u64) -> bool {
        Joined::poll_rune(self)
    }
    fn rune_is_dead(&self) -> bool {
        Joined::rune_is_dead(self)
    }
    fn bury_rune(&mut self) {
        Joined::bury_rune(self);
    }
    fn install(&mut self, a: &Arrival<'_>) -> Option<u32> {
        let mut id = self.receive_program(a)?;
        // Whoever starts the simulator has decided already.
        if let Some(p) = self.parcel().filter(|p| p.id == id) {
            id = p.former.map_or(id, |f| f.id);
            if !self.keep_parcel(true) {
                return None;
            }
        }
        self.set_in_launcher(id, true);
        Some(id)
    }
    fn look_at(&mut self, screen: Id) {
        Joined::look_at(self, screen);
    }
    fn night(&mut self, still: u32) {
        Joined::night(self, still);
    }
    fn work(&mut self, h: &mut Helpers) -> Work {
        if let Some(f) = &mut h.invented {
            f.step();
            if Joined::poll_rune(self) {
                return Work::Changed;
            }
        }
        let w = self.map.take_wishes();
        if w.look {
            h.look_for_maps(&mut self.map, w.delete);
            return Work::Changed;
        }
        if self.code_waits() {
            // On the device this waits for the panel.
            if !core::mem::replace(&mut h.moment, true) {
                return Work::Idle;
            }
            h.moment = false;
            self.check_code(&mut vec![Block::new(); self.keeper.blocks()]);
            return Work::Changed;
        }
        if h.carry(self) {
            return Work::Changed;
        }
        if h.net.as_mut().is_some_and(|n| n.carry(self, h.card.as_mut())) {
            return Work::Changed;
        }
        if h.dock.as_mut().is_some_and(Dock::take_arrived) {
            self.files_changed();
        }
        if h.dock.as_mut().is_some_and(|d| d.carry(&mut h.card)) {
            return Work::Changed;
        }
        if let Some(job) = self.map.next_job() {
            let done = match job {
                Job::Picture(p, look) => {
                    block_on(h.painter.paint(&mut h.easel, &mut h.maps.with(h.card.as_mut()), p, look))
                }
                Job::Names { what, near, words } => {
                    let mut files = h.maps.with(h.card.as_mut());
                    block_on(h.painter.look_up(Some(&mut h.easel), &mut files, what, near, words))
                }
                // Without a card there is nothing to find, and nothing to forget.
                Job::Kept(p) => match h.card.as_mut() {
                    Some(c) => block_on(h.painter.kept(&mut h.easel, c, p)),
                    None => Done::Kept(p, None),
                },
                Job::Arrived(a) => {
                    if h.net.as_ref().is_some_and(|n| n.develop(&h.painter, &mut h.easel)) {
                        block_on(h.painter.keep(&mut h.easel, h.card.as_mut(), a))
                    } else {
                        Done::Developed(a.place, None)
                    }
                }
                Job::Forget => {
                    _ = h.card.as_mut().map(|c| block_on(tiles::forget(c)));
                    Done::Forgotten
                }
            };
            return if self.map.deliver(&done) { Work::Changed } else { Work::More };
        }
        // The page says first what is being done.
        if self.updates.wants() && !core::mem::replace(&mut h.moment, true) {
            return Work::Changed;
        }
        if let Some(e) = self.updates.take_errand() {
            h.moment = false;
            h.told = h.update(self, e);
            return Work::Changed;
        }
        if self.backups.wants() && !core::mem::replace(&mut h.moment, true) {
            return Work::Changed;
        }
        if let Some(e) = self.backups.take_errand() {
            h.moment = false;
            let done = h.back_up(self, e);
            let (told, restarts) = self.backup_went(done);
            (h.told, h.restarts) = (Some(told), restarts);
            return Work::Changed;
        }
        if let Some(d) = &h.dock {
            self.care.takes_a_file = d.takes_a_file();
        }
        if self.care.is_closed() {
            h.let_go(self);
            return Work::Changed;
        }
        if h.lending(self) {
            return Work::Changed;
        }
        if self.rest.take_request(Request::UseCard)
            && let Some(card) = h.ejected.take()
        {
            _ = h.insert(self, Some(card));
            return Work::Changed;
        }
        if let Some(c) = &mut h.card {
            // As many as a real card may do in the time of a few frames.
            for i in 0..CARD_STEPS {
                match block_on(self.card_step(c)) {
                    Work::More => {}
                    Work::Changed => return Work::Changed,
                    Work::Idle if i == 0 => break,
                    Work::Idle => return Work::More,
                }
            }
            if self.exchange_wants() {
                let done = block_on(self.exchange_step(c, h.records));
                if !self.exchange_wants() {
                    h.records.wipe();
                }
                if done != Work::Idle {
                    return done;
                }
            }
            if let Some(job) = self.gallery.want() {
                match block_on(h.darkroom.develop(&mut Held(c), &job, async || false)) {
                    Some(ok) => self.gallery.done(&job, ok.then_some(&*h.darkroom)),
                    None => self.gallery.missed(&job),
                }
                return Work::Changed;
            }
        }
        Joined::work(self)
    }
}

/// Brings bytes both ways between a terminal and something of our own behind
/// it. True if there is something new to see.
fn carry_shell(
    shell: &mut Option<Box<dyn Local>>,
    to: &mut Session<'static>,
    card: Option<&mut Volume<'static, Card>>,
) -> bool {
    let Some(s) = shell else { return false };
    match to.take_wish() {
        Some(Wish::Resize(columns, rows)) => s.resize((columns, rows)),
        Some(Wish::Close) => {
            *shell = None;
            return true;
        }
        _ => {}
    }
    if !to.outgoing().is_empty() {
        s.write(to.outgoing(), card);
        to.sent(usize::MAX);
    }
    match s.read() {
        Some(b) => to.feed(&b),
        None => {
            *shell = None;
            to.set_link(Link::Closed(Str::new()));
            true
        }
    }
}

/// From the PC's generator.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn random(out: &mut [u8]) {
    let done = std::fs::File::open("/dev/urandom").and_then(|mut f| std::io::Read::read_exact(&mut f, out));
    done.expect("no random numbers from the PC");
}

/// Fills a block with random numbers. The page of a browser gives it, before
/// anything else here is used.
#[cfg(target_family = "wasm")]
pub static RANDOM: std::sync::OnceLock<fn(&mut [u8])> = std::sync::OnceLock::new();

#[cfg(target_family = "wasm")]
pub(crate) fn random(out: &mut [u8]) {
    RANDOM.get().expect("no random numbers from the browser")(out);
}

/// Memory that is too large for a stack to hold, given up until the program
/// ends, as a `static` would be.
#[cfg(target_family = "wasm")]
pub(crate) fn keep<T: Send + 'static>(make: impl FnOnce() -> T + Send + 'static) -> Result<&'static mut T, String> {
    // There are no threads, so the stack itself is large: see `cargo xtask web`.
    Ok(Box::leak(Box::new(make())))
}

/// Memory that is too large for a stack to hold, given up until the program
/// ends, as a `static` would be.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn keep<T: Send + 'static>(make: impl FnOnce() -> T + Send + 'static) -> Result<&'static mut T, String> {
    // In a thread of its own, since it passes over the stack once.
    let make = std::thread::Builder::new().stack_size(32 << 20).spawn(move || Box::new(make()));
    make.map_err(|e| e.to_string())?.join().map(Box::leak).map_err(|_| "no memory".to_string())
}

/// What the store inside holds.
const INSIDE: [(&str, u64); 6] = [
    ("Organiser", STORE as u64),
    ("Messages", talk::SIZE as u64),
    ("Lock and vault", keeper::LOCK as u64),
    ("Settings", kept::SIZE as u64),
    ("SSH hosts", kept::SIZE as u64),
    ("Games", games::SIZE as u64),
];

/// Starts the services on `disk`, which gets empty stores where it is erased.
/// `maps` are the contents of map files. There is a card with samples in the
/// slot.
///
/// # Errors
/// A sentence about what is wrong with one of the stores.
pub fn start(disk: Disk, maps: Vec<Vec<u8>>) -> Result<(Real, Helpers), String> {
    build(disk, maps, None, Card::sample(), Fake::new())
}

/// The same with [`Bare`] for what these services lack, as on the device.
/// `ready` says what works on this one.
///
/// # Errors
/// As those of [`start`].
pub fn start_unit(disk: Disk, maps: Vec<Vec<u8>>, ready: impl FnOnce(&mut Bare)) -> Result<(Unit, Helpers), String> {
    start_unit_with(disk, maps, Card::sample(), ready)
}

/// The same with this card in the slot.
///
/// # Errors
/// As those of [`start`], and if there is no file system on the card.
pub fn start_unit_with(
    disk: Disk,
    maps: Vec<Vec<u8>>,
    card: Card,
    ready: impl FnOnce(&mut Bare),
) -> Result<(Unit, Helpers), String> {
    let mut rest = Bare::new(&hand_apps::strings::EN, env!("CARGO_PKG_VERSION"));
    ready(&mut rest);
    build(disk, maps, None, card, rest)
}

/// The same with the feature `bluetooth`.
pub fn with_bluetooth(b: &mut Bare) {
    audio_model(b);
    b.radios[Radio::Bluetooth as usize] = Some(false);
}

/// What the firmware finds on the audio model.
pub fn audio_model(b: &mut Bare) {
    (b.lights, b.can_light, b.can_locate, b.audio, b.music) = (true, true, true, true, true);
    b.can_shake = true;
    for r in [Radio::Gps, Radio::Mesh, Radio::Wifi] {
        b.radios[r as usize] = Some(false);
    }
}

/// The same with the sync, on this port of the PC or for 0 on any that is
/// free: see [`Dock::address`].
///
/// # Errors
/// A sentence about what is wrong with one of the stores, or with the port.
pub fn start_with_sync(disk: Disk, maps: Vec<Vec<u8>>, port: u16) -> Result<(Real, Helpers), String> {
    build(disk, maps, Some(port), Card::sample(), Fake::new())
}

fn build<R: Outside>(
    disk: Disk,
    maps: Vec<Vec<u8>>,
    port: Option<u16>,
    card: Card,
    mut rest: R,
) -> Result<(Real<R>, Helpers), String> {
    let bad = |e: Error| format!("the store cannot be used: {e:?}");
    let mut kept_disk = disk.clone();
    let mut room = Box::new(Memory::new());
    let (mut parts, mut lock) = (disk.parts(), disk.lock.clone());
    let resumed = block_on(restore::resume(&mut kept_disk.slot, &mut parts, &mut lock, &mut room.room(), |_| ()));
    let resumed = resumed.map_err(|e| format!("the backup cannot be put in place: {e:?}"))?;
    let memory = keep(Full::new)?;
    let words = &hand_apps::strings::EN;
    let mut work = StoreWork::NEW;
    let mut first = disk.store.clone();
    let mut empty = [0; 64];
    let blank = hand_system::blank(&mut first, &mut empty).map_err(|e| format!("the store cannot be read: {e:?}"))?;
    if blank {
        Organiser::format(&mut first, &mut work).map_err(bad)?;
    }
    let (mut organiser, _) = Organiser::mount(disk.store, memory, random, words).map_err(bad)?;
    let mut dock = None;
    if let Some(port) = port {
        let (shared, session) = organiser.share(Box::leak(Box::new(None)));
        organiser = shared;
        dock = Some(Dock::new(port, session).map_err(|e| format!("port {port}: {e}"))?);
    }
    rest.set_started(100);
    let bluetooth = rest.radio(Radio::Bluetooth).on.is_some();
    let invents = rest.hour(0).is_some();
    let memory = keep(hand_system::rune::Memory::new)?;
    let rune = keep(|| hand_system::rune::Desk::new(memory, hand_apps::workshop::shipped()))?
        .as_mut()
        .ok_or("no desk for Rune")?;
    let safe = keep(Safe::new)?;
    let keeper = Keeper::mount(disk.lock, safe, random, Cost::UNLOCK, &mut organiser);
    let keeper = keeper.map_err(|e| format!("the lock cannot be used: {e:?}"))?;
    let kept = Kept::mount(disk.settings, disk.hosts).map_err(|e| format!("the settings cannot be used: {e:?}"))?;
    let games = Saves::mount(disk.games, keep(hand_games::Shelf::new)?);
    let games = games.map_err(|e| format!("the games cannot be used: {e:?}"))?;
    let mut map = Map::new(keep(Shelf::new)?);
    map.set_pictures(keep(|| Pictures::NEW)?);
    let talk = Talk::new(keep(Letters::new)?, &rest.mesh_name(), TIMING, 7, random);
    let mail = Mail::mount(disk.messages, keep(Bag::new)?, random);
    let mail = mail.map_err(|e| format!("the messages cannot be used: {e:?}"))?;
    let (music, jukebox) = Jukebox::new();
    let ring = rune.ring();
    let invented = keep(|| Far::new(ring))?;
    let mut helpers = Helpers {
        painter: Box::default(),
        easel: Box::new(Easel::NEW),
        maps: Maps { own: maps, files: Files::new() },
        card: None,
        disk: kept_disk,
        book: keep(Book::default)?,
        restarts: false,
        chip: None,
        told: None,
        ejected: None,
        unreadable: None,
        lent: None,
        computer: None,
        darkroom: keep(Darkroom::new)?,
        records: keep(exchange::Memory::new)?,
        tape: Tape::new(vec![0; ROOM].leak()).ok_or("no room for the recorder")?,
        loan: None,
        microphone: FakeAdc::new(16_000, 1, TALK, 1),
        heard: 0,
        second: 0,
        jukebox,
        air: Neighbours::new(),
        is_alone: false,
        introduced: None,
        program: None,
        shells: [const { None }; SESSIONS],
        ssh: None,
        lines: [(); SESSIONS].map(|()| Box::default()),
        net: None,
        wifi: None,
        dock,
        moment: false,
        invented: Some(invented),
    };
    map.set_catalog(block_on(helpers.painter.open(&mut helpers.maps.with(None))));
    let console = Remote::new(keep(Paper::new)?);
    let folder = Folder::new(keep(Rows::new)?, &INSIDE);
    let mut reader = Reader::new(keep(Desk::new)?);
    reader.set_pieces(&hand_system::pieces::Pieces::built_in());
    let gallery = Gallery::new(keep(Roll::new)?);
    let dictaphone = Dictaphone::new(keep(Takes::new)?, words.recording);
    let mut all = Joined::new(
        organiser, map, console, talk, mail, keeper, kept, games, folder, reader, gallery, dictaphone, music, rune,
        rest, words,
    );
    all.next_list.set_slots(keep(|| [Slot::NEW; SLOTS])?);
    all.load();
    all.open_wall(disk.wall);
    if bluetooth {
        all.open_keyboards(disk.keyboards).map_err(|e| format!("the keyboards cannot be used: {e:?}"))?;
    }
    all.backups = Backups::new((disk.slot.capacity() > 0).then_some(helpers.book), false);
    if let Resumed::Tidy(after) = &resumed {
        all.after_restore(after);
        block_on(restore::tidied(&mut helpers.disk.slot)).map_err(|e| format!("not noted: {e:?}"))?;
    }
    if resumed != Resumed::Nothing {
        all.backups.sweeps();
    }
    if !invents {
        all.open_drain(disk.past).map_err(|e| format!("the battery's past cannot be used: {e:?}"))?;
    }
    helpers.insert(&mut all, Some(card)).map_err(|e| format!("no card: {e:?}"))?;
    Ok((all, helpers))
}

/// What came of [`Sim::doze`], in milliseconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct Dozed {
    pub passed: u64,
    pub asleep: u64,
    /// How often the interface had something to do.
    pub wakes: u32,
}

/// A stage and the time on it.
pub struct Sim<S: Machine> {
    pub stage: Stage<S>,
    pub helpers: S::Helpers,
    /// The real Rune, if that is wanted.
    pub engine: Option<Engine>,
    /// Bluetooth, with nobody behind it but us.
    pub boards: Boards,
    /// Seconds since 1970 at the start.
    start: i64,
    tenths: u64,
    minute: i64,
    /// The time that the services were told last.
    told: Option<DateTime>,
}

impl Sim<Fake> {
    #[must_use]
    pub fn fake() -> Self {
        let mut sys = Fake::new();
        sys.rune.desk = crate::rune::invented();
        Self::new((sys, ()))
    }
}

impl Sim<Real> {
    /// Lets time pass on a device that lies there and sleeps, until `done`.
    /// Nothing at all runs between two times at which the firmware wakes its
    /// interface: whatever relies on being asked again and again comes late
    /// here, as it would there. Not with Rune, which lives in the PC's time.
    ///
    /// # Panics
    /// If the rules let it sleep beyond an alarm.
    pub fn doze(&mut self, ms: u64, done: impl Fn(&Self) -> bool) -> Dozed {
        let (began, end) = (self.stage.now, self.stage.now + ms);
        let mut d = Dozed::default();
        while self.stage.now < end && !done(self) {
            let now = self.stage.now;
            // As `live::until` and `live::minutes` of the firmware have it.
            let at =
                |utc: i64| u64::try_from((utc - self.start) * 1000).ok().filter(|t| *t > now).unwrap_or(now + 1000);
            let alarm = self.stage.sys.next_alarm().map_or(u64::MAX, at);
            let minute = now + doze::to_minute(self.start * 1_000_000 + now.cast_signed() * 1000).div_ceil(1000);
            let due = self.stage.shell.due().unwrap_or(u64::MAX).min(alarm).min(minute).min(end).max(now + 1);
            let next = match Rules::DEVICE.next(now, Some(began), Reasons::NONE, &[alarm, minute]) {
                Next::Stay { until } => until.min(due),
                Next::Sleep { until } => {
                    assert!(until <= alarm, "an alarm would be slept over");
                    d.asleep += until.min(due) - now;
                    until.min(due)
                }
            };
            self.stage.now = next.max(now + 1);
            if self.stage.now >= due {
                d.wakes += 1;
                let s = &mut self.stage;
                s.shell.tick(&mut s.sys, s.now);
                self.beat();
                self.stage.frame();
            }
        }
        d.passed = self.stage.now - began;
        d
    }
}

impl<S: Machine> Sim<S> {
    /// It is the time of the design packet, in the zone of its settings.
    #[must_use]
    pub fn new((mut sys, helpers): (S, S::Helpers)) -> Self {
        let m = sys.outside().first_time().moment();
        Self::at((sys, helpers), i64::from(m.day) * 86_400 + i64::from(m.minute) * 60)
    }

    /// The same at this time, in seconds since 1970. To set the clock only
    /// afterwards is as on a device whose clock was wrong: all that lies
    /// between the two rings at once.
    pub fn at((mut sys, mut helpers): (S, S::Helpers), start: i64) -> Self {
        let _ = sys.set_time(&mut helpers, start, Zone::Floating, 0);
        languages::follow(&mut sys);
        Self {
            stage: Stage::with(sys),
            helpers,
            engine: None,
            boards: Boards::new(),
            start,
            tenths: 0,
            minute: start / 60,
            told: None,
        }
    }

    /// Programs run in the real Rune from here on: this engine.
    ///
    /// # Errors
    /// Why it does not start.
    pub fn use_rune(&mut self, program: &Path) -> Result<(), String> {
        let ring = self.stage.sys.join_rune(&mut self.helpers)?;
        let engine = Engine::start(program, ring).map_err(|e| format!("{}: {e}", program.display()))?;
        self.engine = Some(engine);
        Ok(())
    }

    /// Takes the PC's clock and zone.
    pub fn use_pc_clock(&mut self) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        self.start = now.map_or(self.start, |d| d.as_secs() as i64) - (self.stage.now / 1000) as i64;
        // Such as /usr/share/zoneinfo/Europe/Oslo
        let link = std::fs::read_link("/etc/localtime").unwrap_or_default();
        let name = link.to_str().and_then(|l| l.split_once("zoneinfo/")).map_or("", |l| l.1);
        if let Some(zone) = zones::by_name(name) {
            self.stage.sys.set_pref(Pref::Zone, zone);
        }
        self.minute = 0;
        self.beat();
    }

    /// The same by so many seconds, also back.
    pub fn skip(&mut self, seconds: i64) {
        self.start += seconds;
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
        s.sys.look_at(s.shell.front());
        if languages::follow(&mut s.sys) {
            s.shell.notify(&mut s.sys, Notice::Changed, s.now);
        }
        if let Some(t) = self.told.and_then(|told| s.sys.outside().new_time(told)) {
            let m = t.moment();
            self.start = i64::from(m.day) * 86_400 + i64::from(m.minute) * 60 - (s.now / 1000) as i64;
        }
        let utc = self.start + (s.now / 1000) as i64;
        let local = zones::zone(s.sys.pref(Pref::Zone)).rule(&ZoneRule::UTC).to_local(utc);
        let here = DateTime::at(Moment { day: local.day, minute: (local.secs / 60) as u16 });
        let minutes = utc.div_euclid(60);
        let there = Moment { day: minutes.div_euclid(1440) as i32, minute: minutes.rem_euclid(1440) as u16 };
        let out = s.sys.outside();
        out.tell_time(DateTime::at(there), here);
        self.told = Some(DateTime::at(there));
        out.pass((s.now / 100 - self.tenths) as u32);
        self.tenths = s.now / 100;
        let mut news = s.sys.set_time(&mut self.helpers, utc, Zone::Floating, s.now);
        if let Some(e) = &mut self.engine {
            let clock = i64::from(local.day) * 86_400 + i64::from(local.secs);
            let there = e.carry(clock);
            if s.sys.poll_rune(s.now) {
                news = news.or(Some(Notice::Changed));
            }
            if !there || s.sys.rune_is_dead() {
                // As the device does with Rune's thread: the old one ends,
                // the link is made anew, and another one joins it.
                eprintln!("hand-sim: Rune is started again");
                let again = self.engine.take().map(|e| e.end());
                s.sys.bury_rune();
                news = news.or(Some(Notice::Changed));
                self.engine = again.and_then(|(program, ring)| {
                    Engine::start(&program, ring).inspect_err(|e| eprintln!("hand-sim: {e}")).ok()
                });
            }
        }
        if let Some(e) = &mut self.engine {
            e.carry(i64::from(local.day) * 86_400 + i64::from(local.secs));
        }
        if utc / 60 != self.minute {
            self.minute = utc / 60;
            s.shell.notify(&mut s.sys, Notice::Minute, s.now);
            s.sys.night((s.now.saturating_sub(s.shell.used()) / 60_000) as u32);
        }
        self.boards.run(s.now);
        while let Ok(k) = self.boards.line.keys.try_receive() {
            let change = match k {
                Stroke::Key(c) => Some(c),
                Stroke::Release => None,
            };
            s.shell.outer_key(&mut s.sys, change, s.now);
        }
        let now = keyboards::Now {
            ms: s.now,
            watched: s.shell.screen() == Id::Bluetooth,
            used: s.shell.used(),
            plugged: false,
        };
        if let Some(n) = s.sys.trade_keyboards(&self.boards.line, now) {
            s.shell.notify(&mut s.sys, n, s.now);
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
            let before = s.now;
            s.now = s.shell.due().unwrap_or(next).clamp(s.now + 1, next.min(end));
            if let Some(e) = &mut self.engine {
                // Rune lives in the PC's time. A program that asks something
                // waits for the answer, so it wakes this side, as on the device.
                s.now = before + e.rest(s.now - before);
            }
            s.shell.tick(&mut s.sys, s.now);
            s.frame();
            self.beat();
        }
    }

    /// Switches the device off, in good order. Without this it is as if the
    /// battery was taken out.
    ///
    /// # Errors
    /// A sentence about what could not be stored.
    pub fn switch_off(&mut self) -> Result<(), String> {
        self.stage.sys.switch_off(&mut self.helpers)
    }

    /// Another time at the start, in seconds since 1970: 0 is a device whose
    /// clock was never set.
    pub fn set_clock(&mut self, unix: i64) {
        self.start = unix;
        self.beat();
    }

    /// The end of start-up. As on the device, something may ring by then.
    pub fn started(&mut self) {
        self.stage.home();
    }
}

//! Backups: everything that lies in the flash, as one file on the card.
//!
//! **What is in one.** The stores byte for byte: organiser with notes, vault
//! and programs, messages, settings, hosts, networks, games, keyboards. So
//! whatever is sealed in flash is sealed in the file, and nothing has to be
//! opened for it. The lock itself is *not* in there: a PIN could be guessed
//! from it. A backup opens by itself only under the lock that it was made
//! under; elsewhere it takes the recovery code, whose half of the master key is
//! in the file if there is one ([`Lock::backup`]).
//!
//! **The file.** One sector of 4096 bytes with a [`Head`], then the stores one
//! behind the other. The head has the SHA-256 of what follows, a tag by which
//! the device knows its own ([`Stamp`]), and a check sum of its own.
//!
//! **Safe to make.** The file is written under another name, compared with the
//! flash until both are the same from the first byte to the last, and only then
//! renamed. Older ones go after that. So a cut, a full card or a bad one
//! leaves what was there before.
//!
//! **One moment.** Messages come and notes are written while the file is made.
//! It is compared again and again until one whole pass finds nothing new. Then
//! all of the flash was as the file says at the moment when that pass began:
//! the same as if the power had gone then, which every store survives.
//!
//! Going back is [`restore`]. What the page shows is [`Backups`].
//!
//! [`Lock::backup`]: hand_vault::lock::Lock::backup

mod desk;
mod joined;
pub mod restore;

pub use desk::{Backups, Errand, Line, Night, Outcome, Step, serve};

use crate::proof::write_all;
use crate::put::{self, Cards};
use core::cell::RefCell;
use core::fmt::Write as _;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex as Cs;
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::services::{BackupFit, BackupKind, BackupRow, DateTime, Day, Moment};
use hand_fs::{DirEntry, Error, File, OpenMode};
use hand_ui::{Str, text};
use hand_vault::stamp::Stamp;
use sha2::{Digest, Sha256};

/// Where they lie. The owner is to find them, so the folder is not hidden.
pub const FOLDER: &str = "/HandOS/Backups";
/// The one that is not finished.
const PART: &str = "/HandOS/Backups/new.part";
const END: &str = ".hbk";
/// Backups that the list has room for: the newest ones.
pub const MOST: usize = 24;
/// Entries of the folder that are looked at: a damaged card may lead in
/// circles.
const ENTRIES: u32 = 4000;

pub const SECTOR: usize = 4096;
const MAGIC: &[u8; 8] = b"HANDBAK1";
/// Of the form of the file.
const VERSION: u16 = 1;
/// Stores that the head has room for.
pub const PARTS: usize = 8;
/// So often the file is compared with the flash until nothing is new.
const PASSES: u32 = 30;

/// Kept of those at night: the last one of so many days, and of so many weeks.
const DAYS: usize = 7;
const WEEKS: usize = 4;
/// And of those that the owner has asked for, and those before a restore.
const BY_HAND: usize = 4;
const BEFORE: usize = 2;

/// What a store is called in the file. Numbers that were given stay.
pub mod id {
    pub const RECORDS: u32 = 1;
    pub const MESSAGES: u32 = 2;
    pub const SETTINGS: u32 = 3;
    pub const HOSTS: u32 = 4;
    pub const NETWORKS: u32 = 5;
    pub const GAMES: u32 = 6;
    pub const KEYBOARDS: u32 = 7;
}

/// A store in flash.
#[derive(Clone, Copy, Debug)]
pub struct Part<F> {
    pub id: u32,
    pub flash: F,
}

/// The name of a file in [`FOLDER`].
pub type Name = Str<40>;
/// And its path.
type Path = Str<64>;

/// Why there is no backup, or none that can be used. What was there is still
/// there. The numbers are places in `Strings::backup_failed`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Failed {
    /// None, or another one than before.
    NoCard = 0,
    /// It failed, or may only be read.
    Card,
    Full,
    /// The file is not whole any more, or none of ours.
    Damaged,
    /// A later HandOS has made it, or one with other stores.
    Newer,
    /// The flash does not do it.
    Flash,
    /// It changes faster than it can be written.
    Busy,
    /// The firmware is on trial, and the one before it lies where a restore
    /// needs room.
    Trial,
    /// The device was not unlocked since the start.
    Locked,
    /// Somebody wants the card for themselves. Nobody has to hear of it.
    Stopped,
}

impl From<put::Failed> for Failed {
    fn from(e: put::Failed) -> Self {
        match e {
            put::Failed::NoCard => Self::NoCard,
            put::Failed::Full => Self::Full,
            put::Failed::Missing | put::Failed::Path | put::Failed::Changed => Self::Damaged,
            _ => Self::Card,
        }
    }
}

impl<E> From<Error<E>> for Failed {
    fn from(e: Error<E>) -> Self {
        put::Failed::from(e).into()
    }
}

/// What a file says about itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Head {
    pub kind: BackupKind,
    /// As the owner's clock showed it; not [`Moment::is_known`] if it was not
    /// set.
    pub at: Moment,
    pub version: Str<24>,
    /// Events, contacts, tasks and notes that can be seen without a PIN.
    pub counts: [u16; 4],
    /// The [`Stamp::id`] of the lock that it was made under.
    pub lock: [u8; 8],
    /// The half of the master key for the recovery code.
    pub recovery: Option<[u8; 80]>,
    /// The stores in their order: what, and how long. 0 is none.
    pub parts: [(u32, u32); PARTS],
    /// Of all of them.
    digest: [u8; 32],
    tag: [u8; 32],
}

/// What is said about a new one.
#[derive(Clone, Copy, Debug)]
pub struct About {
    pub kind: BackupKind,
    pub at: Moment,
    pub version: Str<24>,
    pub counts: [u16; 4],
    pub recovery: Option<[u8; 80]>,
}

const RECOVERY: usize = 64;
const TEXT: usize = RECOVERY + 80;
const TABLE: usize = TEXT + 24;
const DIGEST: usize = TABLE + 8 * PARTS;
const TAG: usize = DIGEST + 32;
const SUM: usize = SECTOR - 32;

impl Head {
    fn encode(&self, b: &mut [u8; SECTOR]) {
        b.fill(0);
        b[..8].copy_from_slice(MAGIC);
        b[8..10].copy_from_slice(&VERSION.to_le_bytes());
        b[10] = self.kind as u8;
        b[11] = self.recovery.is_some().into();
        b[12..16].copy_from_slice(&self.at.day.to_le_bytes());
        b[16..18].copy_from_slice(&self.at.minute.to_le_bytes());
        for (to, n) in b[24..].chunks_mut(2).zip(self.counts) {
            to.copy_from_slice(&n.to_le_bytes());
        }
        b[40..48].copy_from_slice(&self.lock);
        if let Some(r) = &self.recovery {
            b[RECOVERY..TEXT].copy_from_slice(r);
        }
        b[TEXT..][..self.version.len()].copy_from_slice(self.version.as_bytes());
        for (to, (id, len)) in b[TABLE..].as_chunks_mut::<8>().0.iter_mut().zip(self.parts) {
            to[..4].copy_from_slice(&id.to_le_bytes());
            to[4..].copy_from_slice(&len.to_le_bytes());
        }
        b[DIGEST..TAG].copy_from_slice(&self.digest);
        b[TAG..TAG + 32].copy_from_slice(&self.tag);
        let sum = Sha256::digest(&b[..SUM]);
        b[SUM..].copy_from_slice(&sum);
    }

    /// Of a file of this size. What is refused says nothing that could be
    /// believed.
    fn decode(b: &[u8; SECTOR], size: u64) -> Result<Self, Failed> {
        let bad = Failed::Damaged;
        if &b[..8] != MAGIC || Sha256::digest(&b[..SUM])[..] != b[SUM..] {
            return Err(bad);
        }
        if b[8..10] != VERSION.to_le_bytes() {
            return Err(Failed::Newer);
        }
        let word = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let half = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        let kind = *BackupKind::ALL.get(usize::from(b[10])).ok_or(bad)?;
        let at = Moment { day: word(12).cast_signed(), minute: half(16).min(24 * 60 - 1) };
        // Nobody can have made it on a day that no calendar here has.
        let at = if (0..100_000).contains(&at.day) { at } else { Moment::default() };
        let text = &b[TEXT..TABLE];
        let text = text.split(|c| *c == 0).next().unwrap_or(text);
        let text = core::str::from_utf8(text).map_err(|_| bad)?;
        let mut parts = [(0, 0); PARTS];
        let mut all = SECTOR as u64;
        for (i, p) in parts.iter_mut().enumerate() {
            *p = (word(TABLE + 8 * i), word(TABLE + 8 * i + 4));
            if !p.1.is_multiple_of(SECTOR as u32) {
                return Err(bad);
            }
            all += u64::from(p.1);
        }
        let twice = |i: usize| parts[i].0 != 0 && parts[..i].iter().any(|p| p.0 == parts[i].0);
        if all != size || (0..PARTS).any(twice) {
            return Err(bad);
        }
        Ok(Self {
            kind,
            at,
            version: text.into(),
            counts: [half(24), half(26), half(28), half(30)],
            lock: *b[40..].first_chunk().ok_or(bad)?,
            recovery: if b[11] == 0 { None } else { b[RECOVERY..].first_chunk().copied() },
            parts,
            digest: *b[DIGEST..].first_chunk().ok_or(bad)?,
            tag: *b[TAG..].first_chunk().ok_or(bad)?,
        })
    }

    /// What the tag is about: all that is said here, and by the digest all
    /// that follows.
    fn said(&self, b: &mut [u8; SECTOR]) {
        Self { tag: [0; 32], ..*self }.encode(b);
    }

    /// Whether the lock of this stamp has made the file, and nobody has changed
    /// it since. `b` is for work.
    #[must_use]
    pub fn is_by(&self, stamp: &Stamp, b: &mut [u8; SECTOR]) -> bool {
        self.said(b);
        self.lock == stamp.id && stamp.fits(&b[..SUM], &self.tag)
    }
}

/// What the work here needs in memory, 14 KB. For PSRAM.
pub struct Memory {
    pieces: [[u8; SECTOR]; 2],
    entry: DirEntry,
    list: Book,
}

/// The same, or a part of it that somebody else has for a time.
pub struct Room<'a> {
    pub pieces: &'a mut [[u8; SECTOR]; 2],
    pub entry: &'a mut DirEntry,
    /// For [`look`]: the one that [`Backups`] shows.
    pub list: &'a Book,
}

/// A list that two threads share, as it is large.
pub struct Book(Mutex<Cs, RefCell<List>>);

impl Default for Book {
    fn default() -> Self {
        Self(Mutex::new(RefCell::new(List::EMPTY)))
    }
}

impl Book {
    /// Only for a moment.
    pub fn with<T>(&self, f: impl FnOnce(&mut List) -> T) -> T {
        self.0.lock(|l| f(&mut l.borrow_mut()))
    }
}

impl Memory {
    #[must_use]
    pub fn new() -> Self {
        Self { pieces: [[0; SECTOR]; 2], entry: DirEntry::new(), list: Book::default() }
    }

    pub fn room(&mut self) -> Room<'_> {
        Room { pieces: &mut self.pieces, entry: &mut self.entry, list: &self.list }
    }
}

impl Default for Memory {
    fn default() -> Self {
        Self::new()
    }
}

/// How far somebody has come, in thousandths.
fn mille(done: u64, all: u64) -> u16 {
    (done * 1000 / all.max(1)).min(1000) as u16
}

fn path_of(name: &str) -> Path {
    text!("{FOLDER}/{name}")
}

/// Fills `out` from this place of the file.
async fn read_at(cards: &mut impl Cards, file: &mut File, at: u64, out: &mut [u8]) -> Result<(), Failed> {
    let n = cards
        .with(async |card| {
            file.set_position(at);
            Ok(card.read_exact_or_eof(file, out).await?)
        })
        .await?;
    if n == out.len() { Ok(()) } else { Err(Failed::Damaged) }
}

async fn write_at(cards: &mut impl Cards, file: &mut File, at: u64, piece: &[u8]) -> Result<(), Failed> {
    let done = cards.with(async |card| {
        file.set_position(at);
        Ok(write_all(card, file, piece).await?)
    });
    Ok(done.await?)
}

async fn open(cards: &mut impl Cards, name: &str) -> Result<File, Failed> {
    Ok(cards.with(async |card| Ok(card.open(&path_of(name), OpenMode::Read).await?)).await?)
}

/// Its head, with the size that it has to have.
async fn head_of(cards: &mut impl Cards, file: &mut File, b: &mut [u8; SECTOR]) -> Result<Head, Failed> {
    let size = file.size();
    if size < SECTOR as u64 {
        return Err(Failed::Damaged);
    }
    read_at(cards, file, 0, b).await?;
    Head::decode(b, size)
}

/// Makes a backup of these stores, and then deletes those that are not kept any
/// more. `stop`: somebody wants the card for themselves.
///
/// # Errors
/// Why not. What was there before is still there.
pub async fn make<F: NorFlash>(
    cards: &mut impl Cards,
    parts: &mut [Part<F>],
    about: &About,
    stamp: &Stamp,
    room: &mut Room<'_>,
    mut tell: impl FnMut(u16),
    stop: impl Fn() -> bool,
) -> Result<Name, Failed> {
    let mut table = [(0, 0); PARTS];
    for (t, p) in table.iter_mut().zip(parts.iter()) {
        *t = (p.id, p.flash.capacity() as u32);
    }
    let all: u64 = parts.iter().map(|p| p.flash.capacity() as u64).sum();
    let mut file = begin(cards, all + SECTOR as u64, &stop).await?;
    let done = async {
        // The first sector stays empty until the rest is there.
        room.pieces[1].fill(0);
        write_at(cards, &mut file, 0, &room.pieces[1]).await?;
        let digest = copy(cards, parts, &mut file, all, room, &mut tell, &stop).await?;
        let mut head = Head {
            kind: about.kind,
            at: about.at,
            version: about.version,
            counts: about.counts,
            lock: stamp.id,
            recovery: about.recovery,
            parts: table,
            digest,
            tag: [0; 32],
        };
        head.said(&mut room.pieces[0]);
        head.tag = stamp.tag(&room.pieces[0][..SUM]).map_err(|_| Failed::Locked)?;
        head.encode(&mut room.pieces[0]);
        write_at(cards, &mut file, 0, &room.pieces[0]).await?;
        cards.with(async |card| Ok(card.flush_file(&mut file).await?)).await?;
        read_at(cards, &mut file, 0, &mut room.pieces[1]).await?;
        if room.pieces[1] == room.pieces[0] { Ok(()) } else { Err(Failed::Card) }
    };
    let done = done.await;
    // Also one that failed: so that its entry says which clusters are to be freed.
    let closed = cards.with(async |card| Ok(card.close(file).await?)).await.map_err(Failed::from);
    let done = match done.and(closed) {
        Ok(()) => give_name(cards, about).await,
        Err(e) => Err(e),
    };
    match done {
        Ok(name) => {
            tell(1000);
            // If that fails, there are more than there could be.
            _ = prune(cards, &name, about.at.day, stamp, room).await;
            Ok(name)
        }
        Err(e) => {
            _ = cards.with(async |card| Ok(card.remove(PART).await?)).await;
            Err(e)
        }
    }
}

/// An empty file with enough room on the card behind it.
async fn begin(cards: &mut impl Cards, size: u64, stop: &impl Fn() -> bool) -> Result<File, Failed> {
    loop {
        if stop() {
            return Err(Failed::Stopped);
        }
        let begun = cards.with(async |card| {
            if card.is_read_only() {
                return Err(put::Failed::Card);
            }
            for (i, _) in FOLDER.match_indices('/').skip(1) {
                put::make(card, &FOLDER[..i]).await?;
            }
            put::make(card, FOLDER).await?;
            // What a cut has left.
            match card.remove(PART).await {
                Ok(()) | Err(Error::NotFound) => {}
                Err(e) => return Err(e.into()),
            }
            match card.free_bytes_step().await {
                // On some cards the room has to be counted first, which takes many turns.
                Err(Error::Again) => return Ok(None),
                free => {
                    if free? < size {
                        return Err(put::Failed::Full);
                    }
                }
            }
            Ok(Some(card.open(PART, OpenMode::CreateNew).await?))
        });
        if let Some(file) = begun.await? {
            return Ok(file);
        }
    }
}

/// Copies the stores behind the head until flash and card are the same, and
/// gives the hash of it.
async fn copy<F: NorFlash>(
    cards: &mut impl Cards,
    parts: &mut [Part<F>],
    file: &mut File,
    all: u64,
    room: &mut Room<'_>,
    tell: &mut impl FnMut(u16),
    stop: &impl Fn() -> bool,
) -> Result<[u8; 32], Failed> {
    for pass in 0..PASSES {
        let (mut at, mut same, mut hash) = (0, pass > 0, Sha256::new());
        for p in parts.iter_mut() {
            for from in (0..p.flash.capacity()).step_by(SECTOR) {
                if stop() {
                    return Err(Failed::Stopped);
                }
                p.flash.read(from as u32, &mut room.pieces[0]).await.map_err(|_| Failed::Flash)?;
                let place = at + SECTOR as u64;
                if pass > 0 {
                    read_at(cards, file, place, &mut room.pieces[1]).await?;
                }
                if pass == 0 || room.pieces[0] != room.pieces[1] {
                    same = false;
                    write_at(cards, file, place, &room.pieces[0]).await?;
                }
                hash.update(&room.pieces[0][..]);
                at += SECTOR as u64;
                // The first two passes are nearly always all.
                tell(mille(u64::from(pass.min(1)) * all + if pass < 2 { at } else { all }, 2 * all).min(999));
            }
        }
        if same {
            return Ok(hash.finalize().into());
        }
    }
    Err(Failed::Busy)
}

/// The file is whole: it gets the name by which the owner knows it.
async fn give_name(cards: &mut impl Cards, about: &About) -> Result<Name, Failed> {
    let mut first: Name = Str::new();
    if about.at.is_known() {
        let DateTime { year, month, day, hour, minute, .. } = DateTime::at(about.at);
        _ = write!(first, "{year:04}-{month:02}-{day:02} {hour:02}.{minute:02}");
    } else {
        first.push_str("No date");
    }
    let named = cards.with(async |card| {
        for n in 1..1000 {
            let name: Name = if n == 1 { text!("{first}{END}") } else { text!("{first} {n}{END}") };
            let path = path_of(&name);
            if card.exists(&path).await? {
                continue;
            }
            card.rename(PART, &path).await?;
            card.flush().await?;
            return Ok(name);
        }
        Err(put::Failed::Exists)
    });
    Ok(named.await?)
}

/// One of the list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Found {
    pub name: Name,
    pub row: BackupRow,
    /// [`Head::recovery`].
    pub recovery: Option<[u8; 80]>,
}

/// The backups on a card, the newest first.
#[derive(Clone, Copy, Debug)]
pub struct List {
    all: [Option<Found>; MOST],
}

impl List {
    pub const EMPTY: Self = Self { all: [None; MOST] };

    #[must_use]
    pub fn get(&self, i: usize) -> Option<&Found> {
        self.all.get(i)?.as_ref()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Found> {
        self.all.iter().flatten()
    }

    /// The oldest one falls out behind.
    fn put(&mut self, new: Found) {
        // By name too, for two of the same minute: "… 2.hbk" came later.
        let key = |f: &Found| (f.row.at, f.name.len(), f.name);
        let at = self.all.iter().position(|o| {
            o.as_ref().is_none_or(|o| {
                let (a, b) = (key(o), key(&new));
                (a.0, a.1, a.2.as_str()) < (b.0, b.1, b.2.as_str())
            })
        });
        if let Some(rest) = at.and_then(|i| self.all.get_mut(i..)) {
            rest.rotate_right(1);
            rest[0] = Some(new);
        }
    }
}

/// Reads what is in the folder. A file that is damaged at its beginning, or
/// too new, is shown as such.
///
/// # Errors
/// Those of the card. That there is no folder is none.
pub async fn look(cards: &mut impl Cards, stamp: Option<&Stamp>, room: &mut Room<'_>) -> Result<(), Failed> {
    room.list.with(|l| *l = List::EMPTY);
    let opened = cards.with(async |card| match card.open_dir(FOLDER).await {
        Ok(at) => Ok(Some(at)),
        Err(Error::NotFound | Error::NotADirectory) => Ok(None),
        Err(e) => Err(e.into()),
    });
    let Some(mut at) = opened.await? else { return Ok(()) };
    for _ in 0..ENTRIES {
        let Room { pieces: [here, _], entry, list } = &mut *room;
        let next = cards.with(async |card| {
            if !card.read_dir(&mut at, entry).await? {
                return Ok(None);
            }
            let name = entry.name();
            let ends = name.len().checked_sub(END.len()).and_then(|n| name.get(n..));
            let ours = !entry.is_dir() && !name.starts_with('.') && ends.is_some_and(|e| e.eq_ignore_ascii_case(END));
            let whole: Name = name.into();
            if !ours || whole.as_str() != name {
                return Ok(Some(None));
            }
            let mut file = card.open_entry(entry)?;
            let n = card.read_exact_or_eof(&mut file, here).await?;
            Ok(Some(Some((whole, if n == SECTOR { file.size() } else { 0 }))))
        });
        let Some(found) = next.await? else { break };
        let Some((name, size)) = found else { continue };
        let head = Head::decode(here, size);
        let recovery = head.ok().and_then(|h| h.recovery);
        let row = match head {
            Ok(h) => BackupRow {
                at: h.at,
                kind: h.kind,
                own: stamp.map(|s| s.id == h.lock),
                by_code: h.recovery.is_some(),
                counts: h.counts,
                version: h.version,
                fit: BackupFit::Good,
            },
            Err(Failed::Newer) => BackupRow { fit: BackupFit::Newer, ..BackupRow::UNKNOWN },
            Err(_) => BackupRow { fit: BackupFit::Damaged, ..BackupRow::UNKNOWN },
        };
        list.with(|l| l.put(Found { name, row, recovery }));
    }
    Ok(())
}

/// Which of these may go, the newest first: those of the same kind, all known.
/// `week` and `day` are of the present, `new` is one that stays.
fn is_kept(list: &List, i: usize, today: Day) -> bool {
    let Some(f) = list.get(i) else { return true };
    let newer = || list.iter().take(i).filter(|o| o.row.kind == f.row.kind && o.row.own == Some(true));
    let limit = match f.row.kind {
        BackupKind::ByHand => BY_HAND,
        BackupKind::Before => BEFORE,
        BackupKind::Night => {
            // Of a time that has not come: the clock was wrong, now or then.
            // Such a one must not push out the others.
            if f.row.at.day > today {
                return true;
            }
            // Monday is the first day of a week; 1970 began with a Thursday.
            let week = |d: Day| (d + 3).div_euclid(7);
            let first_of = |same: fn(Day) -> Day, most: usize| {
                let mut seen = 0;
                let mut last = None;
                for o in newer().filter(|o| o.row.at.day <= today) {
                    let n = same(o.row.at.day);
                    if last != Some(n) {
                        (seen, last) = (seen + 1, Some(n));
                    }
                }
                last != Some(same(f.row.at.day)) && seen < most
            };
            return first_of(|d| d, DAYS) || first_of(week, WEEKS);
        }
    };
    newer().count() < limit
}

/// Deletes what is too old, but nothing of another device or lock, and nothing
/// that it does not understand.
async fn prune(
    cards: &mut impl Cards,
    new: &str,
    today: Day,
    stamp: &Stamp,
    room: &mut Room<'_>,
) -> Result<(), Failed> {
    look(cards, Some(stamp), room).await?;
    for i in 0..MOST {
        let old = room.list.with(|list| {
            let f = list.get(i)?;
            let ours = f.row.own == Some(true) && f.name.as_str() != new;
            (ours && !is_kept(list, i, today)).then_some(f.name)
        });
        if let Some(name) = old {
            cards.with(async |card| Ok(card.remove(&path_of(&name)).await?)).await?;
        }
    }
    Ok(cards.with(async |card| Ok(card.flush().await?)).await?)
}

/// Reads all of a file and compares it with its head.
///
/// # Errors
/// What is wrong with it.
pub async fn check(
    cards: &mut impl Cards,
    name: &str,
    stamp: Option<&Stamp>,
    room: &mut Room<'_>,
    mut tell: impl FnMut(u16),
) -> Result<Head, Failed> {
    let mut file = open(cards, name).await?;
    let head = head_of(cards, &mut file, &mut room.pieces[0]).await?;
    if let Some(s) = stamp.filter(|s| s.id == head.lock)
        && !head.is_by(s, &mut room.pieces[0])
    {
        return Err(Failed::Damaged);
    }
    let (mut hash, size) = (Sha256::new(), file.size());
    for at in (SECTOR as u64..size).step_by(SECTOR) {
        read_at(cards, &mut file, at, &mut room.pieces[0]).await?;
        hash.update(&room.pieces[0][..]);
        tell(mille(at, size));
    }
    if hash.finalize()[..] == head.digest { Ok(head) } else { Err(Failed::Damaged) }
}

//! A file that comes from a computer over the serial port, onto the card. For
//! the bench: without pairing, so it is not in a release.
//!
//! The computer first says the path and the size to the console, and then
//! opens a session as for the sync ([`hand_sync::port`]). What follows are
//! pieces, each with its place and a check sum; the device answers each.
//!
//! ```text
//! computer  0xf5 'P'  length u16  place u64  crc32 of the piece  bytes
//!           0xf5 'E'  0           size u64   crc32 of the file
//! device    0xf5 'K'  0           place u64  0     goes on from there
//!           0xf5 'R'  0           place u64  0     damaged: again from there
//!           0xf5 'X'  why         0          0     that was all
//! ```
//!
//! Numbers have their lowest byte first. The file is made in [`FOLDER`], and
//! moved to its place when all of it is there and its check sum is right.
//! Nothing is replaced. [`Put`] does that for [`crate::incoming`] too, where
//! the owner can agree to more.

use crate::folder::{Path, below};
use crate::real::{drawer, real};
use crate::waste;
use embassy_time::{Duration, with_timeout};
use embedded_io_async::{Read, Write};
use hand_apps::services::{Drawer, Moment};
use hand_books::zip::crc32;
use hand_fs::unicode::eq_ignore_case;
use hand_fs::{BlockDevice, DirEntry, Error, File, OpenMode, Removal, Volume};

/// Not that of [`crate::carry`], which is emptied while this one is in use if
/// the owner stops a copy.
pub const FOLDER: &str = "/.handos/put";
/// The longest piece.
pub const PIECE: usize = 4096;
const HEAD: usize = 16;
const MARK: u8 = 0xf5;
/// So often in a row a piece may come damaged.
const TRIES: u32 = 8;
/// So long may the computer say nothing. It may have been stopped.
const PATIENCE: Duration = Duration::from_secs(10);

/// Why there is no file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Failed {
    /// None, or another one than before.
    NoCard = 1,
    /// Only read, or full, or it failed.
    Card = 2,
    Full = 3,
    /// Something of this name is there already.
    Exists = 4,
    /// Not a path for a file on the card, or its folder is not there.
    Path = 5,
    /// The computer has gone, or says something else.
    Line = 6,
    /// All came, and it is not what the computer has.
    Sum = 7,
    /// Not there.
    Missing = 8,
    /// Not any more what it was a moment ago.
    Changed = 9,
}

impl<E> From<Error<E>> for Failed {
    fn from(e: Error<E>) -> Self {
        match e {
            Error::NoSpace | Error::DirectoryFull | Error::FileTooLarge => Failed::Full,
            Error::AlreadyExists => Failed::Exists,
            Error::NotFound | Error::NotADirectory | Error::InvalidName | Error::NameTooLong => Failed::Path,
            _ => Failed::Card,
        }
    }
}

/// Lends the card for one step. The screens have it in between.
pub trait Cards {
    type Device: BlockDevice;
    /// [`Failed::NoCard`] if it is not the one of the first call any more.
    fn with<T>(
        &mut self,
        f: impl AsyncFnOnce(&mut Volume<'_, Self::Device>) -> Result<T, Failed>,
    ) -> impl Future<Output = Result<T, Failed>>;
    /// Bytes of the picture of a message from `at` on, which lies on no card: how many there were, 0 at its end. `None`
    /// if it is not there, or not any more.
    fn letter(&mut self, _number: u32, _at: usize, _out: &mut [u8]) -> Option<usize> {
        None
    }
}

/// A card that nobody else uses.
pub struct Held<'a, 'v, D: BlockDevice>(pub &'a mut Volume<'v, D>);

impl<D: BlockDevice> Cards for Held<'_, '_, D> {
    type Device = D;
    async fn with<T>(&mut self, f: impl AsyncFnOnce(&mut Volume<'_, D>) -> Result<T, Failed>) -> Result<T, Failed> {
        f(self.0).await
    }
}

/// What one file needs. For PSRAM.
pub struct Memory {
    piece: [u8; PIECE],
    path: [u8; 1024],
    /// The rest is made of numbers.
    pub entry: DirEntry,
}

impl Memory {
    #[must_use]
    pub const fn new() -> Self {
        Self { piece: [0; PIECE], path: [0; 1024], entry: DirEntry::new() }
    }
}

impl Default for Memory {
    fn default() -> Self {
        Self::new()
    }
}

/// One file on its way.
pub struct Put {
    to: Path,
    at: Path,
    size: u64,
    file: Option<File>,
    done: u64,
    /// Takes the place of another file, with the time for the trash.
    pub(crate) replaces: Option<Option<Moment>>,
}

/// Whether something that has the wished name may go to the trash.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Old {
    Stays,
    Goes(Option<Moment>),
}

/// Whether this may be the path of a file of the owner's.
pub(crate) fn split(path: &str) -> Option<(&str, &str)> {
    let (folder, name) = path.strip_prefix('/').and_then(|_| path.rsplit_once('/'))?;
    let good = path.split('/').skip(1).all(|p| !p.is_empty() && !p.starts_with('.'));
    good.then_some((folder, name))
}

impl Put {
    /// Makes the folders that `path` needs, and an empty file elsewhere. What
    /// an earlier one has left is deleted.
    ///
    /// # Errors
    /// If there cannot be such a file.
    pub async fn begin(cards: &mut impl Cards, path: &str, size: u64, m: &mut Memory) -> Result<Self, Failed> {
        Self::begin_in(FOLDER, cards, path, size, Old::Stays, m).await
    }

    /// `makes` is the folder where it is made, of which nobody else has
    /// anything open: it is emptied.
    pub(crate) async fn begin_in(
        makes: &str,
        cards: &mut impl Cards,
        path: &str,
        size: u64,
        old: Old,
        m: &mut Memory,
    ) -> Result<Self, Failed> {
        let (folder, name) = split(path).ok_or(Failed::Path)?;
        let to: Path = path.into();
        let at = below(makes, name).filter(|_| to.len() == path.len()).ok_or(Failed::Path)?;
        let Memory { path: room, entry, .. } = m;
        let mut replaces = None;
        let mut removal = Removal::START;
        let mut file = None;
        while file.is_none() {
            let begin = async |card: &mut Volume<'_, _>| {
                if card.is_read_only() {
                    return Err(Failed::Card);
                }
                // On some cards the room has to be counted first, which takes many turns.
                if matches!(card.free_bytes_step().await, Err(Error::Again)) {
                    return Ok(None);
                }
                if card.exists(&to).await? {
                    let Old::Goes(now) = old else { return Err(Failed::Exists) };
                    if !can_go(card, &to, entry).await? {
                        return Err(Failed::Exists);
                    }
                    replaces = Some(now);
                }
                if card.exists(makes).await? {
                    let done = card.remove_tree_step(&mut removal, makes, room, entry).await;
                    if matches!(done, Err(Error::Again)) {
                        return Ok(None);
                    }
                    done?;
                }
                for d in ["/.handos", makes] {
                    make(card, d).await?;
                }
                // Only now: the short name of our own folder exists since then.
                let mut found = Path::new();
                real(card, folder, entry, &mut found).await?;
                if !eq_ignore_case(&found, folder) {
                    return Err(Failed::Path);
                }
                for (i, _) in folder.match_indices('/').skip(1) {
                    make(card, &folder[..i]).await?;
                }
                if !folder.is_empty() {
                    make(card, folder).await?;
                    // It may be a file.
                    card.open_dir(folder).await?;
                }
                if card.free_bytes().await? < size {
                    return Err(Failed::Full);
                }
                Ok(Some(card.open(&at, OpenMode::CreateNew).await?))
            };
            file = cards.with(begin).await?;
        }
        Ok(Self { to, at, size, file, done: 0, replaces })
    }

    /// Takes the file from `line`, which belongs to this session alone.
    ///
    /// # Errors
    /// If it did not come whole, or could not be kept. The computer has heard
    /// why, if it is still there, and nothing is left on the card.
    pub async fn run<S: Read + Write>(
        mut self,
        cards: &mut impl Cards,
        line: &mut S,
        m: &mut Memory,
    ) -> Result<(), Failed> {
        let done = self.receive(cards, line, m).await;
        if done.is_err() {
            self.forget(cards).await;
        }
        let why = done.map_or_else(|f| f as u16, |()| 0);
        let said = answer(line, b'X', why, self.done).await;
        // It is there, also if nobody hears of it any more.
        if done.is_ok() { Ok(()) } else { done.and(said) }
    }

    /// Nobody sends it.
    pub async fn stop(mut self, cards: &mut impl Cards) {
        self.forget(cards).await;
    }

    async fn receive<S: Read + Write>(
        &mut self,
        cards: &mut impl Cards,
        line: &mut S,
        m: &mut Memory,
    ) -> Result<(), Failed> {
        let (mut bad, mut whole) = (0, 0);
        loop {
            let mut h = [0; HEAD];
            hear(line, &mut h).await?;
            let len = usize::from(u16::from_le_bytes([h[2], h[3]]));
            let place = h[4..12].iter().rev().fold(0, |n, b| n << 8 | u64::from(*b));
            let sum = u32::from_le_bytes([h[12], h[13], h[14], h[15]]);
            // The line is one that loses and damages nothing. If the head is
            // wrong, nobody knows where the next one begins.
            if h[0] != MARK || len > PIECE {
                return Err(Failed::Line);
            }
            let piece = &mut m.piece[..len];
            hear(line, piece).await?;
            if h[1] == b'E' && len == 0 {
                if (place, self.done) != (self.size, self.size) || sum != whole {
                    return Err(Failed::Sum);
                }
                return self.finish(cards, &mut 0, m).await;
            }
            if h[1] != b'P' || len == 0 {
                return Err(Failed::Line);
            }
            if place != self.done || crc32(0, piece) != sum {
                bad += 1;
                if bad == TRIES {
                    return Err(Failed::Line);
                }
                answer(line, b'R', 0, self.done).await?;
                continue;
            }
            bad = 0;
            self.piece(cards, piece).await?;
            whole = crc32(whole, piece);
            answer(line, b'K', 0, self.done).await?;
        }
    }

    /// The file becomes longer by so much than was said at the beginning.
    pub(crate) fn grow(&mut self, by: usize) {
        self.size += by as u64;
    }

    pub(crate) async fn piece(&mut self, cards: &mut impl Cards, piece: &[u8]) -> Result<(), Failed> {
        if self.size - self.done < piece.len() as u64 {
            return Err(Failed::Sum);
        }
        let file = self.file.as_mut().ok_or(Failed::Card)?;
        cards
            .with(async |card| {
                let mut rest = piece;
                while !rest.is_empty() {
                    match card.write(file, rest).await? {
                        0 => return Err(Failed::Full),
                        n => rest = &rest[n..],
                    }
                }
                Ok(())
            })
            .await?;
        self.done += piece.len() as u64;
        Ok(())
    }

    /// All of it is there: moves it to its place. `next` is that of
    /// [`waste::exchange`].
    pub(crate) async fn finish(
        &mut self,
        cards: &mut impl Cards,
        next: &mut u32,
        m: &mut Memory,
    ) -> Result<(), Failed> {
        let file = self.file.take().ok_or(Failed::Card)?;
        let (at, to, replaces) = (&self.at, &self.to, self.replaces);
        cards
            .with(async |card| {
                card.close(file).await?;
                // The volume would replace one that came meanwhile.
                if card.exists(to).await? {
                    let Some(now) = replaces else { return Err(Failed::Exists) };
                    if !can_go(card, to, &mut m.entry).await? {
                        return Err(Failed::Exists);
                    }
                    return Ok(waste::exchange(card, to, at, next, now, &mut m.piece, &mut m.entry).await?);
                }
                card.rename(at, to).await?;
                Ok(card.flush().await?)
            })
            .await
    }

    /// What cannot be deleted now is deleted by the next one.
    async fn forget(&mut self, cards: &mut impl Cards) {
        let (file, at) = (self.file.take(), &self.at);
        _ = cards
            .with(async |card| {
                if let Some(f) = file {
                    // So that its entry says which clusters are to be freed.
                    _ = card.close(f).await;
                }
                card.remove(at).await?;
                Ok(card.flush().await?)
            })
            .await;
    }
}

/// Whether what is at `path` is a file that another one may take the place of.
/// The device itself writes recordings and tracks, perhaps just now.
pub(crate) async fn can_go<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    path: &str,
    e: &mut DirEntry,
) -> Result<bool, Failed> {
    let mut found = Path::new();
    let there = real(card, path, e, &mut found).await?;
    // By its short name it would be a file that the owner does not expect.
    Ok(there && !e.is_dir() && eq_ignore_case(&found, path) && drawer(&found) == Drawer::Other)
}

pub(crate) async fn make<D: BlockDevice>(card: &mut Volume<'_, D>, folder: &str) -> Result<(), Failed> {
    match card.create_dir(folder).await {
        Ok(()) | Err(Error::AlreadyExists) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

async fn hear(line: &mut impl Read, to: &mut [u8]) -> Result<(), Failed> {
    match with_timeout(PATIENCE, line.read_exact(to)).await {
        Ok(Ok(())) => Ok(()),
        _ => Err(Failed::Line),
    }
}

async fn answer(line: &mut impl Write, what: u8, why: u16, place: u64) -> Result<(), Failed> {
    let mut h = [0; HEAD];
    (h[0], h[1]) = (MARK, what);
    h[2..4].copy_from_slice(&why.to_le_bytes());
    h[4..12].copy_from_slice(&place.to_le_bytes());
    line.write_all(&h).await.map_err(|_| Failed::Line)?;
    line.flush().await.map_err(|_| Failed::Line)
}

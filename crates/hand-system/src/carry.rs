//! Copies, moves and renames on the card, and makes folders.
//!
//! A copy is made in a folder of the system's own, `/.handos/copy`, and is
//! moved to its place when all of it is there. A card that is pulled out on
//! the way so has no half file among the owner's; what is left in that folder
//! is deleted when the card is there again.
//!
//! Nothing is ever replaced: a second "Pier.bmp" becomes "Pier (2).bmp".
//!
//! The marks of a recording lie in a file beside it and go along. For these two
//! moves there is a note on the card, with both paths of the recording: if the
//! power fails between them, the second one is made at the next start.

use crate::Work;
use crate::dictaphone::MARKS_FILE;
use crate::far::Source;
use crate::folder::{Path, below, find};
use crate::waste::{beside, is_sound, kind, may_have_marks, place_for};
use hand_apps::services::{Carried, Errand, Trouble};
use hand_fs::unicode::eq_ignore_case;
use hand_fs::{BlockDevice, DirCursor, DirEntry, Error, File, OpenMode, Removal, Volume};
use hand_ui::Str;

/// Where copies are made.
pub const FOLDER: &str = "/.handos/copy";
/// The note about a recording whose marks are to follow it.
const PAIR: &str = "/.handos/marks.was";
/// The first line of it, and the last: one that is cut off means nothing.
const HEAD: &str = "HandOS marks 1";
const END: &str = "end";
/// Folders inside each other that are copied. A damaged card may lead in
/// circles.
const DEEP: usize = 12;
/// Bytes that one step reads or writes.
const PIECE: usize = 6 * 512;
/// So often a long copy shows how far it is.
const TELL: u64 = 4 << 20;

/// Something in a folder, found again by its place and the beginning of its
/// name.
#[derive(Clone, Copy)]
struct Place {
    folder: Path,
    index: u32,
    name: Str<64>,
}

/// What takes one step.
#[derive(Clone, Copy)]
enum Quick {
    /// What was picked up goes into this folder.
    Move(Path),
    Rename(Place, Str<64>),
    Make(Path, Str<64>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stage {
    /// Nothing is being copied.
    Rest,
    Start,
    /// The next entry of the folder that is being copied.
    Walk,
    /// The contents of a file.
    Pour,
    /// The marks beside the recording that was copied.
    Marks,
    Finish,
}

/// See the [module's](self) description. For PSRAM.
pub(crate) struct Carrier {
    held: Option<(Place, bool)>,
    quick: Option<Quick>,
    stage: Stage,
    /// Where the copy goes in the end, and its name.
    to: Path,
    name: Path,
    /// What is being written now.
    at: Path,
    /// From and to; for the marks too, when their turn comes.
    paths: [Path; 2],
    ways: [Option<DirCursor>; DEEP],
    depth: usize,
    files: Option<(File, File)>,
    buf: [u8; PIECE],
    filled: usize,
    /// Bytes copied, and those that the screen knows of.
    bytes: u64,
    told: u64,
    /// The folder of copies may have something in it.
    litter: bool,
    removal: Removal,
    /// The note about marks may be there.
    pair: bool,
    /// What is copied has marks, and they are not copied yet.
    marked: bool,
    path: [u8; 1100],
}

/// Whether there are marks beside the recording `from`. `marks` is overwritten.
async fn has_marks<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    e: &DirEntry,
    from: &str,
    marks: &mut Path,
) -> Result<bool, Error<D::Error>> {
    let folder = from.rsplit_once('/').map_or("", |p| p.0);
    *marks = beside(from);
    Ok(may_have_marks(kind(folder, e.name(), e.is_dir())) && card.exists(marks).await?)
}

/// Notes that the marks of `from` are to follow it to `to`.
async fn note<D: BlockDevice>(card: &mut Volume<'_, D>, from: &str, to: &str) -> Result<(), Error<D::Error>> {
    match card.create_dir("/.handos").await {
        Ok(()) | Err(Error::AlreadyExists) => {}
        Err(e) => return Err(e),
    }
    let mut f = card.open(PAIR, OpenMode::Truncate).await?;
    for part in [HEAD, "\n", from, "\n", to, "\n", END, "\n"] {
        let mut rest = part.as_bytes();
        while !rest.is_empty() {
            match card.write(&mut f, rest).await? {
                0 => return Err(Error::NoSpace),
                n => rest = &rest[n..],
            }
        }
    }
    card.close(f).await?;
    card.flush().await
}

/// The two paths out of a note. It may have been written by anybody.
fn read_note(b: &[u8]) -> Option<(&str, &str)> {
    let mut lines = core::str::from_utf8(b).ok()?.lines();
    let (head, from, to, end) = (lines.next()?, lines.next()?, lines.next()?, lines.next()?);
    let ours = is_sound(from) || from.strip_prefix(FOLDER).is_some_and(is_sound);
    (head == HEAD && end == END && ours && is_sound(to)).then_some((from, to))
}

/// What the owner reads of an error.
pub(crate) fn trouble<E>(e: &Error<E>) -> Trouble {
    match e {
        Error::NoSpace | Error::DirectoryFull => Trouble::Full,
        Error::NotFound | Error::NotADirectory | Error::IsADirectory => Trouble::Gone,
        Error::NameTooLong | Error::InvalidName => Trouble::TooLong,
        Error::FileTooLarge => Trouble::TooLarge,
        Error::AlreadyExists => Trouble::Taken,
        Error::ReadOnly => Trouble::Protected,
        Error::Corrupt => Trouble::Damaged,
        _ => Trouble::Broken,
    }
}

impl Carrier {
    pub(crate) const fn new() -> Self {
        Self {
            held: None,
            quick: None,
            stage: Stage::Rest,
            to: Path::new(),
            name: Path::new(),
            at: Path::new(),
            paths: [Path::new(); 2],
            ways: [None; DEEP],
            depth: 0,
            files: None,
            buf: [0; PIECE],
            filled: 0,
            bytes: 0,
            told: 0,
            litter: false,
            removal: Removal::START,
            pair: false,
            marked: false,
            path: [0; 1100],
        }
    }

    /// Another card, or none.
    pub(crate) fn set_card(&mut self, there: bool) {
        (self.held, self.quick, self.stage, self.files) = (None, None, Stage::Rest, None);
        (self.litter, self.pair) = (there, there);
    }

    // -- for the screens ------------------------------------------------------

    pub(crate) fn carried(&self) -> Option<Carried> {
        let (p, copy) = self.held.as_ref()?;
        let done = (self.stage != Stage::Rest).then_some(self.told);
        Some(Carried { name: p.name.as_str().into(), copy: *copy, done })
    }

    pub(crate) fn to_send(&self) -> Option<Source> {
        let (p, copy) = self.held.as_ref()?;
        (*copy && !self.is_copying()).then_some((p.folder, p.index, p.name))
    }

    pub(crate) fn is_copying(&self) -> bool {
        self.stage != Stage::Rest
    }

    /// False while something is being copied.
    pub(crate) fn pick_up(&mut self, folder: &str, index: u32, name: &str, copy: bool) -> bool {
        let free = !self.is_copying() && !matches!(self.quick, Some(Quick::Move(_)));
        if free {
            self.held = Some((Place { folder: folder.into(), index, name: name.into() }, copy));
        }
        free
    }

    /// Whether `folder` is the folder that is to be moved, or is in it.
    pub(crate) fn is_into_itself(&self, folder: &str) -> bool {
        let Some((p, false)) = &self.held else { return false };
        let mut parts = folder.split('/');
        let own = p.folder.split('/').chain([p.name.as_str()]);
        own.into_iter().all(|o| parts.next().is_some_and(|x| eq_ignore_case(x, o)))
    }

    /// False if something else is to be done first.
    pub(crate) fn put_down(&mut self, folder: &str) -> bool {
        match self.held {
            Some((_, true)) if !self.is_copying() => (self.to, self.stage) = (folder.into(), Stage::Start),
            Some((_, false)) if self.quick.is_none() => self.quick = Some(Quick::Move(folder.into())),
            _ => return false,
        }
        true
    }

    /// Also stops a copy.
    pub(crate) fn let_go(&mut self) {
        self.litter |= self.is_copying();
        if !matches!(self.quick, Some(Quick::Move(_))) {
            (self.held, self.stage) = (None, Stage::Rest);
        }
    }

    pub(crate) fn rename(&mut self, folder: &str, index: u32, name: &str, new: &str) -> bool {
        let place = Place { folder: folder.into(), index, name: name.into() };
        self.wait(Quick::Rename(place, new.into()))
    }

    pub(crate) fn make(&mut self, folder: &str, name: &str) -> bool {
        self.wait(Quick::Make(folder.into(), name.into()))
    }

    fn wait(&mut self, q: Quick) -> bool {
        let free = self.quick.is_none();
        if free {
            self.quick = Some(q);
        }
        free
    }

    /// What is done next or now, and the name that the owner knows it by.
    pub(crate) fn errand(&self) -> Option<(Errand, Str<48>)> {
        let held = || self.held.as_ref().map(|h| h.0.name.as_str().into()).unwrap_or_default();
        Some(match &self.quick {
            Some(Quick::Move(_)) => (Errand::Move, held()),
            Some(Quick::Rename(p, _)) => (Errand::Rename, p.name.as_str().into()),
            Some(Quick::Make(_, name)) => (Errand::MakeFolder, name.as_str().into()),
            None if self.is_copying() => (Errand::Copy, held()),
            None => return None,
        })
    }

    pub(crate) fn has_quick(&self) -> bool {
        self.quick.is_some()
    }

    // -- on the card ------------------------------------------------------------

    /// Does what takes one step. The path of what is new there now.
    pub(crate) async fn act<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        e: &mut DirEntry,
    ) -> Result<Option<&Path>, Error<D::Error>> {
        let done = self.act_on(card, e).await;
        if let Some(Quick::Move(_)) = self.quick.take() {
            self.held = None;
        }
        Ok(done?.then_some(&self.paths[1]))
    }

    /// The same; true if something is new. By reference all along: these are
    /// too large for a future.
    async fn act_on<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        e: &mut DirEntry,
    ) -> Result<bool, Error<D::Error>> {
        if self.pair {
            self.follow(card).await?;
        }
        let [from, to] = &mut self.paths;
        let mut marked = false;
        match (&mut self.quick, &self.held) {
            (Some(Quick::Move(folder)), Some((p, _))) => {
                if eq_ignore_case(&p.folder, folder) {
                    return Ok(false);
                }
                find(card, &p.folder, p.index, &p.name, e).await?;
                *from = below(&p.folder, e.name()).ok_or(Error::NameTooLong)?;
                marked = has_marks(card, e, from, to).await?;
                place_for(card, folder, e.name(), to, marked).await?;
                if marked {
                    self.pair = true;
                    note(card, from, to).await?;
                }
                card.rename(from, to).await?;
            }
            (Some(Quick::Rename(p, new)), _) => {
                find(card, &p.folder, p.index, &p.name, e).await?;
                *from = below(&p.folder, e.name()).ok_or(Error::NameTooLong)?;
                marked = has_marks(card, e, from, to).await?;
                *to = below(&p.folder, new).ok_or(Error::NameTooLong)?;
                // The volume would replace the other one.
                if !eq_ignore_case(e.name(), new) && card.exists(to).await? {
                    return Err(Error::AlreadyExists);
                }
                if marked {
                    *to = beside(to);
                    if !eq_ignore_case(&beside(from), to) && card.exists(to).await? {
                        return Err(Error::AlreadyExists);
                    }
                    *to = below(&p.folder, new).ok_or(Error::NameTooLong)?;
                    self.pair = true;
                    note(card, from, to).await?;
                }
                card.rename(from, to).await?;
            }
            (Some(Quick::Make(folder, name)), _) => {
                *to = below(folder, name).ok_or(Error::NameTooLong)?;
                card.create_dir(to).await?;
            }
            _ => return Ok(false),
        }
        card.flush().await?;
        if marked {
            self.follow(card).await?;
        }
        Ok(true)
    }

    /// Moves the marks after the recording that the note is about, if it was
    /// moved, and takes the note away.
    async fn follow<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> Result<(), Error<D::Error>> {
        self.pair = false;
        let mut f = match card.open(PAIR, OpenMode::Read).await {
            Err(Error::NotFound) => return Ok(()),
            f => f?,
        };
        let len = card.read_exact_or_eof(&mut f, &mut self.path).await?;
        if card.is_read_only() {
            return Ok(());
        }
        if let Some((from, to)) = read_note(&self.path[..len]) {
            let [old, new] = &mut self.paths;
            (*old, *new) = (beside(from), beside(to));
            let moved = eq_ignore_case(from, to) || !card.exists(from).await?;
            let free = eq_ignore_case(old, new) || !card.exists(new).await?;
            // The end is missing where a path has no room for it.
            let free = free && new.ends_with(MARKS_FILE);
            if **old != **new && moved && free && card.exists(to).await? && card.exists(old).await? {
                match card.rename(old, new).await {
                    // Better there than nowhere.
                    Err(Error::NameTooLong) => {}
                    r => r?,
                }
                card.flush().await?;
            }
            // What was moved is the recording: its row is the one to show.
            *new = to.into();
        }
        card.remove(PAIR).await?;
        card.flush().await
    }

    /// One short piece of a copy. `Ok(true)` when it is done and in its place,
    /// [`Carrier::copied`].
    pub(crate) async fn step<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        e: &mut DirEntry,
    ) -> Result<(Work, bool), Error<D::Error>> {
        if self.pair {
            // Before the copies are cleared away: marks may be among them.
            self.follow(card).await?;
            return Ok((Work::More, false));
        }
        if self.litter {
            if let Some((_, f)) = self.files.take() {
                // So that its entry says which clusters are to be freed.
                _ = card.close(f).await;
            }
            if !card.is_read_only() && card.exists(FOLDER).await.unwrap_or(false) {
                let done = card.remove_tree_step(&mut self.removal, FOLDER, &mut self.path, e).await;
                if matches!(done, Err(Error::Again)) {
                    return Ok((Work::More, false));
                }
                _ = card.flush().await;
            }
            self.litter = false;
            return Ok((Work::More, false));
        }
        match self.stage {
            Stage::Rest => return Ok((Work::Idle, false)),
            Stage::Start => {
                self.start(card, e).await?;
                return Ok((Work::Changed, false));
            }
            Stage::Walk => self.walk(card, e).await?,
            Stage::Pour => self.pour(card).await?,
            Stage::Marks => self.take_marks(card).await?,
            Stage::Finish => {
                let to = &mut self.paths[1];
                *to = beside(&self.at);
                let marked = card.exists(to).await?;
                place_for(card, &self.to, &self.name, to, marked).await?;
                if marked {
                    self.pair = true;
                    note(card, &self.at, to).await?;
                }
                card.rename(&self.at, to).await?;
                card.flush().await?;
                if marked {
                    self.follow(card).await?;
                }
                (self.held, self.stage) = (None, Stage::Rest);
                return Ok((Work::Changed, true));
            }
        }
        let tell = self.bytes >= self.told + TELL;
        if tell {
            self.told = self.bytes;
        }
        Ok((if tell { Work::Changed } else { Work::More }, false))
    }

    /// Where the last copy is.
    pub(crate) fn copied(&self) -> &Path {
        &self.paths[1]
    }

    /// After something that could not be done.
    pub(crate) fn give_up(&mut self) {
        self.litter |= self.is_copying();
        (self.held, self.stage) = (None, Stage::Rest);
    }

    async fn start<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        e: &mut DirEntry,
    ) -> Result<(), Error<D::Error>> {
        (self.depth, self.filled, self.bytes, self.told) = (0, 0, 0, 0);
        let Some((p, _)) = &self.held else { return Err(Error::NotFound) };
        find(card, &p.folder, p.index, &p.name, e).await?;
        for d in ["/.handos", FOLDER] {
            match card.create_dir(d).await {
                Ok(()) | Err(Error::AlreadyExists) => {}
                Err(e) => return Err(e),
            }
        }
        self.paths[0] = below(&p.folder, e.name()).ok_or(Error::NameTooLong)?;
        let [from, marks] = &mut self.paths;
        self.marked = has_marks(card, e, from, marks).await?;
        (self.name, self.at) = (e.name().into(), FOLDER.into());
        self.enter(card, e).await
    }

    /// Begins with a file or folder, into the folder `at`.
    async fn enter<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, e: &DirEntry) -> Result<(), Error<D::Error>> {
        self.at = below(&self.at, e.name()).ok_or(Error::NameTooLong)?;
        if e.is_dir() {
            let slot = self.ways.get_mut(self.depth).ok_or(Error::NameTooLong)?;
            *slot = Some(card.dir_cursor(e)?);
            card.create_dir(&self.at).await?;
            self.depth += 1;
            self.stage = Stage::Walk;
        } else {
            let from = card.open_entry(e)?;
            self.files = Some((from, card.open(&self.at, OpenMode::CreateNew).await?));
            self.stage = Stage::Pour;
        }
        Ok(())
    }

    /// Back to the folder above; at the top all is done.
    fn leave(&mut self) {
        if self.depth == 0 {
            self.stage = if self.marked { Stage::Marks } else { Stage::Finish };
        } else {
            self.at = self.at.rsplit_once('/').map_or("", |p| p.0).into();
            self.stage = Stage::Walk;
        }
    }

    /// Copies the marks too, beside the copy.
    async fn take_marks<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> Result<(), Error<D::Error>> {
        (self.marked, self.stage) = (false, Stage::Finish);
        let Some((p, _)) = &self.held else { return Err(Error::NotFound) };
        self.paths[0] = below(&p.folder, &self.name).ok_or(Error::NameTooLong)?;
        let [recording, marks] = &mut self.paths;
        *marks = beside(recording);
        match card.open(marks, OpenMode::Read).await {
            Ok(from) => {
                *marks = beside(&self.at);
                self.files = Some((from, card.open(marks, OpenMode::CreateNew).await?));
                self.stage = Stage::Pour;
            }
            // Deleted meanwhile.
            Err(Error::NotFound) => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }

    async fn walk<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        e: &mut DirEntry,
    ) -> Result<(), Error<D::Error>> {
        let way = self.depth.checked_sub(1).and_then(|d| self.ways[d].as_mut());
        let Some(way) = way else {
            self.stage = Stage::Finish;
            return Ok(());
        };
        match card.read_dir_step(way, e).await {
            Err(Error::Again) => return Ok(()),
            Ok(true) => return self.enter(card, e).await,
            Ok(false) => {}
            Err(e) => return Err(e),
        }
        self.depth -= 1;
        self.leave();
        Ok(())
    }

    async fn pour<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> Result<(), Error<D::Error>> {
        let Some((from, to)) = &mut self.files else {
            self.leave();
            return Ok(());
        };
        if self.filled == 0 {
            self.filled = match card.read_step(from, &mut self.buf).await {
                Err(Error::Again) => return Ok(()),
                n => n?,
            };
            if self.filled == 0 {
                if from.position() < from.size() {
                    return Err(Error::Corrupt);
                }
                if let Some((_, to)) = self.files.take() {
                    card.close(to).await?;
                }
                self.leave();
            }
            return Ok(());
        }
        let mut done = 0;
        while done < self.filled {
            match card.write(to, &self.buf[done..self.filled]).await? {
                0 => return Err(Error::NoSpace),
                n => done += n,
            }
        }
        self.bytes += core::mem::take(&mut self.filled) as u64;
        Ok(())
    }
}

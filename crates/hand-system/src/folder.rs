//! The files on the card.
//!
//! The screens see one folder that was read before. What they want is done by
//! [`Folder::step`], a short piece at a time, by whoever has the card.
//!
//! What is deleted goes into the [trash](crate::waste) of the card. Copies are
//! made while nothing else is to be done on it.

use crate::Work;
use crate::carry::{Carrier, trouble};
use crate::far::Source;
use crate::joined::User;
use crate::listing::{NextList, Slot};
use crate::proof::Proof;
use crate::waste::{Bin, Order};
use core::cell::Cell;
use hand_apps::services::{CardFault, Carried, FileRow, Files, FolderState, Moment, NameFault, Space, Trouble};
use hand_fs::unicode::eq_ignore_case;
use hand_fs::{BlockDevice, DirCursor, DirEntry, Error, Volume};
use hand_ui::{Str, TextBuf};

/// Files that the list has room for. Of a larger folder these are the first
/// that the card has, in order.
pub const ROWS: usize = 800;
/// Entries that one step reads.
const AT_ONCE: usize = 24;
/// The marks of hidden files and those of another system.
pub(crate) const HIDDEN: u8 = 0x02 | 0x04;

pub(crate) type Path = Str<512>;

#[derive(Clone, Copy)]
struct Row {
    shown: FileRow,
    /// Its place in the folder, by which it is found again.
    index: u32,
}

/// The list that is shown; the trash; and what is carried from folder to
/// folder. For PSRAM, 97 KB.
pub struct Rows([Row; ROWS], Bin, Carrier);

impl Rows {
    #[must_use]
    pub const fn new() -> Self {
        let shown = FileRow { name: Str::new(), folder: false, bytes: 0 };
        Self([Row { shown, index: 0 }; ROWS], Bin::new(), Carrier::new())
    }
}

impl Default for Rows {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Wish {
    /// Reads the folder, a new one or the same again.
    Read,
    Enter(u32),
    Up,
}

/// The next list on its way.
struct Reading {
    at: DirCursor,
    /// Some of it is in the [`NextList`].
    begun: bool,
    more: bool,
}

/// See the [module's](self) description.
pub struct Folder<'m> {
    rows: &'m mut Rows,
    len: usize,
    more: bool,
    state: FolderState,
    /// "/Books/Old", or nothing for the root; and the one being read.
    path: Path,
    next: Path,
    /// The folder that one comes from.
    from: Str<64>,
    /// The row to begin at in the next list.
    row: usize,
    opened: (u32, usize),
    wish: Option<Wish>,
    reading: Option<Reading>,
    /// The folder has changed since that began, so it is read once more.
    again: bool,
    entry: DirEntry,
    /// Files of the store inside, which the owner sees but cannot change.
    inside: &'static [(&'static str, u64)],
    on_card: bool,
    /// A file was deleted or came back: others may have to look again.
    changed: bool,
    /// The card could not be written; true if it is full.
    failed: Option<bool>,
    fault: Option<CardFault>,
    proof: Proof,
    /// Kilobytes on the card, once somebody has asked.
    space: Option<Space>,
    want_space: Cell<bool>,
}

impl<'m> Folder<'m> {
    #[must_use]
    pub fn new(rows: &'m mut Rows, inside: &'static [(&'static str, u64)]) -> Self {
        Self {
            rows,
            len: 0,
            more: false,
            state: FolderState::NoCard,
            path: Path::new(),
            next: Path::new(),
            from: Str::new(),
            row: 0,
            opened: (2, 0),
            wish: None,
            reading: None,
            again: false,
            entry: DirEntry::new(),
            inside,
            on_card: true,
            changed: false,
            failed: None,
            fault: None,
            proof: Proof::Rest,
            space: None,
            want_space: Cell::new(false),
        }
    }

    /// There is a card now, perhaps another one; or there is none.
    pub fn set_card(&mut self, there: bool) {
        self.state = if there { FolderState::Ready } else { FolderState::NoCard };
        (self.len, self.more, self.path, self.next) = (0, false, Path::new(), Path::new());
        (self.reading, self.space, self.fault, self.again) = (None, None, None, false);
        self.proof = Proof::Rest;
        self.rows.1.set_card(there);
        self.rows.2.set_card(there);
        self.opened = (self.opened.0.wrapping_add(2), 0);
        self.wish = there.then_some(Wish::Read);
    }

    #[must_use]
    pub fn has_card(&self) -> bool {
        self.state != FolderState::NoCard
    }

    /// What was picked up to be copied.
    pub(crate) fn to_send(&self) -> Option<Source> {
        self.rows.2.to_send()
    }

    /// How full the card is. `None` also until it was found out, which can
    /// take a few seconds for a card that does not know it itself.
    #[must_use]
    pub fn space(&self) -> Option<Space> {
        self.want_space.set(true);
        self.space
    }

    /// Writes something and reads it again, without a trace.
    pub fn prove(&mut self) {
        self.proof = if self.has_card() { Proof::Asked } else { Proof::Rest };
    }

    /// The kilobytes that came back as they were written, or what was wrong.
    #[must_use]
    pub fn proof(&self) -> Option<Result<u32, Trouble>> {
        if let Proof::Done(r) = self.proof { Some(r) } else { None }
    }

    /// True once after a file was deleted or came back.
    pub fn take_changed(&mut self) -> bool {
        core::mem::take(&mut self.changed)
    }

    /// Once after something could not be written to the card; true if it is
    /// full.
    pub fn take_failed(&mut self) -> Option<bool> {
        self.failed.take()
    }

    /// Somebody else has put files onto the card, and perhaps old ones into the
    /// trash.
    pub(crate) fn look_again(&mut self) {
        if self.has_card() {
            self.space = None;
            self.rows.1.look_again();
            self.read_again();
        }
    }

    /// The folder on the card that is shown, once it was read.
    pub(crate) fn shown_path(&self) -> Option<&Path> {
        (self.on_card && self.state == FolderState::Ready).then_some(&self.path)
    }

    /// The folder that is shown, and where in it row `i` is.
    #[must_use]
    pub fn place(&self, i: usize) -> Option<(&str, u32)> {
        self.shown(i).filter(|_| self.on_card).map(|r| (self.path.as_str(), r.index))
    }

    /// Deletes a file that need not be in the folder shown. `name` may be cut
    /// off. The id by which it comes back; `None` if too much waits already.
    pub fn trash_in(&mut self, folder: &str, index: u32, name: &str) -> Option<u32> {
        if self.has_card() { self.rows.1.throw(folder, index, name, usize::MAX) } else { None }
    }

    /// Room for one entry, for a step of somebody else.
    pub(crate) fn scratch(&mut self) -> &mut DirEntry {
        &mut self.entry
    }

    /// What was deleted on this card.
    #[must_use]
    pub fn trash(&self) -> &Bin {
        &self.rows.1
    }

    pub fn trash_mut(&mut self) -> &mut Bin {
        &mut self.rows.1
    }

    /// Takes a wish, unless there is one already: what is shown is about to
    /// change then, and a row would be another one.
    fn wish(&mut self, w: Wish) -> bool {
        let free = self.has_card() && self.wish.is_none() && self.reading.is_none();
        if free {
            self.wish = Some(w);
            if w != Wish::Read {
                self.state = FolderState::Reading;
            }
        }
        free
    }

    /// For what has changed on the card, also while the folder is being read.
    fn read_again(&mut self) {
        self.again = self.reading.is_some();
        self.wish(Wish::Read);
    }

    /// Whether a name can be given to row `own`, or to something new.
    fn check(&self, name: &str, own: Option<usize>) -> Result<(), NameFault> {
        // One that begins with a dot would be hidden.
        let bad = name.starts_with('.') || name.ends_with(['.', ' ']) || name.trim().is_empty();
        if bad || name.contains(|c: char| c.is_control() || "\"*/:<>?\\|".contains(c)) {
            return Err(NameFault::Bad);
        }
        let same = |k: &usize| Some(*k) != own && self.shown(*k).is_some_and(|r| eq_ignore_case(&r.shown.name, name));
        if (0..self.len).any(|k| same(&k)) { Err(NameFault::Taken) } else { Ok(()) }
    }

    fn shown(&self, i: usize) -> Option<&Row> {
        self.rows.0[..self.len].get(i)
    }

    /// Something is being copied, or put down.
    pub(crate) fn is_copying(&self) -> bool {
        self.rows.2.is_copying()
    }

    pub(crate) fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    /// One short piece of what waits: a folder's next entries, or one file
    /// operation. `now` is the owner's time, if it is known.
    pub async fn step<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        next: &mut NextList<'_>,
        now: Option<Moment>,
    ) -> Work {
        if !self.has_card() {
            return Work::Idle;
        }
        // A list does not wait for a long deletion.
        let was = self.rows.1.is_clearing();
        let is_wanted = was && (self.reading.is_some() || self.wish.is_some()) && next.may_begin(User::Folder);
        // Before the first list, so that the trash knows its next number.
        if !is_wanted {
            match self.rows.1.step(card, &mut self.entry, now).await {
                Ok(Work::Idle) => {}
                Ok(w) => return w,
                Err(_) => return self.fail(),
            }
        }
        // What is deleted for good may be what is being copied.
        let copying = self.rows.2.is_copying();
        let waits =
            |o: &Order| copying && matches!(o, Order::Drop(_) | Order::Empty | Order::Throw { for_good: true, .. });
        let done = if !is_wanted && self.rows.1.order().is_some_and(|o| !waits(o)) {
            self.reading = None;
            let done = self.obey(card, now).await;
            let is = self.rows.1.is_clearing();
            if is && !was {
                // The list without what goes.
                self.read_again();
            }
            done.map(|()| is != was)
        } else if let Some(r) = &mut self.reading {
            if r.begun && next.is_of(User::Folder) {
                self.read_on(card, next).await
            } else if !next.begin(User::Folder) {
                return Work::Idle;
            } else if r.begun {
                // Somebody else had the place meanwhile.
                self.open(card).await.map(|()| false)
            } else {
                r.begun = true;
                self.read_on(card, next).await
            }
        } else if self.rows.2.has_quick() {
            self.act(card).await.map(|()| false)
        } else if let Some(w) = self.wish.take() {
            self.start(card, w).await.map(|()| false)
        } else if self.proof.is_running() {
            return if self.proof.step(card).await { Work::Changed } else { Work::More };
        } else if self.want_space.take() {
            let all = u64::from(card.cluster_count()) * u64::from(card.cluster_size()) / 1000;
            match card.free_bytes_step().await {
                Err(Error::Again) => {
                    self.want_space.set(true);
                    Ok(false)
                }
                free => free.map(|free| {
                    let kb = |v: u64| u32::try_from(v).unwrap_or(u32::MAX);
                    let now = Some(Space { free: kb(free / 1000), all: kb(all) });
                    core::mem::replace(&mut self.space, now) != now
                }),
            }
        } else {
            // What others have deleted or made shorter.
            return if matches!(card.tidy_step().await, Err(Error::Again)) { Work::More } else { Work::Idle };
        };
        if self.reading.is_none() && core::mem::take(&mut self.again) {
            self.wish(Wish::Read);
        }
        match done {
            Ok(true) => Work::Changed,
            Ok(false) => Work::More,
            // Something else changed the folder. The root is always there.
            Err(Error::NotFound | Error::NotADirectory | Error::NameTooLong) if !self.next.is_empty() => {
                (self.next, self.reading, self.wish) = (Path::new(), None, Some(Wish::Read));
                Work::More
            }
            Err(_) => self.fail(),
        }
    }

    /// One short piece of a copy. For the time when nothing else waits.
    pub async fn copy_step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> Work {
        if !self.has_card() {
            return Work::Idle;
        }
        let errand = self.rows.2.errand();
        match self.rows.2.step(card, &mut self.entry).await {
            Ok((w, false)) => w,
            Ok((_, true)) => {
                let new = *self.rows.2.copied();
                self.show(&new);
                Work::Changed
            }
            Err(e) => {
                self.rows.2.give_up();
                self.failed = Some(is_full(&e));
                self.fault = errand.map(|(what, name)| CardFault::NotDone(what, name, trouble(&e)));
                Work::Changed
            }
        }
    }

    /// Something new is at `path`: if that is in the folder shown, the list
    /// begins there.
    fn show(&mut self, path: &str) {
        (self.changed, self.space) = (true, None);
        if let Some((folder, name)) = path.rsplit_once('/')
            && self.path == *folder
        {
            self.from = name.into();
        }
        self.read_again();
    }

    /// Moves, renames, or makes a folder.
    async fn act<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> Result<(), Error<D::Error>> {
        let errand = self.rows.2.errand();
        match self.rows.2.act(card, &mut self.entry).await {
            Ok(new) => {
                let new = new.copied().unwrap_or_default();
                self.show(&new);
            }
            Err(Error::Io(e)) => return Err(Error::Io(e)),
            Err(e) => {
                self.failed = Some(is_full(&e));
                self.fault = errand.map(|(what, name)| CardFault::NotDone(what, name, trouble(&e)));
                self.wish(Wish::Read);
            }
        }
        Ok(())
    }

    /// Adds up what is in the trash. For the time when nothing else waits.
    pub async fn count_step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> Work {
        let more = self.has_card() && self.rows.1.count_step(card, &mut self.entry).await;
        if more { Work::More } else { Work::Idle }
    }

    fn fail(&mut self) -> Work {
        (self.state, self.len, self.reading, self.wish) = (FolderState::Failed, 0, None, None);
        Work::Changed
    }

    /// Deletes, or brings back. What cannot be done is said and changes
    /// nothing. The folder is read again afterwards.
    async fn obey<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        now: Option<Moment>,
    ) -> Result<(), Error<D::Error>> {
        let (mut row, mut more) = (usize::MAX, false);
        let done = match self.rows.1.order() {
            None => return Ok(()),
            Some(Order::Throw { n, folder, index, name, row: r, for_good }) => {
                row = *r;
                let (n, for_good) = (*n, *for_good);
                self.changed = true;
                let found = match self.rows.1.is_burning() {
                    // It is gone from the folder already.
                    true => Ok(()),
                    false => find(card, folder, *index, name, &mut self.entry).await,
                };
                match found {
                    Ok(()) if for_good => self.rows.1.burn(card, &mut self.entry).await,
                    Ok(()) => self.rows.1.take_in(card, &self.entry, n, now).await,
                    // Gone already: then it is as it should be.
                    Err(Error::NotFound) => Ok(()),
                    e => e,
                }
            }
            Some(Order::Back(n)) => {
                let n = *n;
                self.changed = true;
                let to = self.rows.1.give_back(card, &mut self.entry, n).await;
                if let Ok(Some((folder, name))) = to.as_ref().map(|t| t.and_then(|t| t.rsplit_once('/')))
                    && self.path == *folder
                {
                    (self.from, row) = (name.into(), 0);
                }
                to.map(|_| ())
            }
            Some(Order::Drop(n)) => {
                let n = *n;
                self.rows.1.wipe(card, &mut self.entry, n).await
            }
            Some(Order::Empty) => self.rows.1.empty_on(card, &mut self.entry).await.map(|m| more = m),
        };
        if matches!(done, Err(Error::Again)) {
            return Ok(());
        }
        if let Err(e) = done {
            self.rows.1.undone();
            self.failed = Some(is_full(&e));
            self.fault = if is_full(&e) { self.rows.1.refuse().map(CardFault::NoTrash) } else { None };
        }
        if more {
            return Ok(());
        }
        self.rows.1.done();
        (self.next, self.row) = (self.path, row);
        self.open(card).await
    }

    async fn start<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, w: Wish) -> Result<(), Error<D::Error>> {
        self.next = self.path;
        self.row = 0;
        match w {
            // The same folder again: the list stays where it is.
            Wish::Read if self.from.is_empty() => self.row = usize::MAX,
            Wish::Read => {}
            Wish::Enter(index) => {
                let name = self.name_at(index);
                find(card, &self.path, index, &name, &mut self.entry).await?;
                self.next = below(&self.path, self.entry.name()).ok_or(Error::NameTooLong)?;
                self.from = Str::new();
            }
            Wish::Up => {
                let (up, name) = self.path.rsplit_once('/').unwrap_or(("", ""));
                (self.next, self.from) = (up.into(), name.into());
            }
        }
        self.open(card).await
    }

    /// Begins to read the next list.
    async fn open<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> Result<(), Error<D::Error>> {
        let path = if self.next.is_empty() { "/" } else { self.next.as_str() };
        let at = card.open_dir(path).await?;
        self.reading = Some(Reading { at, begun: false, more: false });
        Ok(())
    }

    fn name_at(&self, index: u32) -> Str<64> {
        let row = self.rows.0[..self.len].iter().find(|r| r.index == index);
        row.map_or(Str::new(), |r| r.shown.name)
    }

    /// The next entries. True when the new list is there.
    async fn read_on<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        next: &mut NextList<'_>,
    ) -> Result<bool, Error<D::Error>> {
        let Some(r) = &mut self.reading else { return Ok(false) };
        let mut end = false;
        for _ in 0..AT_ONCE {
            match card.read_dir_step(&mut r.at, &mut self.entry).await {
                Err(Error::Again) => break,
                Ok(true) => {}
                Ok(false) => {
                    end = true;
                    break;
                }
                Err(e) => return Err(e),
            }
            let e = &self.entry;
            if e.name().starts_with('.') || e.attributes() & HIDDEN != 0 {
                continue;
            }
            let (name, size) = if e.is_dir() { (e.name().into(), 0) } else { (short(e.name()), e.size()) };
            if !next.push(Slot { name, size, index: e.index(), more: [0; 2], folder: e.is_dir().into() }, ROWS) {
                (r.more, end) = (true, true);
                break;
            }
        }
        if !end {
            return Ok(false);
        }
        let list = next.all();
        list.sort_unstable_by(order);
        for (to, s) in self.rows.0.iter_mut().zip(&*list) {
            let shown = FileRow { name: s.name, folder: s.folder != 0, bytes: s.size };
            *to = Row { shown, index: s.index };
        }
        let row = match self.row {
            _ if !self.from.is_empty() => list.iter().position(|s| s.name == self.from),
            row => Some(row.min(list.len().saturating_sub(1))),
        };
        (self.len, self.more) = (list.len(), r.more);
        if self.row != usize::MAX || self.path != self.next {
            self.opened = (self.opened.0.wrapping_add(2), row.unwrap_or(0));
        }
        self.from = Str::new();
        self.path = self.next;
        (self.state, self.reading) = (FolderState::Ready, None);
        Ok(true)
    }
}

/// Reads the entry of a file again, with the whole of its name. `name` is how
/// it was or begins, or [`short`]: another device may have changed the card
/// since.
pub(crate) async fn find<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    folder: &str,
    index: u32,
    name: &str,
    e: &mut DirEntry,
) -> Result<(), Error<D::Error>> {
    let mut at = card.open_dir(if folder.is_empty() { "/" } else { folder }).await?;
    card.seek_dir(&mut at, index).await?;
    let there = card.read_dir(&mut at, e).await? && e.index() == index;
    let same = || e.name().starts_with(name) || (name.len() > ROOM - 4 && *short(e.name()) == *name);
    if there && !name.is_empty() && same() { Ok(()) } else { Err(Error::NotFound) }
}

/// Bytes of a name in the list.
const ROOM: usize = 64;

/// A name as long as the list has room for. If something is left out it is in
/// the middle: the ending says what opens the file.
pub(crate) fn short(name: &str) -> Str<ROOM> {
    let dot = name.rfind('.').filter(|d| name.len() > ROOM && name.len() - d <= 8);
    let Some((start, end)) = dot.and_then(|d| name.split_at_checked(d)) else { return name.into() };
    let mut s = Str::<ROOM>::from(start);
    let room = s.floor_char_boundary(ROOM - end.len() - "…".len());
    _ = s.splice(room..s.len(), "…");
    s.push_str(end);
    s
}

fn is_full<E>(e: &Error<E>) -> bool {
    matches!(e, Error::NoSpace | Error::DirectoryFull)
}

pub(crate) fn below(folder: &str, name: &str) -> Option<Path> {
    let mut p: Path = folder.into();
    p.push_str("/");
    p.push_str(name);
    // Cut off, it would be another file.
    (p.len() == folder.len() + 1 + name.len()).then_some(p)
}

/// Folders first, then by name as people sort: without regard to case, and
/// "page 9" before "page 10".
fn order(a: &Slot, b: &Slot) -> core::cmp::Ordering {
    b.folder.cmp(&a.folder).then_with(|| by_name(&a.name, &b.name)).then_with(|| a.name.as_str().cmp(&b.name))
}

pub(crate) fn by_name(a: &str, b: &str) -> core::cmp::Ordering {
    let (mut a, mut b) = (a, b);
    loop {
        let (Some(x), Some(y)) = (a.chars().next(), b.chars().next()) else {
            return a.len().cmp(&b.len());
        };
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let number = |s: &str| s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let (p, q) = (a.split_at(number(a)), b.split_at(number(b)));
            let (m, n) = (p.0.trim_start_matches('0'), q.0.trim_start_matches('0'));
            // The longer number is the larger one.
            let o = m.len().cmp(&n.len()).then_with(|| m.cmp(n));
            if o.is_ne() {
                return o;
            }
            (a, b) = (p.1, q.1);
        } else {
            let o = x.to_lowercase().cmp(y.to_lowercase());
            if o.is_ne() {
                return o;
            }
            (a, b) = (&a[x.len_utf8()..], &b[y.len_utf8()..]);
        }
    }
}

impl Files for Folder<'_> {
    fn look_in_folder(&mut self) {
        self.wish(Wish::Read);
    }
    fn folder_state(&self) -> FolderState {
        if self.on_card { self.state } else { FolderState::Ready }
    }
    fn folder_opened(&self) -> (u32, usize) {
        (self.opened.0 + u32::from(!self.on_card), if self.on_card { self.opened.1 } else { 0 })
    }
    fn more_files(&self) -> bool {
        self.on_card && self.more
    }
    fn folder(&self) -> Str<96> {
        if self.on_card { self.path.trim_start_matches('/').into() } else { Str::new() }
    }
    fn on_card(&self) -> bool {
        self.on_card
    }
    fn use_card(&mut self, card: bool) {
        self.on_card = card;
        if card {
            self.wish(Wish::Read);
        }
    }
    fn files(&self) -> usize {
        if self.on_card { self.len } else { self.inside.len() }
    }
    fn file(&self, i: usize) -> Option<FileRow> {
        if self.on_card {
            return self.shown(i).map(|r| r.shown);
        }
        self.inside.get(i).map(|(name, bytes)| FileRow { name: (*name).into(), folder: false, bytes: *bytes })
    }
    fn enter_folder(&mut self, i: usize) {
        if let Some(r) = self.shown(i).filter(|r| self.on_card && r.shown.folder) {
            self.wish(Wish::Enter(r.index));
        }
    }
    fn leave_folder(&mut self) -> bool {
        let below = self.on_card && !self.path.is_empty();
        if below {
            self.wish(Wish::Up);
        }
        below
    }
    fn trash_file(&mut self, i: usize) -> Option<u32> {
        let Row { shown, index } = *self.shown(i).filter(|_| self.on_card && self.has_card())?;
        let folder = self.path;
        self.rows.1.throw(&folder, index, &shown.name, i)
    }
    fn card_fault(&mut self) -> Option<CardFault> {
        self.fault.take()
    }
    fn is_deleting(&self) -> bool {
        self.rows.1.is_clearing()
    }
    fn delete_for_good(&mut self) -> bool {
        self.rows.1.drop_refused()
    }
    fn restore_file(&mut self, id: u32) -> bool {
        self.rows.1.bring_back(id)
    }
    fn pick_up(&mut self, i: usize, copy: bool) -> bool {
        let Some(Row { shown, index }) = self.shown(i).filter(|_| self.on_card).copied() else { return false };
        self.rows.2.pick_up(&self.path, index, &shown.name, copy)
    }
    fn carried(&self) -> Option<Carried> {
        self.rows.2.carried()
    }
    fn fits_here(&self) -> bool {
        self.on_card && self.has_card() && !self.rows.2.is_into_itself(&self.path)
    }
    fn put_down(&mut self) -> bool {
        self.fits_here() && self.rows.2.put_down(&self.path)
    }
    fn let_go(&mut self) {
        self.rows.2.let_go();
    }
    fn rename_file(&mut self, i: usize, name: &str) -> Result<(), NameFault> {
        let Some(Row { shown, index }) = self.shown(i).filter(|_| self.on_card).copied() else {
            return Err(NameFault::Busy);
        };
        self.check(name, Some(i))?;
        let done = self.rows.2.rename(&self.path, index, &shown.name, name);
        if done { Ok(()) } else { Err(NameFault::Busy) }
    }
    fn make_folder(&mut self, name: &str) -> Result<(), NameFault> {
        if !self.on_card || !self.has_card() {
            return Err(NameFault::Busy);
        }
        self.check(name, None)?;
        if self.rows.2.make(&self.path, name) { Ok(()) } else { Err(NameFault::Busy) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cmp::Ordering::{Equal, Less};

    #[test]
    fn names_go_as_people_sort_them() {
        for (a, b) in [("a", "B"), ("page 9", "page 10"), ("page 09x", "page 9y"), ("Ä", "ä2"), ("7", "a"), ("", "0")]
        {
            assert_eq!(by_name(a, b), Less, "{a} {b}");
            assert_eq!(by_name(b, a), Less.reverse(), "{a} {b}");
        }
        assert_eq!(by_name("Page 007", "page 7"), Equal);
        assert_eq!(by_name("99999999999999999999999", "100000000000000000000000"), Less);
    }

    #[test]
    fn a_path_is_whole_or_none() {
        assert_eq!(below("", "Books").unwrap(), "/Books");
        assert_eq!(below(&"/x".repeat(200), &"y".repeat(111)).unwrap().len(), 512);
        assert_eq!(below(&"/x".repeat(200), &"y".repeat(112)), None);
    }

    #[test]
    fn a_long_name_keeps_its_ending() {
        assert_eq!(short("notes.txt"), "notes.txt");
        let full = |c: &str, end: &str| c.repeat(120 / c.len()) + end;
        for c in ["a", "ä", "日", "🦀"] {
            let s = short(&full(c, ".epub"));
            assert!(s.starts_with(c) && s.ends_with("….epub") && s.len() > 58, "{s}");
        }
        assert_eq!(short(&full("a", ".no ending at all")), "a".repeat(64).as_str());
        assert_eq!(short(&full("a", "")), "a".repeat(64).as_str());
    }
}

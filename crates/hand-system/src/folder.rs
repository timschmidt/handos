//! The files on the card.
//!
//! The screens see one folder that was read before. What they want is done by
//! [`Folder::step`], a short piece at a time, by whoever has the card.
//!
//! A deleted file goes to [`TRASH`], where the last one waits for "undo". The
//! next one, or the next start, erases it.

use crate::Work;
use core::cell::Cell;
use hand_apps::services::{FileRow, Files, FolderState, Space};
use hand_fs::{BlockDevice, DirCursor, DirEntry, Error, Volume};
use hand_ui::Str;

/// Files that the list has room for. Of a larger folder these are the first
/// that the card has, in order.
pub const ROWS: usize = 800;
/// Where the last deleted file is.
pub const TRASH: &str = "/.handos/trash";
/// What this system keeps for itself; hidden from the list.
const OWN: [&str; 2] = ["/.handos", TRASH];
/// Entries that one step reads.
const AT_ONCE: usize = 24;
/// The marks of hidden files and those of another system.
const HIDDEN: u8 = 0x02 | 0x04;

type Path = Str<512>;

#[derive(Clone, Copy)]
struct Row {
    shown: FileRow,
    /// Its place in the folder, by which it is found again.
    index: u32,
}

/// Two lists: the one that is shown, and the next one. For PSRAM, 154 KB.
pub struct Rows([[Row; ROWS]; 2]);

impl Rows {
    #[must_use]
    pub const fn new() -> Self {
        let shown = FileRow { name: Str::new(), folder: false, bytes: 0 };
        Self([[Row { shown, index: 0 }; ROWS]; 2])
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
    Trash(usize, u32),
    /// A file somewhere else, which [`Folder::other`] tells.
    TrashOther,
    Restore,
}

/// The next list on its way.
struct Reading {
    at: DirCursor,
    len: usize,
    more: bool,
}

/// See the [module's](self) description.
pub struct Folder<'m> {
    rows: &'m mut Rows,
    /// Which of the two lists is shown.
    side: usize,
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
    /// A file in a folder that is not shown: the folder, its index there and
    /// the beginning of its name.
    other: Option<(Path, u32, Str<48>)>,
    /// It shall be deleted, or come back. This does not wait for the list.
    urgent: Option<Wish>,
    /// Where the file in the trash was.
    gone: Option<Path>,
    /// The trash was emptied since the start.
    clean: bool,
    entry: DirEntry,
    /// Files of the store inside, which the owner sees but cannot change.
    inside: &'static [(&'static str, u64)],
    on_card: bool,
    /// A file was deleted or came back: others may have to look again.
    changed: bool,
    /// The card could not be written; true if it is full.
    failed: Option<bool>,
    /// Kilobytes on the card, once somebody has asked.
    space: Option<Space>,
    want_space: Cell<bool>,
}

impl<'m> Folder<'m> {
    #[must_use]
    pub fn new(rows: &'m mut Rows, inside: &'static [(&'static str, u64)]) -> Self {
        Self {
            rows,
            side: 0,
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
            other: None,
            urgent: None,
            gone: None,
            clean: false,
            entry: DirEntry::new(),
            inside,
            on_card: true,
            changed: false,
            failed: None,
            space: None,
            want_space: Cell::new(false),
        }
    }

    /// There is a card now, perhaps another one; or there is none.
    pub fn set_card(&mut self, there: bool) {
        self.state = if there { FolderState::Ready } else { FolderState::NoCard };
        (self.len, self.more, self.path, self.next) = (0, false, Path::new(), Path::new());
        (self.gone, self.clean, self.reading, self.space) = (None, false, None, None);
        (self.other, self.urgent) = (None, None);
        self.opened = (self.opened.0.wrapping_add(2), 0);
        self.wish = there.then_some(Wish::Read);
    }

    #[must_use]
    pub fn has_card(&self) -> bool {
        self.state != FolderState::NoCard
    }

    /// How full the card is. `None` also until it was found out, which can
    /// take a few seconds for a card that does not know it itself.
    #[must_use]
    pub fn space(&self) -> Option<Space> {
        self.want_space.set(true);
        self.space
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

    /// The folder that is shown, and where in it row `i` is.
    #[must_use]
    pub fn place(&self, i: usize) -> Option<(&str, u32)> {
        self.shown(i).filter(|_| self.on_card).map(|r| (self.path.as_str(), r.index))
    }

    /// Deletes a file that need not be in the folder shown. `name` may be cut
    /// off.
    pub fn trash_in(&mut self, folder: &str, index: u32, name: &str) {
        if self.has_card() {
            self.other = Some((folder.into(), index, name.into()));
            self.urgent = Some(Wish::TrashOther);
        }
    }

    /// Brings back the file that was deleted last.
    pub fn restore(&mut self) {
        if self.has_card() {
            self.urgent = Some(Wish::Restore);
        }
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

    fn shown(&self, i: usize) -> Option<&Row> {
        self.rows.0[self.side][..self.len].get(i)
    }

    /// One short piece of what waits: a folder's next entries, or one file
    /// operation.
    pub async fn step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> Work {
        if !self.has_card() {
            return Work::Idle;
        }
        let done = if !self.clean {
            // What waited there at the last start.
            self.clean = true;
            self.empty_trash(card).await.map(|()| false)
        } else if let Some(w) = self.urgent.take() {
            self.reading = None;
            self.start(card, w).await.map(|()| false)
        } else if self.reading.is_some() {
            self.read_on(card).await
        } else if let Some(w) = self.wish.take() {
            self.start(card, w).await.map(|()| false)
        } else if self.want_space.take() {
            let all = u64::from(card.cluster_count()) * u64::from(card.cluster_size()) / 1000;
            card.free_bytes().await.map(|free| {
                let kb = |v: u64| u32::try_from(v).unwrap_or(u32::MAX);
                let now = Some(Space { free: kb(free / 1000), all: kb(all) });
                core::mem::replace(&mut self.space, now) != now
            })
        } else {
            return Work::Idle;
        };
        match done {
            Ok(true) => Work::Changed,
            Ok(false) => Work::More,
            // Something else changed the folder. The root is always there.
            Err(Error::NotFound | Error::NotADirectory | Error::NameTooLong) if !self.next.is_empty() => {
                (self.next, self.reading, self.wish) = (Path::new(), None, Some(Wish::Read));
                Work::More
            }
            // The files are as they were; the list says so.
            Err(e @ (Error::ReadOnly | Error::NoSpace)) => {
                (self.failed, self.changed, self.wish) = (Some(matches!(e, Error::NoSpace)), true, Some(Wish::Read));
                Work::Changed
            }
            Err(_) => {
                (self.state, self.len, self.reading, self.wish) = (FolderState::Failed, 0, None, None);
                Work::Changed
            }
        }
    }

    async fn start<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, w: Wish) -> Result<(), Error<D::Error>> {
        self.next = self.path;
        self.row = 0;
        match w {
            // The same folder again: the list stays where it is.
            Wish::Read => {}
            Wish::Enter(index) => {
                let name = self.name_at(index);
                self.find(card, self.path, index, &name).await?;
                self.next = below(&self.path, self.entry.name()).ok_or(Error::NameTooLong)?;
                self.from = Str::new();
            }
            Wish::Up => {
                let (up, name) = self.path.rsplit_once('/').unwrap_or(("", ""));
                (self.next, self.from) = (up.into(), name.into());
            }
            Wish::Trash(row, index) => {
                self.row = row;
                let name = self.name_at(index);
                self.discard(card, self.path, index, &name).await?;
            }
            Wish::TrashOther => {
                if let Some((folder, index, name)) = self.other.take() {
                    // Gone already: then it is as it should be.
                    match self.discard(card, folder, index, &name).await {
                        Ok(()) => {}
                        Err(Error::NotFound) => self.changed = true,
                        Err(e) => return Err(e),
                    }
                }
            }
            Wish::Restore => {
                if let Some(to) = self.gone.take() {
                    let from = below(TRASH, name_of(&to)).ok_or(Error::NameTooLong)?;
                    // A new file of this name stays.
                    if !card.exists(&to).await? {
                        card.rename(&from, &to).await?;
                        card.flush().await?;
                        self.changed = true;
                    }
                    self.from = name_of(&to).into();
                }
            }
        }
        if matches!(w, Wish::Read | Wish::TrashOther) && self.path == self.next {
            self.row = usize::MAX;
        }
        let path = if self.next.is_empty() { "/" } else { self.next.as_str() };
        let at = card.open_dir(path).await?;
        self.reading = Some(Reading { at, len: 0, more: false });
        Ok(())
    }

    fn name_at(&self, index: u32) -> Str<64> {
        let row = self.rows.0[self.side][..self.len].iter().find(|r| r.index == index);
        row.map_or(Str::new(), |r| r.shown.name)
    }

    /// Reads the entry of a file again, with the whole of its name. `name` is
    /// how it was or begins: another device may have changed the card since.
    async fn find<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        folder: Path,
        index: u32,
        name: &str,
    ) -> Result<(), Error<D::Error>> {
        let mut at = card.open_dir(if folder.is_empty() { "/" } else { &folder }).await?;
        card.seek_dir(&mut at, index).await?;
        let there = card.read_dir(&mut at, &mut self.entry).await? && self.entry.index() == index;
        if there && !name.is_empty() && self.entry.name().starts_with(name) { Ok(()) } else { Err(Error::NotFound) }
    }

    /// Moves a file to the trash.
    async fn discard<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        folder: Path,
        index: u32,
        name: &str,
    ) -> Result<(), Error<D::Error>> {
        self.find(card, folder, index, name).await?;
        let from = below(&folder, self.entry.name()).ok_or(Error::NameTooLong)?;
        self.empty_trash(card).await?;
        for d in OWN {
            match card.create_dir(d).await {
                Ok(()) | Err(Error::AlreadyExists) => {}
                Err(e) => return Err(e),
            }
        }
        let to = below(TRASH, name_of(&from)).ok_or(Error::NameTooLong)?;
        card.rename(&from, &to).await?;
        card.flush().await?;
        (self.gone, self.changed) = (Some(from), true);
        Ok(())
    }

    async fn empty_trash<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> Result<(), Error<D::Error>> {
        self.gone = None;
        let mut path = [0; 1024];
        let mut e = DirEntry::new();
        match card.remove_tree(TRASH, &mut path, &mut e).await {
            // A card that cannot be written is still good to read.
            Ok(_) | Err(Error::NotFound | Error::ReadOnly) => card.flush().await,
            Err(e) => Err(e),
        }
    }

    /// The next entries. True when the new list is there.
    async fn read_on<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> Result<bool, Error<D::Error>> {
        let Some(r) = &mut self.reading else { return Ok(false) };
        let list = &mut self.rows.0[1 - self.side];
        let mut end = false;
        for _ in 0..AT_ONCE {
            if !card.read_dir(&mut r.at, &mut self.entry).await? {
                end = true;
                break;
            }
            let e = &self.entry;
            if e.name().starts_with('.') || e.attributes() & HIDDEN != 0 {
                continue;
            }
            let Some(slot) = list.get_mut(r.len) else {
                (r.more, end) = (true, true);
                break;
            };
            let bytes = if e.is_dir() { 0 } else { e.size() };
            let shown = FileRow { name: e.name().into(), folder: e.is_dir(), bytes };
            *slot = Row { shown, index: e.index() };
            r.len += 1;
        }
        if !end {
            return Ok(false);
        }
        let list = &mut list[..r.len];
        list.sort_unstable_by(|a, b| order(&a.shown, &b.shown));
        let row = match self.row {
            _ if !self.from.is_empty() => list.iter().position(|r| r.shown.name == self.from),
            row => Some(row.min(r.len.saturating_sub(1))),
        };
        (self.len, self.more) = (r.len, r.more);
        if self.row != usize::MAX || self.path != self.next {
            self.opened = (self.opened.0.wrapping_add(2), row.unwrap_or(0));
        }
        self.from = Str::new();
        (self.path, self.side) = (self.next, 1 - self.side);
        (self.state, self.reading) = (FolderState::Ready, None);
        Ok(true)
    }
}

fn below(folder: &str, name: &str) -> Option<Path> {
    let mut p: Path = folder.into();
    p.push_str("/");
    p.push_str(name);
    // Cut off, it would be another file.
    (p.len() == folder.len() + 1 + name.len()).then_some(p)
}

fn name_of(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |p| p.1)
}

/// Folders first, then by name as people sort: without regard to case, and
/// "page 9" before "page 10".
fn order(a: &FileRow, b: &FileRow) -> core::cmp::Ordering {
    b.folder.cmp(&a.folder).then_with(|| by_name(&a.name, &b.name)).then_with(|| a.name.as_str().cmp(&b.name))
}

fn by_name(a: &str, b: &str) -> core::cmp::Ordering {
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
    fn trash_file(&mut self, i: usize) {
        if let Some(r) = self.shown(i).filter(|r| self.on_card && !r.shown.folder) {
            self.wish(Wish::Trash(i, r.index));
        }
    }
    fn restore_file(&mut self) {
        self.restore();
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
}

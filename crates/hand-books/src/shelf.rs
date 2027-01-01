//! The Books app's model and its card work: the library, the
//! open book and the reader's view ([`Shelf`], the screens' model: the UI
//! side), changed by [`Req`]uests from the screens and brought up to date
//! by [`Desk::step_with`] (the card side), one bounded piece of card work
//! at a time (at most 16 sectors read and 12 written: the storage task runs it
//! between more urgent work and is lent the model for each step; the
//! simulator and the tests keep both in a [`Books`]).
//!
//! What a step does, most urgent first: write the reading state; load or
//! search the library; open a book (state, cache check, conversion);
//! fetch the reader's text window; answer a pending jump (previous page,
//! line up, go to per mille, chapter, contents entry) from the page index;
//! fetch contents rows; lay the book out (the background pass that writes
//! the page index).
//!
//! RAM, all fixed (sizes in `tests/ram.rs`): the
//! [`Shelf`] (7.7 KB: the 4 KiB text window, the library's row window and
//! sort order, the contents window, the page-index cache, the book's state
//! with its bookmarks) and the [`Desk`] (12 KB: the card work of the
//! moment — the search or the conversion, never two at once — the layout,
//! the open book's files, a 1 KiB I/O buffer and a directory entry, which
//! keep the step's future small).
//!
//! A book opens as soon as the page where the owner was can be shown. The rest
//! of its text is made behind it, by turns with the layout; until then
//! [`Book::length`] is an estimate.

use hand_fs::{BlockDevice, DirCursor, DirEntry, Error, File, OpenMode, Volume};

use crate::convert::{Converter, Format, MetaReader};
use crate::epub::{AGAIN, Epub, Fail, Rest, Step, Store, Table};
use crate::fb2::MetaText;
use crate::files::{
    self, BOOKS_DIR, BookState, Bookmark, CACHE_DIR, INDEX_ENTRY, INDEX_HEADER, IndexHeader, LIB_HEADER, LIB_ORDER,
    LIB_PROGRESS_AT, LIB_RECENT, LIB_RECORD, LIBRARY_PATH, LibHeader, LibRecord, MAX_BOOKS, NORM_HEADER, NormHeader,
    PathBuf, SNIPPET, STATE_BYTES, TOC_ENTRY,
};
use crate::layout::{MAX_PAGE_BYTES, Mark, Metrics, Paginator, Params, Skip};
use crate::norm::{Item, Sink, TocEntry, item_at};

/// The reader's text window (a page and the next page's start).
pub const WINDOW: usize = 4096;
/// So much of the text before the view's top is read with it: [`Book::snap`].
const BEHIND: u32 = 48;
/// So much of the text from its top on shows any page.
const PAGE_NEEDS: u32 = MAX_PAGE_BYTES + 256;
/// Library rows held at once.
pub const LIB_ROWS: usize = 8;
const _: () = assert!(LIB_ROWS <= u8::BITS as usize);
/// Contents rows held at once.
pub const TOC_ROWS: usize = 8;
/// Page-index entries cached (one 512-byte read).
pub const IDX_CACHE: usize = 64;
/// Folder depth the library search goes into.
pub const SCAN_DEPTH: usize = 8;
/// Directory entries one search step reads at most.
const SCAN_ENTRIES: u8 = 16;
/// The books folder ("Find books in" › Books folder).
pub const BOOKS_FOLDER: &str = "/Books";
/// The row and the record of a book that the library does not have.
const LOOSE: u16 = u16::MAX;
/// Pieces of the text that one step looks through.
const FIND_READS: usize = 6;
/// Library records that one step compares with a path.
const FIND_AT_ONCE: u16 = 8;
/// Reading-position changes before the state is written anyway (a power
/// cut loses at most this many page turns).
const SAVE_EVERY: u8 = 16;

/// Where the library looks for books.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u8)]
pub enum Scope {
    /// `/Books` and its folders.
    #[default]
    BooksFolder = 0,
    /// The whole card (except `/.handos` and hidden folders).
    WholeCard = 1,
}

impl Scope {
    #[must_use]
    pub fn root(self) -> &'static str {
        match self {
            Scope::BooksFolder => BOOKS_FOLDER,
            Scope::WholeCard => "/",
        }
    }
}

/// What the screens ask for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Req {
    /// The library list (read it, or search the card if there is none or
    /// it was made for another scope).
    Library(Scope),
    /// Search the card again, when nobody reads and the last search is over.
    Rescan(Scope),
    /// Files have changed: look whether there are other books than in the
    /// list, and only then search again.
    Check,
    /// Library rows around this one, which is missing.
    Rows(u16),
    /// Open the book of this library row.
    Open(u16),
    /// The reader closes: the position is written.
    Close,
    /// The layout (the reader's settings and font); a new key lays the
    /// book out again.
    Params(Params),
    /// Show from this mark (next page, a line down, a bookmark).
    Show(Mark),
    /// The page before the view's top.
    PrevPage,
    /// One line up.
    LineUp,
    /// Go to this per mille of the text.
    Permille(u16),
    /// Go to contents entry `n`.
    Toc(u32),
    /// Contents rows around this one, which is missing.
    TocRows(u32),
    /// The next (`true`) or previous heading.
    Chapter(bool),
    /// Bookmark this line (the first shown).
    AddBookmark(Mark),
    /// The same for one that was deleted, with the words that it had.
    RestoreBookmark(Bookmark),
    /// Delete bookmark `n`.
    DeleteBookmark(u8),
    /// Go to bookmark `n`.
    Bookmark(u8),
    /// The first line shown (the reading position).
    Seen(Mark),
    /// The last book read comes first (`true`), or they go by title.
    Recent(bool),
}

/// Characters that one can look for.
pub const FIND_MAX: usize = 32;

/// What became of the words that somebody looks for in the open book.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Found {
    /// Nobody looks for any.
    #[default]
    Idle,
    Looking,
    /// Where they are in the text, first byte and end.
    At(u32, u32),
    Nowhere,
}

/// Looking for words in the open book, some KB in a step.
#[derive(Clone, Copy, Debug)]
pub struct Finding {
    pub state: Found,
    what: [char; FIND_MAX],
    n: u8,
    /// Everything between `from` and here has been looked at.
    at: u32,
    from: u32,
    /// The end was reached; it goes on from the beginning.
    wrapped: bool,
}

impl Finding {
    const NONE: Self = Self { state: Found::Idle, what: [' '; FIND_MAX], n: 0, at: 0, from: 0, wrapped: false };

    fn words(&self) -> &[char] {
        self.what.get(..usize::from(self.n)).unwrap_or(&[])
    }
}

/// Characters are compared in small letters, and every kind of space, also the
/// end of a paragraph, is one.
fn fold(c: char) -> char {
    if c.is_whitespace() { ' ' } else { c.to_lowercase().next().unwrap_or(c) }
}

/// What `look` found in a piece of the text.
enum Piece {
    Hit(usize, usize),
    /// Nothing before this byte.
    Nothing(usize),
}

/// Looks for words in a piece of the text; `last` if the text ends with it.
fn look(b: &[u8], words: &[char], last: bool) -> Piece {
    let mut i = 0;
    while let Some((item, n)) = item_at(b, i) {
        if matches!(item, Item::Char(_)) {
            match ends(b, i, words) {
                Some(Some(end)) => return Piece::Hit(i, end),
                // Cut by the end of the piece: again with the next one.
                None if !last && i > 0 => return Piece::Nothing(i),
                _ => {}
            }
        }
        i += n;
    }
    Piece::Nothing(i)
}

/// Where the words end if they begin at byte `i`; `None` if the piece ends
/// before one can tell.
fn ends(b: &[u8], mut i: usize, words: &[char]) -> Option<Option<usize>> {
    let mut words = words.iter();
    let mut word = words.next();
    while let Some(w) = word {
        let (item, n) = item_at(b, i)?;
        i += n;
        let c = match item {
            // A place where a word may be broken is no character.
            Item::Style(_) | Item::Char('\u{ad}') => continue,
            Item::Para(_) => ' ',
            Item::Char(c) => fold(c),
        };
        if c != *w {
            return Some(None);
        }
        word = words.next();
    }
    Some(Some(i))
}

/// The library's state.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum LibPhase {
    /// Not asked for yet.
    #[default]
    Unknown,
    Loading,
    /// Searching the card; [`Library::found`] so far.
    Searching,
    Ready,
}

/// A library row.
#[derive(Clone, Copy, Debug, Default)]
pub struct BookRow {
    pub title: MetaText<64>,
    pub author: MetaText<48>,
    pub format: Format,
    /// Per mille read, or [`PROGRESS_NEW`].
    pub progress: u16,
}

/// The library list.
#[derive(Clone, Copy, Debug)]
pub struct Library {
    pub phase: LibPhase,
    pub scope: Scope,
    /// Books listed.
    pub count: u16,
    /// Books found so far while searching.
    pub found: u16,
    /// The last one read comes first.
    pub recent: bool,
    /// The order is to be read again.
    reorder: bool,
    order: [u8; MAX_BOOKS],
    first: u16,
    rows: [BookRow; LIB_ROWS],
    /// Which rows of the window are loaded: bit 0 is the first.
    loaded: u8,
    want: Option<u16>,
    /// The scope asked for differs from the file's: search again.
    rescan: Option<Scope>,
    /// Books may have come or gone since the list was made, on another device
    /// for one with a card.
    unsure: bool,
}

impl Default for Library {
    fn default() -> Self {
        Library {
            phase: LibPhase::Unknown,
            scope: Scope::BooksFolder,
            count: 0,
            found: 0,
            recent: false,
            reorder: false,
            order: [0; MAX_BOOKS],
            first: 0,
            rows: [BookRow::default(); LIB_ROWS],
            loaded: 0,
            want: None,
            rescan: None,
            unsure: false,
        }
    }
}

impl Library {
    /// Row `i`, if it is in the loaded window.
    #[must_use]
    pub fn row(&self, i: u16) -> Option<&BookRow> {
        let k = usize::from(i.checked_sub(self.first)?);
        (i < self.count && self.has(k)).then(|| self.rows.get(k)).flatten()
    }

    /// The number of the book in this row. It stays when the order changes,
    /// until the card is searched again.
    #[must_use]
    pub fn record_of(&self, row: u16) -> Option<u16> {
        (row < self.count).then(|| self.order.get(usize::from(row)).map(|&r| u16::from(r))).flatten()
    }
}

impl Library {
    /// Whether row `k` of the window is loaded.
    fn has(&self, k: usize) -> bool {
        k < LIB_ROWS && self.loaded & 1 << k != 0
    }

    /// The row of a record, if it is in the loaded window.
    fn row_with(&mut self, rec: u16) -> Option<&mut BookRow> {
        let k = (0..LIB_ROWS).find(|k| self.has(*k) && self.record_of(self.first + *k as u16) == Some(rec))?;
        self.rows.get_mut(k)
    }

    /// Another window. Rows that are in both stay.
    fn move_to(&mut self, first: u16) {
        let by = usize::from(first.abs_diff(self.first));
        if by >= LIB_ROWS {
            self.loaded = 0;
        } else if first > self.first {
            self.rows.copy_within(by.., 0);
            self.loaded >>= by;
        } else {
            self.rows.copy_within(..LIB_ROWS - by, by);
            self.loaded <<= by;
        }
        self.first = first;
    }
}

/// The first row of a window of `len` rows that shows the missing one `i`,
/// which a screen asked for, when it was at `first`. Scrolling on, the rows
/// before `i` are still seen.
fn window_for(i: u32, first: u32, len: u32) -> u32 {
    match i.checked_sub(first) {
        Some(d) if d < len => first,
        Some(d) if d < 2 * len => i + 1 - len,
        _ => i,
    }
}

/// The part of the library file before its records, for the order that is
/// wanted.
fn order_of(head: &[u8], recent: bool) -> &[u8] {
    head.get(LIB_HEADER + if recent { LIB_RECENT } else { 0 }..).unwrap_or(&[])
}

/// The open book's state.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Phase {
    #[default]
    Closed,
    /// Reading its record, its state and its cache.
    Opening,
    /// Making the normalised text (first open, or the book changed):
    /// [`Book::permille`] done.
    Converting,
    Ready,
    /// The file could not be read.
    Failed,
}

/// A jump waiting for the page index or the contents.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pending {
    Prev,
    Up,
    /// To the page holding this offset.
    At(u32),
    Chapter(bool),
    Toc(u32),
}

/// The steps of an open after the library record, one file operation
/// each ([`Desk::open_more`]): the book's directory entry, its saved
/// state, the cache's header, then
/// the contents file (cached) or the book itself (to convert).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Opening {
    /// For a book opened by its path: its library record, this one or later.
    Find(u16),
    Stat,
    State,
    Cache,
    Toc,
    Source,
}

/// A binary search over the page index file, one chunk read per step.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Search {
    target: u32,
    lo: u32,
    hi: u32,
}

/// The open book.
#[derive(Clone, Copy, Debug)]
pub struct Book {
    pub phase: Phase,
    /// Its library row and record, and its id (cache file names).
    pub row: u16,
    rec: u16,
    pub id: u32,
    pub title: MetaText<64>,
    pub format: Format,
    src: PathBuf,
    src_size: u32,
    src_stamp: u32,
    /// Conversion progress, per mille of the file.
    pub permille: u16,
    /// An EPUB's conversion waits for the scratch ([`Desk::step_with`]).
    pub waiting: bool,
    /// The book's language tag (EPUB), its first bytes.
    pub lang: [u8; 4],
    pub text_len: u32,
    /// While the text is still being made: about how long it will be.
    whole: Option<u32>,
    pub toc_count: u32,
    /// Position and bookmarks.
    pub state: BookState,
    /// The view: its top and how it starts there.
    pub top: Mark,
    pub skip: Skip,
    /// Pages laid out so far, the bytes laid out, the index complete.
    pub pages: u32,
    pub laid: u32,
    pub complete: bool,
    /// The last page start found: the page holding an offset is known
    /// once a page starts after it (or the index is complete).
    frontier: u32,
    /// The page (of the index) holding the view's top, once known.
    pub page_no: Option<u32>,
    win: [u8; WINDOW],
    win_base: u32,
    win_len: u16,
    win_ok: bool,
    toc: [TocEntry; TOC_ROWS],
    toc_first: u32,
    toc_n: u8,
    toc_want: Option<u32>,
    pending: Option<Pending>,
    search: Option<Search>,
    /// The state changed since it was written; position changes since.
    dirty: bool,
    moves: u8,
    idx_cache: [Mark; IDX_CACHE],
    idx_first: u32,
    idx_n: u8,
    /// The card does not give the page index.
    no_index: bool,
}

impl Default for Book {
    fn default() -> Self {
        Book {
            phase: Phase::Closed,
            row: 0,
            rec: 0,
            id: 0,
            title: MetaText::default(),
            format: Format::Txt,
            src: PathBuf::new(),
            src_size: 0,
            src_stamp: 0,
            permille: 0,
            waiting: false,
            lang: [0; 4],
            text_len: 0,
            whole: None,
            toc_count: 0,
            state: BookState::default(),
            top: Mark::START,
            skip: Skip::None,
            pages: 0,
            laid: 0,
            complete: false,
            frontier: 0,
            page_no: None,
            win: [0; WINDOW],
            win_base: 0,
            win_len: 0,
            win_ok: false,
            toc: [TocEntry::EMPTY; TOC_ROWS],
            toc_first: 0,
            toc_n: 0,
            toc_want: None,
            pending: None,
            search: None,
            dirty: false,
            moves: 0,
            idx_cache: [Mark::START; IDX_CACHE],
            idx_first: 0,
            idx_n: 0,
            no_index: false,
        }
    }
}

impl Book {
    /// A fresh book in `phase` for library row `row`, in place: built and
    /// moved it would be on the stack twice. The windows' bytes are left: their lengths say none is
    /// held.
    pub fn reset(&mut self, phase: Phase, row: u16) {
        let Book {
            phase: ph,
            row: r,
            rec,
            id,
            title,
            format,
            src,
            src_size,
            src_stamp,
            permille,
            waiting,
            lang,
            text_len,
            whole,
            toc_count,
            state,
            top,
            skip,
            pages,
            laid,
            complete,
            frontier,
            page_no,
            win: _,
            win_base,
            win_len,
            win_ok,
            toc: _,
            toc_first,
            toc_n,
            toc_want,
            pending,
            search,
            dirty,
            moves,
            idx_cache: _,
            idx_first,
            idx_n,
            no_index,
        } = self;
        *ph = phase;
        *r = row;
        *rec = 0;
        *id = 0;
        *title = MetaText::default();
        *format = Format::Txt;
        src.clear();
        *src_size = 0;
        *src_stamp = 0;
        *permille = 0;
        *waiting = false;
        *lang = [0; 4];
        *text_len = 0;
        *whole = None;
        *toc_count = 0;
        state.clear();
        *top = Mark::START;
        *skip = Skip::None;
        *pages = 0;
        *laid = 0;
        *complete = false;
        *frontier = 0;
        *page_no = None;
        *win_base = 0;
        *win_len = 0;
        *win_ok = false;
        *toc_first = 0;
        *toc_n = 0;
        *toc_want = None;
        *pending = None;
        *search = None;
        *dirty = false;
        *moves = 0;
        *idx_first = 0;
        *idx_n = 0;
        *no_index = false;
    }

    /// The text window if it holds the view's top: its first offset, its
    /// bytes, and whether it reaches the end of the book.
    #[must_use]
    pub fn window(&self) -> Option<(u32, &[u8], bool)> {
        if !self.win_ok || self.top.offset < self.win_base {
            return None;
        }
        let len = u32::from(self.win_len);
        if self.top.offset > self.win_base + len {
            return None;
        }
        let at_end = self.whole.is_none() && self.win_base + len >= self.text_len;
        Some((self.win_base, self.win.get(..usize::from(self.win_len)).unwrap_or(&[]), at_end))
    }

    /// Whether the window holds a page from the top on.
    fn window_covers(&self) -> bool {
        let Some((base, w, at_end)) = self.window() else { return false };
        at_end || self.top.offset + PAGE_NEEDS <= base + w.len() as u32
    }

    /// The bytes of the text, or about as many while it is still being made.
    #[must_use]
    pub fn length(&self) -> u32 {
        self.whole.map_or(self.text_len, |w| w.max(self.text_len))
    }

    /// Whether there is enough of the text already to show the view's top.
    fn has_top(&self) -> bool {
        self.whole.is_none() || self.top.offset.saturating_add(PAGE_NEEDS) <= self.text_len
    }

    /// Contents row `i`, if loaded.
    #[must_use]
    pub fn toc_row(&self, i: u32) -> Option<&TocEntry> {
        let k = i.checked_sub(self.toc_first)?;
        (k < u32::from(self.toc_n)).then(|| self.toc.get(k as usize)).flatten()
    }

    /// Per mille of the text before the view's top.
    #[must_use]
    pub fn read_permille(&self) -> u16 {
        permille(self.top.offset, self.length())
    }

    /// A jump is waiting (for the layout to get there, or a read).
    #[must_use]
    pub fn busy(&self) -> bool {
        self.pending.is_some() || !self.win_ok
    }

    fn view(&mut self, top: Mark, skip: Skip) {
        self.top = top;
        self.skip = skip;
        self.page_no = None;
        if !self.window_covers() {
            self.win_ok = false;
        }
        if self.win_ok {
            self.snap();
        }
    }

    /// The view's top, which is in the window, goes to where a line can start.
    /// A place from another text ([`BookState::moved`]) may be anywhere, also
    /// within a character: back to the start of its paragraph if that is near,
    /// else of its word.
    fn snap(&mut self) {
        let Some(w) = self.win.get(..usize::from(self.win_len)) else { return };
        let Some(i) = self.top.offset.checked_sub(self.win_base).map(|i| i as usize) else { return };
        let Some(&c) = w.get(i) else { return };
        let para = |c: u8| matches!(item_at(&[c], 0), Some((Item::Para(_), _)));
        let within = |c: u8| c & 0xC0 == 0x80;
        if self.top.offset == 0 || para(c) || !(self.top.first || within(c)) {
            return;
        }
        let low = i.saturating_sub(BEHIND as usize);
        let back = |f: &dyn Fn(u8) -> bool| (low..i).rev().find(|&k| f(w[k]));
        let mut kind = self.top.kind;
        let (at, first) = if let Some(k) = back(&para)
            && let Some((Item::Para(of), _)) = item_at(w, k)
        {
            kind = of;
            (k, true)
        } else if let Some(k) = back(&|c| c == b' ') {
            (k + 1, false)
        } else {
            (back(&|c| !within(c)).unwrap_or(i), false)
        };
        self.top = Mark { offset: self.win_base + at as u32, kind, style: 0, first };
    }

    /// The places are in the text of another book, whose file had the same
    /// name: where they belong in this one is known with the end of its text.
    fn is_other(&self) -> bool {
        self.state.text_len > 0 && self.state.src_size != self.src_size && self.state.has_places()
    }

    /// The whole text is known, of `text_len` bytes: the places are brought
    /// into it if they are from another one. Somebody who reads already stays
    /// where they are.
    fn settle(&mut self, text_len: u32) {
        if self.phase == Phase::Closed {
            return;
        }
        let (same, pos) = (!self.is_other(), self.state.pos);
        self.dirty |= self.state.moved(text_len, same);
        if self.phase == Phase::Ready && pos.offset < text_len {
            self.state.pos = pos;
        }
        (self.state.text_len, self.state.src_size) = (text_len, self.src_size);
    }

    /// The page holding `offset` is known (the layout got past it).
    fn known(&self, offset: u32) -> bool {
        self.complete || self.frontier > offset
    }

    /// The page holding `offset` from the cache, if it can tell (a later
    /// cached entry starts after it, or the cache ends with the last
    /// page).
    fn cached_page(&self, offset: u32) -> Option<(u32, Mark)> {
        let n = usize::from(self.idx_n);
        let c = self.idx_cache.get(..n)?;
        if c.first()?.offset > offset {
            return None;
        }
        let k = c.iter().rposition(|m| m.offset <= offset)?;
        let last_page = self.complete && self.idx_first + n as u32 == self.pages;
        (k + 1 < n || last_page).then_some((self.idx_first + k as u32, c[k]))
    }
}

/// The card work of the moment ends (done, failed or given up): the
/// files it still holds become orphans.
fn drop_work(work: &mut Work, orphans: &mut [Option<File>; 5]) {
    match core::mem::replace(work, Work::Idle) {
        Work::Convert(j) => {
            for f in [j.norm, j.toc].into_iter().chain(j.tables) {
                orphan(orphans, f);
            }
        }
        Work::Scan(j) => orphan(orphans, j.lib),
        Work::Idle => {}
    }
}

/// `f` (if any) to the orphans (dropped if they are all taken).
fn orphan(orphans: &mut [Option<File>; 5], f: Option<File>) {
    if let Some(f) = f
        && let Some(slot) = orphans.iter_mut().find(|o| o.is_none())
    {
        *slot = Some(f);
    }
}

/// Whether the card did not give it this time, and the next step is to ask
/// again. Not the same step: on the device no sector comes any more once one
/// has taken too long. `fails` counts what failed in a row, so a step asks this
/// once: what succeeds in it each time would begin the count anew.
fn again<T, E>(r: &Result<T, Error<E>>, fails: &mut u8) -> bool {
    let more = matches!(r, Err(Error::Io(_))) && *fails < AGAIN;
    *fails = if more { *fails + 1 } else { 0 };
    more
}

/// The beginning of a file, as much of it as there is; nothing of one that
/// there is not.
async fn head_of<D: BlockDevice>(
    vol: &mut Volume<'_, D>,
    path: &str,
    buf: &mut [u8],
) -> Result<(usize, Option<File>), Error<D::Error>> {
    match vol.open(path, OpenMode::Read).await {
        Ok(mut f) => Ok((vol.read_exact_or_eof(&mut f, buf).await?, Some(f))),
        Err(Error::NotFound) => Ok((0, None)),
        Err(e) => Err(e),
    }
}

/// The book cannot be read. Of one that is closed already nobody has to know.
fn failed(b: &mut Book) {
    if b.phase != Phase::Closed {
        b.phase = Phase::Failed;
    }
}

/// Writes the file of a reading state: in place when it exists (one sector,
/// nothing allocated). If the card fails, the old one is still there.
async fn write_state<D: BlockDevice>(vol: &mut Volume<'_, D>, path: &str, data: &[u8]) -> Result<(), Error<D::Error>> {
    match vol.open(path, OpenMode::ReadWrite).await {
        Ok(mut f) => {
            if vol.rewrite(&mut f, data).await? {
                return vol.write_entry(&mut f).await;
            }
        }
        Err(e @ Error::Io(_)) => return Err(e),
        Err(_) => {}
    }
    let mut f = vol.open(path, OpenMode::Truncate).await?;
    vol.write(&mut f, data).await?;
    vol.flush_file(&mut f).await
}

/// How far a conversion has got: the text up to `text_len`, made of the book up
/// to `from` ([`NormHeader::go_on`]).
fn part_header(b: &Book, encoding: u8, text_len: u32, from: u32) -> NormHeader {
    NormHeader {
        format: b.format as u8,
        encoding,
        complete: false,
        src_size: b.src_size,
        src_stamp: b.src_stamp,
        text_len,
        toc_count: 0,
        lang: from.to_le_bytes(),
    }
}

/// Entry `i` of the contents file.
async fn write_heading<D: BlockDevice>(
    vol: &mut Volume<'_, D>,
    toc: &mut Option<File>,
    i: u32,
    e: &TocEntry,
) -> Result<(), Error<D::Error>> {
    let Some(t) = toc else { return Err(Error::NotFound) };
    t.set_position(u64::from(i) * TOC_ENTRY as u64);
    vol.write(t, &files::encode_toc(e)).await.map(|_| ())
}

/// The text and the contents are all written: their entries, then the head
/// that says so.
async fn write_ends<D: BlockDevice>(
    vol: &mut Volume<'_, D>,
    txt: &mut File,
    toc: &mut File,
    h: &NormHeader,
) -> Result<(), Error<D::Error>> {
    vol.write_entry(txt).await?;
    vol.write_entry(toc).await?;
    txt.set_position(0);
    vol.write(txt, &h.encode()).await.map(|_| ())
}

fn permille(a: u32, b: u32) -> u16 {
    if b == 0 { 0 } else { u16::try_from(u64::from(a) * 1000 / u64::from(b)).unwrap_or(1000).min(1000) }
}

/// For [`Desk::dirs`]: the card does not give them, until another book is opened.
const NO_DIRS: u8 = u8::MAX;

/// A reading state to write.
#[derive(Clone, Copy, Debug)]
struct SaveRec {
    id: u32,
    rec: u16,
    text_len: u32,
    state: BookState,
}

impl SaveRec {
    fn of(b: &Book) -> SaveRec {
        SaveRec { id: b.id, rec: b.rec, text_len: b.length(), state: b.state }
    }
}

/// How a candidate's title and author are read.
#[allow(clippy::large_enum_variant)]
enum Head {
    /// No candidate.
    None,
    /// From its first bytes.
    Plain(MetaReader),
    /// From its package document (needs the scratch for a
    /// deflated one, else the file name stays the title).
    Epub(Epub),
}

/// The search of the library: a stack of folder cursors and the record
/// being made.
struct ScanJob {
    /// The library stays: this one only compares its sum with the folders.
    check: bool,
    /// The candidates so far, and their sum: [`LibHeader::sum`].
    seen: u16,
    sum: u32,
    stack: [Option<(DirCursor, u16)>; SCAN_DEPTH],
    depth: u8,
    path: PathBuf,
    lib: Option<File>,
    count: u16,
    keys: [u32; MAX_BOOKS],
    /// When they were read last, see [`BookState::turn`].
    turns: [u16; MAX_BOOKS],
    /// A candidate's head being read: how, its file (`Some` while there is
    /// one) and its record (each set in place: [`begin_meta`]).
    head: Head,
    cand: Option<File>,
    rec: LibRecord,
    started: bool,
    /// The first folder was opened, if there is one.
    entered: bool,
    /// Reads that failed in a row: [`again`].
    fails: u8,
    /// A book is not in the list, as the card did not take its record.
    bad: bool,
}

/// A sink for nothing (the library's EPUB reader writes no text).
struct Discard;

impl Sink for Discard {
    fn put(&mut self, _: &[u8]) {}
}

/// The card as the EPUB job sees it: the book, its scratch tables and its
/// contents file.
struct VolStore<'a, 'v, D: BlockDevice> {
    vol: &'a mut Volume<'v, D>,
    src: &'a mut File,
    tables: Option<&'a mut [Option<File>; 3]>,
    toc: Option<&'a mut File>,
    /// The card did not give the book's bytes this time.
    failed: bool,
    /// It failed with a table.
    refused: bool,
}

/// Goes to this place of the book, if there is a way to go. True if it is not there yet: again with the next step.
async fn is_far<D: BlockDevice>(vol: &mut Volume<'_, D>, src: &mut File, at: Option<u32>) -> bool {
    let Some(at) = at else { return false };
    src.set_position(at.into());
    matches!(vol.reach(src).await, Err(Error::Again))
}

impl<D: BlockDevice> Store for VolStore<'_, '_, D> {
    async fn read(&mut self, at: u32, buf: &mut [u8]) -> usize {
        self.src.set_position(u64::from(at));
        let r = self.vol.read_exact_or_eof(self.src, buf).await;
        self.failed |= matches!(r, Err(Error::Io(_)));
        r.unwrap_or(0)
    }

    async fn get(&mut self, t: Table, at: u32, buf: &mut [u8]) -> bool {
        let vol = &mut *self.vol;
        let Some(f) = (match t {
            Table::Toc => self.toc.as_deref_mut(),
            _ => self.tables.as_deref_mut().and_then(|ts| ts.get_mut(t as usize)).and_then(Option::as_mut),
        }) else {
            return false;
        };
        if u64::from(at) + buf.len() as u64 > f.size() {
            return false;
        }
        f.set_position(u64::from(at));
        let r = vol.read_exact_or_eof(f, buf).await;
        self.refused |= matches!(r, Err(Error::Io(_)));
        r.is_ok_and(|n| n == buf.len())
    }

    async fn put(&mut self, t: Table, at: u32, data: &[u8]) -> bool {
        let vol = &mut *self.vol;
        let Some(f) = (match t {
            Table::Toc => self.toc.as_deref_mut(),
            _ => self.tables.as_deref_mut().and_then(|ts| ts.get_mut(t as usize)).and_then(Option::as_mut),
        }) else {
            return false;
        };
        f.set_position(u64::from(at));
        let r = vol.write(f, data).await;
        self.refused |= matches!(r, Err(Error::Io(_)));
        r.is_ok()
    }
}

/// Bytes that one step reads of the book, or writes of its text: whole
/// sectors, and few steps. With 512 a book of 10 MB took 40,000.
const CHUNK: usize = 2048;
/// After so much more text a conversion writes down how far it has got, and
/// looks this much further for a place where it can go on from.
const KEEP_EVERY: u32 = 256 << 10;
const KEEP_WITHIN: u32 = 64 << 10;
/// Bytes the converter's output buffer holds: the last piece that it puts may
/// go beyond a chunk.
const OUT: usize = CHUNK + 512;

struct OutBuf {
    b: [u8; OUT],
    n: usize,
}

impl Sink for OutBuf {
    fn put(&mut self, b: &[u8]) {
        let end = (self.n + b.len()).min(OUT);
        let take = end - self.n;
        self.b[self.n..end].copy_from_slice(&b[..take]);
        self.n = end;
    }
    fn room(&self) -> usize {
        OUT - self.n
    }
}

/// What converts the book.
#[allow(clippy::large_enum_variant)]
enum Parse {
    /// Not started (the cache files are made first).
    None,
    Plain(Converter),
    Epub(Epub),
}

struct ConvJob {
    c: Parse,
    src: File,
    read: u32,
    /// Bytes of the text in the file.
    written: u32,
    inbuf: [u8; CHUNK],
    in_n: usize,
    in_at: usize,
    out: OutBuf,
    norm: Option<File>,
    toc: Option<File>,
    /// EPUB: the job's scratch tables ([`files::EPUB_TABLES`]).
    tables: [Option<File>; 3],
    toc_n: u32,
    eof: bool,
    /// Reads of the book that failed in a row: [`again`].
    fails: u8,
    /// The card failed with a table of the EPUB job. How often all began anew
    /// because it did not take something.
    refused: bool,
    restarts: u8,
    /// So much of the text is there from an earlier conversion, which this one
    /// repeats without writing it.
    have: u32,
    /// The header that the card has now, if the work was ever interrupted there.
    kept: Option<NormHeader>,
    /// The next one, once the text has got there; and whether that text and
    /// its size are on the card.
    keep: Option<NormHeader>,
    safe: bool,
}

/// Page-index entries the layout job holds before writing (64 written at
/// a time; a 64-byte piece of text adds at most 64).
const TAIL: usize = 128;

struct LayoutJob {
    pg: Paginator,
    key: u32,
    idx: File,
    /// Entries written to the file, and the ones held.
    written: u32,
    tail: [Mark; TAIL],
    tail_n: usize,
    started: bool,
    /// Reads that failed in a row: [`again`].
    fails: u8,
    /// The card does not give the rest of the text.
    ends: bool,
    /// The card did not take a part of the index: it is not whole.
    bad: bool,
}

/// The card work of the moment.
#[allow(clippy::large_enum_variant)]
enum Work {
    Idle,
    Scan(ScanJob),
    Convert(ConvJob),
}

/// The Books app's model: what the screens read and their requests change
/// (the UI side). Card work is the [`Desk`]'s ([`Desk::step_with`]), which
/// is lent the model for one step at a time: the firmware's UI task and
/// storage task never hold it at once, the
/// simulator and the tests keep both in a [`Books`].
///
/// A request only changes the model; what it asks of the card (open a
/// book, write the reading state, drop the open book's files or its
/// layout) waits in it for the next step.
pub struct Shelf {
    pub lib: Library,
    pub book: Book,
    pub find: Finding,
    /// The layout the reader asked for (and the font id it measures with).
    pub params: Option<Params>,
    /// Open asked for this library row.
    open: Option<u16>,
    /// A reading state to write (the open book's, or the one before).
    save: Option<SaveRec>,
    close: bool,
    /// The open book's files and its conversion or layout are given up
    /// (another book opens).
    drop_book: bool,
    /// The layout job is given up (a new layout key).
    drop_layout: bool,
    /// Step count (tests).
    pub steps: u32,
}

impl Default for Shelf {
    fn default() -> Self {
        Shelf::new()
    }
}

/// What the next step of the card work does, for the firmware's work
/// costs (each kind has its own measured need): writes (the sector cache
/// written back, a job's files' entries, the reading state, a library
/// title; a folder looked up or made), the library search, reads (the
/// library's rows, a book opened, the text window, a jump through the
/// page index, contents rows), a conversion piece, a layout piece.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Write = 0,
    Scan = 1,
    Read = 2,
    Convert = 3,
    Layout = 4,
}

/// Kinds of [`Kind`] and their names (for logs).
pub const KINDS: usize = 5;
pub const KIND_NAMES: [&str; KINDS] = ["bwrite", "bscan", "bread", "bconv", "blay"];

/// Bytes of the card side's I/O buffer ([`Desk`]): the largest read or
/// write one step makes into or from RAM of its own (the layout's last
/// index write, 128 entries; the library header and order; a record; the
/// reading state). In the desk, not in the step's future.
const IO: usize = 1024;
/// So much of the text the layout reads at once, where there is lent memory
/// for it; else [`IO`].
const LAYOUT_READ: usize = 4096;
const _: () = assert!(
    TAIL * INDEX_ENTRY <= IO
        && LIB_HEADER + LIB_ORDER <= IO
        && LIB_RECORD <= IO
        && STATE_BYTES <= IO
        && files::LIB_NAMES <= IO
        && IDX_CACHE * INDEX_ENTRY <= IO
);

/// The card side of the Books app: the card work of the moment, the open
/// book's files and what the steps need between them (the firmware's card
/// task owns it; [`Desk::step_with`] borrows the [`Shelf`] for a step).
pub struct Desk {
    work: Work,
    /// Laying the open book out: also while its text is still being made, as
    /// far as there is any.
    laying: Option<LayoutJob>,
    /// The last step laid out, so the next one converts.
    laid_out: bool,
    /// Reading files of the open book (read only after conversion).
    norm: Option<File>,
    idx: Option<File>,
    tocf: Option<File>,
    path: PathBuf,
    /// Folders of [`files::DIRS`] made so far (one per step: making a
    /// folder zeroes a cluster).
    dirs: u8,
    /// Dirty sectors to write back, one per step.
    flush: bool,
    /// An EPUB's package named its title and author: its library record
    /// to rewrite (a step of its own).
    retitle: Option<(u16, MetaText<64>, MetaText<48>)>,
    /// Files a job wrote and left (given up, or the EPUB job's tables):
    /// their entries are written, one per step, before other work (so no
    /// cluster is lost and a file is not opened again before).
    orphans: [Option<File>; 5],
    /// A folder may be made (a cluster zeroed: 256 sectors written on a
    /// card with 128 KiB clusters). The firmware clears it while music
    /// plays; a missing folder then waits ([`Desk::wants_mkdir`]).
    pub mkdir: bool,
    /// A folder is missing and `mkdir` was off.
    mkdir_wait: bool,
    /// The open in progress: its next step ([`Desk::open_more`]).
    opening: Option<Opening>,
    /// Reads for the library, an open or the reader that failed in a row:
    /// [`again`]. And writes of a reading state.
    fails: u8,
    /// The same for what is only in memory.
    flush_fails: u8,
    /// How far an earlier conversion of that book has got.
    found: Option<NormHeader>,
    /// The book that was closed last is not converted to its end, and
    /// something else has the desk. (Else the conversion just goes on.)
    behind: bool,
    /// The card goes: nothing new begins, see [`Desk::leave`].
    leaving: bool,
    /// The steps' reads and writes of their own ([`IO`]).
    io: [u8; IO],
    /// A directory entry (a book's size and time when it opens).
    entry: DirEntry,
}

impl Default for Desk {
    fn default() -> Self {
        Desk::new()
    }
}

/// The model and its card work in one (the simulator, the tests): the
/// [`Shelf`]'s fields and requests through `Deref`, the [`Desk`]'s steps.
#[derive(Default)]
pub struct Books {
    pub shelf: Shelf,
    pub desk: Desk,
}

impl core::ops::Deref for Books {
    type Target = Shelf;
    fn deref(&self) -> &Shelf {
        &self.shelf
    }
}

impl core::ops::DerefMut for Books {
    fn deref_mut(&mut self) -> &mut Shelf {
        &mut self.shelf
    }
}

impl Books {
    #[must_use]
    pub fn new() -> Books {
        Books { shelf: Shelf::new(), desk: Desk::new() }
    }

    /// [`Desk::step_with`] without the scratch.
    pub async fn step<D: BlockDevice>(&mut self, vol: &mut Volume<'_, D>, m: &dyn Metrics) -> bool {
        self.desk.step_with(&mut self.shelf, vol, m, None).await
    }

    /// [`Desk::step_with`].
    pub async fn step_with<D: BlockDevice>(
        &mut self,
        vol: &mut Volume<'_, D>,
        m: &dyn Metrics,
        scratch: Option<&mut [u8]>,
    ) -> bool {
        self.desk.step_with(&mut self.shelf, vol, m, scratch).await
    }

    /// [`Desk::needs_scratch`].
    #[must_use]
    pub fn needs_scratch(&self) -> bool {
        self.desk.needs_scratch(&self.shelf)
    }
}

impl Shelf {
    #[must_use]
    pub fn new() -> Shelf {
        Shelf {
            lib: Library::default(),
            book: Book::default(),
            find: Finding::NONE,
            params: None,
            open: None,
            save: None,
            close: false,
            drop_book: false,
            drop_layout: false,
            steps: 0,
        }
    }

    /// Opens the book at `path`, whether the library has it or not. Its
    /// position and bookmarks are the same either way. False if that is no
    /// book, or the path is too long.
    pub fn open_path(&mut self, path: &str) -> bool {
        Format::from_name(path).is_some_and(|f| self.open_as(path, f))
    }

    /// Opens any file as plain text. False if the path is too long.
    pub fn open_as_text(&mut self, path: &str) -> bool {
        self.open_as(path, Format::Txt)
    }

    fn open_as(&mut self, path: &str, format: Format) -> bool {
        if path.len() > files::PATH_MAX {
            return false;
        }
        let name = path.rsplit_once('/').map_or(path, |p| p.1);
        self.request(Req::Open(LOOSE));
        let b = &mut self.book;
        b.src.clear();
        b.src.push(path);
        (b.id, b.format, b.rec) = (files::book_id(path), format, LOOSE);
        b.title.push_str(name.rsplit_once('.').map_or(name, |n| n.0));
        true
    }

    /// Opens the book with this number, see [`Library::record_of`].
    pub fn open_record(&mut self, rec: u16) -> bool {
        let row = (0..self.lib.count).find(|r| self.lib.record_of(*r) == Some(rec));
        row.map(|r| self.request(Req::Open(r))).is_some()
    }

    /// Looks for words in the open book, from the page that is shown on; the
    /// same ones again: for the next place. [`Finding::state`] says what came
    /// of it, and the page with them is shown.
    pub fn find(&mut self, words: &str) {
        let (f, top) = (&mut self.find, self.book.top.offset);
        let mut n = 0;
        let mut same = true;
        for (slot, c) in f.what.iter_mut().zip(words.trim().chars().map(fold)) {
            same &= *slot == c;
            (*slot, n) = (c, n + 1);
        }
        same &= n == f.n;
        f.n = n;
        f.from = match f.state {
            Found::At(at, _) if same => at + 1,
            _ => top,
        };
        (f.at, f.wrapped) = (f.from, false);
        f.state = if n > 0 && self.book.phase == Phase::Ready { Found::Looking } else { Found::Idle };
    }

    /// Nobody looks for anything any more.
    pub fn end_find(&mut self) {
        self.find.state = Found::Idle;
    }

    /// A screen's request. Cheap, and only the model: the card work
    /// happens in [`Desk::step_with`].
    pub fn request(&mut self, r: Req) {
        let b = &mut self.book;
        match r {
            Req::Library(scope) => {
                if self.lib.phase == LibPhase::Unknown {
                    self.lib.phase = LibPhase::Loading;
                    self.lib.scope = scope;
                } else if self.lib.phase == LibPhase::Ready {
                    if self.lib.scope != scope {
                        self.lib.rescan = Some(scope);
                    }
                    // Another one may have been read last.
                    self.lib.reorder = self.lib.recent;
                }
            }
            Req::Rescan(scope) => self.lib.rescan = Some(scope),
            Req::Check => self.lib.unsure = true,
            Req::Recent(recent) => {
                self.lib.reorder |= self.lib.recent != recent;
                self.lib.recent = recent;
            }
            Req::Rows(first) => {
                // A screen asks for the first row that it misses.
                let l = &mut self.lib;
                l.want = Some(window_for(first.into(), l.first.into(), LIB_ROWS as u32) as u16);
            }
            Req::Open(row) => {
                if b.dirty && b.phase == Phase::Ready {
                    self.save = Some(SaveRec::of(b));
                }
                // The open book's files go (its conversion or layout is
                // given up) before anything else in the next step. A close
                // asked before (the reader left, its state staged above)
                // is done by that: still pending, its step would mark the
                // book being opened Closed.
                self.drop_book = true;
                self.close = false;
                self.open = Some(row);
                self.book.reset(Phase::Opening, row);
                self.find.state = Found::Idle;
                if let Some(r) = self.lib.row(row) {
                    self.book.title = r.title;
                }
            }
            Req::Close => {
                if b.dirty && b.phase == Phase::Ready {
                    self.save = Some(SaveRec::of(b));
                    b.dirty = false;
                    b.moves = 0;
                }
                self.close = true;
            }
            Req::Params(p) => {
                if self.params != Some(p) {
                    let relayout = self.params.map(|o| o.key()) != Some(p.key());
                    self.params = Some(p);
                    if relayout && b.phase == Phase::Ready {
                        self.drop_layout = true;
                        b.complete = false;
                        b.pages = 0;
                        b.laid = 0;
                        b.frontier = 0;
                        b.idx_n = 0;
                        b.no_index = false;
                        b.search = None;
                        b.page_no = None;
                        // The view stays at its top (re-layout keeps the
                        // position).
                        b.skip = Skip::None;
                    }
                }
            }
            Req::Show(m) => {
                b.pending = None;
                b.view(m, Skip::None);
            }
            Req::PrevPage => b.pending = (b.top.offset > 0).then_some(Pending::Prev),
            Req::LineUp => b.pending = (b.top.offset > 0).then_some(Pending::Up),
            Req::Permille(p) => {
                let at = u32::try_from(u64::from(b.length()) * u64::from(p.min(1000)) / 1000).unwrap_or(0);
                b.pending = Some(Pending::At(at.min(b.length().saturating_sub(1))));
            }
            Req::Toc(i) => b.pending = (i < b.toc_count).then_some(Pending::Toc(i)),
            Req::TocRows(first) => {
                let there = b.toc_n > 0;
                b.toc_want = Some(if there { window_for(first, b.toc_first, TOC_ROWS as u32) } else { first });
            }
            Req::Chapter(next) => b.pending = (b.toc_count > 0).then_some(Pending::Chapter(next)),
            Req::AddBookmark(m) => {
                let mut snippet = MetaText::<SNIPPET>::default();
                if let Some((base, w, _)) = b.window()
                    && let Some(from) = m.offset.checked_sub(base)
                {
                    let mut i = from as usize;
                    let mut full = false;
                    while let Some((it, n)) = item_at(w, i) {
                        if snippet.len >= SNIPPET as u8 - 4 {
                            full = true;
                            break;
                        }
                        match it {
                            Item::Char(c) => snippet.push(c),
                            Item::Para(_) if i > from as usize => snippet.push(' '),
                            _ => {}
                        }
                        i += n;
                    }
                    // Cut at a word, an ellipsis after it.
                    if full && let Some(sp) = snippet.as_str().rfind(' ').filter(|&k| k > 0) {
                        snippet.len = sp as u8;
                        snippet.push('…');
                    }
                }
                if b.state.add(Bookmark { mark: m, snippet }) {
                    b.dirty = true;
                }
            }
            Req::RestoreBookmark(b_mark) => b.dirty |= b.state.add(b_mark),
            Req::DeleteBookmark(i) => {
                b.state.remove(usize::from(i));
                b.dirty = true;
            }
            Req::Bookmark(i) => {
                if let Some(bm) = b.state.bookmarks().get(usize::from(i)).copied() {
                    b.pending = None;
                    b.view(bm.mark, Skip::None);
                }
            }
            Req::Seen(m) => {
                if b.state.pos != m {
                    b.state.pos = m;
                    b.dirty = true;
                    b.moves = b.moves.saturating_add(1);
                }
            }
        }
    }

    /// The card went away and came back (the firmware's USB hand-over):
    /// the card side starts afresh ([`Desk::new`]), so the open book is
    /// opened again (at its saved position: write it first,
    /// [`Desk::suspend`]) and the library is read again.
    pub fn card_back(&mut self) {
        self.save = None;
        self.close = false;
        self.drop_book = false;
        self.drop_layout = false;
        if self.lib.phase != LibPhase::Unknown {
            self.lib.phase = LibPhase::Loading;
            self.lib.rescan = None;
        }
        match self.book.phase {
            Phase::Closed => {}
            // Its row may have changed, its path has not.
            _ if !self.book.src.is_empty() => {
                let (path, format) = (self.book.src, self.book.format);
                self.open_as(path.as_str(), format);
            }
            _ => {
                let row = self.book.row;
                self.open = Some(row);
                self.book.reset(Phase::Opening, row);
            }
        }
    }
}

impl Desk {
    #[must_use]
    pub fn new() -> Desk {
        Desk {
            work: Work::Idle,
            laying: None,
            laid_out: false,
            norm: None,
            idx: None,
            tocf: None,
            path: PathBuf::new(),
            dirs: 0,
            flush: false,
            retitle: None,
            orphans: [None, None, None, None, None],
            mkdir: true,
            mkdir_wait: false,
            opening: None,
            fails: 0,
            flush_fails: 0,
            found: None,
            behind: false,
            leaving: false,
            io: [0; IO],
            entry: DirEntry::new(),
        }
    }

    /// As new, for another card: in place, see [`Desk::reset`].
    pub fn renew(&mut self) {
        self.reset();
        self.laid_out = false;
        self.flush_fails = 0;
        self.leaving = false;
    }

    /// As new, in place (`suspend`; a `Desk` built and moved was 7.7 KB of
    /// the card task's frame). The buffers' bytes are left.
    fn reset(&mut self) {
        self.work = Work::Idle;
        self.laying = None;
        self.norm = None;
        self.idx = None;
        self.tocf = None;
        self.path.clear();
        self.dirs = 0;
        self.flush = false;
        self.retitle = None;
        self.orphans = [None, None, None, None, None];
        self.mkdir = true;
        self.mkdir_wait = false;
        self.opening = None;
        self.fails = 0;
        self.found = None;
        self.behind = false;
    }

    /// Drop the open book's files (its state is written by the close
    /// step first when it has changed). Its conversion goes on.
    fn close_now(&mut self) {
        self.opening = None;
        self.fails = 0;
        self.norm = None;
        self.idx = None;
        self.tocf = None;
        self.drop_layout();
    }

    /// The same for good: another book is opened, or the card goes. The
    /// conversion goes on where it was last written down when the book is
    /// opened again.
    fn drop_book(&mut self) {
        self.close_now();
        if self.dirs == NO_DIRS {
            self.dirs = 0;
        }
        self.behind = false;
        if matches!(self.work, Work::Convert(_)) {
            drop_work(&mut self.work, &mut self.orphans);
        }
    }

    fn drop_layout(&mut self) {
        let idx = self.laying.take().map(|j| j.idx);
        orphan(&mut self.orphans, idx);
    }

    /// The card is about to go. The next steps write down where the reader is
    /// and end what is being made, a search too; then they say that there is
    /// nothing to do, whatever is asked for. What was left goes on with a new
    /// desk, as after a loss of power.
    pub fn leave(&mut self, sh: &mut Shelf) {
        sh.request(Req::Close);
        self.leaving = true;
    }

    /// Card work wants the scratch ([`crate::inflate::SCRATCH`] bytes):
    /// an EPUB being converted or its title read. Lend it, unchanged,
    /// to every step while this says so (the decoder arena when no track
    /// is loaded); a conversion that loses it in the middle of
    /// an entry starts again, a title read falls back to the file name.
    #[must_use]
    pub fn needs_scratch(&self, sh: &Shelf) -> bool {
        match &self.work {
            Work::Convert(_) => sh.book.format == Format::Epub,
            Work::Scan(j) => j.cand.is_some() && matches!(j.head, Head::Epub(_)),
            _ => false,
        }
    }

    /// A folder the work needs is missing and [`Desk::mkdir`] is off: the
    /// work waits for a step with it on.
    #[must_use]
    pub fn wants_mkdir(&self) -> bool {
        self.mkdir_wait
    }

    /// What the next step does ([`Kind`]; `None`: nothing to do as far as
    /// the model tells, the step would return `false`). Follows
    /// [`Desk::step_with`]'s order.
    #[must_use]
    pub fn next_kind(&self, sh: &Shelf) -> Option<Kind> {
        let b = &sh.book;
        if self.flush
            || self.orphans.iter().any(Option::is_some)
            || (usize::from(self.dirs) < files::DIRS.len() && self.needs_dirs(sh))
            || sh.save.is_some()
            || (b.dirty && b.moves >= SAVE_EVERY && b.phase == Phase::Ready)
            || self.retitle.is_some()
        {
            return Some(Kind::Write);
        }
        if sh.close || sh.drop_book || sh.drop_layout {
            return Some(Kind::Read);
        }
        let idle = matches!(b.phase, Phase::Closed | Phase::Failed);
        if (idle && sh.lib.rescan.is_some()) || matches!(&self.work, Work::Scan(j) if !j.check) {
            return Some(Kind::Scan);
        }
        if sh.lib.phase == LibPhase::Loading
            || (sh.lib.reorder && sh.lib.phase == LibPhase::Ready)
            || (sh.lib.want.is_some() && sh.lib.phase == LibPhase::Ready)
            || sh.open.is_some()
            || self.opening.is_some()
        {
            return Some(Kind::Read);
        }
        let converting = matches!(self.work, Work::Convert(_));
        if b.phase != Phase::Ready {
            let checks = sh.lib.phase == LibPhase::Ready && (sh.lib.unsure || matches!(self.work, Work::Scan(_)));
            let rest = self.behind && b.phase == Phase::Closed;
            let read = rest.then_some(Kind::Read);
            return converting.then_some(Kind::Convert).or(checks.then_some(Kind::Scan)).or(read);
        }
        if (!b.win_ok && b.has_top())
            || sh.find.state == Found::Looking
            || b.pending.is_some()
            || b.page_no.is_none()
            || b.toc_want.is_some()
        {
            return Some(Kind::Read);
        }
        if converting && (self.laid_out || !self.can_lay_out(sh)) {
            return Some(Kind::Convert);
        }
        (!b.complete && sh.params.is_some()).then_some(Kind::Layout)
    }

    /// The card is about to go away (the firmware's USB hand-over): the
    /// reading state written, the files the jobs left closed, the sector
    /// cache written back (at most `max` steps); then the desk starts
    /// afresh and [`Shelf::card_back`] reopens what was open.
    pub async fn suspend<D: BlockDevice>(&mut self, sh: &mut Shelf, vol: &mut Volume<'_, D>, max: u32) {
        let b = &mut sh.book;
        if b.dirty && b.phase == Phase::Ready {
            sh.save = Some(SaveRec::of(b));
            b.dirty = false;
            b.moves = 0;
        }
        // The open book's work is given up (its files become orphans).
        self.drop_book();
        drop_work(&mut self.work, &mut self.orphans);
        self.retitle = None;
        let mkdir = self.mkdir;
        for _ in 0..max {
            if !self.flush && self.orphans.iter().all(Option::is_none) && sh.save.is_none() {
                break;
            }
            if sh.save.is_some() {
                self.save_state(sh, vol).await;
                continue;
            }
            if self.flush {
                self.write_back(vol).await;
                continue;
            }
            if let Some(k) = self.orphans.iter().position(Option::is_some)
                && let Some(mut f) = self.orphans[k].take()
            {
                let _ = vol.write_entry(&mut f).await;
                self.flush = true;
            }
        }
        self.reset();
        self.mkdir = mkdir;
        sh.card_back();
    }

    /// One piece of card work on the model `sh`. True if the model changed
    /// (the screens look again). `scratch` lends the EPUB job its inflate
    /// window and tables ([`Desk::needs_scratch`]): without it an EPUB
    /// waits for it. Also the layout reads the text into it, in larger pieces
    /// than without.
    pub async fn step_with<D: BlockDevice>(
        &mut self,
        sh: &mut Shelf,
        vol: &mut Volume<'_, D>,
        m: &dyn Metrics,
        scratch: Option<&mut [u8]>,
    ) -> bool {
        sh.steps = sh.steps.wrapping_add(1);
        // What the requests gave up: the open book's files and work, a
        // layout of other parameters (before anything reads them).
        if core::mem::take(&mut sh.drop_book) {
            self.drop_book();
        }
        if core::mem::take(&mut sh.drop_layout) {
            self.drop_layout();
        }
        // 0. Write-back of what the last job left in the sector cache.
        if self.flush {
            self.write_back(vol).await;
            return true;
        }
        // Entries of files a job left.
        if let Some(k) = self.orphans.iter().position(Option::is_some) {
            if let Some(mut f) = self.orphans[k].take() {
                let _ = vol.write_entry(&mut f).await;
            }
            self.flush = true;
            return true;
        }
        // Folders a job needs, one per step: looked up, and made only when
        // `mkdir` allows (making one zeroes a cluster).
        if usize::from(self.dirs) < files::DIRS.len() && self.needs_dirs(sh) {
            let d = files::DIRS[usize::from(self.dirs)];
            let mut there = vol.open_dir(d).await.map(|_| ());
            if matches!(there, Err(Error::NotFound)) {
                if !self.mkdir {
                    self.mkdir_wait = true;
                    return false;
                }
                there = vol.create_dir(d).await;
            }
            if again(&there, &mut self.fails) {
                return true;
            }
            self.mkdir_wait = false;
            self.dirs = if matches!(there, Err(Error::Io(_))) { NO_DIRS } else { self.dirs + 1 };
            return true;
        }
        // 1. The reading state: when the reader closes, another book
        // opens, or often enough while reading.
        if sh.book.dirty && sh.book.moves >= SAVE_EVERY && sh.book.phase == Phase::Ready {
            sh.save = Some(SaveRec::of(&sh.book));
            sh.book.dirty = false;
            sh.book.moves = 0;
        }
        if sh.save.is_some() {
            self.save_state(sh, vol).await;
            return true;
        }
        if let Some(rec) = stage_names(&mut self.retitle, &mut self.io) {
            if let Ok(mut lf) = vol.open(LIBRARY_PATH, OpenMode::ReadWrite).await {
                lf.set_position(files::lib_record_at(rec) + files::LIB_NAMES_AT as u64);
                if vol.write(&mut lf, &self.io[..files::LIB_NAMES]).await.is_ok() {
                    let _ = vol.flush_file(&mut lf).await;
                }
            }
            self.flush = true;
            return true;
        }
        if sh.close {
            sh.close = false;
            self.close_now();
            sh.book.phase = Phase::Closed;
            return true;
        }
        if self.leaving {
            // Its files become orphans, whose entries are written above.
            let works = !matches!(self.work, Work::Idle);
            drop_work(&mut self.work, &mut self.orphans);
            return works;
        }
        // 2. The library.
        let searching = matches!(&self.work, Work::Scan(j) if !j.check);
        if !searching
            && matches!(sh.book.phase, Phase::Closed | Phase::Failed)
            && let Some(scope) = sh.lib.rescan.take()
        {
            sh.lib.unsure = false;
            if matches!(self.work, Work::Convert(_)) {
                self.behind = true;
                drop_work(&mut self.work, &mut self.orphans);
            }
            // Its record may be another one from now on.
            sh.book.rec = LOOSE;
            sh.lib.scope = scope;
            sh.lib.phase = LibPhase::Searching;
            sh.lib.found = 0;
            sh.lib.count = 0;
            sh.lib.loaded = 0;
            begin_scan(&mut self.work, false);
            return true;
        }
        if searching {
            return self.scan_step(sh, vol, scratch).await;
        }
        if sh.lib.phase == LibPhase::Loading {
            self.load_library(sh, vol).await;
            // The card may have been in another device since.
            sh.lib.unsure |= sh.lib.phase == LibPhase::Ready;
            return true;
        }
        if sh.lib.reorder && sh.lib.phase == LibPhase::Ready {
            sh.lib.reorder = false;
            self.load_library(sh, vol).await;
            return true;
        }
        // Rows already loaded: nothing done, and the work below goes on in
        // this step. (Returning "nothing to do" here ended the firmware's
        // card work with an open still pending: the book never opened.)
        if let Some(first) = sh.lib.want
            && sh.lib.phase == LibPhase::Ready
            && self.rows_step(sh, vol, first).await
        {
            return true;
        }
        // 3. Opening a book.
        if let Some(row) = sh.open.take() {
            self.open_book(sh, vol, row).await;
            return true;
        }
        if let Some(at) = self.opening {
            self.open_more(sh, vol, at).await;
            return true;
        }
        let converting = matches!(self.work, Work::Convert(_));
        if sh.book.phase != Phase::Ready {
            if converting {
                return self.convert_step(sh, vol, scratch).await;
            }
            if sh.lib.phase != LibPhase::Ready || !(sh.lib.unsure || matches!(self.work, Work::Scan(_))) {
                // The rest of the book that was read last.
                if !core::mem::take(&mut self.behind) || sh.book.phase != Phase::Closed {
                    return false;
                }
                self.opening = Some(Opening::Cache);
                return true;
            }
            // Nobody reads: whether the list is still right.
            if core::mem::take(&mut sh.lib.unsure) {
                begin_scan(&mut self.work, true);
            }
            return self.scan_step(sh, vol, scratch).await;
        }
        // 4. The reader: its window, jumps, contents, then the text that is
        // still being made, by turns with the layout.
        if !sh.book.win_ok && sh.book.has_top() {
            self.load_window(sh, vol).await;
            return true;
        }
        if sh.find.state == Found::Looking && (!converting || sh.find.at + IO as u32 <= sh.book.text_len) {
            self.find_step(sh, vol).await;
            return true;
        }
        if sh.book.pending.is_some() && self.resolve(sh, vol).await {
            return true;
        }
        if sh.book.page_no.is_none() && self.find_page_no(sh, vol).await {
            return true;
        }
        if let Some(first) = sh.book.toc_want.take() {
            self.load_toc(sh, vol, first).await;
            return true;
        }
        self.laid_out = !self.laid_out;
        if converting && (!self.laid_out || !self.can_lay_out(sh)) {
            self.laid_out = false;
            return self.convert_step(sh, vol, scratch).await;
        }
        let Some(p) = sh.params else { return false };
        let mut scratch = scratch;
        if !sh.book.complete && self.layout_step(sh, vol, p, m, scratch.as_deref_mut()).await {
            return true;
        }
        if converting {
            return self.convert_step(sh, vol, scratch).await;
        }
        if !sh.book.busy() {
            return false;
        }
        // Nothing more comes of the book. A jump that needs its page index
        // cannot be made if the card did not take that; and if it did not give
        // the end of the text, there is nothing to show of that.
        if !(sh.book.complete && sh.book.pending.take().is_some()) {
            self.fail(sh);
        }
        true
    }

    // ----- library ------------------------------------------------------

    async fn load_library<D: BlockDevice>(&mut self, sh: &mut Shelf, vol: &mut Volume<'_, D>) {
        let buf = &mut self.io[..LIB_HEADER + LIB_ORDER];
        let r = head_of(vol, LIBRARY_PATH, buf).await;
        if again(&r, &mut self.fails) {
            sh.lib.reorder |= sh.lib.phase == LibPhase::Ready;
            return;
        }
        let ok = r.is_ok_and(|r| r.0 == LIB_HEADER + LIB_ORDER);
        match LibHeader::decode(buf).filter(|h| ok && h.complete) {
            Some(h) if h.scope == sh.lib.scope as u8 => {
                sh.lib.count = h.count;
                let n = usize::from(h.count).min(MAX_BOOKS);
                sh.lib.order[..n].copy_from_slice(&order_of(buf, sh.lib.recent)[..n]);
                sh.lib.phase = LibPhase::Ready;
                sh.lib.reorder = false;
                sh.lib.loaded = 0;
                sh.lib.want.get_or_insert(0);
            }
            _ => {
                // None yet, damaged, or of the other scope: search.
                sh.lib.rescan = Some(sh.lib.scope);
            }
        }
    }

    async fn rows_step<D: BlockDevice>(&mut self, sh: &mut Shelf, vol: &mut Volume<'_, D>, first: u16) -> bool {
        let lib = &mut sh.lib;
        let first = first.min(lib.count.saturating_sub(1));
        if lib.first != first {
            lib.move_to(first);
        }
        let rows = LIB_ROWS.min(usize::from(lib.count - first));
        if (0..rows).all(|k| lib.has(k)) {
            lib.want = None;
            return false;
        }
        // Two records per step.
        let mut f = match vol.open(LIBRARY_PATH, OpenMode::Read).await {
            Ok(f) => f,
            r => {
                if !again(&r, &mut self.fails) {
                    lib.want = None;
                    lib.phase = LibPhase::Unknown;
                }
                return true;
            }
        };
        let rec = &mut self.io[..LIB_RECORD];
        for _ in 0..2 {
            let Some(k) = (0..rows).find(|k| !lib.has(*k)) else { break };
            let Some(r) = lib.record_of(first + k as u16) else { break };
            f.set_position(files::lib_record_at(r));
            let r = vol.read_exact_or_eof(&mut f, rec).await;
            if again(&r, &mut self.fails) {
                return true;
            }
            let ok = r.is_ok_and(|n| n == LIB_RECORD);
            let d = if ok { LibRecord::decode(rec) } else { LibRecord::default() };
            lib.rows[k] = BookRow { title: d.title, author: d.author, format: d.format, progress: d.progress };
            lib.loaded |= 1 << k;
        }
        true
    }

    /// Card work that writes is waiting (its folders are made first).
    fn needs_dirs(&self, sh: &Shelf) -> bool {
        sh.save.is_some()
            || matches!(&self.work, Work::Scan(j) if !j.started && !j.check)
            || matches!(&self.work, Work::Convert(j) if matches!(j.c, Parse::None))
            || (sh.book.phase == Phase::Ready && !sh.book.complete && self.laying.is_none())
    }

    async fn scan_step<D: BlockDevice>(
        &mut self,
        sh: &mut Shelf,
        vol: &mut Volume<'_, D>,
        scratch: Option<&mut [u8]>,
    ) -> bool {
        let scope = sh.lib.scope;
        let Work::Scan(job) = &mut self.work else { return false };
        if !job.started {
            job.started = true;
            if !job.check {
                let f = vol.open(LIBRARY_PATH, OpenMode::Truncate).await;
                if again(&f, &mut job.fails) {
                    job.started = false;
                    return true;
                }
                let Ok(mut f) = f else {
                    drop_work(&mut self.work, &mut self.orphans);
                    sh.lib.phase = LibPhase::Ready;
                    return true;
                };
                let _ = vol.write(&mut f, &[0u8; LIB_HEADER + LIB_ORDER]).await;
                job.lib = Some(f);
            }
            return true;
        }
        if job.depth == 0 && !job.entered {
            let root = vol.open_dir(scope.root()).await;
            if again(&root, &mut job.fails) {
                return true;
            }
            job.entered = true;
            match root {
                Ok(c) => {
                    job.stack[0] = Some((c, 0));
                    job.depth = 1;
                    job.path.clear();
                    if scope.root() != "/" {
                        job.path.push(scope.root());
                    }
                }
                // No books folder: an empty library.
                Err(_) => job.depth = 0,
            }
            return true;
        }
        if job.cand.is_some() {
            return Self::meta_step(job, vol, &mut sh.lib, &mut self.io, &mut self.path, scratch).await;
        }
        if job.depth == 0 || usize::from(job.seen) >= MAX_BOOKS && job.cand.is_none() {
            if job.check {
                let head = &mut self.io[..LIB_HEADER];
                let whole = match vol.open(LIBRARY_PATH, OpenMode::Read).await {
                    Ok(mut f) => vol.read_exact_or_eof(&mut f, head).await.is_ok_and(|n| n == LIB_HEADER),
                    Err(_) => false,
                };
                if LibHeader::decode(head).is_none_or(|h| !whole || h.sum != job.sum) {
                    sh.lib.rescan = Some(scope);
                }
                self.work = Work::Idle;
                return true;
            }
            Self::finish_scan(job, vol, &mut sh.lib, &mut self.io, scope).await;
            drop_work(&mut self.work, &mut self.orphans);
            self.flush = true;
            return true;
        }
        for _ in 0..SCAN_ENTRIES {
            let d = usize::from(job.depth) - 1;
            let Some((mut cur, plen)) = job.stack[d] else {
                job.depth = 0;
                return true;
            };
            let more = vol.read_dir_step(&mut cur, &mut self.entry).await;
            if again(&more, &mut job.fails) {
                // The cursor may be within a name: from where it was.
                return true;
            }
            job.stack[d] = Some((cur, plen));
            if matches!(more, Err(Error::Again)) {
                return true;
            }
            let more = more.unwrap_or(false);
            if !more {
                // Back in the parent folder.
                job.depth -= 1;
                job.path.truncate(usize::from(plen));
                if job.depth == 0 {
                    return true;
                }
                continue;
            }
            let name = self.entry.name();
            let attr = self.entry.attributes();
            if name.starts_with('.') || attr & 0x06 != 0 || name.eq_ignore_ascii_case("System Volume Information") {
                continue;
            }
            if self.entry.is_dir() {
                if usize::from(job.depth) < SCAN_DEPTH {
                    let here = job.path.len();
                    if let Ok(c) = vol.dir_cursor(&self.entry)
                        && job.path.push("/")
                        && job.path.push(name)
                    {
                        job.stack[usize::from(job.depth)] = Some((c, here as u16));
                        job.depth += 1;
                    } else {
                        job.path.truncate(here);
                    }
                }
                continue;
            }
            let Some(format) = Format::from_name(name) else { continue };
            if let Ok(f) = vol.open_entry(&self.entry)
                && begin_meta(job, &self.entry, format, f)
            {
                job.seen += 1;
                job.sum = job.sum.wrapping_add(job.rec.sum());
                if !job.check {
                    return true;
                }
                (job.cand, job.head) = (None, Head::None);
                if usize::from(job.seen) >= MAX_BOOKS {
                    return true;
                }
            }
        }
        true
    }

    /// One read of a candidate's head (an EPUB: one step of its package
    /// reader); at the end its record is written. In place (the reader,
    /// the EPUB job and the record stay in the job: not in the step's
    /// future); `io`: the desk's buffer.
    async fn meta_step<D: BlockDevice>(
        job: &mut ScanJob,
        vol: &mut Volume<'_, D>,
        lib: &mut Library,
        io: &mut [u8; IO],
        path: &mut PathBuf,
        scratch: Option<&mut [u8]>,
    ) -> bool {
        let (Some(f), head, rec) = (job.cand.as_mut(), &mut job.head, &mut job.rec) else { return false };
        let (title, author) = match head {
            // That was done, but the card did not give what follows.
            Head::None => (rec.title, rec.author),
            Head::Plain(reader) => {
                let buf = &mut io[..512];
                f.set_position(reader.fed.into());
                let n = vol.read(f, buf).await;
                if again(&n, &mut job.fails) {
                    return true;
                }
                let n = n.unwrap_or(0);
                if reader.fed == 0 {
                    new_reader(reader, rec.format, &buf[..n], n < 512);
                }
                reader.feed(&buf[..n]);
                if n == 512 && reader.wants_more() {
                    return true;
                }
                finish_reader(reader, rec.format)
            }
            Head::Epub(e) => {
                if is_far(vol, f, e.next_read()).await {
                    return true;
                }
                let mut st =
                    VolStore { vol: &mut *vol, src: f, tables: None, toc: None, failed: false, refused: false };
                match e.step(&mut st, scratch, &mut Discard).await {
                    Step::Busy => return true,
                    Step::Done => (e.metadata().title, e.metadata().author),
                    // Refused, or no scratch now: the file name.
                    _ => (MetaText::default(), MetaText::default()),
                }
            }
        };
        if !title.is_empty() {
            rec.title = title;
        }
        rec.author = author;
        job.head = Head::None;
        // Read before the card was searched again.
        let state = &mut io[..STATE_BYTES];
        let r = head_of(vol, path.file(BOOKS_DIR, files::book_id(rec.path()), "pos"), state).await;
        if again(&r, &mut job.fails) {
            return true;
        }
        let known = r.map_or(0, |r| r.0);
        let turn = reading_of(&state[..known], &mut rec.progress);
        io[..LIB_RECORD].copy_from_slice(&rec.encode());
        let key = rec.sort_key();
        job.cand = None;
        if let Some(lf) = job.lib.as_mut() {
            lf.set_position(files::lib_record_at(job.count));
            let written = vol.write(lf, &io[..LIB_RECORD]).await.is_ok();
            job.bad |= !written;
            if written {
                job.keys[usize::from(job.count)] = key;
                job.turns[usize::from(job.count)] = turn;
                job.count += 1;
                lib.found = job.count;
            }
        }
        true
    }

    async fn finish_scan<D: BlockDevice>(
        job: &mut ScanJob,
        vol: &mut Volume<'_, D>,
        lib: &mut Library,
        io: &mut [u8; IO],
        scope: Scope,
    ) {
        let n = usize::from(job.count);
        // Sorted by title key, ties in the order found; in the model's order
        // table (no rows are shown while searching).
        let order = &mut lib.order;
        *order = [0; MAX_BOOKS];
        for (i, o) in order.iter_mut().enumerate().take(n) {
            *o = i as u8;
        }
        sort(&mut order[..n], |a, b| job.keys[usize::from(a)] > job.keys[usize::from(b)]);
        let head = &mut io[..LIB_HEADER + LIB_ORDER];
        head.fill(0);
        let turn = job.turns[..n].iter().copied().max().unwrap_or(0);
        // With another sum the card is searched again after the next start.
        let sum = if job.bad { !job.sum } else { job.sum };
        let h = LibHeader { count: job.count, scope: scope as u8, complete: true, turn, sum };
        head[..LIB_HEADER].copy_from_slice(&h.encode());
        head[LIB_HEADER..LIB_HEADER + n].copy_from_slice(&order[..n]);
        // The last one read first, then those that nobody has read, by title.
        let recent = &mut head[LIB_HEADER + LIB_RECENT..][..n];
        recent.copy_from_slice(&order[..n]);
        sort(recent, |a, b| job.turns[usize::from(a)] < job.turns[usize::from(b)]);
        if lib.recent {
            order[..n].copy_from_slice(recent);
        }
        if let Some(mut f) = job.lib.take() {
            f.set_position(0);
            let _ = vol.write(&mut f, head).await;
            let _ = vol.flush_file(&mut f).await;
        }
        lib.count = job.count;
        lib.found = job.count;
        lib.phase = LibPhase::Ready;
        lib.reorder = false;
        lib.first = 0;
        lib.loaded = 0;
        lib.want = Some(0);
    }

    // ----- opening ------------------------------------------------------

    /// The first step of an open: the book's library record (path, title,
    /// format). The rest follows in steps of one file operation each
    /// ([`Desk::open_more`]).
    async fn open_book<D: BlockDevice>(&mut self, sh: &mut Shelf, vol: &mut Volume<'_, D>, row: u16) {
        if row == LOOSE {
            self.opening = Some(Opening::Find(0));
            return;
        }
        let b = &mut sh.book;
        let fail = |b: &mut Book| b.phase = Phase::Failed;
        let Some(rec_i) = sh.lib.record_of(row) else { return fail(b) };
        let rec = &mut self.io[..LIB_RECORD];
        let r = match vol.open(LIBRARY_PATH, OpenMode::Read).await {
            Ok(mut lf) => {
                lf.set_position(files::lib_record_at(rec_i));
                vol.read_exact_or_eof(&mut lf, rec).await
            }
            Err(e) => Err(e),
        };
        if again(&r, &mut self.fails) {
            sh.open = Some(row);
            return;
        }
        if !r.is_ok_and(|n| n == LIB_RECORD) {
            return fail(b);
        }
        // Decoded in a function of its own: the record is neither in the
        // step's future nor in its poll frame.
        take_record(b, rec, rec_i);
        self.opening = Some(Opening::Stat);
    }

    /// One more step of an open: five path walks in one step would take
    /// 50 to 250 ms on a real card.
    async fn open_more<D: BlockDevice>(&mut self, sh: &mut Shelf, vol: &mut Volume<'_, D>, at: Opening) {
        let b = &mut sh.book;
        self.opening = None;
        match at {
            Opening::Find(from) => {
                let r = self.find_record(b, vol, from).await;
                if again(&r, &mut self.fails) {
                    self.opening = Some(at);
                    return;
                }
                self.opening = Some(match r {
                    Ok(None) | Err(_) => Opening::Stat,
                    Ok(Some(LOOSE)) => Opening::Find(from + FIND_AT_ONCE),
                    Ok(Some(rec)) => {
                        b.rec = rec;
                        let n = usize::from(sh.lib.count).min(MAX_BOOKS);
                        let row = sh.lib.order[..n].iter().position(|r| u16::from(*r) == rec);
                        b.row = row.map_or(LOOSE, |r| r as u16);
                        Opening::Stat
                    }
                });
            }
            // The book as it is now.
            Opening::Stat => {
                let r = vol.stat(b.src.as_str(), &mut self.entry).await;
                if again(&r, &mut self.fails) {
                    self.opening = Some(at);
                    return;
                }
                if r.is_err() {
                    b.phase = Phase::Failed;
                    return;
                }
                b.src_size = u32::try_from(self.entry.size()).unwrap_or(u32::MAX);
                b.src_stamp = files::stamp(self.entry.modified());
                self.opening = Some(Opening::State);
            }
            // Position and bookmarks.
            Opening::State => {
                let st = &mut self.io[..STATE_BYTES];
                let r = head_of(vol, self.path.file(BOOKS_DIR, b.id, "pos"), st).await;
                if again(&r, &mut self.fails) {
                    self.opening = Some(at);
                    return;
                }
                // That is not a book which nobody has read: its place would be
                // written over with the start.
                if matches!(r, Err(Error::Io(_))) {
                    b.phase = Phase::Failed;
                    return;
                }
                take_state(b, &st[..r.map_or(0, |r| r.0)]);
                self.opening = Some(Opening::Cache);
            }
            // The cache, if it is of this book as it is.
            Opening::Cache => {
                let mut h = [0u8; NORM_HEADER];
                let r = head_of(vol, self.path.file(CACHE_DIR, b.id, "txt"), &mut h).await;
                if again(&r, &mut self.fails) {
                    self.opening = Some(at);
                    return;
                }
                let f = r.ok().filter(|r| r.0 == NORM_HEADER).and_then(|r| r.1);
                // The places are in this text, whatever becomes of it. It is
                // written down before a new one is made.
                if let Some(h) = NormHeader::decode_any(&h)
                    && f.is_some()
                    && h.complete
                    && b.state.text_len == 0
                    && b.state.has_places()
                    && b.phase != Phase::Closed
                {
                    (b.state.text_len, b.state.src_size) = (h.text_len, h.src_size);
                    sh.save = Some(SaveRec { text_len: h.text_len, ..SaveRec::of(b) });
                }
                let cached = NormHeader::decode(&h)
                    .filter(|h| h.src_size == b.src_size && h.src_stamp == b.src_stamp)
                    .and_then(|h| Some((h, f?)))
                    .filter(|(h, f)| !h.complete || f.size() >= NORM_HEADER as u64 + u64::from(h.text_len));
                self.found = None;
                match cached {
                    // The rest of it was made while nobody read.
                    Some((h, _)) if h.complete && b.phase == Phase::Closed => {}
                    Some((h, f)) if h.complete => {
                        b.lang = h.lang;
                        b.text_len = h.text_len;
                        b.toc_count = h.toc_count;
                        self.norm = Some(f);
                        self.opening = Some(Opening::Toc);
                    }
                    part => {
                        self.found = part.map(|p| p.0);
                        self.opening = Some(Opening::Source);
                    }
                }
            }
            Opening::Toc => {
                let r = vol.open(self.path.file(CACHE_DIR, b.id, "toc"), OpenMode::Read).await;
                if again(&r, &mut self.fails) {
                    self.opening = Some(at);
                    return;
                }
                self.tocf = r.ok();
                b.settle(b.text_len);
                Self::ready(b, b.text_len, b.toc_count);
            }
            // Not cached: converted.
            Opening::Source => {
                let src = vol.open(b.src.as_str(), OpenMode::Read).await;
                if again(&src, &mut self.fails) {
                    self.opening = Some(at);
                    return;
                }
                let Ok(src) = src else {
                    failed(b);
                    return;
                };
                if b.phase != Phase::Closed {
                    b.phase = Phase::Converting;
                }
                b.permille = 0;
                // The list is looked at later.
                sh.lib.unsure |= matches!(self.work, Work::Scan(_));
                begin_convert(&mut self.work, src, self.found.take());
            }
        }
    }

    /// The library record from `from` on that has the book's path: `None` if
    /// none has, [`LOOSE`] if there are more to look at.
    async fn find_record<D: BlockDevice>(
        &mut self,
        b: &Book,
        vol: &mut Volume<'_, D>,
        from: u16,
    ) -> Result<Option<u16>, Error<D::Error>> {
        let mut f = vol.open(LIBRARY_PATH, OpenMode::Read).await?;
        if from == 0 {
            let head = &mut self.io[..LIB_HEADER];
            let whole = vol.read_exact_or_eof(&mut f, head).await? == LIB_HEADER;
            if !LibHeader::decode(head).is_some_and(|h| whole && h.complete) {
                return Ok(None);
            }
        }
        let path = b.src.as_str().as_bytes();
        // The length and the path are the first of a record.
        let rec = &mut self.io[..=files::PATH_MAX];
        for i in from..from + FIND_AT_ONCE {
            f.set_position(files::lib_record_at(i));
            let n = vol.read_exact_or_eof(&mut f, rec).await?;
            if n < rec.len() || usize::from(i) >= MAX_BOOKS {
                return Ok(None);
            }
            if usize::from(rec[0]) == path.len() && rec[1..=path.len()].eq_ignore_ascii_case(path) {
                return Ok(Some(i));
            }
        }
        Ok(Some(LOOSE))
    }

    /// The text is there: the view at the saved position, unless somebody
    /// reads already.
    fn ready(b: &mut Book, text_len: u32, toc_count: u32) {
        if b.phase == Phase::Closed {
            return;
        }
        b.toc_count = toc_count;
        if b.phase == Phase::Ready {
            b.text_len = text_len;
            b.whole = None;
            if b.top.offset >= text_len {
                b.view(Mark::START, Skip::None);
            }
            // The end can be shown now.
            b.win_ok &= b.window_covers();
            return;
        }
        b.phase = Phase::Ready;
        b.text_len = text_len;
        let pos = if b.state.pos.offset < text_len { b.state.pos } else { Mark::START };
        b.view(pos, Skip::None);
        b.win_ok = false;
        b.complete = false;
        b.pages = 0;
        b.laid = 0;
    }

    /// Writes the text that the conversion has made, up to a whole sector or,
    /// at its `end`, all of it. From then on it can be read, and the book opens
    /// as soon as there is enough for the page where the owner was.
    async fn write_text<D: BlockDevice>(
        job: &mut ConvJob,
        b: &mut Book,
        norm: &mut Option<File>,
        vol: &mut Volume<'_, D>,
        end: bool,
    ) -> Result<(), Error<D::Error>> {
        let Some(f) = job.norm.as_mut() else { return Err(Error::NotFound) };
        let at = NORM_HEADER + job.written as usize;
        let n = if end { job.out.n } else { (at + job.out.n) / 512 * 512 - at };
        f.set_position(at as u64);
        if job.written + n as u32 > job.have {
            vol.write(f, &job.out.b[..n]).await?;
        }
        job.out.b.copy_within(n..job.out.n, 0);
        job.out.n -= n;
        job.written += n as u32;
        if end {
            return Ok(());
        }
        if b.phase != Phase::Closed {
            *norm = Some(f.clone());
        }
        // About as much more will come of the rest.
        let (part, all) = match &job.c {
            Parse::Epub(e) => (u64::from(e.permille()), 1000),
            _ => (u64::from(job.read - (job.in_n - job.in_at) as u32), u64::from(b.src_size)),
        };
        let whole = u64::from(job.written) * all.max(part) / part.max(1);
        Self::grown(b, job.written.max(job.have), u32::try_from(whole).unwrap_or(u32::MAX));
        // Where the work could go on later.
        let since = job.written.saturating_sub(job.kept.map_or(0, |k| k.text_len));
        if let Parse::Plain(c) = &job.c
            && job.keep.is_none()
            && since >= KEEP_EVERY + KEEP_WITHIN
        {
            // From the start, but without writing what is there.
            job.keep = Some(part_header(b, c.encoding() as u8, job.written, 0));
        }
        Ok(())
    }

    /// So much of the text can be read now, of about so much as a whole.
    fn grown(b: &mut Book, text_len: u32, whole: u32) {
        match b.phase {
            Phase::Ready => b.text_len = text_len,
            Phase::Converting if !b.is_other() && b.state.pos.offset.saturating_add(PAGE_NEEDS) <= text_len => {
                Self::ready(b, text_len, 0);
            }
            _ => return,
        }
        b.whole = Some(whole.max(text_len));
    }

    /// Writes down how far the conversion has got: first the text's size, and
    /// when all of that is on the card, the header. True if it did something.
    async fn keep<D: BlockDevice>(job: &mut ConvJob, vol: &mut Volume<'_, D>) -> bool {
        let Some(h) = job.keep.filter(|h| h.text_len <= job.written) else { return false };
        let (Some(f), Some(toc)) = (job.norm.as_mut(), job.toc.as_mut()) else { return false };
        let r = if job.safe {
            f.set_position(0);
            vol.write(f, &h.encode()).await.map(|_| ())
        } else {
            match vol.write_entry(f).await {
                Ok(()) => vol.write_entry(toc).await,
                e => e,
            }
        };
        if r.is_err() {
            // Not this time. The next place to go on from is soon.
            (job.keep, job.safe) = (None, false);
        } else if core::mem::replace(&mut job.safe, true) {
            (job.kept, job.keep, job.safe) = (job.keep, None, false);
        }
        true
    }

    /// The conversion's text file, and what was there before the work was
    /// interrupted.
    async fn open_text<D: BlockDevice>(
        &mut self,
        b: &mut Book,
        vol: &mut Volume<'_, D>,
    ) -> Result<(), Error<D::Error>> {
        let Work::Convert(job) = &mut self.work else { return Ok(()) };
        (job.out.n, job.toc_n, job.written, job.have) = (0, 0, 0, 0);
        (job.keep, job.safe) = (None, false);
        if let Some(h) = job.kept {
            let toc = vol.open(self.path.file(CACHE_DIR, b.id, "toc"), OpenMode::ReadWrite).await;
            let txt = vol.open(self.path.file(CACHE_DIR, b.id, "txt"), OpenMode::ReadWrite).await;
            let (toc, txt) = match (toc, txt) {
                (Err(e @ Error::Io(_)), _) | (_, Err(e @ Error::Io(_))) => return Err(e),
                both => both,
            };
            let there = |f: &File, n: u64| f.size() >= n;
            if let (Ok(toc), Ok(txt)) = (toc, txt)
                && there(&toc, u64::from(h.toc_count) * TOC_ENTRY as u64)
                && there(&txt, NORM_HEADER as u64 + u64::from(h.text_len))
            {
                let (from, all) = (h.go_on(), u64::from(b.src_size));
                let mut whole = b.src_size;
                match &mut job.c {
                    Parse::Epub(e) => {
                        let (item, target) = (from & 0xffff, from >> 16);
                        e.go_on(Rest { item, target, offset: h.text_len, toc_n: h.toc_count });
                        job.written = h.text_len;
                    }
                    Parse::Plain(c) if from > 0 => {
                        c.go_on(h.text_len);
                        job.src.set_position(from.into());
                        (job.read, job.in_n, job.in_at, job.eof) = (from, 0, 0, false);
                        (job.written, job.toc_n) = (h.text_len, h.toc_count);
                        whole = (u64::from(h.text_len) * all / u64::from(from)) as u32;
                    }
                    _ => job.have = h.text_len,
                }
                if b.phase != Phase::Closed {
                    self.norm = Some(txt.clone());
                }
                (job.norm, job.toc) = (Some(txt), Some(toc));
                Self::grown(b, h.text_len, whole);
                return Ok(());
            }
            job.kept = None;
        }
        let mut norm = vol.open(self.path.file(CACHE_DIR, b.id, "txt"), OpenMode::Truncate).await?;
        // No header yet: zeros.
        vol.write(&mut norm, &[0u8; NORM_HEADER]).await?;
        job.norm = Some(norm);
        Ok(())
    }

    /// The conversion cannot go on: the card is full, or it has gone.
    fn give_up(&mut self, b: &mut Book) {
        self.drop_layout();
        failed(b);
        drop_work(&mut self.work, &mut self.orphans);
    }

    /// A piece of what is only in memory written. What the card does not take
    /// stays there, and is tried again in later steps.
    async fn write_back<D: BlockDevice>(&mut self, vol: &mut Volume<'_, D>) {
        let r = vol.flush_step().await;
        self.flush = again(&r, &mut self.flush_fails) || matches!(r, Ok(false));
    }

    /// The conversion begins anew, or where it was written down last.
    fn rewind(&mut self, b: &mut Book) {
        let Work::Convert(job) = &mut self.work else { return };
        for f in [job.norm.take(), job.toc.take()].into_iter().chain(job.tables.iter_mut().map(Option::take)) {
            orphan(&mut self.orphans, f);
        }
        job.c = Parse::None;
        if b.phase != Phase::Closed {
            b.phase = Phase::Converting;
        }
        b.whole = None;
        self.drop_layout();
    }

    /// The card did not take a part of the text. If it may the next time, the
    /// conversion does that again, but not without end.
    fn start_over(&mut self, b: &mut Book, once_more: bool) {
        match &mut self.work {
            Work::Convert(job) if once_more && job.restarts < AGAIN => {
                job.restarts += 1;
                self.rewind(b);
            }
            _ => self.give_up(b),
        }
    }

    /// The card does not give the rest of the book. What was made of it can be
    /// read, as far as it goes. No head says that this is all, so it goes on
    /// when the book is opened again.
    fn break_off(&mut self, b: &mut Book) {
        if b.phase == Phase::Ready {
            drop_work(&mut self.work, &mut self.orphans);
        } else {
            self.give_up(b);
        }
    }

    /// The card does not give what the reader wants to see.
    fn fail(&mut self, sh: &mut Shelf) {
        if sh.book.dirty && sh.book.phase == Phase::Ready {
            sh.save = Some(SaveRec::of(&sh.book));
            sh.book.dirty = false;
        }
        self.give_up(&mut sh.book);
    }

    async fn convert_step<D: BlockDevice>(
        &mut self,
        sh: &mut Shelf,
        vol: &mut Volume<'_, D>,
        scratch: Option<&mut [u8]>,
    ) -> bool {
        let Work::Convert(job) = &mut self.work else { return false };
        let b = &mut sh.book;
        // The contents file in a step of its own, after the text's (both
        // in one step, with the head, were a 46-ms piece while music
        // played: an underrun).
        if !matches!(job.c, Parse::None) && job.norm.is_some() && job.toc.is_none() {
            let r = vol.open(self.path.file(CACHE_DIR, b.id, "toc"), OpenMode::Truncate).await;
            if again(&r, &mut job.fails) {
                return true;
            }
            job.toc = r.ok();
            if job.toc.is_none() {
                failed(b);
                drop_work(&mut self.work, &mut self.orphans);
            }
            return true;
        }
        if Self::keep(job, vol).await {
            self.flush = true;
            return true;
        }
        if matches!(job.c, Parse::Epub(_)) {
            return self.epub_step(sh, vol, scratch).await;
        }
        if matches!(job.c, Parse::None) {
            if b.format == Format::Epub {
                begin_epub(&mut job.c, b.src_size);
                job.tables = [None, None, None];
            } else {
                // The head: the encoding and (plain text) the line style.
                job.src.set_position(0);
                let n = vol.read(&mut job.src, &mut job.inbuf).await;
                if again(&n, &mut job.fails) {
                    return true;
                }
                let Ok(n) = n else {
                    self.break_off(b);
                    return true;
                };
                job.in_n = n;
                job.in_at = 0;
                job.read = n as u32;
                job.eof = n < job.inbuf.len();
                begin_plain(&mut job.c, b.format, &job.inbuf[..n], job.eof);
            }
            let r = self.open_text(b, vol).await;
            if again(&r, &mut self.fails) {
                if let Work::Convert(job) = &mut self.work {
                    job.c = Parse::None;
                }
            } else if r.is_err() {
                self.give_up(b);
            }
            return true;
        }
        let Parse::Plain(c) = &mut job.c else { return false };
        // Feed until the input piece is used or the output must be written.
        while job.in_at < job.in_n && job.out.n < CHUNK {
            // A place to go on from is due: byte by byte, not to miss it.
            let due = job.keep.is_none() && c.offset().saturating_sub(job.kept.map_or(0, |k| k.text_len)) >= KEEP_EVERY;
            let to = if due { job.in_at + 1 } else { job.in_n };
            let used = c.feed(&job.inbuf[job.in_at..to], &mut job.out);
            job.in_at += used;
            if let Some(e) = c.take_toc() {
                if let Err(e) = write_heading(vol, &mut job.toc, job.toc_n, &e).await {
                    self.start_over(b, matches!(e, Error::Io(_)));
                    return true;
                }
                job.toc_n += 1;
            } else if used == 0 {
                break;
            }
            if due && c.at_rest() {
                let (at, from) = (c.offset(), job.read - (job.in_n - job.in_at) as u32);
                job.keep = Some(NormHeader { toc_count: job.toc_n, ..part_header(b, c.encoding() as u8, at, from) });
                break;
            }
        }
        if job.out.n >= CHUNK {
            if let Err(e) = Self::write_text(job, b, &mut self.norm, vol, false).await {
                self.start_over(b, matches!(e, Error::Io(_)));
            }
            return true;
        }
        if job.in_at < job.in_n {
            return true;
        }
        if !job.eof {
            if is_far(vol, &mut job.src, Some(job.read)).await {
                return true;
            }
            job.src.set_position(job.read.into());
            let n = vol.read(&mut job.src, &mut job.inbuf).await;
            if again(&n, &mut job.fails) {
                return true;
            }
            let Ok(n) = n else {
                self.break_off(b);
                return true;
            };
            job.in_n = n;
            job.in_at = 0;
            job.read += n as u32;
            job.eof = n == 0;
            b.permille = permille(job.read, b.src_size.max(1)).min(999);
            return true;
        }
        // The end: the last text, the last heading, the header.
        c.finish(&mut job.out);
        if let Some(e) = c.take_toc() {
            if let Err(e) = write_heading(vol, &mut job.toc, job.toc_n, &e).await {
                self.start_over(b, matches!(e, Error::Io(_)));
                return true;
            }
            job.toc_n += 1;
        }
        let text_len = c.offset();
        let enc = c.encoding() as u8;
        if let Err(e) = Self::write_text(job, b, &mut self.norm, vol, true).await {
            self.start_over(b, matches!(e, Error::Io(_)));
            return true;
        }
        let (Some(mut nf), Some(mut tf)) = (job.norm.take(), job.toc.take()) else {
            self.give_up(b);
            return true;
        };
        let h = NormHeader {
            format: b.format as u8,
            encoding: enc,
            complete: true,
            src_size: b.src_size,
            src_stamp: b.src_stamp,
            text_len,
            toc_count: job.toc_n,
            lang: [0; 4],
        };
        if let Err(e) = write_ends(vol, &mut nf, &mut tf, &h).await {
            self.start_over(b, matches!(e, Error::Io(_)));
            return true;
        }
        self.flush = true;
        self.norm = Some(nf);
        self.tocf = Some(tf);
        let toc_n = job.toc_n;
        drop_work(&mut self.work, &mut self.orphans);
        b.settle(text_len);
        Self::ready(b, text_len, toc_n);
        true
    }

    /// One piece of an EPUB's conversion ([`crate::epub`]): its scratch
    /// tables made (one per step), the text written 512 bytes at a time,
    /// else one step of the job.
    async fn epub_step<D: BlockDevice>(
        &mut self,
        sh: &mut Shelf,
        vol: &mut Volume<'_, D>,
        scratch: Option<&mut [u8]>,
    ) -> bool {
        let Work::Convert(job) = &mut self.work else { return false };
        let b = &mut sh.book;
        let Parse::Epub(e) = &mut job.c else { return false };
        if let Some(k) = job.tables.iter().position(Option::is_none) {
            let r = vol.open(files::EPUB_TABLES[k], OpenMode::Truncate).await;
            if again(&r, &mut job.fails) {
                return true;
            }
            job.tables[k] = r.ok();
            if job.tables[k].is_none() {
                failed(b);
                drop_work(&mut self.work, &mut self.orphans);
            }
            return true;
        }
        if job.out.n >= CHUNK {
            if let Err(e) = Self::write_text(job, b, &mut self.norm, vol, false).await {
                self.start_over(b, matches!(e, Error::Io(_)));
            }
            return true;
        }
        if let Some(r) = e.rest()
            && job.keep.is_none()
            && r.offset.saturating_sub(job.kept.map_or(0, |k| k.text_len)) >= KEEP_EVERY
        {
            let from = r.item | r.target << 16;
            job.keep = Some(NormHeader { toc_count: r.toc_n, ..part_header(b, 0, r.offset, from) });
        }
        let Parse::Epub(e) = &mut job.c else { return false };
        let Some(toc) = job.toc.as_mut() else { return false };
        if is_far(vol, &mut job.src, e.next_read()).await {
            return true;
        }
        let mut st = VolStore {
            vol,
            src: &mut job.src,
            tables: Some(&mut job.tables),
            toc: Some(toc),
            failed: false,
            refused: false,
        };
        let r = e.step(&mut st, scratch, &mut job.out).await;
        // The job asks [`AGAIN`] times more. After that it would say that the
        // chapter is damaged, and that would be kept.
        job.fails = if st.failed { job.fails + 1 } else { 0 };
        job.refused |= st.refused;
        if job.fails > AGAIN {
            self.break_off(b);
            return true;
        }
        b.permille = e.permille();
        b.waiting = r == Step::NeedScratch;
        match r {
            Step::Busy => true,
            // Nothing to do until the scratch is lent.
            Step::NeedScratch => false,
            Step::Lost => {
                // Taken away in the middle of an entry.
                self.rewind(b);
                true
            }
            Step::Failed(Fail::Card) => {
                let once_more = core::mem::take(&mut job.refused);
                self.start_over(b, once_more);
                true
            }
            Step::Failed(_) => {
                self.give_up(b);
                true
            }
            Step::Done => {
                let (text_len, toc_n, meta) = (e.text_len(), e.toc_n, *e.metadata());
                if let Err(e) = Self::write_text(job, b, &mut self.norm, vol, true).await {
                    self.start_over(b, matches!(e, Error::Io(_)));
                    return true;
                }
                let (Some(mut nf), Some(mut tf)) = (job.norm.take(), job.toc.take()) else {
                    self.give_up(b);
                    return true;
                };
                let mut lang = [0u8; 4];
                let l = meta.language.as_str().as_bytes();
                lang[..l.len().min(4)].copy_from_slice(&l[..l.len().min(4)]);
                let h = NormHeader {
                    format: Format::Epub as u8,
                    encoding: 0,
                    complete: true,
                    src_size: b.src_size,
                    src_stamp: b.src_stamp,
                    text_len,
                    toc_count: toc_n,
                    lang,
                };
                if let Err(e) = write_ends(vol, &mut nf, &mut tf, &h).await {
                    self.start_over(b, matches!(e, Error::Io(_)));
                    return true;
                }
                // The package's title and author in the library (the
                // search may have had only the file name), next step.
                if !meta.title.is_empty() {
                    self.retitle = (b.rec != LOOSE).then_some((b.rec, meta.title, meta.author));
                    b.title = meta.title;
                    if let Some(row) = sh.lib.row_with(b.rec) {
                        row.title = meta.title;
                        row.author = meta.author;
                    }
                }
                b.lang = lang;
                self.flush = true;
                self.norm = Some(nf);
                self.tocf = Some(tf);
                drop_work(&mut self.work, &mut self.orphans);
                b.settle(text_len);
                Self::ready(b, text_len, toc_n);
                true
            }
        }
    }

    // ----- reading ------------------------------------------------------

    async fn load_window<D: BlockDevice>(&mut self, sh: &mut Shelf, vol: &mut Volume<'_, D>) {
        let b = &mut sh.book;
        let Some(f) = self.norm.as_mut() else {
            b.phase = Phase::Failed;
            return;
        };
        let at = b.top.offset.min(b.text_len).saturating_sub(BEHIND);
        let len = (b.text_len - at).min(WINDOW as u32) as usize;
        f.set_position(u64::from(at) + NORM_HEADER as u64);
        let r = vol.read_exact_or_eof(f, &mut b.win[..len]).await;
        // What was there is written over.
        b.win_len = 0;
        if again(&r, &mut self.fails) {
            return;
        }
        let Ok(n) = r else {
            self.fail(sh);
            return;
        };
        b.win_base = at;
        b.win_len = n as u16;
        b.win_ok = true;
        b.snap();
    }

    /// Some more of the text looked through for the words that are wanted.
    async fn find_step<D: BlockDevice>(&mut self, sh: &mut Shelf, vol: &mut Volume<'_, D>) {
        let (f, b) = (&mut sh.find, &mut sh.book);
        let Some(norm) = self.norm.as_mut() else {
            f.state = Found::Nowhere;
            return;
        };
        for _ in 0..FIND_READS {
            // Up to where it began, and a little further: a place across it.
            if f.at >= b.text_len || (f.wrapped && f.at > f.from) {
                if f.wrapped {
                    f.state = Found::Nowhere;
                    return;
                }
                (f.at, f.wrapped) = (0, true);
            }
            let len = (b.text_len - f.at).min(IO as u32) as usize;
            norm.set_position(u64::from(f.at) + NORM_HEADER as u64);
            let r = vol.read_exact_or_eof(norm, &mut self.io[..len]).await;
            if again(&r, &mut self.fails) {
                return;
            }
            let n = r.unwrap_or(0);
            if n == 0 {
                f.state = Found::Nowhere;
                return;
            }
            match look(&self.io[..n], f.words(), f.at + n as u32 >= b.text_len) {
                Piece::Hit(from, to) => {
                    let at = f.at + from as u32;
                    f.state = Found::At(at, f.at + to as u32);
                    b.pending = Some(Pending::At(at));
                    return;
                }
                Piece::Nothing(n) => f.at += n.max(1) as u32,
            }
        }
    }

    /// The reading state waiting in the model (`sh.save`) written: its
    /// bytes into the desk's buffer first (the 460-byte record is not kept
    /// in the step's future), the position file, the library's progress.
    async fn save_state<D: BlockDevice>(&mut self, sh: &mut Shelf, vol: &mut Volume<'_, D>) {
        // The library knows who was read last, whether it is loaded or not.
        let (state, head) = self.io.split_at_mut(STATE_BYTES);
        let head = &mut head[..LIB_HEADER + LIB_ORDER];
        let lib = match vol.open(LIBRARY_PATH, OpenMode::ReadWrite).await {
            Ok(mut f) => vol.read_exact_or_eof(&mut f, head).await.map(|n| (n == LIB_HEADER + LIB_ORDER).then_some(f)),
            Err(e) => Err(e),
        };
        // Like `again`, but both of this step's are counted as one.
        let last = self.fails >= AGAIN;
        if matches!(lib, Err(Error::Io(_))) && !last {
            self.fails += 1;
            return;
        }
        let lib = lib.unwrap_or(None);
        let known = lib.is_some();
        let Some((id, rec, progress, moved)) = stage_save(sh, state, head, known) else { return };
        let path = self.path.file(BOOKS_DIR, id, "pos");
        let r = write_state(vol, path, state).await;
        if matches!(r, Err(Error::Io(_))) && !last {
            self.fails += 1;
            return;
        }
        self.fails = 0;
        sh.save = None;
        // The next time, perhaps.
        sh.book.dirty |= r.is_err() && sh.book.id == id && sh.book.phase == Phase::Ready;
        // The library's progress for this book.
        if rec != LOOSE
            && let Some(mut lf) = lib
        {
            if moved {
                lf.set_position(0);
                let _ = vol.write(&mut lf, head).await;
            }
            lf.set_position(files::lib_record_at(rec) + LIB_PROGRESS_AT as u64);
            if vol.write(&mut lf, &progress.to_le_bytes()).await.is_ok() {
                let _ = vol.flush_file(&mut lf).await;
            }
        }
        self.flush = true;
        if let Some(row) = sh.lib.row_with(rec) {
            row.progress = progress;
        }
    }

    async fn load_toc<D: BlockDevice>(&mut self, sh: &mut Shelf, vol: &mut Volume<'_, D>, first: u32) {
        let b = &mut sh.book;
        b.toc_first = first;
        b.toc_n = 0;
        let Some(f) = self.tocf.as_mut() else { return };
        let mut e = [0u8; TOC_ENTRY];
        for i in first..(first + TOC_ROWS as u32).min(b.toc_count) {
            f.set_position(u64::from(i) * TOC_ENTRY as u64);
            if !vol.read_exact_or_eof(f, &mut e).await.is_ok_and(|n| n == TOC_ENTRY) {
                break;
            }
            if let Some(t) = files::decode_toc(&e) {
                b.toc[usize::from(b.toc_n)] = t;
                b.toc_n += 1;
            }
        }
    }

    /// One contents entry from the file.
    async fn toc_entry<D: BlockDevice>(&mut self, sh: &mut Shelf, vol: &mut Volume<'_, D>, i: u32) -> Option<TocEntry> {
        if let Some(e) = sh.book.toc_row(i) {
            return Some(*e);
        }
        let f = self.tocf.as_mut()?;
        let mut e = [0u8; TOC_ENTRY];
        f.set_position(u64::from(i) * TOC_ENTRY as u64);
        if !vol.read_exact_or_eof(f, &mut e).await.is_ok_and(|n| n == TOC_ENTRY) {
            return None;
        }
        files::decode_toc(&e)
    }

    /// The page holding `offset`: from the cache, the layout's held
    /// entries, or one step of a search of the index file (`None`: not
    /// known yet; call again).
    async fn page_of<D: BlockDevice>(
        &mut self,
        sh: &mut Shelf,
        vol: &mut Volume<'_, D>,
        offset: u32,
    ) -> Option<(u32, Mark)> {
        let b = &mut sh.book;
        if b.no_index {
            // A jump cannot be made, and the page is shown without its number.
            b.pending = None;
            return None;
        }
        if !b.known(offset) {
            return None;
        }
        if let Some(hit) = b.cached_page(offset) {
            b.search = None;
            return Some(hit);
        }
        if let Some(job) = &self.laying
            && job.tail_n > 0
            && job.tail[0].offset <= offset
        {
            let k = job.tail[..job.tail_n].iter().rposition(|m| m.offset <= offset)?;
            return Some((job.written + k as u32, job.tail[k]));
        }
        let written = match &self.laying {
            Some(j) => j.written,
            None => b.pages,
        };
        if written == 0 {
            return None;
        }
        // The last 64-entry chunk whose first page starts at or before
        // `offset` (chunk `lo` always does: page 0 starts at 0), one
        // chunk read per call.
        let chunks = written.div_ceil(IDX_CACHE as u32);
        let mut s = match b.search {
            Some(s) if s.target == offset => s,
            _ => Search { target: offset, lo: 0, hi: chunks },
        };
        let probe = if s.hi - s.lo > 1 { (s.lo + s.hi) / 2 } else { s.lo };
        let f = match &mut self.laying {
            Some(j) => &mut j.idx,
            None => self.idx.as_mut()?,
        };
        let first = probe * IDX_CACHE as u32;
        let n = (written - first).min(IDX_CACHE as u32) as usize;
        let raw = &mut self.io[..IDX_CACHE * INDEX_ENTRY];
        f.set_position(INDEX_HEADER as u64 + u64::from(first) * INDEX_ENTRY as u64);
        let r = vol.read_exact_or_eof(f, &mut raw[..n * INDEX_ENTRY]).await;
        if again(&r, &mut self.fails) {
            b.search = Some(s);
            return None;
        }
        b.no_index = r.is_err();
        let got = r.unwrap_or(0) / INDEX_ENTRY;
        for (k, c) in raw.as_chunks::<INDEX_ENTRY>().0.iter().take(got).enumerate() {
            b.idx_cache[k] = files::decode_mark(c);
        }
        b.idx_first = first;
        b.idx_n = got as u8;
        if got == 0 {
            b.search = None;
            return None;
        }
        if s.hi - s.lo > 1 {
            if b.idx_cache[0].offset <= offset {
                s.lo = probe;
            } else {
                s.hi = probe;
            }
            b.search = Some(s);
            return None;
        }
        b.search = None;
        let k = b.idx_cache[..got].iter().rposition(|m| m.offset <= offset)?;
        Some((first + k as u32, b.idx_cache[k]))
    }

    async fn find_page_no<D: BlockDevice>(&mut self, sh: &mut Shelf, vol: &mut Volume<'_, D>) -> bool {
        let top = sh.book.top.offset;
        if !sh.book.known(top) {
            return false;
        }
        let was = sh.book.search;
        match self.page_of(sh, vol, top).await {
            Some((k, _)) => {
                sh.book.page_no = Some(k);
                true
            }
            None => sh.book.search != was || sh.book.search.is_some(),
        }
    }

    /// Work on the pending jump. True if it did card work or finished.
    async fn resolve<D: BlockDevice>(&mut self, sh: &mut Shelf, vol: &mut Volume<'_, D>) -> bool {
        let Some(p) = sh.book.pending else { return false };
        let top = sh.book.top;
        match p {
            Pending::Prev | Pending::Up => {
                let was = sh.book.search;
                match self.page_of(sh, vol, top.offset.saturating_sub(1)).await {
                    Some((k, m)) => {
                        sh.book.pending = None;
                        let skip = if p == Pending::Up { Skip::Before(top.offset) } else { Skip::None };
                        sh.book.view(m, skip);
                        sh.book.page_no = Some(k);
                        true
                    }
                    None => sh.book.search != was || sh.book.search.is_some(),
                }
            }
            Pending::At(at) => {
                let was = sh.book.search;
                match self.page_of(sh, vol, at).await {
                    Some((k, m)) => {
                        sh.book.pending = None;
                        sh.book.view(m, Skip::None);
                        sh.book.page_no = Some(k);
                        true
                    }
                    None => sh.book.search != was || sh.book.search.is_some(),
                }
            }
            Pending::Toc(i) => {
                sh.book.pending = None;
                if let Some(e) = self.toc_entry(sh, vol, i).await {
                    sh.book.view(e.mark(), Skip::None);
                }
                true
            }
            Pending::Chapter(next) => {
                // Binary search of the contents by offset (each probe one
                // read; the contents are in reading order).
                let (mut lo, mut hi) = (0u32, sh.book.toc_count);
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    let Some(e) = self.toc_entry(sh, vol, mid).await else { break };
                    if e.offset <= top.offset {
                        lo = mid + 1;
                    } else {
                        hi = mid;
                    }
                }
                // `lo`: the first heading after the top.
                let target = if next {
                    lo
                } else {
                    // The heading of the part we are in, or the one
                    // before if we are at its start.
                    let mut k = lo.checked_sub(1);
                    if let Some(i) = k
                        && let Some(e) = self.toc_entry(sh, vol, i).await
                        && e.offset == top.offset
                    {
                        k = i.checked_sub(1);
                    }
                    k.unwrap_or(u32::MAX)
                };
                sh.book.pending = None;
                if let Some(e) = self.toc_entry(sh, vol, target).await {
                    sh.book.view(e.mark(), Skip::None);
                }
                true
            }
        }
    }

    // ----- layout -------------------------------------------------------

    async fn layout_step<D: BlockDevice>(
        &mut self,
        sh: &mut Shelf,
        vol: &mut Volume<'_, D>,
        p: Params,
        m: &dyn Metrics,
        scratch: Option<&mut [u8]>,
    ) -> bool {
        let b = &mut sh.book;
        let key = p.key();
        if self.laying.as_ref().is_some_and(|j| j.key != key) {
            self.drop_layout();
        }
        let Some(job) = &mut self.laying else {
            // An index made with these parameters?
            let path = self.path.file(CACHE_DIR, b.id, "idx");
            let mut h = [0u8; INDEX_HEADER];
            let there = if b.whole.is_none() { head_of(vol, path, &mut h).await } else { Ok((0, None)) };
            // Like `again`, but both of this step's are counted as one.
            let last = self.fails >= AGAIN;
            if matches!(there, Err(Error::Io(_))) && !last {
                self.fails += 1;
                return true;
            }
            if let Ok((INDEX_HEADER, Some(f))) = there
                && let Some(h) = IndexHeader::decode(&h)
                && h.complete
                && h.key == key
                && h.text_len == b.text_len
            {
                b.complete = true;
                b.pages = h.pages;
                b.laid = b.text_len;
                b.frontier = b.text_len;
                b.idx_n = 0;
                self.idx = Some(f);
                return true;
            }
            let idx = vol.open(path, OpenMode::Truncate).await;
            if matches!(idx, Err(Error::Io(_))) && !last {
                self.fails += 1;
                return true;
            }
            self.fails = 0;
            let Ok(idx) = idx else {
                b.complete = true;
                return true;
            };
            begin_layout(&mut self.laying, p, key, idx);
            b.pages = 1;
            b.laid = 0;
            b.frontier = 0;
            b.idx_n = 0;
            return true;
        };
        if !job.started {
            job.started = true;
            let h = IndexHeader { complete: false, key, ..IndexHeader::default() };
            job.bad |= vol.write(&mut job.idx, &h.encode()).await.is_err();
            return true;
        }
        // Held entries out first (64 at a time).
        if job.tail_n >= 64 {
            let raw = &mut self.io[..64 * INDEX_ENTRY];
            for (k, mk) in job.tail[..64].iter().enumerate() {
                raw[k * INDEX_ENTRY..(k + 1) * INDEX_ENTRY].copy_from_slice(&files::encode_mark(*mk));
            }
            job.idx.set_position(INDEX_HEADER as u64 + u64::from(job.written) * INDEX_ENTRY as u64);
            job.bad |= vol.write(&mut job.idx, raw).await.is_err();
            job.tail.copy_within(64..job.tail_n, 0);
            job.tail_n -= 64;
            job.written += 64;
            return true;
        }
        if job.ends {
            return false;
        }
        let at = job.pg.next_byte();
        if at < b.text_len {
            // What an EPUB is unpacked into has to stay as it is.
            let unpacks = matches!(&self.work, Work::Convert(j) if matches!(j.c, Parse::Epub(_)));
            let lent = scratch.filter(|_| !unpacks).and_then(|s| s.get_mut(..LAYOUT_READ));
            let buf = lent.unwrap_or(&mut self.io);
            let len = (b.text_len - at).min(buf.len() as u32) as usize;
            let Some(norm) = self.norm.as_mut() else { return false };
            norm.set_position(u64::from(at) + NORM_HEADER as u64);
            let r = vol.read_exact_or_eof(norm, &mut buf[..len]).await;
            if again(&r, &mut job.fails) {
                return true;
            }
            let n = r.unwrap_or(0);
            if n == 0 {
                // Not the end of the book. Its pages are known up to here.
                job.ends = true;
                return true;
            }
            // In pieces of 64 bytes: each adds at most 64 entries.
            let mut done = 0;
            while done < n {
                if job.tail_n >= 64 {
                    // Not all taken: the rest next time (pos tells).
                    break;
                }
                let end = (done + 64).min(n);
                let (tail, tail_n) = (&mut job.tail, &mut job.tail_n);
                job.pg.feed(&buf[done..end], m, &mut |mk| {
                    if let Some(s) = tail.get_mut(*tail_n) {
                        *s = mk;
                        *tail_n += 1;
                    }
                });
                done = end;
            }
            b.pages = job.pg.pages;
            b.laid = job.pg.pos();
            if job.tail_n > 0 {
                b.frontier = job.tail[job.tail_n - 1].offset;
            }
            return true;
        }
        if b.whole.is_some() {
            return false;
        }
        // The end: the last pages, all entries, the header.
        let (tail, tail_n) = (&mut job.tail, &mut job.tail_n);
        job.pg.finish(m, &mut |mk| {
            if let Some(s) = tail.get_mut(*tail_n) {
                *s = mk;
                *tail_n += 1;
            }
        });
        let raw = &mut self.io[..TAIL * INDEX_ENTRY];
        for (k, mk) in job.tail[..job.tail_n].iter().enumerate() {
            raw[k * INDEX_ENTRY..(k + 1) * INDEX_ENTRY].copy_from_slice(&files::encode_mark(*mk));
        }
        job.idx.set_position(INDEX_HEADER as u64 + u64::from(job.written) * INDEX_ENTRY as u64);
        job.bad |= vol.write(&mut job.idx, &raw[..job.tail_n * INDEX_ENTRY]).await.is_err();
        let pages = job.written + job.tail_n as u32;
        if !job.bad {
            job.idx.set_position(0);
            let h = IndexHeader { complete: true, key, text_len: b.text_len, pages };
            let _ = vol.write(&mut job.idx, &h.encode()).await;
        }
        let _ = vol.write_entry(&mut job.idx).await;
        self.flush = true;
        b.pages = pages;
        b.laid = b.text_len;
        b.complete = true;
        b.idx_n = 0;
        self.idx = self.laying.take().map(|j| j.idx);
        true
    }

    /// Whether there is work for the layout while the text is still being made.
    fn can_lay_out(&self, sh: &Shelf) -> bool {
        let more = |j: &LayoutJob| j.tail_n >= 64 || j.pg.next_byte() + CHUNK as u32 <= sh.book.text_len;
        sh.params.is_some() && self.laying.as_ref().is_none_or(more)
    }
}

// ----- building in place ------------------------------------------------
//
// Each job and parser is built in a function of its own (not inlined):
// built inside `Desk::step_with`, the values (the search 4 KB, the
// conversion 4.7 KB, the EPUB job 2.9 KB …) were all temporaries of its
// poll function's frame at once, 10 KB of stack. Here each is a leaf's frame
// for the moment it is built.

#[inline(never)]
fn begin_scan(w: &mut Work, check: bool) {
    // The literal here, not `ScanJob::new()`: written straight into `w`
    // (as `begin_convert`'s is); through the call it was built in a
    // 4,544 B temporary and copied (the card task's deepest path).
    *w = Work::Scan(ScanJob {
        check,
        seen: 0,
        sum: 0,
        stack: [None; SCAN_DEPTH],
        depth: 0,
        path: PathBuf::new(),
        lib: None,
        count: 0,
        keys: [0; MAX_BOOKS],
        turns: [0; MAX_BOOKS],
        head: Head::None,
        cand: None,
        rec: LibRecord::default(),
        started: false,
        entered: false,
        fails: 0,
        bad: false,
    });
}

#[inline(never)]
fn begin_convert(w: &mut Work, src: File, kept: Option<NormHeader>) {
    *w = Work::Convert(ConvJob {
        c: Parse::None,
        src,
        read: 0,
        written: 0,
        inbuf: [0; CHUNK],
        in_n: 0,
        in_at: 0,
        out: OutBuf { b: [0; OUT], n: 0 },
        norm: None,
        toc: None,
        tables: [None, None, None],
        toc_n: 0,
        eof: false,
        fails: 0,
        refused: false,
        restarts: 0,
        have: 0,
        kept,
        keep: None,
        safe: false,
    });
}

#[inline(never)]
fn begin_layout(w: &mut Option<LayoutJob>, p: Params, key: u32, idx: File) {
    *w = Some(LayoutJob {
        pg: Paginator::new(p),
        key,
        idx,
        written: 0,
        tail: [Mark::START; TAIL],
        tail_n: 1,
        started: false,
        fails: 0,
        ends: false,
        bad: false,
    });
}

#[inline(never)]
fn begin_epub(c: &mut Parse, size: u32) {
    *c = Parse::Epub(Epub::new(size));
}

#[inline(never)]
fn begin_plain(c: &mut Parse, format: Format, head: &[u8], eof: bool) {
    *c = Parse::Plain(Converter::new(format, head, eof));
}

/// A search candidate's record (path, format, size, time; the file name
/// as its title until the head names one) and its head's reader, in the
/// job. False if its path does not fit a record.
#[inline(never)]
fn begin_meta(job: &mut ScanJob, entry: &DirEntry, format: Format, f: File) -> bool {
    let name = entry.name();
    let rec = &mut job.rec;
    rec.clear();
    let here = job.path.len();
    let fits = job.path.push("/") && job.path.push(name) && rec.set_path(job.path.as_str());
    job.path.truncate(here);
    if !fits {
        return false;
    }
    rec.format = format;
    rec.size = u32::try_from(entry.size()).unwrap_or(u32::MAX);
    rec.stamp = files::stamp(entry.modified());
    // The title if the head does not give one: the name.
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    rec.title.push_str(stem);
    let size = rec.size;
    if format == Format::Epub {
        epub_head(&mut job.head, size);
    } else {
        plain_head(&mut job.head, format);
    }
    job.cand = Some(f);
    true
}

#[inline(never)]
fn epub_head(h: &mut Head, size: u32) {
    *h = Head::Epub(Epub::library(size));
}

#[inline(never)]
fn plain_head(h: &mut Head, format: Format) {
    *h = Head::Plain(MetaReader::new(format, &[], false));
}

#[inline(never)]
fn new_reader(reader: &mut MetaReader, format: Format, head: &[u8], eof: bool) {
    *reader = MetaReader::new(format, head, eof);
}

/// The title and author the head reader found (the reader is spent).
#[inline(never)]
fn finish_reader(reader: &mut MetaReader, format: Format) -> (MetaText<64>, MetaText<48>) {
    let done = core::mem::replace(reader, MetaReader::new(format, &[], false));
    let meta = done.finish();
    (meta.title, meta.author)
}

/// The book's library record `raw` (number `rec_i`) into the open book.
#[inline(never)]
fn take_record(b: &mut Book, raw: &[u8], rec_i: u16) {
    let r = LibRecord::decode(raw);
    b.rec = rec_i;
    b.src.clear();
    b.src.push(r.path());
    b.id = files::book_id(r.path());
    b.title = r.title;
    b.format = r.format;
}

/// The position and bookmarks from their file's bytes, if they decode.
#[inline(never)]
fn take_state(b: &mut Book, raw: &[u8]) {
    if let Some(s) = BookState::decode(raw) {
        b.state = s;
    }
}

/// The reading state waiting in the model, its bytes in `out`: the book's
/// id, record and progress. `head` is the beginning of the library's file if
/// that is `known`; true if the book has moved to its front there.
#[inline(never)]
fn stage_save(sh: &mut Shelf, out: &mut [u8], head: &mut [u8], known: bool) -> Option<(u32, u16, u16, bool)> {
    let r = sh.save.as_mut()?;
    let progress = permille(r.state.pos.offset, r.text_len);
    r.state.percent = (progress / 10) as u8;
    let mut moved = false;
    if let Some(mut h) = LibHeader::decode(head).filter(|h| known && h.complete)
        && let Some(recent) = head.get_mut(LIB_HEADER + LIB_RECENT..)
        && let Some(at) = recent.iter().take(h.count.into()).position(|x| u16::from(*x) == r.rec)
    {
        moved = at > 0 || h.turn == 0;
        if moved {
            recent[..=at].rotate_right(1);
            h.turn = h.turn.saturating_add(1);
            head[..LIB_HEADER].copy_from_slice(&h.encode());
        }
        r.state.turn = h.turn;
    }
    out.copy_from_slice(&r.state.encode());
    Some((r.id, r.rec, progress, moved))
}

/// From a state file: the progress, and when the book was read.
#[inline(never)]
fn reading_of(raw: &[u8], progress: &mut u16) -> u16 {
    let Some(s) = BookState::decode(raw) else { return 0 };
    // One of an earlier version does not know.
    if s.turn > 0 {
        *progress = u16::from(s.percent) * 10;
    }
    s.turn
}

/// Sorts at most [`MAX_BOOKS`] records, and leaves equal ones as they are.
fn sort(order: &mut [u8], after: impl Fn(u8, u8) -> bool) {
    for i in 1..order.len() {
        let mut j = i;
        while j > 0 && after(order[j - 1], order[j]) {
            order.swap(j - 1, j);
            j -= 1;
        }
    }
}

/// A library title to rewrite: its bytes in `io`, the record.
#[inline(never)]
fn stage_names(retitle: &mut Option<(u16, MetaText<64>, MetaText<48>)>, io: &mut [u8; IO]) -> Option<u16> {
    let (rec, title, author) = retitle.take()?;
    io[..files::LIB_NAMES].copy_from_slice(&files::encode_names(&title, &author));
    Some(rec)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use std::format;

    use super::*;

    /// Regression: leaving the reader (Close) and
    /// opening another book before the card task's next step left the
    /// close pending: its step marked the book being opened Closed, which
    /// the reader shows as "The book could not be read." (`books status`
    /// `book=closed` on the device). The open makes the close moot.
    #[test]
    fn regress_close_then_open_marked_the_book_closed() {
        let mut sh = Shelf::new();
        sh.book.phase = Phase::Ready;
        sh.request(Req::Close);
        assert!(sh.close);
        sh.request(Req::Open(1));
        assert!(!sh.close, "the open's own drop of the files does the close");
        assert!(sh.drop_book && sh.open == Some(1));
        assert_eq!(sh.book.phase, Phase::Opening);
    }

    /// `Book::reset` (in place, for the device's stack) leaves
    /// the book as `Book { phase, row, ..Book::default() }` did, but for
    /// the windows' bytes, which their lengths say are not held.
    #[test]
    fn book_reset_is_a_fresh_book() {
        let mut b = Book { phase: Phase::Ready, text_len: 9000, ..Book::default() };
        b.title.push_str("Old");
        b.src.push("/Books/old.txt");
        b.top = Mark { offset: 77, ..Mark::START };
        b.win[0] = 1;
        b.win_len = 1;
        b.win_ok = true;
        b.toc_n = 2;
        b.idx_n = 3;
        b.pending = Some(Pending::Prev);
        b.state.add(Bookmark::default());
        b.dirty = true;
        b.reset(Phase::Opening, 5);
        let fresh = Book { phase: Phase::Opening, row: 5, ..Book::default() };
        // The windows' and the path's bytes past their lengths are not
        // part of the comparison.
        assert_eq!(b.src.as_str(), "");
        b.src = fresh.src;
        b.win = fresh.win;
        b.toc = fresh.toc;
        b.idx_cache = fresh.idx_cache;
        assert_eq!(format!("{b:?}"), format!("{fresh:?}"));
        assert!(b.window().is_none() && b.toc_row(0).is_none());
    }
}

//! Books on the card, read with `hand-books`.
//!
//! The model and its card work are that crate's. This lays out the page that
//! is shown, in the fonts of `hand-ui`, and says it in the screens' words.
//! [`Reader::step`] does the card work, a short piece at a time.

use crate::Work;
use crate::folder::{Path, below, find};
use crate::pieces::Pieces;
use core::cell::Cell;
use hand_about::Room;
use hand_apps::services::{Book, BookLine, BookPlace, BookState, Books, Hunt, Listing};
use hand_books::files::{Bookmark, PROGRESS_NEW};
use hand_books::layout::{Align, Line, Mark, Metrics, PageInfo, Params, Skip, draw_style, page};
use hand_books::norm::{BOLD, Item, Kind, item_at};
use hand_books::shelf::{Books as Shelf, Found, LibPhase, Phase, Req, Scope};
use hand_fs::{BlockDevice, DirEntry, Volume};
use hand_ui::Str;
use hand_ui::font::{Faces, Font, PLAIN};

/// Pieces of lines that a page has room for.
const PIECES: usize = 48;
/// Left of the text, and above it.
const LEFT: i16 = 12;
const TOP: i16 = 9;

/// The page of the screens; `font` is that of the [`Faces`].
const PAGE: Params =
    Params { width: 216, height: 252, line: 19, gap: 6, indent: 14, inset: 14, justify: false, font: 0 };

/// The same with large text.
const LARGE_PAGE: Params = Params { line: 24, gap: 7, ..PAGE };

/// The faces of a page, large or not.
struct Fonts {
    faces: Faces,
    large: bool,
}

impl Fonts {
    fn of(&self, style: u8) -> &Font {
        self.faces.of(style & BOLD != 0, self.large)
    }

    fn page(&self) -> Params {
        let [normal, large] = self.faces.numbers;
        if self.large { Params { font: large, ..LARGE_PAGE } } else { Params { font: normal, ..PAGE } }
    }
}

impl Metrics for Fonts {
    fn advance(&self, c: char, style: u8) -> u16 {
        u16::try_from(self.of(style).advance(c)).unwrap_or(0)
    }
}

/// The large part, for PSRAM: 61 KB.
pub struct Desk {
    shelf: Shelf,
    /// For unpacking EPUB, and licence texts while nobody does that.
    room: Room,
    pieces: [BookLine; PIECES],
    /// The one that was opened as a file last.
    file: Option<BookFile>,
    entry: DirEntry,
}

/// Its folder, its place there and the beginning of its name.
struct BookFile {
    folder: Path,
    index: u32,
    name: Str<64>,
    /// Whatever its name says.
    as_text: bool,
}

/// What the pieces are of: a book, a place in it, and what was found there.
type Shown = (u32, Mark, Skip, Option<(u32, u32)>);

/// In [`Reader::open`] for that one, which has no row.
const AS_FILE: u32 = u32::MAX;

impl Desk {
    #[must_use]
    pub fn new() -> Self {
        Self {
            shelf: Shelf::new(),
            room: Room::new(),
            pieces: [BookLine::default(); PIECES],
            file: None,
            entry: DirEntry::new(),
        }
    }
}

impl Default for Desk {
    fn default() -> Self {
        Self::new()
    }
}

/// See the [module's](self) description.
pub struct Reader<'m> {
    desk: &'m mut Desk,
    len: usize,
    shown: Option<Shown>,
    page: PageInfo,
    /// The number of the open book.
    open: Option<u32>,
    /// The bookmark that was deleted last, and its book.
    dropped: Option<(u32, Bookmark)>,
    /// Nobody looks at it any more.
    leaving: bool,
    /// The file has still to be opened.
    due: bool,
    /// It is not there any more.
    lost: bool,
    fonts: Fonts,
    has_card: bool,
    scope: Scope,
    /// Rows of the lists that somebody asked for in vain.
    want: Cell<Option<u16>>,
    want_chapter: Cell<Option<u32>>,
}

impl<'m> Reader<'m> {
    pub fn new(desk: &'m mut Desk) -> Self {
        let fonts = Fonts { faces: PLAIN, large: false };
        desk.shelf.request(Req::Params(fonts.page()));
        Self {
            desk,
            len: 0,
            shown: None,
            page: PageInfo::default(),
            open: None,
            dropped: None,
            leaving: false,
            due: false,
            lost: false,
            fonts,
            has_card: false,
            scope: Scope::BooksFolder,
            want: Cell::new(None),
            want_chapter: Cell::new(None),
        }
    }

    /// There is a card now, perhaps another one; or there is none.
    pub fn set_card(&mut self, there: bool) {
        renew_shelf(&mut self.desk.shelf);
        self.desk.shelf.desk.renew();
        self.desk.shelf.request(Req::Params(self.fonts.page()));
        (self.has_card, self.open, self.shown, self.len) = (there, None, None, 0);
        (self.desk.file, self.due) = (None, false);
    }

    /// A book is open, or is being opened.
    pub(crate) fn is_reading(&self) -> bool {
        self.due || !matches!(self.desk.shelf.shelf.book.phase, Phase::Closed | Phase::Failed)
    }

    /// The card is about to go: the next steps write down where the owner reads, and end all that is being made. Then
    /// nothing is done until [`Reader::set_card`].
    pub(crate) fn leave(&mut self) {
        let Shelf { shelf, desk } = &mut self.desk.shelf;
        desk.leave(shelf);
        (self.open, self.shown, self.len, self.due) = (None, None, 0, false);
    }

    /// Large text or not. An open book stays at its place.
    pub fn set_large(&mut self, large: bool) {
        if self.fonts.large != large {
            self.fonts.large = large;
            self.set_again();
        }
    }

    /// What lies in flash beside Rune, or [`Pieces::NONE`]: from then on
    /// nothing here reads there. An open book stays at its place.
    pub fn set_pieces(&mut self, p: &Pieces) {
        let before = self.fonts.faces.numbers;
        self.fonts.faces = p.faces.unwrap_or(PLAIN);
        if self.fonts.faces.numbers != before {
            self.set_again();
        }
    }

    /// The open page in other letters.
    fn set_again(&mut self) {
        self.shown = None;
        self.ask(Req::Params(self.fonts.page()));
    }

    /// Whether books are looked for on the whole card from now on, or only in
    /// its folder for books.
    pub fn set_whole_card(&mut self, whole: bool) {
        self.scope = if whole { Scope::WholeCard } else { Scope::BooksFolder };
    }

    /// Whether the list goes by title, or the last one read comes first.
    pub fn set_by_title(&mut self, by_title: bool) {
        self.desk.shelf.request(Req::Recent(!by_title));
    }

    /// Opens a file as a book: its folder, its place there and the beginning of
    /// its name. Or as plain text, whatever it is called.
    pub fn open_file(&mut self, folder: &str, index: u32, name: &str, as_text: bool) {
        self.desk.file = Some(BookFile { folder: folder.into(), index, name: name.into(), as_text });
        self.open = None;
        self.reopen_book_file();
    }

    /// Files have changed. If there are other books now, they are looked for
    /// again when nobody reads.
    pub fn look_again(&mut self) {
        self.desk.shelf.request(Req::Check);
    }

    /// One short piece of card work: at most 16 sectors read or written,
    /// or one new folder.
    pub async fn step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> Work {
        if !self.has_card {
            return Work::Idle;
        }
        let Desk { shelf, room, file, entry, .. } = &mut *self.desk;
        if core::mem::take(&mut self.leaving) {
            shelf.request(Req::Close);
            (self.open, self.shown, self.len, self.due) = (None, None, 0, false);
        }
        if core::mem::take(&mut self.due)
            && let Some(f) = file
        {
            // Its whole name is on the card alone.
            let found = find(card, &f.folder, f.index, &f.name, entry).await;
            let path = found.map_err(|_| ()).and_then(|()| below(&f.folder, entry.name()).ok_or(()));
            self.lost = !path.is_ok_and(|p| if f.as_text { shelf.open_as_text(&p) } else { shelf.open_path(&p) });
            return Work::Changed;
        }
        if let Some(i) = self.want.take() {
            shelf.request(Req::Rows(i));
        }
        if let Some(i) = self.want_chapter.take() {
            shelf.request(Req::TocRows(i));
        }
        let before = look(shelf);
        // What it unpacks lies over a licence text.
        let lent = shelf.needs_scratch();
        let worked = shelf.step_with(card, &self.fonts, Some(room.bytes())).await;
        if lent || worked {
            room.forget();
        }
        if !worked {
            return Work::Idle;
        }
        let news = before != look(shelf);
        // Drawing only for what one can see.
        if self.lay_out() || news { Work::Changed } else { Work::More }
    }

    /// Breaks the page into lines if it is another one. True if it was.
    fn lay_out(&mut self) -> bool {
        let Desk { shelf, pieces, .. } = &mut *self.desk;
        let (b, fonts) = (&shelf.shelf.book, &self.fonts);
        let found = match shelf.shelf.find.state {
            Found::At(from, to) => Some((from, to)),
            _ => None,
        };
        let now = Some((b.id, b.top, b.skip, found));
        if b.phase != Phase::Ready || self.shown == now {
            return false;
        }
        let Some((base, text, at_end)) = b.window() else { return false };
        let mut len = 0;
        let info = page(text, base, at_end, b.top, b.skip, fonts.page(), fonts, &mut |l: &Line, y| {
            len += cut(fonts, l, (text, base), y, found, pieces.get_mut(len..).unwrap_or(&mut []));
        });
        (self.len, self.page, self.shown) = (len, info, now);
        if let Some(first) = info.first {
            shelf.request(Req::Seen(first));
        }
        true
    }

    fn ask(&mut self, r: Req) {
        self.desk.shelf.request(r);
        self.lay_out();
    }
}

/// What a screen shows of the model, to tell whether it has changed.
// Apart, as it is built on the stack: with what calls it, it took too much of
// the 36 KB that the interface has.
#[inline(never)]
fn renew_shelf(s: &mut Shelf) {
    // The owner's choice is not about this card.
    let recent = s.lib.recent;
    s.shelf = hand_books::shelf::Shelf::new();
    s.lib.recent = recent;
}

fn look(s: &Shelf) -> impl PartialEq + use<> {
    let (l, b) = (&s.lib, &s.book);
    let chapter = (0..b.toc_count.min(256)).find(|i| b.toc_row(*i).is_some());
    let row = (0..l.count).find(|i| l.row(*i).is_some());
    let rows = row.map_or(0, |r| (r..l.count).take_while(|i| l.row(*i).is_some()).count());
    // A number that counts up need not be shown at each step.
    let pages = match (b.complete, b.laid) {
        (true, _) => b.pages,
        (false, 0) => u32::MAX,
        (false, _) => b.pages / 50,
    };
    let found = s.shelf.find.state;
    // Of one that goes on being made ready behind other screens nothing is shown.
    let made = if b.phase == Phase::Closed { 0 } else { b.permille / 50 };
    ((l.phase, l.count, l.found, row, rows), found, (b.phase, made, b.toc_count, chapter), (b.page_no, pages))
}

/// Cuts a line where bold or the words that were `found` begin or end. The number of pieces.
fn cut(
    fonts: &Fonts,
    l: &Line,
    (text, base): (&[u8], u32),
    y: u16,
    found: Option<(u32, u32)>,
    out: &mut [BookLine],
) -> usize {
    let (kind, page) = (l.mark.kind, fonts.page());
    let left = page.left(kind, l.mark.first);
    let room = page.width.saturating_sub(l.width);
    let mut x = LEFT
        + match page.align(kind, l.last) {
            Align::Center => room / 2,
            Align::Right => room,
            _ => left,
        } as i16;
    let y = TOP + y as i16;
    if kind == Kind::Break {
        // Three stars stand for a pause in the story.
        if let Some(p) = out.first_mut() {
            *p = BookLine { x, y: y - 5, text: "* * *".into(), centred: true, ..BookLine::default() };
        }
        return 1;
    }
    let (mut n, mut style) = (0, l.mark.style);
    let mut piece: Option<BookLine> = None;
    let (mut i, end) = ((l.mark.offset - base) as usize, (l.end - base) as usize);
    while i < end {
        let Some((item, bytes)) = item_at(text, i) else { break };
        let hit = found.is_some_and(|(from, to)| (from..to).contains(&(base + i as u32)));
        i += bytes;
        match item {
            Item::Style(s) => style = s,
            Item::Char(c) => {
                let drawn = draw_style(kind, style);
                let bold = drawn & BOLD != 0;
                let mut utf8 = [0; 4];
                let c8 = c.encode_utf8(&mut utf8);
                let fits = |p: &BookLine| p.bold == bold && p.found == hit && p.text.len() + c8.len() <= 96;
                if let Some(p) = piece.take_if(|p| !fits(p))
                    && let Some(slot) = out.get_mut(n)
                {
                    *slot = p;
                    n += 1;
                }
                let p = piece.get_or_insert(BookLine { x, y, bold, found: hit, ..BookLine::default() });
                p.text.push_str(c8);
                x += fonts.of(drawn).advance(c) as i16;
            }
            Item::Para(_) => {}
        }
    }
    if let (Some(p), Some(slot)) = (piece, out.get_mut(n)) {
        *slot = p;
        n += 1;
    }
    n
}

fn percent(permille: u16) -> u8 {
    (permille.min(1000) / 10) as u8
}

impl Reader<'_> {
    /// Memory for somebody else, for a moment. `None` while a book needs it.
    pub(crate) fn room(&mut self) -> Option<&mut [u8]> {
        let Desk { shelf, room, .. } = &mut *self.desk;
        if shelf.needs_scratch() {
            return None;
        }
        room.forget();
        Some(room.bytes())
    }
}

impl Books for Reader<'_> {
    fn find_books(&mut self, whole_card: Option<bool>) {
        if let Some(whole) = whole_card {
            self.set_whole_card(whole);
            self.desk.shelf.request(Req::Rescan(self.scope));
        } else {
            self.desk.shelf.request(Req::Library(self.scope));
        }
    }
    fn licence(&mut self, part: usize, f: &mut dyn FnMut(&str)) -> bool {
        let Desk { shelf, room, .. } = &mut *self.desk;
        if shelf.needs_scratch() {
            return false;
        }
        let Some(p) = hand_about::PARTS.get(part) else { return false };
        // Damaged flash has worse to say than an empty page.
        f(room.text(p).unwrap_or(""));
        true
    }
    fn book_faces(&self) -> &Faces {
        &self.fonts.faces
    }
    fn book_list(&self) -> Listing {
        let l = &self.desk.shelf.lib;
        match l.phase {
            _ if !self.has_card => Listing::NoCard,
            LibPhase::Ready => Listing::Ready,
            _ => Listing::Looking(l.found),
        }
    }
    fn books_by_title(&self) -> bool {
        !self.desk.shelf.lib.recent
    }
    fn sort_books(&mut self, by_title: bool) {
        self.set_by_title(by_title);
    }
    fn books(&self) -> usize {
        let l = &self.desk.shelf.lib;
        if self.has_card && l.phase == LibPhase::Ready { l.count.into() } else { 0 }
    }
    fn book(&self, i: usize) -> Option<Book> {
        let i = u16::try_from(i).ok()?;
        let l = &self.desk.shelf.lib;
        let Some(r) = l.row(i) else {
            if i < l.count {
                // The first one that is missing, with those that follow.
                self.want.set(Some(self.want.get().map_or(i, |w| w.min(i))));
            }
            return None;
        };
        let read = (r.progress != PROGRESS_NEW).then(|| percent(r.progress));
        let key = l.record_of(i)?.into();
        Some(Book { key, title: r.title.as_str().into(), author: r.author.as_str().into(), read })
    }
    fn open_book(&mut self, key: u32) {
        (self.leaving, self.due, self.lost) = (false, false, false);
        if self.open == Some(key) && self.desk.shelf.book.phase != Phase::Closed {
            return;
        }
        if self.books() > 0
            && let Ok(rec) = u16::try_from(key)
            && self.desk.shelf.open_record(rec)
        {
            (self.open, self.shown, self.len) = (Some(key), None, 0);
        }
    }
    /// Which file that is only the [folder](crate::folder) knows.
    fn open_book_file(&mut self, _: usize) -> bool {
        false
    }
    fn open_as_text(&mut self, _: usize) -> bool {
        false
    }
    fn reopen_book_file(&mut self) {
        self.leaving = false;
        if self.open != Some(AS_FILE) && self.desk.file.is_some() {
            (self.open, self.shown, self.len) = (Some(AS_FILE), None, 0);
            (self.due, self.lost) = (true, false);
        }
    }
    fn book_title(&self) -> Str<64> {
        match &self.desk.file {
            Some(f) if self.open == Some(AS_FILE) && (self.due || self.lost) => {
                f.name.rsplit_once('.').map_or(f.name.as_str(), |n| n.0).into()
            }
            _ if self.open.is_none() => Str::new(),
            _ => self.desk.shelf.book.title.as_str().into(),
        }
    }
    fn close_book(&mut self) {
        self.leaving = self.open.is_some();
    }
    fn stay_in_book(&mut self) {
        self.leaving = false;
    }
    fn book_state(&self) -> BookState {
        let b = &self.desk.shelf.book;
        match b.phase {
            _ if self.due => BookState::Opening(0),
            _ if self.lost => BookState::Failed,
            Phase::Ready if self.shown.is_some() => BookState::Ready,
            Phase::Converting => BookState::Opening(percent(b.permille)),
            Phase::Opening | Phase::Ready => BookState::Opening(0),
            Phase::Closed | Phase::Failed => BookState::Failed,
        }
    }
    fn chapters(&self) -> usize {
        self.desk.shelf.book.toc_count as usize
    }
    fn chapter(&self, i: usize) -> Option<(Str<48>, u8)> {
        let i = u32::try_from(i).ok()?;
        let b = &self.desk.shelf.book;
        let Some(c) = b.toc_row(i) else {
            if i < b.toc_count {
                self.want_chapter.set(Some(self.want_chapter.get().map_or(i, |w| w.min(i))));
            }
            return None;
        };
        Some((c.title().into(), c.level.saturating_sub(1)))
    }
    fn go_to_chapter(&mut self, i: usize) {
        self.ask(Req::Toc(u32::try_from(i).unwrap_or(u32::MAX)));
    }
    fn bookmark(&self, i: usize) -> Option<(Str<32>, u8)> {
        let b = &self.desk.shelf.book;
        let m = b.state.bookmarks().get(i)?;
        let at = u64::from(m.mark.offset) * 100 / u64::from(b.length().max(1));
        Some((m.snippet.as_str().into(), at.min(100) as u8))
    }
    fn add_bookmark(&mut self) -> bool {
        let Some(first) = self.page.first else { return false };
        let has = |s: &Self| s.desk.shelf.book.state.bookmarks().iter().any(|b| b.mark.offset == first.offset);
        if !has(self) {
            self.ask(Req::AddBookmark(first));
        }
        has(self)
    }
    fn drop_bookmark(&mut self, i: usize) {
        let b = &self.desk.shelf.book;
        if let (Ok(n), Some(gone)) = (u8::try_from(i), b.state.bookmarks().get(i)) {
            self.dropped = Some((b.id, *gone));
            self.ask(Req::DeleteBookmark(n));
        }
    }
    fn restore_bookmark(&mut self) -> bool {
        let b = &self.desk.shelf.book;
        let Some((_, m)) = self.dropped.take_if(|d| d.0 == b.id && b.phase == Phase::Ready) else { return false };
        self.ask(Req::RestoreBookmark(m));
        true
    }
    fn go_to_bookmark(&mut self, i: usize) {
        self.ask(Req::Bookmark(u8::try_from(i).unwrap_or(u8::MAX)));
    }
    fn book_place(&self) -> BookPlace {
        let b = &self.desk.shelf.book;
        // Until the last page is found, their number is a guess, and before the
        // first one there is nothing to guess from.
        if !b.complete && b.laid == 0 {
            return BookPlace::default();
        }
        let all =
            if b.complete { b.pages } else { (u64::from(b.pages) * u64::from(b.length()) / u64::from(b.laid)) as u32 };
        let guess = (u64::from(all) * u64::from(b.top.offset) / u64::from(b.length().max(1))) as u32;
        let page = b.page_no.unwrap_or(guess) + 1;
        BookPlace { page, pages: all.max(page), minutes: None }
    }
    fn book_line(&self, i: usize) -> Option<BookLine> {
        self.desk.pieces.get(..self.len)?.get(i).copied()
    }
    fn find_in_book(&mut self, words: &str) {
        self.desk.shelf.find(words);
        self.lay_out();
    }
    fn hunt(&self) -> Hunt {
        match self.desk.shelf.find.state {
            Found::Idle => Hunt::Idle,
            Found::Looking => Hunt::Looking,
            Found::At(..) => Hunt::Found,
            Found::Nowhere => Hunt::Nowhere,
        }
    }
    fn turn(&mut self, by: i32) -> bool {
        let at_start = self.desk.shelf.book.top.offset == 0;
        match (by.signum(), self.page.next) {
            // The page that comes is still being read.
            _ if self.desk.shelf.book.busy() => true,
            (1, Some(next)) => {
                self.ask(Req::Show(next));
                true
            }
            (1, None) => self.page.short,
            (-1, _) if at_start => false,
            (-1, _) => {
                self.ask(Req::PrevPage);
                true
            }
            _ => true,
        }
    }
}

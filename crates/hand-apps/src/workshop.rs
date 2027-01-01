//! What the Rune screens work with: the open program with its editor and the
//! names to choose from, the pages of the reference, and how code is drawn.
//!
//! A [`Workshop`] needs some 200 KB, so whoever runs the system lends the
//! memory as a [`Room`] and keeps the workshop. Screens reach it through
//! [`Programs::workshop`](crate::services::Programs::workshop).

use core::fmt::Write;
use hand_edit::lex::{Class, KEYWORDS};
use hand_edit::{Assist, Completer, Editor, Entry, Item, Mark, Move, Outline, View, call};
use hand_reference::{FILE, Found, Kind, Reference};
use hand_rune_abi::package::Icon;
use hand_term::{Grid, Style};
use hand_ui::tokens::code as size;
use hand_ui::{Canvas, Font, Ink, Key, Press, Rect, Str};

/// Errors of one run that are kept. Rune seldom finds more.
pub const FLAWS: usize = 16;
/// Declarations that can be gone to.
const ITEMS: usize = 96;
/// Functions that the editor knows.
pub const ENTRIES: usize = 640;
/// Bytes for their names, where the reference has them in another form: for the
/// reference at the start, and for one that an update brings. After more than
/// one, the hints of the editor are not as short.
pub const WORDS: usize = 12 * 1024;
/// Bytes of a line that a screen reader says.
const LINE_SAID: usize = 320;
/// Bytes of text that are gone over at once while nobody waits.
const BUDGET: usize = 4096;

/// The modules of HandOS, after whose names a dot becomes `::`.
const MODULES: [&str; 19] = [
    "ui", "nav", "store", "files", "clock", "calendar", "contacts", "tasks", "notes", "gps", "map", "motion", "device",
    "buzz", "sound", "mic", "clip", "http", "messages",
];

/// The reference that ships with this version, for everything but the device:
/// there it lies in the Rune image, and calling this would put a second one
/// into the firmware.
#[must_use]
pub fn shipped() -> Reference<'static> {
    Reference::open(FILE).unwrap_or(Reference::EMPTY)
}

/// Something that Rune does not accept.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Flaw {
    /// From 0.
    pub line: u32,
    /// Letters before it on its line, and its own.
    pub column: u32,
    pub length: u32,
    pub text: Str<96>,
}

/// The memory for a [`Workshop`].
pub struct Room<'m> {
    pub editor: hand_edit::Memory<'m>,
    /// [`ENTRIES`]
    pub entries: &'m mut [Entry<'m>],
    /// [`WORDS`]
    pub words: &'m mut [u8],
}

/// What a key did in the editor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Keyed {
    /// It is not for a text.
    No,
    Yes,
    /// There is no room for more.
    Full,
}

/// The names that the editor offers.
struct Table<'m> {
    all: &'m mut [Entry<'m>],
    known: usize,
    /// What is left for names in another form.
    words: &'m mut [u8],
}

impl<'m> Table<'m> {
    fn list(&self) -> &[Entry<'m>] {
        self.all.get(..self.known).unwrap_or(&[])
    }
}

/// See the [module's](self) description.
pub struct Workshop<'m> {
    pub ed: Editor<'m>,
    pub view: View,
    pub names: Completer,
    /// The name that Enter takes, if the owner moved the mark.
    pick: Option<usize>,
    /// The text changed, and nobody looked for names yet: the changed row is
    /// drawn first.
    owed: bool,
    /// Empty if there is none, or while it is replaced.
    book: Reference<'static>,
    /// The functions of HandOS and Rune.
    table: Table<'m>,
    flaws: [Flaw; FLAWS],
    flaw_count: usize,
    items: [Item; ITEMS],
    outline: Outline,
    /// For the page that is open in the reference, and for looking up help.
    pub memory: hand_reference::Memory,
    pub found: Found,
    /// What was looked for in the reference, for the way back to it.
    pub asked: Str<48>,
    help: Str<120>,
    help_for: Option<usize>,
}

/// The title in the first `ui::page("…")` of a program, if it is a plain text.
#[must_use]
pub fn title_in(source: &str) -> Option<&str> {
    let code = source.lines().map(|l| l.split_once("//").map_or(l, |p| p.0));
    let rest = code.filter_map(|l| l.split_once("ui::page(\"")).next()?.1;
    let title = rest.split_once('"')?.0.trim();
    (!title.is_empty() && !title.contains('\\')).then_some(title)
}

/// `(text: String, call: fn(s)) -> Page` as `(text, fn)`, at the end of
/// `words`. What needs no change stays where it is.
fn arguments<'m>(args: &'static str, words: &mut &'m mut [u8]) -> &'m str {
    let end = args.char_indices().scan(0, |depth, (i, c)| {
        *depth += i32::from(c == '(') - i32::from(c == ')');
        Some((i, *depth))
    });
    let inner = end.take_while(|e| e.1 > 0).last().map_or("", |e| args.get(1..=e.0).unwrap_or(""));
    let whole = args.get(..inner.len() + 2).unwrap_or("()");
    if !inner.contains(':') {
        return whole;
    }
    let mut out: Str<96> = "(".into();
    let mut depth = 0;
    let parts = inner.split(|c| {
        depth += i32::from(c == '(') - i32::from(c == ')');
        c == ',' && depth == 0
    });
    for (i, part) in parts.enumerate() {
        let (name, kind) = part.split_once(':').unwrap_or((part, ""));
        let name = if kind.trim_start().starts_with("fn") { "fn" } else { name.trim() };
        _ = write!(out, "{}{name}", if i > 0 { ", " } else { "" });
    }
    out.push(')');
    keep(&out, words).unwrap_or(whole)
}

/// Puts a text into the memory for words.
fn keep<'m>(s: &str, words: &mut &'m mut [u8]) -> Option<&'m str> {
    let (to, rest) = core::mem::take(words).split_at_mut_checked(s.len())?;
    to.copy_from_slice(s.as_bytes());
    *words = rest;
    core::str::from_utf8(to).ok()
}

/// How a function is written: `ui::list`, `Vec::push`, `println!`. Returns how
/// many there are.
fn table<'m>(book: Reference<'static>, entries: &mut [Entry<'m>], words: &mut &'m mut [u8]) -> usize {
    let mut n = 0;
    for e in book.entries() {
        if matches!(e.kind, Kind::Chapter | Kind::Module | Kind::Type | Kind::Trait) {
            continue;
        }
        let Some(slot) = entries.get_mut(n) else { break };
        let parent = e.parent.and_then(|p| book.entry(p));
        let of_type = parent.is_some_and(|p| matches!(p.kind, Kind::Type | Kind::Trait));
        let path = match e.kind {
            Kind::Macro => {
                let mut s: Str<48> = e.short().into();
                s.push('!');
                keep(&s, words).unwrap_or(e.short())
            }
            _ if of_type => {
                let from = e.path().rfind("::").map_or(0, |i| i + 2);
                e.name.get(from..).unwrap_or(e.name)
            }
            _ => e.name,
        };
        let gives = e.args.split_once("-> ").map_or("", |p| p.1);
        let gives = gives.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
        let args = if e.kind == Kind::Constant { "" } else { arguments(e.args, words) };
        *slot = Entry { path, args, gives, help: "", method: e.kind == Kind::Method };
        n += 1;
    }
    n
}

impl<'m> Workshop<'m> {
    /// `None` without memory for a line of text.
    pub fn new(room: Room<'m>, book: Reference<'static>) -> Option<Self> {
        let mut ed = Editor::new(room.editor)?;
        ed.assist = Assist { modules: &MODULES, ..Assist::default() };
        let mut view = View::new(size::COLUMNS as usize, size::ROWS as usize);
        view.style = |class| match class {
            Class::Keyword => Style::BOLD,
            _ => Style::PLAIN,
        };
        let mut this = Self {
            ed,
            view,
            names: Completer::new(),
            pick: None,
            owed: false,
            book: Reference::EMPTY,
            table: Table { all: room.entries, known: 0, words: room.words },
            flaws: [Flaw::default(); FLAWS],
            flaw_count: 0,
            asked: Str::new(),
            items: [Item::NONE; ITEMS],
            outline: Outline::new(),
            memory: hand_reference::Memory::new(),
            found: Found::new(),
            help: Str::new(),
            help_for: None,
        };
        this.open_book(book);
        Some(this)
    }

    #[must_use]
    pub fn book(&self) -> Reference<'static> {
        self.book
    }

    /// Takes another reference.
    pub fn open_book(&mut self, book: Reference<'static>) {
        self.close_book();
        self.table.known = table(book, self.table.all, &mut self.table.words);
        self.book = book;
    }

    /// Lets go of the reference and of all names from it: the memory in which
    /// they lie is about to change.
    pub fn close_book(&mut self) {
        self.close_names();
        self.pick = None;
        (self.book, self.table.known) = (Reference::EMPTY, 0);
        self.table.all.fill(Entry::default());
        (self.memory, self.found) = (hand_reference::Memory::new(), Found::new());
        self.help.clear();
        self.help_for = None;
    }

    /// Another program was loaded into the editor.
    pub fn opened(&mut self) {
        self.view.reset();
        self.close_names();
        self.pick = None;
        self.flaw_count = 0;
        self.ed.set_marks([]);
    }

    #[must_use]
    pub fn table(&self) -> &[Entry<'m>] {
        self.table.list()
    }

    // -- errors ---------------------------------------------------------------

    /// The errors of the last run, with a mark under each. An empty list
    /// takes them away.
    pub fn set_flaws(&mut self, flaws: impl IntoIterator<Item = Flaw>) {
        self.flaw_count = 0;
        for (slot, f) in self.flaws.iter_mut().zip(flaws) {
            *slot = f;
            self.flaw_count += 1;
        }
        let ed = &self.ed;
        let place = |line: u32, letters: u32| {
            let line = line as usize;
            let mut at = ed.text().start(line);
            for _ in 0..letters {
                at = ed.text().next(at).min(ed.text().end(line));
            }
            at
        };
        let mut marks = [Mark::default(); FLAWS];
        for (i, (m, f)) in marks.iter_mut().zip(self.flaws()).enumerate() {
            let (start, end) = (place(f.line, f.column), place(f.line, f.column + f.length));
            *m = Mark { start, end, tag: i as u16 };
        }
        let n = self.flaw_count;
        self.ed.set_marks(marks.into_iter().take(n));
    }

    #[must_use]
    pub fn flaws(&self) -> &[Flaw] {
        self.flaws.get(..self.flaw_count).unwrap_or(&[])
    }

    /// The flaw whose mark is at the caret, and its number.
    #[must_use]
    pub fn flaw_here(&self) -> Option<(usize, &Flaw)> {
        let at = self.ed.caret();
        let m = self.ed.marks().iter().find(|m| (m.start..=m.end).contains(&at))?;
        Some((m.tag.into(), self.flaws().get(usize::from(m.tag))?))
    }

    /// To the mark of flaw `i`. False if its text was changed since.
    pub fn go_to_flaw(&mut self, i: usize) -> bool {
        let Some(m) = self.ed.marks().iter().find(|m| usize::from(m.tag) == i).copied() else { return false };
        self.ed.go_to(m.start, false);
        self.close_names();
        true
    }

    /// To the next mark, or the first. False if there is none.
    pub fn next_flaw(&mut self) -> bool {
        self.close_names();
        self.ed.go_next_mark().is_some()
    }

    // -- typing ---------------------------------------------------------------

    /// A key in the editor. The commands of texts, such as Copy, are the
    /// screen's.
    pub fn key(&mut self, p: Press) -> Keyed {
        if matches!(p.key, Key::Enter | Key::Up | Key::Down) {
            // They are about the names, also when they come quickly.
            self.look_for_names();
        }
        let before = self.ed.revision();
        let done = match p.key {
            Key::Char(c) => self.ed.type_char(c),
            Key::Sign('m') => self.ed.new_line(),
            Key::Sign(c) => self.ed.type_symbol(c),
            Key::Enter => match self.pick.filter(|_| self.offers()) {
                Some(i) => self.names.accept(&mut self.ed, self.table.list(), i),
                None => self.names.enter(&mut self.ed, self.table.list()),
            },
            // On an empty text Backspace means back.
            Key::Backspace if self.ed.text().is_empty() && !p.repeat => return Keyed::No,
            Key::Backspace => {
                self.ed.backspace();
                Ok(())
            }
            Key::Delete => {
                self.ed.delete();
                Ok(())
            }
            Key::Up | Key::Down if self.offers() && !p.shift => {
                let n = self.names.choices().len();
                let at = self.marked().unwrap_or(0);
                self.pick = Some(if p.key == Key::Down { (at + 1) % n } else { (at + n - 1) % n });
                return Keyed::Yes;
            }
            k => {
                let page = self.view.page();
                match k {
                    Key::Left => self.ed.go(Move::Left, p.shift),
                    Key::Right => self.ed.go(Move::Right, p.shift),
                    Key::LineStart => self.ed.go(Move::LineStart, p.shift),
                    Key::LineEnd => self.ed.go(Move::LineEnd, p.shift),
                    Key::Up => self.view.go(&mut self.ed, -1, p.shift),
                    Key::Down => self.view.go(&mut self.ed, 1, p.shift),
                    Key::PageUp => self.view.go(&mut self.ed, -page, p.shift),
                    Key::PageDown => self.view.go(&mut self.ed, page, p.shift),
                    _ => return Keyed::No,
                }
                self.close_names();
                return Keyed::Yes;
            }
        };
        if self.ed.revision() != before {
            self.changed(true);
        }
        if done.is_ok() { Keyed::Yes } else { Keyed::Full }
    }

    /// One of the signs on the strip. A pair is typed as one key, and a
    /// closing sign goes past the one that is there.
    pub fn sign(&mut self, s: &str) -> Keyed {
        let before = self.ed.revision();
        // The assistance adds the other half of a pair.
        let first = s.chars().next().unwrap_or(' ');
        let done = self.ed.type_char(first);
        if self.ed.revision() != before {
            self.changed(true);
        }
        if done.is_ok() { Keyed::Yes } else { Keyed::Full }
    }

    /// The text is another one. `offer`: [`Workshop::work`] looks for names
    /// that fit.
    pub fn changed(&mut self, offer: bool) {
        // Typing takes a mark away; only the next run knows better.
        let at = self.ed.caret();
        let mut marks = [Mark::default(); FLAWS];
        let mut n = 0;
        for m in self.ed.marks().iter().filter(|m| !(m.start..=m.end).contains(&at)) {
            if let Some(slot) = marks.get_mut(n) {
                *slot = *m;
                n += 1;
            }
        }
        if n != self.ed.marks().len() {
            self.ed.set_marks(marks.into_iter().take(n));
        }
        self.close_names();
        self.owed = offer;
    }

    /// Does it now if it is still to be done. True if it was.
    fn look_for_names(&mut self) -> bool {
        let owed = core::mem::take(&mut self.owed);
        if owed {
            self.names.start(&mut self.ed, self.table.list());
        }
        owed
    }

    pub fn close_names(&mut self) {
        (self.names, self.pick, self.owed) = (Completer::new(), None, false);
    }

    /// Names are offered now.
    #[must_use]
    pub fn offers(&self) -> bool {
        !self.names.choices().is_empty()
    }

    /// The name that Enter takes.
    #[must_use]
    pub fn marked(&self) -> Option<usize> {
        self.pick.filter(|p| *p < self.names.choices().len()).or_else(|| self.names.marked())
    }

    /// Takes name `i` of those that are offered.
    pub fn take_name(&mut self, i: usize) -> Keyed {
        let done = self.names.accept(&mut self.ed, self.table.list(), i);
        self.changed(true);
        if done.is_ok() { Keyed::Yes } else { Keyed::Full }
    }

    /// Goes on with what a key press left undone, after the text was drawn.
    /// True when all is done and nothing is to be drawn again.
    pub fn work(&mut self) -> bool {
        if self.look_for_names() {
            return false;
        }
        let done = self.ed.work(BUDGET);
        if !self.names.is_done() {
            self.names.step(&mut self.ed, self.table.list(), BUDGET);
        }
        done && self.names.is_done()
    }

    /// The first sentence on function `i` of the table.
    pub fn help(&mut self, i: usize) -> &str {
        if self.help_for != Some(i) {
            self.help_for = Some(i);
            self.help.clear();
            let book = self.book;
            // The table leaves out what is no function.
            let known = |k: Kind| !matches!(k, Kind::Chapter | Kind::Module | Kind::Type | Kind::Trait);
            if let Some(e) = book.entries().filter(|e| known(e.kind)).nth(i) {
                let mut buf = [0; 120];
                if let Ok(s) = book.help(e.id, &mut self.memory, &mut buf) {
                    self.help = s.into();
                }
            }
        }
        &self.help
    }

    /// What the reference has on the word at the caret goes to
    /// [`Workshop::found`]. With names offered it is the marked one.
    pub fn look_up(&mut self) -> bool {
        let book = self.book;
        let mut buf = [0; hand_edit::complete::NAME_MAX];
        if let Some(c) = self.marked().and_then(|i| self.names.choices().get(i)) {
            let mut path: Str<64> = c.name(&self.ed, self.table.list(), &mut buf).into();
            if let Some(e) = c.entry().and_then(|i| self.table.list().get(i)) {
                path = e.path.into();
            }
            let mut line: Str<64> = path;
            if self.table.list().iter().any(|e| e.method && e.path == path.as_str()) {
                line.clear();
                _ = write!(line, ".{}", path.rsplit("::").next().unwrap_or(""));
            }
            book.look_up(&line, line.len(), &mut self.found);
        } else {
            let (line, _) = self.ed.place();
            let text = self.ed.text();
            // A line can be longer, but not with the word far behind.
            let at = self.ed.caret();
            let from = text.floor(at.saturating_sub(120)).max(text.start(line));
            let to = text.floor((at + 60).min(text.end(line)));
            let mut buf = [0; 192];
            let Some(s) = text.copy(from..to, &mut buf) else { return false };
            book.look_up(s, at - from, &mut self.found);
        }
        self.found.best().is_some()
    }

    // -- going somewhere ------------------------------------------------------

    /// The declarations of the program, worked out if they are not yet.
    pub fn items(&mut self) -> &[Item] {
        for _ in 0..64 {
            if self.outline.step(&mut self.ed, &mut self.items, BUDGET) {
                break;
            }
        }
        self.items.get(..self.outline.count().min(ITEMS)).unwrap_or(&[])
    }

    /// Name and line, from 0, of declaration `i`.
    pub fn item(&mut self, i: usize) -> Option<(Str<48>, hand_edit::Sort, usize)> {
        let it = *self.items().get(i)?;
        let mut buf = [0; 48];
        let end = it.range().end.min(it.range().start + 48);
        let name = self.ed.text().copy(it.range().start..end, &mut buf).unwrap_or("").into();
        Some((name, it.sort, it.line as usize))
    }

    // -- drawing --------------------------------------------------------------

    /// The size of the picture: columns and rows of the text.
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let was = self.view.frame(&self.ed).size();
        if was != (cols, rows) {
            self.view.resize(cols, rows);
        }
        if was.0 != cols {
            // Other rows: from the start as far as the caret needs it.
            self.view.reset();
        }
    }

    /// Draws the text with its first letter at `(x, y)`. Gives the place of
    /// the caret.
    pub fn draw(&mut self, c: &mut Canvas<'_>, (x, y): (i32, i32), look: Look) -> (i32, i32) {
        self.view.update(&mut self.ed);
        let frame = self.view.frame(&self.ed);
        let selected = !self.ed.selection().is_empty();
        let w = look.font.advance('m');
        let mut row = hand_term::Row::new();
        for n in 0..frame.size().1 {
            frame.row(n, &mut row);
            let top = y + n as i32 * look.lead;
            let (mut wrong, mut before) = (0, ' ');
            // Bold words behind a dot are plain names: `.await`.
            let mut bold = true;
            for (i, cell) in row.cells().iter().enumerate() {
                let (at, ch, style) = (x + i as i32 * w, cell.ch(), cell.style());
                if !style.has(Style::BOLD) {
                    bold = true;
                } else if before == '.' {
                    bold = false;
                }
                if ch == '└' && before == ' ' && row.cells()[..i].iter().all(|c| c.ch() == ' ') {
                    // The line goes on from the one above.
                    c.fill(Rect::new(at + 3, top + 2, 1, 5), Ink::Black);
                    c.fill(Rect::new(at + 3, top + 6, 6, 1), Ink::Black);
                } else if ch != ' ' {
                    let mut utf8 = [0; 4];
                    let s: &str = ch.encode_utf8(&mut utf8);
                    let s = if look.font.has(ch) { s } else { "□" };
                    c.quiet_text(at, top, s, look.font, Ink::Black);
                    if style.has(Style::BOLD) && bold {
                        c.quiet_text(at + 1, top, s, look.font, Ink::Black);
                    }
                }
                if style.has(Style::UNDERLINE) {
                    draw_wrong(c, at, top + look.lead - 2, w, &mut wrong);
                } else {
                    wrong = 0;
                }
                // Without a selection these are a pair of brackets, which the
                // caret beside them would make hard to read.
                if selected && style.has(Style::INVERSE) {
                    c.invert(Rect::new(at, top - 1, w, look.lead));
                }
                before = ch;
            }
        }
        let caret = frame.cursor().map_or((x, y), |k| (x + k.col as i32 * w, y + k.row as i32 * look.lead));
        if !selected && look.caret {
            c.fill(Rect::new(caret.0, caret.1 - 1, 2, look.lead + i32::from(look.lead == size::LINE)), Ink::Black);
        }
        caret
    }

    /// Tells a screen reader the line of the caret, whole, however many rows it
    /// has. `r`: where the text is.
    pub fn tell(&self, c: &mut Canvas<'_>, r: Rect) {
        if !c.is_heard() {
            return;
        }
        let (text, line) = (self.ed.text(), self.ed.place().0);
        let mut s: Str<LINE_SAID> = Str::new();
        text.parts(text.start(line)..text.end(line)).into_iter().for_each(|p| s.push_str(p));
        c.tell_line(r, &s, line as u64, true);
    }

    /// Line and column of the caret as the editor shows them, from 1.
    #[must_use]
    pub fn place(&self) -> (usize, usize) {
        let (line, column) = self.ed.place();
        (line + 1, column + 1)
    }

    /// Draws the call that the caret is in so that it ends at `right`, with
    /// the present argument in bold.
    pub fn draw_call(&self, c: &mut Canvas<'_>, right: i32, y: i32, room: i32, font: &'static Font) {
        let Some(k) = call(&self.ed, self.table.list()) else { return };
        let Some(e) = k.entry.and_then(|i| self.table.list().get(i)) else { return };
        if e.args.len() <= 2 {
            return;
        }
        let w = font.advance('m');
        let mut s: Str<120> = if e.method { ".".into() } else { Str::new() };
        s.push_str(if e.method { e.path.rsplit("::").next().unwrap_or("") } else { e.path });
        let args = s.len() as i32;
        s.push_str(e.args);
        let x = right - s.chars().count() as i32 * w;
        if x < right - room {
            return;
        }
        c.text(x, y, &s, font, Ink::Black);
        let mut at = args + 1;
        for (i, a) in e.args.trim_matches(['(', ')']).split(", ").enumerate() {
            let n = a.chars().count() as i32;
            if i == k.arg {
                c.quiet_text(x + at * w + 1, y, a, font, Ink::Black);
                c.fill(Rect::new(x + at * w, y + 13, n * w, 1), Ink::Black);
            }
            at += n + 2;
        }
    }
}

/// How [`Workshop::draw`] looks.
#[derive(Clone, Copy)]
pub struct Look {
    pub font: &'static Font,
    /// From one row to the next.
    pub lead: i32,
    pub caret: bool,
}

/// The mark under an error, a shape because the panel has no colour. `phase`
/// goes on from one letter to the next.
fn draw_wrong(c: &mut Canvas<'_>, x: i32, y: i32, w: i32, phase: &mut i32) {
    for i in 0..w {
        let up = [0, 1, 2, 1][(*phase % 4) as usize];
        c.fill(Rect::new(x + i, y + up, 1, 1), Ink::Black);
        *phase += 1;
    }
}

/// The same under a piece of a line that is drawn by [`draw_line`].
pub fn draw_zigzag(c: &mut Canvas<'_>, x: i32, y: i32, w: i32, ink: Ink) {
    for i in 0..w {
        c.fill(Rect::new(x + i, y + [0, 1, 2, 1][(i % 4) as usize], 1, 1), ink);
    }
}

/// One line of code that stands alone, with bold keywords. Gives where it
/// ends.
pub fn draw_line(c: &mut Canvas<'_>, x: i32, y: i32, s: &str, font: &Font, ink: Ink) -> i32 {
    let end = c.text(x, y, s, font, ink);
    if s.trim_start().starts_with("//") {
        return end;
    }
    let (w, mut quote, mut at) = (font.advance('m'), None, 0);
    let mut column = 0;
    while let Some(ch) = s.get(at..).and_then(|r| r.chars().next()) {
        let rest = s.get(at..).unwrap_or("");
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
        } else if matches!(ch, '"' | '`') {
            quote = Some(ch);
        } else if ch.is_alphabetic() || ch == '_' {
            let n = rest.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(rest.len());
            let word = rest.get(..n).unwrap_or("");
            if KEYWORDS.binary_search(&word).is_ok() && !s.get(..at).unwrap_or("").ends_with('.') {
                c.quiet_text(x + column * w + 1, y, word, font, ink);
            }
            column += word.chars().count() as i32;
            at += n;
            continue;
        }
        column += 1;
        at += ch.len_utf8();
    }
    end
}

/// Draws an app's icon.
pub fn draw_icon(c: &mut Canvas<'_>, x: i32, y: i32, icon: &Icon, ink: Ink) {
    let black = if ink == Ink::Black { u32::MAX } else { 0 };
    for (j, row) in icon.as_chunks::<4>().0.iter().enumerate() {
        c.bits(x, y + j as i32, u32::from_be_bytes(*row), black);
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use hand_edit::Line;
    use std::{boxed::Box, format, string::String, vec};

    fn shop() -> Workshop<'static> {
        let editor = hand_edit::Memory {
            text: Box::leak(vec![0; 32 * 1024].into()),
            lines: Box::leak(vec![Line::NEW; 1024].into()),
            undo: Box::leak(vec![0; 8192].into()),
            log: &mut [],
        };
        let entries = Box::leak(vec![Entry::default(); ENTRIES].into());
        Workshop::new(Room { editor, entries, words: Box::leak(vec![0; WORDS].into()) }, shipped()).unwrap()
    }

    fn text(w: &Workshop<'_>) -> String {
        w.ed.text().parts(0..w.ed.text().len()).concat()
    }

    #[test]
    fn the_editor_knows_every_function_of_the_reference() {
        assert!(shipped().check());
        let w = shop();
        let find = |p: &str| *w.table().iter().find(|e| e.path == p).unwrap_or_else(|| panic!("{p}"));
        assert_eq!(find("ui::slider").args, "(label, key, from, to)");
        assert_eq!((find("Page::menu").args, find("Page::menu").method), ("(text, fn)", true));
        assert_eq!((find("Page::every").args, find("ui::list").gives), ("(ms, fn)", "List"));
        assert_eq!((find("Vec::push").args, find("println!").path), ("(value)", "println!"));
        // Nothing was left out for want of room.
        let all =
            shipped().entries().filter(|e| !matches!(e.kind, Kind::Chapter | Kind::Module | Kind::Type | Kind::Trait));
        assert_eq!(all.count(), w.table().len());
        assert!(w.table().iter().all(|e| !e.args.contains(':')), "no room for the names of arguments");
        let mut modules: std::vec::Vec<_> =
            shipped().entries().filter(|e| e.kind == Kind::Module && e.is_handos()).map(|e| e.name).collect();
        modules.sort_unstable();
        let mut mine = MODULES;
        mine.sort_unstable();
        assert_eq!(modules, mine);
    }

    #[test]
    fn typing_offers_names_and_the_mark_moves() {
        let mut w = shop();
        for c in "ui.p".chars() {
            w.key(Key::Char(c).into());
        }
        assert_eq!(text(&w), "ui::p");
        // The names come after the row was drawn.
        assert!(!w.offers() && !w.work() && w.offers());
        let mut buf = [0; 48];
        let mut name = |w: &Workshop<'_>| {
            let c = w.names.choices()[w.marked().unwrap()];
            String::from(c.name(&w.ed, w.table(), &mut buf))
        };
        assert_eq!(name(&w), "page");
        w.key(Key::Down.into());
        assert_eq!(name(&w), "pick");
        let i = w.names.choices()[1].entry().unwrap();
        assert!(w.help(i).starts_with("One of"), "{}", w.help(i));
        assert!(w.look_up());
        assert_eq!(shipped().entry(w.found.best().unwrap()).unwrap().name, "ui::pick");
        w.key(Key::Enter.into());
        assert_eq!(text(&w), "ui::pick(\"\")");
    }

    /// While the image that it lies in is replaced, nothing may point there.
    #[test]
    fn without_a_reference_one_can_still_write() {
        let mut w = shop();
        for c in "ui.p".chars() {
            w.key(Key::Char(c).into());
        }
        while !w.work() {}
        assert!(w.offers());
        w.close_book();
        assert!(!w.offers() && w.table().is_empty() && w.book().is_empty());
        for c in "a".chars() {
            w.key(Key::Char(c).into());
        }
        while !w.work() {}
        assert!(!w.look_up());
        assert_eq!((text(&w).as_str(), w.help(0)), ("ui::pa", ""));
        // An update has brought another one; then many more.
        for i in 0..4 {
            w.open_book(shipped());
            let find = |p: &str| w.table().iter().find(|e| e.path == p).map(|e| e.args);
            // Later there is no room left for the short form: see `WORDS`.
            assert!(if i == 0 { find("Page::menu") == Some("(text, fn)") } else { find("Page::menu").is_some() });
            w.close_book();
        }
    }

    #[test]
    fn a_module_taken_by_enter_offers_its_functions() {
        let mut w = shop();
        for c in "cloc".chars() {
            w.key(Key::Char(c).into());
        }
        // Enter comes before anyone looked for names.
        w.key(Key::Enter.into());
        assert_eq!(text(&w), "clock::");
        assert!(!w.work() && w.offers());
        // Moving away closes the list.
        w.key(Key::Left.into());
        while !w.work() {}
        assert!(!w.offers());
    }

    #[test]
    fn what_the_owner_does_on_a_sheet_is_offered_too() {
        for (typed, name) in [("files.f", "folder"), ("mic.", "record"), ("messages.w", "write")] {
            let mut w = shop();
            for c in typed.chars() {
                w.key(Key::Char(c).into());
            }
            while !w.work() && !w.offers() {}
            let mut buf = [0; 48];
            let c = w.names.choices()[w.marked().unwrap()];
            assert_eq!(c.name(&w.ed, w.table(), &mut buf), name);
            assert!(!w.help(c.entry().unwrap()).is_empty());
        }
    }

    #[test]
    fn a_mark_goes_when_its_text_changes() {
        let mut w = shop();
        w.ed.load("fn a() {\n    größe + b\n}\n").unwrap();
        let flaw = |line, column, length| Flaw { line, column, length, text: "no".into() };
        w.set_flaws([flaw(1, 4, 5), flaw(1, 12, 1)]);
        let marks: std::vec::Vec<_> = w.ed.marks().iter().map(|m| w.ed.text().parts(m.start..m.end).concat()).collect();
        assert_eq!(marks, ["größe", "b"]);
        assert!(w.next_flaw());
        assert_eq!(w.flaw_here().unwrap().0, 0);
        w.key(Key::Char('x').into());
        assert_eq!((w.ed.marks().len(), w.flaw_here().is_none(), w.flaws().len()), (1, true, 2));
        assert!(!w.go_to_flaw(0) && w.go_to_flaw(1));
        assert_eq!(format!("{:?}", w.place()), "(2, 14)");
    }

    #[test]
    fn declarations_have_a_name_and_a_line() {
        let mut w = shop();
        w.ed.load("pub fn start() {}\n\nfn größer(a) {\n}\n").unwrap();
        assert_eq!(w.items().len(), 2);
        let (name, sort, line) = w.item(1).unwrap();
        assert_eq!((name.as_str(), sort, line), ("größer", hand_edit::Sort::Fn, 2));
    }
}

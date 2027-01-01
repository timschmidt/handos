//! The terminal: screens, modes and the control sequences that change them.

use core::fmt::{self, Write};

use vte::{Params, Parser, Perform};

use crate::cell::{Cell, MAX_COLS, MAX_ROWS, Marked, Row, Style};
use crate::color::{Color, Pen};
use crate::grid::{Grid, mend};
use crate::history::{Anchor, History};
use crate::select::Selection;
use crate::width::width;

/// Fewest columns and rows a terminal can have.
pub const MIN_SIZE: usize = 2;
/// Bytes of the window title that are kept.
pub const TITLE_MAX: usize = 64;
/// Answers waiting to be sent. An answer that does not fit is dropped whole.
pub const REPLY_MAX: usize = 256;
/// Slots of the mark table that are used at most.
pub const MARKS_MAX: usize = 256;
/// Longest operating system command that is understood.
const OSC_MAX: usize = 128;

/// The memory a terminal works in. All of it may live in slow memory.
pub struct Memory<'a> {
    /// Both live screens: at least [`cells_for`] the largest size in use.
    pub cells: &'a mut [Cell],
    /// Characters with combining marks on the live screens, up to
    /// [`MARKS_MAX`]. When all are taken, further marks are dropped.
    pub marks: &'a mut [Marked],
    /// Scrollback. It also carries the screen through a resize, so with less
    /// than about 4 KiB a resize loses rows.
    pub history: &'a mut [u8],
}

/// Cells needed for a terminal of this size.
pub const fn cells_for(cols: usize, rows: usize) -> usize {
    2 * cols * rows
}

/// The size is outside the limits or needs more cells than there are.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BadSize;

/// Rows of the view, as a set.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Rows(pub(crate) u64);

impl Rows {
    pub const NONE: Rows = Rows(0);
    pub const ALL: Rows = Rows(u64::MAX);

    pub fn contains(self, y: usize) -> bool {
        y < MAX_ROWS && self.0 >> y & 1 != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn insert(&mut self, y: usize) {
        self.0 |= 1 << y.min(MAX_ROWS - 1);
    }

    pub fn iter(self) -> impl Iterator<Item = usize> {
        (0..MAX_ROWS).filter(move |&y| self.contains(y))
    }

    /// Rows `from..to`.
    pub fn range(from: usize, to: usize) -> Rows {
        let below = |n: usize| if n >= MAX_ROWS { u64::MAX } else { (1 << n) - 1 };
        Rows(below(to) & !below(from))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    Bar,
}

/// The cursor as it is to be drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cursor {
    pub row: usize,
    pub col: usize,
    pub shape: CursorShape,
    pub blink: bool,
}

/// What a program asked for that decides which bytes a key sends.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct KeyModes {
    pub app_cursor: bool,
    pub app_keypad: bool,
    /// Enter sends CR and LF.
    pub newline: bool,
    pub bracketed_paste: bool,
    pub focus_reports: bool,
}

/// Things that happened since they were last asked for.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Events {
    pub bell: bool,
    pub title: bool,
}

#[derive(Clone, Copy, Default)]
struct Position {
    row: usize,
    col: usize,
    /// The last column was written; if rows wrap, the next character goes to a new one.
    pending: bool,
}

#[derive(Clone, Copy, Default)]
struct Saved {
    at: Position,
    pen: Pen,
    charsets: Charsets,
    origin: bool,
}

/// Which of G0 and G1 is in use, and whether each is the drawing set.
#[derive(Clone, Copy, Default)]
struct Charsets {
    drawing: [bool; 2],
    active: usize,
}

#[derive(Clone, Copy)]
struct Text<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> Text<N> {
    const EMPTY: Self = Text { buf: [0; N], len: 0 };

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Write for Text<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let end = self.len + s.len();
        self.buf.get_mut(self.len..end).ok_or(fmt::Error)?.copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// A terminal with its scrollback.
pub struct Terminal<'a> {
    parser: Parser<OSC_MAX>,
    /// The start of a character whose end has not arrived.
    cut: [u8; 4],
    cut_len: usize,
    pub(crate) s: Screen<'a>,
}

/// Everything but the parser, which must be borrowed apart.
pub(crate) struct Screen<'a> {
    pub cells: &'a mut [Cell],
    pub table: &'a mut [Marked],
    pub history: History<'a>,
    /// The main screen and the alternate one.
    grids: [Grid; 2],
    alt: bool,
    pub cols: usize,
    pub rows: usize,
    top: usize,
    bottom: usize,
    at: Position,
    pen: Pen,
    style: Style,
    erase: Cell,
    charsets: Charsets,
    saved: [Saved; 2],
    tabs: [u32; MAX_COLS.div_ceil(32)],
    last_char: Option<char>,
    /// Attempts to add marks to wait before the table is searched again.
    marks_rest: usize,
    /// How much was done, about one for each cell that was touched, and at
    /// how much to stop.
    spent: u32,
    limit: u32,

    insert: bool,
    origin: bool,
    autowrap: bool,
    reverse: bool,
    cursor_visible: bool,
    shape: CursorShape,
    blink: bool,
    keys: KeyModes,
    sync: bool,

    title: Text<TITLE_MAX>,
    saved_title: Text<TITLE_MAX>,
    replies: Text<REPLY_MAX>,
    /// Kind of the device control string being received, with its text.
    request: Option<Text<4>>,
    events: Events,

    /// Rows the view is scrolled back.
    pub back: usize,
    damage: Rows,
    drawn_cursor: Option<Cursor>,
    pub selection: Option<Selection>,
}

impl<'a> Terminal<'a> {
    pub fn new(memory: Memory<'a>, cols: usize, rows: usize) -> Result<Self, BadSize> {
        check(memory.cells, cols, rows)?;
        memory.cells.fill(Cell::BLANK);
        let slots = memory.marks.len().min(MARKS_MAX);
        let table = &mut memory.marks[..slots];
        table.fill(Marked::FREE);
        let mut s = Screen {
            cells: memory.cells,
            table,
            history: History::new(memory.history),
            grids: [Grid::new(cols * rows, cols, rows), Grid::new(0, cols, rows)],
            alt: false,
            cols,
            rows,
            top: 0,
            bottom: rows - 1,
            at: Position::default(),
            pen: Pen::default(),
            style: Style::PLAIN,
            erase: Cell::BLANK,
            charsets: Charsets::default(),
            saved: [Saved::default(); 2],
            tabs: [0; _],
            last_char: None,
            marks_rest: 0,
            spent: 0,
            limit: u32::MAX,
            insert: false,
            origin: false,
            autowrap: true,
            reverse: false,
            cursor_visible: true,
            shape: CursorShape::Block,
            blink: false,
            keys: KeyModes::default(),
            sync: false,
            title: Text::EMPTY,
            saved_title: Text::EMPTY,
            replies: Text::EMPTY,
            request: None,
            events: Events::default(),
            back: 0,
            damage: Rows::ALL,
            drawn_cursor: None,
            selection: None,
        };
        s.reset_tabs();
        Ok(Terminal { parser: Parser::new_with_size(), cut: [0; 4], cut_len: 0, s })
    }

    /// Take in bytes from the other side. Pieces may end anywhere.
    pub fn feed(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            let n = self.feed_some(bytes, &mut { u32::MAX });
            bytes = &bytes[n..];
        }
    }

    /// The same, until `work` is used up; returns how many bytes were taken.
    /// None of them if the end of a character from before has used it up.
    /// Each byte costs 1 at least, as a plain character does, and a sequence of a few bytes can cost as
    /// much as thousands of these: whoever has something else to do sets a
    /// limit and comes back with the rest. What was begun is finished, which
    /// is some screens full of characters at most.
    pub fn feed_some(&mut self, mut bytes: &[u8], work: &mut u32) -> usize {
        let all = bytes.len();
        if *work == 0 {
            return 0;
        }
        (self.s.spent, self.s.limit) = (0, *work);
        self.parse_some(&mut bytes);
        let took = all - bytes.len();
        *work = work.saturating_sub(self.s.spent.max(took as u32));
        took
    }

    /// Leaves in `bytes` what was not taken.
    fn parse_some(&mut self, bytes: &mut &[u8]) {
        // Characters cut in two are put together here: vte 0.15 loses the
        // character after them when it is short enough.
        while self.cut_len > 0 {
            let need = utf8_len(self.cut[0]);
            match *bytes {
                [b @ 0x80..=0xbf, rest @ ..] if self.cut_len < need => {
                    self.cut[self.cut_len] = *b;
                    self.cut_len += 1;
                    *bytes = rest;
                }
                [] if self.cut_len < need => return,
                _ => {
                    let (cut, len) = (self.cut, core::mem::replace(&mut self.cut_len, 0));
                    self.parse_all(&cut[..len]);
                    self.end_broken(&cut[..len]);
                }
            }
        }
        let (whole, cut) = bytes.split_at(cut_at(bytes).unwrap_or(bytes.len()));
        let n = self.parser.advance_until_terminated(&mut self.s, whole);
        if n < whole.len() {
            *bytes = &bytes[n..];
            return;
        }
        self.end_broken(whole);
        self.cut[..cut.len()].copy_from_slice(cut);
        self.cut_len = cut.len();
        *bytes = &[];
    }

    /// The last character of what was parsed will not be continued.
    fn end_broken(&mut self, parsed: &[u8]) {
        if cut_at(parsed).is_some() {
            // Any byte ends the broken character, and this one does nothing else.
            self.parse_all(b"\0");
        }
    }

    /// A few bytes that are not left lying, whatever they cost. The same
    /// function of vte as for all others: the other one is 2 KB of code.
    fn parse_all(&mut self, bytes: &[u8]) {
        let limit = core::mem::replace(&mut self.s.limit, u32::MAX);
        _ = self.parser.advance_until_terminated(&mut self.s, bytes);
        self.s.limit = limit;
    }

    /// Bytes to send to the other side: answers to its questions.
    pub fn replies(&self) -> &[u8] {
        self.s.replies.as_str().as_bytes()
    }

    /// Forget the answers, after sending them.
    pub fn clear_replies(&mut self) {
        self.s.replies.len = 0;
    }

    /// (columns, rows)
    pub fn size(&self) -> (usize, usize) {
        (self.s.cols, self.s.rows)
    }

    /// Change the size. Lines of the main screen and of the scrollback are
    /// wrapped anew; the alternate screen is cut or widened, as its program
    /// redraws it. The view returns to the end and the selection is dropped.
    pub fn resize(&mut self, cols: usize, rows: usize) -> Result<(), BadSize> {
        check(self.s.cells, cols, rows)?;
        if (cols, rows) != (self.s.cols, self.s.rows) {
            self.s.resize(cols, rows);
        }
        Ok(())
    }

    /// Text the program set as the window title.
    pub fn title(&self) -> &str {
        self.s.title.as_str()
    }

    pub fn take_events(&mut self) -> Events {
        core::mem::take(&mut self.s.events)
    }

    pub fn key_modes(&self) -> KeyModes {
        self.s.keys
    }

    /// The program is in the middle of a redraw and asks not to be shown yet.
    /// Do not wait longer than a few hundred milliseconds: it may have died.
    pub fn in_update(&self) -> bool {
        self.s.sync
    }

    /// The whole screen is to be shown with black and white swapped.
    pub fn reversed(&self) -> bool {
        self.s.reverse
    }

    /// A full-screen program is using the alternate screen.
    pub fn on_alternate(&self) -> bool {
        self.s.alt
    }

    /// Rows of the view to draw again. The next call starts from nothing.
    pub fn take_damage(&mut self) -> Rows {
        let now = self.cursor();
        if now != self.s.drawn_cursor {
            for c in [now, self.s.drawn_cursor].into_iter().flatten() {
                self.s.damage.insert(c.row);
            }
            self.s.drawn_cursor = now;
        }
        let all = Rows::range(0, self.s.rows);
        Rows(core::mem::take(&mut self.s.damage).0 & all.0)
    }

    /// Ask for all rows, as after the screen was used for something else.
    pub fn damage_all(&mut self) {
        self.s.damage = Rows::ALL;
    }

    /// Where the cursor is in the view, unless it is hidden or scrolled off.
    pub fn cursor(&self) -> Option<Cursor> {
        let s = &self.s;
        let row = s.at.row + s.back;
        (s.cursor_visible && row < s.rows).then_some(Cursor { row, col: s.at.col, shape: s.shape, blink: s.blink })
    }

    /// Copy row `y` of the view.
    pub fn row(&self, y: usize, out: &mut Row) {
        if y < self.s.rows {
            self.s.export(self.s.history.rows() + y - self.s.back, out);
        } else {
            out.clear();
        }
    }

    /// Rows the view is scrolled back, and how many it could be.
    pub fn view(&self) -> (usize, usize) {
        (self.s.back, if self.s.alt { 0 } else { self.s.history.rows() })
    }

    /// Scroll the view: `rows` back (positive) or towards the end (negative).
    /// New output leaves a scrolled view where it is.
    pub fn scroll_view(&mut self, rows: isize) {
        let (back, most) = self.view();
        self.set_view(back.saturating_add_signed(rows).min(most));
    }

    /// Return the view to the live screen. To be called for every key.
    pub fn view_end(&mut self) {
        self.set_view(0);
    }

    fn set_view(&mut self, back: usize) {
        if back != self.s.back {
            self.s.back = back;
            self.s.damage = Rows::ALL;
        }
    }

    /// Bytes of the scrollback in use.
    pub fn history_bytes(&self) -> usize {
        self.s.history.used()
    }

    /// The memory of the scrollback, for something else while the terminal is not in use. Only between
    /// [`Self::wipe`] and the next byte that is fed; whoever borrows it overwrites it in the end, or
    /// has it wiped.
    pub fn lend_history(&mut self) -> &mut [u8] {
        self.s.history.lend()
    }

    /// The same, to read what was put there.
    pub fn lent_history(&self) -> &[u8] {
        self.s.history.lent()
    }

    /// Forget the scrollback.
    pub fn clear_history(&mut self) {
        self.s.clear_history();
    }

    /// Forget everything, as if nothing had ever come from the other side.
    /// Nothing of it is left in the memory either.
    pub fn wipe(&mut self) {
        (self.parser, self.cut, self.cut_len) = (Parser::new_with_size(), [0; 4], 0);
        let s = &mut self.s;
        s.full_reset();
        s.cells.fill(Cell::BLANK);
        s.table.fill(Marked::FREE);
        s.clear_history();
        s.history.wipe();
        (s.title, s.saved_title, s.replies, s.request) = (Text::EMPTY, Text::EMPTY, Text::EMPTY, None);
        s.events = Events::default();
    }
}

/// Bytes of a character by its first byte.
fn utf8_len(first: u8) -> usize {
    match first {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => 1,
    }
}

/// Where the last character starts if it is not complete.
fn cut_at(bytes: &[u8]) -> Option<usize> {
    let tail = bytes.len() - bytes.len().min(3);
    let at = tail + bytes[tail..].iter().rposition(|b| !matches!(b, 0x80..=0xbf))?;
    (utf8_len(bytes[at]) > bytes.len() - at).then_some(at)
}

fn check(cells: &[Cell], cols: usize, rows: usize) -> Result<(), BadSize> {
    let fits = (MIN_SIZE..=MAX_COLS).contains(&cols) && (MIN_SIZE..=MAX_ROWS).contains(&rows);
    if fits && cells.len() >= cells_for(cols, rows) { Ok(()) } else { Err(BadSize) }
}

impl Screen<'_> {
    fn grid(&self) -> &Grid {
        &self.grids[self.alt as usize]
    }

    /// Copy a row; rows count from the oldest of the scrollback.
    pub fn export(&self, row: usize, out: &mut Row) {
        match row.checked_sub(self.history.rows()) {
            None => {
                self.history.read(row, out);
            }
            Some(y) if y < self.rows => self.grid().export(self.cells, self.table, y, out),
            Some(_) => out.clear(),
        }
    }

    /// Mark live rows `from..to` for drawing, and drop a selection of text
    /// that is about to change.
    fn touch(&mut self, from: usize, to: usize) {
        self.damage.0 |= Rows::range((from + self.back).min(MAX_ROWS), (to + self.back).min(MAX_ROWS)).0;
        if self.selection.is_some() {
            self.drop_selection(from, to);
        }
    }

    #[cold]
    fn drop_selection(&mut self, from: usize, to: usize) {
        let first = self.history.dropped() + self.history.rows() as u64;
        if self.selection.is_some_and(|s| s.overlaps(first + from as u64, first + to as u64)) {
            self.selection = None;
            self.damage = Rows::ALL;
        }
    }

    fn clear_history(&mut self) {
        self.history.clear();
        self.back = 0;
        self.selection = None;
        self.damage = Rows::ALL;
    }

    /// Something was done that takes as long as so many plain characters.
    fn spend(&mut self, work: usize) {
        self.spent = self.spent.saturating_add(work as u32);
    }

    /// The same for filling so many rows, which goes fast.
    fn spend_rows(&mut self, rows: usize) {
        self.spend(8 + rows.min(self.rows) * self.cols / 8);
    }

    // -- Writing

    fn write(&mut self, ch: char) {
        let Position { row, col, pending } = self.at;
        // Nearly all output is this simple.
        if matches!(ch, ' '..='~')
            && !(pending || self.insert || self.selection.is_some() || self.charsets.drawing[self.charsets.active])
            && col + 1 < self.cols
        {
            self.last_char = Some(ch);
            self.spend(1);
            self.set_cell(row, col, Cell::new(ch, self.style));
            self.damage.0 |= 1u64.checked_shl((row + self.back) as u32).unwrap_or(0);
            self.at.col = col + 1;
            return;
        }
        self.write_any(ch);
    }

    fn write_any(&mut self, ch: char) {
        let ch = if self.charsets.drawing[self.charsets.active] { drawing(ch) } else { ch };
        let wide = match ch {
            ' '..='~' => false,
            _ => match width(ch) {
                None => return,
                Some(0) => return self.add_mark(ch),
                Some(w) => w == 2,
            },
        };
        self.last_char = Some(ch);
        self.spend(2);
        let need = 1 + wide as usize;
        if self.at.pending || self.at.col + need > self.cols {
            if !self.autowrap {
                // Write over the last column again, but never cut a character in two.
                if wide {
                    return;
                }
            } else {
                if !self.at.pending {
                    // A wide character does not fit in the last column.
                    let at = self.at;
                    self.set_cell(at.row, at.col, self.erase);
                }
                let row = self.at.row;
                let scrolls = row == self.bottom;
                self.at.col = 0;
                self.line_feed();
                if self.at.row > 0 && (scrolls || self.at.row > row) {
                    let grid = &mut self.grids[self.alt as usize];
                    grid.set_wrapped(self.at.row - 1, true);
                }
            }
        }
        self.at.pending = false;
        let Position { row, col, .. } = self.at;
        if self.insert {
            self.insert_cells(need);
        }
        let cell = Cell::new(ch, self.style);
        if wide {
            self.set_cell(row, col, cell.wide());
            self.set_cell(row, col + 1, Cell::spacer(self.style));
        } else {
            self.set_cell(row, col, cell);
        }
        self.touch(row, row + 1);
        if col + need >= self.cols {
            self.at.col = self.cols - 1;
            self.at.pending = true;
        } else {
            self.at.col = col + need;
        }
    }

    /// Write a character many times.
    fn repeat(&mut self, ch: char, n: usize) {
        // More than a screen full makes no difference that anyone can see, nor
        // does more than a row if rows do not wrap.
        let need = usize::from(width(ch).unwrap_or(1).max(1));
        let mut n = n.min(self.cols / need * if self.autowrap { self.rows } else { 1 });
        while n > 0 {
            let room = if self.at.pending { 0 } else { (self.cols - self.at.col) / need };
            let k = if self.insert { room.min(n) } else { n };
            if k < 2 {
                self.write(ch);
                n -= 1;
                continue;
            }
            // Room for all of them at once: moving the rest of the row for each
            // would take a hundred times as long.
            let insert = core::mem::take(&mut self.insert);
            if insert {
                self.insert_cells(k * need);
            }
            (0..k).for_each(|_| self.write(ch));
            self.insert = insert;
            n -= k;
        }
    }

    /// Store a cell; a wide character that loses a half goes away.
    fn set_cell(&mut self, row: usize, col: usize, cell: Cell) {
        let line = self.grids[self.alt as usize].row_mut(self.cells, row);
        let old = line[col];
        if old.is_half() {
            let other = if old.is_wide() { col + 1 } else { col.wrapping_sub(1) };
            if let Some(o) = line.get_mut(other)
                && o.is_half()
                && o.is_wide() != old.is_wide()
            {
                *o = o.half_blank();
            }
        }
        line[col] = cell;
    }

    /// Put a combining mark on the character before the cursor.
    fn add_mark(&mut self, mark: char) {
        let Position { row, mut col, pending } = self.at;
        if !pending {
            if col == 0 {
                return;
            }
            col -= 1;
        }
        let line = self.grid().row(self.cells, row);
        if line[col].is_spacer() && col > 0 {
            col -= 1;
        }
        let cell = line[col];
        let mut entry = match cell.mark_slot() {
            Some(s) => self.table.get(s).copied().unwrap_or(Marked::FREE),
            None => Marked { base: Some(cell.ch()), ..Marked::FREE },
        };
        let Some(free) = entry.marks.iter_mut().find(|m| m.is_none()) else { return };
        *free = Some(mark);
        if let Some(slot) = self.mark_slot(entry) {
            self.table[slot] = entry;
            self.grids[self.alt as usize].row_mut(self.cells, row)[col] = cell.with_slot(slot);
            self.touch(row, row + 1);
        }
    }

    /// A slot that holds `entry` or is free.
    fn mark_slot(&mut self, entry: Marked) -> Option<usize> {
        let find =
            |t: &[Marked]| t.iter().position(|m| *m == entry).or_else(|| t.iter().position(|m| m.base.is_none()));
        let (found, all) = (find(self.table), self.table.len());
        self.spend(all);
        if found.is_some() {
            return found;
        }
        if self.marks_rest > 0 {
            self.marks_rest -= 1;
            return None;
        }
        // All taken: look for those no screen shows any more.
        self.spend(self.cells.len());
        let mut used = [false; MARKS_MAX];
        for slot in self.cells.iter().filter_map(|c| c.mark_slot()) {
            if let Some(u) = used.get_mut(slot) {
                *u = true;
            }
        }
        let mut freed = 0;
        for (m, _) in self.table.iter_mut().zip(used).filter(|(_, u)| !u) {
            *m = Marked::FREE;
            freed += 1;
        }
        if freed * 8 < self.table.len() {
            // A search costs a pass over the screens: not for every mark.
            self.marks_rest = 1000;
        }
        find(self.table)
    }

    // -- Moving

    fn move_to(&mut self, row: usize, col: usize) {
        self.at = Position { row: row.min(self.rows - 1), col: col.min(self.cols - 1), pending: false };
    }

    /// Move to a row as the program counts them.
    fn move_to_row(&mut self, row: usize) {
        let row = if self.origin { (self.top + row).min(self.bottom) } else { row };
        self.move_to(row, self.at.col);
    }

    fn up(&mut self, n: usize) {
        let stop = if self.at.row >= self.top { self.top } else { 0 };
        self.move_to(self.at.row.saturating_sub(n).max(stop), self.at.col);
    }

    fn down(&mut self, n: usize) {
        let stop = if self.at.row <= self.bottom { self.bottom } else { self.rows - 1 };
        self.move_to((self.at.row + n).min(stop), self.at.col);
    }

    fn line_feed(&mut self) {
        self.at.pending = false;
        if self.at.row == self.bottom {
            self.scroll_up(self.top, 1);
        } else if self.at.row + 1 < self.rows {
            self.at.row += 1;
        }
    }

    fn reverse_line_feed(&mut self) {
        self.at.pending = false;
        if self.at.row == self.top {
            self.scroll_down(self.top, 1);
        } else {
            self.at.row = self.at.row.saturating_sub(1);
        }
    }

    /// Scroll from `top` to the end of the scroll region. Rows that leave
    /// the top of the main screen go to the scrollback.
    fn scroll_up(&mut self, top: usize, n: usize) {
        let n = n.min(self.bottom + 1 - top);
        self.spend_rows(n);
        if top == 0 && !self.alt {
            self.save_rows(n);
            if self.bottom + 1 < self.rows {
                self.touch(0, self.rows);
            }
        } else {
            self.touch(top, self.bottom + 1);
        }
        let erase = self.erase;
        let bottom = self.bottom;
        self.grids[self.alt as usize].scroll_up(self.cells, top, bottom, n, erase);
        if self.back == 0 {
            self.damage.0 |= Rows::range(top, bottom + 1).0;
        }
    }

    /// Append the first `n` rows of the main screen to the scrollback.
    fn save_rows(&mut self, n: usize) {
        let mut row = Row::new();
        for y in 0..n {
            self.grids[0].export(self.cells, self.table, y, &mut row);
            // They are packed letter by letter.
            self.spend(self.cols / 2 + 4 * row.len);
            if self.history.push(&row) && self.back > 0 {
                // The view stays on its text while that exists.
                self.back += 1;
                if self.back > self.history.rows() {
                    self.back = self.history.rows();
                    self.damage = Rows::ALL;
                }
            }
        }
        let first = self.history.dropped();
        if self.selection.is_some_and(|s| s.starts_before(first)) {
            self.selection = None;
            self.damage = Rows::ALL;
        }
    }

    /// Delete lines. Unlike scrolling this never fills the scrollback.
    fn delete_lines(&mut self, row: usize, n: usize) {
        self.touch(row, self.bottom + 1);
        self.spend_rows(n);
        let (erase, bottom) = (self.erase, self.bottom);
        self.grids[self.alt as usize].scroll_up(self.cells, row, bottom, n, erase);
    }

    fn scroll_down(&mut self, top: usize, n: usize) {
        self.touch(top, self.bottom + 1);
        self.spend_rows(n);
        let (erase, bottom) = (self.erase, self.bottom);
        self.grids[self.alt as usize].scroll_down(self.cells, top, bottom, n, erase);
    }

    // -- Editing

    /// Erase columns `from..to` of a row.
    fn erase_cells(&mut self, row: usize, from: usize, to: usize) {
        self.spend(self.cols);
        let to = to.min(self.cols);
        let grid = &mut self.grids[self.alt as usize];
        let line = grid.row_mut(self.cells, row);
        line[from.min(to)..to].fill(self.erase);
        mend(line);
        if to == self.cols {
            grid.set_wrapped(row, false);
            // What waited to go to the next row is gone.
            self.at.pending &= row != self.at.row;
        }
        self.touch(row, row + 1);
    }

    fn erase_rows(&mut self, from: usize, to: usize) {
        self.spend_rows(to.saturating_sub(from));
        for y in from..to {
            self.grids[self.alt as usize].clear(self.cells, y, self.erase);
        }
        self.touch(from, to);
    }

    fn erase_display(&mut self, what: u16) {
        let Position { row, col, .. } = self.at;
        match what {
            0 => {
                self.erase_cells(row, col, self.cols);
                self.erase_rows(row + 1, self.rows);
            }
            1 => {
                self.erase_rows(0, row);
                self.erase_cells(row, 0, col + 1);
            }
            2 => {
                if !self.alt {
                    // Keep what was on the screen, as a clear screen is often followed by regret.
                    let used = self.used_rows();
                    self.save_rows(used);
                }
                self.erase_rows(0, self.rows);
            }
            3 => self.clear_history(),
            _ => {}
        }
    }

    /// Rows of the main screen down to the last one that shows something.
    fn used_rows(&mut self) -> usize {
        self.spend(self.rows * self.cols / 4);
        let blank = |y: &usize| self.grids[0].row(self.cells, *y).iter().all(|c| *c == Cell::BLANK);
        self.rows - (0..self.rows).rev().take_while(blank).count()
    }

    fn insert_cells(&mut self, n: usize) {
        self.spend(self.cols);
        let Position { row, col, .. } = self.at;
        let n = n.min(self.cols - col);
        let line = self.grids[self.alt as usize].row_mut(self.cells, row);
        line.copy_within(col..line.len() - n, col + n);
        line[col..col + n].fill(self.erase);
        mend(line);
        self.at.pending = false;
        self.touch(row, row + 1);
    }

    fn delete_cells(&mut self, n: usize) {
        self.spend(self.cols);
        let Position { row, col, .. } = self.at;
        let n = n.min(self.cols - col);
        let grid = &mut self.grids[self.alt as usize];
        let line = grid.row_mut(self.cells, row);
        line.copy_within(col + n.., col);
        let end = line.len() - n;
        line[end..].fill(self.erase);
        mend(line);
        grid.set_wrapped(row, false);
        self.at.pending = false;
        self.touch(row, row + 1);
    }

    // -- Tabs

    fn reset_tabs(&mut self) {
        self.tabs = [0; _];
        for col in (0..MAX_COLS).step_by(8) {
            self.set_tab(col, true);
        }
    }

    fn set_tab(&mut self, col: usize, on: bool) {
        let bit = 1 << (col % 32);
        let word = &mut self.tabs[col / 32];
        *word = if on { *word | bit } else { *word & !bit };
    }

    fn is_tab(&self, col: usize) -> bool {
        self.tabs[col / 32] >> (col % 32) & 1 != 0
    }

    fn tab(&mut self, n: usize) {
        for _ in 0..n {
            if self.at.col + 1 >= self.cols {
                break;
            }
            self.spend(8);
            let next = (self.at.col + 1..self.cols).find(|&c| self.is_tab(c));
            self.at.col = next.unwrap_or(self.cols - 1);
        }
        self.at.pending = false;
    }

    fn back_tab(&mut self, n: usize) {
        for _ in 0..n {
            if self.at.col == 0 {
                break;
            }
            self.spend(8);
            self.at.col = (0..self.at.col).rev().find(|&c| self.is_tab(c)).unwrap_or(0);
        }
        self.at.pending = false;
    }

    // -- State

    fn save_cursor(&mut self) {
        self.saved[self.alt as usize] =
            Saved { at: self.at, pen: self.pen, charsets: self.charsets, origin: self.origin };
    }

    fn restore_cursor(&mut self) {
        let s = self.saved[self.alt as usize];
        (self.pen, self.charsets, self.origin) = (s.pen, s.charsets, s.origin);
        self.move_to(s.at.row, s.at.col);
        self.at.pending = s.at.pending && self.at.col == self.cols - 1;
        self.pen_changed();
    }

    fn pen_changed(&mut self) {
        self.style = self.pen.style();
        self.erase = Cell::blank(self.pen.erase_style());
    }

    fn show_alternate(&mut self, on: bool) {
        if on != self.alt {
            self.alt = on;
            self.back = 0;
            self.selection = None;
            self.damage = Rows::ALL;
        }
    }

    /// Back to the state at the start, except for the text.
    fn soft_reset(&mut self) {
        (self.top, self.bottom) = (0, self.rows - 1);
        self.pen = Pen::default();
        self.pen_changed();
        self.charsets = Charsets::default();
        self.saved[self.alt as usize] = Saved::default();
        (self.insert, self.origin, self.autowrap) = (false, false, true);
        self.cursor_visible = true;
        self.sync = false;
        (self.keys.app_cursor, self.keys.app_keypad) = (false, false);
        self.at.pending = false;
    }

    fn full_reset(&mut self) {
        self.show_alternate(false);
        self.soft_reset();
        self.saved = [Saved::default(); 2];
        self.keys = KeyModes::default();
        (self.shape, self.blink) = (CursorShape::Block, false);
        self.set_reverse(false);
        self.reset_tabs();
        self.last_char = None;
        self.erase_display(2);
        self.move_to(0, 0);
    }

    fn set_reverse(&mut self, on: bool) {
        if on != self.reverse {
            self.reverse = on;
            self.damage = Rows::ALL;
        }
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        self.selection = None;
        self.back = 0;
        self.damage = Rows::ALL;

        // The cursor of the main screen moves with its text.
        let main = if self.alt { self.saved[0].at } else { self.at };
        let used = self.used_rows().max(main.row + 1);
        let was_full = used == self.rows;
        let mut row = Row::new();
        for y in 0..used {
            self.grids[0].export(self.cells, self.table, y, &mut row);
            self.history.push(&row);
        }
        // A cursor waiting at the end of the row stands behind its last character.
        let col = main.col + main.pending as usize;
        let mut marks = [Anchor { row: used - 1 - main.row, col }, Anchor { row: used - 1, col: 0 }];
        if cols != self.cols {
            self.history.rewrap(cols, &mut marks);
        } else {
            let newest = self.history.rows().saturating_sub(1);
            marks.iter_mut().for_each(|m| m.row = newest.saturating_sub(m.row));
        }
        let [cursor, first] = marks;

        // The alternate screen starts the cell memory, so it can move in place.
        self.grids[1].crop(self.cells, cols, rows);
        self.grids[0] = Grid::new(cols * rows, cols, rows);
        self.cells[cols * rows..].fill(Cell::BLANK);
        (self.cols, self.rows) = (cols, rows);

        // Which rows of the scrollback become the screen again.
        let total = self.history.rows();
        let own = total - first.row.min(total);
        let start = if own >= rows {
            // Prefer the end, but never lose the cursor.
            (total - rows).min(cursor.row)
        } else if was_full {
            // The screen was full, so fill it again.
            total.saturating_sub(rows)
        } else {
            first.row.min(total)
        };
        while self.history.rows() > start {
            let y = self.history.rows() - 1 - start;
            self.history.pop(&mut row);
            if y < rows {
                self.import(y, &row);
            }
        }
        let mut at = Position { row: cursor.row.saturating_sub(start), col: cursor.col, pending: false };
        if at.col >= cols {
            // Right behind a full row the next character goes to a new one.
            at = Position { col: cols - 1, pending: at.col == cols, ..at };
        }
        at.row = at.row.min(rows - 1);

        for s in &mut self.saved {
            s.at = Position { row: s.at.row.min(rows - 1), col: s.at.col.min(cols - 1), pending: false };
        }
        if self.alt {
            self.saved[0].at = at;
            self.at = Position { row: self.at.row.min(rows - 1), col: self.at.col.min(cols - 1), pending: false };
        } else {
            self.at = at;
        }
        (self.top, self.bottom) = (0, rows - 1);
    }

    /// Write a row that came from the scrollback to the main screen.
    fn import(&mut self, y: usize, row: &Row) {
        let line = self.grids[0].row_mut(self.cells, y);
        let n = row.len.min(line.len());
        line[..n].copy_from_slice(&row.cells[..n]);
        self.grids[0].set_wrapped(y, row.wrapped);
        if !row.has_marks() {
            return;
        }
        for x in 0..n {
            let mut entry = Marked { base: Some(row.cells[x].ch()), ..Marked::FREE };
            entry.marks.iter_mut().zip(row.marks(x)).for_each(|(e, m)| *e = Some(m));
            if entry.marks[0].is_some()
                && let Some(slot) = self.mark_slot(entry)
            {
                self.table[slot] = entry;
                self.grids[0].row_mut(self.cells, y)[x] = row.cells[x].with_slot(slot);
            }
        }
    }

    // -- Requests

    fn reply(&mut self, args: fmt::Arguments) {
        let before = self.replies.len;
        if self.replies.write_fmt(args).is_err() {
            self.replies.len = before;
        }
    }

    fn mode(&mut self, private: bool, mode: u16, on: bool) {
        match (private, mode) {
            (false, 4) => self.insert = on,
            (false, 20) => self.keys.newline = on,
            (true, 1) => self.keys.app_cursor = on,
            (true, 5) => self.set_reverse(on),
            (true, 6) => {
                self.origin = on;
                self.move_to(if on { self.top } else { 0 }, 0);
            }
            (true, 7) => self.autowrap = on,
            (true, 12) => self.blink = on,
            (true, 25) => self.cursor_visible = on,
            (true, 47) => self.show_alternate(on),
            (true, 66) => self.keys.app_keypad = on,
            (true, 1004) => self.keys.focus_reports = on,
            (true, 1047) => {
                if !on && self.alt {
                    self.erase_rows(0, self.rows);
                }
                self.show_alternate(on);
            }
            (true, 1048) if on => self.save_cursor(),
            (true, 1048) => self.restore_cursor(),
            (true, 1049) => {
                if on && !self.alt {
                    self.save_cursor();
                    self.show_alternate(true);
                    self.erase_rows(0, self.rows);
                } else if !on && self.alt {
                    self.show_alternate(false);
                    self.restore_cursor();
                }
            }
            (true, 2004) => self.keys.bracketed_paste = on,
            (true, 2026) => self.sync = on,
            _ => {}
        }
    }

    /// State of a mode for DECRQM: 0 unknown, 1 set, 2 reset.
    fn mode_state(&self, private: bool, mode: u16) -> u8 {
        let on = match (private, mode) {
            (false, 4) => self.insert,
            (false, 20) => self.keys.newline,
            (true, 1) => self.keys.app_cursor,
            (true, 5) => self.reverse,
            (true, 6) => self.origin,
            (true, 7) => self.autowrap,
            (true, 12) => self.blink,
            (true, 25) => self.cursor_visible,
            (true, 47 | 1047 | 1049) => self.alt,
            (true, 66) => self.keys.app_keypad,
            (true, 1004) => self.keys.focus_reports,
            (true, 2004) => self.keys.bracketed_paste,
            (true, 2026) => self.sync,
            _ => return 0,
        };
        if on { 1 } else { 2 }
    }

    fn graphics(&mut self, params: &Params) {
        let mut it = params.iter();
        let pen = &mut self.pen;
        if params.is_empty() {
            *pen = Pen::default();
        }
        while let Some(p) = it.next() {
            let a = &mut pen.attrs;
            match p[0] {
                0 => *pen = Pen::default(),
                1 => a.set(Style::BOLD, true),
                2 => a.set(Style::DIM, true),
                3 => a.set(Style::ITALIC, true),
                4 => a.set(Style::UNDERLINE, p.get(1) != Some(&0)),
                5 | 6 => pen.blink = true,
                7 => a.set(Style::INVERSE, true),
                8 => a.set(Style::HIDDEN, true),
                9 => a.set(Style::STRIKE, true),
                21 => a.set(Style::UNDERLINE, true),
                22 => a.set(Style::BOLD | Style::DIM, false),
                23 => a.set(Style::ITALIC, false),
                24 => a.set(Style::UNDERLINE, false),
                25 => pen.blink = false,
                27 => a.set(Style::INVERSE, false),
                28 => a.set(Style::HIDDEN, false),
                29 => a.set(Style::STRIKE, false),
                n @ 30..=37 => pen.fg = Color::Index(n as u8 - 30),
                n @ 40..=47 => pen.bg = Color::Index(n as u8 - 40),
                n @ 90..=97 => pen.fg = Color::Index(n as u8 - 82),
                n @ 100..=107 => pen.bg = Color::Index(n as u8 - 92),
                39 => pen.fg = Color::Default,
                49 => pen.bg = Color::Default,
                n @ (38 | 48 | 58) => {
                    let color = extended_color(p, &mut it);
                    match (n, color) {
                        (38, Some(c)) => pen.fg = c,
                        (48, Some(c)) => pen.bg = c,
                        // 58 colours the underline.
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        self.pen_changed();
    }

    fn report_window(&mut self, what: u16) {
        let (cols, rows) = (self.cols, self.rows);
        match what {
            18 => self.reply(format_args!("\x1b[8;{rows};{cols}t")),
            22 => self.saved_title = self.title,
            23 => {
                self.title = self.saved_title;
                self.events.title = true;
            }
            _ => {}
        }
    }

    fn set_title(&mut self, parts: &[&[u8]]) {
        let mut title = Text::EMPTY;
        // Ends early when the title is full.
        let _ = write_title(&mut title, parts);
        self.title = title;
        self.events.title = true;
    }
}

fn write_title(out: &mut impl Write, parts: &[&[u8]]) -> fmt::Result {
    for (i, part) in parts.iter().enumerate() {
        // The title may contain semicolons.
        if i > 0 {
            out.write_char(';')?;
        }
        for chunk in part.utf8_chunks() {
            chunk.valid().chars().filter(|&c| width(c).is_some()).try_for_each(|c| out.write_char(c))?;
        }
    }
    Ok(())
}

/// The colour after 38 or 48, in either of the two notations.
fn extended_color<'p>(p: &[u16], rest: &mut impl Iterator<Item = &'p [u16]>) -> Option<Color> {
    let byte = |v: u16| v.min(255) as u8;
    match *p {
        [_, 5, n, ..] => Some(Color::Index(byte(n))),
        [_, 2, r, g, b] | [_, 2, _, r, g, b, ..] => Some(Color::Rgb(byte(r), byte(g), byte(b))),
        [_] => {
            let mut next = || rest.next().map(|p| p[0]);
            match next()? {
                5 => Some(Color::Index(byte(next()?))),
                2 => Some(Color::Rgb(byte(next()?), byte(next()?), byte(next()?))),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The DEC line drawing set.
fn drawing(ch: char) -> char {
    const SET: [char; 31] = [
        '◆', '▒', '␉', '␌', '␍', '␊', '°', '±', '␤', '␋', '┘', '┐', '┌', '└', '┼', '⎺', '⎻', '─', '⎼', '⎽', '├', '┤',
        '┴', '┬', '│', '≤', '≥', 'π', '≠', '£', '·',
    ];
    match ch {
        '_' => ' ',
        '`'..='~' => SET[ch as usize - '`' as usize],
        _ => ch,
    }
}

impl Perform for Screen<'_> {
    fn terminated(&self) -> bool {
        self.spent >= self.limit
    }

    fn print(&mut self, c: char) {
        self.write(c);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            0x07 => self.events.bell = true,
            0x08 => self.move_to(self.at.row, self.at.col.saturating_sub(1)),
            0x09 => self.tab(1),
            0x0a..=0x0c => {
                self.line_feed();
                if self.keys.newline {
                    self.at.col = 0;
                }
            }
            0x0d => self.move_to(self.at.row, 0),
            0x0e => self.charsets.active = 1,
            0x0f => self.charsets.active = 0,
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: char) {
        self.spend(8);
        if ignore {
            return;
        }
        let mut it = params.iter().map(|p| p[0]);
        let first = it.next().unwrap_or(0);
        let second = it.next().unwrap_or(0);
        // Most counts mean 1 when they are missing or 0.
        let n = first.max(1) as usize;
        match (intermediates, action) {
            ([], '@') => self.insert_cells(n),
            ([], 'A') => self.up(n),
            ([], 'B' | 'e') => self.down(n),
            ([], 'C' | 'a') => self.move_to(self.at.row, self.at.col + n),
            ([], 'D') => self.move_to(self.at.row, self.at.col.saturating_sub(n)),
            ([], 'E') => {
                self.down(n);
                self.at.col = 0;
            }
            ([], 'F') => {
                self.up(n);
                self.at.col = 0;
            }
            ([], 'G' | '`') => self.move_to(self.at.row, n - 1),
            ([], 'H' | 'f') => {
                self.move_to_row(n - 1);
                self.move_to(self.at.row, second.max(1) as usize - 1);
            }
            ([], 'I') => self.tab(n),
            ([] | [b'?'], 'J') => self.erase_display(first),
            ([] | [b'?'], 'K') => {
                let Position { row, col, .. } = self.at;
                match first {
                    0 => self.erase_cells(row, col, self.cols),
                    1 => self.erase_cells(row, 0, col + 1),
                    2 => self.erase_cells(row, 0, self.cols),
                    _ => {}
                }
            }
            ([], 'L' | 'M') => {
                let row = self.at.row;
                if (self.top..=self.bottom).contains(&row) {
                    if action == 'L' {
                        self.scroll_down(row, n);
                    } else {
                        self.delete_lines(row, n);
                    }
                    self.move_to(row, 0);
                }
            }
            ([], 'P') => self.delete_cells(n),
            ([], 'S') => self.scroll_up(self.top, n),
            // With more parameters this is mouse tracking.
            ([], 'T') if params.len() <= 1 => self.scroll_down(self.top, n),
            ([], 'X') => {
                let Position { row, col, .. } = self.at;
                self.erase_cells(row, col, col + n);
            }
            ([], 'Z') => self.back_tab(n),
            ([], 'b') => {
                if let Some(c) = self.last_char {
                    let charsets = core::mem::take(&mut self.charsets);
                    self.repeat(c, n);
                    self.charsets = charsets;
                }
            }
            // A VT220 with colours.
            ([], 'c') if first == 0 => self.reply(format_args!("\x1b[?62;22c")),
            ([b'>'], 'c') if first == 0 => self.reply(format_args!("\x1b[>1;10;0c")),
            ([], 'd') => self.move_to_row(n - 1),
            ([], 'g') => match first {
                0 => self.set_tab(self.at.col, false),
                3 => self.tabs = [0; _],
                _ => {}
            },
            ([], 'h' | 'l') => params.iter().for_each(|p| self.mode(false, p[0], action == 'h')),
            ([b'?'], 'h' | 'l') => params.iter().for_each(|p| self.mode(true, p[0], action == 'h')),
            ([], 'm') => self.graphics(params),
            ([] | [b'?'], 'n') => match first {
                5 if intermediates.is_empty() => self.reply(format_args!("\x1b[0n")),
                6 => {
                    let row = self.at.row - if self.origin { self.top.min(self.at.row) } else { 0 };
                    let mark = if intermediates.is_empty() { "" } else { "?" };
                    self.reply(format_args!("\x1b[{mark}{};{}R", row + 1, self.at.col + 1));
                }
                _ => {}
            },
            ([b'!'], 'p') => self.soft_reset(),
            ([b'$'], 'p') => self.reply(format_args!("\x1b[{first};{}$y", self.mode_state(false, first))),
            ([b'?', b'$'], 'p') => self.reply(format_args!("\x1b[?{first};{}$y", self.mode_state(true, first))),
            ([b'>'], 'q') if first == 0 => {
                self.reply(format_args!("\x1bP>|HandOS({})\x1b\\", env!("CARGO_PKG_VERSION")));
            }
            ([b' '], 'q') => {
                (self.shape, self.blink) = match first {
                    0 | 2 => (CursorShape::Block, false),
                    1 => (CursorShape::Block, true),
                    3 => (CursorShape::Underline, true),
                    4 => (CursorShape::Underline, false),
                    5 => (CursorShape::Bar, true),
                    6 => (CursorShape::Bar, false),
                    _ => return,
                }
            }
            ([], 'r') => {
                let top = n - 1;
                let bottom = if second == 0 { self.rows } else { (second as usize).min(self.rows) } - 1;
                if top < bottom {
                    (self.top, self.bottom) = (top, bottom);
                    self.move_to(if self.origin { top } else { 0 }, 0);
                }
            }
            ([], 's') if params.len() <= 1 && first == 0 => self.save_cursor(),
            ([], 't') => self.report_window(first),
            ([], 'u') => self.restore_cursor(),
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, byte: u8) {
        if ignore {
            return;
        }
        match (intermediates, byte) {
            ([], b'7') => self.save_cursor(),
            ([], b'8') => self.restore_cursor(),
            ([], b'=') => self.keys.app_keypad = true,
            ([], b'>') => self.keys.app_keypad = false,
            ([], b'D') => self.line_feed(),
            ([], b'E') => {
                self.line_feed();
                self.at.col = 0;
            }
            ([], b'H') => self.set_tab(self.at.col, true),
            ([], b'M') => self.reverse_line_feed(),
            ([], b'c') => self.full_reset(),
            ([b'('], _) => self.charsets.drawing[0] = byte == b'0',
            ([b')'], _) => self.charsets.drawing[1] = byte == b'0',
            ([b'#'], b'8') => {
                // A screen full of E, to adjust the picture tube.
                (self.top, self.bottom) = (0, self.rows - 1);
                self.move_to(0, 0);
                self.spend_rows(self.rows);
                for y in 0..self.rows {
                    let grid = &mut self.grids[self.alt as usize];
                    grid.clear(self.cells, y, Cell::new('E', Style::PLAIN));
                }
                self.touch(0, self.rows);
            }
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], bell: bool) {
        let end = if bell { "\x07" } else { "\x1b\\" };
        match params {
            [b"0" | b"2", title @ ..] => self.set_title(title),
            // Programs choose their colours by these: the panel is black on white.
            [b"10", b"?", ..] => self.reply(format_args!("\x1b]10;rgb:0000/0000/0000{end}")),
            [b"11", b"?", ..] => self.reply(format_args!("\x1b]11;rgb:ffff/ffff/ffff{end}")),
            _ => {}
        }
    }

    fn hook(&mut self, _: &Params, intermediates: &[u8], ignore: bool, action: char) {
        self.request = (!ignore && intermediates == b"$" && action == 'q').then_some(Text::EMPTY);
    }

    fn put(&mut self, byte: u8) {
        if let Some(r) = &mut self.request
            && (!byte.is_ascii() || r.write_char(byte as char).is_err())
        {
            self.request = None;
            self.reply(format_args!("\x1bP0$r\x1b\\"));
        }
    }

    fn unhook(&mut self) {
        // DECRQSS: the present setting, as the sequence that would make it.
        let Some(r) = self.request.take() else { return };
        match r.as_str() {
            "r" => self.reply(format_args!("\x1bP1$r{};{}r\x1b\\", self.top + 1, self.bottom + 1)),
            " q" => {
                let shape = match self.shape {
                    CursorShape::Block => 2,
                    CursorShape::Underline => 4,
                    CursorShape::Bar => 6,
                };
                self.reply(format_args!("\x1bP1$r{} q\x1b\\", shape - self.blink as u8));
            }
            _ => self.reply(format_args!("\x1bP0$r\x1b\\")),
        }
    }
}

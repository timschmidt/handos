//! The four-byte cell of the live screens, and the row that is handed out.

use core::ops::{BitOr, BitOrAssign};

use crate::width::width;

/// Most columns a terminal can have.
pub const MAX_COLS: usize = 132;
/// Most rows a terminal can have.
pub const MAX_ROWS: usize = 64;
/// Combining marks kept in one row; more are dropped.
pub const ROW_MARKS: usize = 64;

/// How a cell looks. Colours are already resolved into this, see
/// [`color`](crate::color).
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Style(pub(crate) u8);

impl Style {
    pub const PLAIN: Style = Style(0);
    pub const BOLD: Style = Style(1);
    pub const DIM: Style = Style(2);
    pub const UNDERLINE: Style = Style(4);
    /// Paper on ink instead of ink on paper.
    pub const INVERSE: Style = Style(8);
    pub const ITALIC: Style = Style(16);
    pub const STRIKE: Style = Style(32);
    pub const HIDDEN: Style = Style(64);

    pub fn has(self, other: Style) -> bool {
        self.0 & other.0 != 0
    }

    pub(crate) fn set(&mut self, other: Style, on: bool) {
        self.0 = if on { self.0 | other.0 } else { self.0 & !other.0 };
    }

    /// The bits, for tests and storage.
    pub fn bits(self) -> u8 {
        self.0
    }
}

impl BitOr for Style {
    type Output = Style;
    fn bitor(self, o: Style) -> Style {
        Style(self.0 | o.0)
    }
}

impl BitOrAssign for Style {
    fn bitor_assign(&mut self, o: Style) {
        self.0 |= o.0;
    }
}

const CODE: u32 = 0x1f_ffff;
const STYLE_SHIFT: u32 = 21;
const WIDE: u32 = 1 << 28;
const SPACER: u32 = 1 << 29;
/// Codes from here on are slots of the mark table, not characters.
const MARKED: u32 = 0x11_0000;

/// One position on a live screen: 21 bits of character, 7 of style, 2 for wide
/// characters. All zero is a position nothing was written to.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
#[repr(transparent)]
pub struct Cell(u32);

impl Cell {
    pub const BLANK: Cell = Cell(0);

    pub(crate) fn new(ch: char, style: Style) -> Cell {
        Cell(ch as u32 | (style.0 as u32) << STYLE_SHIFT)
    }

    pub(crate) fn blank(style: Style) -> Cell {
        Cell((style.0 as u32) << STYLE_SHIFT)
    }

    pub(crate) fn wide(self) -> Cell {
        Cell(self.0 | WIDE)
    }

    /// The right half of a wide character.
    pub(crate) fn spacer(style: Style) -> Cell {
        Cell((style.0 as u32) << STYLE_SHIFT | SPACER)
    }

    /// What stays of half a character: its background.
    pub(crate) fn half_blank(self) -> Cell {
        Cell(self.0 & (Style::INVERSE.0 as u32) << STYLE_SHIFT)
    }

    /// The character, or a space where nothing was written.
    pub fn ch(self) -> char {
        self.written().unwrap_or(' ')
    }

    /// The character if one was written here.
    pub fn written(self) -> Option<char> {
        match self.0 & CODE {
            0 => None,
            c => char::from_u32(c),
        }
    }

    pub fn style(self) -> Style {
        Style((self.0 >> STYLE_SHIFT) as u8 & 0x7f)
    }

    /// Left half of a character two columns wide.
    pub fn is_wide(self) -> bool {
        self.0 & WIDE != 0
    }

    /// Right half of a character two columns wide.
    pub fn is_spacer(self) -> bool {
        self.0 & SPACER != 0
    }

    pub(crate) fn is_half(self) -> bool {
        self.0 & (WIDE | SPACER) != 0
    }

    pub(crate) fn is_marked(self) -> bool {
        self.0 & CODE >= MARKED
    }

    pub(crate) fn mark_slot(self) -> Option<usize> {
        (self.0 & CODE).checked_sub(MARKED).map(|s| s as usize)
    }

    pub(crate) fn with_slot(self, slot: usize) -> Cell {
        Cell(self.0 & !CODE | (MARKED + slot as u32) & CODE)
    }

    pub(crate) fn with_char(self, ch: char) -> Cell {
        Cell(self.0 & !CODE | ch as u32)
    }
}

/// A base character with its combining marks. Lives in the caller's memory;
/// the screens refer to it by number.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Marked {
    /// `None` is a free slot.
    pub(crate) base: Option<char>,
    pub(crate) marks: [Option<char>; Marked::MARKS],
}

impl Marked {
    /// Marks kept on one character; more are dropped.
    pub const MARKS: usize = 3;
    pub const FREE: Marked = Marked { base: None, marks: [None; Self::MARKS] };
}

/// One row as shown: from the live screen or from the scrollback.
#[derive(Clone)]
pub struct Row {
    pub(crate) cells: [Cell; MAX_COLS],
    pub(crate) len: usize,
    marks: [(u8, char); ROW_MARKS],
    marks_len: usize,
    pub(crate) wrapped: bool,
}

impl Default for Row {
    fn default() -> Self {
        Self::new()
    }
}

impl Row {
    pub const fn new() -> Row {
        Row { cells: [Cell::BLANK; MAX_COLS], len: 0, marks: [(0, ' '); ROW_MARKS], marks_len: 0, wrapped: false }
    }

    /// The cells. Positions right of them are blank.
    pub fn cells(&self) -> &[Cell] {
        &self.cells[..self.len]
    }

    /// The line goes on in the next row.
    pub fn wrapped(&self) -> bool {
        self.wrapped
    }

    /// Combining marks on the character in `col`, in writing order.
    pub fn marks(&self, col: usize) -> impl Iterator<Item = char> + '_ {
        self.marks[..self.marks_len].iter().filter(move |m| m.0 as usize == col).map(|m| m.1)
    }

    /// Append a character of any width in a style, for a
    /// [`Grid`](crate::Grid) of one's own. Combining marks go to the
    /// character before. False if the row has no space left for it.
    pub fn add(&mut self, ch: char, style: Style) -> bool {
        match width(ch) {
            Some(0) => match self.len.checked_sub(1) {
                Some(last) => {
                    let col = if self.cells[last].is_spacer() { last - 1 } else { last };
                    self.push_mark(col, ch);
                }
                None => return self.add(' ', style) && self.add(ch, style),
            },
            Some(2) if self.len + 2 <= MAX_COLS => {
                self.push(Cell::new(ch, style).wide());
                self.push(Cell::spacer(style));
            }
            Some(1) if self.len < MAX_COLS => self.push(Cell::new(ch, style)),
            _ => return false,
        }
        true
    }

    pub fn has_marks(&self) -> bool {
        self.marks_len > 0
    }

    pub fn clear(&mut self) {
        self.len = 0;
        self.marks_len = 0;
        self.wrapped = false;
    }

    /// Take over whole cells, none with marks.
    pub(crate) fn set(&mut self, cells: &[Cell]) {
        self.len = cells.len().min(MAX_COLS);
        self.cells[..self.len].copy_from_slice(&cells[..self.len]);
    }

    /// Append a cell. The caller keeps `len` below [`MAX_COLS`].
    pub(crate) fn push(&mut self, cell: Cell) {
        if self.len < MAX_COLS {
            self.cells[self.len] = cell;
            self.len += 1;
        }
    }

    pub(crate) fn push_mark(&mut self, col: usize, mark: char) {
        if self.marks_len < ROW_MARKS {
            self.marks[self.marks_len] = (col as u8, mark);
            self.marks_len += 1;
        }
    }

    /// Drop positions at the end that show nothing.
    pub(crate) fn trim(&mut self) {
        while self.len > 0 && self.cells[self.len - 1] == Cell::BLANK {
            self.len -= 1;
        }
    }
}

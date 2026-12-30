//! Selecting text on the screen and in the scrollback.

use core::fmt;

use crate::cell::{Cell, Row};
use crate::term::{Rows, Terminal};

/// A position; rows are numbered from the start of the session, so they keep
/// their number while the text scrolls.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) struct Point {
    row: u64,
    col: usize,
}

/// What a selection grows by.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    Cell,
    /// A run of anything but blanks, brackets and quotes, so that paths and
    /// addresses are one word. Words go on over wrapped rows.
    Word,
    /// A whole line with all rows it is wrapped over.
    Line,
}

/// Both ends are included.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Selection {
    unit: Unit,
    origin: (Point, Point),
    start: Point,
    end: Point,
}

impl Selection {
    pub fn overlaps(&self, from: u64, to: u64) -> bool {
        self.start.row < to && self.end.row >= from
    }

    pub fn starts_before(&self, row: u64) -> bool {
        self.start.row < row
    }
}

/// Rows a word may reach over, each way.
const WORD_ROWS: u64 = 16;

impl Terminal<'_> {
    /// Start a selection at a place in the view.
    pub fn select(&mut self, y: usize, col: usize, unit: Unit) {
        let origin = self.expand(self.point(y, col), unit);
        self.s.selection = Some(Selection { unit, origin, start: origin.0, end: origin.1 });
        self.damage_all();
    }

    /// Move the free end of the selection to a place in the view.
    pub fn select_to(&mut self, y: usize, col: usize) {
        let Some(old) = self.s.selection else { return };
        let (from, to) = self.expand(self.point(y, col), old.unit);
        self.s.selection = Some(Selection { start: from.min(old.origin.0), end: to.max(old.origin.1), ..old });
        self.damage_all();
    }

    pub fn clear_selection(&mut self) {
        if self.s.selection.take().is_some() {
            self.damage_all();
        }
    }

    pub fn has_selection(&self) -> bool {
        self.s.selection.is_some()
    }

    /// Selected columns `from..to` of row `y` of the view.
    pub fn selected_cols(&self, y: usize) -> Option<(usize, usize)> {
        let s = self.s.selection.as_ref()?;
        let row = self.point(y, 0).row;
        if !(s.start.row..=s.end.row).contains(&row) {
            return None;
        }
        let from = if row == s.start.row { s.start.col } else { 0 };
        let to = if row == s.end.row { s.end.col + 1 } else { self.s.cols };
        Some((from, to))
    }

    /// Write out the selected text. Wrapped rows are joined; blanks at the end
    /// of a line are left out.
    pub fn copy_selection(&self, out: &mut impl fmt::Write) -> fmt::Result {
        let Some(s) = self.s.selection else { return Ok(()) };
        let mut row = Row::new();
        for r in s.start.row..=s.end.row {
            self.read(r, &mut row);
            let from = if r == s.start.row { s.start.col } else { 0 };
            let to = if r == s.end.row { s.end.col + 1 } else { self.s.cols };
            let mut to = to.min(row.cells().len());
            if !row.wrapped() || to < row.cells().len() {
                while to > from && row.cells()[to - 1].ch() == ' ' && !row.cells()[to - 1].is_spacer() {
                    to -= 1;
                }
            }
            for x in from..to {
                if !row.cells()[x].is_spacer() {
                    out.write_char(row.cells()[x].ch())?;
                    row.marks(x).try_for_each(|m| out.write_char(m))?;
                }
            }
            if r != s.end.row && !row.wrapped() {
                out.write_char('\n')?;
            }
        }
        Ok(())
    }

    /// Rows of the view that show a part of the selection.
    pub fn selected_rows(&self) -> Rows {
        let mut rows = Rows::NONE;
        (0..self.s.rows).filter(|&y| self.selected_cols(y).is_some()).for_each(|y| rows.insert(y));
        rows
    }

    fn first_row(&self) -> u64 {
        self.s.history.dropped()
    }

    fn last_row(&self) -> u64 {
        self.first_row() + (self.s.history.rows() + self.s.rows) as u64 - 1
    }

    /// The number of row `y` of the view. It keeps that when it scrolls away.
    pub fn row_number(&self, y: usize) -> u64 {
        self.point(y, 0).row
    }

    fn point(&self, y: usize, col: usize) -> Point {
        let row = self.s.history.rows() + y.min(self.s.rows - 1) - self.s.back;
        Point { row: self.first_row() + row as u64, col: col.min(self.s.cols - 1) }
    }

    fn read(&self, row: u64, out: &mut Row) {
        self.s.export(row.saturating_sub(self.first_row()) as usize, out);
    }

    fn expand(&self, at: Point, unit: Unit) -> (Point, Point) {
        let (mut from, mut to) = (at, at);
        let mut row = Row::new();
        self.read(at.row, &mut row);
        match unit {
            Unit::Cell => {
                // Both halves of a wide character.
                let cell = row.cells().get(at.col).copied().unwrap_or_default();
                if cell.is_spacer() {
                    from.col -= 1;
                } else if cell.is_wide() {
                    to.col += 1;
                }
            }
            Unit::Line => {
                from.col = 0;
                to.col = self.s.cols - 1;
                while row.wrapped() && to.row < self.last_row() {
                    to.row += 1;
                    self.read(to.row, &mut row);
                }
                while from.row > self.first_row() {
                    self.read(from.row - 1, &mut row);
                    if !row.wrapped() {
                        break;
                    }
                    from.row -= 1;
                }
            }
            Unit::Word => {
                if !row.cells().get(at.col).is_some_and(is_word) {
                    return (at, at);
                }
                // To the right, then to the left.
                loop {
                    let n = row.cells().iter().skip(to.col).take_while(|c| is_word(c)).count();
                    to.col += n.saturating_sub(1);
                    if to.col + 1 < row.cells().len() || !row.wrapped() || to.row - at.row >= WORD_ROWS {
                        break;
                    }
                    if to.row == self.last_row() {
                        break;
                    }
                    self.read(to.row + 1, &mut row);
                    if !row.cells().first().is_some_and(is_word) {
                        break;
                    }
                    to = Point { row: to.row + 1, col: 0 };
                }
                self.read(at.row, &mut row);
                loop {
                    let n = row.cells()[..=from.col].iter().rev().take_while(|c| is_word(c)).count();
                    from.col -= n.saturating_sub(1);
                    if from.col > 0 || from.row == self.first_row() || at.row - from.row >= WORD_ROWS {
                        break;
                    }
                    self.read(from.row - 1, &mut row);
                    if !row.wrapped() || !row.cells().last().is_some_and(is_word) {
                        break;
                    }
                    from = Point { row: from.row - 1, col: row.cells().len() - 1 };
                }
            }
        }
        (from, to)
    }
}

fn is_word(c: &Cell) -> bool {
    c.is_spacer()
        || !matches!(c.ch(), ' ' | '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '|' | '│')
}

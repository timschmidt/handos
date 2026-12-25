//! One live screen: rows of cells that move by renumbering, not by copying.

use crate::cell::{Cell, MAX_ROWS, Marked, Row};
use crate::term::Rows;

pub(crate) struct Grid {
    /// First cell of this screen in the shared cell memory.
    base: usize,
    cols: usize,
    rows: usize,
    map: [u8; MAX_ROWS],
    /// Rows whose line goes on in the next row.
    wrapped: u64,
}

impl Grid {
    pub fn new(base: usize, cols: usize, rows: usize) -> Grid {
        Grid { base, cols, rows, map: core::array::from_fn(|i| i as u8), wrapped: 0 }
    }

    fn start(&self, y: usize) -> usize {
        self.base + self.map[y] as usize * self.cols
    }

    pub fn row<'c>(&self, cells: &'c [Cell], y: usize) -> &'c [Cell] {
        &cells[self.start(y)..][..self.cols]
    }

    pub fn row_mut<'c>(&self, cells: &'c mut [Cell], y: usize) -> &'c mut [Cell] {
        &mut cells[self.start(y)..][..self.cols]
    }

    pub fn wrapped(&self, y: usize) -> bool {
        self.wrapped >> y & 1 != 0
    }

    pub fn set_wrapped(&mut self, y: usize, on: bool) {
        self.wrapped = self.wrapped & !(1 << y) | (on as u64) << y;
    }

    pub fn clear(&mut self, cells: &mut [Cell], y: usize, fill: Cell) {
        self.row_mut(cells, y).fill(fill);
        self.set_wrapped(y, false);
    }

    /// Move rows `top..=bottom` up by `n`; the rows at the bottom become blank.
    pub fn scroll_up(&mut self, cells: &mut [Cell], top: usize, bottom: usize, n: usize, fill: Cell) {
        let n = n.min(bottom + 1 - top);
        self.map[top..=bottom].rotate_left(n);
        let block = Rows::range(top, bottom + 1).0;
        self.wrapped = self.wrapped & !block | (self.wrapped & block).unbounded_shr(n as u32) & block;
        for y in bottom + 1 - n..=bottom {
            self.clear(cells, y, fill);
        }
        self.cut_above(top);
    }

    /// Move rows `top..=bottom` down by `n`; the rows at the top become blank.
    pub fn scroll_down(&mut self, cells: &mut [Cell], top: usize, bottom: usize, n: usize, fill: Cell) {
        let n = n.min(bottom + 1 - top);
        self.map[top..=bottom].rotate_right(n);
        let block = Rows::range(top, bottom + 1).0;
        self.wrapped = self.wrapped & !block | (self.wrapped & block).unbounded_shl(n as u32) & block;
        for y in top..top + n {
            self.clear(cells, y, fill);
        }
        self.set_wrapped(bottom, false);
        self.cut_above(top);
    }

    /// The row above a moved block has lost its continuation.
    fn cut_above(&mut self, top: usize) {
        if top > 0 {
            self.set_wrapped(top - 1, false);
        }
    }

    /// Copy a row out, with its marks written out.
    pub fn export(&self, cells: &[Cell], table: &[Marked], y: usize, out: &mut Row) {
        out.clear();
        out.wrapped = self.wrapped(y);
        let line = self.row(cells, y);
        if !line.iter().any(|c| c.is_marked()) {
            out.set(line);
        }
        for (x, &c) in line.iter().enumerate().skip(out.len) {
            match c.mark_slot().and_then(|s| table.get(s)) {
                Some(m) => {
                    out.push(c.with_char(m.base.unwrap_or(' ')));
                    m.marks.iter().flatten().for_each(|&m| out.push_mark(x, m));
                }
                None => out.push(c),
            }
        }
        if out.wrapped && out.cells().last().is_some_and(|c| c.written().is_none() && !c.is_spacer()) {
            // A wide character did not fit in the last column.
            out.len -= 1;
        }
        if !out.wrapped {
            out.trim();
        }
    }

    /// Give the screen another size, keeping its top left part. `cells` moves
    /// in place, so both layouts must start at the same base.
    pub fn crop(&mut self, cells: &mut [Cell], cols: usize, rows: usize) {
        // Put the rows in order first.
        for y in 0..self.rows {
            while self.map[y] as usize != y {
                let other = self.map[y] as usize;
                // The content of row `y` sits in line `other`; what sits in line `y` goes there.
                let (a, b) = (self.base + y * self.cols, self.base + other * self.cols);
                for x in 0..self.cols {
                    cells.swap(a + x, b + x);
                }
                let holder = (y + 1..self.rows).find(|&r| self.map[r] as usize == y);
                if let Some(r) = holder {
                    self.map[r] = other as u8;
                }
                self.map[y] = y as u8;
            }
        }
        let keep = self.cols.min(cols);
        let both = self.rows.min(rows);
        let (old, base) = (self.cols, self.base);
        let shift = |cells: &mut [Cell], y: usize| {
            cells.copy_within(base + y * old..base + y * old + keep, base + y * cols);
        };
        if cols <= old {
            (0..both).for_each(|y| shift(cells, y));
        } else {
            (0..both).rev().for_each(|y| shift(cells, y));
        }
        *self = Grid::new(self.base, cols, rows);
        for y in 0..rows {
            let row = self.row_mut(cells, y);
            row[if y < both { keep } else { 0 }..].fill(Cell::BLANK);
            mend(row);
        }
    }
}

/// Blank the halves of wide characters that lost their other half.
pub(crate) fn mend(row: &mut [Cell]) {
    for x in 0..row.len() {
        let c = row[x];
        if c.is_half() {
            let whole =
                if c.is_wide() { row.get(x + 1).is_some_and(|n| n.is_spacer()) } else { x > 0 && row[x - 1].is_wide() };
            if !whole {
                row[x] = c.half_blank();
            }
        }
    }
}

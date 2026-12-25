//! Drawing a terminal into one-bit pixels.

use crate::cell::{Cell, Row, Style};
use crate::font::{Face, Glyph, MAX_HEIGHT};
use crate::term::{Cursor, CursorShape, Rows, Terminal};

/// Where the pixels go. The only thing this crate needs from a display.
pub trait Surface {
    /// Set all pixels of a cell: `width` (at most 8) pixels from `x`, one byte
    /// for each row from `y`. Bit 7 is the left pixel, 1 is ink.
    fn cell(&mut self, x: i32, y: i32, width: usize, rows: &[u8]);
}

/// How the cursor is shown.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum CursorLook {
    /// The shape that the program asked for.
    #[default]
    Active,
    /// A frame: keys go somewhere else.
    Away,
    /// Not shown: hidden phase of a blink.
    Off,
}

/// Where and how to draw.
#[derive(Clone, Copy)]
pub struct Look {
    pub face: &'static Face,
    /// Left top corner of the first cell.
    pub x: i32,
    pub y: i32,
    pub cursor: CursorLook,
}

impl Look {
    pub fn new(face: &'static Face, x: i32, y: i32) -> Look {
        Look { face, x, y, cursor: CursorLook::Active }
    }

    /// Column and row of the cell at a pixel.
    pub fn cell_at(&self, x: i32, y: i32) -> Option<(usize, usize)> {
        let (x, y) = (x.checked_sub(self.x)?, y.checked_sub(self.y)?);
        (x >= 0 && y >= 0).then(|| (x as usize / self.face.width, y as usize / self.face.height))
    }
}

/// Rows of cells that can be drawn: a terminal, or another text in columns
/// such as the code editor.
pub trait Grid {
    /// Columns and rows.
    fn size(&self) -> (usize, usize);

    /// Fill in a row. Positions right of its cells are blank.
    fn row(&self, y: usize, out: &mut Row);

    fn cursor(&self) -> Option<Cursor>;

    /// Columns of a row that are shown the other way round, end not included.
    fn selected_cols(&self, _y: usize) -> Option<(usize, usize)> {
        None
    }

    /// The whole picture is shown the other way round.
    fn reversed(&self) -> bool {
        false
    }
}

impl Grid for Terminal<'_> {
    fn size(&self) -> (usize, usize) {
        self.size()
    }

    fn row(&self, y: usize, out: &mut Row) {
        self.row(y, out);
    }

    fn cursor(&self) -> Option<Cursor> {
        self.cursor()
    }

    fn selected_cols(&self, y: usize) -> Option<(usize, usize)> {
        self.selected_cols(y)
    }

    fn reversed(&self) -> bool {
        self.reversed()
    }
}

impl Terminal<'_> {
    /// Draw rows of the view, normally those of
    /// [`take_damage`](Terminal::take_damage).
    pub fn draw(&self, rows: Rows, look: &Look, out: &mut impl Surface) {
        draw(self, rows, look, out);
    }
}

/// Draw rows of a [`Grid`].
pub fn draw(grid: &impl Grid, rows: Rows, look: &Look, out: &mut impl Surface) {
    let (cols, height) = grid.size();
    let face = look.face;
    let cursor = grid.cursor().filter(|_| look.cursor != CursorLook::Off);
    let mut row = Row::new();
    for y in rows.iter().take_while(|&y| y < height) {
        grid.row(y, &mut row);
        let selected = grid.selected_cols(y).unwrap_or((0, 0));
        let cell = |x: usize| row.cells().get(x).copied().unwrap_or(Cell::BLANK);
        let inverse = |x: usize| {
            let selected = (selected.0..selected.1).contains(&x);
            cell(x).style().has(Style::INVERSE) ^ grid.reversed() ^ selected
        };
        let top = look.y + (y * face.height) as i32;
        for x in 0..cols {
            let left = look.x + (x * face.width) as i32;
            let mut bits = pixels(face, &row, x, cell(x), (left & 1 != 0, top & 1 != 0));
            if inverse(x) {
                invert(&mut bits, 0..face.height);
            } else if x + 1 < cols && inverse(x + 1) {
                // Letters start at the edge of their cell: without this, the
                // first stroke on a bar would run into the paper.
                bits[..face.height].iter_mut().for_each(|b| *b |= 1 << (8 - face.width));
            }
            if let Some(c) = cursor.filter(|c| c.row == y && c.col == x) {
                draw_cursor(face, &mut bits, if look.cursor == CursorLook::Away { None } else { Some(c.shape) });
            }
            out.cell(left, top, face.width, &bits[..face.height]);
        }
    }
}

fn invert(bits: &mut Glyph, rows: core::ops::Range<usize>) {
    bits[rows].iter_mut().for_each(|b| *b = !*b);
}

fn draw_cursor(face: &Face, bits: &mut Glyph, shape: Option<CursorShape>) {
    let h = face.height;
    match shape {
        Some(CursorShape::Block) => invert(bits, 0..h),
        Some(CursorShape::Underline) => invert(bits, h - h.div_ceil(8)..h),
        Some(CursorShape::Bar) => {
            let bar = if face.width > 5 { 0xc0 } else { 0x80 };
            bits[..h].iter_mut().for_each(|b| *b ^= bar);
        }
        None => {
            let sides = 0x80 | 1 << (8 - face.width);
            bits[1..h - 1].iter_mut().for_each(|b| *b ^= sides);
            bits[0] = !bits[0];
            bits[h - 1] = !bits[h - 1];
        }
    }
}

/// The pixels of one cell, before it is inverted for any reason.
fn pixels(face: &Face, row: &Row, x: usize, cell: Cell, odd: (bool, bool)) -> Glyph {
    let style = cell.style();
    let h = face.height;
    let mut bits = [0; MAX_HEIGHT];
    if cell.is_half() {
        wide_box(face, cell.is_wide(), &mut bits);
    } else if cell.ch() != ' ' && !style.has(Style::HIDDEN) {
        bits = face.glyph(cell.ch(), row.marks(x), odd);
        if style.has(Style::BOLD) {
            embolden(face, &mut bits);
        }
        if style.has(Style::ITALIC) && face.width > 5 {
            // Lean the upper half; smaller cells have no room for it.
            bits[..h / 2].iter_mut().for_each(|b| *b >>= 1);
        }
        if style.has(Style::DIM) && face.width > 5 {
            // In the small faces a missing pixel turns a 0 into an 8.
            thin(&mut bits, odd);
        }
    }
    if style.has(Style::UNDERLINE) {
        bits[h - 1 - h / 12] = 0xff;
    }
    if style.has(Style::STRIKE) {
        bits[h / 2] = 0xff;
    }
    bits
}

/// A frame over two cells: the faces have no characters of this width.
fn wide_box(face: &Face, left: bool, bits: &mut Glyph) {
    let h = face.height;
    let edge = if left { 0x40 } else { 2 << (8 - face.width) };
    let full = if left { 0x7f } else { 0xff << (9 - face.width) };
    bits[1..h - 1].fill(edge);
    (bits[1], bits[h - 2]) = (full as u8, full as u8);
}

/// Double the strokes to the right, but leave the gaps inside and between
/// letters open. The narrowest face has no pixel to spare and stays as it is.
fn embolden(face: &Face, bits: &mut Glyph) {
    let last = if face.width > 5 { face.width } else { face.width - 1 };
    if face.width > 4 {
        let mask = 0xffu8 << (8 - last);
        bits[..face.height].iter_mut().for_each(|b| *b |= *b >> 1 & !(*b << 1) & mask);
    }
}

/// Leave out every second pixel inside the strokes, which the eye takes for
/// grey. Ends and dots stay: without them `5.09` would read as `5 09`.
fn thin(bits: &mut Glyph, odd: (bool, bool)) {
    let old = *bits;
    let row = |y: usize| old.get(y).copied().unwrap_or(0);
    for (y, b) in bits.iter_mut().enumerate() {
        let across = *b << 1 & *b >> 1;
        let down = row(y.wrapping_sub(1)) & row(y + 1);
        let holes = if (y % 2 != 0) ^ odd.0 ^ odd.1 { 0x55 } else { 0xaa };
        *b &= !((across | down) & holes);
    }
}

/// A plain bitmap as a [`Surface`]: rows of bytes, bit 7 at the left, 1 is ink.
pub struct Bitmap<'b> {
    bits: &'b mut [u8],
    width: usize,
    height: usize,
}

impl<'b> Bitmap<'b> {
    /// `None` if `bits` is shorter than `height` rows of whole bytes.
    pub fn new(bits: &'b mut [u8], width: usize, height: usize) -> Option<Self> {
        (bits.len() >= width.div_ceil(8) * height).then_some(Bitmap { bits, width, height })
    }

    pub fn get(&self, x: usize, y: usize) -> bool {
        x < self.width && y < self.height && self.bits[y * self.width.div_ceil(8) + x / 8] & 0x80 >> (x % 8) != 0
    }
}

impl Surface for Bitmap<'_> {
    fn cell(&mut self, x: i32, y: i32, width: usize, rows: &[u8]) {
        let stride = self.width.div_ceil(8);
        // Cells that are partly outside are left out.
        if x < 0 || y < 0 || x as usize + width > self.width || y as usize + rows.len() > self.height {
            return;
        }
        let (x, y) = (x as usize, y as usize);
        let mask = (0xff00u16 << (8 - width) & 0xff00) >> (x % 8);
        for (row, &b) in self.bits.chunks_exact_mut(stride).skip(y).zip(rows) {
            let bits = (b as u16) << 8 >> (x % 8) & mask;
            let at = x / 8;
            row[at] = row[at] & !(mask >> 8) as u8 | (bits >> 8) as u8;
            if mask & 0xff != 0 {
                row[at + 1] = row[at + 1] & !(mask as u8) | bits as u8;
            }
        }
    }
}

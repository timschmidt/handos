//! The part of the text on the screen: rows of cells, drawn with the faces and
//! the drawing code of the terminal, see [`hand_term::Grid`].
//!
//! [`View::update`] compares every visible row with what was there: first what
//! it is made of, and if that is new, how it looks. So a key costs the same
//! wherever it was pressed, and only rows that look different are drawn.

use core::ops::Range;

use hand_term::{Cursor, CursorShape, Grid, MAX_COLS, MAX_ROWS, Row, Rows, Style};

use crate::edit::{Editor, columns};
use crate::lex::{Class, Lexer, State};
use crate::text::Text;

/// How far the other bracket is looked for at a key press, in bytes.
const PAIR_NOW: usize = 4096;

/// A row on the screen.
#[derive(Clone, Copy, Debug)]
struct Place {
    line: usize,
    /// Its bytes.
    start: usize,
    end: usize,
    /// Columns left free: the continuation of a long line stands further in.
    indent: usize,
}

impl Place {
    const NONE: Place = Place { line: 0, start: 0, end: 0, indent: 0 };
}

/// How code of a class looks in one bit.
pub fn style(class: Class) -> Style {
    match class {
        Class::Keyword => Style::BOLD,
        Class::Comment | Class::Doc | Class::Attribute => Style::ITALIC,
        Class::Error => Style::UNDERLINE,
        _ => Style::PLAIN,
    }
}

#[derive(Clone)]
pub struct View {
    cols: usize,
    rows: usize,
    /// Long lines go on in the next row. Otherwise the line with the caret
    /// moves sideways, and `«` and `»` show where there is more.
    pub wrap: bool,
    /// Numbers of the lines at the left.
    pub numbers: bool,
    /// The look of each class.
    pub style: fn(Class) -> Style,
    /// First line, and the row of that line.
    top: (usize, usize),
    /// Columns the line with the caret is moved to the left.
    left: usize,
    /// What the user scrolled away from: revision and caret.
    free: Option<(u32, usize)>,
    places: [Place; MAX_ROWS],
    count: usize,
    caret: Option<(usize, usize)>,
    pair: Option<(usize, usize)>,
    /// What each row looked like when it was last drawn.
    seen: [u32; MAX_ROWS],
    /// What it was made of, see `source`.
    made_of: [u32; MAX_ROWS],
}

impl View {
    /// Sizes are limited to those of a terminal.
    pub fn new(cols: usize, rows: usize) -> View {
        let mut v = View {
            cols: 0,
            rows: 0,
            wrap: true,
            numbers: false,
            style,
            top: (0, 0),
            left: 0,
            free: None,
            places: [Place::NONE; MAX_ROWS],
            count: 0,
            caret: None,
            pair: None,
            seen: [0; MAX_ROWS],
            made_of: [0; MAX_ROWS],
        };
        v.resize(cols, rows);
        v
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.cols = cols.clamp(8, MAX_COLS);
        self.rows = rows.clamp(1, MAX_ROWS);
        self.top.1 = 0;
        self.redraw();
    }

    /// The next [`update`](Self::update) reports every row: something else was
    /// drawn there.
    pub fn redraw(&mut self) {
        // No row has this value, see `hash`.
        self.seen = [0; MAX_ROWS];
        self.made_of = [0; MAX_ROWS];
    }

    /// Goes back to the start, for another text.
    pub fn reset(&mut self) {
        (self.top, self.left, self.free) = ((0, 0), 0, None);
        self.redraw();
    }

    /// Columns for the numbers, with the space behind them.
    fn gutter(&self, text: &Text<'_>) -> usize {
        if !self.numbers {
            return 0;
        }
        text.lines().max(10).ilog10() as usize + 2
    }

    /// The row of a wrapped line that begins at `start`, `None` behind the
    /// last. A row for the caret alone follows a full last row.
    fn wrapped(&self, ed: &Editor<'_>, line: usize, start: usize) -> Option<Place> {
        let text = ed.text();
        let (first, end) = (text.start(line), text.end(line));
        let width = self.cols - self.gutter(text);
        let indent = match start > first {
            true => (ed.column(ed.first_letter(line).min(first + width)) + 2).min(width / 2),
            false => 0,
        };
        let mut place = Place { line, start, end, indent };
        let (mut x, mut at) = (indent, start);
        let mut good = None;
        for c in text.parts(start..end).into_iter().flat_map(str::chars) {
            // Before `.name` and after a blank or comma lines break best.
            if c == '.' && x > (indent + width) / 2 && text.byte(at + 1).is_ascii_alphabetic() {
                good = Some(at);
            }
            let w = columns(c, x);
            if x + w > width {
                // At least one character, even in a very narrow view.
                place.end = good.unwrap_or(at).max(text.next(start));
                return Some(place);
            }
            x += w;
            at += c.len_utf8();
            if matches!(c, ' ' | ',' | ';' | '(' | '[' | '{') && x > (indent + width) / 2 {
                good = Some(at);
            }
        }
        // Behind the last character of the line only the caret can be.
        (start == first || start < end || start == ed.caret()).then_some(place)
    }

    /// The row after this one of the same line.
    fn next_part(&self, ed: &Editor<'_>, p: &Place) -> Option<Place> {
        let width = self.cols - self.gutter(ed.text());
        let full = || p.end == ed.caret() && p.end > p.start && self.col_in(ed, p, p.end) >= width;
        if p.end < ed.text().end(p.line) || full() { self.wrapped(ed, p.line, p.end) } else { None }
    }

    /// Column of a position in its row, without the numbers.
    fn col_in(&self, ed: &Editor<'_>, p: &Place, at: usize) -> usize {
        let mut x = p.indent;
        for c in ed.text().parts(p.start..at.min(p.end)).into_iter().flat_map(str::chars) {
            x += columns(c, x);
        }
        x
    }

    /// The position in a row that is nearest to a column.
    fn at_col(&self, ed: &Editor<'_>, p: &Place, col: usize) -> usize {
        let (mut x, mut at) = (p.indent, p.start);
        for c in ed.text().parts(p.start..p.end).into_iter().flat_map(str::chars) {
            let w = columns(c, x);
            if x + w > col {
                break;
            }
            x += w;
            at += c.len_utf8();
        }
        // The end of a row is the start of the next: stay in this one.
        if at == p.end && at < ed.text().end(p.line) && at > p.start { ed.text().prev(at) } else { at }
    }

    /// The row of the caret or another position, and its number in the line.
    fn find(&self, ed: &Editor<'_>, at: usize) -> (Place, usize) {
        let line = ed.text().line_of(at);
        if !self.wrap {
            return (self.whole(ed, line), 0);
        }
        let mut n = 0;
        let mut p = self.wrapped(ed, line, ed.text().start(line)).unwrap_or(Place::NONE);
        while at >= p.end
            && let Some(next) = self.next_part(ed, &p)
        {
            p = next;
            n += 1;
        }
        (p, n)
    }

    fn whole(&self, ed: &Editor<'_>, line: usize) -> Place {
        let start = ed.text().start(line);
        Place { line, start, end: ed.text().end(line), indent: 0 }
    }

    /// The `n`th row of a line, or its last.
    fn part_of(&self, ed: &Editor<'_>, line: usize, n: usize) -> (Place, usize) {
        let mut p = if self.wrap { self.wrapped(ed, line, ed.text().start(line)) } else { None }
            .unwrap_or_else(|| self.whole(ed, line));
        let mut i = 0;
        while self.wrap
            && i < n
            && let Some(next) = self.next_part(ed, &p)
        {
            p = next;
            i += 1;
        }
        (p, i)
    }

    /// The row that is `n` rows further down or up, or the last or first one.
    fn step(&self, ed: &Editor<'_>, mut p: Place, mut i: usize, mut n: isize) -> (Place, usize) {
        while n > 0 {
            if let Some(next) = if self.wrap { self.next_part(ed, &p) } else { None } {
                (p, i) = (next, i + 1);
            } else if p.line + 1 < ed.text().lines() {
                (p, i) = self.part_of(ed, p.line + 1, 0);
            } else {
                break;
            }
            n -= 1;
        }
        while n < 0 {
            if i > 0 {
                (p, i) = self.part_of(ed, p.line, i - 1);
            } else if p.line > 0 {
                (p, i) = self.part_of(ed, p.line - 1, usize::MAX);
            } else {
                break;
            }
            n += 1;
        }
        (p, i)
    }

    /// Moves the caret by rows as they are on the screen.
    pub fn go(&self, ed: &mut Editor<'_>, rows: isize, select: bool) {
        let (p, i) = self.find(ed, ed.caret());
        let col = ed.goal().unwrap_or_else(|| self.col_in(ed, &p, ed.caret()));
        let (q, j) = self.step(ed, p, i, rows);
        let to = if (q.line, j) == (p.line, i) {
            // No more rows: to the very start or end.
            if rows < 0 { p.start } else { p.end }
        } else {
            self.at_col(ed, &q, col)
        };
        ed.go_to(to, select);
        ed.set_goal(col);
    }

    /// Rows a page key moves.
    pub fn page(&self) -> isize {
        self.rows.saturating_sub(2).max(1) as isize
    }

    /// Moves the picture, not the caret. The next change or move of the caret
    /// brings it back.
    pub fn scroll(&mut self, ed: &Editor<'_>, rows: isize) {
        let (p, i) = self.part_of(ed, self.top.0.min(ed.text().lines() - 1), self.top.1);
        let (p, i) = self.step(ed, p, i, rows);
        self.top = (p.line, i);
        self.free = Some((ed.revision(), ed.caret()));
    }

    /// The first and last line on the screen, from 0.
    pub fn lines(&self) -> (usize, usize) {
        (self.places[0].line, self.places[self.count.saturating_sub(1)].line)
    }

    /// The position under a finger.
    pub fn at(&self, ed: &Editor<'_>, col: usize, row: usize) -> usize {
        let Some(p) = self.places[..self.count].get(row) else { return ed.text().len() };
        let col = col.saturating_sub(self.gutter(ed.text()));
        self.at_col(ed, p, if self.is_moved(ed, p) { col + self.left } else { col })
    }

    fn is_moved(&self, ed: &Editor<'_>, p: &Place) -> bool {
        !self.wrap && self.left > 0 && (p.start..=p.end).contains(&ed.caret())
    }

    /// Follows the caret, finishes the highlighting of what is to be seen, and
    /// tells which rows look different from the last time.
    pub fn update(&mut self, ed: &mut Editor<'_>) -> Rows {
        let gutter = self.gutter(ed.text());
        let width = self.cols - gutter;
        let (own, sub) = self.find(ed, ed.caret());
        let col = self.col_in(ed, &own, ed.caret());
        if self.free != Some((ed.revision(), ed.caret())) {
            self.free = None;
            self.follow(ed, own, sub);
        }
        self.left = if self.wrap || col < width - 1 {
            0
        } else {
            // By half a screen at once, so that not every key moves all.
            let step = width / 2;
            (col + 2 - width).div_ceil(step) * step
        };

        let (mut p, _) = self.part_of(ed, self.top.0, self.top.1);
        self.count = 0;
        self.caret = None;
        loop {
            self.places[self.count] = p;
            if p.line == own.line && p.start == own.start {
                // Before a mark on the last letter it would be outside.
                self.caret = Some((self.count, gutter + (col - self.left).min(width - 1)));
            }
            self.count += 1;
            let next = if self.wrap { self.next_part(ed, &p) } else { None };
            let line = p.line + 1;
            p = match next {
                _ if self.count == self.rows => break,
                Some(p) => p,
                None if line < ed.text().lines() => self.part_of(ed, line, 0).0,
                None => break,
            };
        }
        ed.lex_to(self.places[self.count - 1].line);
        self.pair = if ed.selection().is_empty() { ed.partner(PAIR_NOW) } else { None };

        let mut changed = Rows::NONE;
        let mut row = Row::new();
        for y in 0..self.rows {
            // Most rows are as before: that is seen without the lexer.
            let source = self.source(ed, y);
            if source == self.made_of[y] {
                continue;
            }
            self.made_of[y] = source;
            Frame { view: self, ed }.row(y, &mut row);
            let caret = self.caret.filter(|c| c.0 == y).map_or(0, |c| c.1 as u32 + 1);
            let hash = hash(&row, caret);
            if hash != self.seen[y] {
                self.seen[y] = hash;
                changed.insert(y);
            }
        }
        changed
    }

    /// A value of all that a row is drawn from. Never 0.
    fn source(&self, ed: &Editor<'_>, y: usize) -> u32 {
        let mut h = Hash::new();
        h.add(self.caret.filter(|c| c.0 == y).map_or(0, |c| c.1 as u32 + 1));
        let Some(p) = self.places[..self.count].get(y) else { return h.end() };
        let text = ed.text();
        let first = text.start(p.line);
        // The whole line: what comes later can change what a word is.
        for b in text.bytes(first..text.end(p.line)).into_iter().flatten() {
            h.add(*b as u32);
        }
        h.add(text.state(p.line).bits());
        h.add(self.style as usize as u32);
        let gutter = self.gutter(text);
        let number = if gutter > 0 { p.line + 1 } else { 0 };
        let left = if self.is_moved(ed, p) { self.left } else { 0 };
        for v in [p.start - first, p.end - first, p.indent, gutter, number, left, self.cols] {
            h.add(v as u32);
        }
        // What is marked, as far as it is in this row or at its end.
        let mut part = |kind: u32, r: Range<usize>| {
            if r.start <= p.end && r.end > p.start {
                h.add(kind);
                h.add((r.start.max(p.start) - p.start) as u32);
                h.add((r.end.min(p.end + 1) - p.start) as u32);
            }
        };
        let selection = ed.selection();
        if !selection.is_empty() {
            part(1, selection);
        }
        for at in self.pair.into_iter().flat_map(|q| [q.0, q.1]) {
            part(2, at..at + 1);
        }
        ed.marks().iter().for_each(|m| part(3, m.start..m.end.max(m.start + 1)));
        h.end()
    }

    /// Where the lexer can begin for a row, and with what.
    fn lexer_at(&self, ed: &Editor<'_>, p: &Place) -> (usize, State) {
        let text = ed.text();
        let mut lexer = Lexer::part(text, text.start(p.line), p.start, text.state(p.line).or_start());
        let mut at = (lexer.pos(), lexer.state());
        while lexer.next().is_some() && lexer.pos() <= p.start {
            at = (lexer.pos(), lexer.state());
        }
        at
    }

    fn follow(&mut self, ed: &Editor<'_>, own: Place, sub: usize) {
        let at = (own.line, sub);
        self.top.0 = self.top.0.min(ed.text().lines() - 1);
        // One row of the text around it is left visible.
        let margin = usize::from(self.rows > 4);
        let first = self.step(ed, own, sub, -(margin as isize));
        if (first.0.line, first.1) < self.top {
            // Far away: to the middle.
            let far = self.step(ed, own, sub, self.rows as isize);
            let near = (far.0.line, far.1) >= self.top;
            let back = if near { margin } else { self.rows / 2 };
            let (p, i) = self.step(ed, own, sub, -(back as isize));
            self.top = (p.line, i);
            return;
        }
        // Rows from the top to the caret, not counting further than needed.
        let (mut p, mut i) = self.part_of(ed, self.top.0, self.top.1);
        self.top = (p.line, i);
        let last = self.step(ed, own, sub, margin as isize);
        let low = (last.0.line, last.1);
        let mut n = 0;
        while (p.line, i) < low && n < 2 * self.rows {
            (p, i) = self.step(ed, p, i, 1);
            n += 1;
        }
        if n >= self.rows {
            let near = n < 2 * self.rows && (p.line, i) >= low;
            let back = if near { self.rows - 1 - usize::from(low > at) } else { self.rows / 2 };
            let (p, i) = self.step(ed, own, sub, -(back as isize));
            self.top = (p.line, i);
        }
    }

    /// The picture as it was at the last [`update`](Self::update).
    pub fn frame<'a, 'm>(&'a self, ed: &'a Editor<'m>) -> Frame<'a, 'm> {
        Frame { view: self, ed }
    }

    fn fill(&self, ed: &Editor<'_>, y: usize, out: &mut Row) {
        out.clear();
        let Some(&p) = self.places[..self.count].get(y) else { return };
        let text = ed.text();
        let gutter = self.gutter(text);
        if gutter > 0 {
            let mut n = if p.start == text.start(p.line) { p.line + 1 } else { 0 };
            let mut digits = [' '; 8];
            for d in digits[..gutter - 1].iter_mut().rev() {
                if n > 0 {
                    *d = (b'0' + (n % 10) as u8) as char;
                }
                n /= 10;
            }
            digits[..gutter].iter().for_each(|&d| _ = out.add(d, Style::DIM));
        }
        for x in 0..p.indent {
            // A small hook before the rest of a long line.
            out.add(if x + 2 == p.indent { '└' } else { ' ' }, Style::PLAIN);
        }
        let selection = ed.selection();
        let left = if self.is_moved(ed, &p) { self.left } else { 0 };
        let width = self.cols - gutter;
        let mut x = p.indent;
        let mut more = false;
        let (from, state) = self.lexer_at(ed, &p);
        'row: for t in Lexer::part(text, from, p.end, state) {
            let plain = (self.style)(t.class);
            let r = t.start.max(p.start)..t.end.min(p.end);
            let mut at = r.start;
            for c in text.parts(r).into_iter().flat_map(str::chars) {
                let mut style = plain;
                if selection.contains(&at) || self.pair.is_some_and(|q| at == q.0 || at == q.1) {
                    style |= Style::INVERSE;
                }
                if is_marked(ed, at) {
                    style |= Style::UNDERLINE;
                }
                at += c.len_utf8();
                let w = columns(c, x);
                if x + w > left + width {
                    more = true;
                    break 'row;
                }
                if w == 0 && x <= left.max(p.indent) {
                    // A mark whose letter is not in this row.
                } else if x >= left {
                    match c {
                        '\t' => (0..w).for_each(|_| _ = out.add(' ', style)),
                        // Characters that hide or reorder text are shown.
                        c => _ = out.add(c, style) || out.add('\u{fffd}', style),
                    }
                } else if x + w > left {
                    // The right half of a wide character.
                    (left..x + w).for_each(|_| _ = out.add(' ', style));
                }
                x += w;
            }
        }
        if x < left + width && p.end == text.end(p.line) && !more {
            // The line feed can be selected and marked too.
            let mut style = Style::PLAIN;
            if selection.contains(&p.end) {
                style |= Style::INVERSE;
            }
            if ed.marks().iter().any(|m| m.start == p.end || m.start < p.end && m.end > p.end) {
                style |= Style::UNDERLINE;
            }
            if style != Style::PLAIN {
                out.add(' ', style);
            }
        }
        if left > 0 || more {
            self.arrows(out, gutter, left > 0, more);
        }
    }

    /// Signs for text that is outside at the left and the right.
    fn arrows(&self, row: &mut Row, gutter: usize, left: bool, right: bool) {
        let old = row.clone();
        row.clear();
        let cells = old.cells();
        for x in 0..self.cols {
            let c = cells.get(x).copied().unwrap_or_default();
            if x == gutter && left {
                row.add('«', Style::PLAIN);
            } else if x + 1 == self.cols && right {
                row.add('»', Style::PLAIN);
            } else if c.is_wide() && x + 2 < self.cols + usize::from(!right) {
                row.add(c.ch(), c.style());
            } else if c.is_wide() || c.is_spacer() && x == gutter + 1 && left {
                row.add(' ', c.style());
            } else if !c.is_spacer() {
                row.add(c.ch(), c.style());
                old.marks(x).for_each(|m| _ = row.add(m, c.style()));
            }
        }
    }
}

fn is_marked(ed: &Editor<'_>, at: usize) -> bool {
    ed.marks().iter().any(|m| (m.start..m.end.max(m.start + 1)).contains(&at))
}

/// FNV, a little better mixed.
struct Hash(u32);

impl Hash {
    fn new() -> Hash {
        Hash(0x811c_9dc5)
    }

    #[inline]
    fn add(&mut self, v: u32) {
        self.0 = (self.0 ^ v).wrapping_mul(0x0100_0193).rotate_left(5);
    }

    /// Never 0.
    fn end(self) -> u32 {
        self.0.max(1)
    }
}

/// A value of the cells.
fn hash(row: &Row, caret: u32) -> u32 {
    let mut h = Hash::new();
    let mut add = |v: u32| h.add(v);
    add(caret);
    for (x, c) in row.cells().iter().enumerate() {
        add(c.ch() as u32 | u32::from(c.style().bits()) << 21 | u32::from(c.is_spacer()) << 28);
        if row.has_marks() {
            row.marks(x).for_each(|m| add(m as u32));
        }
    }
    h.end()
}

/// What [`hand_term::draw`] draws.
pub struct Frame<'a, 'm> {
    view: &'a View,
    ed: &'a Editor<'m>,
}

impl Grid for Frame<'_, '_> {
    fn size(&self) -> (usize, usize) {
        (self.view.cols, self.view.rows)
    }

    fn row(&self, y: usize, out: &mut Row) {
        self.view.fill(self.ed, y, out);
    }

    fn cursor(&self) -> Option<Cursor> {
        let (row, col) = self.view.caret?;
        Some(Cursor { row, col, shape: CursorShape::Bar, blink: false })
    }
}

/// Bytes shown in a row, for tests and for reading aloud.
impl View {
    pub fn bytes(&self, row: usize) -> Option<Range<usize>> {
        self.places[..self.count].get(row).map(|p| p.start..p.end)
    }
}

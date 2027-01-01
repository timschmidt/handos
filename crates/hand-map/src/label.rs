//! Names and place symbols on top of a drawn tile.
//!
//! A label never leaves the 256 × 256 picture it belongs to, and which labels
//! a picture gets depends on nothing but its tile and zoom. So neighbours
//! never overlap, no neighbour has to be read, and a name keeps its place on
//! the map while the map is dragged or tiles come and go. Names whose place
//! lies near an edge move inwards instead.

use crate::draw::{Bitmap, Look, Part, SIZE};
use crate::format::{Feature, Kind, Shape, features};

/// The three texts of a map: streets and lakes; villages and woods; towns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    Small,
    Bold,
    Large,
}

/// What labels need to know of a one-bit font. The rows of a line are counted
/// from the top of its capitals.
pub trait Font {
    /// Width of a character with the space after it.
    fn advance(&self, face: Face, c: char) -> i32;
    /// Rows from the top of a capital to the baseline, and below it.
    fn rows(&self, face: Face) -> (i32, i32);
    /// Call `put` for each black pixel, from the pen position rightwards and
    /// from the top of a capital downwards (accents are above row 0).
    fn pixels(&self, face: Face, c: char, put: &mut dyn FnMut(i32, i32));
}

fn width(font: &impl Font, face: Face, text: &str) -> i32 {
    text.chars().map(|c| font.advance(face, c)).sum()
}

/// Most labels in one picture.
pub const MAX_LABELS: usize = 40;
/// Most lines of a name.
const LINES: usize = 3;
/// Width in pixels at which a name is broken into lines.
fn wrap_at(face: Face) -> i32 {
    if face == Face::Large { 100 } else { 76 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layout {
    /// Only the symbol.
    Bare,
    /// Lines, each centred on x; y is the top of the first.
    Block { x: i16, y: i16 },
    /// Upright letters in a row that climbs or falls `rise` pixels over `run`.
    /// x and y are the start, at the middle of the letters.
    Along { x: i16, y: i16, run: i16, rise: i16 },
    /// The same from bottom to top, with letters lying on their backs; `run`
    /// counts upwards and `rise` to the right.
    Up { x: i16, y: i16, run: i16, rise: i16 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Label<'a> {
    pub kind: Kind,
    pub name: &'a str,
    face: Face,
    layout: Layout,
    /// Middle of the symbol, if the label has one.
    symbol: Option<(i16, i16)>,
}

/// Cells of 4 × 4 pixels that labels use.
#[derive(Clone)]
struct Taken([u64; 64]);

impl Taken {
    /// Cells of `x0..x1`, `y0..y1`; `None` if that leaves the picture.
    fn cells(x0: i32, y0: i32, x1: i32, y1: i32) -> Option<(u64, core::ops::Range<usize>)> {
        if x0 < 1 || y0 < 1 || x1 >= SIZE || y1 >= SIZE || x0 >= x1 || y0 >= y1 {
            return None;
        }
        let (a, b) = (x0 / 4, (x1 - 1) / 4);
        Some((!0 >> (63 - (b - a)) << a, (y0 / 4) as usize..(y1 - 1) as usize / 4 + 1))
    }

    fn free(&self, x0: i32, y0: i32, x1: i32, y1: i32) -> bool {
        // Air around a label, as far as the picture goes.
        let near = |v: i32, by: i32| (v + by).clamp(1, SIZE - 1);
        Self::cells(x0, y0, x1, y1).is_some()
            && Self::cells(near(x0, -6), near(y0, -2), near(x1, 6), near(y1, 2))
                .is_some_and(|(m, rows)| self.0[rows].iter().all(|r| r & m == 0))
    }

    fn take(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        if let Some((m, rows)) = Self::cells(x0, y0, x1, y1) {
            self.0[rows].iter_mut().for_each(|r| *r |= m);
        }
    }
}

/// The lines of a wrapped name. Returns how many, or 0 if it does not fit.
fn wrap<'a>(font: &impl Font, face: Face, text: &'a str, out: &mut [&'a str; LINES]) -> usize {
    let mut rest = text.trim();
    let (mut n, most) = (0, wrap_at(face));
    while !rest.is_empty() {
        if n == LINES {
            return 0;
        }
        // The longest line that fits, or else the first word.
        let mut end = rest.len();
        if width(font, face, rest) > most {
            let spaces = rest.char_indices().filter(|c| c.1 == ' ').map(|c| c.0);
            let fits = spaces.clone().take_while(|&i| width(font, face, &rest[..i]) <= most).last();
            end = fits.or_else(|| spaces.clone().next()).unwrap_or(rest.len());
        }
        out[n] = &rest[..end];
        rest = rest[end..].trim_start();
        n += 1;
    }
    n
}

/// How a kind is labelled at a zoom.
struct Style {
    face: Face,
    symbol: bool,
    text: bool,
    /// Most labels of this kind in one picture.
    most: u8,
}

/// Kinds in the order in which they get their places.
const ORDER: [Kind; 25] = {
    use Kind::*;
    [
        City, Town, Village, Lake, Motorway, Station, Green, Peak, Suburb, Primary, Secondary, River, Street, Health,
        Lodging, Place, Fountain, Food, Toilet, Shop, Stream, Track, Path, Service, Rail,
    ]
};

fn style(look: Look, kind: Kind, zoom: u8) -> Option<Style> {
    use Kind::*;
    let s = |face, symbol, text, most| Some(Style { face, symbol, text, most });
    if look == Look::Trail {
        // Summits, water and beds early, shops never.
        match kind {
            Peak if zoom >= 11 => return s(Face::Small, true, true, 6),
            Fountain | Toilet if zoom >= 15 => return s(Face::Small, true, zoom >= 17, 6),
            Lodging if zoom >= 15 => return s(Face::Small, true, zoom >= 16, 6),
            Track | Path if zoom >= 15 => return s(Face::Small, false, true, 4),
            Street if zoom == 15 => return None,
            Shop => return None,
            _ => {}
        }
    }
    match kind {
        City => s(Face::Large, zoom < 11, true, 4),
        Town if zoom < 11 => s(Face::Small, true, true, 6),
        Town => s(Face::Large, false, true, 4),
        Village if zoom >= 14 => s(Face::Large, false, true, 3),
        Village if zoom >= 11 => s(Face::Bold, false, true, 5),
        Suburb if zoom >= 13 => s(Face::Bold, false, true, 4),
        Lake => s(Face::Small, false, true, 4),
        Green => s(Face::Bold, false, true, 3),
        Motorway if zoom >= 10 => s(Face::Bold, false, true, 2),
        Primary if zoom >= 12 => s(Face::Small, false, true, 3),
        Secondary if zoom >= 14 => s(Face::Small, false, true, 4),
        River if zoom >= 11 => s(Face::Small, false, true, 2),
        Street if zoom >= 15 => s(Face::Small, false, true, if zoom >= 16 { 8 } else { 5 }),
        Station if zoom >= 13 => s(Face::Small, true, zoom >= 14, 6),
        Peak if zoom >= 12 => s(Face::Small, true, true, 3),
        Health if zoom >= 16 => s(Face::Small, true, zoom >= 17, 4),
        Lodging if zoom >= 16 => s(Face::Small, true, zoom >= 17, 4),
        Place if zoom >= 16 => s(Face::Small, true, true, 5),
        Fountain | Toilet if zoom >= 17 => s(Face::Small, true, false, 6),
        Food if zoom >= 17 => s(Face::Small, true, true, 8),
        Shop if zoom >= 17 => s(Face::Small, true, zoom >= 18, 8),
        Stream | Track | Path if zoom >= 16 => s(Face::Small, false, true, 2),
        Service if zoom >= 17 => s(Face::Small, false, true, 2),
        _ => None,
    }
}

/// The labels of one picture.
#[derive(Clone)]
pub struct Labels<'a> {
    list: [Option<Label<'a>>; MAX_LABELS],
    len: usize,
    taken: Taken,
}

/// Choose the labels for the picture that [`crate::draw::draw`] makes from
/// the same arguments.
pub fn labels<'a>(tile: &'a [u8], zoom: u8, part: Part, font: &impl Font) -> Labels<'a> {
    labels_as(Look::Street, tile, zoom, part, font)
}

/// The same for [`crate::draw::draw_as`].
pub fn labels_as<'a>(look: Look, tile: &'a [u8], zoom: u8, part: Part, font: &impl Font) -> Labels<'a> {
    let mut out = Labels { list: [None; MAX_LABELS], len: 0, taken: Taken([0; 64]) };
    // Features are sorted by kind: find where each kind begins, once.
    let mut starts = [None; Kind::ALL.len()];
    let mut rest = features(tile);
    loop {
        let here = rest;
        let Some(f) = rest.next() else { break };
        starts[f.kind as usize].get_or_insert(here);
    }
    for kind in ORDER {
        let (Some(style), Some(all)) = (style(look, kind, zoom), starts[kind as usize]) else { continue };
        let mut left = style.most;
        for f in all.take_while(|f| f.kind == kind).filter(|f| style.symbol || !f.name.is_empty()) {
            if left == 0 || out.len == MAX_LABELS {
                break;
            }
            // Streets come in pieces; lakes, parks and stations often twice.
            // Two shops of one name are two places.
            let once = match kind {
                Kind::Lake | Kind::Green | Kind::Station | Kind::Peak | Kind::Suburb => true,
                _ => kind.shape() == Shape::Line,
            };
            let same = |l: &Label| l.name == f.name && l.kind.shape() == kind.shape();
            if once && !f.name.is_empty() && out.iter().any(same) {
                continue;
            }
            let label = match kind.shape() {
                Shape::Line => out.along(&f, part, style.face, font),
                _ => out.at_point(&f, zoom, part, &style, font),
            };
            if let Some(label) = label {
                out.list[out.len] = Some(label);
                out.len += 1;
                left -= 1;
            }
        }
    }
    out
}

/// Half the size of a symbol.
const HALF: i32 = 4;

impl<'a> Labels<'a> {
    pub fn iter(&self) -> impl Iterator<Item = &Label<'a>> {
        self.list.iter().flatten()
    }

    fn at_point(
        &mut self,
        f: &Feature<'a>,
        zoom: u8,
        part: Part,
        style: &Style,
        font: &impl Font,
    ) -> Option<Label<'a>> {
        let (x, y) = f.at()?;
        let (x, y) = part.map(x, y);
        let (x, y) = (x >> 4, y >> 4);
        if !(0..SIZE).contains(&x) || !(0..SIZE).contains(&y) {
            return None;
        }
        let mut label = Label { kind: f.kind, name: f.name, face: style.face, layout: Layout::Bare, symbol: None };
        let mut lines = [""; LINES];
        let n = if style.text { wrap(font, style.face, f.name, &mut lines) } else { 0 };
        let w = lines[..n].iter().map(|l| width(font, style.face, l)).max().unwrap_or(0);
        let (above, below) = font.rows(style.face);
        let step = above + below + 1;
        let h = n as i32 * step - 1;
        // The part of a name that is on the picture's edge moves inwards.
        let inside = |v: i32, half: i32| v.clamp(half + 1, (SIZE - half - 2).max(half + 1));
        let mut block = |s: &mut Self, x: i32, y: i32| {
            let (x0, y0) = (x - w / 2, y);
            let free = n > 0 && s.taken.free(x0, y0, x0 + w, y0 + h);
            if free {
                s.taken.take(x0, y0, x0 + w, y0 + h);
                label.layout = Layout::Block { x: x as i16, y: y as i16 };
            }
            free
        };
        if !style.symbol {
            if let Some((rw, rh)) = f.room() {
                // Names of areas belong inside them, give or take a little.
                let (rw, rh) = (part.scale(rw) >> 4, part.scale(rh) >> 4);
                if w * 3 > rw * 4 || h > rh || (zoom < 14 && w * 2 > rw * 3) {
                    return None;
                }
            }
            let (x, y) = (inside(x, w / 2 + 1), inside(y, h / 2 + 1) - h / 2);
            // On its place, or else just below or above.
            let _ = block(self, x, y) || block(self, x, y + step) || block(self, x, y - step);
            return (label.layout != Layout::Bare).then_some(label);
        }
        let (x, y) = (inside(x, HALF + 1), inside(y, HALF + 1));
        if !self.taken.free(x - HALF, y - HALF, x + HALF + 1, y + HALF + 1) {
            return None;
        }
        let (side, level) = (HALF + 3 + (w + 1) / 2, y - above / 2 - (n as i32 - 1).max(0) * step / 2);
        let found = block(self, x + side, level)
            || block(self, x - side, level)
            || block(self, inside(x, w / 2 + 1), y + HALF + 3)
            || block(self, inside(x, w / 2 + 1), y - HALF - 2 - h);
        // A settlement needs its name, other places can do with the symbol.
        if !found && f.kind <= Kind::Suburb {
            return None;
        }
        self.taken.take(x - HALF, y - HALF, x + HALF + 1, y + HALF + 1);
        label.symbol = Some((x as i16, y as i16));
        Some(label)
    }

    /// Find the stretch nearest to the middle of the picture that is straight
    /// for the length of the name.
    fn along(&mut self, f: &Feature<'a>, part: Part, face: Face, font: &impl Font) -> Option<Label<'a>> {
        let length = width(font, face, f.name);
        if length > SIZE - 8 {
            return None;
        }
        let height = font.rows(face).0;
        // Lines are looked at in pieces of this many points.
        let mut buf = [(0, 0); 64];
        let (mut n, mut current) = (0, usize::MAX);
        let mut best: Option<(i32, Layout)> = None;
        let mut look = |p: &[(i32, i32)]| {
            candidates(p, (length + 4) << 4, &mut |score, layout| {
                if best.is_none_or(|b| score < b.0) && self.run_is_free(layout, length, height) {
                    best = Some((score, layout));
                }
            });
        };
        f.points(|p, x, y| {
            if p != current {
                look(&buf[..n]);
                (n, current) = (0, p);
            } else if n == buf.len() {
                look(&buf);
                // Keep enough to find stretches across the cut.
                buf.copy_within(48.., 0);
                n = 16;
            }
            buf[n] = part.map(x, y);
            n += 1;
        });
        look(&buf[..n]);
        let (_, layout) = best?;
        each_cell(layout, length, height, |x0, y0, x1, y1| self.taken.take(x0, y0, x1, y1));
        Some(Label { kind: f.kind, name: f.name, face, layout, symbol: None })
    }

    fn run_is_free(&self, layout: Layout, length: i32, height: i32) -> bool {
        let mut free = true;
        each_cell(layout, length, height, |x0, y0, x1, y1| free = free && self.taken.free(x0, y0, x1, y1));
        free
    }

    /// Draw the labels. `put(x, y, black)` sets a pixel of the picture.
    pub fn paint(&self, font: &impl Font, mut put: impl FnMut(i32, i32, bool)) {
        // All patches first: they may touch a neighbour's edge.
        for black in [false, true] {
            for l in self.iter() {
                l.paint(font, black, &mut put);
            }
        }
    }

    pub fn paint_on(&self, font: &impl Font, picture: &mut Bitmap) {
        self.paint(font, |x, y, black| picture.set(x, y, black));
    }
}

/// Squares that a sloping name covers.
fn each_cell(layout: Layout, length: i32, height: i32, mut f: impl FnMut(i32, i32, i32, i32)) {
    let half = height / 2 + 1;
    let mut at = 0;
    while at < length {
        let end = (at + 8).min(length);
        match layout {
            Layout::Along { x, y, run, rise } => {
                let (x, y) = (i32::from(x), i32::from(y) + i32::from(rise) * at / i32::from(run).max(1));
                f(x + at, y - half, x + end, y + half);
            }
            Layout::Up { x, y, run, rise } => {
                let (x, y) = (i32::from(x) + i32::from(rise) * at / i32::from(run).max(1), i32::from(y));
                f(x - half, y - end, x + half, y - at);
            }
            _ => {}
        }
        at = end;
    }
}

/// Offer every straight stretch of a line, in 1/16 pixel, that is `need`
/// long in the direction of reading; lower scores are better.
fn candidates(p: &[(i32, i32)], need: i32, offer: &mut impl FnMut(i32, Layout)) {
    const STEP: i32 = 12 << 4;
    let edge = SIZE << 4;
    for i in 1..p.len() {
        let (a, b) = (p[i - 1], p[i]);
        let long = (b.0 - a.0).abs().max((b.1 - a.1).abs());
        if a.0.min(b.0) > edge || a.1.min(b.1) > edge || a.0.max(b.0) < 0 || a.1.max(b.1) < 0 {
            continue;
        }
        let between = |a: (i32, i32), b: (i32, i32), t: i32, of: i32| {
            let f = |a: i32, b: i32| a + ((i64::from(b - a) * i64::from(t)) / i64::from(of.max(1))) as i32;
            (f(a.0, b.0), f(a.1, b.1))
        };
        let mut t = 0;
        while t <= long {
            let start = between(a, b, t, long);
            t += STEP;
            if !(0..edge).contains(&start.0) || !(0..edge).contains(&start.1) {
                continue;
            }
            for upright in [true, false] {
                let get = |q: (i32, i32)| if upright { q.0 } else { q.1 };
                // Walk on until the name has room.
                let mut from = start;
                let end = p[i..].iter().enumerate().find_map(|(k, &q)| {
                    let (d0, d1) = ((get(from) - get(start)).abs(), (get(q) - get(start)).abs());
                    let r = (d1 >= need).then(|| (k, between(from, q, need - d0, d1 - d0)));
                    from = q;
                    r
                });
                let Some((k, end)) = end else { continue };
                let (dx, dy) = (end.0 - start.0, end.1 - start.1);
                let (main, other) = if upright { (dx, dy) } else { (dy, dx) };
                // Straight letters up to about 40 degrees, lying ones beyond.
                if if upright { other.abs() * 6 > main.abs() * 5 } else { other.abs() * 6 >= main.abs() * 7 } {
                    continue;
                }
                let bend = p[i..i + k].iter().map(|q| {
                    let c = i64::from(q.0 - start.0) * i64::from(dy) - i64::from(q.1 - start.1) * i64::from(dx);
                    (c.abs() / i64::from(main.abs().max(1))) as i32
                });
                let bend = bend.max().unwrap_or(0);
                if bend > 40 {
                    continue;
                }
                // Read from the left, or from below.
                let forward = if upright { main > 0 } else { main < 0 };
                let (s, e) = if forward { (start, end) } else { (end, start) };
                let px = |v: i32| (v >> 4) as i16;
                let middle = ((s.0 + e.0) / 2 - edge / 2).abs().max(((s.1 + e.1) / 2 - edge / 2).abs());
                let (run, rise) = if upright { (e.0 - s.0, e.1 - s.1) } else { (s.1 - e.1, e.0 - s.0) };
                let score = middle + 8 * bend + rise.abs() / 4 + if upright { 0 } else { 200 };
                // Half of the spare 4 pixels before the name.
                let (x, y) = if upright { (px(s.0) + 2, px(s.1)) } else { (px(s.0), px(s.1) - 2) };
                let (run, rise) = (px(run), px(rise));
                offer(score, if upright { Layout::Along { x, y, run, rise } } else { Layout::Up { x, y, run, rise } });
            }
        }
    }
}

impl Label<'_> {
    fn paint(&self, font: &impl Font, black: bool, put: &mut impl FnMut(i32, i32, bool)) {
        if let Some((x, y)) = self.symbol {
            symbol(self.kind, i32::from(x), i32::from(y), black, put);
        }
        let (above, below) = font.rows(self.face);
        // A letter at a position, turned a quarter to the left if `up`.
        let mut letter = |c: char, x: i32, y: i32, up: bool| {
            let mut dot = |dx: i32, dy: i32, black: bool| {
                let (x, y) = if up { (x + dy, y - dx) } else { (x + dx, y + dy) };
                put(x, y, black);
            };
            if black {
                font.pixels(self.face, c, &mut |dx, dy| dot(dx, dy, true));
            } else {
                // A clear patch, and a margin around accents and tails.
                for dx in -1..=font.advance(self.face, c) {
                    (-1..=above).for_each(|dy| dot(dx, dy, false));
                }
                font.pixels(self.face, c, &mut |dx, dy| {
                    (-1..=1).for_each(|a| (-1..=1).for_each(|b| dot(dx + a, dy + b, false)));
                });
            }
        };
        match self.layout {
            Layout::Bare => {}
            Layout::Block { x, y } => {
                let mut lines = [""; LINES];
                let n = wrap(font, self.face, self.name, &mut lines);
                for (i, line) in lines[..n].iter().enumerate() {
                    let mut pen = i32::from(x) - width(font, self.face, line) / 2;
                    for c in line.chars() {
                        letter(c, pen, i32::from(y) + i as i32 * (above + below + 1), false);
                        pen += font.advance(self.face, c);
                    }
                }
            }
            Layout::Along { x, y, run, rise } | Layout::Up { x, y, run, rise } => {
                let up = matches!(self.layout, Layout::Up { .. });
                let (x, y, run, rise) = (i32::from(x), i32::from(y), i32::from(run).max(1), i32::from(rise));
                let mut pen = 0;
                for c in self.name.chars() {
                    let w = font.advance(self.face, c);
                    let off = rise * (pen + w / 2) / run - above / 2;
                    if up {
                        letter(c, x + off, y - pen, true)
                    } else {
                        letter(c, x + pen, y + off, false)
                    }
                    pen += w;
                }
            }
        }
    }
}

/// The symbols: nine rows of nine pixels, the left one in bit 8.
#[rustfmt::skip]
fn art(kind: Kind) -> &'static [u16; 9] {
    match kind {
        // A ring for a town, seen from far.
        Kind::City | Kind::Town | Kind::Village | Kind::Suburb => &[
            0, 0, 0b000111000, 0b001000100, 0b001010100, 0b001000100, 0b000111000, 0, 0,
        ],
        Kind::Station => &[
            0b011111110, 0b100000001, 0b101111101, 0b101111101, 0b100000001, 0b101000101, 0b100000001, 0b011111110,
            0b010000010,
        ],
        Kind::Peak => &[
            0, 0b000010000, 0b000111000, 0b000111000, 0b001111100, 0b001111100, 0b011111110, 0b011111110, 0,
        ],
        Kind::Food => &[
            0b010101001, 0b010101011, 0b010101011, 0b011111011, 0b001110011, 0b000100011, 0b000100001, 0b000100001,
            0b000100001,
        ],
        Kind::Shop => &[
            0b000111000, 0b001000100, 0b001000100, 0b111111111, 0b111111111, 0b111111111, 0b111111111, 0b111111111,
            0b011111110,
        ],
        Kind::Lodging => &[
            0, 0b100000000, 0b100000000, 0b101100000, 0b101111110, 0b111111111, 0b100000001, 0b100000001, 0,
        ],
        Kind::Health => &[
            0b000111000, 0b000111000, 0b000111000, 0b111111111, 0b111111111, 0b111111111, 0b000111000, 0b000111000,
            0b000111000,
        ],
        Kind::Fountain => &[
            0b000010000, 0b000010000, 0b000111000, 0b001111100, 0b011111110, 0b011111110, 0b011111110, 0b001111100,
            0b000111000,
        ],
        Kind::Toilet => &[
            0b010000010, 0b111000111, 0b010000010, 0b111000111, 0b111001111, 0b111001111, 0b010000101, 0b010000101,
            0b010000101,
        ],
        _ => &[0, 0, 0b000111000, 0b001111100, 0b001111100, 0b001111100, 0b000111000, 0, 0],
    }
}

fn symbol(kind: Kind, x: i32, y: i32, black: bool, put: &mut impl FnMut(i32, i32, bool)) {
    for (row, bits) in (-HALF..).zip(art(kind)) {
        for col in (-HALF..=HALF).filter(|c| bits >> (HALF - c) & 1 != 0) {
            if black {
                put(x + col, y + row, true);
            } else {
                (-1..=1).for_each(|a| (-1..=1).for_each(|b| put(x + col + a, y + row + b, false)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::tests::{feature, named};

    /// Letters are boxes of 5 × 7 with a gap.
    struct Boxes;
    impl Font for Boxes {
        fn advance(&self, face: Face, _: char) -> i32 {
            if face == Face::Large { 8 } else { 6 }
        }
        fn rows(&self, _: Face) -> (i32, i32) {
            (7, 2)
        }
        fn pixels(&self, _: Face, c: char, put: &mut dyn FnMut(i32, i32)) {
            if c != ' ' {
                (0..5).for_each(|x| (0..7).for_each(|y| put(x, y)));
            }
        }
    }

    fn names<'a>(l: &Labels<'a>) -> Vec<&'a str> {
        l.iter().map(|l| l.name).collect()
    }

    /// Every label's black pixels.
    fn ink(l: &Labels) -> Vec<Vec<(i32, i32)>> {
        l.iter()
            .map(|l| {
                let mut v = Vec::new();
                l.paint(&Boxes, true, &mut |x, y, _| v.push((x, y)));
                v
            })
            .collect()
    }

    /// Many random points and lines, near the edges too.
    fn crowd(seed: u32) -> Vec<u8> {
        let mut s = seed;
        let mut next = |n: u32| {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((s >> 8) % n) as i32
        };
        // Sorted by kind, as in a file.
        let mut t: Vec<(Kind, Vec<u8>)> = Vec::new();
        for i in 0..60 {
            let name = &"Old Mill Lane North by the River Crossing"[..5 + next(35) as usize];
            let kind = [Kind::Street, Kind::Primary, Kind::River][i % 3];
            let mut p = (next(4400) - 150, next(4400) - 150);
            let step = (next(1200) - 600, next(1200) - 600);
            let line: Vec<_> = (0..6)
                .map(|_| {
                    p = (p.0 + step.0 + next(90) - 45, p.1 + step.1 + next(90) - 45);
                    p
                })
                .collect();
            t.push((kind, named(kind, &format!("{i} {name}"), &[&line])));
        }
        for i in 0..90 {
            let kind = [Kind::Town, Kind::Village, Kind::Food, Kind::Place, Kind::Toilet, Kind::Peak][i % 6];
            let at = (next(4096), next(4096));
            t.push((kind, named(kind, &format!("{i} Upper Place"), &[&[at]])));
        }
        t.sort_by_key(|f| f.0);
        t.into_iter().flat_map(|f| f.1).collect()
    }

    #[test]
    fn labels_stay_inside_and_apart() {
        let mut all = 0;
        for seed in 0..60 {
            let t = crowd(seed);
            for (zoom, part) in [(9, Part::default()), (15, Part::default()), (17, Part { deeper: 2, x: 1, y: 2 })] {
                let l = labels(&t, zoom, part, &Boxes);
                let ink = ink(&l);
                let mut used = std::collections::HashMap::new();
                for (i, v) in ink.iter().enumerate() {
                    assert!(!v.is_empty());
                    for &(x, y) in v {
                        assert!((0..SIZE).contains(&x) && (0..SIZE).contains(&y), "{x},{y} {:?}", l.list[i]);
                        for (a, b) in [(0, 0), (1, 0), (0, 1), (-1, 0), (0, -1)] {
                            let other = *used.entry((x + a, y + b)).or_insert(i);
                            assert!(other == i || (a, b) != (0, 0), "{:?} on {:?}", l.list[i], l.list[other]);
                        }
                    }
                }
                all += l.len;
            }
        }
        assert!(all > 1000, "only {all}");
    }

    #[test]
    fn important_names_go_first_and_long_ones_wrap() {
        let mut t = named(Kind::Town, "Great Ferrow on the Water", &[&[(2050, 2050)]]);
        t.extend(named(Kind::Food, "Corner Cafe", &[&[(2048, 2048)]]));
        let l = labels(&t, 17, Part { deeper: 0, x: 0, y: 0 }, &Boxes);
        assert_eq!(names(&l), ["Great Ferrow on the Water"]);
        let ink = ink(&l);
        let (x0, x1) = (ink[0].iter().map(|p| p.0).min().unwrap(), ink[0].iter().map(|p| p.0).max().unwrap());
        assert!(x1 - x0 <= 100 && (x0 + x1 - 256).abs() <= 5);
        assert_eq!(ink[0].iter().map(|p| p.1).max().unwrap() - ink[0].iter().map(|p| p.1).min().unwrap(), 16);
    }

    #[test]
    fn names_follow_their_road() {
        let name = "Station Road";
        let place = |line: &[(i32, i32)]| {
            let t = named(Kind::Primary, name, &[line]);
            let l = labels(&t, 15, Part::default(), &Boxes);
            l.iter().next().map(|l| l.layout)
        };
        // Level, rising to the right, drawn from right to left: all are read from the left.
        assert!(matches!(place(&[(0, 2048), (4096, 2048)]), Some(Layout::Along { y: 128, rise: 0, .. })));
        assert!(matches!(place(&[(4096, 1000), (0, 3000)]), Some(Layout::Along { rise: -40..=-30, .. })));
        assert!(matches!(place(&[(2048, 0), (2048, 4096)]), Some(Layout::Up { x: 128, rise: 0, .. })));
        // Too short, and too crooked.
        assert_eq!(place(&[(1000, 1000), (2000, 1000)]), None);
        let zigzag: Vec<_> = (0..40).map(|i| (i * 100, 2000 + i % 2 * 200)).collect();
        assert_eq!(place(&zigzag), None);
        // A gentle curve is straight enough somewhere.
        let curve: Vec<_> = (0..80).map(|i| (i * 50, 1000 + i * i / 4)).collect();
        assert!(place(&curve).is_some());
    }

    #[test]
    fn a_station_is_named_once_but_shops_are_not() {
        let twice = |kind| {
            let mut t = named(kind, "Mill", &[&[(1000, 1000)]]);
            t.extend(named(kind, "Mill", &[&[(3000, 3000)]]));
            labels(&t, 17, Part { deeper: 0, x: 0, y: 0 }, &Boxes).iter().count()
        };
        assert_eq!((twice(Kind::Station), twice(Kind::Shop)), (1, 2));
    }

    #[test]
    fn a_lake_is_named_when_there_is_room() {
        let t = named(Kind::Lake, "Lake Orrin", &[&[(2048, 2048), (2048 + 500, 2048 + 300)]]);
        assert!(names(&labels(&t, 15, Part::default(), &Boxes)).is_empty());
        assert_eq!(names(&labels(&t, 16, Part { deeper: 1, x: 1, y: 1 }, &Boxes)), ["Lake Orrin"]);
    }

    #[test]
    fn damaged_tiles_never_panic() {
        let good = crowd(5);
        let mut s = 1u32;
        for i in 0..400 {
            let mut t = good.clone();
            for _ in 0..1 + i % 9 {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = (s >> 8) as usize % t.len();
                t[at] = s as u8;
            }
            t.extend(feature(Kind::Street, &[&[(i32::MIN / 2, i32::MAX / 2), (i32::MAX / 2, 0)]]));
            for deeper in [0, 3, 200] {
                let part = Part { deeper, x: 1, y: 65_535 };
                let mut b = Bitmap::WHITE;
                labels(&t, 17, part, &Boxes).paint_on(&Boxes, &mut b);
            }
        }
    }
}

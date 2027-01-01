//! Drawing on a [`Surface`]: clipping, shapes, fills, text.
//!
//! Shapes are defined pixel for pixel by the design packet, whose tool draws
//! with Pillow. Rounded corners and wide lines therefore follow the same
//! rounding as Pillow's, in whole numbers.

use crate::font::Font;
use crate::geom::Rect;
use crate::image::Image;
use crate::surface::{Extent, Sideways, Surface, Told};
use core::ops::Range;

/// Black or white.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ink {
    Black,
    White,
}

impl Ink {
    const fn bits(self) -> u32 {
        match self {
            Ink::Black => u32::MAX,
            Ink::White => 0,
        }
    }

    /// The other colour.
    #[must_use]
    pub const fn flip(self) -> Ink {
        match self {
            Ink::Black => Ink::White,
            Ink::White => Ink::Black,
        }
    }
}

/// The packet's five fills. Never put text on one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fill {
    /// Parks, weekend columns.
    P12,
    /// Water, chart areas, a selected range.
    P25,
    /// Scrim, disabled.
    P50,
    /// Buildings, busy time.
    Hatch,
    /// An area being fetched.
    Lines,
}

impl Fill {
    /// 32 pixels of row `y` from column `x`; set bits are black. The pattern
    /// hangs on the screen, so neighbouring areas join without a seam.
    #[must_use]
    pub const fn row(self, x: i32, y: i32) -> u32 {
        const EVERY_4TH: u32 = 0x8888_8888;
        match self {
            Fill::P50 => 0xAAAA_AAAAu32.rotate_left(((x + y) & 1) as u32),
            Fill::P25 => EVERY_4TH.rotate_left(((x + 2 * (y & 1)) & 3) as u32),
            Fill::P12 if y & 1 == 0 => EVERY_4TH.rotate_left(((x + (y & 2)) & 3) as u32),
            Fill::P12 => 0,
            Fill::Hatch => EVERY_4TH.rotate_left(((x + y) & 3) as u32),
            Fill::Lines if y.rem_euclid(3) == 0 => u32::MAX,
            Fill::Lines => 0,
        }
    }
}

/// Walks a quarter circle of diameter `d` (in steps of half a pixel, so that
/// even and odd diameters are both exact), from the widest row outwards, and
/// yields its pixels. At each step it takes the neighbour closest to the
/// circle.
struct Quarter {
    d: i64,
    at: Option<(i64, i64)>,
}

impl Quarter {
    fn new(d: i32) -> Self {
        let d = i64::from(d);
        Self { d, at: (d >= 0).then_some((d, d % 2)) }
    }
}

impl Iterator for Quarter {
    type Item = (i32, i32);

    fn next(&mut self) -> Option<(i32, i32)> {
        let (x, y) = self.at?;
        let off = |(x, y): (i64, i64)| (x * x + y * y - self.d * self.d).abs();
        self.at = if x == self.d % 2 && y == self.d {
            None
        } else {
            let mut best = (x, y + 2);
            if x > 1 {
                for p in [(x - 2, y + 2), (x - 2, y)] {
                    if off(p) < off(best) {
                        best = p;
                    }
                }
            }
            Some(best)
        };
        Some((x as i32, y as i32))
    }
}

/// The largest circle that is walked around; about the screen's height.
/// Larger ones are worked out row by row, so that one of any size costs no
/// more than its rows on the screen.
const WALKED: i32 = 320;

/// The corners of a round shape: which columns of each row belong to the line.
/// `d` is one less than the corner circle's diameter, `t` the line's
/// thickness.
struct Corners {
    d: i32,
    t: i32,
    /// Outer and inner end by row, for a circle that was walked; -1 is none.
    rows: [(i16, i16); WALKED as usize / 2 + 1],
}

impl Corners {
    fn new(d: i32, t: i32) -> Self {
        let mut rows = [(0, -1); WALKED as usize / 2 + 1];
        if d <= WALKED {
            let row = |y: i32| ((d - y) / 2) as usize;
            // From the widest row outwards: the first pixel of a row is the
            // outer end, the last one of the inner circle the inner end.
            let mut last = -1;
            for (x, y) in Quarter::new(d) {
                if y != last {
                    rows[row(y)].0 = ((d - x) / 2) as i16;
                    last = y;
                }
            }
            for (x, y) in Quarter::new(d.saturating_sub((t.max(1) - 1).saturating_mul(2))) {
                rows[row(y)].1 = ((d - x) / 2) as i16;
            }
        }
        Self { d, t, rows }
    }

    /// The first and the last column of row `k` from the top. No last one
    /// where the line runs on to the opposite corner.
    fn row(&self, k: i32) -> (i32, Option<i32>) {
        if self.d <= WALKED {
            let (outer, inner) = self.rows.get(k as usize).copied().unwrap_or((0, -1));
            return (outer.into(), (inner >= 0).then_some(inner.into()));
        }
        // Half the width of a circle at `y`, both in half pixels.
        let half = |d: i64, y: i64| ((d * d - y * y).max(0) as u64).isqrt() as i64;
        let (d, y) = (i64::from(self.d), i64::from(self.d) - 2 * i64::from(k));
        let column = |x: i64| ((d - x + 1) / 2) as i32;
        let within = d - 2 * (i64::from(self.t) - 1);
        // A row is two half pixels high: the circle enters it at its lower
        // edge and leaves it at the upper one.
        let outer = column(half(d, y - 1));
        let inner = (y + 2 <= within).then(|| (column(half(within, y + 1)) - 1).max(outer));
        (outer, inner)
    }
}

/// `a / b` rounded to the nearest whole number; halves go up or down.
fn round_div(a: i64, b: i64, half_up: bool) -> i64 {
    let (a, b) = if b < 0 { (-a, -b) } else { (a, b) };
    // Pillow rounds halves away from zero ("up") or towards it ("down").
    let (sign, a) = if a < 0 { (-1, -a) } else { (1, a) };
    sign * if half_up { (2 * a + b).div_euclid(2 * b) } else { (2 * a - b + 2 * b - 1).div_euclid(2 * b) }
}

/// A clipped view of a surface. Coordinates may lie anywhere; what is outside
/// the clip is not drawn. Text is placed by the top of its capitals.
pub struct Canvas<'a> {
    surface: Option<&'a mut dyn Surface>,
    clip: Rect,
    dx: i32,
    dy: i32,
    large: bool,
}

impl<'a> Canvas<'a> {
    pub fn new(surface: &'a mut dyn Surface) -> Self {
        let (w, h) = surface.size();
        Self { surface: Some(surface), clip: Rect::new(0, 0, w, h), dx: 0, dy: 0, large: false }
    }

    /// A canvas that measures but draws nothing.
    #[must_use]
    pub const fn blank() -> Self {
        Self { surface: None, clip: Rect::new(0, 0, 0, 0), dx: 0, dy: 0, large: false }
    }

    /// The same canvas for a while.
    pub fn lend(&mut self) -> Canvas<'_> {
        let surface = self.surface.as_deref_mut().map(|s| s as &mut dyn Surface);
        Canvas { surface, clip: self.clip, dx: self.dx, dy: self.dy, large: self.large }
    }

    /// The same canvas for large text or for normal one.
    #[must_use]
    pub fn sized(mut self, large: bool) -> Self {
        self.large = large;
        self
    }

    /// Text is to be large where there is room for it.
    #[must_use]
    pub fn is_large(&self) -> bool {
        self.large
    }

    /// `font`, or the one in its place with large text.
    #[must_use]
    pub fn face(&self, font: &'static Font) -> &'static Font {
        if self.large { font.larger() } else { font }
    }

    /// The same for a text that has `w` pixels. One that is whole only in the
    /// normal size stays normal: large text must not hide anything.
    #[must_use]
    pub fn face_for(&self, font: &'static Font, s: &str, w: i32) -> &'static Font {
        let face = self.face(font);
        if self.large && face.width(s) > w && font.width(s) <= w { font } else { face }
    }

    fn whole_face(&self, font: &'static Font, s: &str, w: i32) -> &'static Font {
        let face = self.face(font);
        if self.large && face.width(s) <= w { face } else { font }
    }

    /// The height of rows that are `h` high with normal text, in a list that is
    /// `area` high. Large ones fill it as well as they can.
    #[must_use]
    pub fn row_height(&self, h: i32, area: i32) -> i32 {
        use crate::tokens::layout::{ROW_LARGE, ROW_LARGE_COMPACT};
        let (least, usual) = match h {
            24..30 => (ROW_LARGE_COMPACT - 3, ROW_LARGE_COMPACT),
            30..ROW_LARGE => (ROW_LARGE - 4, ROW_LARGE),
            _ => return h,
        };
        if !self.large { h } else { (area / (area / least).max(1)).clamp(least, usual) }
    }

    /// Where the two lines of a row lie, for [`Canvas::label`]: `normal` from
    /// its top, or with large text spread over the row.
    #[must_use]
    pub fn two_lines(&self, r: Rect, normal: (i32, i32)) -> (i32, i32) {
        use crate::font::{LARGE, SMALL, UI};
        if !self.large {
            return (r.y + normal.0, r.y + normal.1);
        }
        // More room below than above, for what hangs down from the letters.
        let free = (r.h - LARGE.cap - UI.cap).max(11);
        let first = r.y + free / 4;
        let second = first + LARGE.cap + free * 4 / 11;
        (first + (LARGE.cap - UI.cap) / 2, second + (UI.cap - SMALL.cap) / 2)
    }

    /// Draws text in at most `w` pixels, in the size that the owner wants, or
    /// in the normal one if it is whole only then. `y` is the top of the
    /// capitals in `font`; larger ones have the same middle. Returns where the
    /// pen ends.
    #[allow(clippy::too_many_arguments)]
    pub fn label(&mut self, x: i32, y: i32, w: i32, s: &str, font: &'static Font, ink: Ink) -> i32 {
        let face = self.face_for(font, s, w);
        self.text_fit(x, y - (face.cap - font.cap) / 2, w, s, face, ink)
    }

    /// The same for a text that ends at `x` and is never shortened: large only
    /// within `w` pixels. Returns where it starts.
    #[allow(clippy::too_many_arguments)]
    pub fn label_right(&mut self, x: i32, y: i32, w: i32, s: &str, font: &'static Font, ink: Ink) -> i32 {
        let face = self.whole_face(font, s, w);
        self.text_right(x, y - (face.cap - font.cap) / 2, s, face, ink)
    }

    /// The same for one that is centred on `x`.
    #[allow(clippy::too_many_arguments)]
    pub fn label_centre(&mut self, x: i32, y: i32, w: i32, s: &str, font: &'static Font, ink: Ink) {
        let face = self.whole_face(font, s, w);
        self.text_centre(x, y - (face.cap - font.cap) / 2, s, face, ink);
    }

    /// Two texts on one line, at its left and its right end: both large, or one
    /// of them, or none, as there is room. Only the left one is ever shortened.
    pub fn label_ends(
        &mut self,
        (from, to): (i32, i32),
        y: i32,
        [left, right]: [&str; 2],
        [a, b]: [&'static Font; 2],
        ink: Ink,
    ) {
        const APART: i32 = 10;
        let whole = |a: &Font, b: &Font| a.width(left) + APART + b.width(right) <= to - from;
        let pairs = [(self.face(a), self.face(b)), (self.face(a), b), (a, self.face(b))];
        let (f, g) = pairs.into_iter().find(|p| whole(p.0, p.1)).unwrap_or((a, b));
        let end = self.text_right(to, y + (a.cap - g.cap) / 2, right, g, ink);
        self.text_fit(from, y - (f.cap - a.cap) / 2, end - APART - from, left, f, ink);
    }

    /// The area that can be drawn on, in this canvas's coordinates.
    #[must_use]
    pub fn clip(&self) -> Rect {
        self.clip.moved(-self.dx, -self.dy)
    }

    /// Draws with everything outside `r` cut off.
    pub fn clipped<R>(&mut self, r: Rect, draw: impl FnOnce(&mut Self) -> R) -> R {
        let old = self.set_clip(r);
        let out = draw(self);
        self.restore_clip(old);
        out
    }

    /// Draws with the origin moved by `(dx, dy)`.
    pub fn shifted<R>(&mut self, dx: i32, dy: i32, draw: impl FnOnce(&mut Self) -> R) -> R {
        self.shift(dx, dy);
        let out = draw(self);
        self.shift(-dx, -dy);
        out
    }

    pub(crate) fn set_clip(&mut self, r: Rect) -> Rect {
        let old = self.clip;
        self.clip = old.intersect(&r.moved(self.dx, self.dy));
        old
    }

    pub(crate) fn restore_clip(&mut self, old: Rect) {
        self.clip = old;
    }

    pub(crate) fn shift(&mut self, dx: i32, dy: i32) {
        self.dx += dx;
        self.dy += dy;
    }

    /// Draws up to 32 pixels of a row; the top bit is the pixel at `x`.
    #[inline]
    pub fn bits(&mut self, x: i32, y: i32, mask: u32, black: u32) {
        let (x, y) = (x.saturating_add(self.dx), y.saturating_add(self.dy));
        let c = self.clip;
        if y < c.y || y >= c.bottom() || x >= c.right() || x <= c.x - 32 {
            return;
        }
        let skip = (c.x - x).max(0);
        let (x, mut mask, black) = (x + skip, mask << skip, black << skip);
        let over = x + 32 - c.right();
        if over > 0 {
            mask &= u32::MAX << over;
        }
        if mask != 0
            && let Some(s) = &mut self.surface
        {
            s.write(x, y, mask, black);
        }
    }

    /// Calls `f` for each group of up to 32 pixels of `r` that can be seen,
    /// with its place and mask.
    fn groups(&mut self, r: Rect, mut f: impl FnMut(&mut Self, i32, i32, u32)) {
        let r = r.intersect(&self.clip());
        for y in r.y..r.bottom() {
            let mut x = r.x;
            while x < r.right() {
                let n = (r.right() - x).min(32);
                f(self, x, y, u32::MAX << (32 - n));
                x += n;
            }
        }
    }

    pub fn fill(&mut self, r: Rect, ink: Ink) {
        self.groups(r, |c, x, y, m| c.bits(x, y, m, ink.bits()));
    }

    /// Fills `r` with a pattern, black and white.
    pub fn pattern(&mut self, r: Rect, fill: Fill) {
        let (dx, dy) = (self.dx, self.dy);
        self.groups(r, |c, x, y, m| c.bits(x, y, m, fill.row(x + dx, y + dy)));
    }

    /// Dims `r`: every other pixel turns white. Scrims and disabled controls.
    pub fn fade(&mut self, r: Rect) {
        let (dx, dy) = (self.dx, self.dy);
        self.groups(r, |c, x, y, m| c.bits(x, y, m & !Fill::P50.row(x + dx, y + dy), 0));
    }

    /// Swaps black and white in `r`.
    pub fn invert(&mut self, r: Rect) {
        let (dx, dy) = (self.dx, self.dy);
        self.groups(r, |c, x, y, m| {
            let old = c.surface.as_ref().map_or(0, |s| s.read(x + dx, y + dy));
            c.bits(x, y, m, !old);
        });
    }

    /// A horizontal line of `w` pixels.
    pub fn hline(&mut self, x: i32, y: i32, w: i32) {
        self.fill(Rect::new(x, y, w, 1), Ink::Black);
    }

    /// A dotted horizontal line: every other pixel, starting at `x`.
    pub fn dots(&mut self, x: i32, y: i32, w: i32, ink: Ink) {
        let clip = self.clip();
        let from = clip.x.saturating_sub(x).max(0) / 32 * 32;
        for i in (from..w.min(clip.right().saturating_sub(x))).step_by(32) {
            let n = (w - i).min(32);
            self.bits(x + i, y, 0xAAAA_AAAA & u32::MAX << (32 - n), ink.bits());
        }
    }

    /// A dotted vertical line.
    pub fn dots_down(&mut self, x: i32, y: i32, h: i32, ink: Ink) {
        for j in self.rows(y, h).filter(|j| j % 2 == 0) {
            self.bits(x, y + j, 1 << 31, ink.bits());
        }
    }

    /// Outline of thickness `t`, inside `r`.
    pub fn frame(&mut self, r: Rect, t: i32, ink: Ink) {
        self.fill(Rect::new(r.x, r.y, r.w, t.min(r.h)), ink);
        self.fill(Rect::new(r.x, r.bottom() - t.min(r.h), r.w, t.min(r.h)), ink);
        self.fill(Rect::new(r.x, r.y, t.min(r.w), r.h), ink);
        self.fill(Rect::new(r.right() - t.min(r.w), r.y, t.min(r.w), r.h), ink);
    }

    /// Those of `h` rows from `y` on that can be seen, counted from `y`. A
    /// shape may be far larger than the screen.
    fn rows(&self, y: i32, h: i32) -> Range<i32> {
        let clip = self.clip();
        clip.y.saturating_sub(y).max(0)..clip.bottom().saturating_sub(y).min(h)
    }

    /// A filled rectangle with rounded corners.
    pub fn round(&mut self, r: Rect, radius: i32, ink: Ink) {
        let d = radius.saturating_mul(2).min(r.w - 1).min(r.h - 1).max(0);
        let corners = Corners::new(d, 1);
        for j in self.rows(r.y, r.h) {
            let k = j.min(r.h - 1 - j);
            let cut = if k <= d / 2 { corners.row(k).0 } else { 0 };
            self.fill(Rect::new(r.x + cut, r.y + j, r.w - 2 * cut, 1), ink);
        }
    }

    /// The outline of a rounded rectangle, `t` pixels thick, inside `r`.
    pub fn round_frame(&mut self, r: Rect, radius: i32, t: i32, ink: Ink) {
        let d = radius.saturating_mul(2).min(r.w - 1).min(r.h - 1).max(0);
        let corners = Corners::new(d, t);
        for j in self.rows(r.y, r.h) {
            let k = j.min(r.h - 1 - j);
            let (outer, inner) = if k <= d / 2 { corners.row(k) } else { (0, Some(t - 1)) };
            let y = r.y + j;
            match inner {
                Some(inner) if k >= t && inner < r.w - inner => {
                    let w = inner - outer + 1;
                    self.fill(Rect::new(r.x + outer, y, w, 1), ink);
                    self.fill(Rect::new(r.right() - outer - w, y, w, 1), ink);
                }
                _ => self.fill(Rect::new(r.x + outer, y, r.w - 2 * outer, 1), ink),
            }
        }
    }

    /// A rounded box: `paper` inside, an outline of `t` pixels in `ink`.
    pub fn card(&mut self, r: Rect, radius: i32, t: i32, ink: Ink, paper: Ink) {
        self.round(r, radius, paper);
        self.round_frame(r, radius, t, ink);
    }

    /// A filled circle with the diameter of `r`'s shorter side.
    pub fn disc(&mut self, r: Rect, ink: Ink) {
        self.round(r, r.w.min(r.h), ink);
    }

    /// A circle's outline, `t` pixels thick.
    pub fn ring(&mut self, r: Rect, t: i32, ink: Ink) {
        self.round_frame(r, r.w.min(r.h), t, ink);
    }

    /// A straight line `t` pixels wide between two pixels.
    pub fn line(&mut self, (x0, y0): (i32, i32), (x1, y1): (i32, i32), t: i32, ink: Ink) {
        const FAR: i32 = 1 << 14;
        let far = |v: i32| v.clamp(-FAR, FAR);
        let (x0, y0, x1, y1) = (far(x0), far(y0), far(x1), far(y1));
        let (dx, dy) = (i64::from(x1 - x0), i64::from(y1 - y0));
        if t <= 1 || (dx == 0 && dy == 0) {
            return self.thin_line((x0, y0), (x1, y1), ink);
        }
        // The corners of the line, seen as a rectangle, in whole pixels.
        let len = (((dx * dx + dy * dy) as u64) << 32).isqrt() as i64;
        let (more, less) = (i64::from(t / 2), i64::from((t - 1) / 2));
        let side = |k: i64, d: i64, up: bool| round_div((k * d) << 16, len, up) as i32;
        let (ax, bx) = (side(less, dy, false), side(more, dy, false));
        let (ay, by) = (side(less, dx, true), side(more, dx, true));
        self.quad([(x0 - ax, y0 + by), (x1 - ax, y1 + by), (x1 + bx, y1 - ay), (x0 + bx, y0 - ay)], ink);
    }

    /// Bresenham's line: along its longer side `a` it takes every pixel, and
    /// goes `(2 n b + a) / 2 a` to the side after `n` of them. So it can begin
    /// where it comes into view.
    fn thin_line(&mut self, (x, y): (i32, i32), (x1, y1): (i32, i32), ink: Ink) {
        let (dx, dy) = ((x1 - x).abs(), (y1 - y).abs());
        let (sx, sy) = ((x1 - x).signum(), (y1 - y).signum());
        let (clip, flat) = (self.clip(), dx >= dy);
        let (a, b) = if flat { (dx, dy) } else { (dy, dx) };
        let (at, step, from, to) = if flat { (x, sx, clip.x, clip.right()) } else { (y, sy, clip.y, clip.bottom()) };
        let seen = match step {
            0 => 0..1,
            1 => from.saturating_sub(at)..to.saturating_sub(at),
            _ => at.saturating_sub(to).saturating_add(1)..at.saturating_sub(from).saturating_add(1),
        };
        for n in seen.start.max(0)..seen.end.min(a + 1) {
            let (n64, a64) = (i64::from(n), i64::from(a.max(1)));
            let m = ((2 * n64 * i64::from(b) + a64) / (2 * a64)) as i32;
            let (i, j) = if flat { (n, m) } else { (m, n) };
            self.bits(x + sx * i, y + sy * j, 1 << 31, ink.bits());
        }
    }

    /// Fills a four-cornered shape without dents. A corner given twice makes
    /// a triangle.
    pub fn quad(&mut self, p: [(i32, i32); 4], ink: Ink) {
        // Farther away the numbers below would not hold the products.
        let far = |v: i32| v.clamp(-(1 << 24), 1 << 24);
        let p = p.map(|(x, y)| (far(x), far(y)));
        let top = p.iter().map(|p| p.1).min().unwrap_or(0);
        let bottom = p.iter().map(|p| p.1).max().unwrap_or(0);
        for y in self.rows(top, (bottom - top).saturating_add(1)).map(|j| top + j) {
            let (mut l, mut r) = (i32::MAX, i32::MIN);
            for i in 0..4 {
                let ((x0, y0), (x1, y1)) = (p[i], p[(i + 1) % 4]);
                if y < y0.min(y1) || y > y0.max(y1) {
                    continue;
                }
                if y0 == y1 {
                    (l, r) = (l.min(x0.min(x1)), r.max(x0.max(x1)));
                    continue;
                }
                let n = i64::from(y1 - y0);
                let at = i64::from(x0) * n + i64::from(y - y0) * i64::from(x1 - x0);
                l = l.min(round_div(at, n, true) as i32);
                r = r.max(round_div(at, n, false) as i32);
            }
            if l <= r {
                self.fill(Rect::new(l, y, r - l + 1, 1), ink);
            }
        }
    }

    /// Lines from point to point.
    pub fn polyline(&mut self, points: impl IntoIterator<Item = (i32, i32)>, t: i32, ink: Ink) {
        let mut last = None;
        for p in points {
            if let Some(q) = last {
                self.line(q, p, t, ink);
            }
            last = Some(p);
        }
    }

    /// Copies a picture, black and white, with rows of `words` groups of 32
    /// pixels each.
    pub fn bitmap(&mut self, x: i32, y: i32, words: usize, bits: &[u32]) {
        let clip = self.clip();
        // The word after the row is white.
        let word = |row: &[u32], i: i32| usize::try_from(i).ok().and_then(|i| row.get(i)).copied().unwrap_or(0);
        for (j, row) in bits.chunks_exact(words.max(1)).enumerate() {
            let y = y + j as i32;
            if !(clip.y..clip.bottom()).contains(&y) {
                continue;
            }
            let (mut at, to) = (clip.x.max(x), clip.right().min(x + 32 * words as i32));
            while at < to {
                let (i, s) = ((at - x) / 32, (at - x) % 32);
                let v = if s == 0 { word(row, i) } else { word(row, i) << s | word(row, i + 1) >> (32 - s) };
                self.bits(at, y, u32::MAX << (32 - (to - at).min(32)), v);
                at += 32;
            }
        }
    }

    /// Width and height of the surface; nothing without one.
    #[must_use]
    pub fn size(&self) -> (i32, i32) {
        self.surface.as_ref().map_or((0, 0), |s| s.size())
    }

    /// Draws on the whole surface as if it were held [`Sideways`], without
    /// this canvas's clip.
    pub fn sideways(&mut self, draw: impl FnOnce(&mut Canvas<'_>)) {
        if let Some(s) = self.surface.as_deref_mut() {
            draw(&mut Canvas::new(&mut Sideways::new(s)).sized(self.large));
        }
    }

    /// Draws a picture's black pixels in `ink`; the rest stays.
    pub fn image(&mut self, x: i32, y: i32, im: &Image, ink: Ink) {
        for j in 0..im.h {
            for i in (0..im.w).step_by(32) {
                self.bits(x + i, y + j, im.row(i, j), ink.bits());
            }
        }
    }

    /// Draws one line of text with its capitals' top at `y`; returns where
    /// the pen ends.
    pub fn text(&mut self, x: i32, y: i32, s: &str, font: &Font, ink: Ink) -> i32 {
        self.one_line(x, y, s, font, ink, false)
    }

    /// The same for a line of a longer text: all but the first go on with it.
    pub(crate) fn one_line(&mut self, x: i32, y: i32, s: &str, font: &Font, ink: Ink, goes_on: bool) -> i32 {
        let end = self.quiet_text(x, y, s, font, ink);
        self.tell_text(Rect::new(x, y, end - x, font.cap.max(1)), s, goes_on);
        end
    }

    /// The same for what a screen reader leaves out: the clock, the letters of
    /// keys, and secrets.
    pub fn quiet_text(&mut self, x: i32, y: i32, s: &str, font: &Font, ink: Ink) -> i32 {
        let clip = self.clip();
        let mut pen = x;
        for c in s.chars() {
            let g = font.glyph(c);
            if pen < clip.right() && pen + g.dx + g.w > clip.x {
                for j in 0..g.h {
                    for i in (0..g.w).step_by(32) {
                        self.bits(pen + g.dx + i, y + g.dy + j, g.row(i, j), ink.bits());
                    }
                }
            }
            pen += g.advance;
        }
        pen
    }

    /// Tells a screen reader what is drawn at `at`, if any of it can be seen.
    pub fn tell<'t>(&mut self, at: Rect, what: impl FnOnce(Rect) -> Told<'t>) {
        let at = at.moved(self.dx, self.dy);
        if let Some(s) = &mut self.surface
            && !at.intersect(&self.clip).is_empty()
        {
            s.tell(what(at));
        }
    }

    /// A screen reader listens.
    #[must_use]
    pub fn is_heard(&self) -> bool {
        self.surface.as_ref().is_some_and(|s| s.is_heard())
    }

    /// Tells it a line that was drawn letter by letter: see [`Told::Line`].
    pub fn tell_line(&mut self, at: Rect, text: &str, number: u64, here: bool) {
        self.tell(at, |at| Told::Line { at, text, number, here });
    }

    /// Tells it that `area` shows a part of `all` pixels, from `first` on. `row`
    /// is the height of a row, or 0 for a text.
    pub fn tell_part(&mut self, area: Rect, row: i32, first: i32, all: i32) {
        let (is_top, is_end) = (first <= 0, first + area.h / row.max(1) * row.max(1) >= all);
        self.tell(area, |at| Told::View { at, part: Extent { group: 0, first, row, across: 1, is_top, is_end } });
    }

    /// The same for page `page` of `pages`, which are turned as a whole.
    pub fn tell_page(&mut self, area: Rect, page: i32, pages: i32) {
        // No line of a page is on the next one.
        let (first, is_top, is_end) = (page.saturating_mul(area.h), page <= 1, page >= pages);
        self.tell(area, |at| Told::View { at, part: Extent { group: 0, first, row: 0, across: 1, is_top, is_end } });
    }

    /// Draws a password or a code. A screen reader only says that it is there.
    pub fn secret(&mut self, x: i32, y: i32, s: &str, font: &Font, ink: Ink) -> i32 {
        let end = self.quiet_text(x, y, s, font, ink);
        self.tell_hidden(Rect::new(x, y, end - x, font.cap.max(1)), s, true);
        end
    }

    /// The same for what was drawn already, or stands behind dots. `apart`: it
    /// is in no field and no list, so that the focus cannot go there.
    pub fn tell_hidden(&mut self, at: Rect, text: &str, apart: bool) {
        if !text.is_empty() {
            self.tell(at, |at| Told::Hidden { at, text, apart });
        }
    }

    fn tell_text(&mut self, at: Rect, text: &str, goes_on: bool) {
        self.tell(at, |at| Told::Text { at, text, goes_on });
    }

    /// Text that ends at `x`; returns where it starts.
    pub fn text_right(&mut self, x: i32, y: i32, s: &str, font: &Font, ink: Ink) -> i32 {
        let left = x - font.width(s);
        self.text(left, y, s, font, ink);
        left
    }

    /// Text centred on `x`.
    pub fn text_centre(&mut self, x: i32, y: i32, s: &str, font: &Font, ink: Ink) {
        self.text(x - font.width(s) / 2, y, s, font, ink);
    }

    /// Text in at most `w` pixels, shortened with "…"; returns where the pen
    /// ends. A screen reader hears all of it.
    pub fn text_fit(&mut self, x: i32, y: i32, w: i32, s: &str, font: &Font, ink: Ink) -> i32 {
        let end = self.quiet_fit(x, y, w, s, font, ink);
        self.tell_text(Rect::new(x, y, end - x, font.cap.max(1)), s, false);
        end
    }

    /// The same for what a screen reader leaves out.
    pub fn quiet_fit(&mut self, x: i32, y: i32, w: i32, s: &str, font: &Font, ink: Ink) -> i32 {
        let (head, dots) = font.fit(s, w);
        let end = self.quiet_text(x, y, head, font, ink);
        if dots { self.quiet_text(end, y, "…", font, ink) } else { end }
    }

    /// Text broken into lines of at most `w` pixels, `lead` pixels apart;
    /// returns the `y` after the last line.
    #[allow(clippy::too_many_arguments)]
    pub fn paragraph(&mut self, x: i32, mut y: i32, w: i32, lead: i32, s: &str, font: &Font, ink: Ink) -> i32 {
        for (i, line) in font.lines(s, w).enumerate() {
            self.one_line(x, y, line, font, ink, i > 0);
            y += lead;
        }
        y
    }

    /// The same in the size that the owner wants, if the large one ends above
    /// `bottom`. `lead` is for the normal size.
    #[allow(clippy::too_many_arguments)]
    pub fn prose(
        &mut self,
        (x, y): (i32, i32),
        w: i32,
        lead: i32,
        s: &str,
        font: &'static Font,
        ink: Ink,
        bottom: i32,
    ) -> i32 {
        let (face, wide) = (self.face(font), lead + self.face(font).cap - font.cap);
        // What hangs down from the last line has to be above it too.
        let end = |n: usize| y + wide * (n as i32 - 1) + face.cap + 3;
        if self.large && end(face.lines(s, w).count()) <= bottom {
            self.paragraph(x, y, w, wide, s, face, ink)
        } else {
            self.paragraph(x, y, w, lead, s, font, ink)
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::surface::{Panel, WORDS};
    use crate::tokens::screen::{HEIGHT, WIDTH};
    use std::vec;

    fn px(w: &mut [u32; WORDS], x: i32, y: i32) -> bool {
        Panel(w).read(x, y) >> 31 != 0
    }

    /// The fills as `design/tools/px.py` defines them.
    #[test]
    fn fills_match_their_definition() {
        for y in 0..12 {
            for x in 0..12 {
                let on = |f: Fill| f.row(x, y) >> 31 != 0;
                assert_eq!(on(Fill::P50), (x + y) % 2 == 0);
                assert_eq!(on(Fill::P25), (x + y % 2 * 2) % 4 == 0);
                assert_eq!(on(Fill::P12), (x % 4 == 0 && y % 4 == 0) || (x % 4 == 2 && y % 4 == 2));
                assert_eq!(on(Fill::Hatch), (x + y) % 4 == 0);
                assert_eq!(on(Fill::Lines), y % 3 == 0);
                assert_eq!(Fill::P12.row(x, y) << 5 >> 31, Fill::P12.row(x + 5, y) >> 31);
            }
        }
    }

    #[test]
    fn a_bitmap_lands_where_it_should_at_every_offset() {
        // 64 by 3 pixels of no pattern.
        let bits = [0x8123_4567, 0x89ab_cdef, 0xfedc_ba98, 0x7654_3211, 0x0f0f_1234, 0x5a5a_8001];
        let clip = Rect::new(10, 5, 90, 40);
        for (x, y) in [(10, 5), (11, 6), (-20, 4), (41, 43), (70, 20), (-60, 10), (10, -2), (300, 10), (69, 44)] {
            let mut w = [0; WORDS];
            let mut p = Panel(&mut w);
            let mut c = Canvas::new(&mut p);
            c.clipped(clip, |c| c.bitmap(x, y, 2, &bits));
            for py in 0..60 {
                for px_ in 0..120 {
                    let (i, j) = (px_ - x, py - y);
                    let inside = clip.contains(crate::geom::Point::new(px_, py));
                    let there = inside && (0..64).contains(&i) && (0..3).contains(&j);
                    // What is not touched stays black here.
                    let want = !there || bits[(j * 2 + i / 32) as usize] << (i % 32) >> 31 != 0;
                    assert_eq!(px(&mut w, px_, py), want, "{x} {y}: {px_} {py}");
                }
            }
        }
    }

    /// Whatever is drawn, wherever: nothing outside the clip changes.
    #[test]
    fn nothing_leaves_the_clip() {
        let mut seed = 1u32;
        let mut rnd = |lo: i32, hi: i32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            lo + ((seed >> 8) % (hi - lo) as u32) as i32
        };
        for round in 0..400 {
            let mut w = [u32::MAX; WORDS];
            let clip = Rect::new(rnd(-20, 230), rnd(-20, 310), rnd(1, 200), rnd(1, 200));
            let mut p = Panel(&mut w);
            let mut c = Canvas::new(&mut p);
            c.shifted(rnd(-30, 30), rnd(-30, 30), |c| {
                let r = Rect::new(rnd(-60, 260), rnd(-60, 340), rnd(0, 300), rnd(0, 300));
                let mine = Rect::new(clip.x - c.dx, clip.y - c.dy, clip.w, clip.h);
                c.clipped(mine, |c| match round % 8 {
                    0 => c.fill(r, Ink::Black),
                    1 => c.pattern(r, Fill::Hatch),
                    2 => c.round(r, rnd(0, 20), Ink::Black),
                    3 => c.round_frame(r, rnd(0, 20), rnd(1, 5), Ink::Black),
                    4 => c.line((r.x, r.y), (r.w, r.h), rnd(1, 6), Ink::Black),
                    5 => c.image(r.x, r.y, &crate::icons::HAND_128, Ink::Black),
                    6 => c.invert(r),
                    _ => _ = c.text(r.x, r.y, "Hamburgefonstiv 0123", &crate::font::HEAD, Ink::Black),
                });
            });
            for y in 0..HEIGHT {
                for x in 0..WIDTH {
                    let inside = clip.contains(crate::Point::new(x, y));
                    assert!(inside || !px(&mut w, x, y), "round {round}: {x} {y}");
                }
            }
        }
    }

    /// Bresenham's line from its beginning, as it was drawn at first.
    fn whole_line((mut x, mut y): (i32, i32), (x1, y1): (i32, i32), mut dot: impl FnMut(i32, i32)) {
        let (dx, dy) = ((x1 - x).abs(), -(y1 - y).abs());
        let mut e = dx + dy;
        loop {
            dot(x, y);
            if (x, y) == (x1, y1) {
                return;
            }
            let e2 = 2 * e;
            if e2 >= dy {
                e += dy;
                x += (x1 - x).signum();
            }
            if e2 <= dx {
                e += dx;
                y += (y1 - y).signum();
            }
        }
    }

    #[test]
    fn a_line_is_the_same_where_it_comes_into_view() {
        let mut seed = 7_u32;
        let mut dice = |n: i32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as i32 % n
        };
        for i in 0..4000 {
            let far = [20, 300, 3000][i % 3];
            let mut p = || (dice(far) - far / 3, dice(far) - far / 3);
            let (a, b) = (p(), p());
            let (mut new, mut old) = ([u32::MAX; WORDS], [u32::MAX; WORDS]);
            Canvas::new(&mut Panel(&mut new)).line(a, b, 1, Ink::Black);
            let mut panel = Panel(&mut old);
            let mut c = Canvas::new(&mut panel);
            whole_line(a, b, |x, y| c.bits(x, y, 1 << 31, u32::MAX));
            assert!(new == old, "{a:?} {b:?}");
        }
    }

    /// Where the walk ends and the formula begins nothing jumps.
    #[test]
    fn large_circles_are_round() {
        for d in WALKED + 1..1200 {
            let c = Corners::new(d, 1);
            let mut rows = vec![(i32::MAX, 0); d as usize / 2 + 1];
            for (x, y) in Quarter::new(d) {
                let r = &mut rows[((d - y) / 2) as usize];
                *r = (r.0.min((d - x) / 2), (d - x) / 2);
            }
            for (k, r) in rows.iter().enumerate() {
                let (outer, inner) = c.row(k as i32);
                assert!((outer - r.0).abs() <= 1, "{d}, row {k}: {outer} {r:?}");
                assert!(k == 0 || (inner.unwrap() - r.1).abs() <= 1, "{d}, row {k}: {inner:?} {r:?}");
            }
        }
    }

    /// A program without any permission may draw these. Their size must not
    /// matter: one such circle took 24 s once.
    #[test]
    fn a_shape_costs_what_can_be_seen_of_it() {
        const FAR: i32 = i32::MAX;
        let mut w = [u32::MAX; WORDS];
        let mut panel = Panel(&mut w);
        let mut c = Canvas::new(&mut panel);
        let start = std::time::Instant::now();
        for i in 0..200 {
            for r in [
                Rect::new(-32_767 + i, -32_767, 65_535, 65_535),
                Rect::new(-FAR / 2, -FAR / 2, FAR, FAR),
                Rect::new(0, -FAR, 240, FAR),
                Rect::new(-FAR, 0, FAR, FAR),
            ] {
                c.disc(r, Ink::Black);
                c.ring(r, 1, Ink::White);
                c.ring(r, FAR, Ink::White);
                c.card(r, 6, 2, Ink::Black, Ink::White);
                c.frame(r, 1, Ink::Black);
                c.pattern(r, Fill::P25);
                c.fade(r);
                c.invert(r);
                c.dots(r.x, 5, r.w, Ink::Black);
                c.dots_down(5, r.y, r.h, Ink::Black);
                for t in [1, 5, 30_000] {
                    c.line((r.x, r.y), (r.right(), r.bottom()), t, Ink::Black);
                    c.line((r.right(), r.y), (r.x, 100 + i), t, Ink::Black);
                }
                c.quad([(r.x, r.y), (r.right(), r.y), (r.right(), r.bottom()), (0, 0)], Ink::White);
            }
        }
        let took = start.elapsed();
        assert!(took.as_secs() < 10, "{took:?}");
    }

    #[test]
    fn extreme_coordinates_are_harmless() {
        let mut w = [u32::MAX; WORDS];
        let mut p = Panel(&mut w);
        let mut c = Canvas::new(&mut p);
        for v in [i32::MIN / 4, i32::MAX / 4] {
            c.fill(Rect::new(v, v, i32::MAX, i32::MAX), Ink::White);
            c.line((v, 0), (0, v), 3, Ink::White);
            c.text(v, v, "far", &crate::font::UI, Ink::Black);
        }
        assert!(w.iter().all(|w| *w == u32::MAX));
    }
}

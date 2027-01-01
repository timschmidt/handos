//! Drawing a tile into a 256 × 256 one-bit picture.
//!
//! Names and place symbols are a layer of their own, see [`crate::label`].

use crate::format::{EXTENT, Feature, Kind, Shape, features};

pub const SIZE: i32 = 256;
const ROW: usize = SIZE as usize / 32;

/// A 256 × 256 picture: one bit per pixel, 1 is black, the top bit of a word
/// is its leftmost pixel.
#[derive(Clone)]
pub struct Bitmap(pub [u32; ROW * SIZE as usize]);

impl Bitmap {
    pub const WHITE: Self = Self([0; ROW * SIZE as usize]);

    pub fn get(&self, x: i32, y: i32) -> bool {
        (0..SIZE).contains(&x)
            && (0..SIZE).contains(&y)
            && self.0[y as usize * ROW + x as usize / 32] << (x % 32) >> 31 != 0
    }

    /// Set a pixel; outside the picture nothing happens.
    #[inline]
    pub fn set(&mut self, x: i32, y: i32, black: bool) {
        if (x | y) & !(SIZE - 1) == 0 {
            let (word, bit) = (&mut self.0[y as usize * ROW + x as usize / 32], 1 << (31 - x % 32));
            *word = if black { *word | bit } else { *word & !bit };
        }
    }

    /// Set `x0..x1` of row `y`, clipped.
    fn span(&mut self, y: i32, x0: i32, x1: i32, black: bool) {
        let (x0, x1) = (x0.max(0), x1.min(SIZE));
        if x0 >= x1 || !(0..SIZE).contains(&y) {
            return;
        }
        let row = &mut self.0[y as usize * ROW..][..ROW];
        let (a, b) = (x0 as usize / 32, (x1 - 1) as usize / 32);
        for (w, v) in row.iter_mut().enumerate().take(b + 1).skip(a) {
            let mut m = !0u32;
            if w == a {
                m &= !0 >> (x0 % 32);
            }
            if w == b {
                m &= !0 << (31 - (x1 - 1) % 32);
            }
            *v = if black { *v | m } else { *v & !m };
        }
    }
}

/// The part of a stored tile that fills the picture. A tile stored at zoom
/// `s` shown at zoom `s + deeper` is cut into `2^deeper` parts each way.
#[derive(Clone, Copy, Debug, Default)]
pub struct Part {
    pub deeper: u8,
    pub x: u16,
    pub y: u16,
}

impl Part {
    /// Most a tile can be enlarged.
    pub const MAX_DEEPER: u8 = 5;

    /// A length in tile units in 1/16 pixel.
    pub(crate) fn scale(self, v: i32) -> i32 {
        v.clamp(-4 * EXTENT, 4 * EXTENT) << self.deeper.min(Self::MAX_DEEPER)
    }

    /// What the picture shows and `margin` pixels around it, in tile units:
    /// west, north, east, south.
    fn window(self, margin: i32) -> [i32; 4] {
        let d = self.deeper.min(Self::MAX_DEEPER);
        let (side, m) = (EXTENT >> d, (margin << 4 >> d) + 1);
        let (x, y) = (i32::from(self.x) * side, i32::from(self.y) * side);
        [x - m, y - m, x + side + m, y + side + m]
    }

    /// Tile units to 1/16 pixel in the picture.
    pub(crate) fn map(self, x: i32, y: i32) -> (i32, i32) {
        let d = self.deeper.min(Self::MAX_DEEPER);
        let side = EXTENT >> d;
        // Real coordinates stay within a tile and its buffer; clamping keeps
        // a damaged tile from overflowing.
        let f = |v: i32, o: u16| (v.clamp(-EXTENT, 2 * EXTENT) - i32::from(o) * side) << d;
        (f(x, self.x), f(y, self.y))
    }
}

/// Widths in pixels of a road's black casing and white inside; no inside
/// means a solid line, no width means not shown. From zoom 17 a street name
/// fits inside.
fn road(kind: Kind, zoom: u8) -> (i32, i32) {
    let step = |t: [(i32, i32); 7]| t[usize::from(zoom.clamp(12, 18) - 12)];
    match kind {
        Kind::Motorway => step([(2, 0), (4, 2), (6, 4), (8, 6), (10, 8), (13, 11), (16, 14)]),
        Kind::Primary if zoom < 11 => (1, 0),
        Kind::Primary => step([(2, 0), (4, 2), (5, 3), (7, 5), (9, 7), (13, 11), (16, 14)]),
        Kind::Secondary => step([(1, 0), (2, 0), (4, 2), (6, 4), (8, 6), (12, 10), (15, 13)]),
        Kind::Street => step([(0, 0), (1, 0), (1, 0), (4, 2), (6, 4), (11, 9), (14, 12)]),
        Kind::Service => step([(0, 0), (0, 0), (0, 0), (0, 0), (3, 1), (5, 3), (7, 5)]),
        _ => (0, 0),
    }
}

/// Whom a picture is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    #[default]
    Street,
    /// Who walks: paths and tracks stand out and roads stand back.
    Trail,
}

/// Draw `tile` as it looks at `zoom`. `mask` is scratch.
pub fn draw(tile: &[u8], zoom: u8, part: Part, out: &mut Bitmap, mask: &mut Bitmap) {
    draw_as(Look::Street, tile, zoom, part, out, mask);
}

/// The same for somebody else.
pub fn draw_as(look: Look, tile: &[u8], zoom: u8, part: Part, out: &mut Bitmap, mask: &mut Bitmap) {
    let trail = look == Look::Trail;
    // Roads as from further away.
    let road = |kind, zoom| road(kind, if trail { zoom - u8::from(zoom > 13) } else { zoom });
    out.0.fill(0);
    let mut lines = features(tile);
    loop {
        let next = lines;
        match lines.next() {
            // Rivers before the water areas, which hide them.
            Some(f) if f.kind == Kind::River => stroke(&f, part, out, if zoom < 14 { 1 } else { 2 }, true, |_| true),
            Some(f) if f.kind == Kind::Stream && zoom >= 13 => stroke(&f, part, out, 1, true, |n| n % 6 != 5),
            Some(f) if f.kind <= Kind::Building => area(&f, zoom, part, out, mask),
            _ => {
                lines = next;
                break;
            }
        }
    }
    let lines = || lines.take_while(|f| f.kind.shape() == Shape::Line);
    // All casings before all insides, so that crossings are open.
    for f in lines() {
        match f.kind {
            Kind::Coast => stroke(&f, part, out, 1, true, |_| true),
            Kind::Border => stroke(&f, part, out, 1, true, |n| matches!(n % 12, 0..=6 | 9)),
            Kind::Rail if zoom >= 10 => {
                stroke(&f, part, out, 1, true, |_| true);
                if zoom >= 13 {
                    stroke(&f, part, out, 3, true, |n| n % 10 == 0);
                }
            }
            // Cut free from dots and streams, or they would not be seen.
            Kind::Path if trail && zoom >= 13 => stroke(&f, part, out, 5, false, |_| true),
            Kind::Track if trail && zoom >= 13 => stroke(&f, part, out, 5, false, |_| true),
            Kind::Path if zoom >= 14 => stroke(&f, part, out, 1, true, |n| n % 4 < 2),
            Kind::Track if zoom >= 13 => stroke(&f, part, out, 1, true, |n| n % 8 < 5),
            k => stroke(&f, part, out, road(k, zoom).0, true, |_| true),
        }
    }
    for f in lines() {
        stroke(&f, part, out, road(f.kind, zoom).1, false, |_| true);
    }
    if trail && zoom >= 13 {
        for f in lines() {
            match f.kind {
                Kind::Path => stroke(&f, part, out, 2, true, |n| n % 8 < 5),
                Kind::Track => stroke(&f, part, out, 3, true, |n| n % 16 < 13),
                _ => {}
            }
        }
    }
}

/// The fills of `design/tokens.toml`, as the 32 pixels of row `y`.
fn pattern(kind: Kind, zoom: u8, y: usize) -> u32 {
    match kind {
        // p50: at zoom 15 a house is a few pixels, too small for a hatch.
        Kind::Building if zoom < 16 => 0x5555_5555 << (y % 2),
        // hatch: x + y divisible by 4
        Kind::Building => 0x8888_8888u32.rotate_left(y as u32 % 4),
        // p25: one pixel in four, every other row shifted by two
        Kind::Water | Kind::Sea => [0x8888_8888, 0x2222_2222][y % 2],
        // p12: one pixel in eight
        _ => [0x8888_8888, 0, 0x2222_2222, 0][y % 4],
    }
}

fn area(f: &Feature, zoom: u8, part: Part, out: &mut Bitmap, mask: &mut Bitmap) {
    if f.kind == Kind::Building && zoom < 15 {
        return;
    }
    // Even-odd fill without an edge list: flip one bit where an edge crosses
    // a row's centre line, then run the parity along the row.
    let (mut top, mut bottom, mut left, mut right) = (SIZE, 0, i32::MAX, i32::MIN);
    f.segments(
        part.window(1),
        |x, y| part.map(x, y),
        |a, b, _| {
            let (a, b) = if a.1 <= b.1 { (a, b) } else { (b, a) };
            // Rows whose centre 16 y + 8 lies in a.1..b.1.
            let (r0, r1) = (((a.1 + 7) >> 4).max(0), ((b.1 + 7) >> 4).min(SIZE));
            if r0 >= r1 {
                return;
            }
            top = top.min(r0);
            bottom = bottom.max(r1);
            left = left.min(a.0.min(b.0));
            right = right.max(a.0.max(b.0));
            // First pixel whose centre is not left of the crossing.
            let mut flip = |y: i32, px: i32| {
                let px = px.max(0) as usize;
                if px < SIZE as usize {
                    mask.0[y as usize * ROW + px / 32] ^= 1 << (31 - px % 32);
                }
            };
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            if dy < 1 << 12 {
                // Exact to 1/16 pixel over this height, and all in 32 bits.
                let slope = (dx << 12) / dy;
                let mut x = (a.0 << 12) + slope * (16 * r0 + 8 - a.1);
                for y in r0..r1 {
                    flip(y, (x + (7 << 12)) >> 16);
                    x = x.wrapping_add(slope << 4);
                }
            } else {
                let slope = (i64::from(dx) << 16) / i64::from(dy);
                let mut x = (i64::from(a.0) << 16) + slope * i64::from(16 * r0 + 8 - a.1);
                for y in r0..r1 {
                    flip(y, ((x + (7 << 16)) >> 20) as i32);
                    x += slope << 4;
                }
            }
        },
    );
    // The dots of a park are 4 pixels apart: in a tiny one they look like dirt.
    let speck = f.kind <= Kind::Park && (right.saturating_sub(left) < 8 << 4 || bottom - top < 8);
    for y in top..bottom {
        let y = y as usize;
        let mut inside = 0u32;
        for w in 0..ROW {
            let i = y * ROW + w;
            let mut m = core::mem::take(&mut mask.0[i]);
            if m == 0 && inside == 0 {
                continue;
            }
            for s in [1, 2, 4, 8, 16] {
                m ^= m >> s;
            }
            m ^= inside;
            inside = 0u32.wrapping_sub(m & 1);
            if speck {
                continue;
            }
            let p = pattern(f.kind, zoom, y);
            out.0[i] = out.0[i] & !m | m & p;
        }
    }
    // Houses in a row are too narrow for outlines at zoom 15.
    if f.kind == Kind::Water || f.kind == Kind::Building && zoom >= 16 {
        stroke(f, part, out, 1, true, |_| true);
    }
}

/// Widest line in pixels.
const MAX_WIDTH: usize = 16;

/// Row widths of a round brush: `BRUSH[w][row]`.
const fn brush(w: i32) -> [i8; MAX_WIDTH] {
    let mut t = [0i8; MAX_WIDTH];
    let mut y = 0;
    while y < w {
        // Distance of the row's centre from the middle, doubled.
        let d = 2 * y + 1 - w;
        let mut h = w;
        while h > 1 && (h - 1) * (h - 1) + d * d > w * w - 1 {
            h -= 1;
        }
        // Keep the parity of the width, so that the brush is symmetric.
        if (h ^ w) & 1 != 0 {
            h += 1;
        }
        t[y as usize] = h as i8;
        y += 1;
    }
    t
}

const BRUSH: [[i8; MAX_WIDTH]; MAX_WIDTH + 1] = {
    let mut b = [[0; MAX_WIDTH]; MAX_WIDTH + 1];
    let mut w = 0;
    while w <= MAX_WIDTH {
        b[w] = brush(w as i32);
        w += 1;
    }
    b
};

/// How much taller a slanted line of the same width is in its column (or
/// wider in its row), for slopes of 0 to 16 sixteenths; 8 bits after the point.
const SLANT: [i32; 17] = {
    let mut t = [0; 17];
    let mut k = 0;
    while k < 17 {
        t[k] = (256 * 256 + 256 * (k * k) as u32).isqrt() as i32;
        k += 1;
    }
    t
};

/// Draw a line `width` pixels wide where `on` says so; it is given the
/// number of pixels already walked along the part.
fn stroke(f: &Feature, part: Part, out: &mut Bitmap, width: i32, black: bool, on: impl Fn(u32) -> bool) {
    if width == 0 {
        return;
    }
    let brush = &BRUSH[width as usize];
    let margin = (width + 1) << 4;
    let mut walked = 0u32;
    let stamp = |out: &mut Bitmap, x: i32, y: i32| {
        for (y, &w) in (y - width / 2..).zip(&brush[..width as usize]) {
            let w = i32::from(w);
            out.span(y, x - w / 2, x - w / 2 + w, black);
        }
    };
    // A wide line without gaps: stamps at the corners, runs between them.
    let solid = width > 1 && (0..12).all(&on);
    f.segments(
        part.window(width + 1),
        |x, y| part.map(x, y),
        |a, b, first| {
            if first {
                walked = 0;
            }
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let flat = dx.abs() >= dy.abs();
            let steps = (dx.abs().max(dy.abs()) >> 4).max(1);
            let before = walked;
            walked = walked.wrapping_add(steps as u32);
            let edge = SIZE << 4;
            let off = |p: i32, q: i32| p.max(q) < -margin || p.min(q) > edge + margin;
            if off(a.0, b.0) || off(a.1, b.1) {
                return;
            }
            // Pixels with 16 bits after the point. Mapped positions are below
            // 2^18 sixteenths, differences below 2^18.6, so all this fits.
            let (sx, sy) = ((dx << 12) / steps, (dy << 12) / steps);
            // Only the steps near the picture: an enlarged line can be long.
            let (mut first, mut last) = (0, steps);
            for (p, s) in [(a.0, sx), (a.1, sy)] {
                let (lo, hi) = ((-margin - p) << 12, (edge + margin - p) << 12);
                let (lo, hi) = if s < 0 { (hi, lo) } else { (lo, hi) };
                if s != 0 {
                    first = first.max(lo / s);
                    last = last.min(hi / s + 1);
                }
            }
            let (mut x, mut y) = ((a.0 << 12) + sx * first, (a.1 << 12) + sy * first);
            if solid {
                stamp(out, x >> 16, y >> 16);
                let (minor, major) = (dx.abs().min(dy.abs()), dx.abs().max(dy.abs()).max(1));
                let w = (width * SLANT[(minor * 16 / major) as usize] + 128) >> 8;
                for _ in first..=last {
                    let (px, py) = (x >> 16, y >> 16);
                    if flat {
                        (py - w / 2..py - w / 2 + w).for_each(|y| out.set(px, y, black));
                    } else {
                        out.span(py, px - w / 2, px - w / 2 + w, black);
                    }
                    x = x.wrapping_add(sx);
                    y = y.wrapping_add(sy);
                }
                stamp(out, x.wrapping_sub(sx) >> 16, y.wrapping_sub(sy) >> 16);
            } else {
                for n in first..=last {
                    if on(before.wrapping_add(n as u32)) {
                        if width == 1 {
                            out.set(x >> 16, y >> 16, black);
                        } else {
                            stamp(out, x >> 16, y >> 16);
                        }
                    }
                    x = x.wrapping_add(sx);
                    y = y.wrapping_add(sy);
                }
            }
        },
    );
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::format::{write_varint, zigzag};

    pub fn feature(kind: Kind, parts: &[&[(i32, i32)]]) -> Vec<u8> {
        named(kind, "", parts)
    }

    pub fn named(kind: Kind, name: &str, parts: &[&[(i32, i32)]]) -> Vec<u8> {
        let mut body: Vec<u8> = Vec::new();
        let mut put = |v: u32| {
            let mut b = [0; 5];
            let n = write_varint(v, &mut b);
            body.extend(&b[..n]);
        };
        let mut at = (0, 0);
        for p in parts {
            put(p.len() as u32);
            for &(x, y) in *p {
                put(zigzag(x - at.0));
                put(zigzag(y - at.1));
                at = (x, y);
            }
        }
        let mut out = vec![kind as u8, name.len() as u8];
        out.extend(name.as_bytes());
        let mut b = [0; 5];
        let n = write_varint(body.len() as u32, &mut b);
        out.extend(&b[..n]);
        out.extend(body);
        out
    }

    fn drawn(tile: &[u8], zoom: u8, part: Part) -> Bitmap {
        let (mut out, mut mask) = (Bitmap::WHITE, Bitmap::WHITE);
        draw(tile, zoom, part, &mut out, &mut mask);
        assert!(mask.0.iter().all(|&w| w == 0), "scratch is left clean");
        out
    }

    #[test]
    fn fill_with_hole_matches_a_pixel_test() {
        // Pixels 10..200 with a hole at 50..100, pattern p12.
        let sq = |a: i32, b: i32| [(a * 16, a * 16), (b * 16, a * 16), (b * 16, b * 16), (a * 16, b * 16)];
        let b = drawn(&feature(Kind::Park, &[&sq(10, 200), &sq(50, 100)]), 14, Part::default());
        for y in 0..256 {
            for x in 0..256 {
                let inside = |a, b| (a..b).contains(&x) && (a..b).contains(&y);
                let want =
                    inside(10, 200) && !inside(50, 100) && (x % 4 == 0 && y % 4 == 0 || x % 4 == 2 && y % 4 == 2);
                assert_eq!(b.get(x, y), want, "{x},{y}");
            }
        }
    }

    /// A path through the dots of a wood, and a street beside it.
    #[test]
    fn a_picture_for_walks_has_paths_before_roads() {
        let mut lines = feature(Kind::Path, &[&[(0, 1000), (4096, 1000)]]);
        lines.extend(feature(Kind::Street, &[&[(0, 3000), (4096, 3000)]]));
        let (mut out, mut mask) = (Bitmap::WHITE, Bitmap::WHITE);
        let mut ink = |look, middle: i32| {
            draw_as(look, &lines, 15, Part::default(), &mut out, &mut mask);
            (middle - 4..middle + 5).flat_map(|y| (0..256).map(move |x| (x, y))).filter(|p| out.get(p.0, p.1)).count()
        };
        let (path, street) = (1000 / 16, 3000 / 16);
        assert!(ink(Look::Trail, path) > 2 * ink(Look::Street, path));
        assert!(ink(Look::Trail, street) < ink(Look::Street, street));
        // Free of dots on both sides.
        let mut tile = feature(Kind::Wood, &[&[(0, 0), (4096, 0), (4096, 4096), (0, 4096)]]);
        tile.extend(&lines);
        draw_as(Look::Trail, &tile, 15, Part::default(), &mut out, &mut mask);
        assert!((0..256).all(|x| !out.get(x, path - 2)));
    }

    #[test]
    fn enlarged_quarters_agree_with_each_other() {
        // A wide road through the middle: the two lower quarters join.
        let t = feature(Kind::Motorway, &[&[(-96, 3000), (4192, 3000)]]);
        let l = drawn(&t, 15, Part { deeper: 1, x: 0, y: 1 });
        let r = drawn(&t, 15, Part { deeper: 1, x: 1, y: 1 });
        for y in 0..256 {
            assert_eq!(l.get(255, y), r.get(0, y));
        }
        let black: Vec<i32> = (0..256).filter(|&y| l.get(128, y)).collect();
        assert_eq!(black.len(), 2, "8 px casing with 6 px inside: {black:?}");
    }

    #[test]
    fn water_hides_the_river_in_it() {
        let mut t = feature(Kind::River, &[&[(0, 2048), (4096, 2048)]]);
        let square = [(1024, 1024), (3072, 1024), (3072, 3072), (1024, 3072)];
        t.extend(feature(Kind::Water, &[&square]));
        let b = drawn(&t, 13, Part::default());
        assert!((0..64).all(|x| b.get(x, 128)));
        assert_eq!((66..190).filter(|&x| b.get(x, 128)).count(), 31, "one pixel in four");
    }

    #[test]
    fn crossings_are_open() {
        let mut t = feature(Kind::Street, &[&[(2048, 0), (2048, 4096)]]);
        t.extend(feature(Kind::Primary, &[&[(0, 2048), (4096, 2048)]]));
        let b = drawn(&t, 16, Part::default());
        assert!((100..156).all(|x| !b.get(x, 128)));
        assert!((100..156).all(|y| !b.get(128, y)));
    }

    #[test]
    fn far_outside_and_degenerate_shapes_are_harmless() {
        for k in Kind::ALL {
            let far = i32::MAX / 2;
            let t = feature(k, &[&[(0, 0)], &[(-far, 7), (far, -far), (100, far)], &[], &[(5, 5), (5, 5)]]);
            for deeper in [0, 5, 200] {
                drawn(&t, 16, Part { deeper, x: 31, y: 0 });
            }
        }
    }

    #[test]
    fn brushes_are_full_width() {
        for w in 1..=MAX_WIDTH {
            let b = &BRUSH[w][..w];
            assert_eq!(*b.iter().max().unwrap() as usize, w, "{b:?}");
            assert!((0..w).all(|i| b[i] == b[w - 1 - i]));
        }
    }
}

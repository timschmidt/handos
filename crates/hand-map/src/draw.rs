//! Drawing a tile into a 256 × 256 one-bit picture.
//!
//! Points and names are not drawn here: they cross tile edges and must stay
//! upright, so the app lays them over the finished map.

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

    /// Tile units to 1/16 pixel in the picture.
    fn map(self, x: i32, y: i32) -> (i32, i32) {
        let d = self.deeper.min(Self::MAX_DEEPER);
        let side = EXTENT >> d;
        // Real coordinates stay within a tile and its buffer; clamping keeps
        // a damaged tile from overflowing.
        let f = |v: i32, o: u16| (v.clamp(-EXTENT, 2 * EXTENT) - i32::from(o) * side) << d;
        (f(x, self.x), f(y, self.y))
    }
}

/// Widths in pixels of a road's black casing and white inside; no inside
/// means a solid line, no width means not shown.
fn road(kind: Kind, zoom: u8) -> (i32, i32) {
    let step = |t: [(i32, i32); 5]| t[usize::from(zoom.clamp(12, 16) - 12)];
    match kind {
        Kind::Motorway if zoom < 10 => (2, 0),
        Kind::Motorway => step([(2, 0), (4, 2), (6, 4), (8, 5), (10, 7)]),
        Kind::Primary if zoom < 11 => (1, 0),
        Kind::Primary => step([(2, 0), (4, 2), (5, 3), (7, 5), (9, 7)]),
        Kind::Secondary => step([(1, 0), (2, 0), (4, 2), (6, 4), (8, 6)]),
        Kind::Street => step([(0, 0), (1, 0), (1, 0), (4, 2), (6, 4)]),
        Kind::Service => step([(0, 0), (0, 0), (0, 0), (1, 0), (3, 1)]),
        _ => (0, 0),
    }
}

/// Draw `tile` as it looks at `zoom`. `mask` is scratch.
pub fn draw(tile: &[u8], zoom: u8, part: Part, out: &mut Bitmap, mask: &mut Bitmap) {
    out.0.fill(0);
    for f in features(tile).take_while(|f| f.kind.shape() == Shape::Area) {
        area(&f, zoom, part, out, mask);
    }
    let lines = || features(tile).filter(|f| f.kind.shape() == Shape::Line);
    // All casings before all insides, so that crossings are open.
    for f in lines() {
        match f.kind {
            Kind::Coast => stroke(&f, part, out, 2, true, |_| true),
            Kind::Stream if zoom >= 13 => stroke(&f, part, out, 1, true, |n| n % 5 != 4),
            Kind::Border => stroke(&f, part, out, 1, true, |n| matches!(n % 12, 0..=6 | 9)),
            Kind::Rail if zoom >= 10 => {
                stroke(&f, part, out, 1, true, |_| true);
                if zoom >= 13 {
                    stroke(&f, part, out, 3, true, |n| n % 10 == 0);
                }
            }
            Kind::Path if zoom >= 14 => stroke(&f, part, out, 1, true, |n| n % 4 < 2),
            Kind::Track if zoom >= 13 => stroke(&f, part, out, 1, true, |n| n % 8 < 5),
            k => stroke(&f, part, out, road(k, zoom).0, true, |_| true),
        }
    }
    for f in lines() {
        stroke(&f, part, out, road(f.kind, zoom).1, false, |_| true);
    }
}

/// The fills of `design/tokens.toml`, as the 32 pixels of row `y`.
fn pattern(kind: Kind, y: usize) -> u32 {
    match kind {
        // hatch: x + y divisible by 4
        Kind::Building => 0x8888_8888u32.rotate_left(y as u32 % 4),
        // p25: one pixel in four, every other row shifted by two
        Kind::Water => [0x8888_8888, 0x2222_2222][y % 2],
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
    let (mut top, mut bottom) = (SIZE, 0);
    f.segments(|x0, y0, x1, y1| {
        let (a, b) = (part.map(x0, y0), part.map(x1, y1));
        let (a, b) = if a.1 <= b.1 { (a, b) } else { (b, a) };
        // Rows whose centre 16 y + 8 lies in a.1..b.1.
        let (r0, r1) = (((a.1 + 7) >> 4).max(0), ((b.1 + 7) >> 4).min(SIZE));
        if r0 >= r1 {
            return;
        }
        top = top.min(r0);
        bottom = bottom.max(r1);
        let slope = (i64::from(b.0 - a.0) << 16) / i64::from(b.1 - a.1);
        let mut x = (i64::from(a.0) << 16) + slope * i64::from(16 * r0 + 8 - a.1);
        for y in r0..r1 {
            // First pixel whose centre is not left of the crossing.
            let px = ((x + (7 << 16)) >> 20).max(0) as usize;
            if px < SIZE as usize {
                mask.0[y as usize * ROW + px / 32] ^= 1 << (31 - px % 32);
            }
            x += slope << 4;
        }
    });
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
            let p = pattern(f.kind, y);
            out.0[i] = out.0[i] & !m | m & p;
        }
    }
    if matches!(f.kind, Kind::Building | Kind::Water) {
        stroke(f, part, out, 1, true, |_| true);
    }
}

/// Half widths of a round brush: `BRUSH[w][row]`, for widths up to 10.
const fn brush(w: i32) -> [i8; 10] {
    let mut t = [0i8; 10];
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

const BRUSH: [[i8; 10]; 11] = {
    let mut b = [[0; 10]; 11];
    let mut w = 0;
    while w < 11 {
        b[w] = brush(w as i32);
        w += 1;
    }
    b
};

/// Draw a line `width` pixels wide where `on` says so; it is given the
/// number of pixels already walked along the part.
fn stroke(f: &Feature, part: Part, out: &mut Bitmap, width: i32, black: bool, on: impl Fn(u32) -> bool) {
    if width == 0 {
        return;
    }
    let brush = &BRUSH[width as usize];
    let margin = (width + 1) << 4;
    let mut walked = 0;
    let mut end = (i32::MIN, i32::MIN);
    f.segments(|x0, y0, x1, y1| {
        if (x0, y0) != end {
            walked = 0;
        }
        end = (x1, y1);
        let (a, b) = (part.map(x0, y0), part.map(x1, y1));
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let steps = (dx.abs().max(dy.abs()) >> 4).max(1);
        let edge = SIZE << 4;
        let off = |p: i32, q: i32| p.max(q) < -margin || p.min(q) > edge + margin;
        if !off(a.0, b.0) && !off(a.1, b.1) {
            let (sx, sy) = ((i64::from(dx) << 16) / i64::from(steps), (i64::from(dy) << 16) / i64::from(steps));
            let (mut x, mut y) = (i64::from(a.0) << 16, i64::from(a.1) << 16);
            for n in 0..=steps {
                if on(walked + n as u32) {
                    let (px, py) = ((x >> 20) as i32, (y >> 20) as i32);
                    for (r, &w) in brush.iter().enumerate().take(width as usize) {
                        let w = i32::from(w);
                        out.span(py - width / 2 + r as i32, px - w / 2, px - w / 2 + w, black);
                    }
                }
                x += sx;
                y += sy;
            }
        }
        walked += steps as u32;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::{write_varint, zigzag};

    fn feature(kind: Kind, parts: &[&[(i32, i32)]]) -> Vec<u8> {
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
        let mut out = vec![kind as u8, 0];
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
        assert_eq!(black.len(), 3, "8 px casing with 5 px inside: {black:?}");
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
        for w in 1..=10 {
            let b = &BRUSH[w][..w];
            assert_eq!(*b.iter().max().unwrap() as usize, w, "{b:?}");
            assert!((0..w).all(|i| b[i] == b[w - 1 - i]));
        }
    }
}

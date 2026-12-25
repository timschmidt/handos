//! From 8-bit grey to the few levels a panel has.
//!
//! * [`diffuse`]: Floyd-Steinberg error diffusion, alternating direction per
//!   row. The best picture, but every pixel depends on those before it, so it
//!   suits whole pictures only.
//! * [`ordered`]: an 8 × 8 Bayer pattern tied to the place on the screen. A
//!   pixel depends on nothing but itself, so a thumbnail drawn again, or
//!   moved by a multiple of 8, looks the same.
//!
//! Both replace each pixel by the grey of its level. Few levels mix light, so
//! they need grey values in linear light: 188 on a normal screen is half as
//! bright as 255. [`LINEAR`] does that conversion; how much of it a real
//! e-paper panel wants has to be measured, because its black dots spread.

/// Ordinary picture grey to linear light, by the usual approximation of a
/// gamma of 2.
pub const LINEAR: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = ((i * i + 127) / 255) as u8;
        i += 1;
    }
    t
};

/// Apply a tone table to a picture.
pub fn tone(px: &mut [u8], table: &[u8; 256]) {
    for p in px {
        *p = table[usize::from(*p)];
    }
}

/// The grey of level `k` of `levels`, evenly spaced from 0 to 255.
#[must_use]
pub const fn grey(k: u8, levels: u8) -> u8 {
    let n = if levels < 2 { 1 } else { levels as u32 - 1 };
    let k = if (k as u32) < n { k as u32 } else { n };
    ((k * 255 + n / 2) / n) as u8
}

/// The level nearest to `v`.
fn nearest(v: i32, levels: u8) -> u8 {
    let n = i32::from(levels.max(2)) - 1;
    ((v.clamp(0, 255) * n + 127) / 255) as u8
}

/// Words of work memory [`diffuse`] needs for rows of `width` pixels.
#[must_use]
pub const fn need_words(width: usize) -> usize {
    width + 2
}

/// Reduce a picture of rows of `width` pixels to `levels` greys (at least 2)
/// by error diffusion. Returns `false`, with nothing done, if `work` holds
/// fewer than [`need_words`] words.
pub fn diffuse(px: &mut [u8], width: usize, levels: u8, work: &mut [i16]) -> bool {
    if width == 0 || work.len() < need_words(width) {
        return false;
    }
    // Errors carried down to the next row, in sixteenths, one pixel of margin
    // on both sides.
    let below = &mut work[..need_words(width)];
    below.fill(0);
    for (y, row) in px.chunks_mut(width).enumerate() {
        let leftwards = y % 2 == 1;
        let n = row.len();
        // `ahead` goes to the next pixel of this row. Of what goes down, the
        // part for the pixel straight below and the one before it are still
        // growing while the row above is being read, so they wait here.
        let (mut ahead, mut under, mut behind) = (0i32, 0i32, 0i32);
        for i in 0..n {
            let x = if leftwards { n - 1 - i } else { i };
            let v = i32::from(row[x]) + (ahead + i32::from(below[x + 1]) + 8).div_euclid(16);
            let k = nearest(v, levels);
            let out = grey(k, levels);
            row[x] = out;
            // Beyond black and white the error is dropped: it could never be
            // paid back and would smear into the next edge.
            let e = v.clamp(0, 255) - i32::from(out);
            ahead = 7 * e;
            let back = if leftwards { x + 2 } else { x };
            below[back] = (behind + 3 * e) as i16;
            behind = under + 5 * e;
            under = e;
        }
        // The last pixel's own column; what fell off the edges is dropped.
        let last = if leftwards { 1 } else { n };
        below[last] = behind as i16;
        below[0] = 0;
        below[width + 1] = 0;
    }
    true
}

/// 8 × 8 Bayer matrix, 0 to 63.
const BAYER: [[u8; 8]; 8] = {
    let mut m = [[0u8; 8]; 8];
    let mut y = 0;
    while y < 8 {
        let mut x = 0;
        while x < 8 {
            // Interleave the bits of x ^ y and y, lowest first.
            let (a, b) = (x ^ y, y);
            let (mut v, mut i) = (0, 0);
            while i < 3 {
                v = (v << 2) | ((((a >> i) & 1) << 1) | ((b >> i) & 1));
                i += 1;
            }
            m[y][x] = v as u8;
            x += 1;
        }
        y += 1;
    }
    m
};

/// Reduce a picture to `levels` greys with a fixed pattern. `x0`, `y0`: where
/// its top left corner will be on the screen.
pub fn ordered(px: &mut [u8], width: usize, levels: u8, x0: usize, y0: usize) {
    if width == 0 {
        return;
    }
    let n = u32::from(levels.max(2)) - 1;
    for (y, row) in px.chunks_mut(width).enumerate() {
        let pattern = &BAYER[(y0 + y) % 8];
        for (x, p) in row.iter_mut().enumerate() {
            // Position between two levels against the pattern's threshold,
            // both in 1/(255 · 128).
            let v = u32::from(*p) * n;
            let up = (v % 255) * 128 > 255 * (2 * u32::from(pattern[(x0 + x) % 8]) + 1);
            *p = grey((v / 255) as u8 + u8::from(up), levels);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;
    use std::vec::Vec;

    fn mean(px: &[u8]) -> f64 {
        px.iter().map(|&v| f64::from(v)).sum::<f64>() / px.len() as f64
    }

    /// Floyd-Steinberg as the textbook has it: whole-picture error array in
    /// exact arithmetic (sixteenths of a grey kept, rounded at the same place).
    fn textbook(px: &[u8], w: usize, levels: u8) -> Vec<u8> {
        let h = px.len().div_ceil(w);
        let mut err = vec![vec![0i32; w + 2]; h + 1];
        let mut out = vec![0; px.len()];
        for y in 0..h {
            let n = (px.len() - y * w).min(w);
            let dir: isize = if y % 2 == 1 { -1 } else { 1 };
            let order: Vec<usize> = if dir > 0 { (0..n).collect() } else { (0..n).rev().collect() };
            for x in order {
                let v = i32::from(px[y * w + x]) + (err[y][x + 1] + 8).div_euclid(16);
                let q = (0..levels).map(|k| grey(k, levels)).min_by_key(|&g| (i32::from(g) - v.clamp(0, 255)).abs());
                let q = q.unwrap();
                out[y * w + x] = q;
                let e = v.clamp(0, 255) - i32::from(q);
                let c = (x + 1) as isize;
                for (dy, dx, k) in [(0, dir, 7), (1, -dir, 3), (1, 0, 5), (1, dir, 1)] {
                    let to = (c + dx) as usize;
                    // Outside the row the error is lost.
                    if (1..=n).contains(&to) {
                        err[y + dy][to] += k * e;
                    }
                }
            }
        }
        out
    }

    fn noise(n: usize, mut s: u32) -> Vec<u8> {
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                s as u8
            })
            .collect()
    }

    #[test]
    fn diffusion_equals_the_textbook() {
        for (w, h) in [(1, 9), (2, 7), (3, 3), (17, 11), (64, 40)] {
            for levels in [2, 4] {
                let src = noise(w * h, 7 + w as u32);
                let mut px = src.clone();
                assert!(diffuse(&mut px, w, levels, &mut vec![5i16; need_words(w)]));
                assert_eq!(px, textbook(&src, w, levels), "{w}x{h}, {levels} levels");
            }
        }
    }

    #[test]
    fn both_keep_the_mean_and_use_only_the_levels() {
        for levels in [2u8, 4] {
            for v in (0..=255u8).step_by(5) {
                let mut a = vec![v; 64 * 64];
                assert!(diffuse(&mut a, 64, levels, &mut [0; 66]));
                let mut b = vec![v; 64 * 64];
                ordered(&mut b, 64, levels, 3, 5);
                for px in [&a, &b] {
                    assert!(px.iter().all(|p| (0..levels).any(|k| grey(k, levels) == *p)));
                    assert!((mean(px) - f64::from(v)).abs() < 2.5, "{v} became {}", mean(px));
                }
            }
        }
    }

    #[test]
    fn black_and_white_stay_pure() {
        for v in [0, 255] {
            let mut px = vec![v; 1000];
            assert!(diffuse(&mut px, 40, 2, &mut [0; 42]));
            ordered(&mut px, 40, 2, 0, 0);
            assert!(px.iter().all(|&p| p == v));
        }
        assert!(!diffuse(&mut [1, 2, 3], 3, 2, &mut [0; 4]), "too little work memory");
        assert!(!diffuse(&mut [1, 2, 3], 0, 2, &mut [0; 4]));
    }

    #[test]
    fn a_thumbnail_drawn_in_two_parts_matches() {
        let src = noise(32 * 32, 99);
        let mut whole = src.clone();
        ordered(&mut whole, 32, 2, 0, 0);
        let mut lower = src[32 * 13..].to_vec();
        ordered(&mut lower, 32, 2, 0, 13);
        assert_eq!(&whole[32 * 13..], lower);
    }

    #[test]
    fn linear_light() {
        assert_eq!((LINEAR[0], LINEAR[255]), (0, 255));
        // The sRGB curve gives 0.5 at 188.
        assert!((125..=140).contains(&LINEAR[188]));
        let mut px = [0, 188, 255];
        tone(&mut px, &LINEAR);
        assert_eq!(px, [0, LINEAR[188], 255]);
    }
}

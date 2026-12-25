//! A tile as a grid of small cells: joining areas, and finding lines that
//! would only be drawn over each other.
use hand_map::format::{BUFFER, EXTENT};

/// Tile units.
pub type Pt = (i32, i32);

/// The tile and its buffer, `cell` units to a cell.
#[derive(Clone)]
pub struct Mask {
    pub cell: i32,
    /// Cells per side.
    pub side: i32,
    words: usize,
    bits: Vec<u64>,
}

impl Mask {
    pub fn new(cell: i32) -> Self {
        let side = (EXTENT + 2 * BUFFER) / cell;
        let words = (side as usize).div_ceil(64);
        Self { cell, side, words, bits: vec![0; words * side as usize] }
    }

    pub fn get(&self, x: i32, y: i32) -> bool {
        (0..self.side).contains(&x)
            && (0..self.side).contains(&y)
            && self.bits[y as usize * self.words + x as usize / 64] >> (x % 64) & 1 != 0
    }

    /// Set or clear the square of cells within `r` of `(x, y)`.
    pub fn stamp(&mut self, x: i32, y: i32, r: i32, on: bool) {
        let (x0, x1) = ((x - r).max(0), (x + r).min(self.side - 1));
        if x0 > x1 {
            return;
        }
        let (a, b) = (x0 as usize / 64, x1 as usize / 64);
        for y in (y - r).max(0)..=(y + r).min(self.side - 1) {
            for w in a..=b {
                let mut m = !0u64;
                if w == a {
                    m &= !0 << (x0 % 64);
                }
                if w == b {
                    m &= !0 >> (63 - x1 % 64);
                }
                let v = &mut self.bits[y as usize * self.words + w];
                *v = if on { *v | m } else { *v & !m };
            }
        }
    }

    /// The cells whose middle lies inside `rings`, even-odd.
    pub fn filled(cell: i32, rings: &[Vec<Pt>]) -> Self {
        let mut m = Self::new(cell);
        for ring in rings {
            for (i, &b) in ring.iter().enumerate() {
                let a = ring[(i + ring.len() - 1) % ring.len()];
                let (a, b) = if a.1 <= b.1 { (a, b) } else { (b, a) };
                // Row r has its middle at cell * r + cell / 2 - BUFFER.
                let row = |y: i32| (y + BUFFER - cell / 2 + cell - 1).div_euclid(cell).clamp(0, m.side);
                for r in row(a.1)..row(b.1) {
                    let y = cell * r + cell / 2 - BUFFER;
                    let x = a.0 as f64 + f64::from(y - a.1) * f64::from(b.0 - a.0) / f64::from(b.1 - a.1);
                    let c = ((x + f64::from(BUFFER - cell / 2)) / f64::from(cell)).ceil().max(0.0) as i32;
                    if c < m.side {
                        m.bits[r as usize * m.words + c as usize / 64] ^= 1 << (c % 64);
                    }
                }
            }
        }
        for row in m.bits.chunks_mut(m.words) {
            let mut inside = 0u64;
            for w in row {
                for s in [1, 2, 4, 8, 16, 32] {
                    *w ^= *w << s;
                }
                *w ^= inside;
                inside = 0u64.wrapping_sub(*w >> 63);
            }
        }
        // The last word may reach past the side.
        let spare = m.words as i32 * 64 - m.side;
        if spare > 0 {
            m.bits.chunks_mut(m.words).for_each(|r| r[r.len() - 1] &= !0 >> spare);
        }
        m
    }

    pub fn add(&mut self, other: &Self) {
        self.bits.iter_mut().zip(&other.bits).for_each(|(a, b)| *a |= b);
    }

    /// Number of cells set in both.
    pub fn common(&self, other: &Self) -> u32 {
        self.bits.iter().zip(&other.bits).map(|(a, b)| (a & b).count_ones()).sum()
    }

    /// The outlines of what is set, holes too, as rings in tile units.
    /// Outer rings touch at most in corners.
    pub fn outlines(&self) -> Vec<Vec<Pt>> {
        // Walk with the inside on the right. Every ring has an edge that runs
        // to the right, below which the inside lies; it starts there.
        let mut seen = vec![0u64; self.bits.len()];
        let mut rings = Vec::new();
        for y in 0..self.side {
            for w in 0..self.words {
                let at = y as usize * self.words + w;
                let above = if y > 0 { self.bits[at - self.words] } else { 0 };
                loop {
                    let tops = self.bits[at] & !above & !seen[at];
                    if tops == 0 {
                        break;
                    }
                    let x = w as i32 * 64 + tops.trailing_zeros() as i32;
                    rings.push(self.walk(x, y, &mut seen));
                }
            }
        }
        rings
    }

    fn walk(&self, x0: i32, y0: i32, seen: &mut [u64]) -> Vec<Pt> {
        let mut ring = Vec::new();
        let (mut x, mut y, mut d) = (x0, y0, (1, 0));
        loop {
            if d == (1, 0) {
                seen[y as usize * self.words + x as usize / 64] |= 1 << (x % 64);
            }
            (x, y) = (x + d.0, y + d.1);
            // The cells ahead, right and left of the direction.
            let cell = |side: i32| {
                let (rx, ry) = (-d.1 * side, d.0 * side);
                self.get(x + (d.0 + rx - 1) / 2, y + (d.1 + ry - 1) / 2)
            };
            let next = match (cell(1), cell(-1)) {
                (true, true) => (d.1, -d.0),
                (true, false) => d,
                _ => (-d.1, d.0),
            };
            if next != d {
                ring.push((x * self.cell - BUFFER, y * self.cell - BUFFER));
                d = next;
            }
            if (x, y, d) == (x0, y0, (1, 0)) {
                return ring;
            }
        }
    }
}

/// Twice the area of a ring; positive if it runs clockwise on the screen.
pub fn area2(ring: &[Pt]) -> i64 {
    ring.iter()
        .zip(ring.iter().cycle().skip(1))
        .map(|(a, b)| i64::from(a.0) * i64::from(b.1) - i64::from(b.0) * i64::from(a.1))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outlines_fill_to_the_same_cells() {
        let mut s = 1u32;
        let mut next = |n: i32| {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (s >> 8) as i32 % n
        };
        for cell in [8, 4] {
            let mut m = Mask::new(cell);
            for _ in 0..150 {
                let (x, y, r) = (next(m.side), next(m.side), next(30));
                m.stamp(x, y, r, true);
                m.stamp(x + next(20) - 10, y + next(20) - 10, r / 3, false);
            }
            let rings = m.outlines();
            assert!(rings.len() > 20);
            assert!(Mask::filled(cell, &rings).bits == m.bits);
            assert_eq!(rings.iter().map(|r| area2(r)).sum::<i64>(), {
                let n: u32 = m.bits.iter().map(|w| w.count_ones()).sum();
                2 * i64::from(n) * i64::from(cell * cell)
            });
        }
        assert!(Mask::new(8).outlines().is_empty());
    }

    #[test]
    fn fill_matches_a_test_of_every_cell() {
        let ring = vec![(-300, 100), (2000, -50), (4100, 3000), (1500, 1800), (900, 4090)];
        let m = Mask::filled(8, std::slice::from_ref(&ring));
        for y in 0..m.side {
            for x in 0..m.side {
                let (px, py) = (f64::from(x * 8 + 4 - BUFFER), f64::from(y * 8 + 4 - BUFFER));
                let crossings = ring.iter().zip(ring.iter().cycle().skip(1)).filter(|(a, b)| {
                    let (a, b) = ((f64::from(a.0), f64::from(a.1)), (f64::from(b.0), f64::from(b.1)));
                    (a.1 <= py) != (b.1 <= py) && a.0 + (py - a.1) * (b.0 - a.0) / (b.1 - a.1) <= px
                });
                assert_eq!(m.get(x, y), crossings.count() % 2 == 1, "{x},{y}");
            }
        }
    }
}

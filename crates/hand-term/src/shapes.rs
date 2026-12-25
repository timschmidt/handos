//! Lines, blocks and braille, drawn for the size of the cell so that they join.

/// Weights of the four arms of U+2500 to U+257F, two bits each from the lowest:
/// left, up, right, down. 0 none, 1 light, 2 heavy, 3 double.
#[rustfmt::skip]
const ARMS: [u8; 128] = [
    0x11, 0x22, 0x44, 0x88, 0x11, 0x22, 0x44, 0x88, 0x11, 0x22, 0x44, 0x88, 0x50, 0x60, 0x90, 0xa0,
    0x41, 0x42, 0x81, 0x82, 0x14, 0x24, 0x18, 0x28, 0x05, 0x06, 0x09, 0x0a, 0x54, 0x64, 0x58, 0x94,
    0x98, 0x68, 0xa4, 0xa8, 0x45, 0x46, 0x49, 0x85, 0x89, 0x4a, 0x86, 0x8a, 0x51, 0x52, 0x61, 0x62,
    0x91, 0x92, 0xa1, 0xa2, 0x15, 0x16, 0x25, 0x26, 0x19, 0x1a, 0x29, 0x2a, 0x55, 0x56, 0x65, 0x66,
    0x59, 0x95, 0x99, 0x5a, 0x69, 0x96, 0xa5, 0x6a, 0xa6, 0x9a, 0xa9, 0xaa, 0x11, 0x22, 0x44, 0x88,
    0x33, 0xcc, 0x70, 0xd0, 0xf0, 0x43, 0xc1, 0xc3, 0x34, 0x1c, 0x3c, 0x07, 0x0d, 0x0f, 0x74, 0xdc,
    0xfc, 0x47, 0xcd, 0xcf, 0x73, 0xd1, 0xf3, 0x37, 0x1d, 0x3f, 0x77, 0xdd, 0xff, 0x50, 0x41, 0x05,
    0x14, 0x00, 0x00, 0x00, 0x01, 0x04, 0x10, 0x40, 0x02, 0x08, 0x20, 0x80, 0x21, 0x84, 0x12, 0x48,
];

const LEFT: usize = 0;
const UP: usize = 1;
const RIGHT: usize = 2;
const DOWN: usize = 3;

/// A cell being drawn. Bit 7 of a row is its left pixel.
struct Pad<'a> {
    w: i32,
    h: i32,
    rows: &'a mut [u8],
}

impl Pad<'_> {
    fn dot(&mut self, x: i32, y: i32) {
        if (0..self.w).contains(&x) && (0..self.h).contains(&y) {
            self.rows[y as usize] |= 0x80 >> x;
        }
    }

    /// Fill from `(x0, y0)` to `(x1, y1)`, both included.
    fn fill(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.dot(x, y);
            }
        }
    }
}

/// Draw `ch` if it is one of the shapes. `odd` says whether the cell starts on
/// an odd pixel, across and down, so that shades go on from cell to cell.
pub(crate) fn draw(ch: char, w: usize, h: usize, odd: (bool, bool), rows: &mut [u8]) -> bool {
    let (w, h) = (w as i32, h as i32);
    let mut p = Pad { w, h, rows };
    let c = ch as u32;
    match c {
        // The scan lines of the DEC set.
        0x23ba..=0x23bd => {
            let y = [0, h / 4, h - 1 - h / 4, h - 1][c as usize - 0x23ba];
            p.fill(0, y, w - 1, y);
        }
        0x2571..=0x2573 => {
            for y in 0..h {
                let x = y * w / h;
                if c != 0x2571 {
                    p.dot(x, y);
                }
                if c != 0x2572 {
                    p.dot(w - 1 - x, y);
                }
            }
        }
        0x2500..=0x257f => lines(&mut p, c),
        0x2580..=0x259f => blocks(&mut p, c, odd),
        0x2800..=0x28ff => {
            let size = w / 3;
            for dot in 0..8 {
                if c >> dot & 1 != 0 {
                    // Dots 1 to 3 and 4 to 6 go down the columns, 7 and 8 are below.
                    let (col, row) = if dot < 6 { (dot / 3, dot % 3) } else { (dot - 6, 3) };
                    let (x, y) = ((col * 2 + 1) * w / 4 - size / 2, (row * 2 + 1) * h / 8 - size / 2);
                    p.fill(x, y, x + size - 1, y + size - 1);
                }
            }
        }
        _ => return false,
    }
    true
}

fn lines(p: &mut Pad, c: u32) {
    let arms = ARMS[c as usize - 0x2500];
    let arm = |i: usize| arms >> (2 * i) & 3;
    let (w, h) = (p.w, p.h);
    let (cx, cy) = ((w - 1) / 2, (h - 1) / 2);
    let round = (0x256d..=0x2570).contains(&c);

    // First and last line of an arm, measured from the centre.
    let edges = |weight: u8| match weight {
        2 => (0, 1),
        3 => (-1, 1),
        _ => (0, 0),
    };
    // Each arm is one line or two. A line ends at the arm across it on its own
    // side if there is one, else it goes on to the outer line of the other.
    for i in [LEFT, UP, RIGHT, DOWN] {
        let weight = arm(i);
        if weight == 0 {
            continue;
        }
        let toward_start = i == LEFT || i == UP;
        let (before, after) = if i % 2 == 0 { (arm(UP), arm(DOWN)) } else { (arm(LEFT), arm(RIGHT)) };
        let through = arm((i + 2) % 4) != 0;
        let (lo, hi) = edges(weight);
        for line in lo..=hi {
            if weight == 3 && line == 0 {
                continue;
            }
            let (near, far) = match line {
                _ if weight != 3 => (before.max(after), 0),
                -1 => (before, after),
                _ => (after, before),
            };
            let stops = if weight != 3 { before != 0 && after != 0 && !through } else { near != 0 };
            // Where the line ends: at the near or the far edge of what it meets.
            let across = edges(if near != 0 { near } else { far });
            let end = match (toward_start, stops) {
                (true, true) => across.0,
                (true, false) => across.1,
                (false, true) => across.1,
                (false, false) => across.0,
            };
            // Round corners leave out the corner itself.
            let end = if round && i % 2 == 0 { end + if toward_start { -1 } else { 1 } } else { end };
            match i {
                LEFT => p.fill(0, cy + line, cx + end, cy + line),
                RIGHT => p.fill(cx + end, cy + line, w - 1, cy + line),
                UP => p.fill(cx + line, 0, cx + line, cy + end - round as i32),
                _ => p.fill(cx + line, cy + end + round as i32, cx + line, h - 1),
            }
        }
    }
    // Dashes: cut gaps into the plain lines.
    let gaps = match c {
        0x254c..=0x254f => 2,
        0x2504..=0x2507 => 3,
        0x2508..=0x250b => 4,
        _ => return,
    };
    let across = arm(LEFT) != 0;
    let length = if across { w } else { h };
    // Cells narrower than two pixels a dash show fewer of them.
    let gaps = gaps.min(length / 2);
    for g in 1..=gaps {
        let at = g * length / gaps - 1;
        if across {
            p.rows.iter_mut().for_each(|r| *r &= !(0x80 >> at));
        } else {
            p.rows[at as usize] = 0;
        }
    }
}

fn blocks(p: &mut Pad, c: u32, odd: (bool, bool)) {
    let (w, h) = (p.w, p.h);
    let n = c as i32 - 0x2580;
    match n {
        0 => p.fill(0, 0, w - 1, h / 2 - 1),
        1..=8 => p.fill(0, h - (h * n + 4) / 8, w - 1, h - 1),
        9..=15 => p.fill(0, 0, (w * (16 - n) + 4) / 8 - 1, h - 1),
        16 => p.fill(w - w / 2, 0, w - 1, h - 1),
        17..=19 => {
            for y in 0..h {
                for x in 0..w {
                    let (ax, ay) = (x + odd.0 as i32, y + odd.1 as i32);
                    let even = (ax + ay) % 2 == 0;
                    let sparse = ax % 2 == 0 && ay % 2 == 0;
                    let on = match n {
                        17 => sparse,
                        18 => even,
                        _ => ax % 2 != 0 || ay % 2 != 0,
                    };
                    if on {
                        p.dot(x, y);
                    }
                }
            }
        }
        20 => p.fill(0, 0, w - 1, 0),
        21 => p.fill(w - 1, 0, w - 1, h - 1),
        _ => {
            // Quarters: upper left, upper right, lower left, lower right.
            const QUARTERS: [u8; 10] = [4, 8, 1, 13, 9, 7, 11, 2, 6, 14];
            let q = QUARTERS[n as usize - 22];
            let (mx, my) = (w / 2, h / 2);
            for (bit, x0, y0, x1, y1) in [(1, 0, 0, mx, my), (2, mx, 0, w, my), (4, 0, my, mx, h), (8, mx, my, w, h)] {
                if q & bit != 0 {
                    p.fill(x0, y0, x1 - 1, y1 - 1);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn art(ch: char, w: usize, h: usize) -> String {
        let mut rows = [0u8; 16];
        assert!(draw(ch, w, h, (false, false), &mut rows[..h]));
        let line = |r: &u8| (0..w).map(|x| if r & 0x80 >> x != 0 { '#' } else { '.' }).collect::<String>();
        rows[..h].iter().map(line).collect::<Vec<_>>().join("\n")
    }

    /// Lines of neighbours meet: an arm reaches its edge of the cell at the
    /// same place as the straight line of its weight.
    #[test]
    fn arms_reach_the_edges() {
        for (w, h) in [(4, 8), (5, 8), (6, 12), (8, 16)] {
            let edge = |ch: char, side: usize| -> Vec<char> {
                let a: Vec<Vec<char>> = art(ch, w, h).lines().map(|l| l.chars().collect()).collect();
                match side {
                    LEFT => a.iter().map(|r| r[0]).collect(),
                    RIGHT => a.iter().map(|r| r[w - 1]).collect(),
                    UP => a[0].clone(),
                    _ => a[h - 1].clone(),
                }
            };
            let dashed = |c: u32| matches!(c, 0x2504..=0x250b | 0x254c..=0x254f | 0x2571..=0x2573);
            for c in (0x2500..=0x257f).filter(|&c| !dashed(c)) {
                let ch = char::from_u32(c).unwrap();
                for side in 0..4 {
                    let weight = ARMS[c as usize - 0x2500] >> (2 * side) & 3;
                    if side == LEFT && w == 4 {
                        // Double upright lines take the first column here.
                        continue;
                    }
                    let straight = if side % 2 == 0 { ['─', '━', '═'] } else { ['│', '┃', '║'] };
                    let want = match weight {
                        0 => vec!['.'; if side % 2 == 0 { h } else { w }],
                        n => edge(straight[n as usize - 1], side),
                    };
                    assert_eq!(edge(ch, side), want, "{ch} side {side} at {w} x {h}\n{}", art(ch, w, h));
                }
            }
        }
    }

    #[test]
    fn double_corners_do_not_cross() {
        assert_eq!(art('╔', 5, 8), ".....\n.....\n.####\n.#...\n.#.##\n.#.#.\n.#.#.\n.#.#.");
        assert_eq!(art('╬', 5, 8), ".#.#.\n.#.#.\n##.##\n.....\n##.##\n.#.#.\n.#.#.\n.#.#.");
    }
}

//! A coloured picture of a map, as tile servers have them, in black and white.
//!
//! Such pictures are made of pale areas with thin lines and small letters on
//! them. Spreading the greys out as for a photograph leaves nothing that could
//! be read. So this does what somebody would who copies the map with a pen:
//! whatever is darker than what lies around it becomes black, and areas get a
//! few dots, more of them where there is water or wood. White roads stay white
//! between them. A row at a time; five ways were compared with real pictures.

use crate::draw::{Bitmap, SIZE};

const SIDE: usize = SIZE as usize;
/// "Around it" is so far in each direction.
const FAR: usize = 3;
const ROWS: usize = 2 * FAR + 1;
/// So much darker than that is a line, and below this everything is black.
const DARKER: u32 = 18;
const BLACK: u8 = 115;

/// Bytes that a [`Pen`] works in: the last rows, how light they are and how
/// many of 16 pixels are black.
pub const ROOM: usize = 2 * ROWS * SIDE;

/// Takes the rows from the top on. What was not drawn is white.
pub struct Pen<'a> {
    luma: &'a mut [[u8; SIDE]],
    tone: &'a mut [[u8; SIDE]],
    out: &'a mut Bitmap,
    taken: usize,
}

/// Which pixels of 4 × 4 become black first.
const ORDER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

/// How many of 16 pixels are black in an area of this colour.
fn tone([r, g, b]: [u8; 3], luma: u8) -> u8 {
    if b > r.saturating_add(25) && luma < 235 {
        // Water.
        5
    } else if g > r.saturating_add(12) && g > b.saturating_add(12) && luma < 215 {
        // Wood.
        2
    } else {
        u8::from(luma < 228)
    }
}

impl<'a> Pen<'a> {
    pub fn new(room: &'a mut [u8; ROOM], out: &'a mut Bitmap) -> Self {
        out.0.fill(0);
        let (luma, tone) = room.as_chunks_mut().0.split_at_mut(ROWS);
        Self { luma, tone, out, taken: 0 }
    }

    /// The next row. More than the picture has are left out, and of a shorter
    /// one the rest is white.
    pub fn row(&mut self, px: &[[u8; 3]]) {
        if self.taken == SIDE {
            return;
        }
        let at = self.taken % ROWS;
        let (luma, tones) = (&mut self.luma[at], &mut self.tone[at]);
        let all = px.iter().copied().chain(core::iter::repeat([255; 3]));
        for ((l, t), c) in luma.iter_mut().zip(tones).zip(all) {
            let [r, g, b] = c.map(u32::from);
            *l = ((77 * r + 150 * g + 29 * b) >> 8) as u8;
            *t = tone(c, *l);
        }
        self.taken += 1;
        if let Some(y) = self.taken.checked_sub(FAR + 1) {
            self.draw(y);
        }
    }

    /// Draws row `y`. Beyond the edges it looks as at the edges.
    fn draw(&mut self, y: usize) {
        let last = self.taken - 1;
        let (luma, tone) = (&*self.luma, &*self.tone);
        let around = core::array::from_fn::<_, ROWS, _>(|i| &luma[(y + i).saturating_sub(FAR).min(last) % ROWS]);
        let column = |x: usize| around.iter().map(|r| u32::from(r[x.min(SIDE - 1)])).sum::<u32>();
        let mut sum = (0..ROWS).map(|i| column(i.saturating_sub(FAR))).sum::<u32>();
        let (luma, tone) = (&luma[y % ROWS], &tone[y % ROWS]);
        const ALL: u32 = (ROWS * ROWS) as u32;
        for (x, (&l, &t)) in luma.iter().zip(tone).enumerate() {
            let is_line = l < BLACK || (u32::from(l) + DARKER) * ALL < sum;
            if is_line || ORDER[y % 4][x % 4] < t {
                self.out.set(x as i32, y as i32, true);
            }
            sum = sum + column(x + FAR + 1) - column(x.saturating_sub(FAR));
        }
    }

    /// The last rows, which waited for what is below them. True if none was
    /// missing.
    pub fn end(mut self) -> bool {
        for y in self.taken.saturating_sub(FAR)..self.taken {
            self.draw(y);
        }
        self.taken == SIDE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAND: [u8; 3] = [242, 239, 233];
    const STREETS: [u8; 3] = [224, 223, 223];
    const WATER: [u8; 3] = [170, 211, 223];
    const WOOD: [u8; 3] = [173, 209, 158];

    fn drawn(color: impl Fn(usize, usize) -> [u8; 3]) -> Bitmap {
        let (mut rows, mut out) = (Box::new([0; ROOM]), Bitmap([!0; 2048]));
        let mut pen = Pen::new(&mut rows, &mut out);
        for y in 0..256 {
            pen.row(&core::array::from_fn::<_, 256, _>(|x| color(x, y)));
        }
        assert!(pen.end());
        out
    }

    fn blacks(b: &Bitmap, x: core::ops::Range<i32>, y: core::ops::Range<i32>) -> usize {
        y.flat_map(|y| x.clone().map(move |x| (x, y))).filter(|(x, y)| b.get(*x, *y)).count()
    }

    #[test]
    fn areas_are_told_apart_by_their_dots() {
        for (color, want) in [(LAND, 0), (STREETS, 1), (WOOD, 2), (WATER, 5), ([255; 3], 0), ([0; 3], 16)] {
            let b = drawn(|_, _| color);
            // Also at the edges, where there is nothing around.
            for (x, y) in [(0, 0), (252, 0), (0, 252), (252, 252), (100, 100)] {
                assert_eq!(blacks(&b, x..x + 4, y..y + 4), want, "{color:?} {x} {y}");
            }
        }
    }

    /// A white road with pale edges, and grey letters as thin as they come.
    #[test]
    fn thin_lines_stay_whole() {
        let b = drawn(|x, y| match (x, y) {
            (100 | 107, _) => [190, 185, 180],
            (101..=106, _) => [255; 3],
            (150..=180, 50) => [140; 3],
            (_, 255) | (255, _) => [150; 3],
            _ => STREETS,
        });
        assert_eq!((blacks(&b, 100..101, 0..250), blacks(&b, 107..108, 0..250)), (250, 250));
        assert_eq!(blacks(&b, 101..107, 0..250), 0);
        assert_eq!(blacks(&b, 150..181, 50..51), 31);
        // At the edges too, where nobody knows what follows.
        assert_eq!((blacks(&b, 0..90, 255..256), blacks(&b, 255..256, 0..240)), (90, 240));
    }

    #[test]
    fn what_is_missing_is_white() {
        let (mut rows, mut out) = (Box::new([0; ROOM]), Bitmap([!0; 2048]));
        let mut pen = Pen::new(&mut rows, &mut out);
        for n in [0, 10, 300] {
            pen.row(&vec![[0; 3]; n]);
        }
        assert!(!pen.end());
        assert_eq!((blacks(&out, 0..256, 0..1), blacks(&out, 0..256, 1..2)), (0, 10));
        assert_eq!((blacks(&out, 0..256, 2..3), blacks(&out, 0..256, 3..256)), (256, 0));
        assert!(!Pen::new(&mut rows, &mut out).end());
        // And more than there is room for does no harm.
        let mut pen = Pen::new(&mut rows, &mut out);
        (0..300).for_each(|_| pen.row(&[LAND; 256]));
        assert!(pen.end());
    }
}

//! Where pixels go: the [`Surface`] trait and the panel's own pixel order.

use crate::tokens::screen::{HEIGHT, WIDTH};

/// 32-pixel words in one screen.
pub const WORDS: usize = (WIDTH * HEIGHT / 32) as usize;

/// A one-bit picture that a [`Canvas`](crate::Canvas) draws on.
///
/// Pixels travel in groups of 32 of one row; the top bit is the leftmost.
/// Set bits mean black. The canvas clips first: it never sets a `mask` bit
/// for a pixel outside [`size`](Surface::size).
pub trait Surface {
    /// Width and height.
    fn size(&self) -> (i32, i32);
    /// Pixels `x..x + 32` of row `y` whose `mask` bit is set take the colour
    /// of their `black` bit; the others stay.
    fn write(&mut self, x: i32, y: i32, mask: u32, black: u32);
    /// Pixels `x..x + 32` of row `y`; those outside read as white.
    fn read(&self, x: i32, y: i32) -> u32;
}

/// The panel's words as the `uc8253` driver keeps them: rows of 240 pixels
/// without gaps, bytes in ascending order, the leftmost pixel in a byte's top
/// bit, 1 for white. Draw into `Panel(frame.words_mut())`, or into a spare
/// buffer when the driver should see only what really changed.
pub struct Panel<'a>(pub &'a mut [u32; WORDS]);

impl Panel<'_> {
    #[inline]
    fn merge(&mut self, i: usize, mask: u32, black: u32) {
        if mask != 0
            && let Some(w) = self.0.get_mut(i)
        {
            let m = mask.swap_bytes();
            *w = (*w & !m) | (m & !black.swap_bytes());
        }
    }
}

impl Surface for Panel<'_> {
    fn size(&self) -> (i32, i32) {
        (WIDTH, HEIGHT)
    }

    #[inline]
    fn write(&mut self, x: i32, y: i32, mask: u32, black: u32) {
        let Ok(i) = usize::try_from(y * WIDTH + x) else { return };
        let s = (i % 32) as u32;
        self.merge(i / 32, mask >> s, black >> s);
        if s != 0 {
            self.merge(i / 32 + 1, mask << (32 - s), black << (32 - s));
        }
    }

    fn read(&self, x: i32, y: i32) -> u32 {
        if !(0..WIDTH).contains(&x) || !(0..HEIGHT).contains(&y) {
            return 0;
        }
        let i = (y * WIDTH + x) as usize;
        let get = |k: usize| self.0.get(k).map_or(0, |w| !w.swap_bytes());
        let s = (i % 32) as u32;
        let v = if s == 0 { get(i / 32) } else { get(i / 32) << s | get(i / 32 + 1) >> (32 - s) };
        let over = x + 32 - WIDTH;
        if over > 0 { v & u32::MAX << over } else { v }
    }
}

/// The same surface held sideways, 320 wide, as in `51-terminal-wide`: the
/// device is turned a quarter to the right. Slower, as every pixel moves
/// alone.
pub struct Sideways<'a>(pub &'a mut dyn Surface);

impl Surface for Sideways<'_> {
    fn size(&self) -> (i32, i32) {
        let (w, h) = self.0.size();
        (h, w)
    }

    fn write(&mut self, x: i32, y: i32, mut mask: u32, black: u32) {
        let h = self.0.size().1;
        while mask != 0 {
            let i = mask.leading_zeros();
            mask &= !(1 << (31 - i));
            self.0.write(y, h - 1 - x - i as i32, 1 << 31, black << i);
        }
    }

    fn read(&self, x: i32, y: i32) -> u32 {
        let (w, h) = self.0.size();
        if y < 0 || y >= w {
            return 0;
        }
        (0..32)
            .filter(|i| (0..h).contains(&(x + i)))
            .fold(0, |v, i| v | (self.0.read(y, h - 1 - x - i) >> 31) << (31 - i))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uc8253::Frame;

    /// The driver's own accessors are the reference for the pixel order.
    #[test]
    fn panel_has_the_drivers_pixel_order() {
        let mut f = Frame::white();
        let mut want = Frame::white();
        let mut seed = 7u32;
        let mut rnd = |n: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) % n
        };
        for _ in 0..3000 {
            let (x, y) = (rnd(240) as i32, rnd(320) as i32);
            let black = rnd(1 << 16) * 65_537;
            let mask = (rnd(1 << 16) * 40_503) & if x > 208 { u32::MAX << (x - 208) } else { u32::MAX };
            Panel(f.words_mut()).write(x, y, mask, black);
            for i in 0..32 {
                if mask << i >> 31 != 0 {
                    want.set(x + i, y, black << i >> 31 != 0);
                }
            }
        }
        assert!(f.words() == want.words());
        let p = Panel(f.words_mut());
        for (x, y) in [(0, 0), (5, 1), (209, 7), (239, 319), (17, 200)] {
            let v = p.read(x, y);
            for i in 0..32 {
                assert_eq!(v << i >> 31 != 0, want.get(x + i, y), "{x} {y} {i}");
            }
        }
    }

    #[test]
    fn sideways_matches_the_drivers_rotation() {
        let mut f = Frame::white();
        let mut want = Frame::white();
        want.set_rotation(uc8253::Rotation::Deg270);
        let mut p = Panel(f.words_mut());
        let mut s = Sideways(&mut p);
        assert_eq!(s.size(), (320, 240));
        s.write(300, 10, 0xffff_f000, 0xf0f0_f0f0);
        assert_eq!(s.read(300, 10), 0xf0f0_f000);
        for i in 0..20 {
            want.set(300 + i, 10, 0xf0f0_f0f0u32 << i >> 31 != 0);
        }
        assert!(f.words() == want.words());
    }
}

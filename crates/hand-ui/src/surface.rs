//! Where pixels go: the [`Surface`] trait and the panel's own pixel order.

use crate::geom::Rect;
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
    /// What the pixels mean. Only a screen reader listens.
    fn tell(&mut self, _: Told<'_>) {}
    /// Somebody listens: what takes time to say is worth it.
    fn is_heard(&self) -> bool {
        false
    }
}

/// What was drawn, in words. Places are those of the screen as the owner holds
/// it, also on one that lies on its [side](Sideways).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Told<'a> {
    /// A text, or the rest of the paragraph that was told before.
    Text { at: Rect, text: &'a str, goes_on: bool },
    /// A line of a program or of a terminal. It keeps its number when others
    /// push it elsewhere. `here`: the caret is in it. One line alone is all
    /// that is told of its text; with several, new ones are news.
    Line { at: Rect, text: &'a str, number: u64, here: bool },
    /// A password, a code, a key: that it is there may be said, but not what it
    /// is, unless the owner [asks](Told::Speak) for it. `apart`: the focus
    /// cannot go there.
    Hidden { at: Rect, text: &'a str, apart: bool },
    /// A switch, a checkbox or a dot of a group.
    Switch { at: Rect, on: bool },
    /// A slider, in percent.
    Level { at: Rect, percent: u8 },
    /// What lies here is a part of something longer, which can be moved.
    View { at: Rect, part: Extent },
    /// Keys act on what lies here.
    Focus(Rect),
    /// The same, and letters change the text.
    Field(Rect),
    /// All that follows lies over what was there. It was opened at this time.
    Layer(u64),
    /// All that follows is news and goes away by itself.
    News,
    /// The owner wants to hear again what has the focus: letter by letter, and
    /// with or without what is hidden.
    Speak { letters: bool, secrets: bool },
}

/// Which part of something longer can be seen: see [`Told::View`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Extent {
    /// Of several lists that are shown in the same place, this one.
    pub group: u16,
    /// Pixels of it above the upper edge, or any number that grows with them.
    pub first: i32,
    /// The height of a row, or 0 for a text that runs on.
    pub row: i32,
    /// So many things stand side by side in a row, with their names below them.
    pub across: u8,
    /// Nothing comes before it, and nothing after it.
    pub is_top: bool,
    pub is_end: bool,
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

/// Rows that [`Sideways`] turns at once.
const BAND: usize = 32;
/// Words in one of its rows.
const ACROSS: usize = (HEIGHT / 32) as usize;

/// The same surface held sideways, 320 wide, as in `51-terminal-wide`: the
/// device is turned a quarter to the right.
///
/// A row here is a column there, so moving each pixel alone would be slow.
/// This collects what is drawn in a band of 32 rows, 2.6 KB, and turns it in
/// blocks of 32 by 32 when the drawing goes on in another band, and at the
/// end, when it is dropped.
pub struct Sideways<'a> {
    under: &'a mut dyn Surface,
    /// The number of the band.
    band: i32,
    /// A bit for each column of words with something in it.
    used: u32,
    mask: [[u32; ACROSS]; BAND],
    black: [[u32; ACROSS]; BAND],
}

/// Row `i`, bit `j` changes places with row `j`, bit `i`, counted from the
/// top bit.
fn turn(b: &mut [u32; 32]) {
    let (mut half, mut m) = (16, 0x0000_ffff);
    while half != 0 {
        for pair in b.chunks_exact_mut(2 * half) {
            let (above, below) = pair.split_at_mut(half);
            for (a, b) in above.iter_mut().zip(below) {
                let t = (*a ^ *b >> half) & m;
                *a ^= t;
                *b ^= t << half;
            }
        }
        half /= 2;
        m ^= m << half;
    }
}

impl<'a> Sideways<'a> {
    #[must_use]
    pub fn new(under: &'a mut dyn Surface) -> Self {
        Self { under, band: 0, used: 0, mask: [[0; ACROSS]; BAND], black: [[0; ACROSS]; BAND] }
    }

    fn flush(&mut self) {
        let h = self.under.size().1;
        for i in 0..ACROSS {
            if self.used >> i & 1 == 0 {
                continue;
            }
            let mut mask = self.mask.each_mut().map(|row| core::mem::take(&mut row[i]));
            let mut black = self.black.each_ref().map(|row| row[i]);
            turn(&mut mask);
            turn(&mut black);
            for (y, (mask, black)) in (0..).zip(mask.iter().zip(&black)) {
                if *mask != 0 {
                    self.under.write(self.band * 32, h - 1 - 32 * i as i32 - y, *mask, *black);
                }
            }
        }
        self.used = 0;
    }

    fn merge(&mut self, i: usize, y: usize, mask: u32, black: u32) {
        if mask != 0
            && let (Some(m), Some(b)) = (self.mask[y].get_mut(i), self.black[y].get_mut(i))
        {
            *m |= mask;
            *b = *b & !mask | black & mask;
            self.used |= 1 << i;
        }
    }
}

impl Drop for Sideways<'_> {
    fn drop(&mut self) {
        self.flush();
    }
}

impl Surface for Sideways<'_> {
    fn size(&self) -> (i32, i32) {
        let (w, h) = self.under.size();
        (h, w)
    }

    fn write(&mut self, x: i32, y: i32, mask: u32, black: u32) {
        let Ok(at) = usize::try_from(x) else { return };
        if y >> 5 != self.band {
            self.flush();
            self.band = y >> 5;
        }
        let (i, s, y) = (at / 32, at % 32, (y & 31) as usize);
        self.merge(i, y, mask >> s, black >> s);
        if s != 0 {
            self.merge(i + 1, y, mask << (32 - s), black << (32 - s));
        }
    }

    fn read(&self, x: i32, y: i32) -> u32 {
        let (w, h) = self.under.size();
        if y < 0 || y >= w {
            return 0;
        }
        let row = (y & 31) as usize;
        let pixel = |x: i32| {
            let (i, bit) = ((x / 32) as usize, x % 32);
            let waits = y >> 5 == self.band && self.mask[row].get(i).is_some_and(|m| m << bit >> 31 != 0);
            if waits { self.black[row][i] << bit >> 31 } else { self.under.read(y, h - 1 - x) >> 31 }
        };
        (0..32).filter(|i| (0..h).contains(&(x + i))).fold(0, |v, i| v | pixel(x + i) << (31 - i))
    }

    fn tell(&mut self, what: Told<'_>) {
        self.under.tell(what);
    }

    fn is_heard(&self) -> bool {
        self.under.is_heard()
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

    /// The slow way: each pixel through the driver's own rotation.
    #[test]
    fn sideways_matches_the_drivers_rotation() {
        let mut f = Frame::white();
        let mut want = Frame::white();
        want.set_rotation(uc8253::Rotation::Deg270);
        let mut p = Panel(f.words_mut());
        let mut s = Sideways::new(&mut p);
        assert_eq!(s.size(), (320, 240));
        let mut seed = 11u32;
        let mut rnd = |n: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) % n
        };
        for k in 0..20_000 {
            // Often near the last place, as text is drawn, or far away.
            let (x, y) = (rnd(320) as i32, if k % 5 == 0 { rnd(240) } else { rnd(20) + k / 200 } as i32);
            let black = rnd(1 << 16) * 65_537;
            let mask = (rnd(1 << 16) * 40_503) & if x > 288 { u32::MAX << (x - 288) } else { u32::MAX };
            s.write(x, y, mask, black);
            for i in 0..32 {
                if mask << i >> 31 != 0 {
                    want.set(x + i, y, black << i >> 31 != 0);
                }
            }
            let (x, y) = (rnd(330) as i32 - 5, if k % 2 == 0 { y } else { rnd(250) as i32 - 5 });
            let v = s.read(x, y);
            for i in 0..32 {
                let there = (0..320).contains(&(x + i)) && (0..240).contains(&y);
                assert_eq!(v << i >> 31 != 0, there && want.get(x + i, y), "{x} {y} {i}");
            }
        }
        drop(s);
        assert!(f.words() == want.words());
    }
}

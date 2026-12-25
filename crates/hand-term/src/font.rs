//! Fixed-cell faces and what stands in for a character they lack.

use crate::compose::{bare, compose};
use crate::shapes;

/// Rows of the tallest face.
pub const MAX_HEIGHT: usize = 16;

/// One cell of pixels: a byte for each row, bit 7 at the left, 1 is ink.
pub type Glyph = [u8; MAX_HEIGHT];

/// A bitmap font in which every character has the same size.
pub struct Face {
    pub width: usize,
    pub height: usize,
    /// First character, count, number of the first glyph.
    ranges: &'static [(u32, u32, usize)],
    bits: &'static [u8],
}

include!(concat!(env!("OUT_DIR"), "/faces.rs"));

/// All faces, smallest first. On the 240 by 320 panel they give 60, 48, 40
/// and 30 columns upright, and 80, 64, 53 and 40 sideways.
pub static FACES: [&Face; 4] = [&F4X8, &F5X8, &F6X12, &F8X16];

impl Face {
    /// The largest face that fits `cols` columns into `pixels`.
    pub fn for_columns(cols: usize, pixels: usize) -> Option<&'static Face> {
        FACES.into_iter().rev().find(|f| f.width * cols <= pixels)
    }

    fn bits(&self, ch: char) -> Option<&'static [u8]> {
        let c = ch as u32;
        let i = self.ranges.partition_point(|r| r.0 <= c).checked_sub(1)?;
        let (first, count, glyph) = self.ranges[i];
        let n = c - first;
        (n < count).then(|| &self.bits[(glyph + n as usize) * self.height..][..self.height])
    }

    /// The pixels for a character with its marks. `odd` is whether the cell
    /// starts at an odd pixel, across and down.
    pub fn glyph(&self, ch: char, marks: impl Iterator<Item = char>, odd: (bool, bool)) -> Glyph {
        let ch = marks.fold(ch, |c, m| compose(c, m).unwrap_or(c));
        let mut out = [0; MAX_HEIGHT];
        if shapes::draw(ch, self.width, self.height, odd, &mut out[..self.height]) {
            return out;
        }
        let same = lookalike(ch);
        for c in [Some(ch), same, bare(ch)].into_iter().flatten() {
            if let Some(bits) = self.bits(c) {
                out[..self.height].copy_from_slice(bits);
                return out;
            }
            // The smallest face has more signs than the next two. Set it on the same base line.
            if let Some(bits) = F4X8.bits(c) {
                let (right, down) = ((self.width - F4X8.width) / 2, (self.height - F4X8.height) / 2);
                for (o, b) in out[down..].iter_mut().zip(bits) {
                    *o = b >> right;
                }
                return out;
            }
        }
        self.missing()
    }

    /// An empty box, for a character that no face has.
    fn missing(&self) -> Glyph {
        let mut out = [0; MAX_HEIGHT];
        let full = 0xffu8 << (8 - self.width);
        let inside = full & full << 1;
        let sides = inside & !(inside << 1 & inside >> 1);
        for o in &mut out[1..self.height - 1] {
            *o = sides;
        }
        (out[1], out[self.height - 2]) = (inside, inside);
        out
    }

    /// Whether the face, or something that stands in for it, shows `ch`.
    pub fn has(&self, ch: char) -> bool {
        self.glyph(ch, core::iter::empty(), (false, false)) != self.missing()
    }
}

/// A more common character of the same look.
fn lookalike(ch: char) -> Option<char> {
    Some(match ch {
        '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' => ' ',
        '\u{2010}'..='\u{2015}' | '\u{2212}' | '\u{2043}' => '-',
        '‘' | '’' | '‛' | '′' => '\'',
        '“' | '”' | '‟' | '″' => '"',
        '‚' => ',',
        '∗' | '✱' | '✳' | '✶' | '✻' | '✽' | '✢' | '⁎' => '*',
        '⋅' | '∙' | '‧' => '·',
        '➜' | '➔' | '⟶' | '➤' => '→',
        '⟵' => '←',
        '✔' | '✅' | '☑' => '✓',
        '✖' | '✕' | '✘' | '❌' => '✗',
        '◉' | '⬤' | '⏺' => '●',
        '◯' | '◌' => '○',
        '▪' | '◼' | '⬛' => '■',
        '▫' | '◻' | '⬜' => '□',
        '⚡' => '!',
        '❱' | '〉' | '⟩' => '>',
        '❰' | '〈' | '⟨' => '<',
        '∣' | '❘' => '|',
        '∼' | '〜' => '~',
        '⁄' | '∕' => '/',
        'ı' => 'i',
        'ł' => 'l',
        'Ł' => 'L',
        'đ' => 'd',
        'Đ' => 'Ð',
        _ => return None,
    })
}

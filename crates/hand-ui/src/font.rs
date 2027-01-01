//! One-bit fonts, and measuring, shortening and breaking text.
//!
//! `assets/generate.py` rasterises every face on the PC. A `.hfnt` file is:
//!
//! - 12 bytes of header: `HF`, version 1, height of the capitals, cell width
//!   and height (0 for proportional faces), then as little-endian `u16` the
//!   number of ranges, the number of glyphs and the glyph for missing
//!   characters;
//! - the ranges, three `u16` each: first character, count, first glyph;
//! - for proportional faces 7 bytes per glyph: offset of its bits (`u16`),
//!   width, height, advance, and as signed bytes the position of its top left
//!   pixel from the pen and the top of the capitals;
//! - the bits: rows without gaps, each glyph starting on a new byte. Fixed
//!   cells follow each other in glyph order.
//!
//! Characters are drawn one by one: there is no kerning, no joining of
//! combining marks and no right-to-left text.

/// A face. One that nothing uses is not linked; those of books the firmware
/// finds elsewhere, see [`Faces`].
#[derive(Clone, Copy, Debug)]
pub struct Font {
    /// Height of the capitals; for fixed cells the height of the cell.
    pub cap: i32,
    cell: (i32, i32),
    missing: u16,
    ranges: &'static [u8],
    table: &'static [u8],
    bits: &'static [u8],
}

/// One character's picture and measures.
#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    pub w: i32,
    pub h: i32,
    pub advance: i32,
    /// Top left pixel, from the pen and the top of the capitals.
    pub dx: i32,
    pub dy: i32,
    bits: &'static [u8],
}

impl Glyph {
    /// Up to 32 pixels of row `y` from column `x`, leftmost in the top bit.
    #[must_use]
    pub fn row(&self, x: i32, y: i32) -> u32 {
        take(self.bits, (y * self.w + x) as usize, self.w - x)
    }
}

/// `n` (at most 32) bits of `data` from bit `at`, moved to the top.
#[inline]
pub(crate) fn take(data: &[u8], at: usize, n: i32) -> u32 {
    if n <= 0 {
        return 0;
    }
    let byte = |k: usize| u64::from(data.get(at / 8 + k).copied().unwrap_or(0));
    let five = byte(0) << 32 | byte(1) << 24 | byte(2) << 16 | byte(3) << 8 | byte(4);
    let v = (five << (at % 8) >> 8) as u32;
    if n < 32 { v & u32::MAX << (32 - n) } else { v }
}

const fn u16_at(d: &[u8], at: usize) -> u16 {
    if at + 1 < d.len() { u16::from_le_bytes([d[at], d[at + 1]]) } else { 0 }
}

impl Font {
    /// Reads a `.hfnt` file. Checked while compiling when used in a `static`.
    const fn new(file: &'static [u8]) -> Self {
        assert!(file.len() >= 12 && file[0] == b'H' && file[1] == b'F' && file[2] == 1, "not a font file");
        let cell = (file[4] as i32, file[5] as i32);
        let (_, rest) = file.split_at(12);
        let (ranges, rest) = rest.split_at(6 * u16_at(file, 6) as usize);
        let (table, bits) = rest.split_at(if cell.0 == 0 { 7 * u16_at(file, 8) as usize } else { 0 });
        Self { cap: file[3] as i32, cell, missing: u16_at(file, 10), ranges, table, bits }
    }

    /// The same for a file that comes from somewhere else: `None` if its parts
    /// do not lie inside.
    #[must_use]
    pub fn open(file: &'static [u8]) -> Option<Self> {
        let &[b'H', b'F', 1, cap, w, h, ..] = file else { return None };
        let count = |at| file.get(at..)?.first_chunk().map(|b| usize::from(u16::from_le_bytes(*b)));
        let (ranges, rest) = file.get(12..)?.split_at_checked(6 * count(6)?)?;
        let (table, bits) = rest.split_at_checked(if w == 0 { 7 * count(8)? } else { 0 })?;
        let missing = count(10)? as u16;
        let font = Self { cap: cap.into(), cell: (w.into(), h.into()), missing, ranges, table, bits };
        // The pen has to move.
        (font.glyph('?').advance > 0).then_some(font)
    }

    fn index(&self, c: char) -> Option<u16> {
        let c = u16::try_from(c as u32).ok()?;
        let (mut lo, mut hi) = (0, self.ranges.len() / 6);
        while lo < hi {
            let mid = lo.midpoint(hi);
            let first = u16_at(self.ranges, 6 * mid);
            if c < first {
                hi = mid;
            } else if c - first >= u16_at(self.ranges, 6 * mid + 2) {
                lo = mid + 1;
            } else {
                return Some(u16_at(self.ranges, 6 * mid + 4) + (c - first));
            }
        }
        None
    }

    /// True if the face has a picture for `c`.
    #[must_use]
    pub fn has(&self, c: char) -> bool {
        self.index(c).is_some()
    }

    /// The picture of `c`, or of `?` where the face has none.
    #[must_use]
    pub fn glyph(&self, c: char) -> Glyph {
        let i = usize::from(self.index(c).unwrap_or(self.missing));
        let (cw, ch) = self.cell;
        if cw != 0 {
            let at = i * ((cw * ch + 7) / 8) as usize;
            return Glyph { w: cw, h: ch, advance: cw, dx: 0, dy: 0, bits: self.bits.get(at..).unwrap_or(&[]) };
        }
        let Some(&[a, b, w, h, advance, dx, dy]) = self.table.get(7 * i..7 * i + 7) else {
            return Glyph { w: 0, h: 0, advance: 0, dx: 0, dy: 0, bits: &[] };
        };
        Glyph {
            w: w.into(),
            h: h.into(),
            advance: advance.into(),
            dx: (dx as i8).into(),
            dy: (dy as i8).into(),
            bits: self.bits.get(usize::from(u16::from_le_bytes([a, b]))..).unwrap_or(&[]),
        }
    }

    /// How far the pen moves for `c`.
    #[must_use]
    pub fn advance(&self, c: char) -> i32 {
        if self.cell.0 != 0 { self.cell.0 } else { self.glyph(c).advance }
    }

    /// The face that takes its place with large text. Those for figures and
    /// code stay, and [`Faces`] knows those of books.
    #[must_use]
    pub fn larger(&'static self) -> &'static Font {
        let steps = [
            (&UI, &LARGE),
            (&UI_BOLD, &HEAD),
            (&SMALL, &UI),
            (&SMALL_BOLD, &UI_BOLD),
            (&TERM5, &TERM6),
            (&TERM6, &TERM8),
        ];
        steps.into_iter().find(|s| core::ptr::eq(s.0, self)).map_or(self, |s| s.1)
    }

    /// Width of one line of text.
    #[must_use]
    pub fn width(&self, s: &str) -> i32 {
        s.chars().map(|c| self.advance(c)).sum()
    }

    /// The part of `s` that fits into `w` pixels, and whether "…" follows it.
    #[must_use]
    pub fn fit<'s>(&self, s: &'s str, w: i32) -> (&'s str, bool) {
        let room = w - self.advance('…');
        let (mut x, mut cut) = (0, 0);
        for (i, c) in s.char_indices() {
            x += self.advance(c);
            if x > w {
                return (s.get(..cut).unwrap_or("").trim_end(), true);
            }
            if x <= room {
                cut = i + c.len_utf8();
            }
        }
        (s, false)
    }

    /// Breaks the first line off `s`: how many bytes to show, and where the
    /// next line starts. `None` as the second part means that `s` ends here.
    /// Lines break at spaces and after `\n`; a word wider than `w` is split.
    #[must_use]
    pub fn break_line(&self, s: &str, w: i32) -> (usize, Option<usize>) {
        let (mut x, mut space) = (0, None);
        for (i, c) in s.char_indices() {
            if c == '\n' {
                return (i, Some(i + 1));
            }
            x += self.advance(c);
            // A space may hang over the edge: nothing of it is seen.
            if c == ' ' {
                space = Some(i);
            } else if x > w && i > 0 {
                return space.map_or((i, Some(i)), |k| (k, Some(k + 1)));
            }
        }
        (s.len(), None)
    }

    /// The lines of `s` in a column of `w` pixels.
    pub fn lines<'s>(&self, s: &'s str, w: i32) -> impl Iterator<Item = &'s str> {
        let mut rest = Some(s);
        core::iter::from_fn(move || {
            let r = rest?;
            let (end, next) = self.break_line(r, w);
            rest = next.and_then(|n| r.get(n..));
            r.get(..end)
        })
    }
}

macro_rules! face {
    ($(#[$doc:meta])* $name:ident, $file:literal) => {
        $(#[$doc])*
        pub static $name: Font = Font::new(include_bytes!(concat!("../assets/", $file, ".hfnt")));
    };
}

face!(
    /// DejaVu Sans 12: the interface.
    UI, "ui");
face!(
    /// DejaVu Sans Bold 12: titles, unread items, the primary line.
    UI_BOLD, "ui-bold");
face!(
    /// DejaVu Sans 10: second lines.
    SMALL, "small");
face!(
    /// DejaVu Sans Bold 10: section heads, key caps.
    SMALL_BOLD, "small-bold");
face!(
    /// DejaVu Sans Condensed Bold 17: headings inside a page.
    HEAD, "head");
face!(
    /// DejaVu Sans Condensed 17: the interface with large text.
    LARGE, "large");
face!(
    /// Fira Sans Medium 26: secondary figures, and ASCII.
    NUM26, "num26");
face!(
    /// Fira Sans Medium 56: figures only.
    NUM56, "num56");
face!(
    /// Fira Sans Medium 84: figures only.
    NUM84, "num84");
face!(
    /// Spleen 5 × 8.
    TERM5, "term5");
face!(
    /// Spleen 6 × 12.
    TERM6, "term6");
face!(
    /// Spleen 8 × 16.
    TERM8, "term8");

/// What a book is set in: text and bold, and both for large text.
///
/// The firmware has no room for [`LITERATA`]. It lies beside Rune in flash, and
/// may be missing there; then a book has the letters of the interface.
#[derive(Clone, Copy, Debug)]
pub struct Faces {
    all: [Font; 4],
    /// Another one for each other set of faces or widths, for normal and for
    /// large text. Where the pages of a book end is kept under this number.
    pub numbers: [u16; 2],
}

/// The letters of the interface, which are always there.
pub static PLAIN: Faces = Faces { all: [UI, UI_BOLD, LARGE, HEAD], numbers: [5, 6] };

/// Literata, in the order of [`Faces::open`].
pub static LITERATA: Faces = Faces {
    all: [
        Font::new(include_bytes!("../assets/read.hfnt")),
        Font::new(include_bytes!("../assets/read-bold.hfnt")),
        Font::new(include_bytes!("../assets/read-large.hfnt")),
        Font::new(include_bytes!("../assets/read-large-bold.hfnt")),
    ],
    numbers: [3, 4],
};

impl Faces {
    /// Four files with their sums: text, bold, large, and large and bold.
    #[must_use]
    pub fn open(files: [(&'static [u8], u32); 4]) -> Option<Self> {
        let [a, b, c, d] = files.map(|f| Font::open(f.0));
        let [s, t, u, v] = files.map(|f| f.1);
        // Never one of those above.
        let number = |a: u32, b: u32| {
            let sum = a.rotate_left(1) ^ b;
            (sum >> 16 ^ sum) as u16 | 0x8000
        };
        Some(Self { all: [a?, b?, c?, d?], numbers: [number(s, t), number(u, v)] })
    }

    #[must_use]
    pub const fn of(&self, bold: bool, large: bool) -> &Font {
        let [a, b, c, d] = &self.all;
        match (bold, large) {
            (false, false) => a,
            (true, false) => b,
            (false, true) => c,
            (true, true) => d,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What lies beside Rune is read as the compiler reads it. Damage is
    /// refused or shows, and nothing is read past the end.
    #[test]
    fn faces_from_outside() {
        let files: [&'static [u8]; 4] = [
            include_bytes!("../assets/read.hfnt"),
            include_bytes!("../assets/read-bold.hfnt"),
            include_bytes!("../assets/read-large.hfnt"),
            include_bytes!("../assets/read-large-bold.hfnt"),
        ];
        let faces = Faces::open(files.map(|f| (f, 7))).unwrap();
        for (bold, large) in [(false, false), (true, false), (false, true), (true, true)] {
            let (a, b) = (faces.of(bold, large), LITERATA.of(bold, large));
            assert_eq!((a.cap, a.width("Ægir, čtyři")), (b.cap, b.width("Ægir, čtyři")));
            assert_ne!(a.width("Ægir"), PLAIN.of(bold, large).width("Ægir"));
        }
        let other = Faces::open([(files[0], 8), (files[1], 7), (files[2], 7), (files[3], 7)]).unwrap();
        assert!(other.numbers[0] != faces.numbers[0] && other.numbers[1] == faces.numbers[1]);
        for n in 0..files[0].len() {
            if let Some(f) = Font::open(&files[0][..n]) {
                for c in "?aéЖ€\u{ffff}".chars() {
                    let g = f.glyph(c);
                    (0..g.h).for_each(|y| _ = g.row(0, y));
                }
            }
        }
        assert!(Font::open(&files[0][..300]).is_none() && Font::open(b"").is_none());
    }

    static ALL: [&Font; 16] = [
        &UI,
        &UI_BOLD,
        &SMALL,
        &SMALL_BOLD,
        &HEAD,
        &LARGE,
        LITERATA.of(false, false),
        LITERATA.of(true, false),
        LITERATA.of(false, true),
        LITERATA.of(true, true),
        &NUM26,
        &NUM56,
        &NUM84,
        &TERM5,
        &TERM6,
        &TERM8,
    ];

    #[test]
    fn interface_faces_cover_the_promised_scripts() {
        let text = "Ærøskøbing Łódź Őrség Çeşme Țară ẞ Ελλάδα Ώ Привіт Ґанок Ўзбек Ѝ Қазақ “–—…” ← → ↑ ↓ − × ÷ € ₽ ₴ ° • ⌫ ⏎ ⇧";
        for f in &ALL[..6] {
            for c in text.chars() {
                assert!(f.has(c), "{c} {:04x}", c as u32);
            }
            for c in (0xa1..0x180).chain(0x400..0x500).filter(|c| *c != 0xad).filter_map(char::from_u32) {
                assert!(f.has(c), "{c} {:04x}", c as u32);
            }
        }
    }

    /// Once some letters of a line stood a pixel higher than others.
    #[test]
    fn letters_of_books_stand_on_the_line() {
        for f in &ALL[6..10] {
            let foot = |c: char| f.glyph(c).dy + f.glyph(c).h;
            for c in
                "abcdehiklmnorstuvwxzABCDEGHIKLMNOPRSTUVWXZ0123456789абвгежзиклмнопстхАБВГЕЖЗИКЛМНОПСТХαδεικλνοπστυω"
                    .chars()
            {
                assert!(f.has(c));
                assert_eq!(foot(c), f.cap, "{c}");
            }
            // Letters of Kazakh and Uzbek, and signs.
            assert!("ҐґЎўҚқҒғҲҳӨөҮүҰұҢңҺһӘә₽₴€←→↑↓⁄".chars().all(|c| f.has(c)));
            for c in (0xa1..0x180).chain(0x400..0x460).filter(|c| *c != 0xad).filter_map(char::from_u32) {
                assert!(f.has(c), "{c} {:04x}", c as u32);
            }
        }
    }

    #[test]
    fn every_glyph_lies_inside_its_file() {
        for f in ALL {
            for c in (0..0x1_0000).filter_map(char::from_u32) {
                let g = f.glyph(c);
                assert!(g.bits.len() * 8 >= (g.w * g.h) as usize, "{c}");
                assert!(g.advance > 0);
            }
            assert_eq!(f.glyph('\u{10ffff}').w, f.glyph('?').w);
        }
    }

    /// `fit` against the packet's own rule: drop characters until it fits.
    #[test]
    fn fit_agrees_with_the_slow_way() {
        let s = "Wind 6 m/s NW, dry until 18:00";
        for w in 0..260 {
            let (head, dots) = UI.fit(s, w);
            if UI.width(s) <= w {
                assert_eq!((head, dots), (s, false));
                continue;
            }
            let mut t = s;
            while !t.is_empty() && UI.width(t) + UI.width("…") > w {
                t = &t[..t.len() - 1];
            }
            assert_eq!((head, dots), (t.trim_end(), true), "{w}");
        }
    }

    #[test]
    fn lines_break_at_spaces_and_split_long_words() {
        let mut it = UI.lines("one two\n\nthree", 1000);
        assert_eq!(it.next(), Some("one two"));
        assert_eq!(it.next(), Some(""));
        assert_eq!(it.next(), Some("three"));
        assert_eq!(it.next(), None);
        let long = "aaa bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb ccc  ddd";
        for w in 1..200 {
            let mut all = 0;
            for l in UI.lines(long, w) {
                let l = l.trim_end();
                assert!(l.chars().count() <= 1 || UI.width(l) <= w);
                all += l.chars().filter(|c| *c != ' ').count();
            }
            assert_eq!(all, long.chars().filter(|c| *c != ' ').count());
        }
    }
}

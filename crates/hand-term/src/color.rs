//! Colours and attributes on a panel with one bit per pixel.
//!
//! A colour that a program picks carries one of three messages, and each has
//! a one-bit form:
//!
//! - **A coloured background** marks a bar, a selection or a match. It becomes
//!   inverse. Backgrounds that are nearly black or nearly white are the paper
//!   of a colour theme, and stay paper: otherwise a dark theme would turn the
//!   whole panel black and its bars would vanish.
//! - **Red text** marks an error or a match. It becomes bold.
//! - **Grey text** marks what matters less. It becomes dim.
//!
//! Every other text colour is drawn plain: with a handful of styles, giving
//! one to each colour would leave nothing that stands out.

use crate::cell::Style;

/// A colour as programs name it.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Color {
    #[default]
    Default,
    /// 0 to 7 normal, 8 to 15 bright, 16 to 231 a cube, 232 to 255 greys.
    Index(u8),
    Rgb(u8, u8, u8),
}

/// Attributes and colours as last set by the program.
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Pen {
    pub attrs: Style,
    pub blink: bool,
    pub fg: Color,
    pub bg: Color,
}

impl Pen {
    /// What a character written now looks like.
    pub fn style(&self) -> Style {
        let mut s = self.attrs;
        s.set(Style::INVERSE, self.attrs.has(Style::INVERSE) != is_bar(self.bg));
        // Bold black is how sixteen colours used to spell grey, and htop writes grey in bold.
        let grey = is_grey(self.fg) || (self.fg == Color::Index(0) && s.has(Style::BOLD) && !is_bar(self.bg));
        // A blinking panel never sleeps; blinking text wants attention.
        s.set(Style::BOLD, (s.has(Style::BOLD) && !grey) || self.blink || is_red(self.fg));
        // On a bar the text is already set apart, and thinned paper on ink is hard to read.
        s.set(Style::DIM, (s.has(Style::DIM) || grey) && !s.has(Style::BOLD) && !s.has(Style::INVERSE));
        s
    }

    /// What an erased position looks like: the background only.
    pub fn erase_style(&self) -> Style {
        if is_bar(self.bg) { Style::INVERSE } else { Style::PLAIN }
    }
}

/// Red, green and blue of a cube or grey index.
fn rgb(c: Color) -> Option<(u8, u8, u8)> {
    match c {
        Color::Rgb(r, g, b) => Some((r, g, b)),
        Color::Index(i @ 16..=231) => {
            let step = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
            let i = i - 16;
            Some((step(i / 36), step(i / 6 % 6), step(i % 6)))
        }
        Color::Index(i @ 232..) => {
            let v = 8 + 10 * (i - 232);
            Some((v, v, v))
        }
        _ => None,
    }
}

fn is_bar(c: Color) -> bool {
    match c {
        // Black, and the white that is pure.
        Color::Default | Color::Index(0 | 15) => false,
        Color::Index(1..=14) => true,
        _ => rgb(c).is_some_and(|(r, g, b)| {
            let dark = r.max(g).max(b) <= 0x40;
            let light = (r as u32 * 299 + g as u32 * 587 + b as u32 * 114) / 1000 >= 230;
            !dark && !light
        }),
    }
}

fn is_red(c: Color) -> bool {
    match c {
        Color::Index(1 | 9) => true,
        _ => rgb(c).is_some_and(|(r, g, b)| r >= 0xa0 && g.max(b) as u32 * 2 <= r as u32),
    }
}

fn is_grey(c: Color) -> bool {
    match c {
        Color::Index(8) => true,
        _ => rgb(c).is_some_and(|(r, g, b)| {
            let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
            hi - lo <= 0x18 && (0x50..=0x98).contains(&hi)
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(fg: Color, bg: Color, attrs: Style) -> Style {
        Pen { attrs, blink: false, fg, bg }.style()
    }

    #[test]
    fn themes_keep_their_paper() {
        // Backgrounds of well-known dark and light themes.
        for (r, g, b) in
            [(0x28, 0x28, 0x28), (0x00, 0x2b, 0x36), (0x2e, 0x34, 0x40), (0xfd, 0xf6, 0xe3), (0xff, 0xff, 0xff)]
        {
            assert_eq!(style(Color::Default, Color::Rgb(r, g, b), Style::PLAIN), Style::PLAIN);
        }
        assert_eq!(style(Color::Index(7), Color::Index(0), Style::PLAIN), Style::PLAIN);
        assert_eq!(style(Color::Default, Color::Index(234), Style::PLAIN), Style::PLAIN);
    }

    #[test]
    fn bars_are_inverse_and_reversing_a_bar_undoes_it() {
        for bg in [Color::Index(2), Color::Index(7), Color::Index(240), Color::Rgb(0x50, 0x49, 0x45)] {
            assert_eq!(style(Color::Index(0), bg, Style::PLAIN), Style::INVERSE);
            assert_eq!(style(Color::Index(0), bg, Style::INVERSE), Style::PLAIN);
        }
    }

    #[test]
    fn text_colours() {
        assert_eq!(style(Color::Index(1), Color::Default, Style::PLAIN), Style::BOLD);
        assert_eq!(style(Color::Index(196), Color::Default, Style::PLAIN), Style::BOLD);
        assert_eq!(style(Color::Index(8), Color::Default, Style::PLAIN), Style::DIM);
        assert_eq!(style(Color::Index(244), Color::Default, Style::PLAIN), Style::DIM);
        assert_eq!(style(Color::Index(4), Color::Default, Style::PLAIN), Style::PLAIN);
        assert_eq!(style(Color::Index(8), Color::Default, Style::BOLD), Style::DIM);
        assert_eq!(style(Color::Index(0), Color::Default, Style::BOLD), Style::DIM);
    }
}

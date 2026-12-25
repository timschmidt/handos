//! Columns a character takes.

use unicode_width::UnicodeWidthChar;

/// 0 for marks that join the character before, 1 or 2 for characters that take
/// room, `None` for what must not reach the screen.
///
/// Dropped are controls, and the invisible marks that reorder or hide text:
/// they serve to make a line look like something else.
pub fn width(ch: char) -> Option<u8> {
    match ch as u32 {
        0x20..=0x7e => Some(1),
        0..=0x9f => None,
        // A soft hyphen is one column wide, as in the C library.
        0xa0..=0x2ff => Some(1),
        0x200b | 0x200e..=0x200f | 0x2028..=0x202e | 0x2060..=0x206f | 0xfeff | 0xfff9..=0xfffb | 0xe0000..=0xe007f => {
            None
        }
        // Hangul vowels and finals join the syllable before.
        0x1160..=0x11ff | 0xd7b0..=0xd7ff => Some(0),
        _ => ch.width().map(|w| w.min(2) as u8),
    }
}

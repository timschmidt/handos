//! The file. Numbers are little-endian.
//!
//! | Bytes | |
//! |---|---|
//! | 0 | [`MAGIC`] |
//! | 4, 6 | [`VERSION`], number of pages |
//! | 8, 12 | length of the file, CRC-32 of everything from byte 16 on |
//! | 16 | six positions: entries, names, blocks, data, words, index |
//!
//! - **Entries:** [`ENTRY`] bytes for each page: position in the names (4),
//!   block (2), start (2) and length (2) in it, page of the module or type (2,
//!   or [`NONE`]), kind (1), three zeros.
//! - **Names:** for each page four texts with a length of two bytes: name,
//!   arguments, other words, permission.
//! - **Blocks:** the position of each block in the data (4).
//! - **Data:** blocks of up to [`BLOCK`] bytes, packed with DEFLATE. No page is
//!   in two blocks.
//! - **Words:** positions in the index (4), in the order of the words.
//! - **Index:** for each word its length (1), the word in small letters, the
//!   number of pages, and the pages: the difference to the last one, doubled,
//!   plus 1 if the word is in a heading or the first sentence. Numbers here
//!   have seven bits to a byte, the low ones first, and the top bit set if
//!   more follow.
//!
//! **A page** is UTF-8 text. Each line starts with a letter for its
//! [kind](crate::LineKind). Inside a line, the characters of [`mark`] change
//! the look until [`mark::END`]; they are never nested.

pub const MAGIC: &[u8; 4] = b"HREF";
pub const VERSION: u16 = 1;
pub const HEADER: usize = 40;
pub const ENTRY: usize = 16;
/// Unpacked size of a block, so also the longest page.
pub const BLOCK: usize = 8192;
/// For [`crate::Found`], which has room for so many.
pub const MAX_PAGES: usize = 2048;
/// No page.
pub const NONE: u16 = u16::MAX;

/// Letters at the start of a line.
pub mod line {
    pub const HEADING: u8 = b'H';
    pub const TEXT: u8 = b'P';
    pub const ITEM: u8 = b'L';
    pub const NOTE: u8 = b'N';
    pub const DECLARATION: u8 = b'D';
    pub const CODE: u8 = b'C';
    pub const OUTPUT: u8 = b'O';
    pub const SEE: u8 = b'S';
    /// An example follows; the next character is one of [`super::form`].
    pub const EXAMPLE: u8 = b'E';
}

/// What must be put around an example to make a program of it.
pub mod form {
    /// It is only a part and cannot be tried.
    pub const PART: u8 = b'0';
    pub const WHOLE: u8 = b'1';
    pub const MAIN: u8 = b'2';
    pub const ASYNC: u8 = b'3';
    pub const DRAW: u8 = b'4';

    /// Text before and after the lines, which are indented by four spaces.
    #[must_use]
    pub const fn around(form: u8) -> Option<(&'static str, &'static str)> {
        match form {
            WHOLE => Some(("", "")),
            MAIN => Some(("pub fn main() {\n", "}\n")),
            ASYNC => Some(("pub async fn main() {\n", "}\n")),
            DRAW => Some((
                "pub fn start() {\n    #{}\n}\n\npub fn view(s) {\n    ui::page(\"Drawing\", [ui::canvas(draw)])\n}\n\n\
                 fn draw(s, c) {\n",
                "}\n",
            )),
            _ => None,
        }
    }
}

/// Characters inside a line.
pub mod mark {
    pub const END: char = '\u{1}';
    /// A link: three characters with the number of the page follow, each
    /// `'0'` plus six bits, the high ones first.
    pub const LINK: char = '\u{2}';
    pub const CODE: char = '\u{3}';
    pub const BOLD: char = '\u{4}';
    pub const KEYWORD: char = '\u{5}';
    /// A text or a number in code.
    pub const LITERAL: char = '\u{6}';
    pub const COMMENT: char = '\u{7}';
}

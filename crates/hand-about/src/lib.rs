//! What the firmware is made of and under which licences: the list and the
//! texts that must come with it, for the About screen.
//!
//! [`PARTS`] is made by `cargo xtask licences` from the packages that are
//! compiled into the firmware (`fw/Cargo.lock`, for the device, without build
//! tools) and from what those contain of other people's work: codecs, fonts,
//! the dictionary. Run it again when the dependencies change;
//! `cargo xtask licences --check` tells whether that is due.
//!
//! Where a package offers a choice, it is taken under the Apache License 2.0,
//! whose text many packages can share. All others keep the text that came with
//! them, with its copyright line.
//!
//! For the screen, [`PARTS`] is a list with one row each, and [`page`] cuts a
//! text into pages. The texts have no line breaks within a paragraph, so any
//! font and width will do.

#![no_std]
#![forbid(unsafe_code)]

mod list;

/// Something that the firmware contains.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub name: &'static str,
    /// Empty if it has none.
    pub version: &'static str,
    /// The licence it is used under, by its SPDX name.
    pub licence: &'static str,
    /// The licence's text, with notices that must be passed on.
    pub text: &'static str,
}

/// HandOS first, then everything else by name.
pub static PARTS: &[Part] = list::PARTS;

/// The part of a text that is on one page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page {
    /// Byte positions in the text.
    pub start: usize,
    pub end: usize,
    /// Pages in all.
    pub count: usize,
}

/// Page `n` (from 0) of `text` with `lines` lines to a page; the last page if
/// there are fewer.
///
/// `break_line` breaks the first line off a text and returns how many bytes it
/// shows and where the next line starts, `None` at the end:
/// `|s| font.break_line(s, width)` of `hand-ui`. The page's own lines come from
/// the same function. The whole text is measured each time, 11 KB at most for
/// the present ones, so call this when the page changes and not in every
/// picture.
pub fn page(text: &str, n: usize, lines: usize, mut break_line: impl FnMut(&str) -> (usize, Option<usize>)) -> Page {
    let lines = lines.max(1);
    let (mut out, mut at, mut line, mut count) = (Page { start: 0, end: text.len(), count: 1 }, 0, 0, 1);
    // A new page starts here, if there is anything left for it.
    while let Some(rest) = text.get(at..) {
        if line == lines {
            // Space between paragraphs is not carried over to the next page.
            let skipped = rest.len() - rest.trim_start().len();
            if skipped == rest.len() {
                break;
            }
            if count <= n {
                out.start = at + skipped;
                out.end = text.len();
            } else if count == n + 1 {
                out.end = at;
            }
            (at, line, count) = (at + skipped, 0, count + 1);
            continue;
        }
        match break_line(rest).1 {
            // A step of nothing would never end.
            Some(next) if next > 0 => at += next,
            _ => break,
        }
        line += 1;
    }
    out.count = count;
    out
}

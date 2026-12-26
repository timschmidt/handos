//! The reference for people who write Rune apps on the device: pages about the
//! language, about Rune's standard functions, and about those of HandOS.
//!
//! All pages are in one compressed file, `data/reference.bin`, which
//! `cargo xtask reference` makes from the texts in `docs/rune` and from the
//! documentation inside Rune. [`format`](mod@format) describes it. This crate
//! reads it where it lies, in flash.
//!
//! - [`Reference::entry`] has name, arguments and permission of a page,
//!   without unpacking anything: a list, or the completion in the editor
//!   ([`Reference::complete`]).
//! - [`Reference::page`] unpacks a page. [`Page::rows`] cuts it into rows for
//!   any fonts and width, [`Row::spans`] gives the styles and links in a row.
//! - [`Reference::search`] finds pages by name, topic and words in the text
//!   while the query is typed. [`Reference::look_up`] finds the page for the
//!   word under the cursor.
//! - [`Page::examples`] gives the examples as programs for a new project.
//!
//! **Memory:** nothing is allocated. The caller lends a [`Memory`] (11 KB) for
//! the open page and a [`Found`] (6 KB) for a search.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

pub mod format;
mod page;
mod search;

pub use page::{Example, Examples, LineKind, Look, Measure, Page, Row, Rows, Span, Spans, Style};
pub use search::{Found, MAX_HITS};

use hand_books::inflate::{Inflate, Scratch, TABLES};
use hand_books::zip::crc32;

use format::{BLOCK, ENTRY, HEADER, MAGIC, MAX_PAGES, NONE, VERSION};

/// The reference that belongs to this version of HandOS. On the device it lies
/// in the Rune image, and the firmware does not use this.
pub static FILE: &[u8] = include_bytes!("../data/reference.bin");

/// The file is not a reference, or not of this version, or damaged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Damaged;

/// The number of a page. Numbers change with each version: keep names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Id(pub u16);

/// What a page is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A chapter about the language.
    Chapter,
    Module,
    Type,
    Trait,
    Function,
    /// Called on a value: `list.push(1)`.
    Method,
    Macro,
    Constant,
}

impl Kind {
    pub const ALL: [Self; 8] = [
        Self::Chapter,
        Self::Module,
        Self::Type,
        Self::Trait,
        Self::Function,
        Self::Method,
        Self::Macro,
        Self::Constant,
    ];
}

/// What is known about a page without unpacking it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry<'a> {
    pub id: Id,
    pub kind: Kind,
    /// The path, like `std::vec::Vec::push`, or the title of a chapter.
    pub name: &'a str,
    /// Arguments and result, like `(self, value)` or `(text) -> Part`.
    pub args: &'a str,
    /// For HandOS functions: the permission that it needs, or nothing.
    pub asks: &'a str,
    /// Other words that lead here, with commas between them.
    pub words: &'a str,
    /// The module or type that it belongs to.
    pub parent: Option<Id>,
    place: Place,
}

impl<'a> Entry<'a> {
    /// The last part of the path: `push`.
    #[must_use]
    pub fn short(&self) -> &'a str {
        if self.kind == Kind::Chapter { self.name } else { self.name.rsplit("::").next().unwrap_or(self.name) }
    }

    /// The path without its last part: `std::vec::Vec`.
    #[must_use]
    pub fn path(&self) -> &'a str {
        if self.kind == Kind::Chapter { "" } else { self.name.rsplit_once("::").map_or("", |p| p.0) }
    }

    /// Whether it comes with HandOS and not with Rune.
    #[must_use]
    pub fn is_handos(&self) -> bool {
        self.kind != Kind::Chapter && self.name.split("::").next() != Some("std")
    }

    /// Other words that lead here.
    pub fn topics(&self) -> impl Iterator<Item = &'a str> + use<'a> {
        self.words.split(',').map(str::trim).filter(|w| !w.is_empty())
    }
}

/// Where the text of a page is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Place {
    block: u16,
    start: u16,
    len: u16,
}

/// Room to unpack one page.
pub struct Memory {
    buf: [u8; BLOCK + TABLES],
    /// The block that is unpacked in it.
    block: Option<u16>,
    len: usize,
}

impl Memory {
    #[must_use]
    pub const fn new() -> Self {
        Self { buf: [0; BLOCK + TABLES], block: None, len: 0 }
    }

    /// Unpacks a block, unless it is there already.
    fn load(&mut self, block: u16, packed: &[u8]) -> Result<&[u8], Damaged> {
        if self.block != Some(block) {
            self.block = None;
            let mut scratch = Scratch::new(&mut self.buf).ok_or(Damaged)?;
            let run = Inflate::new().run(&mut scratch, packed, true, BLOCK).map_err(|_| Damaged)?;
            // The window is as large as a block, so all of it lies at the start.
            self.len = run.made;
            self.block = Some(block);
        }
        self.buf.get(..self.len).ok_or(Damaged)
    }
}

impl Default for Memory {
    fn default() -> Self {
        Self::new()
    }
}

/// An open reference.
#[derive(Clone, Copy)]
pub struct Reference<'a> {
    file: &'a [u8],
    entries: &'a [[u8; ENTRY]],
    names: &'a [u8],
    blocks: &'a [[u8; 4]],
    data: &'a [u8],
    words: &'a [[u8; 4]],
    index: &'a [u8],
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..)?.first_chunk().map(|b| u16::from_le_bytes(*b))
}

fn u32_at(b: &[u8], at: usize) -> Option<usize> {
    b.get(at..)?.first_chunk().map(|b| u32::from_le_bytes(*b) as usize)
}

/// A text with its length before it, and what follows.
fn text(b: &[u8]) -> Option<(&str, &[u8])> {
    let (len, rest) = b.split_first_chunk()?;
    let (t, rest) = rest.split_at_checked(u16::from_le_bytes(*len).into())?;
    Some((core::str::from_utf8(t).ok()?, rest))
}

impl<'a> Reference<'a> {
    /// For a device without one.
    pub const EMPTY: Self =
        Self { file: &[], entries: &[], names: &[], blocks: &[], data: &[], words: &[], index: &[] };

    /// Looks only at the start of the file; see [`Self::check`].
    pub fn open(file: &'a [u8]) -> Result<Self, Damaged> {
        Self::parts(file).ok_or(Damaged)
    }

    fn parts(file: &'a [u8]) -> Option<Self> {
        if file.get(..4)? != MAGIC || u16_at(file, 4)? != VERSION {
            return None;
        }
        let file = file.get(..u32_at(file, 8)?)?;
        let part = |n: usize| {
            let end = if n == 5 { file.len() } else { u32_at(file, 16 + 4 * (n + 1))? };
            file.get(u32_at(file, 16 + 4 * n)?..end)
        };
        let entries = part(0)?.as_chunks().0;
        (entries.len() == usize::from(u16_at(file, 6)?) && entries.len() <= MAX_PAGES && HEADER <= file.len())
            .then_some(Self {
                file,
                entries,
                names: part(1)?,
                blocks: part(2)?.as_chunks().0,
                data: part(3)?,
                words: part(4)?.as_chunks().0,
                index: part(5)?,
            })
    }

    /// Whether the checksum of the whole file is right.
    #[must_use]
    pub fn check(&self) -> bool {
        u32_at(self.file, 12) == self.file.get(16..).map(|b| crc32(0, b) as usize)
    }

    /// Pages in all. The chapters come first, then HandOS, then Rune's
    /// standard functions; what belongs to a module or type follows it.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[must_use]
    pub fn entry(&self, id: Id) -> Option<Entry<'a>> {
        let e = self.entries.get(usize::from(id.0))?;
        let half = |at| u16_at(e, at);
        let names = self.names.get(u32_at(e, 0)?..)?;
        let (name, rest) = text(names)?;
        let (args, rest) = text(rest)?;
        let (words, rest) = text(rest)?;
        let (asks, _) = text(rest)?;
        Some(Entry {
            id,
            kind: *Kind::ALL.get(usize::from(e[12]))?,
            name,
            args,
            asks,
            words,
            parent: half(10).filter(|p| *p != NONE).map(Id),
            place: Place { block: half(4)?, start: half(6)?, len: half(8)? },
        })
    }

    /// All pages in order. Damaged ones are left out.
    pub fn entries(&self) -> impl Iterator<Item = Entry<'a>> + use<'a> {
        let this = *self;
        (0..self.entries.len() as u16).filter_map(move |i| this.entry(Id(i)))
    }

    /// What belongs to a module or a type.
    pub fn children(&self, of: Id) -> impl Iterator<Item = Entry<'a>> + use<'a> {
        self.entries().filter(move |e| e.parent == Some(of))
    }

    /// The page with exactly this name.
    #[must_use]
    pub fn named(&self, name: &str) -> Option<Entry<'a>> {
        self.entries().find(|e| e.name == name)
    }

    /// Unpacks a page.
    pub fn page<'m>(&self, id: Id, memory: &'m mut Memory) -> Result<Page<'m>, Damaged>
    where
        'a: 'm,
    {
        let entry = self.entry(id).ok_or(Damaged)?;
        let Place { block, start, len } = entry.place;
        let at = |n: usize| self.blocks.get(n).map(|b| u32::from_le_bytes(*b) as usize);
        let from = at(block.into()).ok_or(Damaged)?;
        let packed = self.data.get(from..at(usize::from(block) + 1).unwrap_or(self.data.len())).ok_or(Damaged)?;
        let all = memory.load(block, packed)?;
        let text = all.get(start.into()..).and_then(|t| t.get(..len.into())).ok_or(Damaged)?;
        Ok(Page { entry, text: core::str::from_utf8(text).map_err(|_| Damaged)? })
    }

    /// The first sentence of a page without marks, for the line of help in
    /// the editor. It goes to `out`, cut off if it does not fit.
    pub fn help<'o>(&self, id: Id, memory: &mut Memory, out: &'o mut [u8]) -> Result<&'o str, Damaged> {
        let page = self.page(id, memory)?;
        let line = page.lines().find(|l| l.0 == LineKind::Text).map_or("", |l| l.1);
        let mut n = 0;
        'all: for span in Spans::new(line, Look::PLAIN) {
            for (i, c) in span.text.char_indices() {
                let Some(room) = out.get_mut(n..n + c.len_utf8()) else { break 'all };
                c.encode_utf8(room);
                n += c.len_utf8();
                // The end of a sentence, not the point in "3.5" or "e.g.".
                let next = span.text[i + c.len_utf8()..].chars().next();
                if c == '.' && next.is_none_or(|c| c == ' ') && ![b".g.", b".e."].iter().any(|e| out[..n].ends_with(*e))
                {
                    break 'all;
                }
            }
        }
        core::str::from_utf8(&out[..n]).map_err(|_| Damaged)
    }
}

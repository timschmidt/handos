//! The Books app's files on the card (all under
//! `/.handos/`). Little-endian, fixed-size records, so any one is read or
//! rewritten with a single positioned access.
//!
//! * `/.handos/cache/books/<id>.txt`: the normalised text
//!   ([`NormHeader`], then the stream of [`crate::norm`]). A cache: made
//!   again when missing, damaged, older than the book or of another
//!   version.
//! * `/.handos/cache/books/<id>.idx`: the page index ([`IndexHeader`],
//!   then one [`INDEX_ENTRY`]-byte mark per page) for one set of layout
//!   parameters.
//! * `/.handos/cache/books/<id>.toc`: contents entries of [`TOC_ENTRY`]
//!   bytes (their count is in the text's header).
//! * `/.handos/books/<id>.pos`: position and bookmarks ([`BookState`]).
//! * `/.handos/books/library.bin`: the library ([`LibHeader`], its order by
//!   title and by the last reading, [`LibRecord`]s).
//! * `/.handos/cache/books/epub.man|.spn|.tgt`: the EPUB job's scratch
//!   tables (manifest, spine, contents targets; [`EPUB_TABLES`]), made
//!   again by every EPUB conversion.
//!
//! `<id>` is [`book_id`] of the book's path, as eight hex digits.

use crate::convert::Format;
use crate::fb2::MetaText;
use crate::layout::Mark;
use crate::norm::{Kind, TITLE_MAX, TocEntry};

pub const BOOKS_DIR: &str = "/.handos/books";
pub const CACHE_DIR: &str = "/.handos/cache/books";
pub const LIBRARY_PATH: &str = "/.handos/books/library.bin";
/// The EPUB job's scratch tables: manifest, spine, contents targets
/// ([`crate::epub::Table`]).
pub const EPUB_TABLES: [&str; 3] =
    ["/.handos/cache/books/epub.man", "/.handos/cache/books/epub.spn", "/.handos/cache/books/epub.tgt"];
/// Folders made, in order, before a file under them is created.
pub const DIRS: [&str; 4] = ["/.handos", "/.handos/books", "/.handos/cache", "/.handos/cache/books"];

/// Bumped when the normalised stream changes (caches are made again).
/// 2: texts of before may be short or wrong and still say that they are whole.
pub const NORM_VERSION: u8 = 2;

fn rd32(b: &[u8], o: usize) -> u32 {
    let mut a = [0u8; 4];
    if let Some(s) = b.get(o..o + 4) {
        a.copy_from_slice(s);
    }
    u32::from_le_bytes(a)
}

fn rd16(b: &[u8], o: usize) -> u16 {
    u16::from(b.get(o).copied().unwrap_or(0)) | (u16::from(b.get(o + 1).copied().unwrap_or(0)) << 8)
}

fn wr32(b: &mut [u8], o: usize, v: u32) {
    if let Some(s) = b.get_mut(o..o + 4) {
        s.copy_from_slice(&v.to_le_bytes());
    }
}

fn wr16(b: &mut [u8], o: usize, v: u16) {
    if let Some(s) = b.get_mut(o..o + 2) {
        s.copy_from_slice(&v.to_le_bytes());
    }
}

/// A book's id: FNV-1a over its path with ASCII letters folded (FAT names
/// are case-insensitive).
#[must_use]
pub fn book_id(path: &str) -> u32 {
    path.bytes().fold(0x811C_9DC5u32, |h, b| (h ^ u32::from(b.to_ascii_lowercase())).wrapping_mul(0x0100_0193))
}

/// A path built in a fixed buffer.
#[derive(Clone, Copy, Debug)]
pub struct PathBuf {
    b: [u8; 256],
    n: u16,
}

impl Default for PathBuf {
    fn default() -> Self {
        PathBuf::new()
    }
}

impl PathBuf {
    #[must_use]
    pub const fn new() -> PathBuf {
        PathBuf { b: [0; 256], n: 0 }
    }

    /// Append `s`; false (and unchanged) if it does not fit.
    pub fn push(&mut self, s: &str) -> bool {
        let at = usize::from(self.n);
        let Some(dst) = self.b.get_mut(at..at + s.len()) else { return false };
        dst.copy_from_slice(s.as_bytes());
        self.n += s.len() as u16;
        true
    }

    pub fn clear(&mut self) {
        self.n = 0;
    }

    pub fn truncate(&mut self, len: usize) {
        self.n = self.n.min(u16::try_from(len).unwrap_or(u16::MAX));
    }

    #[must_use]
    pub fn len(&self) -> usize {
        usize::from(self.n)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(self.b.get(..usize::from(self.n)).unwrap_or(&[])).unwrap_or("")
    }

    /// `dir/xxxxxxxx.ext` for book `id`.
    pub fn file(&mut self, dir: &str, id: u32, ext: &str) -> &str {
        self.clear();
        let mut hex = [0u8; 8];
        for (i, h) in hex.iter_mut().enumerate() {
            let d = (id >> (28 - 4 * i)) & 0xF;
            *h = b"0123456789abcdef"[d as usize];
        }
        self.push(dir);
        self.push("/");
        self.push(core::str::from_utf8(&hex).unwrap_or("00000000"));
        self.push(".");
        self.push(ext);
        self.as_str()
    }
}

/// Header of the normalised text's cache file.
pub const NORM_HEADER: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct NormHeader {
    pub format: u8,
    pub encoding: u8,
    /// The conversion ran to the end. Until then the header says how far it
    /// has got, and `lang` where it can go on: [`NormHeader::go_on`].
    pub complete: bool,
    /// The book file it was made from (size and modification time).
    pub src_size: u32,
    pub src_stamp: u32,
    pub text_len: u32,
    pub toc_count: u32,
    /// The book's language tag, its first 4 bytes (EPUB's `dc:language`;
    /// zeros: not known).
    pub lang: [u8; 4],
}

impl NormHeader {
    #[must_use]
    pub fn encode(&self) -> [u8; NORM_HEADER] {
        let mut b = [0u8; NORM_HEADER];
        b[..4].copy_from_slice(b"OBN1");
        b[4] = NORM_VERSION;
        b[5] = self.format;
        b[6] = self.encoding;
        b[7] = u8::from(self.complete);
        wr32(&mut b, 8, self.src_size);
        wr32(&mut b, 12, self.src_stamp);
        wr32(&mut b, 16, self.text_len);
        wr32(&mut b, 20, self.toc_count);
        b[24..28].copy_from_slice(&self.lang);
        let sum = b[..28].iter().fold(0u32, |a, &x| a.wrapping_mul(31).wrapping_add(u32::from(x)));
        wr32(&mut b, 28, sum);
        b
    }

    /// With [`NormHeader::complete`] unset: where the conversion goes on.
    /// Plain formats: the place in the book file, 0 for one that has to be read
    /// from its start again. EPUB: the spine item, and the first of the contents'
    /// targets for it in the upper 16 bits.
    #[must_use]
    pub fn go_on(&self) -> u32 {
        u32::from_le_bytes(self.lang)
    }

    /// `None` unless a whole header of this version with a good sum.
    #[must_use]
    pub fn decode(b: &[u8]) -> Option<NormHeader> {
        Self::decode_any(b).filter(|_| b[4] == NORM_VERSION)
    }

    /// The same of any version: in which text the places of a book were kept.
    #[must_use]
    pub fn decode_any(b: &[u8]) -> Option<NormHeader> {
        let b = b.get(..NORM_HEADER)?;
        if &b[..4] != b"OBN1" {
            return None;
        }
        let sum = b[..28].iter().fold(0u32, |a, &x| a.wrapping_mul(31).wrapping_add(u32::from(x)));
        if sum != rd32(b, 28) {
            return None;
        }
        Some(NormHeader {
            format: b[5],
            encoding: b[6],
            complete: b[7] == 1,
            src_size: rd32(b, 8),
            src_stamp: rd32(b, 12),
            text_len: rd32(b, 16),
            toc_count: rd32(b, 20),
            lang: [b[24], b[25], b[26], b[27]],
        })
    }
}

/// Header of a page index.
pub const INDEX_HEADER: usize = 32;
/// Bytes per page in the index: offset (4), state (1), 3 spare.
pub const INDEX_ENTRY: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct IndexHeader {
    pub complete: bool,
    /// `layout::Params::key` it was made with.
    pub key: u32,
    pub text_len: u32,
    pub pages: u32,
}

impl IndexHeader {
    #[must_use]
    pub fn encode(&self) -> [u8; INDEX_HEADER] {
        let mut b = [0u8; INDEX_HEADER];
        b[..4].copy_from_slice(b"OBX1");
        b[4] = NORM_VERSION;
        b[5] = u8::from(self.complete);
        wr32(&mut b, 8, self.key);
        wr32(&mut b, 12, self.text_len);
        wr32(&mut b, 16, self.pages);
        b
    }

    #[must_use]
    pub fn decode(b: &[u8]) -> Option<IndexHeader> {
        let b = b.get(..INDEX_HEADER)?;
        if &b[..4] != b"OBX1" || b[4] != NORM_VERSION {
            return None;
        }
        Some(IndexHeader { complete: b[5] == 1, key: rd32(b, 8), text_len: rd32(b, 12), pages: rd32(b, 16) })
    }
}

#[must_use]
pub fn encode_mark(m: Mark) -> [u8; INDEX_ENTRY] {
    let mut b = [0u8; INDEX_ENTRY];
    wr32(&mut b, 0, m.offset);
    b[4] = m.state();
    b
}

#[must_use]
pub fn decode_mark(b: &[u8]) -> Mark {
    Mark::from_state(rd32(b, 0), b.get(4).copied().unwrap_or(0))
}

/// Bytes per contents entry: offset (4), level (1), length (1), title.
pub const TOC_ENTRY: usize = 6 + TITLE_MAX;

#[must_use]
pub fn encode_toc(e: &TocEntry) -> [u8; TOC_ENTRY] {
    let mut b = [0u8; TOC_ENTRY];
    wr32(&mut b, 0, e.offset);
    b[4] = e.level;
    b[5] = e.len.min(TITLE_MAX as u8);
    b[6..].copy_from_slice(&e.title);
    b
}

#[must_use]
pub fn decode_toc(b: &[u8]) -> Option<TocEntry> {
    let b = b.get(..TOC_ENTRY)?;
    let mut title = [0u8; TITLE_MAX];
    title.copy_from_slice(&b[6..]);
    Some(TocEntry { offset: rd32(b, 0), level: b[4].clamp(1, 3), len: b[5].min(TITLE_MAX as u8), title })
}

impl TocEntry {
    /// Where reading starts for this entry.
    #[must_use]
    pub fn mark(&self) -> Mark {
        Mark::para(self.offset, Kind::heading(self.level))
    }
}

/// Bookmarks kept per book.
pub const MAX_BOOKMARKS: usize = 12;
/// Bytes of text kept with a bookmark (its first words).
pub const SNIPPET: usize = 26;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Bookmark {
    pub mark: Mark,
    pub snippet: MetaText<SNIPPET>,
}

/// A book's reading state.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct BookState {
    pub pos: Mark,
    pub marks: [Bookmark; MAX_BOOKMARKS],
    pub n: u8,
    /// Per cent read, for a library that is made again.
    pub percent: u8,
    /// The book with the largest number was read last; 0 if nobody knows.
    pub turn: u16,
    /// The text that the places are in: its length, 0 if nobody knows, and the
    /// size of the book that it was made from.
    pub text_len: u32,
    pub src_size: u32,
}

/// Size of a state file of earlier versions, which do not know the last two.
pub const STATE_OLD: usize = 16 + MAX_BOOKMARKS * (6 + SNIPPET);
/// Size of a state file: what an earlier version reads, then the text's length,
/// the book's size and the sum of both.
pub const STATE_BYTES: usize = STATE_OLD + 12;

impl BookState {
    /// As `BookState::default()`, in place (no 444-byte temporary).
    pub fn clear(&mut self) {
        self.pos = Mark::default();
        self.marks.fill(Bookmark::default());
        (self.n, self.percent, self.turn) = (0, 0, 0);
        (self.text_len, self.src_size) = (0, 0);
    }

    /// Somebody has read in the book, or marked a place.
    #[must_use]
    pub fn has_places(&self) -> bool {
        self.pos.offset > 0 || self.n > 0
    }

    /// The book's text is another one now, of `new` bytes: a place goes to the
    /// same share of it. Those of the `same` book stay if it is not shorter: the
    /// earlier text had an end or a part too little. What moves is marked as the
    /// start of a paragraph, for which the view then looks. True if one has moved.
    pub fn moved(&mut self, new: u32, same: bool) -> bool {
        let same = same && new >= self.text_len;
        let old = u64::from(if self.text_len == 0 { new } else { self.text_len }.max(1));
        let mut any = false;
        let n = usize::from(self.n).min(MAX_BOOKMARKS);
        let marks = self.marks.iter_mut().take(n).map(|b| &mut b.mark);
        for m in core::iter::once(&mut self.pos).chain(marks) {
            if same && m.offset < new {
                continue;
            }
            let at = u32::try_from(u64::from(m.offset) * u64::from(new) / old).unwrap_or(u32::MAX);
            let at = at.min(new.saturating_sub(1));
            if at != m.offset {
                *m = Mark::para(at, Kind::Body);
                any = true;
            }
        }
        if let Some(marks) = self.marks.get_mut(..n) {
            marks.sort_unstable_by_key(|b| b.mark.offset);
        }
        any
    }

    #[must_use]
    pub fn bookmarks(&self) -> &[Bookmark] {
        self.marks.get(..usize::from(self.n)).unwrap_or(&[])
    }

    /// Add a bookmark (kept in reading order; one at the same offset is
    /// replaced). False if all are used.
    pub fn add(&mut self, b: Bookmark) -> bool {
        let n = usize::from(self.n);
        if let Some(i) = self.marks[..n].iter().position(|m| m.mark.offset == b.mark.offset) {
            self.marks[i] = b;
            return true;
        }
        if n >= MAX_BOOKMARKS {
            return false;
        }
        let at = self.marks[..n].iter().position(|m| m.mark.offset > b.mark.offset).unwrap_or(n);
        self.marks.copy_within(at..n, at + 1);
        self.marks[at] = b;
        self.n += 1;
        true
    }

    pub fn remove(&mut self, i: usize) {
        let n = usize::from(self.n);
        if i < n {
            self.marks.copy_within(i + 1..n, i);
            self.n -= 1;
        }
    }

    #[must_use]
    pub fn encode(&self) -> [u8; STATE_BYTES] {
        let mut b = [0u8; STATE_BYTES];
        b[..4].copy_from_slice(b"OBP1");
        b[4] = self.n.min(MAX_BOOKMARKS as u8);
        wr32(&mut b, 8, self.pos.offset);
        b[12] = self.pos.state();
        b[13] = self.percent;
        wr16(&mut b, 14, self.turn);
        for (i, m) in self.bookmarks().iter().enumerate() {
            let o = 16 + i * (6 + SNIPPET);
            wr32(&mut b, o, m.mark.offset);
            b[o + 4] = m.mark.state();
            b[o + 5] = m.snippet.len.min(SNIPPET as u8);
            b[o + 6..o + 6 + SNIPPET].copy_from_slice(&m.snippet.buf);
        }
        let sum = b[8..STATE_OLD].iter().fold(0u16, |a, &x| a.wrapping_mul(31).wrapping_add(u16::from(x)));
        wr16(&mut b, 6, sum);
        wr32(&mut b, STATE_OLD, self.text_len);
        wr32(&mut b, STATE_OLD + 4, self.src_size);
        wr32(&mut b, STATE_OLD + 8, text_sum(self.text_len, self.src_size));
        b
    }

    /// `None` if it is not a good state file, of this version or an earlier one.
    #[must_use]
    pub fn decode(raw: &[u8]) -> Option<BookState> {
        let b = raw.get(..STATE_OLD)?;
        if &b[..4] != b"OBP1" {
            return None;
        }
        let sum = b.iter().skip(8).fold(0u16, |a, &x| a.wrapping_mul(31).wrapping_add(u16::from(x)));
        if sum != rd16(b, 6) {
            return None;
        }
        let (percent, turn) = (b[13].min(100), rd16(b, 14));
        let mut s = BookState { n: b[4].min(MAX_BOOKMARKS as u8), percent, turn, ..BookState::default() };
        s.pos = Mark::from_state(rd32(b, 8), b[12]);
        let (text_len, src_size) = (rd32(raw, STATE_OLD), rd32(raw, STATE_OLD + 4));
        if rd32(raw, STATE_OLD + 8) == text_sum(text_len, src_size) {
            (s.text_len, s.src_size) = (text_len, src_size);
        }
        for i in 0..usize::from(s.n) {
            let o = 16 + i * (6 + SNIPPET);
            let mut snippet = MetaText::<SNIPPET>::default();
            snippet.buf.copy_from_slice(&b[o + 6..o + 6 + SNIPPET]);
            snippet.len = b[o + 5].min(SNIPPET as u8);
            s.marks[i] = Bookmark { mark: Mark::from_state(rd32(b, o), b[o + 4]), snippet };
        }
        Some(s)
    }
}

/// Not 0 for zeros, which are all that an earlier file has there.
fn text_sum(text_len: u32, src_size: u32) -> u32 {
    !text_len.wrapping_mul(31).wrapping_add(src_size)
}

/// Books the library holds at most.
pub const MAX_BOOKS: usize = 200;
/// Header, then the two order tables (row to record): by title, and the last
/// one read first.
pub const LIB_HEADER: usize = 16;
pub const LIB_ORDER: usize = 512;
/// Where the second one begins.
pub const LIB_RECENT: usize = 256;
/// Bytes per library record.
pub const LIB_RECORD: usize = 384;
/// Longest book path kept (a longer one is not listed).
pub const PATH_MAX: usize = 255;
/// Where a record's progress is (rewritten when a book is closed).
pub const LIB_PROGRESS_AT: usize = 380;
/// Where a record's title and author are (rewritten when an EPUB's
/// package names them).
pub const LIB_NAMES_AT: usize = 256;
/// Bytes of a record's title and author ([`encode_names`]).
pub const LIB_NAMES: usize = 114;

/// A record's title and author as stored at [`LIB_NAMES_AT`].
#[must_use]
pub fn encode_names(title: &MetaText<64>, author: &MetaText<48>) -> [u8; LIB_NAMES] {
    let mut b = [0u8; LIB_NAMES];
    b[0] = title.len;
    b[1..65].copy_from_slice(&title.buf);
    b[65] = author.len;
    b[66..].copy_from_slice(&author.buf);
    b
}

/// Byte offset of record `i` in the library file.
#[must_use]
pub fn lib_record_at(i: u16) -> u64 {
    (LIB_HEADER + LIB_ORDER + usize::from(i) * LIB_RECORD) as u64
}

/// The library file's header.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct LibHeader {
    pub count: u16,
    /// Where it was searched (0 the books folder, 1 the whole card).
    pub scope: u8,
    pub complete: bool,
    /// The largest [`BookState::turn`].
    pub turn: u16,
    /// Of all books' paths, sizes and times ([`LibRecord::sum`]): whether the
    /// list is still that of the card.
    pub sum: u32,
}

impl LibHeader {
    #[must_use]
    pub fn encode(&self) -> [u8; LIB_HEADER] {
        let mut b = [0u8; LIB_HEADER];
        b[..4].copy_from_slice(b"OBL2");
        wr16(&mut b, 4, self.count);
        b[6] = self.scope;
        b[7] = u8::from(self.complete);
        wr16(&mut b, 8, self.turn);
        wr32(&mut b, 12, self.sum);
        b
    }

    #[must_use]
    pub fn decode(b: &[u8]) -> Option<LibHeader> {
        let b = b.get(..LIB_HEADER)?;
        if &b[..4] != b"OBL2" {
            return None;
        }
        let count = rd16(b, 4);
        let (scope, complete, turn) = (b[6], b[7] == 1, rd16(b, 8));
        let sum = rd32(b, 12);
        (usize::from(count) <= MAX_BOOKS).then_some(LibHeader { count, scope, complete, turn, sum })
    }
}

/// Reading progress not known (never opened).
pub const PROGRESS_NEW: u16 = u16::MAX;

/// One book of the library.
#[derive(Clone, Copy, Debug)]
pub struct LibRecord {
    pub path: [u8; PATH_MAX],
    pub path_len: u8,
    pub title: MetaText<64>,
    pub author: MetaText<48>,
    pub format: Format,
    pub size: u32,
    pub stamp: u32,
    /// Per mille read, or [`PROGRESS_NEW`].
    pub progress: u16,
}

impl Default for LibRecord {
    fn default() -> Self {
        LibRecord {
            path: [0; PATH_MAX],
            path_len: 0,
            title: MetaText::default(),
            author: MetaText::default(),
            format: Format::Txt,
            size: 0,
            stamp: 0,
            progress: PROGRESS_NEW,
        }
    }
}

impl LibRecord {
    /// A number for what it is and in which state, for [`LibHeader::sum`].
    #[must_use]
    pub fn sum(&self) -> u32 {
        let of = |h: u32, v: u32| (h ^ v).wrapping_mul(0x9E37_79B1).rotate_left(15);
        of(of(book_id(self.path()), self.size), self.stamp)
    }

    /// As `LibRecord::default()`, in place (no 384-byte temporary).
    pub fn clear(&mut self) {
        self.path.fill(0);
        self.path_len = 0;
        self.title = MetaText::default();
        self.author = MetaText::default();
        self.format = Format::Txt;
        self.size = 0;
        self.stamp = 0;
        self.progress = PROGRESS_NEW;
    }

    #[must_use]
    pub fn path(&self) -> &str {
        core::str::from_utf8(self.path.get(..usize::from(self.path_len)).unwrap_or(&[])).unwrap_or("")
    }

    pub fn set_path(&mut self, p: &str) -> bool {
        if p.len() > PATH_MAX {
            return false;
        }
        self.path[..p.len()].copy_from_slice(p.as_bytes());
        self.path_len = p.len() as u8;
        true
    }

    #[must_use]
    pub fn encode(&self) -> [u8; LIB_RECORD] {
        let mut b = [0u8; LIB_RECORD];
        b[0] = self.path_len;
        b[1..256].copy_from_slice(&self.path);
        b[256] = self.title.len;
        b[257..321].copy_from_slice(&self.title.buf);
        b[321] = self.author.len;
        b[322..370].copy_from_slice(&self.author.buf);
        b[370] = self.format as u8;
        wr32(&mut b, 372, self.size);
        wr32(&mut b, 376, self.stamp);
        wr16(&mut b, LIB_PROGRESS_AT, self.progress);
        b
    }

    #[must_use]
    pub fn decode(b: &[u8]) -> LibRecord {
        let mut r = LibRecord::default();
        let Some(b) = b.get(..LIB_RECORD) else { return r };
        r.path.copy_from_slice(&b[1..256]);
        r.path_len = b[0].min(PATH_MAX as u8);
        r.title.buf.copy_from_slice(&b[257..321]);
        r.title.len = b[256].min(64);
        r.author.buf.copy_from_slice(&b[322..370]);
        r.author.len = b[321].min(48);
        r.format = Format::from_u8(b[370]);
        r.size = rd32(b, 372);
        r.stamp = rd32(b, 376);
        r.progress = rd16(b, LIB_PROGRESS_AT);
        r
    }

    /// The order the library is listed in: a key from the title's first
    /// characters, folded (ASCII and Cyrillic letters to lower case).
    #[must_use]
    pub fn sort_key(&self) -> u32 {
        let mut k = 0u32;
        let mut n = 0;
        for c in self.title.as_str().chars() {
            if n == 4 {
                break;
            }
            let w = match c {
                'A'..='Z' => u32::from(c) + 32,
                'a'..='z' | '0'..='9' => u32::from(c),
                'А'..='Я' => 0x80 + (u32::from(c) - 0x410),
                'а'..='я' => 0x80 + (u32::from(c) - 0x430),
                'Ё' | 'ё' => 0x85,
                c if c.is_alphanumeric() => 0xF0,
                _ => continue,
            };
            k = (k << 8) | (w & 0xFF);
            n += 1;
        }
        k << (8 * (4 - n))
    }
}

/// A packed modification time (FAT date and time) to compare files.
#[must_use]
pub fn stamp(t: hand_fs::DateTime) -> u32 {
    let (d, tm) = t.to_fat();
    (u32::from(d) << 16) | u32::from(tm)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    #[test]
    fn headers_round_trip() {
        let h = NormHeader {
            format: 2,
            encoding: 3,
            complete: true,
            src_size: 123_456,
            src_stamp: 0xDEAD_BEEF,
            text_len: 99_999,
            toc_count: 42,
            lang: *b"en-G",
        };
        assert_eq!(NormHeader::decode(&h.encode()), Some(h));
        let mut bad = h.encode();
        bad[17] ^= 1;
        assert_eq!(NormHeader::decode(&bad), None, "checksum");
        let i = IndexHeader { complete: true, key: 7, text_len: 9, pages: 11 };
        assert_eq!(IndexHeader::decode(&i.encode()), Some(i));
        let l = LibHeader { count: 12, scope: 1, complete: true, turn: 700, sum: 0xfedc_ba98 };
        assert_eq!(LibHeader::decode(&l.encode()), Some(l));
    }

    #[test]
    fn records_round_trip() {
        let mut r = LibRecord::default();
        assert!(r.set_path("/Books/Война и мир.fb2"));
        r.title.push_str("Война и мир");
        r.author.push_str("Лев Толстой");
        r.format = Format::Fb2;
        r.size = 5_000_000;
        r.stamp = 77;
        r.progress = 314;
        let d = LibRecord::decode(&r.encode());
        assert_eq!((d.path(), d.title.as_str(), d.author.as_str()), (r.path(), "Война и мир", "Лев Толстой"));
        assert_eq!((d.format, d.size, d.stamp, d.progress), (Format::Fb2, 5_000_000, 77, 314));
        assert!(!r.set_path(&"x".repeat(300)));
        let toc = TocEntry { offset: 5, level: 2, len: 3, title: [b'a'; TITLE_MAX] };
        assert_eq!(decode_toc(&encode_toc(&toc)), Some(toc));
    }

    /// Position and bookmarks survive the file (bookmarks
    /// and position round trip); damage reads as no state.
    #[test]
    fn state_round_trip() {
        let mut s =
            BookState { pos: Mark { offset: 4242, kind: Kind::Quote, style: 2, first: false }, ..BookState::default() };
        for k in [900u32, 100, 500, 100] {
            let mut snippet = MetaText::default();
            snippet.push_str("It was the best of times, it was");
            assert!(s.add(Bookmark { mark: Mark { offset: k, ..Mark::START }, snippet }));
        }
        assert_eq!(s.n, 3, "same offset replaced");
        (s.percent, s.turn) = (42, 513);
        assert_eq!(s.bookmarks().iter().map(|b| b.mark.offset).collect::<std::vec::Vec<u32>>(), [100, 500, 900]);
        let d = BookState::decode(&s.encode()).unwrap();
        assert_eq!(d, s);
        assert_eq!(d.marks[0].snippet.as_str(), "It was the best of times,");
        s.remove(1);
        assert_eq!(BookState::decode(&s.encode()).unwrap().bookmarks().len(), 2);
        for _ in 0..20 {
            s.add(Bookmark { mark: Mark { offset: s.n.into(), ..Mark::START }, ..Bookmark::default() });
        }
        assert_eq!(usize::from(s.n), MAX_BOOKMARKS);
        let mut bad = s.encode();
        bad[100] ^= 0x40;
        assert!(BookState::decode(&bad).is_none());
        const { assert!(STATE_BYTES <= 512, "one sector") };
    }

    /// A file of an earlier version, which does not know the text of its places.
    #[test]
    fn an_earlier_state_is_read() {
        let mut s = BookState { text_len: 9000, src_size: 9500, percent: 47, turn: 3, ..BookState::default() };
        s.pos = Mark { offset: 4242, ..Mark::START };
        s.add(Bookmark { mark: Mark { offset: 77, ..Mark::START }, ..Bookmark::default() });
        let raw = s.encode();
        assert_eq!(BookState::decode(&raw), Some(s));
        let earlier = BookState { text_len: 0, src_size: 0, ..s };
        assert_eq!(BookState::decode(&raw[..STATE_OLD]), Some(earlier));
        let mut zeros = raw;
        zeros[STATE_OLD..].fill(0);
        assert_eq!(BookState::decode(&zeros), Some(earlier));
        assert_eq!(BookState::decode(&raw[..STATE_OLD - 1]), None);
    }

    /// Another text: the same share of it. The same book, whose text was too
    /// short: as it was.
    #[test]
    fn places_move_with_the_text() {
        let at = |offset| Mark { offset, ..Mark::START };
        let mut s = BookState { pos: at(500), text_len: 1000, ..BookState::default() };
        for k in [0, 250, 999] {
            s.add(Bookmark { mark: at(k), ..Bookmark::default() });
        }
        let marks = |s: &BookState| s.bookmarks().iter().map(|b| b.mark.offset).collect::<std::vec::Vec<_>>();
        let was = s;
        assert!(!s.moved(3000, true));
        assert_eq!(s, was);
        assert!(s.moved(3000, false));
        assert_eq!((s.pos.offset, marks(&s)), (1500, std::vec![0, 750, 2997]));
        let mut s = was;
        assert!(s.moved(100, true));
        assert_eq!((s.pos.offset, marks(&s)), (50, std::vec![0, 25, 99]));
        // No text at all, and one whose length nobody knows.
        let mut s = was;
        s.moved(0, false);
        assert_eq!((s.pos.offset, marks(&s)), (0, std::vec![0, 0, 0]));
        let mut s = BookState { text_len: 0, ..was };
        assert!(s.moved(300, true));
        assert_eq!((s.pos.offset, marks(&s)), (299, std::vec![0, 250, 299]));
    }

    #[test]
    fn ids_and_paths() {
        assert_eq!(book_id("/Books/A.txt"), book_id("/BOOKS/a.TXT"));
        assert_ne!(book_id("/Books/A.txt"), book_id("/Books/B.txt"));
        let mut p = PathBuf::new();
        assert_eq!(p.file(CACHE_DIR, 0x00AB_CDEF, "idx"), "/.handos/cache/books/00abcdef.idx");
        let mut r = LibRecord::default();
        r.title.push_str("Zebra");
        let mut a = LibRecord::default();
        a.title.push_str("apple");
        let mut c = LibRecord::default();
        c.title.push_str("Анна");
        assert!(a.sort_key() < r.sort_key() && r.sort_key() < c.sort_key());
    }
}

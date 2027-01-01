//! The words of the song that plays: where they are on the card, and a page of
//! them around the place that is heard.
//!
//! * The file `NAME.lrc` beside the song, looked for a few entries of the folder
//!   at a time. A folder without any is remembered for the next songs.
//! * Else what the song's own tags hold: `SYLT` and `USLT` in MP3, `LYRICS` in
//!   FLAC. Text in them may have times as in a `.lrc` file. Not from Ogg files,
//!   whose tags may lie in pieces.
//!
//! No list of the lines is kept anywhere: for each page the text is read again,
//! up to [`READS`] pieces of it. So its lines may be in any order and have
//! several times, as songs with a chorus do.

use core::future::poll_fn;
use core::ops::Range;
use core::task::Poll;
use embassy_sync::blocking_mutex::raw::RawMutex;
use hand_audio::ByteSource;
use hand_fs::{BlockDevice, DirCursor, DirEntry, Error, File, Locator, Volume};
use hand_library::FileFormat;
use hand_tags::lrc::LrcReader;
use hand_tags::sylt::{SyltReader, SyltStep};
use hand_tags::text::{CodePage, Encoding, Text};
use hand_tags::window::{Budget, ReadAt, read_budgeted};
use hand_tags::{Format, LyricsKind, Opts, Tags};
use hand_ui::Str;

use crate::reader::{CHUNK, Failure, Reader};
use crate::shelf::{Tagged, WINDOW};

/// Bytes of a page: more than the screen shows, also in Greek or Cyrillic.
pub(crate) const PAGE: usize = 1024;
/// Bytes of a line that are kept.
pub(crate) const LINE: usize = 127;
/// Before the text of a line: its time and its length.
const HEAD: usize = 5;
/// Entries of the folder looked at in one step.
const ENTRIES: usize = 8;
/// The text is read in such pieces; a longer line is cut.
const PIECE: usize = (CHUNK - PAGE) / 2;
/// So many of them are read for a page, 28 KB: what is behind is not shown.
const READS: u32 = 8;

/// What is on a page.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Kind {
    /// It is being looked for.
    #[default]
    Looking,
    None,
    /// Each line has its time.
    Timed {
        /// The time of the first line that had no room.
        next: Option<u32>,
        /// There are lines before the first one here.
        before: bool,
    },
    /// The number of the first line here, and of all.
    Plain {
        first: u32,
        of: u32,
    },
}

/// A page as the screens see it, and what they want next.
pub(crate) struct Words {
    /// The song it is of.
    pub song: u32,
    pub kind: Kind,
    /// The next one is to be read, from this millisecond or line on; from
    /// where the song is if that is `None`.
    wanted: bool,
    from: Option<u32>,
    lines: Lines<[u8; PAGE]>,
}

impl Words {
    pub const fn new() -> Self {
        Self { song: 0, kind: Kind::Looking, wanted: false, from: None, lines: Lines { bytes: [0; PAGE], len: 0 } }
    }

    pub fn clear(&mut self) {
        (self.song, self.kind, self.wanted, self.lines.len) = (0, Kind::Looking, false, 0);
    }

    /// Somebody looks at the words of `song`. True if they must be read.
    pub fn look(&mut self, song: u32) -> bool {
        if self.song != song {
            self.clear();
            (self.song, self.wanted, self.from) = (song, true, None);
        }
        self.wanted
    }

    pub fn turn(&mut self, from: u32) {
        (self.wanted, self.from) = (true, Some(from));
    }

    pub fn count(&self) -> usize {
        self.lines.iter().count()
    }

    pub fn line(&self, i: usize) -> Option<(u32, &str)> {
        self.lines.iter().nth(i)
    }
}

/// Lines one behind the other, each with its time and its length.
struct Lines<B> {
    bytes: B,
    len: usize,
}

impl<B: AsRef<[u8]>> Lines<B> {
    fn time(&self, at: usize) -> Option<u32> {
        let b = self.bytes.as_ref().get(..self.len)?;
        b.get(at..at + 4).and_then(|t| t.try_into().ok()).map(u32::from_le_bytes)
    }

    /// Where the line behind the one at `at` begins.
    fn next(&self, at: usize) -> usize {
        at + HEAD + self.bytes.as_ref().get(at + 4).map_or(0, |n| usize::from(*n))
    }

    fn iter(&self) -> impl Iterator<Item = (u32, &str)> {
        let mut at = 0;
        core::iter::from_fn(move || {
            let (time, from) = (self.time(at)?, at + HEAD);
            at = self.next(at);
            let text = self.bytes.as_ref().get(from..at)?;
            Some((time, core::str::from_utf8(text).unwrap_or("")))
        })
    }
}

/// Puts a page together from lines in any order: it begins with the line that is
/// heard at `from`, and has no holes.
struct Builder<'b> {
    lines: Lines<&'b mut [u8]>,
    from: u32,
    before: bool,
    next: Option<u32>,
}

impl<'b> Builder<'b> {
    fn new(bytes: &'b mut [u8], from: u32) -> Self {
        Self { lines: Lines { bytes, len: 0 }, from, before: false, next: None }
    }

    fn timed(&mut self, time: u32, text: &str) {
        if self.next.is_some_and(|t| time >= t) {
            return;
        }
        if time <= self.from {
            // Of these only the last ones are heard.
            match self.lines.time(0) {
                Some(first) if first <= self.from && time < first => return self.before = true,
                Some(first) if first < time => {
                    let mut at = 0;
                    while self.lines.time(at).is_some_and(|t| t < time) {
                        at = self.lines.next(at);
                    }
                    self.lines.bytes.copy_within(at..self.lines.len, 0);
                    self.lines.len -= at;
                    self.before = true;
                }
                _ => {}
            }
        }
        let text = &text[..text.floor_char_boundary(LINE)];
        let need = HEAD + text.len();
        // The place behind all that are not later, and the last line.
        let (mut at, mut last) = (0, 0);
        while let Some(t) = self.lines.time(at) {
            if t > time {
                break;
            }
            at = self.lines.next(at);
        }
        while self.lines.len + need > self.lines.bytes.len() {
            if at >= self.lines.len {
                self.next = Some(time);
                return;
            }
            while self.lines.next(last) < self.lines.len {
                last = self.lines.next(last);
            }
            (self.next, self.lines.len, last) = (self.lines.time(last), last, 0);
        }
        self.lines.bytes.copy_within(at..self.lines.len, at + need);
        self.write(at, time, text);
    }

    /// A line without a time; false if there is no room.
    fn plain(&mut self, text: &str) -> bool {
        let text = &text[..text.floor_char_boundary(LINE)];
        let fits = self.lines.len + HEAD + text.len() <= self.lines.bytes.len();
        if fits {
            self.write(self.lines.len, 0, text);
        }
        fits
    }

    fn write(&mut self, at: usize, time: u32, text: &str) {
        let to = &mut self.lines.bytes[at..at + HEAD + text.len()];
        to[..4].copy_from_slice(&time.to_le_bytes());
        to[4] = text.len() as u8;
        to[HEAD..].copy_from_slice(text.as_bytes());
        self.lines.len += to.len();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Form {
    Text(Encoding),
    /// As in the frame `SYLT` of ID3.
    Sylt,
}

/// Where the words are.
#[derive(Clone, Copy)]
struct Body {
    file: Locator,
    offset: u32,
    len: u32,
    form: Form,
    /// The lines of a text without times, once that is known.
    plain: Option<u32>,
}

#[derive(Clone, Copy)]
enum Phase {
    /// The folder is looked through: from here on, for this name; and whether
    /// it has any file with words.
    Folder(Option<DirCursor>, u32, bool),
    Tags,
    Found(Body),
    Nothing,
}

/// How far the search is.
pub(crate) struct Search {
    song: u32,
    phase: Phase,
    /// The folder that was last found to have no words.
    bare: Option<u32>,
}

impl Search {
    pub const fn new() -> Self {
        Self { song: 0, phase: Phase::Nothing, bare: None }
    }
}

/// A name without its ending, in small letters as far as ASCII goes.
fn stem(name: &str) -> u32 {
    let s = name.rsplit_once('.').map_or(name, |(s, _)| s);
    s.bytes().fold(0x811C_9DC5, |h, b| (h ^ u32::from(b.to_ascii_lowercase())).wrapping_mul(0x0100_0193))
}

impl<M: RawMutex> Reader<'_, M> {
    /// One piece of the way to the page that the screen wants. True if there
    /// was one.
    pub(crate) async fn words<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> bool {
        let Some(now) = &self.now else { return false };
        let (id, track, kind) = (now.id, now.track.locator(), now.kind);
        let Some(from) = self.deck.with(|f| (f.words.song == id && f.words.wanted).then_some(f.words.from)) else {
            return false;
        };
        if self.search_words.song != id {
            (self.search_words.song, self.search_words.phase) = (id, Phase::Folder(None, 0, false));
        }
        let next = match self.search_words.phase {
            Phase::Folder(at, name, any) => self.folder(card, track, at, name, any).await,
            Phase::Tags => self.in_tags(card, track, &kind).await,
            Phase::Nothing | Phase::Found(Body { plain: Some(0), .. }) => {
                self.show_words(id, from, Kind::None, 0);
                return true;
            }
            Phase::Found(mut body) => {
                let at = self.deck.heard_ms().filter(|h| h.0 == id).map_or(0, |h| h.1);
                let (window, page) = self.shelf.chunk.split_at_mut(CHUNK - PAGE);
                let mut b = Builder::new(page, from.unwrap_or(at));
                match fill(card, &mut self.entry, &mut body, from.unwrap_or(0), window, &mut b).await {
                    Ok(Some(kind)) => {
                        let len = b.lines.len;
                        self.show_words(id, from, kind, len);
                        return true;
                    }
                    Ok(None) => Ok(Phase::Found(body)),
                    Err(x) => Err(x),
                }
            }
        };
        match next {
            Ok(next) => self.search_words.phase = next,
            Err(Error::Again) => {}
            // What cannot be read is not there.
            Err(_) => self.search_words.phase = Phase::Nothing,
        }
        true
    }

    /// Hands out the page that lies at the end of the chunk.
    fn show_words(&mut self, id: u32, from: Option<u32>, kind: Kind, len: usize) {
        let page = &self.shelf.chunk[CHUNK - PAGE..];
        self.deck.with(|f| {
            let w = &mut f.words;
            // Else another one is wanted already.
            if (w.song, w.from) == (id, from) {
                w.wanted = false;
                w.lines.bytes[..len].copy_from_slice(&page[..len]);
                (w.lines.len, w.kind) = (len, kind);
            }
        });
    }

    async fn folder<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        track: Locator,
        at: Option<DirCursor>,
        name: u32,
        mut any: bool,
    ) -> Result<Phase, Failure<D>> {
        let e = &mut self.entry;
        let Some(mut at) = at else {
            if self.search_words.bare == Some(track.dir) {
                return Ok(Phase::Tags);
            }
            card.open_locator(track, e).await?;
            let (name, mut at) = (stem(e.name()), e.cursor());
            card.seek_dir(&mut at, 0).await?;
            return Ok(Phase::Folder(Some(at), name, false));
        };
        for _ in 0..ENTRIES {
            match card.read_dir_step(&mut at, e).await {
                Ok(true) => {}
                Ok(false) => {
                    if !any {
                        self.search_words.bare = Some(track.dir);
                    }
                    return Ok(Phase::Tags);
                }
                Err(Error::Again) => break,
                Err(x) => return Err(x),
            }
            if e.is_dir() || !e.name().rsplit_once('.').is_some_and(|(_, k)| k.eq_ignore_ascii_case("lrc")) {
                continue;
            }
            any = true;
            if stem(e.name()) == name && e.size() > 0 {
                let len = u32::try_from(e.size()).unwrap_or(u32::MAX);
                let form = Form::Text(Encoding::Utf8);
                return Ok(Phase::Found(Body { file: e.locator(), offset: 0, len, form, plain: None }));
            }
        }
        Ok(Phase::Folder(Some(at), name, any))
    }

    async fn in_tags<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        track: Locator,
        kind: &str,
    ) -> Result<Phase, Failure<D>> {
        let name: Str<12> = hand_ui::text!("x.{kind}");
        let format = FileFormat::of(&name).tag_format().filter(|f| !matches!(f, Format::Ogg(_)));
        let Some(format) = format else { return Ok(Phase::Nothing) };
        card.open_locator(track, &mut self.entry).await?;
        let file = card.open_entry(&self.entry)?;
        let (len, window) = (file.size(), &mut self.shelf.chunk[..WINDOW]);
        let (mut tags, mut first) = (Tags::default(), [0; 5]);
        let mut file = Some(file);
        let read = poll_fn(|cx| {
            let Some(file) = file.take() else { return Poll::Ready(Ok(())) };
            let mut f = Tagged { card: &mut *card, cx, file };
            let r = read_budgeted(&mut f, len, format, Opts::default(), window, Budget::default(), &mut tags);
            // Its encoding, language, and the unit of its times.
            let sylt = tags.synced_lyrics.map_or(Ok(0), |l| f.read_at(l.at.offset, &mut first));
            Poll::Ready(r.and(sylt).map(|_| ()))
        });
        read.await?;
        for l in [tags.synced_lyrics, tags.lyrics].into_iter().flatten() {
            let Ok(offset) = u32::try_from(l.at.offset) else { continue };
            let form = match l.kind {
                // Times in pieces of MPEG sound are not understood.
                LyricsKind::Synced if first[4] != 2 => continue,
                LyricsKind::Synced => Form::Sylt,
                LyricsKind::Unsynced(e) => Form::Text(e),
                LyricsKind::Utf8 => Form::Text(Encoding::Utf8),
            };
            if !l.at.unsync && l.at.len > 0 {
                return Ok(Phase::Found(Body { file: track, offset, len: l.at.len, form, plain: None }));
            }
        }
        Ok(Phase::Nothing)
    }
}

/// The text in a window that moves along.
struct Window<'a, 'v, D: BlockDevice> {
    card: &'a mut Volume<'v, D>,
    file: File,
    buf: &'a mut [u8],
    /// What was not taken yet, and where in the text it ends.
    lo: usize,
    hi: usize,
    end: u32,
    base: u32,
    len: u32,
    reads: u32,
}

impl<D: BlockDevice> Window<'_, '_, D> {
    async fn fill(&mut self) -> Result<(), Failure<D>> {
        self.buf.copy_within(self.lo..self.hi, 0);
        (self.hi, self.lo) = (self.hi - self.lo, 0);
        let n = PIECE.min(self.buf.len() - self.hi).min((self.len - self.end) as usize);
        self.file.set_position(u64::from(self.base) + u64::from(self.end));
        let got = self.card.read_exact_or_eof(&mut self.file, &mut self.buf[self.hi..self.hi + n]).await?;
        (self.hi, self.end, self.reads) = (self.hi + got, self.end + got as u32, self.reads + 1);
        if got < n || self.reads == READS {
            self.len = self.end;
        }
        Ok(())
    }

    fn unread(&self) -> &[u8] {
        &self.buf[self.lo..self.hi]
    }
}

impl<D: BlockDevice> ByteSource for Window<'_, '_, D> {
    fn peek(&self, n: usize) -> Option<(&[u8], &[u8])> {
        self.unread().get(..n).map(|b| (b, &[][..]))
    }
    fn available(&self) -> usize {
        self.hi - self.lo
    }
    fn consume(&mut self, n: usize) {
        self.lo += n.min(self.hi - self.lo);
    }
    fn position(&self) -> u64 {
        u64::from(self.end) - self.available() as u64
    }
    fn len(&self) -> Option<u64> {
        Some(u64::from(self.len))
    }
    fn at_end(&self) -> bool {
        self.end >= self.len
    }
}

/// Lines of text in any encoding.
struct Breaks {
    encoding: Encoding,
    /// Bytes of a unit, and which of them is not zero in ASCII.
    unit: usize,
    low: usize,
    /// The last line ended with a return, or was cut.
    cr: bool,
    skip: bool,
}

impl Breaks {
    fn new(encoding: Encoding) -> Self {
        let (unit, low) = match encoding {
            Encoding::Utf16 => (2, 0),
            Encoding::Utf16Be => (2, 1),
            _ => (1, 0),
        };
        Self { encoding, unit, low, cr: false, skip: false }
    }

    /// Where the next line is in the window, until that is filled again.
    async fn next<D: BlockDevice>(&mut self, t: &mut Window<'_, '_, D>) -> Result<Option<Range<usize>>, Failure<D>> {
        loop {
            let b = t.unread();
            let ch = |c: &[u8]| {
                let ascii = c.iter().enumerate().all(|(i, x)| i == self.low || *x == 0);
                if ascii { c[self.low] } else { 1 }
            };
            if self.cr && b.len() >= self.unit {
                self.cr = false;
                if ch(&b[..self.unit]) == b'\n' {
                    t.lo += self.unit;
                    continue;
                }
            }
            let at = b.chunks_exact(self.unit).position(|c| matches!(ch(c), b'\n' | b'\r'));
            let (n, used) = match at {
                Some(i) => {
                    self.cr = ch(&b[i * self.unit..(i + 1) * self.unit]) == b'\r';
                    (i * self.unit, (i + 1) * self.unit)
                }
                None if !t.at_end() && b.len() < PIECE => {
                    t.fill().await?;
                    continue;
                }
                None if b.is_empty() => return Ok(None),
                None => (b.len() / self.unit * self.unit, b.len()),
            };
            let line = t.lo..t.lo + n;
            t.lo += used;
            let rest = core::mem::replace(&mut self.skip, at.is_none() && !t.at_end());
            if !rest {
                return Ok(Some(line));
            }
        }
    }

    fn decode(&self, b: &[u8], page: CodePage) -> Text {
        let encoding = match self.encoding {
            // It says so, and is not.
            Encoding::Utf8 if core::str::from_utf8(b).is_err() => Encoding::Latin1,
            e => e,
        };
        encoding.decode(b, page)
    }
}

/// Reads the page that `b` is for; lines without times from number `first` on.
/// `None`: it was found out that there are no times, and is to be read again.
async fn fill<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    e: &mut DirEntry,
    body: &mut Body,
    first: u32,
    buf: &mut [u8],
    b: &mut Builder<'_>,
) -> Result<Option<Kind>, Failure<D>> {
    card.open_locator(body.file, e).await?;
    let file = card.open_entry(e)?;
    let page = Opts::default().code_page;
    let (base, len) = (body.offset, body.len);
    let mut t = Window { card, file, buf, lo: 0, hi: 0, end: 0, base, len, reads: 0 };
    t.fill().await?;
    let Form::Text(encoding) = body.form else {
        sylt(&mut t, b, page).await?;
        return Ok(Some(b.kind()));
    };
    let be = encoding == Encoding::Utf16 && t.unread().starts_with(&[0xFE, 0xFF]);
    let mut lines = Breaks::new(if be { Encoding::Utf16Be } else { encoding });
    if let Some(of) = body.plain {
        let first = first.min(of - 1);
        for i in 0..of {
            let Some(l) = lines.next(&mut t).await? else { break };
            if i >= first && !b.plain(lines.decode(&t.buf[l], page).as_str().trim_end()) {
                break;
            }
        }
        return Ok(Some(Kind::Plain { first, of }));
    }
    let (mut lrc, mut n, mut of, mut any) = (LrcReader::new(page), 0, 0, false);
    while let Some(l) = lines.next(&mut t).await? {
        n += 1;
        let raw = &t.buf[l];
        if raw.iter().any(|c| *c > b' ') {
            of = n;
        }
        let wide = (lines.unit > 1).then(|| lines.decode(raw, page));
        if let Some(x) = lrc.parse_line(wide.as_ref().map_or(raw, |t| t.as_str().as_bytes())) {
            any = true;
            let text = without_times(x.text.as_str());
            for time in x.times.iter().take(usize::from(x.n)) {
                b.timed(*time, text.trim());
            }
        }
    }
    if any {
        return Ok(Some(b.kind()));
    }
    body.plain = Some(of);
    Ok(None)
}

impl Builder<'_> {
    fn kind(&self) -> Kind {
        if self.lines.len == 0 { Kind::None } else { Kind::Timed { next: self.next, before: self.before } }
    }
}

/// A line without the times of its words: `<00:12.34>`.
fn without_times(s: &str) -> Str<256> {
    let (mut out, mut rest) = (Str::new(), s);
    while let Some((before, tail)) = rest.split_once('<') {
        out.push_str(before);
        let time = tail
            .split_once('>')
            .filter(|(t, _)| t.contains(':') && t.bytes().all(|c| c.is_ascii_digit() || matches!(c, b':' | b'.')));
        if time.is_none() {
            out.push('<');
        }
        rest = time.map_or(tail, |t| t.1);
    }
    out.push_str(rest);
    out
}

/// The entries of `SYLT`. They may be lines, or words of which the first of a
/// line has a line break before it.
async fn sylt<D: BlockDevice>(
    t: &mut Window<'_, '_, D>,
    b: &mut Builder<'_>,
    page: CodePage,
) -> Result<(), Failure<D>> {
    let mut r = SyltReader::new(t.len, page);
    let mut line: Option<(u32, Str<LINE>)> = None;
    let (mut broken, mut space) = (false, false);
    loop {
        // The reader leaves breaks and spaces out at both ends.
        let raw = t.unread();
        let raw = raw.strip_prefix(&[0xFF, 0xFE]).or(raw.strip_prefix(&[0xFE, 0xFF])).unwrap_or(raw);
        let first = raw.iter().take(2).copied().find(|b| *b != 0);
        let breaks = matches!(first, Some(b'\n' | b'\r'));
        match r.next(t) {
            SyltStep::Entry(x) => {
                broken |= breaks;
                match &mut line {
                    Some((_, l)) if broken && !breaks => {
                        if space || first == Some(b' ') {
                            l.push(' ');
                        }
                        l.push_str(x.text.as_str());
                    }
                    _ => {
                        if let Some((time, l)) = line.replace((x.time, x.text.as_str().into())) {
                            b.timed(time, l.trim());
                        }
                    }
                }
                // What was taken still lies there: the text, its end, the time.
                let taken = t.buf.get(..t.lo.saturating_sub(4)).unwrap_or(&[]);
                space = taken.iter().rev().take(4).find(|b| **b != 0) == Some(&b' ');
            }
            SyltStep::NeedData(_) if !t.at_end() => t.fill().await?,
            SyltStep::NeedData(_) | SyltStep::Done => break,
        }
    }
    if let Some((time, l)) = line {
        b.timed(time, l.trim());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::format;
    use std::string::{String, ToString};
    use std::vec::Vec;

    fn page(lines: impl Iterator<Item = (u32, String)>, from: u32) -> (Vec<(u32, String)>, Option<u32>, bool) {
        let mut buf = [0; PAGE];
        let mut b = Builder::new(&mut buf, from);
        lines.for_each(|(t, s)| b.timed(t, &s));
        (b.lines.iter().map(|(t, s)| (t, s.to_string())).collect(), b.next, b.before)
    }

    /// Wherever the song is and in whatever order the lines come, a page begins
    /// with the one that is heard, and none is missing.
    #[test]
    fn a_page_begins_with_the_line_that_is_heard() {
        let line = |i: u32| (i * 2000 + 1000, format!("line {i} of the song"));
        for from in [0, 999, 1000, 9_999, 300_500, 798_000, 799_000, 5_000_000] {
            for step in [1, 399, 7, 133] {
                let (got, next, before) = page((0..400).map(|i| line(i * step % 400)), from);
                let first = (from.max(1000) - 1000) / 2000;
                let first = first.min(399);
                assert_eq!(before, first > 0, "{from} {step}");
                let all: Vec<_> = (first..400).map(line).collect();
                assert_eq!(got[..], all[..got.len()], "{from} {step}");
                assert_eq!(next, all.get(got.len()).map(|l| l.0), "{from} {step}");
                // In the order of time the page is full.
                assert!(step != 1 || next.is_none() || got.len() > 35, "{from}: {}", got.len());
            }
        }
    }

    /// The same line in two languages.
    #[test]
    fn lines_of_one_time_stay_together() {
        let all = [(1000, "a"), (1000, "b"), (2000, "c"), (2000, "d"), (3000, "e")];
        let (got, ..) = page(all.iter().map(|(t, s)| (*t, s.to_string())), 2500);
        assert_eq!(got.iter().map(|l| l.1.as_str()).collect::<String>(), "cde");
        let (got, ..) = page(all.iter().rev().map(|(t, s)| (*t, s.to_string())), 1000);
        assert_eq!(got.iter().map(|l| l.1.as_str()).collect::<String>(), "badce");
    }

    #[test]
    fn times_of_words_are_left_out() {
        for (from, to) in [
            ("<00:01.00>One <00:01.50>two", "One two"),
            ("a <b> c", "a <b> c"),
            ("1 < 2", "1 < 2"),
            ("<00:01.00", "<00:01.00"),
            ("<<1:2>x", "<x"),
        ] {
            assert_eq!(&*without_times(from), to);
        }
    }
}

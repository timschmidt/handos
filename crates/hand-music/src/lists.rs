//! Putting a queue together: from a list of the library, a folder, or a
//! playlist on the card.
//!
//! It goes in steps, on the side of the two queues that is not played, while
//! the old one plays on.
//!
//! Playlists are M3U files in [`FOLDERS`]. Their songs may be given from the
//! card's root or from the playlist's folder, with either kind of slash and
//! with the letter of a drive, in UTF-8 or Latin-1.

use embassy_sync::blocking_mutex::raw::RawMutex;
use hand_fs::{BlockDevice, DirCursor, DirEntry, Error, File, Locator, Volume};
use hand_library::{List, SampleStep};
use hand_player::TrackRef;
use hand_player::queue::{Item, is_audio};
use hand_ui::Str;

use crate::front::LISTS;
use crate::reader::{Reader, Shelf};
use crate::{Complaint, QUEUE};

/// Where playlists are looked for; not in the folders inside. New ones go into
/// the first.
pub(crate) const FOLDERS: [&str; 3] = ["/Playlists", "/Music", "/"];
/// Rows of the library or entries of a folder in one step.
const ROWS: u32 = 64;
const ENTRIES: usize = 8;
/// The longest line that is understood.
pub(crate) const LINE: usize = 1024;

/// A queue that is being put together, and how many songs it has so far.
pub(crate) struct Fill {
    from: Source,
    n: usize,
    /// The song to begin with.
    start: u32,
    shuffle: bool,
}

enum Source {
    Rows { list: List, next: u32, end: u32 },
    Any(SampleStep),
    Folder { at: DirCursor, first: Locator },
    Listed { file: File, at: u64, folder: &'static str, middle: bool },
}

/// The playlists on the card.
pub(crate) struct Lists {
    pub(crate) found: [Option<(Locator, u8)>; LISTS],
    n: usize,
    folder: usize,
    walk: Option<DirCursor>,
}

impl Lists {
    pub const fn new() -> Self {
        Self { found: [None; LISTS], n: 0, folder: 0, walk: None }
    }
}

/// The path that a line of a playlist in `folder` means.
pub(crate) fn path(folder: &str, line: &[u8]) -> Option<Str<512>> {
    let line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line).trim_ascii();
    if line.first().is_none_or(|c| *c == b'#') {
        return None;
    }
    let mut text = Str::<512>::new();
    match core::str::from_utf8(line) {
        Ok(s) => text.push_str(s),
        Err(_) => line.iter().for_each(|b| text.push(char::from(*b))),
    }
    let mut rest = &*text;
    if let Some((drive, r)) = rest.split_once(':')
        && drive.len() == 1
    {
        rest = r;
    }
    let slash = ['/', '\\'];
    let from = if rest.starts_with(slash) { "" } else { folder };
    let mut out = Str::<512>::new();
    for p in from.split('/').chain(rest.split(slash)) {
        match p {
            "" | "." => {}
            ".." => {
                let up = out.rfind('/').unwrap_or(0);
                out = out[..up].into();
            }
            p => {
                out.push('/');
                out.push_str(p);
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Songs on their way into the queue on `side`.
struct Into<'a> {
    shelf: &'a mut Shelf,
    side: usize,
    n: usize,
}

impl Into<'_> {
    fn add(&mut self, at: Item) {
        if let Some(to) = self.shelf.queues[self.side].get_mut(self.n) {
            *to = at;
            self.n += 1;
        }
    }
}

/// Up to [`ROWS`] songs of the library, for [`Reader::ask`].
struct Batch {
    songs: [Item; ROWS as usize],
    n: usize,
}

impl Batch {
    const fn new() -> Self {
        Self { songs: [Item::EMPTY; ROWS as usize], n: 0 }
    }
    fn add(&mut self, t: TrackRef) -> bool {
        if let Some(to) = self.songs.get_mut(self.n) {
            *to = t.into();
            self.n += 1;
        }
        true
    }
}

/// Reads the entry at this place of a folder. False if another file is there.
async fn find<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    folder: &str,
    index: u32,
    name: &str,
    entry: &mut DirEntry,
) -> Result<bool, Error<D::Error>> {
    let mut at = card.open_dir(if folder.is_empty() { "/" } else { folder }).await?;
    card.seek_dir(&mut at, index).await?;
    Ok(card.read_dir(&mut at, entry).await? && entry.index() == index && entry.name().starts_with(name))
}

impl<M: RawMutex> Reader<'_, M> {
    fn random(&self, below: u32) -> u32 {
        ((u64::from(self.chance) * u64::from(below)) >> 32) as u32
    }

    fn fill_with(&mut self, from: Source, start: u32, shuffle: bool) {
        self.fill = Some(Fill { from, n: 0, start, shuffle });
    }

    pub(crate) async fn fill_from<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        list: List,
        row: u32,
        shuffle: bool,
    ) {
        let found = self.ask(card, |store, l| {
            let (mut list, mut row) = (list, row);
            if !list.is_tracks() {
                let item = l.row(store, list, row)?;
                let Some(songs) = item.as_ref().and_then(List::tracks_of) else { return Ok((list, 0, 0)) };
                (list, row) = (songs, 0);
            }
            Ok((list, row, l.len(store, list)?))
        });
        let Some((list, row, len)) = found.await.filter(|f| f.2 > 0) else {
            return self.complain(Complaint::Empty, "");
        };
        let row = if shuffle && row == 0 { self.random(len) } else { row.min(len - 1) };
        // Of a list too long for the queue, the part around the song.
        let most = QUEUE as u32;
        let first = row.saturating_sub(most / 4).min(len.saturating_sub(most));
        self.fill_with(Source::Rows { list, next: first, end: len.min(first + most) }, row - first, shuffle);
    }

    pub(crate) fn fill_any(&mut self) {
        let Some(l) = self.library.filter(|l| l.tracks() > 0) else {
            return self.complain(Complaint::Empty, "");
        };
        let n = l.tracks().min(QUEUE as u32);
        let sample = l.sample_begin(u64::from(self.chance) << 20, n);
        self.fill_with(Source::Any(sample), self.random(n), true);
    }

    pub(crate) async fn fill_listed<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, i: usize) {
        let Some((at, folder)) = self.lists.found.get(i).copied().flatten() else { return };
        let e = &mut self.entry;
        if card.open_locator(at, e).await.is_ok()
            && let Ok(file) = card.open_entry(e)
        {
            let folder = FOLDERS.get(usize::from(folder)).copied().unwrap_or("/");
            self.fill_with(Source::Listed { file, at: 0, folder, middle: false }, 0, false);
        } else {
            self.complain(Complaint::Gone, "");
        }
    }

    pub(crate) async fn fill_file<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, alone: bool) {
        let (path, place) = self.deck.with(|f| (f.path, f.entry));
        let e = &mut self.entry;
        let there = match &place {
            None => card.stat(&path, e).await.is_ok(),
            Some((index, name)) => find(card, &path, *index, name, e).await.unwrap_or(false),
        };
        if !there || e.is_dir() {
            return self.complain(Complaint::Gone, place.as_ref().map_or(&path, |p| &p.1));
        }
        // What the player does not know is tried alone, to say so: among the
        // others another song would play in its place.
        let alone = alone || !is_audio(e.name());
        let first = e.locator();
        let folder = match place {
            None => path.rsplit_once('/').map_or("", |(f, _)| f),
            Some(_) => &path,
        };
        let folder = if folder.is_empty() { "/" } else { folder };
        if !alone && let Ok(at) = card.open_dir(folder).await {
            self.fill_with(Source::Folder { at, first }, 0, false);
        } else {
            self.shelf.queues[1 - self.side][0] = (&*e).into();
            self.fill = None;
            self.play_queue(card, 1, 0, false).await;
        }
    }

    /// One step of it. True if there was one.
    pub(crate) async fn fill<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> bool {
        let Some(mut fill) = self.fill.take() else { return false };
        let mut batch = Batch::new();
        let mut done = match &mut fill.from {
            Source::Rows { list, next, end } => {
                let (list, from, most) = (*list, *next, (*end - *next).min(ROWS));
                let read = self.ask(card, |store, l| l.queue(store, list, from, most, |t| batch.add(t))).await;
                *next += read.unwrap_or(0);
                read.unwrap_or(0) == 0 || *next >= *end
            }
            Source::Any(sample) => {
                let done = self.ask(card, |store, l| l.sample_step(store, sample, ROWS, |t| batch.add(t))).await;
                done.unwrap_or(true)
            }
            _ => false,
        };
        let entry = &mut self.entry;
        let mut into = Into { shelf: self.shelf, side: 1 - self.side, n: fill.n };
        batch.songs[..batch.n].iter().for_each(|s| into.add(*s));
        match &mut fill.from {
            Source::Folder { at, first } => {
                for _ in 0..ENTRIES {
                    let read = card.read_dir_step(at, entry).await;
                    if !matches!(read, Ok(true)) {
                        done = !matches!(read, Err(Error::Again));
                        break;
                    }
                    if entry.is_dir() || !is_audio(entry.name()) {
                        continue;
                    }
                    if entry.locator() == *first {
                        fill.start = into.n as u32;
                    }
                    into.add((&*entry).into());
                }
            }
            Source::Listed { file, at, folder, middle } => {
                file.set_position(*at);
                let read = card.read_exact_or_eof(file, &mut into.shelf.chunk[..LINE]).await.unwrap_or(0);
                let b = &into.shelf.chunk[..read];
                let end = b.iter().position(|b| *b == b'\n');
                *at += end.map_or(read, |e| e + 1) as u64;
                // Of a line that is too long, neither its beginning nor its end.
                let whole = !*middle && (end.is_some() || read < LINE);
                *middle = end.is_none();
                if whole
                    && let Some(p) = path(folder, &b[..end.unwrap_or(read)])
                    && card.stat(&p, entry).await.is_ok()
                    && !entry.is_dir()
                {
                    into.add((&*entry).into());
                }
                done = read == 0;
            }
            _ => {}
        }
        fill.n = into.n;
        if !done && fill.n < QUEUE {
            self.fill = Some(fill);
        } else if fill.n == 0 {
            self.complain(Complaint::Empty, "");
        } else {
            self.play_queue(card, fill.n, fill.start.min(fill.n as u32 - 1), fill.shuffle).await;
        }
        true
    }

    /// Looks for playlists, a few entries at a time. True if there were any
    /// left to look at.
    pub(crate) async fn find_lists<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> bool {
        let lists = &mut self.lists;
        let Some(folder) = FOLDERS.get(lists.folder).filter(|_| self.deck.with(|f| f.looked)) else { return false };
        let Some(at) = &mut lists.walk else {
            lists.walk = card.open_dir(folder).await.ok();
            lists.folder += usize::from(lists.walk.is_none());
            self.deck.with(|f| f.lists_known = lists.folder == FOLDERS.len());
            return true;
        };
        for _ in 0..ENTRIES {
            let e = &mut self.entry;
            let read = if lists.n == LISTS { Ok(false) } else { card.read_dir_step(at, e).await };
            if matches!(read, Err(Error::Again)) {
                break;
            }
            if !matches!(read, Ok(true)) {
                (lists.walk, lists.folder) = (None, lists.folder + 1);
                self.deck.with(|f| f.lists_known = lists.folder == FOLDERS.len());
                break;
            }
            let Some((name, kind)) = e.name().rsplit_once('.') else { continue };
            let known = kind.eq_ignore_ascii_case("m3u") || kind.eq_ignore_ascii_case("m3u8");
            if !known || e.is_dir() || name.is_empty() || name.starts_with('.') {
                continue;
            }
            lists.found[lists.n] = Some((e.locator(), lists.folder as u8));
            self.deck.with(|f| {
                f.lists[lists.n] = name.into();
                f.lists_len = lists.n + 1;
            });
            lists.n += 1;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_and_folders_know_the_same_files() {
        assert_eq!(hand_index::AUDIO_EXTS, hand_player::queue::AUDIO_EXTENSIONS);
    }

    #[test]
    fn paths_of_a_playlist() {
        let p = |folder, line: &[u8]| path(folder, line).map(|p| std::string::String::from(p.as_str()));
        let is = |s: &str| Some(s.into());
        assert_eq!(p("/Music", b"a/b.mp3\r"), is("/Music/a/b.mp3"));
        assert_eq!(p("/Playlists", b"..\\Music\\a.mp3"), is("/Music/a.mp3"));
        assert_eq!(p("/Music", b"\xef\xbb\xbf/x//./y.flac"), is("/x/y.flac"));
        assert_eq!(p("/", b"E:\\Music\\M\xfcll.mp3"), is("/Music/M\u{fc}ll.mp3"));
        assert_eq!(p("/", "Müll.mp3".as_bytes()), is("/Müll.mp3"));
        assert_eq!(p("/Music", b"../../../a"), is("/a"));
        for nothing in [&b"#EXTM3U"[..], b"", b"  \r", b"/", b"/.."] {
            assert_eq!(p("/Music", nothing), None);
        }
    }
}

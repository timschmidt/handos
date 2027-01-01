//! Putting a song into a playlist of the card.
//!
//! A song is known by the first cluster of its folder, and a folder does not
//! say where it lies. So the way there is looked for first, a few entries at a
//! time. The list is changed in one go: a power cut leaves it as it was, or
//! with the new song.

use embassy_sync::blocking_mutex::raw::RawMutex;
use hand_fs::{BlockDevice, DirCursor, DirEntry, Error, File, Locator, OpenMode, Volume};
use hand_library::List;
use hand_player::name_hash;
use hand_player::queue::Item;
use hand_ui::{Str, text};

use crate::Complaint;
use crate::lists::{FOLDERS, LINE, Lists};
use crate::reader::{Failure, Reader};

/// Folders within each other that are looked into.
const DEPTH: usize = 10;
/// Entries read before it gives up: in a damaged card folders may contain each
/// other.
const MOST: u32 = 400_000;
/// Entries read in one step.
const ENTRIES: usize = 8;
/// The longest path of a song that a playlist can hold, as it is read back.
const PATH: usize = 512;
/// An end that was never written, as exFAT may have it, is filled up to this
/// length only: a damaged entry can claim gigabytes.
const GAP: u64 = 64 << 10;
/// Names tried for a new list.
const NAMES: u32 = 999;

/// The song that was chosen.
pub(crate) struct Picked {
    song: Item,
    /// The artist and the title.
    title: Str<128>,
    seconds: u32,
}

/// A playlist as [`Lists`] knows it: its entry, and its folder's place.
type Place = (Locator, u8);

/// The song goes into this list, or into a new one.
pub(crate) struct Adding {
    to: Option<Place>,
    way: Way,
}

/// The way to a folder, by its first cluster. The card is gone through level by
/// level: songs lie in few folders, and the way in from the top is short.
struct Way {
    goal: u32,
    /// The place in each open folder, the root first.
    at: [DirCursor; DEPTH],
    /// The entries of the open folders below the root.
    chain: [Locator; DEPTH],
    depth: usize,
    /// So deep it looks this time, and whether there was more below.
    limit: usize,
    more: bool,
    read: u32,
}

impl Way {
    fn new<D: BlockDevice>(card: &Volume<'_, D>, goal: u32) -> Self {
        let chain = [Locator { dir: 0, index: 0 }; DEPTH];
        Self { goal, at: [card.root(); DEPTH], chain, depth: 0, limit: 0, more: false, read: 0 }
    }

    fn chain(&self) -> &[Locator] {
        &self.chain[..self.depth]
    }

    /// True when [`chain`](Self::chain) leads there; `None` to ask again.
    async fn step<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        e: &mut DirEntry,
    ) -> Result<Option<()>, Failure<D>> {
        if self.depth == 0 && self.at[0].dir_cluster() == self.goal {
            return Ok(Some(()));
        }
        for _ in 0..ENTRIES {
            self.read += 1;
            let d = self.depth;
            let there = match card.read_dir_step(&mut self.at[d], e).await {
                Ok(there) => there,
                Err(Error::Again) => break,
                Err(x @ Error::Io(_)) => return Err(x),
                // A damaged folder: the others are still good.
                Err(_) => false,
            };
            if !there {
                if d > 0 {
                    self.depth -= 1;
                } else if self.more && self.limit + 1 < DEPTH && self.read < MOST {
                    (self.limit, self.more, self.at[0]) = (self.limit + 1, false, card.root());
                } else {
                    return Err(Error::NotFound);
                }
                continue;
            }
            if !e.is_dir() {
                continue;
            }
            let found = e.first_cluster() == self.goal;
            if d == self.limit && !found {
                self.more = true;
                continue;
            }
            let Ok(inside) = card.dir_cursor(e) else { continue };
            self.chain[d] = e.locator();
            self.depth += 1;
            if found {
                return Ok(Some(()));
            }
            // There is no folder that deep: `limit` is below `DEPTH`.
            if let Some(at) = self.at.get_mut(d + 1) {
                *at = inside;
            }
        }
        if self.read < MOST { Ok(None) } else { Err(Error::NotFound) }
    }
}

/// Text on its way into a buffer; [`None`] once something did not fit.
struct Text<'b> {
    to: &'b mut [u8],
    len: Option<usize>,
}

impl<'b> Text<'b> {
    fn new(to: &'b mut [u8]) -> Self {
        Self { to, len: Some(0) }
    }

    fn put(&mut self, s: &[u8]) {
        self.len = self.len.and_then(|n| {
            self.to.get_mut(n..n + s.len())?.copy_from_slice(s);
            Some(n + s.len())
        });
    }

    fn done(self) -> Option<&'b [u8]> {
        self.len.and_then(|n| self.to.get(..n))
    }
}

/// Puts the line for the song `target` into `to`, as seen from `folder`: other
/// players understand it too, wherever the card is.
fn line(folder: &str, target: &str, to: &mut Text<'_>) {
    let inside = target.strip_prefix(folder).and_then(|t| t.strip_prefix('/')).filter(|_| folder != "/");
    let rest = target.trim_start_matches('/');
    match inside.or((folder == "/").then_some(rest)) {
        Some(t) => {
            let first = t.split('/').next().unwrap_or(t);
            // It would be taken for a remark or for a drive, or lose its space.
            if first.starts_with(['#', ' ']) || first.contains(':') {
                to.put(b"./");
            }
            to.put(t.as_bytes());
        }
        None => {
            to.put(b"../");
            to.put(rest.as_bytes());
        }
    }
    to.put(b"\n");
}

impl<M: RawMutex> Reader<'_, M> {
    /// Notes the song in a row of a list, or the one that plays: until the
    /// playlist is chosen, both may have changed.
    pub(crate) async fn pick<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, from: Option<(List, u32)>) {
        self.picked = None;
        let (song, title, artist, seconds) = match from {
            None => {
                let Some(now) = &self.now else { return };
                let song = now.track.into();
                let Some(t) = self.deck.with(|f| f.shown.map(|s| s.track)) else { return };
                (song, t.title, t.artist, t.length)
            }
            Some((list, row)) => {
                let Some(song) = self.song_at(card, list, row).await else { return };
                let l = self.line_at(card, list, row).await;
                (song, l.title, l.second.as_str().into(), l.count)
            }
        };
        let mut both: Str<128> = if artist.is_empty() { title.as_str().into() } else { text!("{artist} - {title}") };
        if both.contains(char::is_control) {
            both.clear();
        }
        self.picked = Some(Picked { song, title: both, seconds });
    }

    /// Begins to put it into playlist `to`, or into a new one.
    pub(crate) fn add_to<D: BlockDevice>(&mut self, card: &Volume<'_, D>, to: Option<usize>) {
        let to = to.map(|i| self.lists.found.get(i).copied().flatten());
        let (Some(p), false) = (&self.picked, to == Some(None)) else { return self.complain(Complaint::Gone, "") };
        if card.is_read_only() {
            return self.complain(Complaint::NotWritten, "");
        }
        self.adding = Some(Adding { to: to.flatten(), way: Way::new(card, p.song.locator().dir) });
    }

    /// One piece of it. True if there was one.
    pub(crate) async fn add_step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> bool {
        let Some(adding) = &mut self.adding else { return false };
        let way = match adding.way.step(card, &mut self.entry).await {
            Ok(None) => return true,
            Ok(Some(())) => Ok(()),
            Err(Error::Io(_)) => Err(Complaint::Card),
            Err(_) => Err(Complaint::Gone),
        };
        let (Some(adding), Some(picked)) = (self.adding.take(), self.picked.take()) else { return true };
        let mut name = Str::new();
        let done = match way {
            Ok(()) => self.add(card, &adding, &picked, &mut name).await,
            Err(why) => Err(why),
        };
        self.complain(done.err().unwrap_or(Complaint::Added), &name);
        if adding.to.is_none() {
            self.lists = Lists::new();
            self.deck.with(|f| (f.lists_len, f.lists_known) = (0, false));
        }
        true
    }

    /// Writes the song behind the list. Its name is in `name` as soon as it is
    /// known.
    async fn add<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        adding: &Adding,
        picked: &Picked,
        name: &mut Str<64>,
    ) -> Result<(), Complaint> {
        let e = &mut self.entry;
        let (path, rest) = self.shelf.chunk.split_at_mut(PATH);
        // Where the song is.
        let mut target = Text::new(path);
        for at in adding.way.chain().iter().chain([&picked.song.locator()]) {
            card.open_locator(*at, e).await.map_err(|_| Complaint::Gone)?;
            target.put(b"/");
            target.put(e.name().as_bytes());
        }
        if e.is_dir() || !picked.song.fits(name_hash(e.name())) {
            return Err(Complaint::Gone);
        }
        let target = target.done().and_then(|t| core::str::from_utf8(t).ok());
        let target = target.filter(|t| !t.contains(char::is_control)).ok_or(Complaint::NotWritten)?;
        // Where the list is.
        let folder = adding.to.map_or(FOLDERS[0], |(_, f)| FOLDERS.get(usize::from(f)).copied().unwrap_or("/"));
        let mut file = match adding.to {
            Some((at, _)) => {
                card.open_locator(at, e).await.map_err(|_| Complaint::Gone)?;
                let whole = e.name();
                *name = whole.rsplit_once('.').map_or(whole, |(n, _)| n).into();
                let path: Str<PATH> = text!("{}/{}", folder.trim_end_matches('/'), e.name());
                card.open(&path, OpenMode::ReadWrite).await
            }
            None => new_list(card, e, name).await,
        }
        .map_err(|_| Complaint::NotWritten)?;
        // What is written.
        let mut last = *b"\n";
        if file.size() - file.valid_length() > GAP {
            return Err(Complaint::NotWritten);
        }
        if file.size() > 0 {
            file.set_position(file.size() - 1);
            card.read(&mut file, &mut last).await.map_err(|_| Complaint::Card)?;
        }
        let mut b = Text::new(rest);
        if file.size() == 0 {
            b.put(b"#EXTM3U\n");
        } else if !matches!(last, [b'\n' | b'\r']) {
            b.put(b"\n");
        }
        if !picked.title.is_empty() {
            // Less than nothing is how such lists say "unknown".
            let seconds = if picked.seconds == 0 { -1 } else { i64::from(picked.seconds) };
            let info: Str<160> = text!("#EXTINF:{seconds},{}\n", picked.title);
            b.put(info.as_bytes());
        }
        line(folder, target, &mut b);
        let b = b.done().ok_or(Complaint::NotWritten)?;
        file.set_position(file.size());
        // The data goes to the card before the entry says how long the list is.
        let written = match card.write(&mut file, b).await {
            Ok(_) => card.flush_file(&mut file).await,
            Err(x) => Err(x),
        };
        written.map_err(|_| Complaint::NotWritten)
    }
}

/// An empty list with a name that is not taken.
async fn new_list<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    e: &mut DirEntry,
    name: &mut Str<64>,
) -> Result<File, Failure<D>> {
    let folder = FOLDERS[0];
    match card.create_dir(folder).await {
        Ok(()) | Err(Error::AlreadyExists) => {}
        Err(x) => return Err(x),
    }
    for n in 1..=NAMES {
        *name = text!("Playlist {n}");
        let path: Str<64> = text!("{folder}/{name}.m3u8");
        match card.stat(&path, e).await {
            Ok(()) => {}
            Err(Error::NotFound) => return card.open(&path, OpenMode::CreateNew).await,
            Err(x) => return Err(x),
        }
    }
    Err(Error::AlreadyExists)
}

// What is written here is read by `lists`.
const _: () = assert!(PATH + 4 < LINE);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lists::path;

    #[test]
    fn a_line_is_read_back() {
        let songs = ["/a.mp3", "/Music/a.mp3", "/Music/#1 Hits/a.mp3", "/Music/ b/c.mp3", "/#1.mp3", "/Musicals/ö.ogg"];
        let more = ["/Playlists/a.mp3", "/Playlists/#x.mp3", "/a: b/c.mp3", "/E: x.mp3", "/Music/E:/c.mp3"];
        for (folder, song) in FOLDERS.iter().flat_map(|f| songs.iter().chain(&more).map(move |s| (f, s))) {
            let mut b = [0; 200];
            let mut t = Text::new(&mut b);
            line(folder, song, &mut t);
            let t = t.done().unwrap();
            let (text, end) = t.split_at(t.len() - 1);
            assert_eq!(end, b"\n");
            assert_eq!(path(folder, text).as_deref(), Some(*song), "{folder}: {}", text.escape_ascii());
        }
        let (mut b, mut short) = ([0; 200], [0; 5]);
        let mut t = Text::new(&mut b);
        line("/Music", "/Music/Ann/a.mp3", &mut t);
        assert_eq!(t.done(), Some(&b"Ann/a.mp3\n"[..]));
        let mut t = Text::new(&mut short);
        line("/Music", "/Music/Ann/a.mp3", &mut t);
        assert_eq!(t.done(), None);
    }
}

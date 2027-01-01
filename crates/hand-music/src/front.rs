//! What the screens and the reader leave for each other.

use hand_apps::services::Track;
use hand_library::List;
use hand_player::Repeat;
use hand_ui::Str;

use crate::Complaint;
use crate::words::Words;

/// Rows of a list that lie ready, around the one last asked for.
pub const ROWS: usize = 24;
/// Playlists that are found on a card.
pub const LISTS: usize = 32;
const PRESSES: usize = 8;

/// Something pressed, for the reader.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Press {
    Play,
    Pause,
    Next,
    Previous,
    /// To this second of this song, unless another one has begun since.
    Seek(u32, u32),
    /// To a place in the queue, from 0.
    Jump(u32),
    Repeat(Repeat),
    Shuffle(bool),
    /// A list with songs, from this row on.
    PlayList(List, u32, bool),
    PlayAll,
    PlayListed(usize),
    /// The file in [`Front::path`]; alone, or with those beside it.
    PlayFile(bool),
    /// A row of a list with songs: behind the present song, or at the end.
    Add(List, u32, bool),
    /// Notes the song in this row of a list, or the one that plays.
    Pick(Option<(List, u32)>),
    /// Puts it into this playlist, or into a new one.
    AddTo(Option<usize>),
    Remove(u32),
    /// Towards the beginning, or the end.
    Move(u32, bool),
    /// Stop after so many milliseconds of playing; 0: do not.
    Sleep(u32),
    Scan(bool),
}

/// A row of a library list.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Line {
    pub title: Str<64>,
    /// Of an album or a song the artist.
    pub second: Str<48>,
    /// Songs in it; of a song its seconds.
    pub count: u32,
    /// The list that opens from it: albums of an artist, songs of an album.
    /// `None` for songs.
    pub opens: Option<List>,
}

/// How far the library is.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Scan {
    #[default]
    Idle,
    /// Going over the card; so many songs so far.
    Looking(u32),
    /// Putting them in order, in percent.
    Sorting(u8),
    /// Stopped by the user; it goes on from there.
    Stopped,
    /// The library cannot be written.
    Failed,
}

/// Something that went wrong, with the song or list it was about.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Trouble {
    pub what: Complaint,
    pub name: Str<64>,
}

/// Rows `first..` of a list, as far as they are loaded.
pub(crate) struct Window<T> {
    first: u32,
    rows: [Option<T>; ROWS],
    want: u32,
}

impl<T: Copy> Window<T> {
    const fn new() -> Self {
        Self { first: 0, rows: [None; ROWS], want: 0 }
    }

    pub fn clear(&mut self) {
        self.rows.fill_with(|| None);
    }

    fn reset(&mut self) {
        (self.first, self.want) = (0, 0);
        self.clear();
    }

    /// Row `i`; if it is missing it is the next to be loaded.
    pub fn get(&mut self, i: u32) -> Option<T> {
        let row = i.checked_sub(self.first).and_then(|k| *self.rows.get(k as usize)?);
        if row.is_none() {
            self.want = i;
        }
        row
    }

    /// The row to load next, in a list of `len`.
    pub fn missing(&mut self, len: u32) -> Option<u32> {
        let end = self.first + ROWS as u32;
        if len == 0 {
            return None;
        }
        self.want = self.want.min(len - 1);
        if !(self.first..end).contains(&self.want) {
            // A screen shows up to twelve; some more to each side of them.
            let to = self.want.saturating_sub(ROWS as u32 / 3);
            let mut rows = [None; ROWS];
            for (i, r) in rows.iter_mut().enumerate() {
                let old = (to + i as u32).checked_sub(self.first);
                *r = old.and_then(|k| *self.rows.get(k as usize)?);
            }
            (self.first, self.rows) = (to, rows);
        }
        let n = (len - self.first).min(ROWS as u32);
        let from = self.want - self.first;
        (from..n).chain(0..from).find(|k| self.rows[*k as usize].is_none()).map(|k| self.first + k)
    }

    pub fn set(&mut self, i: u32, row: T) {
        if let Some(r) = i.checked_sub(self.first).and_then(|k| self.rows.get_mut(k as usize)) {
            *r = Some(row);
        }
    }
}

/// The song on the screen.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Shown {
    pub song: u32,
    pub track: Track,
}

pub(crate) struct Front {
    presses: [Option<Press>; PRESSES],
    pub path: Str<256>,
    /// The file in the folder `path`: its place, and its name or the start of
    /// it.
    pub entry: Option<(u32, Str<64>)>,
    /// The time for the library, as the file system writes it.
    pub stamp: u32,
    pub shown: Option<Shown>,
    pub repeat: Repeat,
    pub shuffle: bool,
    pub len: u32,
    pub queue: Window<Str<64>>,
    /// The list that is looked at, and its length once known.
    pub list: List,
    pub list_len: Option<u32>,
    pub lines: Window<Line>,
    /// The artist and the album whose lists were opened last.
    names: [(List, Str<64>); 2],
    /// Songs, artists, albums and genres in the library, if there is one.
    pub counts: Option<[u32; 4]>,
    pub scan: Scan,
    pub lists: [Str<48>; LISTS],
    pub lists_len: usize,
    /// All playlists were found.
    pub lists_known: bool,
    pub trouble: Option<Trouble>,
    pub card: bool,
    /// Somebody looked at the library since the card is there.
    pub looked: bool,
    pub words: Words,
}

impl Front {
    pub const fn new() -> Self {
        Self {
            presses: [None; PRESSES],
            path: Str::new(),
            entry: None,
            stamp: 0,
            shown: None,
            repeat: Repeat::Off,
            shuffle: false,
            len: 0,
            queue: Window::new(),
            list: List::Albums,
            list_len: None,
            lines: Window::new(),
            names: [(List::Albums, Str::new()); 2],
            counts: None,
            scan: Scan::Idle,
            lists: [Str::new(); LISTS],
            lists_len: 0,
            lists_known: false,
            trouble: None,
            card: false,
            looked: false,
            words: Words::new(),
        }
    }

    /// Forgets all but the trouble and the time. Piece by piece: a whole new one would take
    /// 8 KB of stack.
    pub fn clear(&mut self, card: bool) {
        self.presses = [None; PRESSES];
        (self.path, self.entry) = (Str::new(), None);
        (self.shown, self.repeat, self.shuffle, self.len) = (None, Repeat::Off, false, 0);
        (self.list, self.list_len, self.counts, self.scan) = (List::Albums, None, None, Scan::Idle);
        (self.lists_len, self.lists_known, self.card, self.looked) = (0, false, card, false);
        self.names = [(List::Albums, Str::new()); 2];
        self.words.clear();
        self.queue.reset();
        self.lines.reset();
    }

    /// Notes a press. Of several jumps within a song only the last counts, as
    /// a finger on the bar makes many.
    pub fn press(&mut self, p: Press) {
        let last = self.presses.iter_mut().rev().find(|x| x.is_some());
        if let (Some(Some(l @ Press::Seek(..))), Press::Seek(..)) = (last, p) {
            *l = p;
        } else if let Some(free) = self.presses.iter_mut().find(|x| x.is_none()) {
            *free = Some(p);
        }
    }

    pub fn take_press(&mut self) -> Option<Press> {
        let first = self.presses[0].take();
        self.presses.rotate_left(1);
        first
    }

    pub fn no_presses(&self) -> bool {
        self.presses[0].is_none()
    }

    /// Looks at another list.
    pub fn turn_to(&mut self, list: List) {
        self.looked = true;
        if self.list != list {
            // It was opened from one of the rows, which are gone now.
            let from = self.lines.rows.iter().flatten().find(|l| l.opens == Some(list));
            if let Some(l) = from {
                self.names[usize::from(matches!(list, List::AlbumTracks(_)))] = (list, l.title);
            }
            (self.list, self.list_len) = (list, None);
            self.lines = Window::new();
        }
    }

    /// The name of the artist or album that such a list belongs to.
    pub fn name(&self, list: List) -> Str<64> {
        self.names.iter().find(|n| n.0 == list).map_or(Str::new(), |n| n.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_follows_what_is_asked_for() {
        let mut w = Window::new();
        for want in [0u32, 5, 30, 25, 999, 990, 3, 500] {
            w.get(want);
            let mut first = None;
            while let Some(i) = w.missing(1000) {
                first.get_or_insert(i);
                w.set(i, i * 2);
            }
            assert!(first.is_none_or(|f| f == want), "{want}: {first:?}");
            assert_eq!(w.get(want), Some(want * 2));
            for i in want.saturating_sub(3)..(want + 12).min(1000) {
                assert_eq!(w.get(i), Some(i * 2), "{i} near {want}");
            }
        }
        assert_eq!((w.missing(0), w.missing(1)), (None, Some(0)));
    }

    #[test]
    fn many_jumps_are_one() {
        let mut f = Front::new();
        f.press(Press::Next);
        (0..50).for_each(|i| f.press(Press::Seek(1, i)));
        f.press(Press::Play);
        let got = [f.take_press(), f.take_press(), f.take_press(), f.take_press()];
        assert_eq!(got, [Some(Press::Next), Some(Press::Seek(1, 49)), Some(Press::Play), None]);
        (0..50).for_each(|_| f.press(Press::Next));
        assert_eq!(core::iter::from_fn(|| f.take_press()).count(), PRESSES);
    }
}

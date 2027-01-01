//! The half that the screens see.

use embassy_sync::blocking_mutex::raw::RawMutex;
use hand_apps::services::{self, Again, Collection, Lyrics, MusicFault, Player, PlayerKey, ShelfRow, Track};
use hand_fs::DateTime;
use hand_library::List;
use hand_player::Repeat;
use hand_ui::Str;

use crate::Deck;
use crate::front::{LISTS, Line, Press, Scan, Trouble};
use crate::words::Kind;

/// Music for the screens: [`Player`], and beyond it what they have no place
/// for: the queue's order, playing next, and a timer to fall asleep. Nothing here waits; what is pressed is done by the
/// [`Reader`](crate::Reader) at its next step, but pause and volume act at
/// once.
pub struct Music<'d, M: RawMutex> {
    deck: &'d Deck<'d, M>,
}

impl<'d, M: RawMutex> Music<'d, M> {
    pub(crate) fn new(deck: &'d Deck<'d, M>) -> Self {
        Self { deck }
    }

    fn press(&self, p: Press) {
        self.deck.with(|f| f.press(p));
        self.deck.card_wake.signal(());
    }

    /// Plays what is pressed next, though it was paused.
    fn press_and_play(&self, p: Press) {
        if self.deck.is_lent() {
            self.deck.with(|f| f.trouble = Some(Trouble { what: MusicFault::Records, name: Str::new() }));
            return;
        }
        self.deck.sound.set_play(true);
        self.press(p);
    }

    /// 0 to 100.
    pub fn set_volume(&mut self, volume: u8) {
        self.deck.sound.set_volume(volume);
    }

    pub fn play(&mut self) {
        if !self.deck.is_lent() {
            self.deck.with(|f| f.shown.as_mut().map(|s| s.track.paused = false));
        }
        self.press_and_play(Press::Play);
    }

    pub fn pause(&mut self) {
        self.deck.with(|f| f.shown.as_mut().map(|s| s.track.paused = true));
        self.deck.sound.set_play(false);
        self.press(Press::Pause);
    }

    /// How fast songs go, in percent of their own speed.
    #[must_use]
    pub fn speed(&self) -> u16 {
        self.deck.sound.speed()
    }

    /// From 50 to 200 percent, with the pitch kept; the song that plays goes on
    /// where it is.
    pub fn set_speed(&mut self, percent: u16) {
        self.deck.sound.set_speed(percent);
        self.deck.card_wake.signal(());
    }

    /// Pauses after so many minutes of playing; 0 calls that off.
    pub fn sleep_after(&mut self, minutes: u32) {
        self.press(Press::Sleep(minutes.saturating_mul(60_000)));
    }

    #[must_use]
    pub fn shuffled(&self) -> bool {
        self.deck.with(|f| f.shuffle)
    }

    pub fn set_shuffle(&mut self, on: bool) {
        self.press(Press::Shuffle(on));
    }

    #[must_use]
    pub fn repeat(&self) -> Repeat {
        self.deck.with(|f| f.repeat)
    }

    pub fn set_repeat(&mut self, r: Repeat) {
        self.press(Press::Repeat(r));
    }

    /// How often sound ran out in the middle of a song, for diagnosis.
    #[must_use]
    pub fn starved(&self) -> u32 {
        self.deck.sound.starved()
    }

    #[must_use]
    pub fn has_card(&self) -> bool {
        self.deck.with(|f| f.card)
    }

    /// The owner's time, for what the library remembers of the files.
    pub fn set_time(&mut self, t: DateTime) {
        self.deck.with(|f| f.stamp = hand_index::mtime_of(&t));
    }

    /// What went wrong since this was last asked, for a message.
    pub fn take_trouble(&mut self) -> Option<Trouble> {
        self.deck.with(|f| f.trouble.take())
    }

    // -------------------------------------------------------- the library

    /// Songs, artists, albums and genres; `None` without a library.
    #[must_use]
    pub fn counts(&self) -> Option<[u32; 4]> {
        self.deck.with(|f| f.counts)
    }

    #[must_use]
    pub fn scan(&self) -> Scan {
        self.deck.with(|f| f.scan)
    }

    /// Goes over the card for what has changed, or stops doing so. The first
    /// look at any list begins with that by itself.
    pub fn set_scan(&mut self, on: bool) {
        self.press(Press::Scan(on));
    }

    /// Rows of a list; `None` while that is not known. The list asked for last
    /// is the one that is kept ready.
    #[must_use]
    pub fn count(&self, list: List) -> Option<usize> {
        let (len, wake) = self.deck.with(|f| {
            f.turn_to(list);
            (f.list_len, f.list_len.is_none())
        });
        if wake {
            self.deck.card_wake.signal(());
        }
        len.map(|n| n as usize)
    }

    /// `None` while the row is not loaded; it will be soon.
    #[must_use]
    pub fn line(&self, list: List, i: usize) -> Option<Line> {
        let line = self.deck.with(|f| {
            f.turn_to(list);
            f.lines.get(i as u32)
        });
        if line.is_none() {
            self.deck.card_wake.signal(());
        }
        line
    }

    /// Plays a list from row `i` on: its songs, or those of all its artists or
    /// albums' songs that the row stands for ([`List::tracks_of`]).
    pub fn play_list(&mut self, list: List, i: usize, shuffle: bool) {
        self.press_and_play(Press::PlayList(list, i as u32, shuffle));
    }

    /// Any songs of the library, in any order.
    pub fn shuffle_all(&mut self) {
        self.press_and_play(Press::PlayAll);
    }

    // ------------------------------------------------ playlists and files

    #[must_use]
    pub fn playlists(&self) -> usize {
        self.deck.with(|f| {
            f.looked = true;
            f.lists_len
        })
    }

    #[must_use]
    pub fn playlist(&self, i: usize) -> Option<Str<48>> {
        self.deck.with(|f| f.lists[..f.lists_len.min(LISTS)].get(i).copied())
    }

    pub fn play_playlist(&mut self, i: usize) {
        self.press_and_play(Press::PlayListed(i));
    }

    /// Plays a file: `alone`, as for a recording, or with the sound files that
    /// follow it in its folder. False if the path is too long.
    pub fn play_path(&mut self, path: &str, alone: bool) -> bool {
        self.play_in(path, None, alone)
    }

    /// The same by the file's place in its folder. `name`, or the start of it,
    /// must be there still: the card may have changed since it was read.
    pub fn play_entry(&mut self, folder: &str, index: u32, name: &str, alone: bool) -> bool {
        self.play_in(folder, Some((index, name.into())), alone)
    }

    fn play_in(&mut self, path: &str, entry: Option<(u32, Str<64>)>, alone: bool) -> bool {
        let fits = self.deck.with(|f| {
            (f.path, f.entry) = (path.into(), entry);
            f.path == path
        });
        if fits {
            self.press_and_play(Press::PlayFile(alone));
        }
        fits
    }

    /// Notes the song in row `i` of a list, or the one that plays, for
    /// [`add_to_playlist`](Player::add_to_playlist).
    pub fn pick(&mut self, from: Option<(List, usize)>) {
        self.press(Press::Pick(from.map(|(l, i)| (l, i as u32))));
    }

    // ---------------------------------------------------------- the queue

    /// Puts the song in row `i` behind the present one, or behind all.
    pub fn add(&mut self, list: List, i: usize, next: bool) {
        self.press(Press::Add(list, i as u32, next));
    }

    /// Only what comes after the present song can be taken out or moved.
    pub fn remove_queued(&mut self, i: usize) {
        self.press(Press::Remove(i as u32));
    }

    pub fn move_queued(&mut self, i: usize, up: bool) {
        self.press(Press::Move(i as u32, up));
    }
}

impl<M: RawMutex> Player for Music<'_, M> {
    fn track(&self) -> Option<Track> {
        let heard = self.deck.sound.heard();
        self.deck.with(|f| {
            let shown = f.shown?;
            let mut t = shown.track;
            if let Some((start, frame)) = heard
                && start.song == shown.song
            {
                t.at = (frame / u64::from(start.rate.max(1))) as u32;
                if t.length > 0 {
                    t.at = t.at.min(t.length);
                }
            }
            t.again = match f.repeat {
                Repeat::Off => Again::Off,
                Repeat::All => Again::All,
                Repeat::One => Again::One,
            };
            Some(t)
        })
    }

    fn player_key(&mut self, k: PlayerKey) {
        match k {
            PlayerKey::Toggle => match self.deck.with(|f| f.shown.map(|s| s.track.paused)) {
                Some(true) => self.play(),
                Some(false) => self.pause(),
                None => {}
            },
            PlayerKey::Previous => self.press(Press::Previous),
            PlayerKey::Next => self.press(Press::Next),
            PlayerKey::Seek(s) => {
                if let Some(song) = self.deck.with(|f| f.shown.map(|s| s.song)) {
                    self.press(Press::Seek(song, s));
                }
            }
            PlayerKey::Repeat => {
                self.set_repeat(match self.repeat() {
                    Repeat::Off => Repeat::All,
                    Repeat::All => Repeat::One,
                    Repeat::One => Repeat::Off,
                });
            }
        }
    }

    fn queued(&self, i: usize) -> Option<Str<64>> {
        let name = self.deck.with(|f| f.queue.get(i as u32));
        if name.is_none() {
            self.deck.card_wake.signal(());
        }
        name
    }

    fn play_queued(&mut self, i: usize) {
        self.press_and_play(Press::Jump(i as u32));
    }

    fn shuffled(&self) -> bool {
        self.shuffled()
    }

    fn set_shuffle(&mut self, on: bool) {
        self.set_shuffle(on);
    }

    fn speed(&self) -> u16 {
        self.speed()
    }

    fn set_speed(&mut self, percent: u16) {
        self.set_speed(percent);
    }

    fn collection(&self) -> Collection {
        match self.scan() {
            _ if !self.has_card() => Collection::NoCard,
            Scan::Idle => Collection::Ready,
            Scan::Looking(n) => Collection::Looking(n),
            Scan::Sorting(percent) => Collection::Sorting(percent),
            Scan::Stopped => Collection::Stopped,
            Scan::Failed => Collection::Failed,
        }
    }

    fn find_music(&mut self, on: bool) {
        self.set_scan(on);
    }

    fn shelf(&self, s: services::Shelf) -> Option<usize> {
        let Some(list) = list(s) else {
            let n = self.playlists();
            return self.deck.with(|f| f.lists_known || n > 0).then_some(n);
        };
        self.count(list)
    }

    fn shelf_row(&self, s: services::Shelf, i: usize) -> Option<ShelfRow> {
        let Some(list) = list(s) else {
            return self.playlist(i).map(|name| ShelfRow { title: name.as_str().into(), ..ShelfRow::default() });
        };
        let l = self.line(list, i)?;
        let opens = l.opens.and_then(|o| match o {
            List::ArtistAlbums(a) => Some(services::Shelf::AlbumsOf(a)),
            List::AlbumTracks(a) => Some(services::Shelf::SongsOf(a)),
            _ => None,
        });
        Some(ShelfRow { title: l.title, second: l.second, count: l.count, opens })
    }

    fn shelf_name(&self, s: services::Shelf) -> Str<64> {
        list(s).map_or(Str::new(), |l| self.deck.with(|f| f.name(l)))
    }

    fn play_shelf(&mut self, s: services::Shelf, i: usize, shuffle: bool) {
        match list(s) {
            Some(l) => self.play_list(l, i, shuffle),
            None => self.play_playlist(i),
        }
    }

    fn pick_song(&mut self, from: Option<(services::Shelf, usize)>) {
        self.pick(from.and_then(|(s, i)| Some((list(s)?, i))));
    }

    fn add_to_playlist(&mut self, i: Option<usize>) {
        self.press(Press::AddTo(i));
    }

    fn lyrics(&self) -> Lyrics {
        let heard = self.deck.heard_ms();
        let (lyrics, wake) = self.deck.with(|f| {
            let Some(shown) = f.shown else { return (Lyrics::None, false) };
            let wake = f.words.look(shown.song);
            let lines = f.words.count();
            let lyrics = match f.words.kind {
                Kind::Looking => Lyrics::Looking,
                Kind::None => Lyrics::None,
                Kind::Timed { next, before } => {
                    let heard = heard.filter(|h| h.0 == shown.song).map(|h| h.1);
                    Lyrics::Timed { at: heard.unwrap_or(shown.track.at.saturating_mul(1000)), lines, next, before }
                }
                Kind::Plain { first, of } => Lyrics::Plain { first, lines, of },
            };
            (lyrics, wake)
        });
        if wake {
            self.deck.card_wake.signal(());
        }
        lyrics
    }

    fn lyric(&self, i: usize) -> Option<(u32, Str<128>)> {
        self.deck.with(|f| f.words.line(i).map(|(t, s)| (t, s.into())))
    }

    fn turn_lyrics(&mut self, from: u32) {
        self.deck.with(|f| f.words.turn(from));
        self.deck.card_wake.signal(());
    }

    /// Which file that is, only the system knows: it calls
    /// [`play_path`](Music::play_path).
    fn play_file(&mut self, _: usize) -> bool {
        false
    }

    fn music_trouble(&mut self) -> Option<(MusicFault, Str<48>)> {
        self.take_trouble().map(|t| (t.what, t.name.as_str().into()))
    }
}

/// The library's list behind a shelf; `None` for the playlists.
fn list(s: services::Shelf) -> Option<List> {
    use services::Shelf;
    Some(match s {
        Shelf::Albums => List::Albums,
        Shelf::Artists => List::Artists,
        Shelf::Songs => List::Songs,
        Shelf::AlbumsOf(i) => List::ArtistAlbums(i),
        Shelf::SongsOf(i) => List::AlbumTracks(i),
        Shelf::Playlists => return None,
    })
}

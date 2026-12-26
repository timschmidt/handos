//! The half that the screens see.

use embassy_sync::blocking_mutex::raw::RawMutex;
use hand_apps::services::{Album, Player, PlayerKey, Track};
use hand_library::List;
use hand_player::Repeat;
use hand_ui::Str;

use crate::Deck;
use crate::front::{LISTS, Line, Press, Scan, Trouble};

/// Music for the screens: [`Player`], and beyond it what that has no words
/// for yet. Nothing here waits; what is pressed is done by the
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
        self.deck.sound.set_play(true);
        self.press(p);
    }

    /// 0 to 100.
    pub fn set_volume(&mut self, volume: u8) {
        self.deck.sound.set_volume(volume);
    }

    pub fn play(&mut self) {
        self.deck.with(|f| f.shown.as_mut().map(|s| s.track.paused = false));
        self.press_and_play(Press::Play);
    }

    pub fn pause(&mut self) {
        self.deck.with(|f| f.shown.as_mut().map(|s| s.track.paused = true));
        self.deck.sound.set_play(false);
        self.press(Press::Pause);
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
    pub fn play_file(&mut self, path: &str, alone: bool) -> bool {
        let fits = self.deck.with(|f| {
            f.path = path.into();
            f.path == path
        });
        if fits {
            self.press_and_play(Press::PlayFile(alone));
        }
        fits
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
            t.repeat = f.repeat != Repeat::Off;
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
                let on = self.repeat() != Repeat::Off;
                self.set_repeat(if on { Repeat::Off } else { Repeat::All });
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

    fn albums(&self) -> usize {
        self.deck.with(|f| {
            f.turn_to(List::Albums);
            f.counts.map_or(0, |c| c[2] as usize)
        })
    }

    fn album(&self, i: usize) -> Option<Album> {
        let l = self.line(List::Albums, i)?;
        Some(Album { title: l.title.as_str().into(), artist: l.second, tracks: l.count.min(65_535) as u16 })
    }

    fn play_album(&mut self, i: usize, shuffle: bool) {
        self.play_list(List::Albums, i, shuffle);
    }
}

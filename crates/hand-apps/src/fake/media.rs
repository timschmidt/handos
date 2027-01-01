//! Music, recordings, books and pictures.

use super::Fake;
use super::tools::wave;
use crate::services::*;
use hand_ui::Str;
use hand_ui::font::{Faces, LITERATA};

const TODAY: Day = 20_811;

pub struct Media {
    pub track: Option<Track>,
    pub recording: Option<Recording>,
    marks: [(u32, &'static str); 2],
    pub book: usize,
    pub page: i32,
    bookmarks: [Option<i32>; 4],
    dropped: Option<i32>,
    /// Looked for in the open book.
    words: Str<32>,
    trashed: Option<usize>,
    take_gone: Option<usize>,
    /// The one on the lock page.
    pub on_lock: Option<(usize, Look)>,
    pub collection: Collection,
    pub trouble: Option<(MusicFault, &'static str)>,
    shuffled: bool,
    speed: u16,
    /// For a licence text.
    room: hand_about::Room,
}

const ALBUMS: [(&str, &str, u16); 5] = [
    ("Lowlands", "The Paper Lanterns", 11),
    ("Night Ferry", "Ida Holm", 9),
    ("Peat and Salt", "The Paper Lanterns", 12),
    ("Radio Plays", "Various", 24),
    ("Small Hours", "Trio Vesper", 8),
];
const SONGS: [&str; 11] = [
    "Harbour Light",
    "Reeds",
    "Slow Weather",
    "The Long Pier",
    "Salt Road",
    "Lantern Walk",
    "Heron",
    "Low Water",
    "Bells over Fog",
    "Ferry Song",
    "Home by Ten",
];
/// Their lengths in seconds.
const LENGTHS: [u32; 11] = [192, 178, 255, 302, 217, 281, 140, 368, 229, 185, 266];
/// The songs by name, as the library sorts them.
const BY_NAME: [usize; 11] = [8, 9, 0, 6, 10, 5, 3, 7, 1, 4, 2];
const ARTISTS: [(&str, u32); 4] = [("Ida Holm", 9), ("The Paper Lanterns", 23), ("Trio Vesper", 8), ("Various", 24)];
const PLAYLISTS: [&str; 3] = ["Evening", "Long drives", "Rain"];
const TAKES: [(&str, u32, u16, &str, i32); 3] = [
    ("Gate antenna", 72, 0, "Antenna lengths", 23),
    ("Tide table reading", 843, 3, "", 19),
    ("Choir, second half", 2900, 5, "", 7),
];
const BOOKS: [(&str, &str, Option<u8>); 4] = [
    ("The Glass Ferry", "I. Marrow", Some(31)),
    ("Knots for Cold Hands", "P. Oduya", Some(72)),
    ("A Field Guide to Fog", "S. Lindqvist", Some(8)),
    ("The Peat Atlas", "Several hands", None),
];
const PICTURES: [&str; 14] = [
    "ridge.jpg",
    "hut.jpg",
    "pier.jpg",
    "gate.jpg",
    "fog.jpg",
    "map.png",
    "boat.jpg",
    "snow.jpg",
    "tide.png",
    "rope.jpg",
    "mast.jpg",
    "bell.jpg",
    "reeds.jpg",
    "lamp.png",
];
/// The text of a page.
const PAGE: &str = "Nobody in Orrin owned a clock that agreed with another, so the town kept time by the ferry. When \
    its bell came over the water the bakers opened and the school shut, and if there was fog, the day simply waited. \
    Ida had the only tide table. She had ruled it herself, in pencil, on the back of a chart of some other sea.";

/// Of the third song, with their seconds.
const LYRICS: [(u32, &str); 11] = [
    (76, "The barges wait on the slack of the tide"),
    (81, "And nobody asks for the hour"),
    (86, ""),
    (90, "Slow weather, come over the hill"),
    (95, "Slow weather, lie down on the mill"),
    (101, "There is bread in the oven and oil in the lamp"),
    (107, "And the boat can stay where it will"),
    (112, ""),
    (117, "My father could tell by the smoke"),
    (122, "Which way the morning would turn"),
    (127, "I only know how the kettle sounds"),
];

impl Media {
    /// The text of a sample app.
    pub(super) fn unpack(&mut self, s: &hand_samples::Sample) -> Option<&str> {
        self.room.forget();
        s.text(self.room.bytes())
    }

    pub fn new() -> Self {
        Self {
            track: None,
            recording: None,
            marks: [(130, "Gas bottle is new"), (224, "Key is with the warden")],
            book: 0,
            bookmarks: [None; 4],
            dropped: None,
            words: Str::new(),
            page: 62,
            trashed: None,
            take_gone: None,
            on_lock: None,
            collection: Collection::Ready,
            trouble: None,
            shuffled: false,
            speed: 100,
            room: hand_about::Room::new(),
        }
    }

    /// Track 3 of the first album, at 1:34.
    pub fn play(&mut self) {
        self.track = Some(Track {
            title: SONGS[2].into(),
            artist: ALBUMS[0].1.into(),
            album: ALBUMS[0].0.into(),
            format: "FLAC".into(),
            place: 3,
            of: 11,
            at: 94,
            length: 255,
            paused: false,
            again: Again::Off,
        });
    }

    pub fn record(&mut self) {
        let mut levels = [0; LEVELS];
        for (i, l) in levels.iter_mut().enumerate() {
            let i = i as i32;
            *l = (6 + wave(i, 14, 30) + wave(i * 5, 9, 14)) as u8;
        }
        let (name, format) = ("Hut meeting 24 Dec".into(), "FLAC 16 kHz".into());
        let file = "REC-20261224-104100.flac".into();
        self.recording = Some(Recording { name, file, format, seconds: 258, paused: false, levels, marks: 2 });
    }
}

impl Player for Fake {
    fn track(&self) -> Option<Track> {
        self.media.track
    }
    fn player_key(&mut self, k: PlayerKey) {
        let Some(t) = &mut self.media.track else { return };
        match k {
            PlayerKey::Previous => (t.place, t.at) = (t.place.max(2) - 1, 0),
            PlayerKey::Next => (t.place, t.at) = ((t.place + 1).min(t.of), 0),
            PlayerKey::Toggle => t.paused = !t.paused,
            PlayerKey::Repeat => {
                t.again = match t.again {
                    Again::Off => Again::All,
                    Again::All => Again::One,
                    Again::One => Again::Off,
                }
            }
            PlayerKey::Seek(s) => t.at = s.min(t.length),
        }
        t.title = SONGS[usize::from(t.place - 1).min(SONGS.len() - 1)].into();
    }
    fn queued(&self, i: usize) -> Option<Str<64>> {
        self.media.track.and(SONGS.get(i)).map(|s| (*s).into())
    }
    fn play_queued(&mut self, i: usize) {
        if let Some(t) = &mut self.media.track {
            t.place = i as u16 + 2;
        }
        self.player_key(PlayerKey::Previous);
    }
    fn shuffled(&self) -> bool {
        self.media.shuffled
    }
    fn set_shuffle(&mut self, on: bool) {
        self.media.shuffled = on;
    }
    fn speed(&self) -> u16 {
        self.media.speed
    }
    fn set_speed(&mut self, percent: u16) {
        self.media.speed = percent;
    }
    fn collection(&self) -> Collection {
        if self.card { self.media.collection } else { Collection::NoCard }
    }
    fn find_music(&mut self, on: bool) {
        self.media.collection = if on { Collection::Looking(214) } else { Collection::Stopped };
    }
    fn shelf(&self, s: Shelf) -> Option<usize> {
        if s == Shelf::Playlists {
            return Some(PLAYLISTS.len());
        }
        (self.collection() == Collection::Ready).then(|| match s {
            Shelf::Artists => ARTISTS.len(),
            Shelf::AlbumsOf(a) => ALBUMS.iter().filter(|b| Some(b.1) == ARTISTS.get(a as usize).map(|a| a.0)).count(),
            Shelf::SongsOf(a) => ALBUMS.get(a as usize).map_or(0, |a| a.2.min(11).into()),
            Shelf::Songs => SONGS.len(),
            _ => ALBUMS.len(),
        })
    }
    fn shelf_row(&self, s: Shelf, i: usize) -> Option<ShelfRow> {
        self.shelf(s).filter(|n| i < *n)?;
        let row = |title: &str, second: &str, count, opens| {
            Some(ShelfRow { title: title.into(), second: second.into(), count, opens })
        };
        let album = |n: usize| ALBUMS.get(n).and_then(|a| row(a.0, a.1, a.2.into(), Some(Shelf::SongsOf(n as u32))));
        match s {
            Shelf::Playlists => row(PLAYLISTS[i], "", 0, None),
            Shelf::Artists => row(ARTISTS[i].0, "", ARTISTS[i].1, Some(Shelf::AlbumsOf(i as u32))),
            Shelf::Albums => album(i),
            Shelf::AlbumsOf(a) => {
                let by = ARTISTS.get(a as usize)?.0;
                album(ALBUMS.iter().enumerate().filter(|(_, b)| b.1 == by).nth(i)?.0)
            }
            Shelf::Songs => row(SONGS[BY_NAME[i]], ALBUMS[0].1, LENGTHS[BY_NAME[i]], None),
            Shelf::SongsOf(a) => row(SONGS[i], ALBUMS.get(a as usize)?.1, LENGTHS[i], None),
        }
    }
    fn shelf_name(&self, s: Shelf) -> Str<64> {
        match s {
            Shelf::AlbumsOf(i) => ARTISTS.get(i as usize).map_or("", |a| a.0).into(),
            Shelf::SongsOf(i) => ALBUMS.get(i as usize).map_or("", |a| a.0).into(),
            _ => Str::new(),
        }
    }
    fn play_shelf(&mut self, s: Shelf, i: usize, shuffle: bool) {
        self.media.shuffled = shuffle;
        self.media.play();
        self.play_queued(if matches!(s, Shelf::Songs | Shelf::SongsOf(_)) { i } else { 0 });
        let album = match self.shelf_row(s, i).and_then(|r| r.opens).unwrap_or(s) {
            Shelf::SongsOf(a) => a as usize,
            _ => 0,
        };
        if let (Some(t), Some(a)) = (&mut self.media.track, ALBUMS.get(album)) {
            (t.album, t.artist, t.of) = (a.0.into(), a.1.into(), a.2);
        }
    }
    fn pick_song(&mut self, _: Option<(Shelf, usize)>) {}
    fn add_to_playlist(&mut self, i: Option<usize>) {
        self.media.trouble = Some((MusicFault::Added, i.and_then(|i| PLAYLISTS.get(i)).unwrap_or(&"Playlist 1")));
    }
    fn lyrics(&self) -> Lyrics {
        match self.media.track {
            Some(t) if t.title.as_str() == SONGS[2] => {
                Lyrics::Timed { at: t.at * 1000, lines: LYRICS.len(), next: None, before: true }
            }
            _ => Lyrics::None,
        }
    }
    fn lyric(&self, i: usize) -> Option<(u32, Str<128>)> {
        LYRICS.get(i).map(|(t, s)| (t * 1000, (*s).into()))
    }
    fn turn_lyrics(&mut self, _: u32) {}
    fn play_file(&mut self, _: usize) -> bool {
        self.media.play();
        true
    }
    fn music_trouble(&mut self) -> Option<(MusicFault, Str<48>)> {
        self.media.trouble.take().map(|(f, name)| (f, name.into()))
    }
}

impl Recorder for Fake {
    fn look_for_takes(&mut self) {}
    fn recording(&self) -> Option<Recording> {
        self.media.recording
    }
    fn mark(&self, i: usize) -> Option<(u32, Str<48>)> {
        self.media.recording.filter(|r| i < r.marks)?;
        self.media.marks.get(i).map(|(t, s)| (*t, (*s).into()))
    }
    fn record(&mut self) {
        self.media.record();
    }
    fn stop_recording(&mut self) {
        self.media.recording = None;
    }
    fn pause_recording(&mut self, pause: bool) {
        if let Some(r) = &mut self.media.recording {
            r.paused = pause;
        }
    }
    fn add_mark(&mut self) {
        if let Some(r) = &mut self.media.recording {
            r.marks += 1;
        }
    }
    fn hours_left(&self) -> Option<u32> {
        Some(303)
    }
    fn takes(&self) -> usize {
        TAKES.len() - usize::from(self.media.take_gone.is_some())
    }
    fn take(&self, i: usize) -> Option<Take> {
        let (name, seconds, marks, note, day) =
            *TAKES.get(i + usize::from(self.media.take_gone.is_some_and(|g| i >= g)))?;
        let at = Moment { day: TODAY - 24 + day, minute: 900 };
        Some(Take { name: name.into(), seconds, marks, note: note.into(), at })
    }
    fn play_take(&mut self, i: usize) -> bool {
        self.media.play();
        if let (Some(t), Some(r)) = (&mut self.media.track, TAKES.get(i)) {
            (t.title, t.length, t.at) = (r.0.into(), r.1, 0);
        }
        true
    }
    fn play_recording(&mut self, file: &str) -> bool {
        self.media.play();
        if let Some(t) = &mut self.media.track {
            (t.title, t.length, t.at) = (file.into(), 258, 0);
        }
        true
    }
    fn trash_take(&mut self, i: usize) -> Option<u32> {
        self.media.take_gone = Some(i);
        Some(0)
    }
}

const CHAPTERS: [&str; 5] = ["The Ferry", "Fog", "Two Clocks", "The Tide Table", "Low Water"];

impl Books for Fake {
    fn find_books(&mut self, _: Option<bool>) {}
    fn licence(&mut self, part: usize, f: &mut dyn FnMut(&str)) -> bool {
        let text = hand_about::PARTS.get(part).and_then(|p| self.media.room.text(p));
        text.map(f).is_some()
    }
    fn book_faces(&self) -> &Faces {
        &LITERATA
    }
    fn book_list(&self) -> Listing {
        Listing::Ready
    }
    fn books_by_title(&self) -> bool {
        self.pref(Pref::BooksByTitle) != 0
    }
    fn sort_books(&mut self, by_title: bool) {
        self.set_pref(Pref::BooksByTitle, by_title.into());
    }
    fn find_in_book(&mut self, words: &str) {
        self.media.words = words.trim().into();
    }
    fn hunt(&self) -> Hunt {
        let words = &*self.media.words;
        match words.is_empty() {
            true => Hunt::Idle,
            false if PAGE.contains(words) => Hunt::Found,
            false => Hunt::Nowhere,
        }
    }
    fn close_book(&mut self) {}
    fn stay_in_book(&mut self) {}
    fn book_state(&self) -> BookState {
        BookState::Ready
    }
    fn chapters(&self) -> usize {
        CHAPTERS.len()
    }
    fn chapter(&self, i: usize) -> Option<(Str<48>, u8)> {
        CHAPTERS.get(i).map(|c| ((*c).into(), 0))
    }
    fn go_to_chapter(&mut self, i: usize) {
        self.media.page = 1 + 18 * i as i32;
    }
    fn bookmark(&self, i: usize) -> Option<(Str<32>, u8)> {
        self.media
            .bookmarks
            .iter()
            .flatten()
            .nth(i)
            .map(|p| ("Nobody in Orrin owned a clock".into(), (p * 100 / 201) as u8))
    }
    fn add_bookmark(&mut self) -> bool {
        let page = self.media.page;
        let free = self.media.bookmarks.iter_mut().find(|b| b.is_none());
        free.map(|b| *b = Some(page)).is_some()
    }
    fn restore_bookmark(&mut self) -> bool {
        let Some(page) = self.media.dropped.take() else { return false };
        self.media.bookmarks.iter_mut().find(|b| b.is_none()).is_some_and(|b| b.replace(page).is_none())
    }
    fn drop_bookmark(&mut self, i: usize) {
        let mut all = self.media.bookmarks.iter_mut().filter(|b| b.is_some());
        if let Some(b) = all.nth(i) {
            self.media.dropped = b.take();
        }
    }
    fn go_to_bookmark(&mut self, i: usize) {
        self.media.page = self.media.bookmarks.iter().flatten().nth(i).copied().unwrap_or(1);
    }
    fn books(&self) -> usize {
        BOOKS.len()
    }
    fn book(&self, i: usize) -> Option<Book> {
        let mut order: [usize; BOOKS.len()] = core::array::from_fn(|i| i);
        if self.books_by_title() {
            order.sort_unstable_by_key(|i| BOOKS[*i].0);
        }
        let i = *order.get(i)?;
        let (title, author, read) = *BOOKS.get(i)?;
        Some(Book { key: i as u32, title: title.into(), author: author.into(), read })
    }
    fn open_book(&mut self, key: u32) {
        self.media.book = key as usize;
    }
    fn open_as_text(&mut self, i: usize) -> bool {
        self.on_card() && self.file(i).is_some_and(|f| !f.folder)
    }
    fn open_book_file(&mut self, i: usize) -> bool {
        let name = self.file(i).map(|f| f.name).unwrap_or_default();
        self.media.book = usize::from(name.starts_with("knots"));
        self.on_card()
    }
    fn reopen_book_file(&mut self) {}
    fn book_title(&self) -> Str<64> {
        BOOKS.get(self.media.book).map_or("", |b| b.0).into()
    }
    fn book_place(&self) -> BookPlace {
        BookPlace { page: self.media.page.unsigned_abs(), pages: 201, minutes: Some(12) }
    }
    fn book_line(&self, i: usize) -> Option<BookLine> {
        let head = |y, text: &str| BookLine { x: 0, y, text: text.into(), bold: true, centred: true, found: false };
        match i {
            0 => Some(head(14, "4")),
            1 => Some(head(36, "The Tide Table")),
            _ => {
                let (lead, most) = if large(self) { (24, 7) } else { (19, 10) };
                let font = LITERATA.of(false, large(self));
                let line = |l: usize| font.lines(PAGE, 216).nth(l);
                // The line with what was found comes in three pieces.
                let mut left = i - 2;
                for (l, text) in (0..most).map_while(|l| Some((l, line(l)?))) {
                    let y = 64 + lead * l as i16;
                    let words = &*self.media.words;
                    let at = Some(words).filter(|w| !w.is_empty()).and_then(|w| text.find(w));
                    let cut = at.map_or([0..text.len(), 0..0, 0..0], |a| {
                        [0..a, a..a + words.len(), a + words.len()..text.len()]
                    });
                    for (k, r) in cut.into_iter().enumerate().filter(|c| !c.1.is_empty()) {
                        if left == 0 {
                            let x = 12 + font.width(&text[..r.start]) as i16;
                            return Some(BookLine { x, y, text: text[r].into(), found: k == 1, ..BookLine::default() });
                        }
                        left -= 1;
                    }
                }
                None
            }
        }
    }
    fn turn(&mut self, by: i32) -> bool {
        let to = self.media.page + by;
        let ok = (1..=201).contains(&to);
        if ok {
            self.media.page = to;
        }
        ok
    }
}

impl Fake {
    /// What was deleted last is back.
    pub(super) fn restore_media(&mut self) {
        (self.media.take_gone, self.media.trashed) = (None, None);
    }

    fn picture_place(&self, i: usize) -> usize {
        i + usize::from(self.media.trashed.is_some_and(|k| i >= k))
    }
}

impl Pictures for Fake {
    fn look_for_pictures(&mut self) {}
    fn picture_list(&self) -> Listing {
        Listing::Ready
    }
    fn picture_of_file(&mut self, _: usize) {}
    fn asked_picture(&self) -> Option<usize> {
        Some(0)
    }
    fn picture_shown(&self, _: usize) -> Option<bool> {
        Some(true)
    }
    fn pictures(&self) -> usize {
        PICTURES.len() - usize::from(self.media.trashed.is_some())
    }
    fn picture(&self, i: usize) -> Option<Picture> {
        let name = (*PICTURES.get(self.picture_place(i))?).into();
        Some(Picture { name, at: Moment { day: TODAY - 2, minute: 906 } })
    }
    fn thumb_row(&self, i: usize, v: i32) -> [u32; 3] {
        let n = self.picture_place(i) as i32;
        let mut row = [0; 3];
        for u in 0..THUMB {
            let far = 44 - wave(u + 13 * n, 46, 18);
            let near = 60 - wave(u + 29 * n, 62, 14);
            let sun = (u - 20 - 5 * n % 40).pow(2) + (v - 14).pow(2) < 64;
            let edge = u == 0 || v == 0 || u == THUMB - 1 || v == THUMB - 1;
            let black = match () {
                () if edge || v >= near => true,
                () if v >= far => (u + v) % 2 == 0,
                () => !sun && u % 4 == 0 && v % 4 == 0,
            };
            row[u as usize / 32] |= u32::from(black) << (31 - u % 32);
        }
        row
    }
    fn picture_size(&self, _: usize) -> Option<(u32, u32)> {
        Some((4000, 3933))
    }
    fn look_at_picture(&self, _: usize, _: Look) -> bool {
        true
    }
    /// Hills. Turned ones are not drawn so.
    fn picture_row(&self, i: usize, look: Look, y: i32) -> [u32; 8] {
        let n = self.picture_place(i) as i32;
        let ((w, h), (left, top)) = (look.paper((4000, 3933)), look.corner((4000, 3933)));
        let v = (y - top) * PICTURE.1 / h;
        core::array::from_fn(|i| {
            (0..32).fold(0, |row, b| {
                let x = i as i32 * 32 + b;
                let u = (x - left) * PICTURE.0 / w;
                let black = match v - 170 + wave(u + 29 * n, 90, 40) {
                    0.. => true,
                    -40..0 => (x + y) % 2 == 0,
                    _ => x % 4 == 0 && y % 4 == 0,
                };
                row << 1 | u32::from(black)
            })
        })
    }
    fn mail_picture(&self, _: usize, _: u8) -> Option<(i32, i32)> {
        Some((168, 165))
    }
    fn mail_picture_row(&self, y: i32) -> [u32; 6] {
        let row = self.picture_row(0, Look::WHOLE, y * PICTURE.1 / 165);
        core::array::from_fn(|i| row[i] & if i < 5 { u32::MAX } else { 0xff << 24 })
    }
    fn letter_picture(&self, _: u32) -> Option<bool> {
        Some(true)
    }
    fn letter_picture_row(&self, y: i32) -> [u32; 8] {
        self.picture_row(1, Look::WHOLE, y)
    }
    fn set_lock_picture(&mut self, i: usize, look: Look) -> bool {
        self.media.on_lock = Some((i, look));
        true
    }
    fn has_lock_picture(&self) -> bool {
        self.media.on_lock.is_some()
    }
    fn lock_picture_row(&self, y: i32) -> [u32; 8] {
        let above = (PICTURE.1 - LOCK_PICTURE.1) / 2;
        self.media.on_lock.map_or([0; 8], |(i, look)| self.picture_row(i, look, y + above))
    }
    fn drop_lock_picture(&mut self) {
        self.media.on_lock = None;
    }
    fn trash_picture(&mut self, i: usize) -> Option<u32> {
        self.media.trashed = Some(i);
        Some(0)
    }
}

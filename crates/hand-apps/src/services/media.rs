//! Music, recordings, books and pictures.

use super::Moment;
use hand_ui::Str;
use hand_ui::font::Faces;

/// What plays.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Track {
    pub title: Str<64>,
    pub artist: Str<64>,
    pub album: Str<64>,
    /// "FLAC"
    pub format: Str<8>,
    /// Its place in the queue, from 1, and the queue's length.
    pub place: u16,
    pub of: u16,
    /// Seconds.
    pub at: u32,
    pub length: u32,
    pub paused: bool,
    pub again: Again,
}

/// What comes after the last song.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Again {
    #[default]
    Off,
    /// The queue from the start.
    All,
    /// The same song, always.
    One,
}

/// A list of music. The numbers are rows of the list above it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Shelf {
    #[default]
    Albums,
    Artists,
    Songs,
    Playlists,
    /// The albums of an artist.
    AlbumsOf(u32),
    /// The songs of an album, by a number from [`ShelfRow::opens`].
    SongsOf(u32),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ShelfRow {
    pub title: Str<64>,
    /// Of an album or a song the artist.
    pub second: Str<48>,
    /// Songs in it; of a song its seconds; of a playlist 0.
    pub count: u32,
    /// The list behind it.
    pub opens: Option<Shelf>,
}

/// How far the library is.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Collection {
    #[default]
    Ready,
    NoCard,
    /// The card is looked through; so many songs were found by now.
    Looking(u32),
    /// The lists are put in order. Percent.
    Sorting(u8),
    /// Looking was stopped; [`Player::find_music`] goes on.
    Stopped,
    /// The library could not be written.
    Failed,
}

/// Why something did not play or was not found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MusicFault {
    Damaged,
    /// Not one of the kinds of sound file that can be played.
    Unknown,
    /// More than stereo.
    Channels,
    /// A sample rate far out of the usual.
    Rate,
    /// The file is not there any more.
    Gone,
    /// The card gives errors.
    Card,
    /// The card is full or protected.
    NotWritten,
    /// A list or a folder without anything to play.
    Empty,
    /// More folders than are looked into.
    TooMany,
    /// A recording runs, and has the player's memory.
    Records,
    /// No fault: the song is in the playlist.
    Added,
    /// It goes at its own speed only.
    Speed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlayerKey {
    Previous,
    /// Play or pause.
    Toggle,
    Next,
    /// The next of [`Again`]'s ways.
    Repeat,
    /// Seconds from the start.
    Seek(u32),
}

/// What there is of the words of a song: some lines of them, or all.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Lyrics {
    /// They are being looked for.
    #[default]
    Looking,
    None,
    /// Each line has its time.
    Timed {
        /// Where the song is, in milliseconds.
        at: u32,
        lines: usize,
        /// When the first line begins that is not here.
        next: Option<u32>,
        /// There are lines before these.
        before: bool,
    },
    Plain {
        /// The number of the first line here, and of all.
        first: u32,
        lines: usize,
        of: u32,
    },
}

pub trait Player {
    fn track(&self) -> Option<Track>;
    fn player_key(&mut self, k: PlayerKey);
    fn queued(&self, i: usize) -> Option<Str<64>>;
    fn play_queued(&mut self, i: usize);
    fn shuffled(&self) -> bool;
    /// Plays what is left of the queue in any order, or in its own again.
    fn set_shuffle(&mut self, on: bool);
    /// How fast songs go, in percent of their own speed.
    fn speed(&self) -> u16;
    /// From 50 to 200, with the pitch kept.
    fn set_speed(&mut self, percent: u16);
    /// The first look at any shelf begins to look for music.
    fn collection(&self) -> Collection;
    /// Goes over the card for what has changed, or stops doing so.
    fn find_music(&mut self, on: bool);
    /// Rows of a list; `None` while that is not known.
    fn shelf(&self, s: Shelf) -> Option<usize>;
    /// `None` also while the row is being read.
    fn shelf_row(&self, s: Shelf, i: usize) -> Option<ShelfRow>;
    /// Of the artist or album that such a list was opened from; empty if that
    /// is not known any more.
    fn shelf_name(&self, s: Shelf) -> Str<64>;
    /// Plays a list from row `i` on: songs, or all the songs in what the row
    /// stands for.
    fn play_shelf(&mut self, s: Shelf, i: usize, shuffle: bool);
    /// Notes a song for a playlist: the one in row `i` of a list with songs, or
    /// the one that plays.
    fn pick_song(&mut self, from: Option<(Shelf, usize)>);
    /// Puts it at the end of the playlist in row `i` of their shelf, or into a
    /// new one. [`music_trouble`](Self::music_trouble) says what came of it.
    fn add_to_playlist(&mut self, i: Option<usize>);
    /// The words of the song that plays. To ask for them begins the search.
    fn lyrics(&self) -> Lyrics;
    /// Line `i` of those that are here, with its time in milliseconds.
    fn lyric(&self, i: usize) -> Option<(u32, Str<128>)>;
    /// Asks for the lines from this millisecond on, or from the line with this
    /// number if they have no times.
    fn turn_lyrics(&mut self, from: u32);
    /// Plays file `i` of the folder that [`Files`](super::Files) shows, and
    /// what follows it there. False if it is not on the card.
    fn play_file(&mut self, i: usize) -> bool;
    /// What went wrong since this was last asked, and with which file or
    /// list; the name may be empty.
    fn music_trouble(&mut self) -> Option<(MusicFault, Str<48>)>;
}

/// Bars of the level meter, newest last.
pub const LEVELS: usize = 56;

/// The recording that runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Recording {
    pub name: Str<48>,
    /// The name of its file, empty until there is one.
    pub file: Str<40>,
    /// "FLAC 16 kHz"
    pub format: Str<24>,
    pub seconds: u32,
    pub paused: bool,
    /// 0 to 50.
    pub levels: [u8; LEVELS],
    pub marks: usize,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Take {
    pub name: Str<48>,
    pub seconds: u32,
    pub marks: u16,
    /// The note it belongs to; empty if none.
    pub note: Str<48>,
    pub at: Moment,
}

pub trait Recorder {
    /// Somebody looks at the list.
    fn look_for_takes(&mut self);
    fn recording(&self) -> Option<Recording>;
    /// Mark `i` of the running recording: seconds and its words.
    fn mark(&self, i: usize) -> Option<(u32, Str<48>)>;
    fn record(&mut self);
    fn stop_recording(&mut self);
    fn pause_recording(&mut self, pause: bool);
    fn add_mark(&mut self);
    /// Hours that still fit on the card; `None` while nobody knows.
    fn hours_left(&self) -> Option<u32>;
    fn takes(&self) -> usize;
    fn take(&self, i: usize) -> Option<Take>;
    /// False if it cannot be played.
    fn play_take(&mut self, i: usize) -> bool;
    /// The same by the name of its file, which may be gone: then the player
    /// says so.
    fn play_recording(&mut self, file: &str) -> bool;
    /// See [`Files::trash_file`](super::Files::trash_file).
    fn trash_take(&mut self, i: usize) -> Option<u32>;
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Book {
    /// What [`Books::open_book`] knows it by; the order of the list changes.
    pub key: u32,
    pub title: Str<64>,
    pub author: Str<48>,
    /// Percent read; `None` if it was never opened.
    pub read: Option<u8>,
}

/// A line of a laid out page, or a piece of one where bold begins or ends.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BookLine {
    /// From the top left of the page. `x` means nothing if it is centred.
    pub x: i16,
    pub y: i16,
    pub text: Str<96>,
    pub bold: bool,
    pub centred: bool,
    /// The words that were looked for.
    pub found: bool,
}

/// How far a search in the open book is.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Hunt {
    #[default]
    Idle,
    Looking,
    /// The page with the words is shown, or on its way.
    Found,
    Nowhere,
}

/// Where the open book is.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BookPlace {
    pub page: u32,
    /// 0 as long as nobody knows it.
    pub pages: u32,
    /// Minutes left in the chapter, if the reading speed is known.
    pub minutes: Option<u16>,
}

/// How far a list of books or pictures is.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Listing {
    #[default]
    Ready,
    /// The card is looked through; so many were found by now.
    Looking(u16),
    NoCard,
}

/// The open book.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BookState {
    #[default]
    Ready,
    /// It is made ready to read, which takes a while for the first time.
    /// Percent.
    Opening(u8),
    /// It cannot be read.
    Failed,
}

pub trait Books {
    /// Somebody looks at the list. `Some`: looks for books again, on the
    /// whole card or in its folder for books.
    fn find_books(&mut self, whole_card: Option<bool>);
    fn book_list(&self) -> Listing;
    /// Shows `f` the licence text of a part of the firmware, by its place in
    /// [`hand_about::PARTS`]. It is unpacked in the memory that unpacks books:
    /// false, and `f` is not called, while that is in use.
    fn licence(&mut self, part: usize, f: &mut dyn FnMut(&str)) -> bool;
    /// What [`Books::book_line`] is set in. Another one from one picture to the
    /// next, if an update changes the flash where it lies.
    fn book_faces(&self) -> &Faces;
    /// The list goes by title, not by when they were read.
    fn books_by_title(&self) -> bool;
    fn sort_books(&mut self, by_title: bool);
    fn books(&self) -> usize;
    /// `None` also while a row of a long list is being read.
    fn book(&self, i: usize) -> Option<Book>;
    /// Opens the one with this [key](Book::key) where it was left. The page
    /// size is the reader's own.
    fn open_book(&mut self, key: u32);
    /// Opens file `i` of the folder that is shown, whatever it is called, as
    /// plain text. False inside the device.
    fn open_as_text(&mut self, i: usize) -> bool;
    /// Opens file `i` of the [folder](super::Files) that is shown as a book.
    /// False if it cannot be read there.
    fn open_book_file(&mut self, i: usize) -> bool;
    /// That file again, unless it is still open.
    fn reopen_book_file(&mut self);
    /// What the open book is called.
    fn book_title(&self) -> Str<64>;
    /// A screen of the open book goes. Unless another one of them follows at
    /// once, nobody reads any more, and the place is written down.
    fn close_book(&mut self);
    /// Another screen of the open book comes.
    fn stay_in_book(&mut self);
    fn book_state(&self) -> BookState;
    /// The open book's chapters.
    fn chapters(&self) -> usize;
    /// Its heading, and how deep it stands: 0 for the highest. `None` while
    /// it is being read.
    fn chapter(&self, i: usize) -> Option<(Str<48>, u8)>;
    fn go_to_chapter(&mut self, i: usize);
    /// The words at bookmark `i`, and percent of the book.
    fn bookmark(&self, i: usize) -> Option<(Str<32>, u8)>;
    /// Marks the present page. False if there is no more room.
    fn add_bookmark(&mut self) -> bool;
    fn drop_bookmark(&mut self, i: usize);
    /// The last one that was dropped is there again. False if its book is not
    /// open any more.
    fn restore_bookmark(&mut self) -> bool;
    fn go_to_bookmark(&mut self, i: usize);
    fn book_place(&self) -> BookPlace;
    /// Piece `i` of the lines of the present page.
    fn book_line(&self, i: usize) -> Option<BookLine>;
    /// Looks for words from this page on, the same ones again for the next
    /// place. Nothing ends it.
    fn find_in_book(&mut self, words: &str);
    fn hunt(&self) -> Hunt;
    /// Turns this many pages; false at an end.
    fn turn(&mut self, by: i32) -> bool;
}

/// Width and height of a small picture.
pub const THUMB: i32 = 74;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Picture {
    pub name: Str<48>,
    pub at: Moment,
}

/// Width and height of the large picture.
pub const PICTURE: (i32, i32) = (240, 236);

/// Width and height of the picture on the lock page: the middle of what was on
/// the screen when it was chosen.
pub const LOCK_PICTURE: (i32, i32) = (240, 160);

/// How a picture is looked at: how near, which way up, and which place of it
/// lies in the middle of [`PICTURE`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Look {
    /// 256 shows all of it.
    pub zoom: u16,
    /// Quarter turns clockwise, 0 to 3.
    pub turn: u8,
    /// In 65536ths of the width and height, as it is turned.
    pub x: u16,
    pub y: u16,
}

impl Look {
    pub const WHOLE: Self = Self { zoom: 256, turn: 0, x: 1 << 15, y: 1 << 15 };
    /// Sixteen times as large.
    pub const NEAREST: u16 = 4096;

    #[must_use]
    pub fn is_near(&self) -> bool {
        self.zoom > Self::WHOLE.zoom
    }

    /// Width and height in dots of all of a picture that has `size` pixels
    /// before it is turned. One that is smaller than the screen is not enlarged
    /// before somebody wants it nearer.
    #[must_use]
    pub fn paper(&self, size: (u32, u32)) -> (i32, i32) {
        let (w, h) = (u64::from(size.0.max(1)), u64::from(size.1.max(1)));
        let (w, h) = if self.turn.is_multiple_of(2) { (w, h) } else { (h, w) };
        let (bw, bh) = (PICTURE.0 as u64, PICTURE.1 as u64);
        // As `hand_image::scale::layout` has it.
        let (ow, oh) = if w <= bw && h <= bh {
            (w, h)
        } else if w * bh >= h * bw {
            (bw, ((h * bw + w / 2) / w).clamp(1, bh))
        } else {
            (((w * bh + h / 2) / h).clamp(1, bw), bh)
        };
        let near = |v: u64| ((v * u64::from(self.zoom) + 128) / 256).max(1) as i32;
        (near(ow), near(oh))
    }

    /// Where the left upper corner of the paper lies, from that of the screen's
    /// area. What is smaller than the area is in its middle, and of what is
    /// larger no edge comes into it.
    #[must_use]
    pub fn corner(&self, size: (u32, u32)) -> (i32, i32) {
        let (w, h) = self.paper(size);
        let one = |at: u16, long: i32, side: i32| match side - long {
            room @ 0.. => room / 2,
            least => (side / 2 - ((i64::from(at) * i64::from(long) + (1 << 15)) >> 16) as i32).clamp(least, 0),
        };
        (one(self.x, w, PICTURE.0), one(self.y, h, PICTURE.1))
    }

    fn lay(&mut self, corner: (i32, i32), size: (u32, u32)) {
        let (w, h) = self.paper(size);
        let one = |at: i32, long: i32, side: i32| {
            let at = at.clamp((side - long).min(0), 0);
            let middle = (i64::from(side / 2 - at) << 16) + i64::from(long / 2);
            if long <= side { 1 << 15 } else { (middle / i64::from(long)).clamp(0, 0xffff) as u16 }
        };
        (self.x, self.y) = (one(corner.0, w, PICTURE.0), one(corner.1, h, PICTURE.1));
    }

    /// Moves the paper.
    pub fn shift(&mut self, dx: i32, dy: i32, size: (u32, u32)) {
        let (w, h) = self.paper(size);
        let to = self.corner(size);
        let to = (to.0 + dx, to.1 + dy);
        // Whole dots alone would add up to an error while two fingers move.
        let one = |middle: u16, by: i32, long: i32| {
            (i64::from(middle) - (i64::from(by) << 16) / i64::from(long)).clamp(0, 0xffff) as u16
        };
        let fine = Self { x: one(self.x, dx, w), y: one(self.y, dy, h), ..*self };
        if fine.corner(size) == to {
            *self = fine;
        } else {
            self.lay(to, size);
        }
    }

    /// Nearer or farther, and what lies at this dot of the area stays there.
    pub fn zoom_to(&mut self, zoom: u32, at: (i32, i32), size: (u32, u32)) {
        let from = self.paper(size);
        self.zoom = zoom.clamp(Self::WHOLE.zoom.into(), Self::NEAREST.into()) as u16;
        let to = self.paper(size);
        // Not by way of whole dots: two fingers do this many times.
        let one = |middle: u16, at: i32, side: i32, from: i32, to: i32| {
            let off = i64::from(at - side / 2) << 16;
            let middle = i64::from(middle) + off / i64::from(from) - off / i64::from(to);
            let least = (i64::from(side / 2) << 16) / i64::from(to);
            if to <= side { 1 << 15 } else { middle.clamp(least, 0x1_0000 - least).min(0xffff) as u16 }
        };
        self.x = one(self.x, at.0, PICTURE.0, from.0, to.0);
        self.y = one(self.y, at.1, PICTURE.1, from.1, to.1);
    }

    /// A quarter turn clockwise, around the place in the middle.
    pub fn turn_right(&mut self) {
        self.turn = (self.turn + 1) % 4;
        (self.x, self.y) = ((0x1_0000 - u32::from(self.y)).min(0xffff) as u16, self.x);
    }
}

impl Default for Look {
    fn default() -> Self {
        Self::WHOLE
    }
}

pub trait Pictures {
    /// Somebody looks at the list.
    fn look_for_pictures(&mut self);
    fn picture_list(&self) -> Listing;
    /// Lists the pictures of the folder that [`Files`](super::Files) shows,
    /// to show its file `i`.
    fn picture_of_file(&mut self, i: usize);
    /// The place of that file, once the list is there.
    fn asked_picture(&self) -> Option<usize>;
    fn pictures(&self) -> usize;
    fn picture(&self, i: usize) -> Option<Picture>;
    /// Row `y` of a small picture, black pixels as ones from the left. An
    /// empty frame until it is ready.
    fn thumb_row(&self, i: usize, y: i32) -> [u32; 3];
    /// Whether the picture can be shown at all; `None` until that is known.
    fn picture_shown(&self, i: usize) -> Option<bool>;
    /// Its pixels, as they are seen before anybody turns it. `None` until the
    /// file was read once.
    fn picture_size(&self, i: usize) -> Option<(u32, u32)>;
    /// Somebody rests on this place of it: it shall be as sharp there as the
    /// file has it. False until it is.
    fn look_at_picture(&self, i: usize, look: Look) -> bool;
    /// Row `y` of the picture in black and white, [`PICTURE`] large. Until it
    /// is sharp this is the last one, larger or smaller, and lines where there
    /// was none.
    fn picture_row(&self, i: usize, look: Look, y: i32) -> [u32; 8];
    /// Makes picture `i`, turned so often, as small as it goes into a message: its width and height once it is ready. It
    /// is one that [can be shown](Self::picture_shown).
    fn mail_picture(&self, i: usize, turn: u8) -> Option<(i32, i32)>;
    /// Row `y` of it in black and white.
    fn mail_picture_row(&self, y: i32) -> [u32; 6];
    /// Whether the picture of the message with this number can be shown; `None` until that is known.
    fn letter_picture(&self, number: u32) -> Option<bool>;
    /// Row `y` of the one that was asked for last, [`PICTURE`] large.
    fn letter_picture_row(&self, y: i32) -> [u32; 8];
    /// Keeps the middle of what is seen of picture `i` for the lock page.
    /// False if that failed; then the last one may be gone.
    fn set_lock_picture(&mut self, i: usize, look: Look) -> bool;
    fn has_lock_picture(&self) -> bool;
    /// Row `y` of it, [`LOCK_PICTURE`] large.
    fn lock_picture_row(&self, y: i32) -> [u32; 8];
    fn drop_lock_picture(&mut self);
    /// See [`Files::trash_file`](super::Files::trash_file).
    fn trash_picture(&mut self, i: usize) -> Option<u32>;
}

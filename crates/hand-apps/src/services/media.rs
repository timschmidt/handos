//! Music, recordings, books and pictures.

use super::Moment;
use hand_ui::Str;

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
    /// Row `y` of the picture in black and white, at the size of
    /// [`grey_area`](crate::Shell::grey_area). The firmware draws the greys
    /// over it when the screen has come to rest.
    fn picture_row(&self, i: usize, y: i32) -> [u32; 8];
    /// See [`Files::trash_file`](super::Files::trash_file).
    fn trash_picture(&mut self, i: usize) -> Option<u32>;
}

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
    pub repeat: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Album {
    pub title: Str<48>,
    pub artist: Str<48>,
    pub tracks: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlayerKey {
    Previous,
    /// Play or pause.
    Toggle,
    Next,
    Repeat,
    /// Seconds from the start.
    Seek(u32),
}

pub trait Player {
    fn track(&self) -> Option<Track>;
    fn player_key(&mut self, k: PlayerKey);
    fn queued(&self, i: usize) -> Option<Str<64>>;
    fn play_queued(&mut self, i: usize);
    fn albums(&self) -> usize;
    fn album(&self, i: usize) -> Option<Album>;
    fn play_album(&mut self, i: usize, shuffle: bool);
}

/// Bars of the level meter, newest last.
pub const LEVELS: usize = 56;

/// The recording that runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Recording {
    pub name: Str<48>,
    /// "Opus 24 kbit/s"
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
    fn recording(&self) -> Option<Recording>;
    /// Mark `i` of the running recording: seconds and its words.
    fn mark(&self, i: usize) -> Option<(u32, Str<48>)>;
    fn record(&mut self);
    fn stop_recording(&mut self);
    fn pause_recording(&mut self, pause: bool);
    fn add_mark(&mut self);
    /// Hours that still fit on the card.
    fn hours_left(&self) -> u32;
    fn takes(&self) -> usize;
    fn take(&self, i: usize) -> Option<Take>;
    fn play_take(&mut self, i: usize);
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Book {
    pub title: Str<64>,
    pub author: Str<48>,
    /// Percent read; `None` if it was never opened.
    pub read: Option<u8>,
}

/// A line of a laid out page.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BookLine {
    /// From the top left of the page.
    pub x: i16,
    pub y: i16,
    pub text: Str<96>,
    pub bold: bool,
    pub centred: bool,
}

/// Where the open book is.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BookPlace {
    pub page: u32,
    pub pages: u32,
    /// Minutes left in the chapter, if the reading speed is known.
    pub minutes: Option<u16>,
}

pub trait Books {
    fn books(&self) -> usize;
    fn book(&self, i: usize) -> Option<Book>;
    /// Opens it where it was left. The page size is the reader's own.
    fn open_book(&mut self, i: usize);
    fn book_place(&self) -> BookPlace;
    /// Line `i` of the present page.
    fn book_line(&self, i: usize) -> Option<BookLine>;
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

pub trait Pictures {
    fn pictures(&self) -> usize;
    fn picture(&self, i: usize) -> Option<Picture>;
    /// Row `y` of a small picture, black pixels as ones from the left. All
    /// zero until it is ready.
    fn thumb_row(&self, i: usize, y: i32) -> [u32; 3];
    /// Row `y` of the picture in black and white, at the size of
    /// [`grey_area`](crate::Shell::grey_area). The firmware draws the greys
    /// over it when the screen has come to rest.
    fn picture_row(&self, i: usize, y: i32) -> [u32; 8];
    fn trash_picture(&mut self, i: usize);
    fn restore_picture(&mut self);
}

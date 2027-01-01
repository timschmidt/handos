//! Tracks and places on the card, as GPX files that other programs read too:
//! `/Tracks/2026-12-24 10.41.gpx`, and `/Maps/Places.gpx`.
//!
//! The track that is recorded is written every ten seconds. Its file is
//! complete each time: the next piece goes over the closing tags, and brings
//! them again behind it. If the power goes in the middle of that, all points
//! are there but the closing tags may be missing: HandOS reads such a file, a
//! strict program may refuse it.

use crate::Work;
use crate::dictaphone::{at_of, stem_of};
use crate::folder::{Path, find};
use crate::joined::User;
use crate::listing::{NextList, Slot};
use crate::trip::Recorder;
use crate::waste::place_for;
use core::fmt;
use hand_apps::services::{DateTime, LatLon, Listing, Moment, Pin, PlaceFault, Saving, TrackFile, TrackShown, World};
use hand_fs::{BlockDevice, DirCursor, DirEntry, Error, File, OpenMode, Volume};
use hand_map::geo::distance_mm;
use hand_map::gpx::{Event, Point, Reader, Writer};
use hand_ui::{Str, text};

pub const FOLDER: &str = "/Tracks";
const PLACES_FILE: &str = "/Maps/Places.gpx";
/// The new list of places, until it is whole.
const NEW_PLACES: &str = "/.handos/places.gpx";

/// Tracks that the list has room for: the newest.
pub const TRACKS: usize = 100;
/// Places that the owner can keep.
pub const PLACES: usize = 100;
/// Points that a finished track is drawn with.
const VIEW: usize = 1024;
/// Places of a finished track that are shown with their names.
const MARKS: usize = 16;
/// The folder of a file that somebody opens.
type Folder = Str<192>;
/// Bytes that one step reads or writes.
const PIECE: usize = 4096;
/// The most that one line of a file needs, with the closing tags: a name of
/// 48 bytes, each written as six.
const LINE: usize = 512;
/// So often a track is written, and after a failure it is tried again.
const EVERY_MS: u64 = 10_000;
/// The height wanders by this much, in metres, without anybody climbing.
const WANDER: i32 = 10;

#[derive(Clone, Copy)]
struct Row {
    shown: TrackFile,
    file: Str<64>,
    index: u32,
}

const NO_ROW: Row = Row {
    shown: TrackFile { name: Str::new(), at: Moment { day: 0, minute: 0 }, bytes: 0 },
    file: Str::new(),
    index: 0,
};
const NO_PIN: Pin = Pin { at: World { x: 0, y: 0 }, name: Str::new() };

/// For PSRAM, 34 KB.
pub struct Sheets {
    tracks: [Row; TRACKS],
    places: [Pin; PLACES],
    view: [World; VIEW],
    marks: [Pin; MARKS],
    buf: [u8; PIECE],
    entry: DirEntry,
}

impl Sheets {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            tracks: [NO_ROW; TRACKS],
            places: [NO_PIN; PLACES],
            view: [World { x: 0, y: 0 }; VIEW],
            marks: [NO_PIN; MARKS],
            buf: [0; PIECE],
            entry: DirEntry::new(),
        }
    }
}

impl Default for Sheets {
    fn default() -> Self {
        Self::new()
    }
}

/// Text into bytes. Too much is an error.
pub(crate) struct Buffer<'b> {
    to: &'b mut [u8],
    pub(crate) len: usize,
}

impl<'b> Buffer<'b> {
    pub(crate) fn new(to: &'b mut [u8]) -> Self {
        Self { to, len: 0 }
    }

    /// Whether one more line and the closing tags certainly fit.
    pub(crate) fn has_room(&self) -> bool {
        self.to.len() - self.len >= 2 * LINE
    }
}

impl fmt::Write for Buffer<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let to = self.to.get_mut(self.len..self.len + s.len()).ok_or(fmt::Error)?;
        to.copy_from_slice(s.as_bytes());
        self.len += s.len();
        Ok(())
    }
}

/// How the file of places is.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Known {
    /// There is no card.
    #[default]
    No,
    /// It is to be read.
    Due,
    /// All of it is here, and it may be written.
    Yes,
    /// It holds more than this knows of, or cannot be read: writing it would
    /// lose something.
    Part,
}

/// A track being read, and what it comes to.
struct Reading {
    file: File,
    gpx: Reader,
    last: Option<(LatLon, Option<u32>)>,
    low: Option<i32>,
    way: u64,
    /// Of so many points one is drawn.
    each: usize,
    nth: usize,
}

/// See the [module's](self) description.
pub struct Walks<'m> {
    sheets: &'m mut Sheets,
    has_card: bool,

    // The track that is recorded.
    path: Option<(Path, u64)>,
    written: Option<u64>,
    failed: bool,
    pub(crate) begun: Option<Moment>,

    // The list.
    len: usize,
    listed: bool,
    scan: bool,
    walk: Option<(DirCursor, usize)>,

    // The one that is shown.
    open: Option<(Folder, u32, Str<64>)>,
    reading: Option<Reading>,
    shown: Option<TrackShown>,
    points: usize,

    // The places.
    known: Known,
    places: usize,
    /// The number of the last change, and of the one that is on the card.
    change: u32,
    stored: u32,
    /// A new file on its way: the change it began with, and the next place.
    writing: Option<(u32, usize, u64)>,
    gone: Option<(usize, Pin)>,
}

impl<'m> Walks<'m> {
    pub(crate) fn new(sheets: &'m mut Sheets) -> Self {
        Self {
            sheets,
            has_card: false,
            path: None,
            written: None,
            failed: false,
            begun: None,
            len: 0,
            listed: false,
            scan: false,
            walk: None,
            open: None,
            reading: None,
            shown: None,
            points: 0,
            known: Known::No,
            places: 0,
            change: 0,
            stored: 0,
            writing: None,
            gone: None,
        }
    }

    /// There is a card now, perhaps another one; or there is none.
    pub(crate) fn set_card(&mut self, there: bool) {
        (self.has_card, self.path, self.written, self.failed) = (there, None, None, false);
        (self.listed, self.scan, self.walk, self.len) = (false, false, None, 0);
        (self.open, self.reading, self.shown, self.points) = (None, None, None, 0);
        self.known = if there { Known::Due } else { Known::No };
        (self.places, self.stored, self.writing, self.gone) = (0, self.change, None, None);
    }

    // -- for the screens ------------------------------------------------------

    /// Files have changed.
    pub(crate) fn look_again(&mut self) {
        if self.listed || self.walk.is_some() {
            (self.scan, self.walk) = (true, None);
        }
    }

    /// The owner, or somebody else, may have changed the file of places.
    pub(crate) fn read_again(&mut self) {
        self.look_again();
        if self.known != Known::No && self.change == self.stored {
            self.known = Known::Due;
        }
    }

    pub(crate) fn look_for_tracks(&mut self) {
        self.scan |= self.has_card && !self.listed && self.walk.is_none();
    }

    pub(crate) fn listing(&self) -> Listing {
        match self.walk {
            _ if !self.has_card => Listing::NoCard,
            Some((_, n)) if !self.listed => Listing::Looking(n as u16),
            None if !self.listed => Listing::Looking(0),
            _ => Listing::Ready,
        }
    }

    fn row(&self, i: usize) -> Option<&Row> {
        self.sheets.tracks.get(..self.len)?.get(i)
    }

    pub(crate) fn track(&self, i: usize) -> Option<TrackFile> {
        self.row(i).map(|r| r.shown)
    }

    /// The folder of track `i`, its index there and its file's name.
    pub(crate) fn place(&self, i: usize) -> Option<(&'static str, u32, Str<64>)> {
        self.row(i).map(|r| (FOLDER, r.index, r.file))
    }

    /// Takes track `i` out of the list.
    pub(crate) fn drop_track(&mut self, i: usize) {
        if i < self.len {
            self.sheets.tracks[..self.len].copy_within(i + 1.., i);
            self.len -= 1;
        }
    }

    pub(crate) fn saving(&self, r: &Recorder<'_>) -> Saving {
        match r.has_finished() {
            false => Saving::Done,
            _ if !self.has_card => Saving::NoCard,
            _ if self.failed => Saving::Failed,
            _ => Saving::Writing,
        }
    }

    pub(crate) fn show(&mut self, i: usize) {
        let Some(Row { shown, file, index }) = self.row(i).copied() else { return };
        self.shown = Some(TrackShown { name: shown.name, ..TrackShown::default() });
        (self.open, self.reading, self.points) = (Some((FOLDER.into(), index, file)), None, 0);
    }

    /// The same with any file on the card. False if its path is too long.
    pub(crate) fn show_file(&mut self, folder: &str, index: u32, file: &Str<64>) -> bool {
        if folder.len() > 192 {
            return false;
        }
        let name = stem_of(file).into();
        self.shown = Some(TrackShown { name, ..TrackShown::default() });
        (self.open, self.reading, self.points) = (Some((folder.into(), index, *file)), None, 0);
        true
    }

    pub(crate) fn mark(&self, i: usize) -> Option<Pin> {
        let n = usize::from(self.shown?.places).min(MARKS);
        self.sheets.marks.get(..n)?.get(i).copied()
    }

    pub(crate) fn shown(&self) -> Option<TrackShown> {
        self.shown
    }

    pub(crate) fn point(&self, i: usize) -> Option<World> {
        self.sheets.view.get(..self.points)?.get(i).copied()
    }

    // -- places -----------------------------------------------------------------

    pub(crate) fn places(&self) -> &[Pin] {
        self.sheets.places.get(..self.places).unwrap_or(&[])
    }

    fn may_change(&self) -> Result<(), PlaceFault> {
        match self.known {
            Known::No => Err(PlaceFault::NoCard),
            Known::Due => Err(PlaceFault::Busy),
            Known::Part => Err(PlaceFault::Foreign),
            Known::Yes => Ok(()),
        }
    }

    /// Changes place `i`, or keeps a new one, which is the first then.
    pub(crate) fn keep(&mut self, i: Option<usize>, p: &Pin) -> Result<(), PlaceFault> {
        self.may_change()?;
        match i {
            Some(i) => {
                let to = self.sheets.places.get_mut(..self.places).and_then(|all| all.get_mut(i));
                *to.ok_or(PlaceFault::Busy)? = *p;
                self.change += 1;
                Ok(())
            }
            None if self.insert(0, *p) => Ok(()),
            None => Err(PlaceFault::Full),
        }
    }

    fn insert(&mut self, i: usize, p: Pin) -> bool {
        if self.places == PLACES {
            return false;
        }
        let i = i.min(self.places);
        self.sheets.places.copy_within(i..self.places, i + 1);
        self.sheets.places[i] = p;
        self.places += 1;
        self.change += 1;
        true
    }

    /// False if that is not possible now.
    pub(crate) fn drop_place(&mut self, i: usize) -> bool {
        let Some(p) = self.places().get(i).copied().filter(|_| self.may_change().is_ok()) else { return false };
        self.sheets.places.copy_within(i + 1..self.places, i);
        (self.places, self.gone, self.change) = (self.places - 1, Some((i, p)), self.change + 1);
        true
    }

    pub(crate) fn bring_back(&mut self) -> bool {
        self.may_change().is_ok() && self.gone.take().is_some_and(|(i, p)| self.insert(i, p))
    }

    // -- on the card --------------------------------------------------------------

    /// Points of the track that is being recorded have to be written now.
    pub(crate) fn is_due(&self, track: &Recorder<'_>, ms: u64) -> bool {
        self.has_card
            && track.is_waiting()
            && self.written.is_none_or(|t| ms >= t + EVERY_MS || (track.has_finished() && !self.failed))
    }

    /// One short piece of work. `Err` once if something could not be written:
    /// true if the card is full.
    pub(crate) async fn step<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        next: &mut NextList<'_>,
        track: &mut Recorder<'_>,
        ms: u64,
    ) -> Result<Work, bool> {
        if !self.has_card {
            return Ok(Work::Idle);
        }
        if self.is_due(track, ms) {
            self.written = Some(ms);
            return match self.write_track(card, track).await {
                Ok(done) => {
                    self.failed = false;
                    if done {
                        self.look_again();
                        return Ok(Work::Changed);
                    }
                    Ok(Work::More)
                }
                Err(e) => {
                    // It may have been deleted: another one goes on.
                    if matches!(e, Error::NotFound) {
                        self.path = None;
                    }
                    let first = !core::mem::replace(&mut self.failed, true);
                    if first { Err(is_full(&e)) } else { Ok(Work::Changed) }
                }
            };
        }
        if self.known == Known::Due {
            self.known = self.read_places(card).await;
            return Ok(Work::Changed);
        }
        if self.change != self.stored && self.known == Known::Yes {
            return match self.write_places(card).await {
                Ok(()) => Ok(Work::More),
                Err(e) => {
                    // They are still in memory, and go with the next change.
                    (self.stored, self.writing) = (self.change, None);
                    Err(is_full(&e))
                }
            };
        }
        if let Some((folder, index, name)) = self.open.take() {
            self.begin(card, &folder, index, &name).await;
            return Ok(Work::More);
        }
        if self.reading.is_some() {
            return Ok(self.read_on(card).await);
        }
        Ok(self.list(card, next).await)
    }

    /// True if a track is complete.
    async fn write_track<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        track: &mut Recorder<'_>,
    ) -> Result<bool, Error<D::Error>> {
        let name = match self.begun {
            Some(m) => {
                let t = DateTime::at(m);
                text!("{}-{:02}-{:02} {:02}.{:02}", t.year, t.month, t.day, t.hour, t.minute)
            }
            None => Str::<64>::from("Track"),
        };
        let mut out = Buffer::new(&mut self.sheets.buf);
        // What a line needs is less than the room that is asked for.
        let piece =
            track.render(self.path.is_none_or(|p| p.1 == 0), &name, &mut out).map_err(|_| Error::InvalidName)?;
        let end = out.len;
        let whole = match piece.ended {
            true => end,
            false => {
                _ = { piece.writer }.end(&mut out);
                out.len
            }
        };
        let (path, from) = match self.path {
            Some(p) => p,
            None => {
                make_folder(card, FOLDER).await?;
                let mut path = Path::new();
                place_for(card, FOLDER, &text!("{name}.gpx") as &Str<64>, &mut path, false).await?;
                (path, 0)
            }
        };
        let mode = if self.path.is_some() { OpenMode::ReadWrite } else { OpenMode::CreateNew };
        let mut f = card.open(&path, mode).await?;
        // Also if it stays empty: the next try is for the same file.
        self.path = Some((path, from));
        f.set_position(from);
        card.write(&mut f, &self.sheets.buf[..whole]).await?;
        if f.size() > from + whole as u64 {
            card.set_len(&mut f, from + whole as u64).await?;
        }
        card.close(f).await?;
        card.flush().await?;
        track.commit(&piece);
        self.path = (!piece.ended).then_some((path, from + end as u64));
        Ok(piece.ended)
    }

    async fn read_places<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> Known {
        self.places = 0;
        let mut f = match card.open(PLACES_FILE, OpenMode::Read).await {
            Ok(f) => f,
            Err(Error::NotFound | Error::NotADirectory) => return Known::Yes,
            Err(_) => return Known::Part,
        };
        let (mut gpx, mut whole) = (Reader::new(), true);
        let Sheets { places, buf, .. } = &mut *self.sheets;
        // Far more than a hundred places need.
        for _ in 0..12 {
            let Ok(n) = card.read_exact_or_eof(&mut f, buf).await else { return Known::Part };
            gpx.push(&buf[..n], |e| match e {
                Event::Waypoint(p) => match places.get_mut(self.places) {
                    Some(to) => {
                        *to = Pin { at: World::new(p.at), name: p.name.into() };
                        self.places += 1;
                    }
                    None => whole = false,
                },
                _ => whole = false,
            });
            if n < buf.len() {
                return if whole { Known::Yes } else { Known::Part };
            }
        }
        Known::Part
    }

    async fn write_places<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> Result<(), Error<D::Error>> {
        let (change, mut i, at) = self.writing.take().filter(|w| w.0 == self.change).unwrap_or((self.change, 0, 0));
        let Sheets { places, buf, .. } = &mut *self.sheets;
        let mut out = Buffer::new(buf);
        // As above, there is room for a line.
        let too_long = |_| Error::InvalidName;
        let mut w = if at == 0 { Writer::start(&mut out).map_err(too_long)? } else { Writer::default() };
        while let Some(p) = places[..self.places].get(i).filter(|_| out.has_room()) {
            let p = Point { at: p.at.lat_lon(), name: &p.name, ..Point::default() };
            w.waypoint(&mut out, &p).map_err(too_long)?;
            i += 1;
        }
        let done = i == self.places;
        if done {
            w.end(&mut out).map_err(too_long)?;
        }
        let len = out.len;
        if at == 0 {
            make_folder(card, "/.handos").await?;
        }
        let mode = if at == 0 { OpenMode::Truncate } else { OpenMode::ReadWrite };
        let mut f = card.open(NEW_PLACES, mode).await?;
        f.set_position(at);
        card.write(&mut f, &buf[..len]).await?;
        card.close(f).await?;
        if done {
            make_folder(card, crate::fetch::FOLDER).await?;
            // It takes the place of the old one.
            card.rename(NEW_PLACES, PLACES_FILE).await?;
            card.flush().await?;
            self.stored = change;
        } else {
            self.writing = Some((change, i, at + len as u64));
        }
        Ok(())
    }

    async fn begin<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, folder: &str, index: u32, name: &str) {
        let e = &mut self.sheets.entry;
        let file = match find(card, folder, index, name, e).await {
            Ok(()) => card.open_entry(e).ok(),
            Err(_) => None,
        };
        self.reading =
            file.map(|file| Reading { file, gpx: Reader::new(), last: None, low: None, way: 0, each: 1, nth: 0 });
        if let (None, Some(s)) = (&self.reading, &mut self.shown) {
            s.ready = Some(false);
        }
    }

    async fn read_on<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> Work {
        let (Some(r), Some(shown)) = (&mut self.reading, &mut self.shown) else { return Work::Idle };
        let Sheets { view, marks, buf, .. } = &mut *self.sheets;
        let n = card.read_exact_or_eof(&mut r.file, buf).await;
        let (ok, n) = (n.is_ok(), n.unwrap_or(0));
        let Reading { gpx, last, low, way, each, nth, .. } = r;
        gpx.push(&buf[..n], |e| match e {
            // A pause is no way and no time.
            Event::SegmentStart | Event::TrackStart | Event::RouteStart => *last = None,
            Event::Waypoint(p) => {
                let at = World::new(p.at);
                if let Some(to) = marks.get_mut(usize::from(shown.places)) {
                    *to = Pin { at, name: p.name.into() };
                }
                cover(shown, at, self.points == 0 && shown.places == 0);
                shown.places = shown.places.saturating_add(1);
            }
            Event::TrackPoint(p) | Event::RoutePoint(p) => {
                let t = &mut shown.trip;
                if let Some((from, since)) = last.replace((p.at, p.time)) {
                    *way += distance_mm(from, p.at);
                    t.metres = u32::try_from(*way / 1000).unwrap_or(u32::MAX);
                    if let (Some(a), Some(b)) = (since, p.time) {
                        t.seconds = t.seconds.saturating_add(b.saturating_sub(a));
                    }
                }
                if let Some(h) = p.height.map(|h| h / 100) {
                    let bottom = low.map_or(h, |l| l.min(h));
                    let up = h.saturating_sub(bottom);
                    *low = Some(if up >= WANDER { h } else { bottom });
                    t.climb = t.climb.saturating_add(if up >= WANDER { up as u32 } else { 0 });
                }
                let at = World::new(p.at);
                cover(shown, at, self.points == 0 && shown.places == 0);
                if *nth % *each == 0 {
                    if self.points == VIEW {
                        // Every second one goes.
                        (1..VIEW / 2).for_each(|i| view[i] = view[2 * i]);
                        (self.points, *each) = (VIEW / 2, *each * 2);
                    }
                    view[self.points] = at;
                    self.points += 1;
                }
                *nth += 1;
            }
            _ => {}
        });
        if ok && n == buf.len() {
            return Work::More;
        }
        shown.ready = Some(ok && (self.points > 0 || shown.places > 0));
        self.reading = None;
        Work::Changed
    }

    /// The folder of tracks is being read, or shall be.
    pub(crate) fn is_reading(&self) -> bool {
        self.scan || self.walk.is_some()
    }

    async fn list<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, next: &mut NextList<'_>) -> Work {
        if self.scan || (self.walk.is_some() && !next.is_of(User::Walks)) {
            if !next.begin(User::Walks) {
                return Work::Idle;
            }
            self.scan = false;
            self.walk = card.open_dir(FOLDER).await.ok().map(|at| (at, 0));
            if self.walk.is_none() {
                // No such folder: nothing was recorded yet.
                (self.len, self.listed) = (0, true);
                return Work::Changed;
            }
            return Work::More;
        }
        let Some((at, len)) = &mut self.walk else { return Work::Idle };
        let Sheets { tracks, entry: e, .. } = &mut *self.sheets;
        let read = card.read_dir_step(at, e).await;
        if matches!(read, Err(Error::Again)) {
            return Work::More;
        }
        // Of a damaged folder, what could be read.
        if let Ok(true) = read {
            let stem = e.name().rsplit_once('.').filter(|n| n.1.eq_ignore_ascii_case("gpx")).map(|n| n.0);
            let own = self.path.as_ref().is_some_and(|p| p.0.ends_with(e.name()));
            if stem.is_some_and(|s| !e.is_dir() && !own && !s.starts_with('.') && !s.is_empty()) {
                let t = e.modified();
                let t =
                    DateTime { year: t.year, month: t.month, day: t.day, hour: t.hour, minute: t.minute, weekday: 0 };
                let more = [t.moment().day as u32, t.moment().minute.into()];
                next.push_newer(
                    Slot { name: e.name().into(), size: e.size(), index: e.index(), more, folder: 0 },
                    TRACKS,
                    at_of,
                );
                *len = next.all().len();
            }
            return Work::More;
        }
        let list = next.all();
        // Of the same minute, the later name first.
        list.sort_unstable_by(|a, b| at_of(b).cmp(&at_of(a)).then_with(|| b.name.as_str().cmp(&a.name)));
        for (to, s) in tracks.iter_mut().zip(&*list) {
            let shown = TrackFile { name: stem_of(&s.name).into(), at: at_of(s), bytes: s.size };
            *to = Row { shown, file: s.name, index: s.index };
        }
        (self.walk, self.len, self.listed) = (None, list.len(), true);
        Work::Changed
    }
}

/// Makes the corners reach to `at`, from it alone if it is the `first`.
fn cover(t: &mut TrackShown, at: World, first: bool) {
    if first {
        (t.from, t.to) = (at, at);
    }
    t.from = World { x: t.from.x.min(at.x), y: t.from.y.min(at.y) };
    t.to = World { x: t.to.x.max(at.x), y: t.to.y.max(at.y) };
}

fn is_full<E>(e: &Error<E>) -> bool {
    matches!(e, Error::NoSpace | Error::DirectoryFull)
}

async fn make_folder<D: BlockDevice>(card: &mut Volume<'_, D>, path: &str) -> Result<(), Error<D::Error>> {
    match card.create_dir(path).await {
        Ok(()) | Err(Error::AlreadyExists) => Ok(()),
        Err(e) => Err(e),
    }
}

//! The library on the card: names, lists, and going over the card for what
//! is new.
//!
//! The library's own code asks the card for one thing after another without
//! ever giving way (see [`hand_index::card`]). So each question here is small,
//! a few sectors, and whoever runs the [`Reader`] must not share an executor
//! with somebody who may hold the bus.

use core::future::poll_fn;
use core::task::{Context, Poll};
use embassy_sync::blocking_mutex::raw::RawMutex;
use hand_fs::{BlockDevice, File, Locator, Volume};
use hand_index::card::{CardIo, CardStore, FsError, Handles, Mode, spin};
use hand_library::card::{CardTags, TagState};
use hand_library::{Config, Error, FileFormat, LIBRARY_DIR, Library, List, Progress, Suspended};
use hand_player::name_hash;
use hand_player::queue::Item;
use hand_tags::window::{Budget, ReadAt, read_budgeted};
use hand_tags::{Opts, Tags};
use hand_ui::Str;

use crate::Complaint;
use crate::front::{Line, Scan};
use crate::reader::Reader;

/// Work of one step of going over the card: a file with its tags is 8, an entry
/// of a folder 1.
const PIECE: u32 = 8;
/// Places of the library that one step looks at in search of a song.
const PROBES: u32 = 5;
/// Bytes of a file that its tags are looked for in at a time.
pub(crate) const WINDOW: usize = 4608;

/// Names and length of a song.
#[derive(Clone, Copy, Default)]
struct Names {
    title: Str<64>,
    artist: Str<64>,
    album: Str<64>,
    seconds: u32,
}

/// A file for the reader of tags.
pub(crate) struct Tagged<'a, 'v, 'c, D: BlockDevice> {
    pub card: &'a mut Volume<'v, D>,
    pub cx: &'a mut Context<'c>,
    pub file: File,
}

impl<D: BlockDevice> ReadAt for Tagged<'_, '_, '_, D> {
    type Error = FsError<D>;
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> Result<usize, Self::Error> {
        self.file.set_position(at);
        spin(self.cx, self.card.read_step(&mut self.file, buf))
    }
}

impl<M: RawMutex> Reader<'_, M> {
    /// Asks the library's files something.
    pub(crate) async fn ask<D: BlockDevice, R>(
        &mut self,
        card: &mut Volume<'_, D>,
        f: impl FnOnce(&mut CardStore<'_, '_, '_, '_, D>, &Library) -> Result<R, Error<FsError<D>>>,
    ) -> Option<R> {
        let (library, handles) = (self.library?, &mut self.handles);
        let mut f = Some(f);
        let r = poll_fn(|cx| {
            let io = CardIo::new_in(card, cx, handles, Mode::Read, LIBRARY_DIR);
            let r = f.take().map(|f| f(&mut io.store(), &library));
            Poll::Ready(r)
        })
        .await?;
        if r.is_err() {
            self.handles = Handles::new();
        }
        r.ok()
    }

    pub(crate) async fn open_library<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) {
        let handles = &mut self.handles;
        let found = poll_fn(|cx| {
            let io = CardIo::new_in(card, cx, handles, Mode::Read, LIBRARY_DIR);
            let r = Library::open(&mut io.store());
            Poll::Ready(r)
        })
        .await;
        let found = found.ok().flatten().filter(|l| l.serial() == self.serial);
        self.set_library(found);
    }

    fn set_library(&mut self, l: Option<Library>) {
        self.library = l;
        self.deck.with(|f| {
            f.counts = l.map(|l| [l.tracks(), l.artists(), l.albums(), l.genres()]);
            f.list_len = None;
            f.lines.clear();
            f.queue.clear();
        });
        (self.named, self.search) = (0, None);
    }

    /// Goes on looking for the song in the library, a few places at a time;
    /// `None` until that is over.
    async fn find<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, at: Locator) -> Option<Option<u32>> {
        let Some(library) = self.library else { return Some(None) };
        let begun = self.search.take().filter(|s| s.0 == at);
        let mut search = begun.map_or_else(|| library.find_begin(at, None), |s| s.1);
        let found = self.ask(card, |store, l| {
            for _ in 0..PROBES {
                if let Some(row) = l.find_step(store, &mut search)? {
                    return Ok(Some(row));
                }
            }
            Ok(None)
        });
        // What cannot be read is not there.
        let found = found.await.unwrap_or(Some(None));
        if found.is_none() {
            self.search = Some((at, search));
        }
        found
    }

    /// The names of the file in a row of the library's songs, if it is `same`
    /// by the hash of its name; without `all`, only the title.
    async fn names_of<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        row: Option<u32>,
        all: bool,
        same: impl Fn(u32) -> bool,
    ) -> Option<Names> {
        let row = row?;
        let names = self.ask(card, |store, l| {
            let t = l.track(store, row)?;
            if !same(t.r.name_hash) {
                return Ok(None);
            }
            let mut b = [0; 128];
            let mut names = Names { seconds: t.duration_ms / 1000, ..Names::default() };
            names.title = l.text(store, t.title, &mut b)?.into();
            if all {
                names.artist = l.text(store, t.artist, &mut b)?.into();
                names.album = l.text(store, t.album, &mut b)?.into();
            }
            Ok(Some(names))
        });
        names.await.flatten()
    }

    /// Looks up the names of the present song.
    pub(crate) async fn name<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> bool {
        let Some(song) = &self.now else { return false };
        if self.named == song.id {
            return false;
        }
        let (id, track, file, kind) = (song.id, song.track, song.file.clone(), song.kind);
        let Some(row) = self.find(card, track.locator()).await else { return true };
        let names = match self.names_of(card, row, true, |h| h == track.name_hash).await {
            Some(n) => n,
            None => {
                // Opened anew, so that a long way to the end of it is not lost: see `Volume::reach`.
                let file = self.anew(card, track.locator(), file).await;
                match self.read_tags(card, file, &kind).await {
                    Some(n) => n,
                    None => return true,
                }
            }
        };
        self.named = id;
        self.deck.with(|f| {
            let Some(s) = f.shown.as_mut().filter(|s| s.song == id) else { return };
            let t = &mut s.track;
            if !names.title.is_empty() {
                t.title = names.title;
            }
            (t.artist, t.album) = (names.artist, names.album);
            if t.length == 0 {
                t.length = names.seconds;
            }
        });
        true
    }

    /// The same file, if it is still there.
    async fn anew<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, at: Locator, file: File) -> File {
        let same = |f: &File| (f.first_cluster(), f.size()) == (file.first_cluster(), file.size());
        match card.open_locator(at, &mut self.entry).await {
            Ok(()) => card.open_entry(&self.entry).ok().filter(same).unwrap_or(file),
            Err(_) => file,
        }
    }

    /// None: ask again.
    async fn read_tags<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, file: File, kind: &str) -> Option<Names> {
        let name: Str<12> = hand_ui::text!("x.{kind}");
        let Some(format) = FileFormat::of(&name).tag_format() else { return Some(Names::default()) };
        let (len, window) = (file.size(), &mut self.shelf.chunk[..WINDOW]);
        let mut tags = Tags::default();
        let mut file = Some(file);
        let info = poll_fn(|cx| {
            let info = file.take().map(|file| {
                let mut f = Tagged { card: &mut *card, cx, file };
                read_budgeted(&mut f, len, format, Opts::default(), window, Budget::default(), &mut tags)
            });
            Poll::Ready(info)
        })
        .await;
        if matches!(info, Some(Err(hand_fs::Error::Again))) {
            return None;
        }
        let info = info.and_then(Result::ok);
        Some(Names {
            title: tags.title.as_str().into(),
            artist: tags.artist.as_str().into(),
            album: tags.album.as_str().into(),
            seconds: info.and_then(|i| i.duration_ms).unwrap_or(0) / 1000,
        })
    }

    /// One row of the queue for the screen.
    pub(crate) async fn title<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> bool {
        let Some(row) = self.deck.with(|f| f.queue.missing(f.len)) else { return false };
        let mut title = Str::new();
        if let Some(at) = self.queue().get(self.player.item_at(row) as usize).copied() {
            let Some(row) = self.find(card, at.locator()).await else { return true };
            title = self.names_of(card, row, false, |h| at.fits(h)).await.unwrap_or_default().title;
            if title.is_empty()
                && card.open_locator(at.locator(), &mut self.entry).await.is_ok()
                && at.fits(name_hash(self.entry.name()))
            {
                let name = self.entry.name();
                title = name.rsplit_once('.').map_or(name, |(n, _)| n).into();
            }
        }
        self.deck.with(|f| f.queue.set(row, title));
        true
    }

    /// The length or one row of the list on the screen.
    pub(crate) async fn rows<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> bool {
        let (looked, list, len) = self.deck.with(|f| (f.looked, f.list, f.list_len));
        if !looked {
            return false;
        }
        let Some(len) = len else {
            let len = self.ask(card, |store, l| l.len(store, list)).await.unwrap_or(0);
            self.deck.with(|f| {
                if f.list == list {
                    f.list_len = Some(len);
                }
            });
            return true;
        };
        let Some(row) = self.deck.with(|f| f.lines.missing(len)) else { return false };
        let line = self.line_at(card, list, row).await;
        self.deck.with(|f| {
            if f.list == list {
                f.lines.set(row, line);
            }
        });
        true
    }

    /// A row that cannot be read is empty, and not asked for again.
    pub(crate) async fn line_at<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, list: List, row: u32) -> Line {
        let line = self.ask(card, |store, l| {
            let Some(item) = l.row(store, list, row)? else { return Ok(Line::default()) };
            let mut b = [0; 128];
            let opens = list.open(&item);
            Ok(Line {
                title: l.text(store, item.name, &mut b)?.into(),
                second: l.text(store, item.sub, &mut b)?.into(),
                count: if opens.is_some() { item.tracks } else { item.duration_ms / 1000 },
                opens,
            })
        });
        line.await.unwrap_or_default()
    }

    /// The song in a row of a list with songs.
    pub(crate) async fn song_at<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        list: List,
        row: u32,
    ) -> Option<Item> {
        let mut found = None;
        self.ask(card, |store, l| {
            l.queue(store, list, row, 1, |t| {
                found = Some(t.into());
                false
            })
        })
        .await;
        found
    }

    // ------------------------------------------------ going over the card

    pub(crate) async fn set_scan<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, on: bool) {
        if on && self.scan.is_none() {
            self.start_scan(card);
        } else if on {
            self.deck.with(|f| f.scan = Scan::Looking(0));
        } else if self.scan.is_some() {
            self.deck.with(|f| f.scan = Scan::Stopped);
            self.pause_scan(card).await;
        }
    }

    fn start_scan<D: BlockDevice>(&mut self, card: &Volume<'_, D>) {
        self.scanned = true;
        let config = Config {
            serial: self.serial,
            now: self.deck.with(|f| f.stamp),
            ignore_articles: true,
            ..Config::default()
        };
        self.scan = Suspended::new(self.shelf.scratch.len(), config).filter(|_| !card.is_read_only());
        self.scan_tags = TagState::new();
        let state = if self.scan.is_some() { Scan::Looking(0) } else { Scan::Failed };
        self.deck.with(|f| f.scan = state);
    }

    /// Puts the scan down so that it can go on after anything but a restart.
    pub(crate) async fn pause_scan<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) {
        let Some(scan) = &mut self.scan else { return };
        let (handles, scratch) = (&mut self.scan_handles, &mut self.shelf.scratch);
        let ok = poll_fn(|cx| {
            let io = CardIo::new_in(card, cx, handles, Mode::Write { alt: false }, LIBRARY_DIR);
            let ok = scan.pause_in(scratch, &mut io.store()).is_ok();
            Poll::Ready(io.close_all().is_ok() && ok)
        })
        .await;
        if !ok {
            self.end_scan(Scan::Failed);
        }
    }

    fn end_scan(&mut self, state: Scan) {
        (self.scan, self.scan_handles, self.ending) = (None, Handles::new(), false);
        self.deck.with(|f| f.scan = state);
        if state == Scan::Failed {
            self.complain(Complaint::NotWritten, "");
        }
    }

    /// One piece of it. True if there was one.
    pub(crate) async fn scan<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> bool {
        let (looked, state) = self.deck.with(|f| (f.looked, f.scan));
        if self.scan.is_none() && looked && !self.scanned {
            // Each folder in a step of its own: a new one is filled with zeros.
            if !card.is_read_only() {
                for dir in [&LIBRARY_DIR[..LIBRARY_DIR.rfind('/').unwrap_or(0)], LIBRARY_DIR] {
                    // Else it is there already, or what comes next tells what is wrong.
                    if card.create_dir(dir).await.is_ok() {
                        return true;
                    }
                }
            }
            self.start_scan(card);
            return true;
        }
        let Some(scan) = &mut self.scan else { return false };
        if state == Scan::Stopped {
            return false;
        }
        let (handles, scratch) = (&mut self.scan_handles, &mut self.shelf.scratch);
        if self.ending {
            let cut = scan.stats().cut;
            let closed = poll_fn(|cx| {
                let io = CardIo::new_in(card, cx, handles, Mode::Write { alt: false }, LIBRARY_DIR);
                Poll::Ready(io.close_one())
            });
            match closed.await {
                Ok(false) => {}
                Ok(true) => {
                    if cut {
                        self.complain(Complaint::TooMany, "");
                    }
                    self.end_scan(Scan::Idle);
                }
                Err(_) => self.end_scan(Scan::Failed),
            }
            return true;
        }
        let (tags, entry, old) = (&mut self.scan_tags, &mut self.entry, self.library);
        let r = poll_fn(|cx| {
            let io = CardIo::new_in(card, cx, handles, Mode::Write { alt: false }, LIBRARY_DIR);
            let r = scan.step_in(scratch, &mut io.store(), &mut CardTags::new(&io, tags, entry), PIECE);
            let s = scan.stats();
            let same = scan.library().is_none()
                && old.is_some_and(|l| l.tracks() == s.tracks && s.read == 0 && l.ignores_articles());
            let done = match &r {
                Ok(Progress::Scanning { .. }) => false,
                // Nothing was read anew and nothing is missing: the tables are
                // right as they are.
                Ok(Progress::Indexing { .. }) => same,
                _ => true,
            };
            if r.is_err() && !matches!(r, Err(Error::Io(hand_fs::Error::Again))) {
                // It has failed already.
                _ = io.close_all();
            }
            Poll::Ready(r.map(|p| (p, done)))
        })
        .await;
        // The new library is complete before the scan is over: what still comes
        // removes the old one.
        if r.is_ok()
            && let Some(l) = self.scan.as_ref().and_then(Suspended::library)
            && self.library.is_none_or(|old| old.generation() != l.generation())
        {
            self.handles = Handles::new();
            self.set_library(Some(l));
        }
        match r {
            Ok((Progress::Done(_), _) | (_, true)) => {
                self.ending = true;
            }
            Ok((Progress::Scanning { tracks, .. }, _)) => self.deck.with(|f| f.scan = Scan::Looking(tracks)),
            Ok((Progress::Indexing { stage, stages }, _)) => {
                let percent = u32::from(stage) * 100 / u32::from(stages.max(1));
                self.deck.with(|f| f.scan = Scan::Sorting(percent as u8));
            }
            Err(Error::Io(hand_fs::Error::Again)) => {}
            Err(_) => self.end_scan(Scan::Failed),
        }
        true
    }
}

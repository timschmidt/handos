//! Pictures on the card.
//!
//! Two halves. [`Gallery`] is what the screens see: the list, the small
//! pictures and the large one. It says what it lacks ([`Gallery::want`]).
//! [`Darkroom`] makes that from the file, which takes from a tenth of a second
//! to several seconds, so on the device it belongs into a task of its own. It
//! has the card only while it reads or writes a piece.
//! Small pictures are kept on the card.

use crate::Work;
use crate::joined::User;
use crate::listing::{NextList, Slot};
use crate::put::{Cards, Failed};
use core::cell::Cell;
use hand_apps::services::{DateTime, Listing, PICTURE, Picture, Pictures, THUMB};
use hand_fs::{BlockDevice, DirCursor, DirEntry, Error, File, Locator, OpenMode, Volume};
use hand_image::dither::{self, diffuse};
use hand_image::thumb::{CacheFile, CacheKind, ThumbKey, ThumbMeta, crc32};
use hand_image::{ByteSource, Decoder, Fit, Info, Options, Placement, Scaler, Step, Target};
use hand_stream::StreamRing;
use hand_ui::Str;

/// Pictures that the list has room for: the newest.
pub const ROWS: usize = 600;
/// Folders that they may be in.
const FOLDERS: usize = 32;
/// How deep below the card's root.
const DEPTH: usize = 5;
/// Where they are looked for.
const ROOTS: [&str; 2] = ["/Pictures", "/DCIM"];
/// How often in a row a picture is made that the card does not give.
const TRIES: u8 = 3;
/// Entries that one step reads.
const AT_ONCE: usize = 24;
/// Small pictures in memory: the page that is shown, and one more.
const SMALL: usize = 18;
const SIDE: usize = THUMB as usize;
const W: usize = PICTURE.0 as usize;
const H: usize = PICTURE.1 as usize;

const KINDS: [&str; 6] = ["jpg", "jpeg", "png", "bmp", "gif", "qoi"];
const HIDDEN: u8 = 0x02 | 0x04;
const CACHE: CacheKind =
    CacheKind { dir: "/.handos/cache/thumbs", prefix: b'Q', w: THUMB as u8, h: THUMB as u8, buckets: 64, slots: 64 };

type Path = Str<192>;
type SmallBits = [[u32; 3]; SIDE];
type LargeBits = [[u32; W.div_ceil(32)]; H];

/// A picture's file, as it was when the folder was read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Shot {
    at: Locator,
    bytes: u64,
    changed: u32,
}

const NONE: Shot = Shot { at: Locator { dir: 0, index: u32::MAX }, bytes: 0, changed: 0 };

#[derive(Clone, Copy)]
struct Row {
    shown: Picture,
    shot: Shot,
    folder: u8,
}

/// Folders that have pictures, or may have.
struct Places {
    all: [Path; FOLDERS],
    len: usize,
}

struct Small {
    of: Shot,
    /// The card did not give it. What is shown is no judgement on the file.
    missed: bool,
    bits: SmallBits,
}

/// The large part, for PSRAM: 87 KB.
pub struct Roll {
    rows: [Row; ROWS],
    /// Those of the rows, and those that are being read.
    places: [Places; 2],
    small: [Small; SMALL],
    large: LargeBits,
}

impl Roll {
    #[must_use]
    pub fn new() -> Self {
        Self {
            rows: [Row { shown: Picture::default(), shot: NONE, folder: 0 }; ROWS],
            places: [const { Places { all: [Path::new(); FOLDERS], len: 0 } }; 2],
            small: [const { Small { of: NONE, missed: false, bits: [[0; 3]; SIDE] } }; SMALL],
            large: [[0; W.div_ceil(32)]; H],
        }
    }
}

impl Default for Roll {
    fn default() -> Self {
        Self::new()
    }
}

/// Something to make in the [`Darkroom`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Job {
    shot: Shot,
    large: bool,
}

/// See the [module's](self) description.
pub struct Gallery<'m> {
    roll: &'m mut Roll,
    len: usize,
    /// Which of the two sets of folders is that of the rows.
    side: usize,
    has_card: bool,
    listed: bool,
    /// The folders shall be read, again or for the first time.
    scan: bool,
    /// Which folder is being read, and where in it.
    walk: Option<(usize, Option<DirCursor>)>,
    /// Pictures that were seen so far.
    seen: usize,
    /// Only this folder, if one is given; and the file in it that somebody
    /// asked for.
    only: Option<Path>,
    asked: Option<u32>,
    entry: DirEntry,
    /// What the large picture is of, and whether it could be read.
    large: (Shot, bool),
    /// What the card did not give the last time, and how often.
    missed: Option<(Job, u8)>,
    want_small: Cell<Option<usize>>,
    want_large: Cell<Option<usize>>,
}

impl<'m> Gallery<'m> {
    #[must_use]
    pub fn new(roll: &'m mut Roll) -> Self {
        Self {
            roll,
            len: 0,
            side: 0,
            has_card: false,
            listed: false,
            scan: false,
            walk: None,
            seen: 0,
            only: None,
            asked: None,
            entry: DirEntry::new(),
            large: (NONE, false),
            missed: None,
            want_small: Cell::new(None),
            want_large: Cell::new(None),
        }
    }

    /// There is a card now, perhaps another one; or there is none.
    pub fn set_card(&mut self, there: bool) {
        (self.has_card, self.listed, self.scan, self.walk) = (there, false, false, None);
        (self.only, self.asked, self.large) = (None, None, (NONE, false));
        (self.len, self.seen) = (0, 0);
        for s in &mut self.roll.small {
            s.of = NONE;
        }
    }

    /// Somebody comes to look: what the card did not give is tried again.
    fn forget_missed(&mut self) {
        self.missed = None;
        if !self.large.1 {
            self.large.0 = NONE;
        }
        for s in self.roll.small.iter_mut().filter(|s| s.missed) {
            (s.of, s.missed) = (NONE, false);
        }
    }

    /// Files have changed. If pictures were listed before, they are looked
    /// for again.
    pub fn look_again(&mut self) {
        if self.listed || self.walk.is_some() {
            (self.scan, self.walk) = (true, None);
        }
    }

    /// Lists only this folder, and finds the file with this index in it.
    pub fn show_folder(&mut self, path: &str, index: u32) {
        self.forget_missed();
        self.asked = Some(index);
        let path: Path = path.into();
        if self.only != Some(path) || !self.listed {
            self.only = Some(path);
            self.begin();
        }
    }

    fn begin(&mut self) {
        (self.listed, self.scan, self.walk) = (false, true, None);
        (self.len, self.seen) = (0, 0);
    }

    fn row(&self, i: usize) -> Option<&Row> {
        self.roll.rows[..self.len].get(i)
    }

    /// Takes a picture out of the list. Its folder, its index there and its
    /// name, by which the file can be deleted.
    pub fn take_out(&mut self, i: usize) -> Option<(&str, u32, &str)> {
        let Row { shown, shot, folder } = *self.row(i)?;
        self.roll.rows.copy_within(i + 1..self.len, i);
        self.len -= 1;
        // The place is free now, and outside of what is shown.
        let kept = &mut self.roll.rows[self.len];
        kept.shown = shown;
        Some((&self.roll.places[self.side].all[usize::from(folder)], shot.at.index & !(1 << 31), &kept.shown.name))
    }

    /// Folders are being read, or shall be.
    pub(crate) fn is_reading(&self) -> bool {
        self.scan || self.walk.is_some()
    }

    /// One short piece of reading folders.
    pub async fn step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, next: &mut NextList<'_>) -> Work {
        if !self.has_card {
            return Work::Idle;
        }
        let Roll { rows, places, .. } = &mut *self.roll;
        let places = &mut places[1 - self.side];
        if self.scan || (self.walk.is_some() && !next.is_of(User::Gallery)) {
            if !next.begin(User::Gallery) {
                return Work::Idle;
            }
            (self.scan, self.seen) = (false, 0);
            let roots = self.only.as_ref().map_or(&ROOTS[..], |_| &[]);
            for (to, r) in places.all.iter_mut().zip(roots) {
                *to = (*r).into();
            }
            places.len = roots.len();
            if let Some(p) = self.only {
                (places.all[0], places.len) = (p, 1);
            }
            self.walk = Some((0, None));
        }
        let Some((i, at)) = &mut self.walk else { return Work::Idle };
        if *i < places.len {
            let path = places.all[*i];
            let path = if path.is_empty() { "/" } else { path.as_str() };
            // A folder that is not there or cannot be read has no pictures.
            let more = match at {
                None => {
                    *at = card.open_dir(path).await.ok();
                    at.is_some()
                }
                Some(at) => {
                    let deep = self.only.is_none().then_some(*i);
                    read_some(card, at, next, places, *i, deep, &mut self.entry).await.unwrap_or(false)
                }
            };
            if !more {
                (*i, *at) = (*i + 1, None);
            }
            self.seen = next.all().len();
            return Work::More;
        }
        let list = next.all();
        list.sort_unstable_by(|a, b| b.more[0].cmp(&a.more[0]).then_with(|| b.name.as_str().cmp(&a.name)));
        for (to, s) in rows.iter_mut().zip(&*list) {
            *to = row_of(s);
        }
        (self.walk, self.len) = (None, list.len());
        self.side = 1 - self.side;
        self.listed = true;
        Work::Changed
    }

    /// What the screens lack most. It stays the same until it is
    /// [done](Gallery::done) or somebody looks at something else.
    #[must_use]
    pub fn want(&self) -> Option<Job> {
        let job = |i: &Cell<Option<usize>>, large| Some(Job { shot: self.row(i.get()?)?.shot, large });
        job(&self.want_large, true).or_else(|| job(&self.want_small, false))
    }

    /// Takes over what the darkroom made; `None` if it cannot be shown.
    pub fn done(&mut self, job: &Job, made: Option<&Darkroom>) {
        self.missed = None;
        self.keep(job, made, false);
    }

    /// The darkroom has not got the whole file. It is wanted again, but not
    /// without end: then it counts as one that cannot be shown, until somebody
    /// opens the pictures again.
    pub fn missed(&mut self, job: &Job) {
        let n = self.missed.filter(|m| m.0 == *job).map_or(1, |m| m.1 + 1);
        self.missed = (n < TRIES).then_some((*job, n));
        if n >= TRIES {
            self.keep(job, None, true);
        }
    }

    fn keep(&mut self, job: &Job, made: Option<&Darkroom>, missed: bool) {
        let ok = made.is_some();
        if job.large {
            self.large = (job.shot, ok);
            self.want_large.set(None);
            match made {
                Some(from) => pack(&from.work[..W * H], W, &mut self.roll.large),
                None => self.roll.large = [[0; _]; H],
            }
            return;
        }
        let i = self.want_small.take().unwrap_or(0);
        let rows = &self.roll.rows[..self.len];
        // In place of the one that is farthest from here.
        let far = |s: &Small| match rows.iter().position(|r| r.shot == s.of) {
            Some(j) if s.of != job.shot => j.abs_diff(i),
            _ => usize::MAX,
        };
        let Some(to) = self.roll.small.iter_mut().max_by_key(|s| far(s)) else { return };
        (to.of, to.missed) = (job.shot, missed);
        match made {
            Some(from) => pack(&from.work[..SIDE * SIDE], SIDE, &mut to.bits),
            None => to.bits = [[0; 3]; SIDE],
        }
        for (y, row) in to.bits.iter_mut().enumerate() {
            for x in 0..SIDE {
                let cross = !ok && (x == y || x + y == SIDE - 1);
                if cross || edge(x, y) {
                    row[x / 32] |= 1 << (31 - x % 32);
                }
            }
        }
    }
}

fn edge(x: usize, y: usize) -> bool {
    x == 0 || y == 0 || x == SIDE - 1 || y == SIDE - 1
}

/// Greys of 0 and 255 to bits, black as ones from the left.
fn pack<const N: usize>(grey: &[u8], width: usize, out: &mut [[u32; N]]) {
    for (row, bits) in grey.chunks(width).zip(out) {
        *bits = [0; N];
        for (x, g) in row.iter().enumerate() {
            bits[x / 32] |= u32::from(*g < 128) << (31 - x % 32);
        }
    }
}

/// Reads the next entries of folder `i`. False at its end. `deep`: folders in
/// it are read as well.
async fn read_some<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    at: &mut DirCursor,
    next: &mut NextList<'_>,
    places: &mut Places,
    i: usize,
    deep: Option<usize>,
    e: &mut DirEntry,
) -> Result<bool, Error<D::Error>> {
    for _ in 0..AT_ONCE {
        match card.read_dir_step(at, e).await {
            Err(Error::Again) => break,
            Ok(true) => {}
            Ok(false) => return Ok(false),
            Err(e) => return Err(e),
        }
        if e.name().starts_with('.') || e.attributes() & HIDDEN != 0 {
            continue;
        }
        if e.is_dir() {
            let mut path = places.all[i];
            let whole = path.len() + 1 + e.name().len();
            path.push_str("/");
            path.push_str(e.name());
            let room = places.len < FOLDERS && path.len() == whole;
            if deep.is_some() && room && path.matches('/').count() <= DEPTH {
                places.all[places.len] = path;
                places.len += 1;
            }
            continue;
        }
        let kind = e.name().rsplit_once('.').map_or("", |n| n.1);
        if !KINDS.iter().any(|k| kind.eq_ignore_ascii_case(k)) {
            continue;
        }
        let Shot { at, bytes, changed } = shot_of(e);
        let new =
            Slot { name: e.name().into(), size: bytes, index: at.index, more: [changed, at.dir], folder: i as u8 };
        next.push_newer(new, ROWS, |s| s.more[0]);
    }
    Ok(true)
}

fn row_of(s: &Slot) -> Row {
    let [changed, dir] = s.more;
    let t = hand_fs::DateTime::from_fat((changed >> 16) as u16, changed as u16, 0);
    let time = DateTime { year: t.year, month: t.month, day: t.day, hour: t.hour, minute: t.minute, weekday: 0 };
    let shown = Picture { name: s.name.as_str().into(), at: time.moment() };
    Row { shown, shot: Shot { at: Locator { dir, index: s.index }, bytes: s.size, changed }, folder: s.folder }
}

fn shot_of(e: &DirEntry) -> Shot {
    let (date, time) = e.modified().to_fat();
    Shot { at: e.locator(), bytes: e.size(), changed: u32::from(date) << 16 | u32::from(time) }
}

impl Pictures for Gallery<'_> {
    fn look_for_pictures(&mut self) {
        self.asked = None;
        self.forget_missed();
        if self.has_card && (self.only.take().is_some() || (!self.listed && self.walk.is_none())) {
            self.begin();
        }
    }
    fn picture_list(&self) -> Listing {
        match () {
            () if !self.has_card => Listing::NoCard,
            () if self.listed => Listing::Ready,
            () => Listing::Looking(self.seen as u16),
        }
    }
    /// The files are those of [`Folder`](crate::folder::Folder);
    /// [`Joined`](crate::joined::Joined) asks it.
    fn picture_of_file(&mut self, _: usize) {}
    fn asked_picture(&self) -> Option<usize> {
        let index = self.asked.filter(|_| self.listed)?;
        self.roll.rows[..self.len].iter().position(|r| r.shot.at.index & !(1 << 31) == index)
    }
    fn pictures(&self) -> usize {
        self.len
    }
    fn picture(&self, i: usize) -> Option<Picture> {
        self.row(i).map(|r| r.shown)
    }
    fn thumb_row(&self, i: usize, y: i32) -> [u32; 3] {
        let (Some(r), Ok(y @ 0..SIDE)) = (self.row(i), usize::try_from(y)) else { return [0; 3] };
        if let Some(s) = self.roll.small.iter().find(|s| s.of == r.shot) {
            return s.bits[y];
        }
        // The first one that is missing on the page that is shown now.
        if self.want_small.get().is_none_or(|w| i < w || w + 9 <= i) {
            self.want_small.set(Some(i));
        }
        let mut frame = [0; 3];
        for x in (0..SIDE).filter(|x| edge(*x, y)) {
            frame[x / 32] |= 1 << (31 - x % 32);
        }
        frame
    }
    fn picture_shown(&self, i: usize) -> Option<bool> {
        let shot = self.row(i)?.shot;
        if self.large.0 == shot {
            return Some(self.large.1);
        }
        self.want_large.set(Some(i));
        None
    }
    fn picture_row(&self, i: usize, y: i32) -> [u32; 8] {
        let y = usize::try_from(y).unwrap_or(usize::MAX);
        let row = self.roll.large.get(y).filter(|_| self.picture_shown(i) == Some(true));
        row.copied().unwrap_or_default()
    }
    /// The folder's work, by [`Gallery::take_out`].
    fn trash_picture(&mut self, _: usize) -> Option<u32> {
        None
    }
}

/// Memory for the decoders: enough for photographs of 12 megapixels.
const ARENA: usize = 256 * 1024;
const RING: usize = 16 * 1024;

/// What a picture is made in, for PSRAM: 394 KB. Only numbers, so it can lie
/// where something else was before.
pub struct Darkroom {
    arena: [u8; ARENA],
    ring: [u8; RING],
    /// The large picture in 256 greys.
    grey: [u8; W * H],
    /// The last picture in black and white.
    work: [u8; W * H],
    lines: [u32; Scaler::need_words(if W > H { W } else { H })],
    errors: [i16; dither::need_words(W)],
}

impl Darkroom {
    #[must_use]
    pub fn new() -> Self {
        Self {
            arena: [0; ARENA],
            ring: [0; RING],
            grey: [255; W * H],
            work: [255; W * H],
            lines: [0; _],
            errors: [0; _],
        }
    }

    /// The last large picture, 255 for white, in rows of [`PICTURE`]'s width:
    /// for a panel that shows greys.
    #[must_use]
    pub fn grey(&self) -> &[u8] {
        &self.grey
    }

    /// Makes what the [`Gallery`] wants. False if it cannot be shown. `None` if
    /// the card did not give the file, if there is another card, or if `pause`
    /// said that nobody wants it any more. That one is asked between two pieces
    /// of work, each of some milliseconds, and lets others go on there.
    pub async fn develop(&mut self, cards: &mut impl Cards, job: &Job, pause: impl AsyncFn() -> bool) -> Option<bool> {
        let ok = self.try_develop(cards, job, pause).await.ok().flatten()?;
        let (width, from) = if job.large { (W, &self.grey[..]) } else { (SIDE, &self.arena[..SIDE * SIDE]) };
        if ok {
            let work = &mut self.work[..from.len()];
            work.copy_from_slice(from);
            diffuse(work, width, 2, &mut self.errors);
        }
        Some(ok)
    }

    async fn try_develop(
        &mut self,
        cards: &mut impl Cards,
        job: &Job,
        pause: impl AsyncFn() -> bool,
    ) -> Result<Option<bool>, Failed> {
        let entry = &mut DirEntry::new();
        let small = &mut self.arena[..SIDE * SIDE];
        // What is kept already takes one look.
        let (key, kept) = cards
            .with(async |card| {
                card.open_locator(job.shot.at, entry).await?;
                if shot_of(entry) != job.shot {
                    // Another file has this place now. A new list is on its way.
                    return Err(Failed::Path);
                }
                let key = key(card.serial(), entry);
                if !job.large
                    && let Ok(f) = open_bucket(card, &key, false).await
                    && let Ok(Some(m)) = CACHE.lookup(&mut Bucket(card, f), &key, small).await
                {
                    return Ok((key, Some(m.orig_w != 0)));
                }
                Ok((key, None))
            })
            .await?;
        if let Some(ok) = kept {
            return Ok(Some(ok));
        }
        let Some(made) = self.decode(cards, entry, job.large, pause).await? else { return Ok(None) };
        // A card that is full or write-protected keeps no small pictures.
        if let Some(meta) = made.filter(|_| !job.large) {
            let small = &self.arena[..SIDE * SIDE];
            cards
                .with(async |card| {
                    let f = open_bucket(card, &key, true).await?;
                    let mut b = Bucket(card, f);
                    _ = CACHE.store(&mut b, &key, &meta, small).await;
                    let Bucket(card, f) = b;
                    _ = card.close(f).await;
                    Ok(())
                })
                .await
                .or_else(|e| if e == Failed::NoCard { Err(e) } else { Ok(()) })?;
        }
        Ok(Some(made.is_some()))
    }

    /// Reads the picture of this entry into `grey`, or a small one to the
    /// beginning of `arena`. `None` if `pause` ended it, and in it `None` if
    /// that is no picture.
    async fn decode(
        &mut self,
        cards: &mut impl Cards,
        entry: &DirEntry,
        large: bool,
        pause: impl AsyncFn() -> bool,
    ) -> Result<Option<Option<ThumbMeta>>, Failed> {
        let mut f = cards.with(async |card| Ok(card.open_entry(entry)?)).await?;
        let (small, arena) = self.arena.split_at_mut(SIDE * SIDE);
        let (buf, w, h, fit) =
            if large { (&mut self.grey[..], W, H, Fit::Contain) } else { (small, SIDE, SIDE, Fit::Cover) };
        let place = Placement { fit, upscale: !large, ..Placement::fit(w as u16, h as u16) };
        let out = Target { buf, stride: w, x: 0, y: 0 };
        let Ok(mut to) = Scaler::new(&mut self.lines, place, out) else { return Ok(Some(None)) };
        to.clear();
        let mut from = StreamRing::new(&mut self.ring);
        from.reset(Some(f.size()));
        let mut decoder = Decoder::new(arena, Options { background: [255; 3] });
        let whole = loop {
            match decoder.step(&mut from, &mut to) {
                Ok(Step::Done) => break true,
                Ok(Step::Progress) => {}
                Ok(Step::NeedData(n)) => {
                    while from.available() < n && !from.at_end() {
                        let Some(s) = from.space(1, RING) else { return Ok(Some(None)) };
                        let t = s.target;
                        if let Some(p) = s.seek {
                            f.set_position(p);
                        }
                        let read = async |card: &mut Volume<'_, _>| match card.reach(&mut f).await {
                            // It is somebody else's turn, and then ours again.
                            Err(Error::Again) => Ok(None),
                            there => {
                                there?;
                                Ok(Some(card.read(&mut f, s.buf).await?))
                            }
                        };
                        match cards.with(read).await? {
                            None => {}
                            Some(0) => from.end(t),
                            Some(n) => from.wrote(t, n),
                        }
                    }
                }
                Err(_) => break false,
            }
            if pause().await {
                return Ok(None);
            }
        };
        // Of a file that is cut off, the upper part is better than nothing.
        if !whole && to.layout().ow == 0 {
            return Ok(Some(None));
        }
        let short = |v: u32| u16::try_from(v).unwrap_or(u16::MAX);
        let meta = |i: Info| ThumbMeta { orig_w: short(i.width), orig_h: short(i.height), approximate: !whole };
        Ok(Some(decoder.info().map(meta)))
    }
}

impl Default for Darkroom {
    fn default() -> Self {
        Self::new()
    }
}

fn key(serial: u32, e: &DirEntry) -> ThumbKey {
    let Shot { at, bytes, changed } = shot_of(e);
    let mut locator = [0; 16];
    let name = crc32(0, e.name().as_bytes());
    for (to, v) in locator.as_chunks_mut::<4>().0.iter_mut().zip([serial, at.dir, at.index, name]) {
        *to = v.to_le_bytes();
    }
    let (w, h) = (CACHE.w, CACHE.h);
    ThumbKey { locator, file_size: bytes, mtime: changed, part: 0, w, h, rotation: 1, reserved: 0 }
}

async fn open_bucket<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    key: &ThumbKey,
    make: bool,
) -> Result<File, Error<D::Error>> {
    let name = CACHE.file_name(CACHE.bucket(key));
    let mut path: Str<48> = CACHE.dir.into();
    path.push_str("/");
    path.push_str(core::str::from_utf8(&name).unwrap_or(""));
    if !make {
        return card.open(&path, OpenMode::Read).await;
    }
    for (i, _) in path.match_indices('/').skip(1) {
        match card.create_dir(&path[..i]).await {
            Ok(()) | Err(Error::AlreadyExists) => {}
            Err(e) => return Err(e),
        }
    }
    card.open(&path, OpenMode::Create).await
}

/// A file of small pictures.
struct Bucket<'v, 'c, D: BlockDevice>(&'v mut Volume<'c, D>, File);

impl<D: BlockDevice> CacheFile for Bucket<'_, '_, D> {
    type Error = Error<D::Error>;
    async fn read_at(&mut self, off: u32, buf: &mut [u8]) -> Result<usize, Self::Error> {
        self.1.set_position(off.into());
        self.0.read_exact_or_eof(&mut self.1, buf).await
    }
    async fn write_at(&mut self, off: u32, data: &[u8]) -> Result<(), Self::Error> {
        self.1.set_position(off.into());
        self.0.write(&mut self.1, data).await.map(|_| ())
    }
}

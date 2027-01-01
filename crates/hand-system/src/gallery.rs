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
use crate::png;
use crate::put::{Cards, Failed};
use core::cell::Cell;
use hand_apps::services::{DateTime, Listing, Look, PICTURE, Picture, Pictures, THUMB};
use hand_fs::{BlockDevice, DirCursor, DirEntry, Error, File, Locator, OpenMode, Volume};
use hand_image::dither::{self, diffuse};
use hand_image::thumb::{CacheFile, CacheKind, ThumbKey, ThumbMeta, crc32};
use hand_image::{ByteSource, Decoder, Fit, Info, Options, Orient, Placement, Scaler, Step, Target};
use hand_stream::StreamRing;
use hand_ui::{Fill, Str};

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
/// Words of a small picture, and of all of them.
const SMALL_WORDS: usize = SIDE.div_ceil(32) * SIDE;
const ALL_SMALL: usize = SMALL * SMALL_WORDS;
/// Words of a large one that is seen as a whole, and those that one which was
/// brought nearer may have: it takes the place of the small ones, too. With
/// them there is a third of a screen around what is seen, so a finger can move
/// it a little before the file has to be read again.
const WHOLE_WORDS: usize = W.div_ceil(32) * H;
const WORDS: usize = ALL_SMALL + WHOLE_WORDS;
/// The longest side of a part that was brought nearer, and the height that it
/// has at least if the picture is large enough.
const LONGEST: i32 = 640;
const TALL: i32 = 400;
/// Of a picture for a message: a quarter of a minute by a slow LoRa link.
const MAIL_SIDE: u32 = 192;
const MAIL_BYTES: usize = 3_800;

/// A picture's file, as it was when the folder was read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Shot {
    at: Locator,
    bytes: u64,
    changed: u32,
}

/// The folder of pictures that came with a message: their index is its number. No card has one with this number.
const LETTERS: u32 = u32::MAX;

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

/// What of a large picture was made, and how large.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Part {
    turn: u8,
    /// Width and height of the whole picture at this size, in dots.
    paper: (i32, i32),
    /// Where this part begins on it: before it, if it has a margin.
    at: (i32, i32),
    /// Width and height of the part.
    size: (i32, i32),
    /// The same in pixels of the turned picture: place and size.
    pixels: [u32; 4],
}

impl Part {
    const NONE: Self = Self { turn: 0, paper: (0, 0), at: (0, 0), size: (0, 0), pixels: [0; 4] };

    /// All of it, in the middle of the screen's area.
    fn whole(turn: u8, size: (u32, u32)) -> Self {
        let look = Look { turn, ..Look::WHOLE };
        let (x, y) = look.corner(size);
        Self { turn, paper: look.paper(size), at: (-x, -y), size: PICTURE, pixels: [0; 4] }
    }

    /// What is seen, and as much around it as there is room for.
    fn around(look: Look, size: (u32, u32)) -> Self {
        let (paper, corner) = (look.paper(size), look.corner(size));
        let size = if look.turn.is_multiple_of(2) { size } else { (size.1, size.0) };
        let words = |w: i32| (w + 31) / 32;
        let h = paper.1.min(TALL);
        let w = paper.0.min(WORDS as i32 / h * 32).min(LONGEST);
        let h = paper.1.min(WORDS as i32 / words(w)).min(LONGEST);
        // From whole pixels to whole pixels, or what is made would not lie
        // where it belongs.
        let one = |corner: i32, side: i32, paper: i32, long: i32, size: u32| {
            let from = (side / 2 - corner - long / 2).clamp(0, paper - long);
            let (paper, size) = (i64::from(paper), i64::from(size));
            let first = (i64::from(from) * size + paper - 1) / paper;
            let end = (i64::from(from + long) * size / paper).max(first + 1);
            let dots = |v: i64| (v * paper + size / 2) / size;
            (dots(first) as i32, (dots(end) - dots(first)).max(1) as i32, first as u32, (end - first) as u32)
        };
        let x = one(corner.0, PICTURE.0, paper.0, w, size.0);
        let y = one(corner.1, PICTURE.1, paper.1, h, size.1);
        Self { turn: look.turn, paper, at: (x.0, y.0), size: (x.1, y.1), pixels: [x.2, y.2, x.3, y.3] }
    }

    /// All of it, in the size in which it goes into a message: no side is longer than [`MAIL_SIDE`], and the file
    /// has no more than [`MAIL_BYTES`].
    fn for_mail(turn: u8, size: (u32, u32)) -> Self {
        let (w, h) = if turn.is_multiple_of(2) { size } else { (size.1, size.0) };
        let high = |to: u32| (u64::from(to) * u64::from(h) / u64::from(w.max(1))).max(1) as u32;
        let fits = |to: &u32| high(*to) <= MAIL_SIDE && png::size(*to as usize, high(*to) as usize) <= MAIL_BYTES;
        let to = (1..=w.clamp(1, MAIL_SIDE)).rev().find(fits).unwrap_or(1);
        let paper = (to as i32, high(to).min(MAIL_SIDE) as i32);
        Self { turn, paper, at: (0, 0), size: paper, pixels: [0, 0, w, h] }
    }

    /// It has all that is seen so, at its size.
    fn shows(&self, look: Look, size: (u32, u32)) -> bool {
        let (paper, corner) = (look.paper(size), look.corner(size));
        let one = |corner: i32, side: i32, paper: i32, at: i32, long: i32| {
            (-corner).max(0) >= at && (side - corner).min(paper) <= at + long
        };
        (self.turn, self.paper) == (look.turn, paper)
            && one(corner.0, PICTURE.0, paper.0, self.at.0, self.size.0)
            && one(corner.1, PICTURE.1, paper.1, self.at.1, self.size.1)
    }

    /// Words of a row.
    fn stride(&self) -> usize {
        self.size.0 as usize / 32 + usize::from(self.size.0 % 32 != 0)
    }
}

/// The large picture that there is.
struct Large {
    of: Shot,
    /// Whether it could be read.
    ok: bool,
    /// Its pixels, before anybody turns it.
    size: (u32, u32),
    part: Part,
}

const NO_LARGE: Large = Large { of: NONE, ok: false, size: (1, 1), part: Part::NONE };

/// The large part, for PSRAM: 87 KB.
pub struct Roll {
    rows: [Row; ROWS],
    /// Those of the rows, and those that are being read.
    places: [Places; 2],
    small: [Shot; SMALL],
    /// The pixels: those of the small ones and then the large one, or a part of
    /// a large one alone.
    bits: [u32; WORDS],
}

impl Roll {
    #[must_use]
    pub fn new() -> Self {
        Self {
            rows: [Row { shown: Picture::default(), shot: NONE, folder: 0 }; ROWS],
            places: [const { Places { all: [Path::new(); FOLDERS], len: 0 } }; 2],
            small: [NONE; SMALL],
            bits: [0; WORDS],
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
    what: What,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum What {
    Small,
    /// Turned so often. Nobody has to know how large the picture is for it.
    Whole(u8),
    Near(Part),
}

/// The large picture that somebody wants to see.
#[derive(Clone, Copy)]
enum Wish {
    /// The one in this row.
    Row(usize, Look),
    /// The same, turned so often, as it would go into a message.
    Mail(usize, u8),
    /// That of a message.
    Letter(u32),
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
    large: Large,
    /// What the card did not give the last time, and how often.
    missed: Option<(Job, u8)>,
    /// Small ones that the card did not give. What is shown of them is no
    /// judgement on the file.
    missed_small: [bool; SMALL],
    want_small: Cell<Option<usize>>,
    want_large: Cell<Option<Wish>>,
    /// The message whose picture was laid out for the darkroom.
    laid: Option<u32>,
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
            large: NO_LARGE,
            missed: None,
            missed_small: [false; SMALL],
            want_small: Cell::new(None),
            want_large: Cell::new(None),
            laid: None,
        }
    }

    /// There is a card now, perhaps another one; or there is none.
    pub fn set_card(&mut self, there: bool) {
        (self.has_card, self.listed, self.scan, self.walk) = (there, false, false, None);
        (self.only, self.asked, self.large) = (None, None, NO_LARGE);
        (self.len, self.seen) = (0, 0);
        self.roll.small = [NONE; SMALL];
    }

    /// Somebody comes to look: what the card did not give is tried again.
    fn forget_missed(&mut self) {
        self.missed = None;
        if !self.large.ok {
            self.large.of = NONE;
        }
        for (s, missed) in self.roll.small.iter_mut().zip(&mut self.missed_small).filter(|s| *s.1) {
            (*s, *missed) = (NONE, false);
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
        let wish = self.want_large.get();
        if let Some(Wish::Letter(n)) = wish {
            let job = Job { shot: letter(n), what: What::Whole(0) };
            return self.laid.filter(|l| *l == n).map(|_| job);
        }
        if let Some(Wish::Row(i, _) | Wish::Mail(i, _)) = wish
            && let Some(Row { shot, .. }) = self.row(i)
        {
            let size = Some(self.large.size).filter(|_| self.large.ok && self.large.of == *shot);
            let what = match (wish, size) {
                (Some(Wish::Mail(_, turn)), Some(size)) => What::Near(Part::for_mail(turn, size)),
                (Some(Wish::Row(_, look)), Some(size)) if look.is_near() => What::Near(Part::around(look, size)),
                (Some(Wish::Row(_, Look { turn, .. }) | Wish::Mail(_, turn)), _) => What::Whole(turn),
                _ => What::Whole(0),
            };
            return Some(Job { shot: *shot, what });
        }
        Some(Job { shot: self.row(self.want_small.get()?)?.shot, what: What::Small })
    }

    /// The message whose picture is to be laid out, where [`Cards::letter`] finds it.
    pub(crate) fn lacks(&self) -> Option<u32> {
        match self.want_large.get() {
            Some(Wish::Letter(n)) if self.laid != Some(n) => Some(n),
            _ => None,
        }
    }

    pub(crate) fn has_laid(&mut self, number: u32) {
        self.laid = Some(number);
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
        self.laid = None;
        let n = self.missed.filter(|m| m.0 == *job).map_or(1, |m| m.1 + 1);
        self.missed = (n < TRIES).then_some((*job, n));
        if n >= TRIES {
            self.keep(job, None, true);
        }
    }

    fn keep(&mut self, job: &Job, made: Option<&Darkroom>, missed: bool) {
        let ok = made.is_some();
        if job.what != What::Small {
            self.want_large.set(None);
            let size = made.map_or((1, 1), |m| m.size);
            let (part, to) = match job.what {
                What::Near(p) => {
                    self.roll.small = [NONE; SMALL];
                    (p, 0)
                }
                What::Whole(turn) => (Part::whole(turn, size), ALL_SMALL),
                What::Small => return,
            };
            self.large = Large { of: job.shot, ok, size, part };
            if let Some(from) = made {
                let dots = (part.size.0 * part.size.1) as usize;
                pack(&from.grey[..dots], part.size.0 as usize, &mut self.roll.bits[to..]);
            }
            return;
        }
        if matches!(self.large, Large { part, .. } if part.pixels != [0; 4]) {
            self.large = NO_LARGE;
        }
        let i = self.want_small.take().unwrap_or(0);
        let rows = &self.roll.rows[..self.len];
        // In place of the one that is farthest from here.
        let far = |s: &Shot| match rows.iter().position(|r| r.shot == *s) {
            Some(j) if *s != job.shot => j.abs_diff(i),
            _ => usize::MAX,
        };
        let Some((to, of)) = self.roll.small.iter_mut().enumerate().max_by_key(|s| far(s.1)) else { return };
        *of = job.shot;
        let bits = &mut self.roll.bits[to * SMALL_WORDS..][..SMALL_WORDS];
        self.missed_small[to] = missed;
        match made {
            Some(from) => pack(&from.grey[..SIDE * SIDE], SIDE, bits),
            None => bits.fill(0),
        }
        for (y, row) in bits.chunks_mut(SMALL_WORDS / SIDE).enumerate() {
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

/// The picture of this message.
fn letter(number: u32) -> Shot {
    Shot { at: Locator { dir: LETTERS, index: number }, bytes: 0, changed: 0 }
}

/// Greys of 0 and 255 to bits, black as ones from the left. Each row begins
/// with a new word.
fn pack(grey: &[u8], width: usize, out: &mut [u32]) {
    for (row, bits) in grey.chunks(width).zip(out.chunks_mut(width.div_ceil(32))) {
        bits.fill(0);
        for (x, g) in row.iter().enumerate() {
            bits[x / 32] |= u32::from(*g < 128) << (31 - x % 32);
        }
    }
}

/// 32 dots of a row from column `x` on, which may lie outside.
fn word_at(row: &[u32], x: i32) -> u32 {
    let get = |i: i32| usize::try_from(i).ok().and_then(|i| row.get(i)).copied().unwrap_or(0);
    let (i, by) = (x.div_euclid(32), x.rem_euclid(32) as u32);
    get(i) << by | get(i + 1).checked_shr(32 - by).unwrap_or(0)
}

/// Ones for the columns from `a` to before `b` in the word that begins at `x`.
fn mask(x: i32, a: i32, b: i32) -> u32 {
    let from = |v: i32| u32::MAX.checked_shr((v - x).max(0) as u32).unwrap_or(0);
    from(a) & !from(b)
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
        if let Some(at) = self.roll.small.iter().position(|s| *s == r.shot) {
            return core::array::from_fn(|w| self.roll.bits[at * SMALL_WORDS + y * 3 + w]);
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
        if self.large.of == shot {
            return Some(self.large.ok);
        }
        if !matches!(self.want_large.get(), Some(Wish::Row(j, _)) if i == j) {
            self.want_large.set(Some(Wish::Row(i, Look::WHOLE)));
        }
        None
    }
    fn picture_size(&self, i: usize) -> Option<(u32, u32)> {
        (self.picture_shown(i)? && self.large.ok).then_some(self.large.size)
    }
    fn look_at_picture(&self, i: usize, look: Look) -> bool {
        // One that cannot be read does not get any sharper.
        let sharp = match self.picture_shown(i) {
            None => false,
            Some(false) => true,
            Some(true) => self.large.part.shows(look, self.large.size),
        };
        self.want_large.set((!sharp).then_some(Wish::Row(i, look)));
        sharp
    }
    fn mail_picture(&self, i: usize, turn: u8) -> Option<(i32, i32)> {
        if self.picture_shown(i) != Some(true) {
            return None;
        }
        let part = Part::for_mail(turn, self.large.size);
        let there = self.large.part == part;
        self.want_large.set((!there).then_some(Wish::Mail(i, turn)));
        there.then_some(part.size)
    }
    fn mail_picture_row(&self, y: i32) -> [u32; 6] {
        let p = &self.large.part;
        let row = usize::try_from(y).ok().filter(|_| y < p.size.1 && p.size.0 as u32 <= MAIL_SIDE);
        let row = row.and_then(|y| self.roll.bits.get(y * p.stride()..(y + 1) * p.stride()));
        core::array::from_fn(|w| row.and_then(|r| r.get(w)).copied().unwrap_or(0))
    }
    fn letter_picture(&self, number: u32) -> Option<bool> {
        if self.large.of == letter(number) {
            return Some(self.large.ok);
        }
        self.want_large.set(Some(Wish::Letter(number)));
        None
    }
    fn letter_picture_row(&self, y: i32) -> [u32; 8] {
        if self.large.of.at.dir == LETTERS { self.large_row(Look::WHOLE, y) } else { [0; 8] }
    }
    fn picture_row(&self, i: usize, look: Look, y: i32) -> [u32; 8] {
        if self.picture_shown(i) == Some(true) { self.large_row(look, y) } else { [0; 8] }
    }
    /// The next three are [`Wall`](crate::wall::Wall)'s work.
    fn set_lock_picture(&mut self, _: usize, _: Look) -> bool {
        false
    }
    fn has_lock_picture(&self) -> bool {
        false
    }
    fn lock_picture_row(&self, _: i32) -> [u32; 8] {
        [0; 8]
    }
    fn drop_lock_picture(&mut self) {}
    /// The folder's work, by [`Gallery::take_out`].
    fn trash_picture(&mut self, _: usize) -> Option<u32> {
        None
    }
}

impl Gallery<'_> {
    /// A row of the large picture that there is.
    fn large_row(&self, look: Look, y: i32) -> [u32; 8] {
        if !(0..PICTURE.1).contains(&y) || !self.large.ok {
            return [0; 8];
        }
        let Large { size, part, .. } = &self.large;
        let (paper, (left, top)) = (look.paper(*size), look.corner(*size));
        let y_on = y - top;
        if !(0..paper.1).contains(&y_on) {
            return [0; 8];
        }
        let stride = part.stride();
        let start = if part.pixels == [0; 4] { ALL_SMALL } else { 0 };
        let row = |y: i32| {
            let from = (0..part.size.1).contains(&y).then(|| start + y as usize * stride);
            from.and_then(|f| self.roll.bits.get(f..f + stride))
        };
        let lines = |x| Fill::Lines.row(x, y) & mask(x, left, left + paper.0);
        if (part.turn, part.paper) == (look.turn, paper) {
            let row = row(y_on - part.at.1);
            // What of it is there.
            let from = left + part.at.0;
            return core::array::from_fn(|w| {
                let x = w as i32 * 32;
                let Some(row) = row else { return lines(x) };
                let there = mask(x, from, from + part.size.0);
                word_at(row, x - from) & there | lines(x) & !there
            });
        }
        // Another size or another way up: the next dot, until the darkroom is
        // done.
        let turn = Orient::quarter_turns((part.turn + 4 - look.turn) % 4);
        let (w, h) = (paper.0 as u32, paper.1 as u32);
        let (tw, th) = turn.size(w, h);
        let mut out: [u32; 8] = core::array::from_fn(|w| lines(w as i32 * 32));
        for x in left.max(0)..(left + paper.0).min(PICTURE.0) {
            let (a, b) = turn.apply((x - left) as u32, y_on as u32, w, h);
            let on = |v: u32, paper: i32, of: u32, at: i32| (v * paper as u32 / of) as i32 - at;
            let (a, b) = (on(a, part.paper.0, tw, part.at.0), on(b, part.paper.1, th, part.at.1));
            if let Some(row) = row(b).filter(|_| (0..part.size.0).contains(&a)) {
                let (word, bit) = (&mut out[x as usize / 32], 1 << (31 - x % 32));
                let black = row[a as usize / 32] & 1 << (31 - a % 32) != 0;
                *word = if black { *word | bit } else { *word & !bit };
            }
        }
        out
    }
}

/// Memory for the decoders: enough for photographs of 12 megapixels.
const ARENA: usize = 256 * 1024;
const RING: usize = 16 * 1024;

/// What a picture is made in, for PSRAM: 462 KB, whatever the size of its file.
/// Only numbers, so it can lie
/// where something else was before.
pub struct Darkroom {
    arena: [u8; ARENA],
    ring: [u8; RING],
    /// The last picture: first in greys, then in black and white.
    grey: [u8; WORDS * 32],
    /// The pixels in its file, as they are seen before anybody turns it.
    size: (u32, u32),
    lines: [u32; Scaler::need_words(LONGEST as usize)],
    errors: [i16; dither::need_words(LONGEST as usize)],
}

impl Darkroom {
    #[must_use]
    pub fn new() -> Self {
        Self { arena: [0; ARENA], ring: [0; RING], grey: [0; _], size: (1, 1), lines: [0; _], errors: [0; _] }
    }

    /// Makes what the [`Gallery`] wants. False if it cannot be shown. `None` if
    /// the card did not give the file, if there is another card, or if `pause`
    /// said that nobody wants it any more. That one is asked between two pieces
    /// of work, each of some milliseconds, and lets others go on there.
    pub async fn develop(&mut self, cards: &mut impl Cards, job: &Job, pause: impl AsyncFn() -> bool) -> Option<bool> {
        let ok = self.try_develop(cards, job, pause).await.ok().flatten()?;
        if ok {
            let (w, h) = job.what.dots();
            if job.what == What::Small {
                self.grey[..w * h].copy_from_slice(&self.arena[..w * h]);
            }
            diffuse(&mut self.grey[..w * h], w, 2, &mut self.errors);
        }
        Some(ok)
    }

    async fn try_develop(
        &mut self,
        cards: &mut impl Cards,
        job: &Job,
        pause: impl AsyncFn() -> bool,
    ) -> Result<Option<bool>, Failed> {
        if job.shot.at.dir == LETTERS {
            let made = self.decode(cards, From::Letter(job.shot.at.index, 0), job.what, pause).await?;
            return Ok(made.map(|m| m.is_some()));
        }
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
                if job.what == What::Small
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
        let f = cards.with(async |card| Ok(card.open_entry(entry)?)).await?;
        let Some(made) = self.decode(cards, From::File(f), job.what, pause).await? else { return Ok(None) };
        // A card that is full or write-protected keeps no small pictures.
        if let Some(meta) = made.filter(|_| job.what == What::Small) {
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

    /// Reads this picture into `grey`, or a small one to the
    /// beginning of `arena`. `None` if `pause` ended it, and in it `None` if
    /// that is no picture.
    async fn decode(
        &mut self,
        cards: &mut impl Cards,
        mut f: From,
        what: What,
        pause: impl AsyncFn() -> bool,
    ) -> Result<Option<Option<ThumbMeta>>, Failed> {
        let (small, arena) = self.arena.split_at_mut(SIDE * SIDE);
        let (w, h) = what.dots();
        let (buf, fit, turn) = match what {
            What::Small => (small, Fit::Cover, 0),
            What::Whole(turn) => (&mut self.grey[..], Fit::Contain, turn),
            What::Near(Part { pixels: [x, y, w, h], turn, .. }) => (&mut self.grey[..], Fit::Part { x, y, w, h }, turn),
        };
        let (rotate, upscale) = (Orient::quarter_turns(turn), !matches!(what, What::Whole(_)));
        let place = Placement { fit, rotate, upscale, ..Placement::fit(w as u16, h as u16) };
        let out = Target { buf, stride: w, x: 0, y: 0 };
        let Ok(mut to) = Scaler::new(&mut self.lines, place, out) else { return Ok(Some(None)) };
        to.clear();
        let mut from = StreamRing::new(&mut self.ring);
        from.reset(match &f {
            From::File(f) => Some(f.size()),
            From::Letter(..) => None,
        });
        let mut decoder = Decoder::new(arena, Options { background: [255; 3] });
        let whole = loop {
            match decoder.step(&mut from, &mut to) {
                Ok(Step::Done) => break true,
                Ok(Step::Progress) => {}
                Ok(Step::NeedData(n)) => {
                    while from.available() < n && !from.at_end() {
                        let Some(s) = from.space(1, RING) else { return Ok(Some(None)) };
                        let t = s.target;
                        let f = match &mut f {
                            From::File(f) => f,
                            From::Letter(number, at) => {
                                *at = s.seek.map_or(*at, |p| p as usize);
                                match cards.letter(*number, *at, s.buf).ok_or(Failed::NoCard)? {
                                    0 => from.end(t),
                                    n => {
                                        *at += n;
                                        from.wrote(t, n);
                                    }
                                }
                                continue;
                            }
                        };
                        if let Some(p) = s.seek {
                            f.set_position(p);
                        }
                        let read = async |card: &mut Volume<'_, _>| match card.reach(f).await {
                            // It is somebody else's turn, and then ours again.
                            Err(Error::Again) => Ok(None),
                            there => {
                                there?;
                                Ok(Some(card.read(f, s.buf).await?))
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
        if let Some(i) = decoder.info() {
            self.size = i.orient.size(i.width, i.height);
        }
        let short = |v: u32| u16::try_from(v).unwrap_or(u16::MAX);
        let meta = |i: Info| ThumbMeta { orig_w: short(i.width), orig_h: short(i.height), approximate: !whole };
        Ok(Some(decoder.info().map(meta)))
    }
}

/// Where the bytes of a picture come from.
enum From {
    File(File),
    /// The message with this number; and so many of them were read.
    Letter(u32, usize),
}

impl What {
    /// Width and height of what is made.
    fn dots(self) -> (usize, usize) {
        match self {
            Self::Small => (SIDE, SIDE),
            Self::Whole(_) => (W, H),
            Self::Near(p) => (p.size.0 as usize, p.size.1 as usize),
        }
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

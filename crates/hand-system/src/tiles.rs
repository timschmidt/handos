//! The map from OpenStreetMap's own server, where no file on the card has one.
//!
//! The server is run by volunteers, for people who look at a map. What may be
//! asked of it is fixed in [`hand_net::tiles`]. Here it comes to this: only
//! what the owner looks at, once the map lies still, one picture after the
//! other; and each is kept on the card and used for a week at least.
//!
//! - [`Online`] belongs to the screens' half of the map. It knows what is
//!   missing, and orders it from the task on the network
//!   ([`fetch`](crate::fetch)).
//! - The painter makes black and white of what came ([`develop`]), and keeps
//!   it in one file on the card ([`find`], [`keep`]). That file never grows
//!   beyond [`FILE_MAX`]; then the oldest pictures give way.
//!
//! The file says where its owner has looked. So it goes when they switch this
//! off.

use crate::fetch::{self, FOLDER, LONGEST, Line, TileOrder};
use crate::map::Place;
use embassy_sync::blocking_mutex::raw::RawMutex;
use hand_apps::strings::Strings;
use hand_fs::{BlockDevice, File, OpenMode, Volume};
use hand_image::png::Png;
use hand_image::thumb::crc32;
use hand_image::{Arena, Flow, Frame, Options, Rgb, RowSink, SliceSource, Step};
use hand_map::draw::Bitmap;
use hand_map::raster::{self, Pen};
use hand_net::tiles::{self, View};

/// The one source that is built in.
pub const SOURCE: &str = "https://tile.openstreetmap.org/{z}/{x}/{y}.png";
/// Its licence wants this on the map.
pub const CREDIT: &str = "© OpenStreetMap contributors";

// -- on the card --------------------------------------------------------------

/// Beside the maps. No map has this ending, so nobody takes it for one.
pub const FILE: &str = "/Maps/online.tiles";
const SECTOR: usize = 512;
const PICTURE: usize = 8192;
/// A picture with what there is to know about it.
const SLOT: usize = SECTOR + PICTURE;
const SLOTS: u32 = 2048;
/// The table that leads to them: a sector for each of so many remainders.
const TABLE: u32 = 128;
const ENTRY: usize = 16;
const SLOTS_AT: u32 = (1 + TABLE) * SECTOR as u32;
/// Bytes.
pub const FILE_MAX: u32 = SLOTS_AT + SLOTS * SLOT as u32;
/// Another one whenever pictures are drawn differently: old ones go then.
const MAGIC: &[u8; 16] = b"HandOS tiles 01\0";

/// In all numbers little-endian. Head: magic, next slot, CRC-32. Table: key,
/// slot, CRC-32 of both. Slot: key, until when it is new, CRC-32 of these and
/// of the picture behind them.
///
/// A picture is written before the table leads to it, and says itself which
/// one it is. So whatever a power cut leaves is found or not found, but never
/// taken for another.
fn key(p: Place) -> u64 {
    1 << 63 | u64::from(p.zoom) << 56 | u64::from(p.x) << 28 | u64::from(p.y)
}

fn sector(key: u64) -> u32 {
    (1 + (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 57) as u32) * SECTOR as u32
}

fn word(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).and_then(|b| b.try_into().ok()).map_or(0, u32::from_le_bytes)
}

fn sealed<const N: usize>(mut b: [u8; N]) -> [u8; N] {
    let crc = crc32(0, &b[..N - 4]).to_le_bytes();
    b[N - 4..].copy_from_slice(&crc);
    b
}

fn is_whole(b: &[u8]) -> bool {
    b.len() > 4 && crc32(0, &b[..b.len() - 4]) == word(b, b.len() - 4)
}

fn entry(key: u64, slot: u32) -> [u8; ENTRY] {
    let mut b = [0; ENTRY];
    b[..8].copy_from_slice(&key.to_le_bytes());
    b[8..12].copy_from_slice(&slot.to_le_bytes());
    sealed(b)
}

/// Key and slot, if that is an entry.
fn decode(b: &[u8]) -> Option<(u64, u32)> {
    let key = u64::from_le_bytes(b.get(..8)?.try_into().ok()?);
    (is_whole(b) && key != 0).then(|| (key, word(b, 8))).filter(|e| e.1 < SLOTS)
}

type Fault<D> = hand_fs::Error<<D as BlockDevice>::Error>;

async fn read<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    f: &mut File,
    at: u32,
    buf: &mut [u8],
) -> Result<bool, Fault<D>> {
    f.set_position(at.into());
    Ok(card.read_exact_or_eof(f, buf).await? == buf.len())
}

async fn write<D: BlockDevice>(card: &mut Volume<'_, D>, f: &mut File, at: u32, b: &[u8]) -> Result<(), Fault<D>> {
    f.set_position(at.into());
    if card.write(f, b).await? == b.len() { Ok(()) } else { Err(hand_fs::Error::NoSpace) }
}

/// The next slot, if the file is one of ours.
async fn head<D: BlockDevice>(card: &mut Volume<'_, D>, f: &mut File) -> Result<Option<u32>, Fault<D>> {
    let mut b = [0; 24];
    let is_ours = read(card, f, 0, &mut b).await? && b.starts_with(MAGIC) && is_whole(&b);
    Ok(is_ours.then(|| word(&b, 16)))
}

fn head_with(next: u32) -> [u8; 24] {
    let mut b = [0; 24];
    b[..16].copy_from_slice(MAGIC);
    b[16..20].copy_from_slice(&next.to_le_bytes());
    sealed(b)
}

/// Looks for a picture. `buf` has room for a sector and a slot. Until when it is
/// new, in seconds since 1970; 0 if nobody knew what time it was.
pub async fn find<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    p: Place,
    buf: &mut [u8],
    out: &mut Bitmap,
) -> Result<Option<u32>, Fault<D>> {
    let mut f = match card.open(FILE, OpenMode::Read).await {
        Err(hand_fs::Error::NotFound) => return Ok(None),
        f => f?,
    };
    if head(card, &mut f).await?.is_none() {
        return Ok(None);
    }
    let key = key(p);
    let (table, buf) = buf.split_at_mut(SECTOR);
    if !read(card, &mut f, sector(key), table).await? {
        return Ok(None);
    }
    let Some((_, slot)) = table.chunks(ENTRY).filter_map(decode).find(|e| e.0 == key) else { return Ok(None) };
    let buf = &mut buf[..SLOT];
    if !read(card, &mut f, SLOTS_AT + slot * SLOT as u32, buf).await? {
        return Ok(None);
    }
    let (about, picture) = buf.split_at(SECTOR);
    let crc = crc32(crc32(0, &about[..12]), picture);
    if about[..8] != key.to_le_bytes() || word(about, 12) != crc {
        return Ok(None);
    }
    for (w, b) in out.0.iter_mut().zip(picture.as_chunks().0) {
        *w = u32::from_le_bytes(*b);
    }
    Ok(Some(word(about, 8)))
}

/// Keeps a picture, in place of the one that it had or of the oldest. `buf` as
/// for [`find`].
pub async fn keep<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    p: Place,
    until: u32,
    buf: &mut [u8],
    picture: &Bitmap,
) -> Result<(), Fault<D>> {
    if !card.exists(FOLDER).await? {
        card.create_dir(FOLDER).await?;
    }
    let mut f = card.open(FILE, OpenMode::Create).await?;
    let (table, buf) = buf.split_at_mut(SECTOR);
    table.fill(0);
    let next = match head(card, &mut f).await? {
        Some(n) if f.size() >= SLOTS_AT.into() => n,
        _ => {
            // New, or from another version, or never finished.
            card.set_len(&mut f, 0).await?;
            write(card, &mut f, 0, table).await?;
            for i in 1..=TABLE {
                write(card, &mut f, i * SECTOR as u32, table).await?;
            }
            write(card, &mut f, 0, &head_with(0)).await?;
            0
        }
    };
    // Never behind the end, where the gap would have to be filled.
    let there = (f.size() - u64::from(SLOTS_AT)) / SLOT as u64;
    let next = next.min(there as u32) % SLOTS;
    let key = key(p);
    let at = sector(key);
    _ = read(card, &mut f, at, table).await?;
    let old = table.chunks(ENTRY).position(|e| decode(e).is_some_and(|e| e.0 == key));
    let kept = old.and_then(|i| decode(&table[i * ENTRY..][..ENTRY])).map(|e| e.1).filter(|s| *s < there as u32);
    let slot = kept.unwrap_or(next);

    let buf = &mut buf[..SLOT];
    let (about, bytes) = buf.split_at_mut(SECTOR);
    for (w, b) in picture.0.iter().zip(bytes.as_chunks_mut().0) {
        *b = w.to_le_bytes();
    }
    about.fill(0);
    about[..8].copy_from_slice(&key.to_le_bytes());
    about[8..12].copy_from_slice(&until.to_le_bytes());
    let crc = crc32(crc32(0, &about[..12]), bytes);
    about[12..16].copy_from_slice(&crc.to_le_bytes());
    write(card, &mut f, SLOTS_AT + slot * SLOT as u32, buf).await?;
    card.flush_file(&mut f).await?;
    if kept.is_none() {
        // An empty place, or one that leads to the slot that was just taken,
        // or that which was filled the longest ago.
        let age = |e: &[u8]| decode(e).map_or(u32::MAX, |e| (slot + SLOTS - e.1 - 1) % SLOTS);
        let i = old.or_else(|| (0..SECTOR / ENTRY).max_by_key(|i| age(&table[i * ENTRY..][..ENTRY])));
        table[i.unwrap_or(0) * ENTRY..][..ENTRY].copy_from_slice(&entry(key, slot));
        write(card, &mut f, at, table).await?;
        write(card, &mut f, 0, &head_with((slot + 1) % SLOTS)).await?;
    }
    card.close(f).await
}

/// Nobody shall see any more where the owner has looked.
pub async fn forget<D: BlockDevice>(card: &mut Volume<'_, D>) -> Result<(), Fault<D>> {
    match card.remove(FILE).await {
        Err(hand_fs::Error::NotFound) => Ok(()),
        done => {
            done?;
            card.flush().await
        }
    }
}

// -- black and white ----------------------------------------------------------

/// Takes the rows from the decoder.
struct Sink<'a> {
    pen: Pen<'a>,
    fits: bool,
}

impl RowSink for Sink<'_> {
    fn begin(&mut self, f: &Frame) {
        self.fits = (f.width, f.height, f.full_width, f.full_height) == (256, 256, 256, 256);
    }
    fn row(&mut self, _: u32, px: &[Rgb]) -> Flow {
        if !self.fits {
            return Flow::Stop;
        }
        self.pen.row(px);
        Flow::Continue
    }
}

/// Makes the picture from what the server sent. False if that is none, or not
/// of the one size that there is.
pub async fn develop(png: &[u8], room: &mut [u8], out: &mut Bitmap) -> bool {
    let Some((rows, room)) = room.split_first_chunk_mut::<{ raster::ROOM }>() else { return false };
    let mut source = SliceSource::new(png);
    let mut sink = Sink { pen: Pen::new(rows, out), fits: false };
    let mut png = Png::new(Arena::new(room), Options { background: [255; 3] });
    loop {
        match png.step(&mut source, &mut sink) {
            Ok(Step::Progress) => embassy_futures::yield_now().await,
            Ok(Step::Done) => break,
            _ => return false,
        }
    }
    sink.fits & sink.pen.end()
}

// -- for the screens ----------------------------------------------------------

/// So long the map has to lie still before anybody is asked for it: on the way
/// from one zoom to another nobody looks at those between.
const STILL_MS: u64 = 400;
/// After something did not work: this, and twice as long each time.
const PAUSE_MS: u64 = 5_000;
const PAUSE_MAX_MS: u64 = 5 * 60_000;
/// What the server does not have it will not have in a minute.
const LONG_MS: u64 = 10 * 60_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Has {
    /// Not on the card.
    Nothing,
    /// On the card, and the server may have a newer one.
    Old,
    /// It did not come. Again at this time.
    Failed(u64),
}

/// A picture that came. See [`Line::take_tile`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Arrived {
    pub place: Place,
    /// Until when it is new.
    pub until: u32,
}

/// What can be seen: a zoom, and the first and last tile each way.
pub(crate) type Seen = (u8, (i32, i32), (i32, i32));

/// See the [module's](self) description.
pub(crate) struct Online {
    /// With `{z}`, `{x}` and `{y}`.
    pub source: &'static str,
    on: bool,
    /// Whether the owner wants it was asked for.
    is_sure: bool,
    /// Without one nothing could be kept, and all would be asked for again.
    has_card: bool,
    /// A page with a map is on the screen.
    is_watched: bool,
    known: [Option<(Place, Has)>; 32],
    /// Where the next one goes.
    turn: usize,
    out: Option<(u32, Place)>,
    serial: u32,
    arrived: Option<Arrived>,
    /// The file on the card goes, unless there is none.
    forgets: bool,
    still: (Option<Seen>, u64),
    fails: u32,
    trouble: &'static str,
    due: Option<u64>,
    utc: u32,
}

impl Online {
    pub const fn new() -> Self {
        Self {
            source: SOURCE,
            on: false,
            is_sure: false,
            has_card: false,
            is_watched: false,
            known: [None; 32],
            turn: 0,
            out: None,
            serial: 0,
            arrived: None,
            forgets: false,
            still: (None, 0),
            fails: 0,
            trouble: "",
            due: None,
            utc: 0,
        }
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// What keeps the map from being seen, in a few words.
    pub fn trouble(&self) -> &'static str {
        self.trouble
    }

    pub fn due(&self) -> Option<u64> {
        self.due
    }

    pub fn arrived(&self) -> Option<Arrived> {
        self.arrived
    }

    pub fn forgets(&self) -> bool {
        self.forgets
    }

    pub fn has_forgotten(&mut self) {
        self.forgets = false;
    }

    /// Another card, or none: what was known of the last one is not true of it.
    pub fn set_card(&mut self, there: bool) {
        self.known = [None; 32];
        self.has_card = there;
        self.forgets = there && self.is_sure && !self.on;
    }

    pub fn watch(&mut self, is_watched: bool) {
        self.is_watched = is_watched;
    }

    /// Whether the card was asked for this one, and had nothing.
    pub fn lacks(&self, p: Place) -> bool {
        self.has(p).is_some_and(|h| h != Has::Old)
    }

    fn has(&self, p: Place) -> Option<Has> {
        let p = p.plain();
        self.known.iter().flatten().find(|k| k.0 == p).map(|k| k.1)
    }

    fn set(&mut self, p: Place, h: Option<Has>) {
        let p = p.plain();
        if let Some(k) = self.known.iter_mut().find(|k| k.is_some_and(|k| k.0 == p)) {
            *k = h.map(|h| (p, h));
        } else if let Some(h) = h {
            self.known[self.turn] = Some((p, h));
            self.turn = (self.turn + 1) % self.known.len();
        }
    }

    /// What the painter found on the card: until when it is new.
    pub fn found(&mut self, p: Place, until: Option<u32>) {
        let has = match until {
            None => Some(Has::Nothing),
            Some(t) if self.utc != 0 && t < self.utc => Some(Has::Old),
            Some(_) => None,
        };
        self.set(p, has);
    }

    /// What the painter made of what had arrived.
    pub fn developed(&mut self, p: Place, is_good: bool, s: &Strings, ms: u64) {
        self.arrived = None;
        self.set(p, (!is_good).then_some(Has::Failed(ms + LONG_MS)));
        self.trouble = if is_good { "" } else { s.net_troubles[12] };
    }

    /// Orders what is missing, and takes what came. `utc` is 0 if nobody knows
    /// the time. `seen` has only what no file on the card has. True if there
    /// is something else to see.
    pub fn exchange<M: RawMutex>(
        &mut self,
        line: &Line<M>,
        (on, offline): (bool, Option<&'static str>),
        seen: Option<Seen>,
        lacks: impl Fn(Place) -> bool,
        (ms, utc): (u64, u32),
        s: &Strings,
    ) -> bool {
        let before = (self.on, self.trouble);
        self.utc = utc;
        if on != self.on || !self.is_sure {
            (self.on, self.is_sure, self.forgets, self.trouble) = (on, true, !on, "");
            self.known = [None; 32];
        }
        if let Some((serial, r)) = line.tile_news()
            && let Some((_, place)) = self.out.take_if(|o| o.0 == serial)
        {
            match r {
                Ok(age) if self.on => {
                    let until = if utc == 0 { 0 } else { utc.saturating_add(tiles::keep_for(age)) };
                    (self.arrived, self.fails) = (Some(Arrived { place, until }), 0);
                }
                Ok(_) => line.drop_tile(),
                Err(e) => {
                    let pause = (PAUSE_MS << self.fails.min(6)).min(PAUSE_MAX_MS);
                    self.fails += 1;
                    self.set(place, Some(Has::Failed(ms + if e.passes() { pause } else { LONG_MS })));
                    self.trouble = fetch::reason(e, s);
                }
            }
        }
        if !self.on && self.arrived.take().is_some() {
            line.drop_tile();
        }
        if self.still.0 != seen {
            self.still = (seen, ms);
        }
        self.due = None;
        if let Some(seen) = seen.filter(|_| self.on && self.is_watched && self.has_card) {
            self.order(line, offline, seen, lacks, ms);
        }
        before != (self.on, self.trouble)
    }

    fn order<M: RawMutex>(
        &mut self,
        line: &Line<M>,
        offline: Option<&'static str>,
        (zoom, x, y): Seen,
        lacks: impl Fn(Place) -> bool,
        ms: u64,
    ) {
        let n = 1i32 << zoom;
        let far = |c: i32, r: i32| (2 * c - x.0 - x.1).abs() + (2 * r - y.0 - y.1).abs();
        let all = (y.0.max(0)..=y.1.min(n - 1)).flat_map(|r| (x.0..=x.1).map(move |c| (c, r)));
        let place = |(c, r): (i32, i32)| Place { zoom, x: c.rem_euclid(n) as u32, y: r as u32, large: false };
        // What the painter has not looked for yet is not missing.
        let missing = all.filter(|t| lacks(place(*t))).filter_map(|t| Some((t, self.has(place(t))?)));
        let (mut best, mut soon, mut gap) = (None, None::<u64>, false);
        for (t, has) in missing {
            gap |= has != Has::Old;
            match has {
                Has::Failed(until) if until > ms => soon = Some(soon.map_or(until, |s| s.min(until))),
                _ if best.is_none_or(|(c, r)| far(t.0, t.1) < far(c, r)) => best = Some(t),
                _ => {}
            }
        }
        if let Some(why) = offline {
            // Whoever sees an old picture is not missing anything.
            self.trouble = if gap { why } else { "" };
            return;
        }
        if !gap || best.is_some() && self.fails == 0 {
            self.trouble = "";
        }
        let Some(t) = best.filter(|_| self.out.is_none() && self.arrived.is_none()) else {
            self.due = soon;
            return;
        };
        let from = self.still.1 + STILL_MS;
        if ms < from {
            self.due = Some(from);
            return;
        }
        let p = place(t);
        // Across the date line the numbers begin anew, and the view has only
        // this one then.
        let view = View { zoom, x: (p.x, p.x), y: (p.y, p.y) };
        match tiles::request(self.source, &view, p.x, p.y) {
            Ok((url, purpose)) => {
                self.serial = self.serial.wrapping_add(1);
                self.out = Some((self.serial, p));
                line.order_tile(TileOrder { serial: self.serial, url, purpose });
            }
            Err(_) => self.set(p, Some(Has::Failed(u64::MAX))),
        }
    }
}

const _: () = assert!(SLOT <= hand_map::format::MAX_TILE && LONGEST <= 64 << 10);

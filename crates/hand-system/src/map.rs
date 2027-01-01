//! Maps, position and tracks on `hand-map`.
//!
//! Drawing a piece of map takes the processor longer than a frame may, and the
//! card can be slow. So the work is in two halves that need no lock between
//! them:
//!
//! - [`Map`] belongs to the screens. It keeps ready pictures and says in
//!   [`Map::next_job`] what is missing.
//! - [`Painter`] does a [`Job`] in a task of its own, on the other processor
//!   core if there is one, and its result goes back with [`Map::deliver`].
//!
//! While a picture is missing, one of the neighbouring zoom levels stands in
//! for it, so that zooming answers at once.

use crate::fetch::{Downloads, FOLDER, Line, Name as FileName};
use crate::tiles::{self, Online};
use crate::trip::Recorder;
use crate::walks::{Sheets, Walks};
use core::cell::{Cell, RefCell};
use embassy_sync::blocking_mutex::raw::RawMutex;
use hand_apps::services::*;
use hand_apps::strings::{EN, Strings, starts_with};
use hand_fs::{BlockDevice, DirEntry, Error, File, Volume};
use hand_map::draw::{Bitmap, Look, Part, draw_as};
use hand_map::format::{EXTENT, HEADER_LEN, Header, Kind as MapKind, MAX_TILE, MAX_ZOOM, features};
use hand_map::geo::{Mgrs, bearing, distance_mm};
use hand_map::label::{self, Face, labels_as};
use hand_map::names::{MAX_RECORD, Record as Name, fold};
use hand_ui::font::{Font, SMALL, SMALL_BOLD, UI_BOLD};
use hand_ui::{Str, text};

/// Pictures that are kept, 8 KB each. A view needs up to six, and the ring
/// around it fourteen more.
pub const PICTURES: usize = 24;
/// Map files that can be used at once.
pub const MAPS: usize = 8;
/// So many stretches of its folder may have nothing in them, some 40 ms each.
const EMPTY: u32 = 20;
/// Points of the present track that are drawn.
pub const POINTS: usize = 4096;
const SATELLITES: usize = 24;
const PINS: usize = 32;
const FOUND: usize = 8;
/// [`Map::show`]'s number; none of a name found is like it.
const SHOWN: u32 = u32::MAX - 1;
/// The place of the grid reference that is looked for.
const GRID: u32 = u32::MAX - 2;
/// What was found by its kind has numbers from here.
const NEAR: u32 = 0xe000_0000;
/// So many of a kind are shown. Names with the word in them have the rest.
const OF_A_KIND: usize = 5;
/// So many tiles around us are searched for them, each way: some 3 km.
const RINGS: i32 = 3;
/// The owner's places have numbers from here. Those of the maps end below.
const OWN: u32 = 0xf000_0000;
/// Names with the right beginning that are looked at.
const NAMES: u32 = 64;
const SIDE: i32 = 256;

/// The map files. Offsets are those of `docs/MAP-FORMAT.md`.
#[allow(async_fn_in_trait, reason = "the painter stays in one task")]
pub trait Source {
    /// Bytes of file `map`; `None` behind the last one.
    fn size(&self, map: usize) -> Option<u64>;
    /// Fills `buf` from `at` on; returns fewer bytes at the end of the file.
    ///
    /// # Errors
    /// When the card is gone or fails.
    async fn read(&mut self, map: usize, at: u32, buf: &mut [u8]) -> Result<usize, ReadFailed>;
    /// Its name in the card's folder of maps, by which it can be fetched again.
    /// Empty for one that lies elsewhere.
    fn file(&self, map: usize) -> &str {
        _ = map;
        ""
    }
}

/// The maps in the card's folder, open for reading.
#[derive(Default)]
pub struct Files {
    all: [Option<(FileName, File)>; MAPS],
}

impl Files {
    #[must_use]
    pub const fn new() -> Self {
        Self { all: [const { None }; MAPS] }
    }

    /// Looks for the maps, at the start and whenever [`Wishes::look`] says
    /// so. A card without the folder has none.
    pub async fn look<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, entry: &mut DirEntry) {
        *self = Self::new();
        let Ok(mut at) = card.open_dir(FOLDER).await else { return };
        let (mut n, mut empty) = (0, 0);
        while n < MAPS {
            match card.read_dir_step(&mut at, entry).await {
                Ok(true) => {}
                // A stretch where nothing is. In a folder with more of them there is not much to be found.
                Err(Error::Again) if empty < EMPTY => {
                    empty += 1;
                    continue;
                }
                _ => break,
            }
            let name = entry.name();
            if entry.is_dir() || name.starts_with('.') || !name.ends_with(".hmap") || name.len() > 96 {
                continue;
            }
            if let Ok(f) = card.open_entry(entry) {
                self.all[n] = Some((name.into(), f));
                n += 1;
            }
        }
    }

    /// Deletes a map. The next [`Files::look`] closes the gap.
    pub async fn delete<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, map: usize) -> bool {
        let Some((name, _)) = self.all.get_mut(map).and_then(Option::take) else { return false };
        let path: Str<112> = text!("{FOLDER}/{name}");
        card.remove(&path).await.is_ok() && card.flush().await.is_ok()
    }

    /// As the painter wants them.
    pub fn on<L: Loan>(&mut self, card: L) -> OnCard<'_, L> {
        OnCard { files: self, card }
    }
}

/// A card for a painter, who has it for long.
pub trait Loan {
    /// Fills `buf`, up to the end of the file. The way there may be long: whoever shares the card lets the others have
    /// it whenever [`Volume::read_step`] says [`Error::Again`].
    fn read(&mut self, f: &mut File, buf: &mut [u8]) -> impl Future<Output = Result<usize, ReadFailed>>;
}

impl<D: BlockDevice> Loan for &mut Volume<'_, D> {
    async fn read(&mut self, f: &mut File, buf: &mut [u8]) -> Result<usize, ReadFailed> {
        self.read_exact_or_eof(f, buf).await.map_err(|_| ReadFailed)
    }
}

/// See [`Files::on`].
pub struct OnCard<'a, L> {
    files: &'a mut Files,
    card: L,
}

impl<L: Loan> Source for OnCard<'_, L> {
    fn size(&self, map: usize) -> Option<u64> {
        self.files.all.get(map)?.as_ref().map(|f| f.1.size())
    }
    async fn read(&mut self, map: usize, at: u32, buf: &mut [u8]) -> Result<usize, ReadFailed> {
        let (_, f) = self.files.all.get_mut(map).and_then(Option::as_mut).ok_or(ReadFailed)?;
        f.set_position(at.into());
        self.card.read(f, buf).await
    }
    fn file(&self, map: usize) -> &str {
        self.files.all.get(map).and_then(Option::as_ref).map_or("", |f| &f.0)
    }
}

/// The map file could not be read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReadFailed;

/// The packet's fonts as map labels need them: normal or large ones.
pub struct MapFont(pub bool);

impl MapFont {
    fn font(&self, face: Face) -> &'static Font {
        let font: &'static Font = match face {
            Face::Small => &SMALL,
            Face::Bold => &SMALL_BOLD,
            Face::Large => &UI_BOLD,
        };
        if self.0 { font.larger() } else { font }
    }
}

impl label::Font for MapFont {
    fn advance(&self, face: Face, c: char) -> i32 {
        self.font(face).advance(c)
    }

    fn rows(&self, face: Face) -> (i32, i32) {
        // How far a letter reaches below the line.
        let font = self.font(face);
        (font.cap, if font.cap > SMALL.cap { 3 } else { 2 })
    }

    fn pixels(&self, face: Face, c: char, put: &mut dyn FnMut(i32, i32)) {
        let g = self.font(face).glyph(c);
        for y in 0..g.h {
            let mut row = g.row(0, y);
            while row != 0 {
                let x = row.leading_zeros();
                row &= !(1 << (31 - x));
                put(g.dx + x as i32, g.dy + y);
            }
        }
    }
}

/// What a map file says about itself.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Info {
    header: Header,
    file: FileName,
    name: Str<48>,
    credit: Str<64>,
    bytes: u64,
}

/// All map files; both halves have one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Catalog([Option<Info>; MAPS]);

impl Catalog {
    /// The best map for a picture, the stored tile, and which part of it. A
    /// picture that lies on two maps gets one of them.
    fn tile(&self, p: Place) -> Option<(usize, u32, Part)> {
        if p.zoom > MAX_ZOOM {
            return None;
        }
        let all = self.0.iter().enumerate().filter_map(|(i, m)| {
            let level = m.as_ref()?.header.level_for(p.zoom)?;
            let deeper = p.zoom - level.zoom;
            let part = Part { deeper, x: (p.x & ((1 << deeper) - 1)) as u16, y: (p.y & ((1 << deeper) - 1)) as u16 };
            let entry = level.entry(p.x >> deeper, p.y >> deeper).filter(|_| deeper <= Part::MAX_DEEPER)?;
            Some((level.zoom, core::cmp::Reverse(level.tiles()), (i, entry, part)))
        });
        all.max_by_key(|a| (a.0, a.1)).map(|a| a.2)
    }
}

/// A picture: tile `x`, `y` of a zoom level, with names in large letters or not.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Place {
    pub zoom: u8,
    pub x: u32,
    pub y: u32,
    pub large: bool,
}

impl Place {
    /// As the pictures from the network have it, whose names have one size.
    pub(crate) fn plain(self) -> Self {
        Self { large: false, ..self }
    }
}

/// Work for the [`Painter`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Job {
    Picture(Place, Look),
    /// Places whose names have a word that starts like this, `near` first.
    Names {
        what: Str<48>,
        near: World,
        /// For what has no name.
        words: &'static Strings,
    },
    /// What the network brought, or [`Done::Nothing`]. Look first for what the
    /// card has of it.
    Kept(Place),
    /// What has just come from there: [`Painter::develop`], then
    /// [`Painter::keep`].
    Arrived(tiles::Arrived),
    /// The pictures from the network go.
    Forget,
}

/// A named place on a map.
#[derive(Clone, Copy, Debug, Default)]
pub struct Named {
    id: u32,
    name: Str<48>,
    at: LatLon,
    named_from: Option<u8>,
}

/// What became of a [`Job`].
#[allow(clippy::large_enum_variant, reason = "without an allocator there is no box")]
pub enum Done<'p> {
    /// White if the map could not be read.
    Picture(Place, Look, &'p Bitmap),
    Names(Str<48>, [Option<Named>; FOUND]),
    /// From the card, and until when it is new; `None` if it is not there.
    Kept(Place, Option<(u32, &'p Bitmap)>),
    /// `None` if it cannot be used.
    Developed(Place, Option<&'p Bitmap>),
    Forgotten,
}

/// What a picture is made in, 64 KB. For PSRAM, and only while the [`Painter`]
/// works: it leaves nothing there that it needs again.
pub struct Easel {
    tile: [u8; MAX_TILE],
    picture: Bitmap,
    mask: Bitmap,
}

impl Easel {
    pub const NEW: Self = Self { tile: [0; MAX_TILE], picture: Bitmap::WHITE, mask: Bitmap::WHITE };
}

/// The half that reads and draws.
pub struct Painter {
    maps: Catalog,
}

impl Default for Painter {
    fn default() -> Self {
        Self::new()
    }
}

impl Painter {
    #[must_use]
    pub const fn new() -> Self {
        Self { maps: Catalog([const { None }; MAPS]) }
    }

    /// Reads what the files say about themselves. Files that are not maps are
    /// left out. The result is for [`Map::set_catalog`].
    pub async fn open(&mut self, files: &mut impl Source) -> Catalog {
        self.maps = Catalog::default();
        for i in 0..MAPS {
            let Some(bytes) = files.size(i) else { break };
            let mut head = [0; HEADER_LEN];
            if files.read(i, 0, &mut head).await != Ok(HEADER_LEN) {
                continue;
            }
            let Ok(header) = Header::decode(&head) else { continue };
            if !header.fits(bytes) {
                continue;
            }
            let mut buf = [0; 160];
            let want = usize::from(header.text_len).min(buf.len());
            let got = files.read(i, header.text, &mut buf[..want]).await.unwrap_or(0);
            let words = buf[..got].utf8_chunks().next().map_or("", |c| c.valid());
            let (name, credit) = words.split_once('\n').unwrap_or((words, ""));
            self.maps.0[i] =
                Some(Info { header, file: files.file(i).into(), name: name.into(), credit: credit.into(), bytes });
        }
        self.maps
    }

    /// For [`Job::Picture`].
    pub async fn paint<'p>(&self, on: &'p mut Easel, files: &mut impl Source, p: Place, look: Look) -> Done<'p> {
        if self.try_paint(on, files, p, look).await.is_none() {
            on.picture.0.fill(0);
        }
        Done::Picture(p, look, &on.picture)
    }

    /// For [`Job::Kept`].
    pub async fn kept<'p, D: BlockDevice>(&self, on: &'p mut Easel, card: &mut Volume<'_, D>, p: Place) -> Done<'p> {
        let until = tiles::find(card, p, &mut on.tile, &mut on.picture).await.ok().flatten();
        Done::Kept(p, until.map(|t| (t, &on.picture)))
    }

    /// For [`Job::Arrived`]. False if it is no picture. It needs no card.
    pub async fn develop<M: RawMutex>(&self, on: &mut Easel, line: &Line<M>) -> bool {
        let Easel { tile, picture, .. } = on;
        line.with_tile(async |png| tiles::develop(png, tile, picture).await).await
    }

    /// And after that. Without a card, or with a full one, the picture is
    /// shown all the same.
    pub async fn keep<'p, D: BlockDevice>(
        &self,
        on: &'p mut Easel,
        card: Option<&mut Volume<'_, D>>,
        a: tiles::Arrived,
    ) -> Done<'p> {
        if let Some(card) = card {
            _ = tiles::keep(card, a.place, a.until, &mut on.tile, &on.picture).await;
        }
        Done::Developed(a.place, Some(&on.picture))
    }

    /// For [`Job::Names`]. Without an easel nothing is found by its kind.
    pub async fn look_up(
        &self,
        on: Option<&mut Easel>,
        files: &mut impl Source,
        what: Str<48>,
        near: World,
        words: &'static Strings,
    ) -> Done<'static> {
        let mut found = [None; FOUND];
        let mut of_a_kind = [None; OF_A_KIND];
        if let (Some((kind, word)), Some(on)) = (kind_of(&what, words), on) {
            self.around(on, files, kind, word, near, &mut of_a_kind).await;
        }
        for i in 0..MAPS {
            // A card that fails has nothing to find.
            _ = self.names(files, i, &what, near, &mut found).await;
        }
        let n = of_a_kind.iter().flatten().count();
        found.rotate_right(n);
        found[..n].copy_from_slice(&of_a_kind[..n]);
        Done::Names(what, found.map(|f: Option<(u64, Named)>| f.map(|f| f.1)))
    }

    /// The nearest of a kind, from the map's pictures: many have no name, and
    /// so are in no list. Ring by ring, until there are enough.
    async fn around(
        &self,
        on: &mut Easel,
        files: &mut impl Source,
        kind: MapKind,
        word: &str,
        near: World,
        best: &mut [Option<(u64, Named)>; OF_A_KIND],
    ) {
        let place = |z: u8, x: u32, y: u32| Place { zoom: z, x, y, large: false };
        // Places are on the deepest level alone. Where no map is, none is near.
        let deepest = (1..=MAX_ZOOM).rev().find_map(|z| {
            let (x, y) = (near.x >> (32 - z), near.y >> (32 - z));
            self.maps.tile(place(z, x, y)).filter(|t| t.2.deeper == 0).map(|_| (z, x, y))
        });
        let Some((zoom, x, y)) = deepest else { return };
        let n = 1i32 << zoom;
        for ring in 0..=RINGS {
            for (dx, dy) in (-ring..=ring).flat_map(|dy| (-ring..=ring).map(move |dx| (dx, dy))) {
                let row = y as i32 + dy;
                if dx.abs().max(dy.abs()) != ring || !(0..n).contains(&row) {
                    continue;
                }
                let p = place(zoom, (x as i32 + dx).rem_euclid(n) as u32, row as u32);
                // An enlarged tile would come several times.
                let Some((map, entry, Part { deeper: 0, .. })) = self.maps.tile(p) else { continue };
                let Some(tile) = self.read_tile(&mut on.tile, files, map, entry).await else { continue };
                for f in features(tile).filter(|f| f.kind == kind) {
                    // What lies over the edge is in the next tile too.
                    let Some((fx, fy)) = f.at().filter(|a| (0..EXTENT).contains(&a.0) && (0..EXTENT).contains(&a.1))
                    else {
                        continue;
                    };
                    // Of 4096 steps in a tile.
                    let world =
                        |tile: u32, at: i32| (tile << (32 - zoom)) + (((at as u64) << (32 - zoom)) >> 12) as u32;
                    let at = World { x: world(p.x, fx), y: world(p.y, fy) };
                    let dx = u64::from((at.x.wrapping_sub(near.x) as i32).unsigned_abs());
                    let dy = u64::from(at.y.abs_diff(near.y));
                    let far = dx * dx + dy * dy;
                    let name = if f.name.is_empty() { word } else { f.name }.into();
                    if let Some(i) = best.iter().position(|b| b.is_none_or(|b| far < b.0)) {
                        best[i..].rotate_right(1);
                        best[i] = Some((far, Named { id: 0, name, at: at.lat_lon(), named_from: None }));
                    }
                }
            }
            if best.iter().all(Option::is_some) {
                break;
            }
        }
        for (i, b) in (0..).zip(best.iter_mut().flatten()) {
            b.1.id = NEAR + i;
        }
    }

    async fn read_tile<'b>(
        &self,
        buf: &'b mut [u8; MAX_TILE],
        files: &mut impl Source,
        map: usize,
        entry: u32,
    ) -> Option<&'b [u8]> {
        let mut ends = [0; 8];
        files.read(map, entry, &mut ends).await.ok().filter(|n| *n == 8)?;
        let (at, len) = self.maps.0[map]?.header.tile(&ends).ok()?;
        let buf = buf.get_mut(..len)?;
        let got = files.read(map, at, buf).await.ok()?;
        // Damaged tiles end early and never more than that.
        buf.get(..got)
    }

    async fn try_paint(&self, on: &mut Easel, files: &mut impl Source, p: Place, look: Look) -> Option<()> {
        let (map, entry, part) = self.maps.tile(p)?;
        let tile = self.read_tile(&mut on.tile, files, map, entry).await?;
        draw_as(look, tile, p.zoom, part, &mut on.picture, &mut on.mask);
        let font = MapFont(p.large);
        labels_as(look, tile, p.zoom, part, &font).paint_on(&font, &mut on.picture);
        Some(())
    }

    /// The offset of entry `i` in the name table, then its record.
    async fn record<'b>(
        files: &mut impl Source,
        map: usize,
        table: u32,
        i: u32,
        buf: &'b mut [u8; MAX_RECORD],
    ) -> Option<Name<'b>> {
        let mut at = [0; 4];
        files.read(map, table.checked_add(i.checked_mul(4)?)?, &mut at).await.ok()?;
        let n = files.read(map, u32::from_le_bytes(at), buf).await.ok()?;
        Name::decode(&buf[..n])
    }

    /// Adds the names of one map to `best`, which has the best one first.
    async fn names(
        &self,
        files: &mut impl Source,
        map: usize,
        what: &str,
        near: World,
        best: &mut [Option<(u64, Named)>; FOUND],
    ) -> Option<()> {
        let h = self.maps.0[map]?.header;
        let mut query: Str<48> = Str::new();
        what.trim().chars().for_each(|c| fold(c, |c| query.push(c)));
        if query.is_empty() {
            return None;
        }
        let mut buf = [0; MAX_RECORD];
        // As `hand_map::names::lower_bound`, which cannot wait for the card.
        let (mut lo, mut hi) = (0, h.name_count);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let r = Self::record(files, map, h.names, mid, &mut buf).await?;
            if r.key < query.as_str() { lo = mid + 1 } else { hi = mid }
        }
        for i in lo..h.name_count.min(lo.saturating_add(NAMES)) {
            let r = Self::record(files, map, h.names, i, &mut buf).await?;
            if !r.key.starts_with(query.as_str()) {
                break;
            }
            let at = World::new(r.at);
            // East and west of the date line are neighbours.
            let dx = u64::from((at.x.wrapping_sub(near.x) as i32).unsigned_abs());
            let far = dx + u64::from(at.y.abs_diff(near.y));
            let name: Str<48> = r.name.into();
            // A name can have two words that begin like this, and maps overlap.
            if best.iter().flatten().any(|b| b.1.name == name && b.1.at == r.at) {
                continue;
            }
            let rank = far | order(r.name, &query, r.kind) << 40;
            let end = best.iter().position(|b| b.is_none_or(|b| rank < b.0));
            if let Some(end) = end {
                let new =
                    Named { id: (map as u32) << 28 | i & 0x0fff_ffff, name, at: r.at, named_from: named_from(r.kind) };
                best[end..].rotate_right(1);
                best[end] = Some((rank, new));
            }
        }
        Some(())
    }
}

/// What kind of place somebody looks for, and what one without a name is called.
fn kind_of(what: &str, words: &Strings) -> Option<(MapKind, &'static str)> {
    use MapKind::*;
    const KINDS: [MapKind; 8] = [Fountain, Toilet, Health, Lodging, Food, Shop, Station, Peak];
    let what = what.trim();
    let i = words
        .near_kinds
        .iter()
        .position(|k| k[0].split(' ').any(|w| starts_with(w, what)))
        .filter(|_| what.len() >= 3)?;
    Some((KINDS[i], words.near_kinds[i][1]))
}

/// The grid reference that this is, for a square of 1 km at most.
fn grid_place(what: &str) -> Option<Pin> {
    let digits = what.bytes().rev().filter(|b| *b != b' ').take_while(u8::is_ascii_digit).count();
    let at = Mgrs::parse(what).filter(|_| digits >= 4)?;
    let mut name = Str::new();
    what.trim().chars().for_each(|c| name.push(c.to_ascii_uppercase()));
    Some(Pin { at: World::new(at), name })
}

/// What decides before the distance: the name itself, then names that begin
/// like this, then those with a later word that does; among these towns before
/// streets, lakes and stations, and all of them before shops and schools.
fn order(name: &str, query: &str, kind: MapKind) -> u64 {
    let mut key: Str<96> = Str::new();
    name.trim().chars().for_each(|c| fold(c, |c| key.push(c)));
    let word = if key.as_str() == query { 0 } else { 1 + u64::from(!key.starts_with(query)) };
    let kind = match kind {
        MapKind::City | MapKind::Town | MapKind::Village | MapKind::Suburb => 0,
        MapKind::Health
        | MapKind::Lodging
        | MapKind::Food
        | MapKind::Shop
        | MapKind::Fountain
        | MapKind::Toilet
        | MapKind::Place => 2,
        _ => 1,
    };
    word * 3 + kind
}

/// From which zoom a map has room for the names of this kind, wherever they
/// are. `hand_map::label` leaves out many of the others.
fn named_from(kind: MapKind) -> Option<u8> {
    match kind {
        MapKind::City | MapKind::Town => Some(0),
        MapKind::Village => Some(11),
        MapKind::Suburb => Some(13),
        MapKind::Station => Some(14),
        _ => None,
    }
}

/// Ready pictures, the points of the track, and the lists of tracks and
/// places, 65 KB. For PSRAM.
pub struct Shelf {
    points: [World; POINTS],
    sheets: Sheets,
}

impl Default for Shelf {
    fn default() -> Self {
        Self::new()
    }
}

impl Shelf {
    #[must_use]
    pub const fn new() -> Self {
        let points = [World { x: 0, y: 0 }; POINTS];
        Self { points, sheets: Sheets::new() }
    }
}

/// Ready pictures, 200 KB. For PSRAM, and for some that somebody else needs
/// now and then: see [`Map::take_pictures`].
pub struct Pictures {
    ready: [[u32; MAP_WORDS]; PICTURES],
    /// A stand-in for one that is missing.
    spare: [u32; MAP_WORDS],
}

impl Pictures {
    pub const NEW: Self = Self { ready: [[0; MAP_WORDS]; PICTURES], spare: [0; MAP_WORDS] };
}

/// Paper with a dot every 16 pixels: no map covers this. Drawn each time, as
/// the finished picture would take 8 KB of flash.
fn outside(p: &mut [u32; MAP_WORDS]) {
    p.fill(0);
    for row in p.as_chunks_mut::<8>().0.iter_mut().skip(8).step_by(16) {
        *row = [0x0080_0080; 8];
    }
}

#[derive(Clone, Copy)]
struct Slot {
    place: Place,
    used: u32,
}

/// The tiles of the last view.
#[derive(Clone, Copy, Default)]
struct Wanted {
    /// At most [`MAX_ZOOM`].
    zoom: u8,
    x: (i32, i32),
    y: (i32, i32),
    large: bool,
}

struct Cache<'m> {
    /// Without them no slot is taken.
    pictures: Option<&'m mut Pictures>,
    slots: [Option<Slot>; PICTURES],
    /// Counts the views.
    now: u32,
    wanted: Option<Wanted>,
}

impl Cache<'_> {
    fn find(&self, p: Place) -> Option<usize> {
        self.slots.iter().position(|s| s.is_some_and(|s| s.place == p))
    }

    /// A picture is ready. True if it is on the screen.
    fn put(&mut self, p: Place, picture: &Bitmap) -> bool {
        let i = self.find(p).unwrap_or_else(|| self.oldest());
        let Some(pictures) = &mut self.pictures else { return false };
        pictures.ready[i] = picture.0;
        self.slots[i] = Some(Slot { place: p, used: self.now });
        let n = 1i32 << p.zoom.min(MAX_ZOOM);
        self.wanted.is_some_and(|w| {
            w.zoom == p.zoom
                && (w.y.0..=w.y.1).contains(&(p.y as i32))
                && (w.x.0..=w.x.1).any(|x| x.rem_euclid(n) as u32 == p.x)
        })
    }

    /// Fills `spare` from the zoom level above or below. False if that is
    /// not there either.
    fn stand_in(&mut self, p: Place) -> bool {
        let quarter = |i: u32| Place { zoom: p.zoom + 1, x: 2 * p.x + i % 2, y: 2 * p.y + i / 2, ..p };
        let from = [0, 1, 2, 3].map(|i| self.find(quarter(i)));
        let up = Place { zoom: p.zoom.saturating_sub(1), x: p.x / 2, y: p.y / 2, ..p };
        let up = self.find(up).filter(|_| p.zoom > 0);
        let Some(Pictures { ready, spare }) = self.pictures.as_deref_mut() else { return false };
        if let Some(i) = up {
            let (from, x0, y0) = (&ready[i], (p.x % 2) as usize * 4, (p.y % 2) as usize * 128);
            for (y, row) in spare.as_chunks_mut::<8>().0.iter_mut().enumerate() {
                let line = &from[(y0 + y / 2) * 8 + x0..][..4];
                for (x, w) in row.iter_mut().enumerate() {
                    *w = widen((line[x / 2] >> if x % 2 == 0 { 16 } else { 0 }) as u16);
                }
            }
            return true;
        }
        for (q, from) in from.iter().enumerate() {
            let (x0, y0) = (q % 2 * 4, q / 2 * 128);
            for y in 0..128 {
                for x in 0..4 {
                    // Of each two rows the darker one, so that lines stay whole.
                    spare[(y0 + y) * 8 + x0 + x] = from.map_or(0, |i| {
                        let at = |dx| ready[i][y * 16 + 2 * x + dx] | ready[i][y * 16 + 8 + 2 * x + dx];
                        u32::from(narrow(at(0))) << 16 | u32::from(narrow(at(1)))
                    });
                }
            }
        }
        from.iter().any(Option::is_some)
    }

    /// Where a new picture goes: over the one that was not used for longest.
    fn oldest(&self) -> usize {
        let age = |s: &Option<Slot>| s.map_or(0, |s| s.used + 1);
        self.slots.iter().enumerate().min_by_key(|(_, s)| age(s)).map_or(0, |s| s.0)
    }
}

/// Each pixel twice.
fn widen(v: u16) -> u32 {
    let mut v = u32::from(v);
    for (shift, mask) in [(8, 0x00ff_00ff), (4, 0x0f0f_0f0f), (2, 0x3333_3333), (1, 0x5555_5555)] {
        v = (v | v << shift) & mask;
    }
    v | v << 1
}

/// Of each two pixels the darker one.
fn narrow(v: u32) -> u16 {
    let mut v = (v | v >> 1) & 0x5555_5555;
    for (shift, mask) in [(1, 0x3333_3333), (2, 0x0f0f_0f0f), (4, 0x00ff_00ff), (8, 0x0000_ffff)] {
        v = (v | v >> shift) & mask;
    }
    v as u16
}

struct Search {
    what: Str<48>,
    /// The results are those of `what`.
    done: bool,
    found: [Option<Named>; FOUND],
}

/// Something outside the maps that the owner asked for.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Wishes {
    /// Delete this file, then do as with `look`.
    pub delete: Option<usize>,
    /// The maps on the card are others: [`Files::look`], [`Painter::open`]
    /// and [`Map::set_catalog`]. Before that nothing is drawn.
    pub look: bool,
    pub restart_gps: bool,
}

/// The half that belongs to the screens. See the [module's](self)
/// description.
pub struct Map<'m> {
    cache: RefCell<Cache<'m>>,
    maps: Catalog,
    /// The pictures are of another card than the one that is in now.
    is_stale: bool,
    search: RefCell<Search>,
    place: Option<(World, u8)>,
    fix: Option<Fix>,
    satellites: [Option<Satellite>; SATELLITES],
    pins: [Option<Pin>; PINS],
    /// The place that a program in Rune has shown last.
    shown: Cell<Option<Pin>>,
    /// The track that is recorded.
    pub recorder: Recorder<'m>,
    /// Those that are finished, and the owner's places.
    pub(crate) walks: Walks<'m>,
    wishes: Wishes,
    pub(crate) downloads: Downloads,
    pub(crate) online: Online,
    look: Look,
    ms: u64,
    words: &'static Strings,
}

impl<'m> Map<'m> {
    #[must_use]
    pub fn new(shelf: &'m mut Shelf) -> Self {
        let cache = Cache { pictures: None, slots: [None; PICTURES], now: 0, wanted: None };
        Self {
            cache: RefCell::new(cache),
            maps: Catalog::default(),
            is_stale: false,
            search: RefCell::new(Search { what: Str::new(), done: true, found: [None; FOUND] }),
            place: None,
            fix: None,
            satellites: [None; SATELLITES],
            pins: [None; PINS],
            shown: Cell::new(None),
            recorder: Recorder::new(&mut shelf.points),
            walks: Walks::new(&mut shelf.sheets),
            wishes: Wishes::default(),
            downloads: Downloads::new(),
            online: Online::new(),
            look: Look::Street,
            ms: 0,
            words: &EN,
        }
    }

    /// Pictures come from there instead of [`tiles::SOURCE`]. For tests.
    pub fn set_online_source(&mut self, source: &'static str) {
        self.online.source = source;
    }

    /// When [`Map::exchange`] has something to do next.
    #[must_use]
    pub fn due(&self) -> Option<u64> {
        self.online.due()
    }

    /// Carries orders for pictures to the task on the network, and what it
    /// says back. `how`: the owner wants them, and why they cannot come. True
    /// if the screen may show something else now.
    pub(crate) fn exchange<M: RawMutex>(
        &mut self,
        line: &Line<M>,
        how: (bool, Option<&'static str>),
        (ms, utc): (u64, u32),
    ) -> bool {
        self.ms = ms;
        let Self { online, maps, cache, .. } = self;
        let was_on = online.is_on();
        let c = cache.get_mut();
        let seen = c.wanted.map(|w| (w.zoom, w.x, w.y));
        let new = online.exchange(line, how, seen, |p| maps.tile(p).is_none(), (ms, utc), self.words);
        if was_on && !online.is_on() {
            // Here too nothing is left of them.
            for s in &mut c.slots {
                _ = s.take_if(|s| maps.tile(s.place).is_none());
            }
        }
        new
    }

    /// The map is blank until it gets them, and draws again what is seen.
    pub fn set_pictures(&mut self, pictures: &'m mut Pictures) {
        self.cache.get_mut().pictures = Some(pictures);
    }

    /// Gives up the pictures, for somebody who needs the memory more. Whatever
    /// is in it when it comes back does no harm.
    pub fn take_pictures(&mut self) -> Option<&'m mut Pictures> {
        let c = self.cache.get_mut();
        c.slots = [None; PICTURES];
        c.pictures.take()
    }

    /// Takes the maps that [`Painter::open`] has found.
    pub fn set_catalog(&mut self, maps: Catalog) {
        if !core::mem::take(&mut self.is_stale) && maps == self.maps {
            return;
        }
        self.maps = maps;
        // What was not found before may be there now.
        let s = self.search.get_mut();
        s.done &= s.what.is_empty();
        let c = self.cache.get_mut();
        c.slots = [None; PICTURES];
        if self.place.is_none() {
            self.place = self.area_place(0);
        }
    }

    /// The most urgent piece of work, if there is any. The same one comes
    /// again until it is delivered.
    pub fn next_job(&mut self) -> Option<Job> {
        if self.wishes.look || self.wishes.delete.is_some() || self.downloads.is_finished() {
            // The files that the painter has open may be gone.
            return None;
        }
        if self.online.forgets() {
            return Some(Job::Forget);
        }
        let s = self.search.get_mut();
        if !s.done {
            let near = self.fix.map(|f| World::new(f.at)).or(self.place.map(|p| p.0)).unwrap_or_default();
            return Some(Job::Names { what: s.what, near, words: self.words });
        }
        let c = self.cache.get_mut();
        c.pictures.as_ref()?;
        let w = c.wanted?;
        let n = 1i32 << w.zoom;
        // Twice the distance from the middle of the view; the ring around it
        // comes after all that can be seen.
        let far = |x: i32, y: i32| {
            let seen = (w.x.0..=w.x.1).contains(&x) && (w.y.0..=w.y.1).contains(&y);
            (2 * x - w.x.0 - w.x.1).abs() + (2 * y - w.y.0 - w.y.1).abs() + if seen { 0 } else { 100 }
        };
        let all = (w.y.0 - 1..=w.y.1 + 1).flat_map(|y| (w.x.0 - 1..=w.x.1 + 1).map(move |x| (x, y)));
        let missing = all.filter(|(_, y)| (0..n).contains(y)).filter_map(|(x, y)| {
            let p = Place { zoom: w.zoom, x: x.rem_euclid(n) as u32, y: y as u32, large: w.large };
            c.find(p).is_none().then_some((far(x, y), p))
        });
        let first = missing.clone().filter(|m| self.maps.tile(m.1).is_some()).min_by_key(|m| m.0);
        if let Some((_, p)) = first {
            return Some(Job::Picture(p, self.look));
        }
        if !self.online.is_on() {
            return None;
        }
        if let Some(a) = self.online.arrived() {
            return Some(Job::Arrived(a));
        }
        let unknown = missing.filter(|m| self.maps.tile(m.1).is_none() && !self.online.lacks(m.1));
        unknown.min_by_key(|m| m.0).map(|m| Job::Kept(m.1))
    }

    /// Takes a result. True if the screen may show something else now.
    pub fn deliver(&mut self, done: &Done<'_>) -> bool {
        match done {
            // Or it is for somebody else by now.
            Done::Picture(p, look, picture) => *look == self.look && self.cache.get_mut().put(*p, picture),
            Done::Kept(p, found) => {
                self.online.found(*p, found.map(|f| f.0));
                found.is_some_and(|f| self.cache.get_mut().put(*p, f.1))
            }
            Done::Developed(p, picture) => {
                self.online.developed(*p, picture.is_some(), self.words, self.ms);
                // What is wrong with it is there to be seen too.
                let c = self.cache.get_mut();
                // Its names are in the picture, in one size.
                let p = Place { large: c.wanted.is_some_and(|w| w.large), ..*p };
                picture.is_none_or(|b| c.put(p, b))
            }
            Done::Forgotten => {
                self.online.has_forgotten();
                false
            }
            Done::Names(what, found) => {
                let s = self.search.get_mut();
                // Otherwise more was typed meanwhile.
                let same = s.what == *what;
                if same {
                    (s.found, s.done) = (*found, true);
                }
                same
            }
        }
    }

    /// For what it says itself.
    pub fn set_words(&mut self, words: &'static Strings) {
        self.words = words;
    }

    /// Whom the maps on the card are drawn for.
    pub fn set_look(&mut self, look: Look) {
        if core::mem::replace(&mut self.look, look) != look {
            self.cache.get_mut().slots = [None; PICTURES];
        }
    }

    /// The receiver's news, `utc` in seconds since 1970. `None` when it has
    /// lost the sky.
    pub fn set_fix(&mut self, fix: Option<Fix>, utc: u32) {
        self.fix = fix;
        if let Some(f) = fix {
            self.recorder.take(&f, utc);
        }
    }

    /// The satellites in view; those in use should come first.
    pub fn set_satellites(&mut self, all: &[Satellite]) {
        self.satellites = core::array::from_fn(|i| all.get(i).copied());
    }

    /// The people who share where they are.
    pub fn set_pins(&mut self, all: impl IntoIterator<Item = Pin>) {
        self.pins = [None; PINS];
        self.pins.iter_mut().zip(all).for_each(|(to, p)| *to = Some(p));
    }

    /// Keeps a place for the screen, and gives the number that
    /// [`Maps::place`] knows it by.
    pub(crate) fn show(&self, pin: Pin) -> u32 {
        self.shown.set(Some(pin));
        SHOWN
    }

    pub fn take_wishes(&mut self) -> Wishes {
        let finished = self.downloads.take_finished();
        let w = core::mem::take(&mut self.wishes);
        Wishes { look: w.look || finished || w.delete.is_some(), ..w }
    }

    /// There is a card now, perhaps another one; or there is none.
    pub(crate) fn set_card(&mut self, there: bool) {
        self.downloads.set_card(there);
        self.online.set_card(there);
        self.walks.set_card(there);
        self.is_stale = true;
        self.wishes.look = true;
    }

    /// Somebody else has changed files on the card, perhaps maps.
    pub(crate) fn look_again(&mut self) {
        self.walks.read_again();
        self.wishes.look = true;
    }

    /// Downloads that are not in the list as maps.
    fn new_ones(&self) -> impl Iterator<Item = &crate::fetch::Job> {
        self.downloads.jobs().filter(|j| !self.known().any(|k| k.1.file == j.file))
    }

    /// One in the list that is no map yet.
    fn new_one(&self, i: usize) -> Option<&crate::fetch::Job> {
        self.new_ones().nth(i.checked_sub(self.known().count())?)
    }

    fn known(&self) -> impl Iterator<Item = (usize, &Info)> {
        self.maps.0.iter().enumerate().filter_map(|(i, m)| Some((i, m.as_ref()?)))
    }
}

/// Whether a word of `name` begins with `what`, as in the names of the maps.
fn has_word(name: &str, what: &str) -> bool {
    let key = |s: &str| {
        let mut k = Str::<96>::new();
        s.trim().chars().for_each(|c| fold(c, |c| k.push_str(c.encode_utf8(&mut [0; 4]))));
        k
    };
    let (name, what) = (key(name), key(what));
    let mut found = name.match_indices(what.as_str()).map(|m| m.0);
    !what.is_empty() && found.any(|i| i == 0 || name.as_bytes()[i - 1] == b' ')
}

impl Finder for Map<'_> {
    fn find(&self, what: &str, hit: &mut dyn FnMut(Hit)) {
        let mut s = self.search.borrow_mut();
        if s.what != what {
            // The old results stay out: they belong to other words.
            *s = Search { what: what.into(), done: what.is_empty(), found: [None; FOUND] };
        }
        let words = self.words;
        let between = |me: LatLon, to: LatLon| -> Str<40> {
            let metres = distance_mm(me, to) / 1000;
            let way = words.compass[(usize::from(bearing(me, to)) + 2250) / 4500 % 8];
            if metres < 1000 {
                text!("{metres} m {way}")
            } else {
                text!("{}.{} km {way}", metres / 1000, metres / 100 % 10)
            }
        };
        let far = |to: LatLon, or: Str<40>| self.fix.map_or(or, |me| between(me.at, to));
        // Streets share their names. Without a position the map is what one
        // sees, and the search began at its middle.
        let found_at = |to: LatLon, or: Str<40>| match (self.fix, self.place) {
            (None, Some(p)) => text!("{} {}", between(p.0.lat_lon(), to), words.from_middle),
            _ => far(to, or),
        };
        if let Some(p) = grid_place(what) {
            hit(Hit {
                kind: Kind::Place,
                id: GRID,
                title: p.name.as_str().into(),
                detail: far(p.at.lat_lon(), Str::new()),
            });
        }
        for (i, p) in self.walks.places().iter().enumerate().filter(|p| has_word(&p.1.name, what)) {
            let detail = far(p.at.lat_lon(), words.my_places.into());
            hit(Hit { kind: Kind::Place, id: OWN + i as u32, title: p.name.as_str().into(), detail });
        }
        for f in s.found.iter().flatten() {
            if f.id >= NEAR {
                let detail = found_at(f.at, words.maps.into());
                hit(Hit { kind: Kind::Place, id: f.id, title: f.name.as_str().into(), detail });
                continue;
            }
            let map = self.maps.0[f.id as usize >> 28 & (MAPS - 1)].map_or(Str::new(), |m| m.name.as_str().into());
            let detail = found_at(f.at, map);
            hit(Hit { kind: Kind::Place, id: f.id, title: f.name.as_str().into(), detail });
        }
    }
}

impl Maps for Map<'_> {
    fn draw_map(&self, v: &MapView, put: &mut dyn FnMut(i32, i32, &[u32; MAP_WORDS])) {
        let c = &mut *self.cache.borrow_mut();
        let span = |at: i32, len: i32| (at.div_euclid(SIDE), (at + len - 1).div_euclid(SIDE));
        // As `World::pixel`, which the view was made with.
        let zoom = v.zoom.min(MAX_ZOOM);
        let w = Wanted { zoom, x: span(v.x, v.w), y: span(v.y, v.h), large: v.large };
        (c.wanted, c.now) = (Some(w), c.now.wrapping_add(1));
        let n = 1i32 << zoom;
        for y in w.y.0.max(0)..=w.y.1.min(n - 1) {
            for x in w.x.0..=w.x.1 {
                let p = Place { zoom, x: x.rem_euclid(n) as u32, y: y as u32, large: v.large };
                let (dx, dy) = (x * SIDE - v.x, y * SIDE - v.y);
                if let Some(i) = c.find(p) {
                    if let Some(s) = &mut c.slots[i] {
                        s.used = c.now;
                    }
                    if let Some(all) = &c.pictures {
                        put(dx, dy, &all.ready[i]);
                    }
                    continue;
                }
                let is_covered = self.maps.tile(p).is_some();
                let stands_in = (is_covered || self.online.is_on()) && c.stand_in(p);
                if is_covered && !stands_in {
                    continue;
                }
                let Some(all) = &mut c.pictures else { continue };
                if !stands_in {
                    outside(&mut all.spare);
                }
                put(dx, dy, &all.spare);
            }
        }
    }
    fn map_place(&self) -> (World, u8) {
        self.place.unwrap_or((World { x: 1 << 31, y: 1 << 31 }, 2))
    }
    fn set_map_place(&mut self, at: World, zoom: u8) {
        self.place = Some((at, zoom.min(MAX_ZOOM)));
    }
    fn map_credit(&self) -> Str<64> {
        let here = self.map_place().0.lat_lon();
        let covers = |m: &Info| {
            let h = &m.header;
            (h.min.lat..=h.max.lat).contains(&here.lat) && (h.min.lon..=h.max.lon).contains(&here.lon)
        };
        let m = self.known().find(|m| covers(m.1));
        if m.is_none() && self.online.is_on() {
            return tiles::CREDIT.into();
        }
        let m = m.or_else(|| self.known().next());
        m.map_or(Str::new(), |m| m.1.credit)
    }
    fn fix(&self) -> Option<Fix> {
        self.fix
    }
    fn satellite(&self, i: usize) -> Option<Satellite> {
        self.satellites.get(i).copied().flatten()
    }
    fn restart_gps(&mut self) {
        self.wishes.restart_gps = true;
        (self.fix, self.satellites) = (None, [None; SATELLITES]);
    }
    fn pin(&self, i: usize) -> Option<Pin> {
        self.pins.get(i).copied().flatten()
    }
    fn place(&self, id: u32) -> Option<Pin> {
        if id == SHOWN {
            return self.shown.get();
        }
        if id == GRID {
            return grid_place(&self.search.borrow().what);
        }
        if let Some(i) = id.checked_sub(OWN) {
            return self.walks.places().get(i as usize).copied();
        }
        let s = self.search.borrow();
        let f = s.found.iter().flatten().find(|f| f.id == id)?;
        Some(Pin { at: World::new(f.at), name: f.name })
    }
    fn named_from(&self, id: u32) -> Option<u8> {
        self.search.borrow().found.iter().flatten().find(|f| f.id == id)?.named_from
    }
    fn map_trouble(&self) -> &'static str {
        self.online.trouble()
    }
    fn map_edges(&self) -> Option<(World, World)> {
        if self.online.is_on() {
            return None;
        }
        let boxes = self.known().map(|m| (World::new(m.1.header.min), World::new(m.1.header.max)));
        boxes
            .reduce(|(a, b), (c, d)| {
                // Around the world, the shorter way from one to the other.
                let (first, last, other, end) =
                    if c.x.wrapping_sub(a.x) < 1 << 31 { (a.x, b.x, c.x, d.x) } else { (c.x, d.x, a.x, b.x) };
                let long = u64::from(last.wrapping_sub(first));
                let long = long.max(u64::from(other.wrapping_sub(first)) + u64::from(end.wrapping_sub(other)));
                let x = first.wrapping_add(long.min(u32::MAX.into()) as u32);
                // North is up: the smaller corner of a header has the larger y.
                (World { x: first, y: a.y.max(c.y) }, World { x, y: b.y.min(d.y) })
            })
            .map(|(a, b)| (World { x: a.x, y: b.y }, World { x: b.x, y: a.y }))
    }
    fn area(&self, i: usize) -> Option<MapArea> {
        let d = &self.downloads;
        if let Some(j) = self.new_one(i) {
            let (loading, trouble) = (Some(j.percent), d.trouble(j, self.words));
            return Some(MapArea { name: j.title, loading, trouble, ..MapArea::default() });
        }
        let m = self.known().nth(i)?.1;
        let day = (m.header.data_time != 0).then_some((m.header.data_time / 86_400) as Day);
        let job = d.job_of(&m.file).filter(|_| !m.file.is_empty());
        let (loading, trouble) = (job.map(|j| j.percent), job.map_or("", |j| d.trouble(j, self.words)));
        Some(MapArea { name: m.name, bytes: m.bytes, day, loading, trouble, built_in: None })
    }
    fn area_place(&self, i: usize) -> Option<(World, u8)> {
        let h = &self.known().nth(i)?.1.header;
        let (a, b) = (World::new(h.min), World::new(h.max));
        let middle = World { x: a.x.wrapping_add(b.x.wrapping_sub(a.x) / 2), y: b.y / 2 + a.y / 2 };
        let fits = |z: &u8| b.x.wrapping_sub(a.x) >> (24 - z) < 240 && a.y.abs_diff(b.y) >> (24 - z) < 260;
        // Not further out than the map itself goes.
        let least = h.levels.iter().flatten().next().map_or(2, |l| l.zoom);
        Some((middle, (2..=18).rev().find(fits).unwrap_or(2).max(least)))
    }
    fn update_area(&mut self, i: usize) -> bool {
        if let Some(file) = self.new_one(i).map(|j| j.file) {
            return self.downloads.retry(&file);
        }
        let Some(m) = self.known().nth(i).map(|m| *m.1).filter(|m| !m.file.is_empty()) else { return false };
        let zooms = m.header.levels.iter().flatten().count() as u8;
        self.downloads.update(&m.file, &m.name, m.header.min, m.header.max, zooms)
    }
    fn delete_area(&mut self, i: usize) {
        if let Some(file) = self.new_one(i).map(|j| j.file) {
            self.downloads.drop_job(&file);
            return;
        }
        let Some((file, name)) = self.known().nth(i).map(|m| (m.0, m.1.file)) else { return };
        // While a newer one is on its way, only that one is given up.
        if name.is_empty() || !self.downloads.drop_job(&name) {
            self.wishes.delete = Some(file);
        }
    }
    fn map_server(&self) -> MapServer {
        self.downloads.server(self.words)
    }
    fn set_map_server(&mut self, address: &str) -> Result<(), &'static str> {
        self.downloads.set_server(address, self.words)
    }
    fn map_source(&self, i: usize) -> Option<MapSource> {
        self.downloads.source(i)
    }
    fn plan_area(&self, w: &AreaWish) -> AreaPlan {
        self.downloads.plan(w)
    }
    fn fetch_area(&mut self, w: &AreaWish) {
        let Self { downloads, maps, .. } = self;
        downloads.fetch(w, |file| maps.0.iter().flatten().any(|m| m.file == file));
    }
    fn trip(&self) -> Option<Trip> {
        self.recorder.trip()
    }
    fn trip_key(&mut self, k: TripKey) {
        self.recorder.key(k);
    }
    fn trip_point(&self, i: usize) -> Option<World> {
        self.recorder.point(i)
    }
    fn my_place(&self, i: usize) -> Option<Pin> {
        self.walks.places().get(i).copied()
    }
    fn keep_place(&mut self, i: Option<usize>, p: &Pin) -> Result<(), PlaceFault> {
        self.walks.keep(i, p)
    }
    fn trash_place(&mut self, i: usize) -> bool {
        self.walks.drop_place(i)
    }
    fn restore_place(&mut self) -> bool {
        self.walks.bring_back()
    }
    fn look_for_tracks(&mut self) {
        self.walks.look_for_tracks();
    }
    fn track_list(&self) -> Listing {
        self.walks.listing()
    }
    fn track_file(&self, i: usize) -> Option<TrackFile> {
        self.walks.track(i)
    }
    /// The folder's work, by [`Walks::place`].
    fn trash_track(&mut self, _: usize) -> Option<u32> {
        None
    }
    fn track_saving(&self) -> Saving {
        self.walks.saving(&self.recorder)
    }
    fn open_track(&mut self, i: usize) {
        self.walks.show(i);
    }
    /// The files belong to somebody else.
    fn open_track_file(&mut self, _: usize) -> bool {
        false
    }
    fn shown_place(&self, i: usize) -> Option<Pin> {
        self.walks.mark(i)
    }
    fn track_shown(&self) -> Option<TrackShown> {
        self.walks.shown()
    }
    fn shown_point(&self, i: usize) -> Option<World> {
        self.walks.point(i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hand_map::format::Level;

    fn with_a_map(map: &mut Map<'_>) {
        let level = Level { zoom: 6, x0: 0, y0: 0, w: 64, h: 64, directory: 500 };
        let header = Header { levels: [Some(level), None, None, None, None, None], ..Header::default() };
        map.maps.0[0] = Some(Info { header, ..Info::default() });
    }

    /// The memory for them is that in which a code is compared.
    #[test]
    fn the_pictures_go_and_come_back() {
        let (mut shelf, mut pictures) = (Box::<Shelf>::default(), Box::new(Pictures::NEW));
        let mut map = Map::new(&mut shelf);
        with_a_map(&mut map);
        let v = MapView { zoom: 6, x: 256, y: 256, w: 256, h: 256, large: false };
        let place = Place { zoom: 6, x: 1, y: 1, large: false };
        let done = Done::Picture(place, Look::Street, &Bitmap([7; MAP_WORDS]));
        let blacks = |map: &Map<'_>| {
            let mut n = 0;
            map.draw_map(&v, &mut |_, _, p| n += usize::from(p[0] == 7));
            n
        };
        assert_eq!((blacks(&map), map.next_job(), map.deliver(&done)), (0, None, false));
        map.set_pictures(&mut pictures);
        for _ in 0..2 {
            assert_eq!((blacks(&map), map.next_job()), (0, Some(Job::Picture(place, Look::Street))));
            assert!(map.deliver(&done));
            assert_eq!(blacks(&map), 1);
            let pictures = map.take_pictures().unwrap();
            assert_eq!((blacks(&map), map.next_job(), map.deliver(&done)), (0, None, false));
            assert!(map.take_pictures().is_none());
            pictures.ready.fill([7; MAP_WORDS]);
            map.set_pictures(pictures);
        }
    }

    /// Zooms come from the screens, from programs and from the other half; none may be too deep to compute with.
    #[test]
    fn a_zoom_from_outside_is_limited() {
        let (mut shelf, mut pictures) = (Box::<Shelf>::default(), Box::new(Pictures::NEW));
        let mut map = Map::new(&mut shelf);
        map.set_pictures(&mut pictures);
        with_a_map(&mut map);
        let corner = World { x: u32::MAX, y: u32::MAX };
        for zoom in [0, 6, 9, 21, 22, 23, 24, 31, 32, 38, 255] {
            map.set_map_place(corner, zoom);
            assert_eq!(map.map_place(), (corner, zoom.min(MAX_ZOOM)));
            for at in [World::default(), corner] {
                let (x, y) = at.pixel(zoom);
                let v = MapView { zoom, x: x - 120, y: y - 125, w: 240, h: 250, large: false };
                let mut pieces = 0;
                map.draw_map(&v, &mut |_, _, _| pieces += 1);
                let job = map.next_job();
                assert!(job.is_none_or(|j| matches!(j, Job::Picture(p, _) if p.zoom <= MAX_ZOOM)));
                let place = Place { zoom, x: x as u32 >> 8, y: y as u32 >> 8, large: false };
                assert_eq!(map.maps.tile(place).is_some(), (6..=6 + Part::MAX_DEEPER).contains(&zoom), "{zoom}");
                map.deliver(&Done::Picture(place, Look::Street, &Bitmap([!0; MAP_WORDS])));
                map.draw_map(&v, &mut |_, _, _| pieces += 1);
            }
        }
    }

    #[test]
    fn the_name_itself_comes_first() {
        let mut all = [
            ("Neu Triesen", MapKind::Village),
            ("Triesen Schule", MapKind::Place),
            ("Triesenbach", MapKind::Stream),
            ("Gasthof Triesen", MapKind::Lodging),
            ("Triesenberg", MapKind::Village),
            ("Triesen", MapKind::Village),
        ];
        all.sort_by_key(|(name, kind)| order(name, "triesen", *kind));
        assert_eq!(
            all.map(|a| a.0),
            ["Triesen", "Triesenberg", "Triesenbach", "Triesen Schule", "Neu Triesen", "Gasthof Triesen"]
        );
    }

    #[test]
    fn the_edges_of_all_maps_together() {
        let mut shelf = Box::<Shelf>::default();
        let mut map = Map::new(&mut shelf);
        assert_eq!(map.map_edges(), None);
        let at = |lat: i32, lon: i32| LatLon { lat: lat * 10_000_000, lon: lon * 10_000_000 };
        let info = |min, max| Some(Info { header: Header { min, max, ..Header::default() }, ..Info::default() });
        let mut edges = |a, b| {
            (map.maps.0[0], map.maps.0[1]) = (a, b);
            map.map_edges().map(|(a, b)| (a.x, a.y, b.x, b.y))
        };
        let want = |nw: LatLon, se: LatLon| {
            let (a, b) = (World::new(nw), World::new(se));
            Some((a.x, a.y, b.x, b.y))
        };
        let (alps, isle) = (info(at(46, 9), at(48, 10)), info(at(60, -20), at(66, -10)));
        assert_eq!(edges(alps, None), want(at(48, 9), at(46, 10)));
        for (a, b) in [(alps, isle), (isle, alps)] {
            assert_eq!(edges(a, b), want(at(66, -20), at(46, 10)));
        }
        // One within the other, and two on both sides of the date line.
        assert_eq!(edges(info(at(40, 0), at(50, 20)), alps), want(at(50, 0), at(40, 20)));
        let (east, west) = (info(at(-20, 170), at(-10, 178)), info(at(-20, -175), at(-10, -170)));
        for (a, b) in [(east, west), (west, east)] {
            assert_eq!(edges(a, b), want(at(-10, 170), at(-20, -170)));
        }
    }

    #[test]
    fn stand_ins_keep_every_line() {
        for v in [0, 1, 0x8000, 0x1234, 0xffff] {
            let wide = widen(v);
            for i in 0..16 {
                assert_eq!(wide >> (2 * i) & 3, if v >> i & 1 != 0 { 3 } else { 0 });
            }
            assert_eq!(narrow(wide), v);
            assert_eq!(narrow(wide & 0x5555_5555), v);
            assert_eq!(narrow(wide & 0xaaaa_aaaa), v);
        }
    }
}

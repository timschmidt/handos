//! Collecting features in tiles and writing the file.
use super::cut::{P, Range, cut, simplify, simplify_ring};
use super::osm::{self, Item, Size};
use super::pm;
use super::sea::{Land, sea};
use super::thin::{self, OPEN, ZOOMS, cut_name, encode, from_zoom, name_at, shown};
use super::{project, raster::Pt, unproject};
use anyhow::{Context, ensure};
use hand_map::format::{EXTENT, HEADER_LEN, Header, Kind, LatLon, Level, Shape};
use hand_map::names::{Record, fold};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashSet};
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

const ATTRIBUTION: &str = "© OpenStreetMap contributors, ODbL (openstreetmap.org/copyright)";

fn degrees(p: LatLon) -> P {
    (f64::from(p.lon) / 1e7, f64::from(p.lat) / 1e7)
}

fn world(p: LatLon) -> P {
    let (lon, lat) = degrees(p);
    project(lon, lat)
}

/// Tiles of a zoom that a rectangle (west, south, east, north) touches.
pub fn tiles(zoom: u8, [w, s, e, n]: [f64; 4]) -> Range {
    let side = f64::from(1u32 << zoom);
    let (a, b) = (project(w, n), project(e, s));
    let t = |v: f64| ((v * side).max(0.0) as u32).min((1 << zoom) - 1);
    Range { x: (t(a.0), t(b.0)), y: (t(a.1), t(b.1)) }
}

/// Unfinished tiles, by zoom, row and column; the content is encoded as in
/// the file.
pub type Tiles = BTreeMap<(u8, u32, u32), Vec<u8>>;

/// What a group of features adds to the map.
#[derive(Default)]
pub struct Share {
    pub tiles: Tiles,
    names: Vec<(Kind, LatLon, String)>,
    /// Cells of [`LAND_ZOOM`] with roads and buildings.
    land: HashSet<(i32, i32)>,
    /// West, south, east, north of roads and places.
    bounds: Option<[f64; 4]>,
    pub features: usize,
    /// Settlements, to check the sea against.
    places: Vec<LatLon>,
}

const LAND_ZOOM: u8 = 14;

fn wider(a: Option<[f64; 4]>, b: Option<[f64; 4]>) -> Option<[f64; 4]> {
    match (a, b) {
        (Some(a), Some(b)) => Some([a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]),
        (a, b) => a.or(b),
    }
}

impl Share {
    pub fn put(&mut self, zoom: u8, x: u32, y: u32, kind: Kind, name: &str, parts: &[Vec<Pt>]) {
        encode(kind, name, parts, self.tiles.entry((zoom, y, x)).or_default());
    }

    pub fn name(&mut self, kind: Kind, at: LatLon, name: &str) {
        if !name.is_empty() && !matches!(kind, Kind::Border | Kind::Coast) {
            self.names.push((kind, at, name.to_owned()));
        }
    }

    fn add(&mut self, item: &Item, limit: Option<[f64; 4]>) {
        let Some(&middle) = item.parts.first().and_then(|p| p.get(p.len() / 2)) else { return };
        self.features += 1;
        self.name(item.kind, middle, &item.name);
        if item.kind >= Kind::Path {
            for p in item.parts.iter().flatten() {
                let (lon, lat) = degrees(*p);
                self.bounds = wider(self.bounds, Some([lon, lat, lon, lat]));
            }
        }
        if item.kind.shape() == Shape::Point && item.kind <= Kind::Suburb {
            self.places.push(middle);
        }
        let world: Vec<Vec<P>> = item.parts.iter().map(|p| p.iter().map(|p| world(*p)).collect()).collect();
        if matches!(item.kind, k if k == Kind::Building || (Kind::Service..=Kind::Motorway).contains(&k)) {
            let cell = 1.0 / f64::from(1u32 << LAND_ZOOM);
            self.land.extend(world.iter().flatten().map(|p| Land::key(cell, *p)));
        }
        for zoom in ZOOMS.into_iter().filter(|&z| z >= from_zoom(item.kind).max(item.from.min(15))) {
            let size = match item.size {
                Size::None => None,
                Size::People(n) => Some(((n / 100).min(100_000) as i32, 0)),
                Size::Room(w, h) => {
                    let unit = f64::from(1u32 << zoom) * f64::from(EXTENT) / 3.6e9;
                    let lat = degrees(middle).1.to_radians().cos();
                    let size = (f64::from(w) * unit, f64::from(h) * unit / lat);
                    // Too small for any name, however far this tile is enlarged.
                    let pixel = f64::from(16 >> (shown(zoom) - zoom));
                    if size.0 < 24.0 * pixel || size.1 < 10.0 * pixel {
                        continue;
                    }
                    Some((size.0 as i32, size.1 as i32))
                }
            };
            let name = name_at(item.kind, zoom, &item.name, &item.number);
            self.shape(item.kind, name, &world, size, zoom, limit);
        }
    }

    /// Cut a shape given in fractions of the world into the tiles of a zoom.
    fn shape(&mut self, kind: Kind, name: &str, world: &[Vec<P>], size: Option<Pt>, zoom: u8, limit: Option<[f64; 4]>) {
        let scale = f64::from(1u32 << zoom) * f64::from(EXTENT);
        let limit = limit.map_or(Range { x: (0, (1 << zoom) - 1), y: (0, (1 << zoom) - 1) }, |b| tiles(zoom, b));
        let shape = kind.shape();
        // A fine first pass; the last word has `thin`.
        let tolerance = 2.0;
        let mut parts = Vec::new();
        for part in world {
            let p: Vec<P> = part.iter().map(|p| (p.0 * scale, p.1 * scale)).collect();
            match shape {
                Shape::Area => {
                    let p = simplify_ring(&p, tolerance);
                    if !p.is_empty() && !is_speck(&p, zoom) {
                        parts.push(p);
                    }
                }
                Shape::Line => parts.push(simplify(&p, tolerance)),
                Shape::Point => parts.push(p),
            }
        }
        cut(shape, parts, limit, &mut |x, y, parts| match size {
            Some(s) => {
                let at = parts[0][0];
                self.put(zoom, x, y, kind, name, &[vec![at, (at.0 + s.0, at.1 + s.1)]]);
            }
            None => self.put(zoom, x, y, kind, name, parts),
        });
    }
}

/// An area that covers no cell of the grid in which `thin` joins areas. At
/// the deepest zoom nothing is a speck here.
fn is_speck(p: &[P], zoom: u8) -> bool {
    let cell = if zoom == ZOOMS[4] { return false } else { 4.0 };
    let (x, y) = p.iter().fold(((f64::MAX, f64::MIN), (f64::MAX, f64::MIN)), |(x, y), q| {
        ((x.0.min(q.0), x.1.max(q.0)), (y.0.min(q.1), y.1.max(q.1)))
    });
    // Middles of cells lie at odd multiples of half a cell.
    let none = |(lo, hi): (f64, f64)| ((lo - cell / 2.0) / cell).ceil() * cell + cell / 2.0 > hi;
    none(x) || none(y)
}

/// The whole map before it is written.
#[derive(Default)]
pub struct Map {
    pub tiles: Tiles,
    names: Names,
    land: HashSet<(i32, i32)>,
    pub bounds: Option<[f64; 4]>,
    places: Vec<LatLon>,
    pub features: usize,
    pub data_time: u32,
    pub title: String,
    pub attribution: String,
}

/// Names for the search, each text stored once.
#[derive(Default)]
struct Names {
    /// Key, newline, name, newline, position and kind, as in the file.
    records: Vec<u8>,
    /// Offset of each word in `records`.
    words: Vec<u32>,
    seen: HashSet<(Kind, i32, i32, u64)>,
}

impl Names {
    /// The same street is many ways in OpenStreetMap; it is kept once per
    /// 2 km or so.
    fn add(&mut self, kind: Kind, at: LatLon, name: &str) {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let name: String = cut_name(name).chars().filter(|c| !c.is_control()).collect();
        let mut hash = DefaultHasher::new();
        name.hash(&mut hash);
        let step = if kind.shape() == Shape::Line { 200_000 } else { 1000 };
        if !self.seen.insert((kind, at.lat / step, at.lon / step, hash.finish())) {
            return;
        }
        let mut key = String::new();
        for c in name.chars() {
            fold(c, |c| {
                if c != ' ' || !(key.is_empty() || key.ends_with(' ')) {
                    key.push(c);
                }
            });
        }
        let key = cut_name(key.trim_end());
        let base = self.records.len() as u32;
        let starts = key.char_indices().filter(|&(i, c)| c != ' ' && (i == 0 || key.as_bytes()[i - 1] == b' '));
        self.words.extend(starts.map(|(i, _)| base + i as u32));
        self.records.extend(format!("{key}\n{name}\n").bytes());
        self.records.extend(Record { key, name: &name, at, kind }.tail());
    }

    fn sort(&mut self) {
        let key = |at: u32| {
            let r = Record::decode(&self.records[at as usize..]).expect("just written");
            // Among equal keys the more important kind first: towns before streets.
            (r.key, r.kind < Kind::City, r.kind, r.name, r.at)
        };
        self.words.par_sort_unstable_by(|&a, &b| key(a).cmp(&key(b)));
    }
}

impl Map {
    pub fn new(title: String) -> Self {
        Self { title, attribution: ATTRIBUTION.to_owned(), ..Self::default() }
    }

    pub fn take(&mut self, share: Share) {
        for (at, bytes) in share.tiles {
            let tile = self.tiles.entry(at).or_default();
            // Tiles are many: grow by halves, not to the double.
            if tile.capacity() < tile.len() + bytes.len() {
                tile.reserve_exact(bytes.len() + tile.len() / 2);
            }
            tile.extend(bytes);
        }
        share.names.iter().for_each(|(kind, at, name)| self.names.add(*kind, *at, name));
        self.land.extend(share.land);
        self.places.extend(share.places);
        self.bounds = wider(self.bounds, share.bounds);
        self.features += share.features;
    }

    /// Fill the sea inside `bbox`.
    fn add_sea(&mut self, coast: &[Vec<LatLon>], bbox: [f64; 4]) {
        if coast.is_empty() {
            return;
        }
        let ways: Vec<Vec<P>> = coast.iter().map(|w| w.iter().map(|p| world(*p)).collect()).collect();
        let (min, max) = (project(bbox[0], bbox[3]), project(bbox[2], bbox[1]));
        let land = Land { cell: 1.0 / f64::from(1u32 << LAND_ZOOM), cells: std::mem::take(&mut self.land) };
        let sea = sea(&ways, min, max, &land);
        let shares: Vec<Share> = ZOOMS
            .par_iter()
            .map(|&zoom| {
                let mut s = Share::default();
                s.shape(Kind::Sea, "", &sea.rings, None, zoom, Some(bbox));
                s.shape(Kind::Coast, "", &ways, None, zoom, Some(bbox));
                s.shape(Kind::Coast, OPEN, &sea.open, None, zoom, Some(bbox));
                s
            })
            .collect();
        // A coastline is only of use where the sea is open.
        shares.into_iter().for_each(|s| self.take(s));
        println!("sea: {} areas; {} loose ends of coast led out of the map", sea.rings.len(), sea.led_out);
        if let Some(first) = sea.left_out.first() {
            let (lon, lat) = unproject(*first);
            let n = sea.left_out.len();
            println!("{n} stretches of coast do not fit their surroundings and are ignored, one at {lat:.5},{lon:.5}");
        }
        // A town in the sea means that the coast was misread.
        let wet = |p: &LatLon| {
            let q = world(*p);
            let hit =
                sea.rings.iter().flat_map(|r| r.iter().zip(r.iter().cycle().skip(1))).filter(|(a, b)| {
                    (a.1 <= q.1) != (b.1 <= q.1) && a.0 + (q.1 - a.1) * (b.0 - a.0) / (b.1 - a.1) <= q.0
                });
            hit.count() % 2 == 1
        };
        let wrong = self.places.par_iter().filter(|p| wet(p)).count();
        if wrong * 50 > self.places.len() {
            println!("warning: {wrong} of {} places lie in the sea; look at the coast of this map", self.places.len());
        }
    }

    /// Finish the tiles and write the file. Returns its length and how many
    /// pieces were left out of tiles that were too full.
    pub fn write(mut self, bbox: [f64; 4], out: &mut (impl Write + Seek)) -> anyhow::Result<(u64, usize)> {
        ensure!(bbox[0] < bbox[2] && bbox[1] < bbox[3], "the area is empty: {bbox:?} (order is west,south,east,north)");
        const FULL: &str = "the file would pass 4 GB; use --bbox to make several";
        let e7 = |lat: f64, lon: f64| LatLon { lat: (lat * 1e7) as i32, lon: (lon * 1e7) as i32 };
        let text = format!("{}\n{}", self.title.replace('\n', " "), self.attribution);
        let mut header = Header {
            min: e7(bbox[1], bbox[0]),
            max: e7(bbox[3], bbox[2]),
            data_time: self.data_time,
            text: HEADER_LEN as u32,
            text_len: text.len().try_into().context("the title is too long")?,
            ..Default::default()
        };
        // Everything but the tiles has a known length, so tiles can be
        // written as they are made and the directories after them.
        let mut at = HEADER_LEN as u64 + text.len() as u64;
        for (level, zoom) in header.levels.iter_mut().zip(ZOOMS) {
            let r = tiles(zoom, bbox);
            let size = |v: (u32, u32)| u16::try_from(v.1 - v.0 + 1).context("the area is too wide for one file");
            let l = Level {
                zoom,
                x0: r.x.0,
                y0: r.y.0,
                w: size(r.x)?,
                h: size(r.y)?,
                directory: at.try_into().ok().context(FULL)?,
            };
            at += 4 * (u64::from(l.tiles()) + 1);
            *level = Some(l);
        }
        self.names.sort();
        header.names = at.try_into().ok().context(FULL)?;
        header.name_count = self.names.words.len() as u32;
        let records = at + 4 * self.names.words.len() as u64;
        header.tiles = (records + self.names.records.len() as u64).try_into().ok().context(FULL)?;

        out.write_all(&[0; HEADER_LEN])?;
        out.write_all(text.as_bytes())?;
        out.seek(SeekFrom::Start(at))?;
        for w in &self.names.words {
            out.write_all(&(records as u32 + w).to_le_bytes())?;
        }
        out.write_all(&self.names.records)?;
        self.names = Names::default();

        let mut directory: Vec<u8> = Vec::new();
        let (mut length, mut dropped) = (0u64, 0);
        let mut raw = std::mem::take(&mut self.tiles);
        for level in header.levels.iter().flatten() {
            let all: Vec<(u32, u32)> =
                (0..u32::from(level.h)).flat_map(|y| (0..u32::from(level.w)).map(move |x| (y, x))).collect();
            for some in all.chunks(2048) {
                let work: Vec<Option<Vec<u8>>> =
                    some.iter().map(|&(y, x)| raw.remove(&(level.zoom, level.y0 + y, level.x0 + x))).collect();
                let done: Vec<(Vec<u8>, usize)> = work
                    .into_par_iter()
                    .map(|t| t.map_or_else(Default::default, |t| thin::finish(level.zoom, &t)))
                    .collect();
                for (tile, n) in done {
                    directory.extend(u32::try_from(length).ok().context(FULL)?.to_le_bytes());
                    length += tile.len() as u64;
                    header.largest = header.largest.max(tile.len() as u32);
                    dropped += n;
                    out.write_all(&tile)?;
                }
            }
            directory.extend(u32::try_from(length).ok().context(FULL)?.to_le_bytes());
        }
        let end = u64::from(header.tiles) + length;
        ensure!(end <= u64::from(u32::MAX), FULL);
        out.seek(SeekFrom::Start(HEADER_LEN as u64 + text.len() as u64))?;
        out.write_all(&directory)?;
        out.seek(SeekFrom::Start(0))?;
        out.write_all(&header.encode().ok().context("the area does not fit the format")?)?;
        out.flush()?;
        Ok((end, dropped))
    }

    pub fn save(self, bbox: [f64; 4], output: &Path) -> anyhow::Result<()> {
        let features = self.features;
        let file = std::fs::File::create(output).with_context(|| output.display().to_string())?;
        let (bytes, dropped) = self.write(bbox, &mut BufWriter::new(file))?;
        println!("{}: {:.1} MB from {features} features", output.display(), bytes as f64 / 1e6);
        if dropped > 0 {
            println!("{dropped} small pieces left out of tiles that were too full");
        }
        Ok(())
    }
}

fn peak_memory() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    s.lines().find_map(|l| l.strip_prefix("VmHWM:"))?.trim().trim_end_matches(" kB").parse().ok()
}

/// `input` is an OpenStreetMap extract, or a PMTiles file or its address.
pub fn build(input: &str, output: &Path, bbox: Option<[f64; 4]>, title: Option<&str>) -> anyhow::Result<()> {
    let title = title.unwrap_or_else(|| {
        let name = input.split(['?', '#']).next().unwrap_or(input);
        let name = name.rsplit('/').next().unwrap_or(name);
        name.trim_end_matches(".pmtiles").trim_end_matches(".osm.pbf").trim_end_matches("-latest")
    });
    let mut map = Map::new(title.to_owned());
    if pm::is_address(input) || input.ends_with(".pmtiles") {
        let bbox = pm::read(input, bbox, &mut map)?;
        return map.save(bbox, output);
    }
    let input = Path::new(input);
    let keep = |items: Vec<Item>| {
        let mut s = Share::default();
        items.iter().for_each(|i| s.add(i, bbox));
        s
    };
    let source = osm::read(input, keep, |share| {
        map.take(share);
        Ok(())
    })?;
    map.data_time = source.data_time;
    let bbox = match (bbox, map.bounds, source.bbox) {
        (Some(b), ..) => b,
        // Islands get some sea around them, but not all that the extract claims.
        (None, Some(b), Some(s)) => {
            const M: f64 = 0.05;
            [s[0].max(b[0] - M), s[1].max(b[1] - M), s[2].min(b[2] + M), s[3].min(b[3] + M)]
        }
        (None, Some(b), None) => b,
        (None, None, _) => anyhow::bail!("the extract has no roads and no places"),
    };
    map.add_sea(&source.coast, bbox);
    map.save(bbox, output)?;
    if source.broken > 0 {
        println!(
            "{} areas are incomplete, usually because the extract's edge cuts them; their closed rings are kept",
            source.broken
        );
    }
    if let Some(kb) = peak_memory() {
        println!("memory: {} MB at most, {} MB of it for nodes", kb >> 10, source.node_bytes >> 20);
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use hand_map::draw::{Bitmap, Part, SIZE, draw};
    use hand_map::format::{MAX_TILE, features};

    /// A finished file in memory.
    pub struct Made {
        pub header: Header,
        bytes: Vec<u8>,
    }

    impl Made {
        pub fn new(map: Map, bbox: [f64; 4]) -> Self {
            let mut out = std::io::Cursor::new(Vec::new());
            let (len, _) = map.write(bbox, &mut out).unwrap();
            let bytes = out.into_inner();
            assert_eq!(len, bytes.len() as u64);
            Self { header: Header::decode(bytes[..HEADER_LEN].try_into().unwrap()).unwrap(), bytes }
        }

        pub fn level(&self, zoom: u8) -> Level {
            *self.header.levels.iter().flatten().find(|l| l.zoom == zoom).unwrap()
        }

        pub fn tile(&self, zoom: u8, x: u32, y: u32) -> &[u8] {
            let at = self.level(zoom).entry(x, y).unwrap() as usize;
            let (at, len) = self.header.tile(self.bytes[at..at + 8].try_into().unwrap()).unwrap();
            &self.bytes[at as usize..][..len]
        }

        pub fn all(&self) -> Vec<(u8, u32, u32)> {
            let all = |l: &Level| {
                let (l, w) = (*l, u32::from(l.w));
                (0..l.tiles()).map(move |i| (l.zoom, l.x0 + i % w, l.y0 + i / w))
            };
            self.header.levels.iter().flatten().flat_map(all).collect()
        }

        pub fn records(&self) -> Vec<Record<'_>> {
            let word = |at: u32| u32::from_le_bytes(self.bytes[at as usize..][..4].try_into().unwrap());
            let one = |i| Record::decode(&self.bytes[word(self.header.names + 4 * i) as usize..]).unwrap();
            (0..self.header.name_count).map(one).collect()
        }
    }

    fn p(lon: f64, lat: f64) -> LatLon {
        LatLon { lat: (lat * 1e7).round() as i32, lon: (lon * 1e7).round() as i32 }
    }

    fn item(kind: Kind, name: &str, parts: Vec<Vec<LatLon>>) -> Item {
        Item { kind, name: name.into(), number: String::new(), from: 0, size: Size::None, parts }
    }

    fn map(items: &[Item]) -> Map {
        let mut share = Share::default();
        items.iter().for_each(|i| share.add(i, None));
        let mut map = Map::new("Test".into());
        map.take(share);
        map
    }

    #[test]
    fn a_small_map_reads_back() {
        let mut m = map(&[
            item(Kind::Primary, "Old Ridge Road", vec![vec![p(9.50, 47.10), p(9.56, 47.16)]]),
            item(Kind::Town, "Ridge", vec![vec![p(9.53, 47.13)]]),
        ]);
        m.data_time = 5;
        let m = Made::new(m, [9.50, 47.10, 9.56, 47.16]);
        assert_eq!((m.header.data_time, m.header.name_count), (5, 4));
        let (mut roads, mut towns, mut largest) = (0, 0, 0);
        for (z, x, y) in m.all() {
            let tile = m.tile(z, x, y);
            largest = largest.max(tile.len());
            for f in features(tile) {
                roads += usize::from(f.kind == Kind::Primary);
                towns += usize::from(f.kind == Kind::Town && z == 15);
            }
        }
        assert!(roads > 3 && towns == 1, "{roads} {towns}");
        assert_eq!(m.header.largest as usize, largest);
        // "ridge" sorts before "ridge road"; the town is found first.
        let keys = m.records();
        assert_eq!(keys.iter().map(|r| r.key).collect::<Vec<_>>(), ["old ridge road", "ridge", "ridge road", "road"]);
        assert_eq!(keys[1].kind, Kind::Town);
    }

    /// A ring around a middle, clockwise on the map (land to the left when
    /// walked the other way round).
    fn ring(lon: f64, lat: f64, r: f64, n: usize, clockwise: bool) -> Vec<LatLon> {
        let at = |i: usize| {
            let a = i as f64 / n as f64 * std::f64::consts::TAU * if clockwise { -1.0 } else { 1.0 };
            let r = r * (1.0 + 0.3 * (3.0 * a).sin());
            p(lon + r * a.cos(), lat + r * a.sin())
        };
        (0..=n).map(|i| at(i % n)).collect()
    }

    /// Every pixel of every tile against the shapes themselves: the sea, an
    /// island over tile corners, a lake on it, and an islet in the lake.
    #[test]
    fn sea_and_lakes_fill_every_tile() {
        // A tile corner of zooms 6 and all deeper ones.
        let (lon, lat) = unproject((35.0 / 64.0, 23.0 / 64.0));
        let (lon, lat) = (lon + 0.0004, lat - 0.0003);
        let island = ring(lon, lat, 0.03, 90, false);
        let mut lake = vec![ring(lon, lat, 0.012, 50, false), ring(lon, lat, 0.004, 30, false)];
        lake.iter_mut().for_each(|r| {
            r.pop();
        });
        let mut m = map(&[item(Kind::Water, "", lake.clone())]);
        let bbox = [lon - 0.06, lat - 0.05, lon + 0.06, lat + 0.05];
        // The island's coast comes in two ways.
        m.add_sea(&[island[..40].to_vec(), island[39..].to_vec()], bbox);
        let m = Made::new(m, bbox);

        let (min, max) = (project(bbox[0], bbox[3]), project(bbox[2], bbox[1]));
        let rings: Vec<Vec<P>> =
            [&island, &lake[0], &lake[1]].into_iter().map(|r| r.iter().map(|q| world(*q)).collect()).collect();
        let (mut bits, mut mask) = (Bitmap::WHITE, Bitmap::WHITE);
        let mut counts = [0; 2];
        for (z, x, y) in m.all() {
            draw(m.tile(z, x, y), z, Part { deeper: 0, x: 0, y: 0 }, &mut bits, &mut mask);
            let side = f64::from(1u32 << z);
            for (px, py) in (0..SIZE / 4).flat_map(|x| (0..SIZE / 4).map(move |y| (4 * x + 1, 4 * y + 1))) {
                let q = |v: u32, p: i32, d: i32| (f64::from(v) + f64::from(p + d) / 256.0) / side;
                let at = |dx, dy| (q(x, px, dx), q(y, py, dy));
                // How many rings lie around the point; outside of the area 0.
                let depth = |c: P| {
                    let inside = c.0 > min.0 && c.0 < max.0 && c.1 > min.1 && c.1 < max.1;
                    let in_ring = |r: &&Vec<P>| {
                        let cross = r.iter().zip(r.iter().cycle().skip(1)).filter(|(a, b)| {
                            (a.1 <= c.1) != (b.1 <= c.1) && a.0 + (c.1 - a.1) * (b.0 - a.0) / (b.1 - a.1) <= c.0
                        });
                        cross.count() % 2 == 1
                    };
                    usize::from(inside) + rings.iter().filter(in_ring).count()
                };
                let depths: Vec<usize> = (-4..=8)
                    .step_by(4)
                    .flat_map(|dx| (-4..=8).step_by(4).map(move |dy| (dx, dy)))
                    .map(|(dx, dy)| depth(at(dx, dy)))
                    .collect();
                // Near an edge outlines and rounding decide.
                if depths.iter().any(|d| *d != depths[0]) {
                    continue;
                }
                let black = (0..16).filter(|i| bits.get(px + i % 4, py + i / 4)).count();
                let water = depths[0] % 2 == 1;
                assert_eq!(black > 0, water, "{z}/{x}/{y} pixel {px},{py}: {black} of 16");
                counts[usize::from(water)] += 1;
            }
        }
        assert!(counts.iter().all(|n| *n > 10_000), "{counts:?}");
    }

    #[test]
    fn a_dense_town_stays_within_the_limit() {
        // Some 14,000 buildings and 200 streets on one tile of zoom 15.
        let mut items = Vec::new();
        for i in 0..120 {
            for j in 0..120 {
                let (a, b) = (9.501 + f64::from(i) * 7e-5, 47.101 + f64::from(j) * 5e-5);
                let (w, h) = (4e-5 + f64::from(i % 7) * 2e-6, 3e-5 + f64::from(j % 5) * 2e-6);
                items.push(item(Kind::Building, "", vec![vec![p(a, b), p(a + w, b), p(a + w, b + h), p(a, b + h)]]));
            }
            let a = 9.501 + f64::from(i) * 7e-5;
            items.push(item(Kind::Street, &format!("Street {i}"), vec![vec![p(a, 47.101), p(a, 47.107)]]));
        }
        items.push(item(Kind::Motorway, "Ring", vec![vec![p(9.501, 47.101), p(9.5094, 47.107)]]));
        let mut out = std::io::Cursor::new(Vec::new());
        let bbox = [9.501, 47.101, 9.5094, 47.107];
        let dropped = map(&items).write(bbox, &mut out).unwrap().1;
        assert!(dropped > 100, "{dropped}");
        let m = Made::new(map(&items), bbox);
        assert!(m.all().iter().all(|&(z, x, y)| m.tile(z, x, y).len() <= MAX_TILE));
        let kinds: Vec<Kind> = m
            .all()
            .iter()
            .filter(|t| t.0 == 15)
            .flat_map(|&(z, x, y)| features(m.tile(z, x, y)).map(|f| f.kind))
            .collect();
        // What matters most is still there.
        assert!(kinds.contains(&Kind::Motorway) && kinds.iter().filter(|k| **k == Kind::Street).count() >= 120);
    }
}

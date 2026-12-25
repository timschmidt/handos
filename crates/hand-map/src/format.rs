//! The `.hmap` file: little-endian, fixed header, sections by offset.

/// Tile coordinates run over `0..EXTENT` inside a tile, y down.
pub const EXTENT: i32 = 4096;
/// Features are cut this far outside the tile, so that wide roads and their
/// casings meet at the edges.
pub const BUFFER: i32 = 96;
pub const HEADER_LEN: usize = 160;
pub const MAGIC: [u8; 4] = *b"HMAP";
pub const VERSION: u16 = 2;
/// Most zoom levels one file can store.
pub const MAX_LEVELS: usize = 6;
/// No tile is longer than this. A reader can give one fixed buffer to the
/// tile it draws, and one read of this size bounds the time on the card. The
/// tool leaves out the least visible features to keep it; [`Header::tile`]
/// refuses a longer tile.
pub const MAX_TILE: usize = 48 * 1024;
/// Bytes of one name-table entry: see [`crate::names`].
pub const NAME_ENTRY_LEN: usize = 4;
/// No map is stored or shown deeper: a tile is 10 m wide there, and pixels
/// of the whole world still fit an `i32` with room for sums.
pub const MAX_ZOOM: u8 = 22;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Not an `.hmap` file.
    Magic,
    /// Made by a newer tool.
    Version(u16),
    /// Checksum or a field outside its range.
    Corrupt,
}

/// The tiles stored at one zoom: the rectangle `x0..x0 + w`, `y0..y0 + h`.
///
/// `directory` is the file offset of `w * h + 1` little-endian `u32`s, row by
/// row. Entry `n` and the one after it bound tile `n` in the tile section, so
/// one 8-byte read finds a tile and its length.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Level {
    pub zoom: u8,
    pub x0: u32,
    pub y0: u32,
    pub w: u16,
    pub h: u16,
    pub directory: u32,
}

impl Level {
    pub fn tiles(&self) -> u32 {
        u32::from(self.w) * u32::from(self.h)
    }

    /// Where the directory ends: one entry of 4 bytes for each tile, and one for the end of the last.
    fn end(&self) -> u64 {
        u64::from(self.directory) + 4 * (u64::from(self.tiles()) + 1)
    }

    /// The tiles exist in the world. The rest of the system counts on it.
    fn sound(&self) -> bool {
        let inside = |from: u32, n: u16| n > 0 && u64::from(from) + u64::from(n) <= 1 << self.zoom;
        self.zoom <= MAX_ZOOM && inside(self.x0, self.w) && inside(self.y0, self.h)
    }

    /// File offset of the 8 bytes that bound tile `(x, y)`.
    pub fn entry(&self, x: u32, y: u32) -> Option<u32> {
        let (dx, dy) = (x.checked_sub(self.x0)?, y.checked_sub(self.y0)?);
        let inside = dx < u32::from(self.w) && dy < u32::from(self.h);
        let before = inside.then(|| dy * u32::from(self.w) + dx)?;
        before.checked_mul(4)?.checked_add(self.directory)
    }
}

/// Position in units of 1e-7 degree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LatLon {
    pub lat: i32,
    pub lon: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Header {
    /// South-west and north-east corner.
    pub min: LatLon,
    pub max: LatLon,
    /// Age of the map data, seconds since 1970; 0 if the source did not say.
    pub data_time: u32,
    /// Stored zooms, ascending; unused ones are `None`.
    pub levels: [Option<Level>; MAX_LEVELS],
    /// Tile section; directory entries count from here.
    pub tiles: u32,
    /// Name table offset and entry count.
    pub names: u32,
    pub name_count: u32,
    /// Bytes of the largest tile, at most [`MAX_TILE`].
    pub largest: u32,
    /// UTF-8 text: title, then attribution, separated by a newline.
    pub text: u32,
    pub text_len: u16,
}

fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn put16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
fn get32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
fn get16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

/// CRC-32 (IEEE), bit by bit: it only ever covers the header.
fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |c, &b| {
        (0..8).fold(c ^ u32::from(b), |c, _| if c & 1 != 0 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 })
    })
}

const ZOOMS_AT: usize = 45;
const LEVELS_AT: usize = 52;
const LEVEL_LEN: usize = 16;
const LARGEST_AT: usize = LEVELS_AT + MAX_LEVELS * LEVEL_LEN;
const CRC_AT: usize = HEADER_LEN - 4;

impl Header {
    // 0 magic, 4 version, 6 text_len, 8 min, 16 max, 24 data_time, 28 tiles,
    // 32 names, 36 name_count, 40 text, 44 level count, 45 zooms (6 x 1),
    // 52 levels (6 x 16: directory, x0, y0, w, h), 148 largest, 152 zero,
    // 156 crc.
    pub fn encode(&self) -> Result<[u8; HEADER_LEN], Error> {
        let mut b = [0; HEADER_LEN];
        b[..4].copy_from_slice(&MAGIC);
        put16(&mut b, 4, VERSION);
        put16(&mut b, 6, self.text_len);
        for (at, v) in [(8, self.min.lat), (12, self.min.lon), (16, self.max.lat), (20, self.max.lon)] {
            put32(&mut b, at, v as u32);
        }
        for (at, v) in
            [(24, self.data_time), (28, self.tiles), (32, self.names), (36, self.name_count), (40, self.text)]
        {
            put32(&mut b, at, v);
        }
        let mut n = 0;
        let mut last = None;
        for l in self.levels.iter().flatten() {
            if !l.sound() || last.replace(l.zoom) >= Some(l.zoom) {
                return Err(Error::Corrupt);
            }
            b[ZOOMS_AT + n] = l.zoom;
            let at = LEVELS_AT + n * LEVEL_LEN;
            for (i, v) in [l.directory, l.x0, l.y0].into_iter().enumerate() {
                put32(&mut b, at + 4 * i, v);
            }
            put16(&mut b, at + 12, l.w);
            put16(&mut b, at + 14, l.h);
            n += 1;
        }
        b[44] = n as u8;
        if !self.fits(u32::MAX.into()) {
            return Err(Error::Corrupt);
        }
        put32(&mut b, LARGEST_AT, self.largest);
        let crc = crc32(&b[..CRC_AT]);
        put32(&mut b, CRC_AT, crc);
        Ok(b)
    }

    /// Every part begins and ends within a file of `len` bytes. [`decode`] only makes sure of the 4 GB that offsets
    /// can reach, for it does not know the length: whoever opens a map asks this once.
    ///
    /// [`decode`]: Self::decode
    pub fn fits(&self, len: u64) -> bool {
        let part = |at: u32, bytes: u64| u64::from(at) + bytes;
        let names = part(self.names, 4 * u64::from(self.name_count));
        let ends = [part(self.text, self.text_len.into()), names, self.tiles.into()];
        ends.into_iter().chain(self.levels.iter().flatten().map(Level::end)).all(|end| end <= len)
    }

    pub fn decode(b: &[u8; HEADER_LEN]) -> Result<Self, Error> {
        if b[..4] != MAGIC {
            return Err(Error::Magic);
        }
        if get16(b, 4) != VERSION {
            return Err(Error::Version(get16(b, 4)));
        }
        let n = usize::from(b[44]);
        if get32(b, CRC_AT) != crc32(&b[..CRC_AT]) || n > MAX_LEVELS {
            return Err(Error::Corrupt);
        }
        let largest = get32(b, LARGEST_AT);
        if largest as usize > MAX_TILE {
            return Err(Error::Corrupt);
        }
        let mut levels = [None; MAX_LEVELS];
        let mut last = None;
        for (i, l) in levels.iter_mut().take(n).enumerate() {
            let at = LEVELS_AT + i * LEVEL_LEN;
            let level = Level {
                zoom: b[ZOOMS_AT + i],
                directory: get32(b, at),
                x0: get32(b, at + 4),
                y0: get32(b, at + 8),
                w: get16(b, at + 12),
                h: get16(b, at + 14),
            };
            if !level.sound() || last.replace(level.zoom) >= Some(level.zoom) {
                return Err(Error::Corrupt);
            }
            *l = Some(level);
        }
        let at = |i| LatLon { lat: get32(b, i) as i32, lon: get32(b, i + 4) as i32 };
        let header = Self {
            min: at(8),
            max: at(16),
            data_time: get32(b, 24),
            levels,
            tiles: get32(b, 28),
            names: get32(b, 32),
            name_count: get32(b, 36),
            text: get32(b, 40),
            text_len: get16(b, 6),
            largest,
        };
        if header.fits(u32::MAX.into()) { Ok(header) } else { Err(Error::Corrupt) }
    }

    /// File offset and length of a tile, from the 8 bytes at
    /// [`Level::entry`]. The length is at most [`MAX_TILE`].
    pub fn tile(&self, entry: &[u8; 8]) -> Result<(u32, usize), Error> {
        let (start, end) = (get32(entry, 0), get32(entry, 4));
        let len = end.checked_sub(start).ok_or(Error::Corrupt)? as usize;
        if len > MAX_TILE {
            return Err(Error::Corrupt);
        }
        self.tiles.checked_add(end).ok_or(Error::Corrupt)?;
        Ok((self.tiles + start, len))
    }

    /// The stored level to draw `zoom` from: the deepest one not above it.
    pub fn level_for(&self, zoom: u8) -> Option<&Level> {
        self.levels.iter().flatten().rfind(|l| l.zoom <= zoom)
    }
}

/// What a feature is. The order is the drawing order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Kind {
    Wood = 0,
    Park = 1,
    /// A river or canal: a line, drawn under the water areas that hide it.
    River = 2,
    Stream = 3,
    /// Sea next to the edge of the known area: filled, without an outline.
    Sea = 4,
    /// Lakes, wide rivers and sea; outlined.
    Water = 5,
    Building = 6,
    /// Coastline, only next to [`Kind::Sea`].
    Coast = 7,
    Border = 8,
    Rail = 9,
    Path = 10,
    Track = 11,
    Service = 12,
    Street = 13,
    Secondary = 14,
    Primary = 15,
    Motorway = 16,
    City = 17,
    Town = 18,
    Village = 19,
    Suburb = 20,
    Peak = 21,
    Station = 22,
    /// The name of a water area. See [`Feature::room`].
    Lake = 23,
    /// The name of a park or wood. See [`Feature::room`].
    Green = 24,
    Health = 25,
    Lodging = 26,
    Food = 27,
    Shop = 28,
    Fountain = 29,
    Toilet = 30,
    /// Any other named place.
    Place = 31,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Area,
    Line,
    Point,
}

impl Kind {
    pub const ALL: [Kind; 32] = {
        use Kind::*;
        [
            Wood, Park, River, Stream, Sea, Water, Building, Coast, Border, Rail, Path, Track, Service, Street,
            Secondary, Primary, Motorway, City, Town, Village, Suburb, Peak, Station, Lake, Green, Health, Lodging,
            Food, Shop, Fountain, Toilet, Place,
        ]
    };

    pub fn from_u8(v: u8) -> Option<Kind> {
        Self::ALL.get(usize::from(v)).copied()
    }

    pub fn shape(self) -> Shape {
        use Kind::*;
        match self {
            Wood | Park | Sea | Water | Building => Shape::Area,
            River | Stream => Shape::Line,
            k if k <= Motorway => Shape::Line,
            _ => Shape::Point,
        }
    }
}

/// Append `v` as a base-128 varint; returns the bytes used.
pub fn write_varint(mut v: u32, out: &mut [u8; 5]) -> usize {
    let mut n = 0;
    loop {
        out[n] = v as u8 & 0x7f;
        v >>= 7;
        n += 1;
        if v == 0 {
            return n;
        }
        out[n - 1] |= 0x80;
    }
}

pub fn zigzag(v: i32) -> u32 {
    (v << 1 ^ v >> 31) as u32
}

pub fn unzigzag(v: u32) -> i32 {
    (v >> 1) as i32 ^ -((v & 1) as i32)
}

/// Reads forward through a tile; every read is bounds-checked, so a damaged
/// tile ends early and never panics.
#[derive(Clone, Copy)]
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn byte(&mut self) -> Option<u8> {
        let (&b, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(b)
    }

    #[inline]
    fn varint(&mut self) -> Option<u32> {
        // Most numbers are steps of a line and take one or two bytes.
        if let [a @ 0..0x80, rest @ ..] = self.0 {
            self.0 = rest;
            return Some(u32::from(*a));
        }
        if let [a, b @ 0..0x80, rest @ ..] = self.0 {
            self.0 = rest;
            return Some(u32::from(a & 0x7f) | u32::from(*b) << 7);
        }
        self.long_varint()
    }

    fn long_varint(&mut self) -> Option<u32> {
        let mut v = 0;
        for shift in (0..35).step_by(7) {
            let b = self.byte()?;
            v |= u32::from(b & 0x7f).checked_shl(shift)?;
            if b & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(a)
    }
}

/// One feature of a tile.
///
/// Encoding: kind (1 byte); name length (1 byte) and name; body length
/// (varint) and body. The body is a list of parts, each a point count
/// (varint) and that many zigzag varint pairs, relative to the point before
/// (the first one of the feature to the tile's corner). Area parts are closed
/// rings without a repeated last point, filled even-odd, so holes need no mark.
#[derive(Clone, Copy)]
pub struct Feature<'a> {
    pub kind: Kind,
    pub name: &'a str,
    body: Reader<'a>,
}

impl<'a> Feature<'a> {
    /// Call `f(part, x, y)` for every point.
    pub fn points(&self, mut f: impl FnMut(usize, i32, i32)) {
        let mut r = self.body;
        let (mut x, mut y, mut part) = (0i32, 0i32, 0);
        while let Some(n) = r.varint() {
            for _ in 0..n {
                let (Some(dx), Some(dy)) = (r.varint(), r.varint()) else { return };
                x = x.wrapping_add(unzigzag(dx));
                y = y.wrapping_add(unzigzag(dy));
                f(part, x, y);
            }
            part += 1;
        }
    }

    /// Position of a point feature.
    pub fn at(&self) -> Option<(i32, i32)> {
        let mut first = None;
        self.points(|_, x, y| first = first.or(Some((x, y))));
        first
    }

    /// Width and height that the name of an area may fill without leaving it,
    /// in tile units. Stored as a second point, relative to the first.
    pub fn room(&self) -> Option<(i32, i32)> {
        let (mut n, mut first, mut room) = (0, (0, 0), None);
        self.points(|_, x, y| {
            match n {
                0 => first = (x, y),
                1 => room = Some((x.wrapping_sub(first.0), y.wrapping_sub(first.1))),
                _ => {}
            }
            n += 1;
        });
        room
    }

    /// Call `f(a, b, first)` for every segment of the parts that reach into
    /// the window; rings are closed. Points go through `map` once each.
    /// `first` marks the first segment of a part. `window` is west, north,
    /// east, south in tile units. Small parts outside of it, most of an
    /// enlarged tile, cost no more than reading them; of long ones all
    /// segments are given.
    pub(crate) fn segments(
        &self,
        window: [i32; 4],
        map: impl Fn(i32, i32) -> (i32, i32),
        mut f: impl FnMut((i32, i32), (i32, i32), bool),
    ) {
        let closed = self.kind.shape() == Shape::Area;
        let mut r = self.body;
        let (mut x, mut y) = (0i32, 0i32);
        let mut buf = [(0i32, 0i32); 24];
        while let Some(n) = r.varint() {
            let mut next = || {
                let (dx, dy) = (r.varint()?, r.varint()?);
                x = x.wrapping_add(unzigzag(dx));
                y = y.wrapping_add(unzigzag(dy));
                Some((x, y))
            };
            if n as usize <= buf.len() {
                let points = &mut buf[..n as usize];
                let (mut lo, mut hi) = ((i32::MAX, i32::MAX), (i32::MIN, i32::MIN));
                for p in points.iter_mut() {
                    let Some(q) = next() else { return };
                    *p = q;
                    lo = (lo.0.min(q.0), lo.1.min(q.1));
                    hi = (hi.0.max(q.0), hi.1.max(q.1));
                }
                if hi.0 < window[0] || hi.1 < window[1] || lo.0 > window[2] || lo.1 > window[3] {
                    continue;
                }
                let Some((&first, rest)) = points.split_first() else { continue };
                let first = map(first.0, first.1);
                let mut last = first;
                for (i, p) in rest.iter().enumerate() {
                    let p = map(p.0, p.1);
                    f(last, p, i == 0);
                    last = p;
                }
                if closed {
                    f(last, first, false);
                }
            } else {
                let Some(first) = next() else { return };
                let first = map(first.0, first.1);
                let mut last = first;
                for i in 1..n {
                    let Some(p) = next() else { break };
                    let p = map(p.0, p.1);
                    f(last, p, i == 1);
                    last = p;
                }
                if closed {
                    f(last, first, false);
                }
            }
        }
    }
}

/// The features of a tile, in drawing order. Stops at the first damage.
#[derive(Clone, Copy)]
pub struct Features<'a>(Reader<'a>);

pub fn features(tile: &[u8]) -> Features<'_> {
    Features(Reader(tile))
}

impl Features<'_> {
    /// Bytes not read yet; more than none at the end means damage.
    pub fn left(&self) -> usize {
        self.0.0.len()
    }
}

impl<'a> Iterator for Features<'a> {
    type Item = Feature<'a>;

    fn next(&mut self) -> Option<Feature<'a>> {
        let r = &mut self.0;
        let kind = Kind::from_u8(r.byte()?)?;
        let n = usize::from(r.byte()?);
        let name = core::str::from_utf8(r.take(n)?).ok()?;
        let len = r.varint()? as usize;
        Some(Feature { kind, name, body: Reader(r.take(len)?) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_round_trip_and_damage() {
        let mut h = Header {
            min: LatLon { lat: -389_000_000, lon: -1_770_000_000 },
            max: LatLon { lat: 5, lon: 9 },
            data_time: 7,
            tiles: 128,
            largest: MAX_TILE as u32,
            names: 900,
            name_count: 3,
            text: 1000,
            text_len: 40,
            ..Default::default()
        };
        h.levels[0] = Some(Level { zoom: 8, x0: 1, y0: 2, w: 1, h: 1, directory: 77 });
        h.levels[1] = Some(Level {
            zoom: 19,
            x0: (1 << 19) - 65_535,
            y0: (1 << 19) - 1,
            w: u16::MAX,
            h: 1,
            directory: u32::MAX - (4 << 16),
        });
        let b = h.encode().unwrap();
        assert_eq!(Header::decode(&b), Ok(h));
        assert_eq!(h.level_for(7), None);
        assert_eq!(h.level_for(18).unwrap().zoom, 8);
        for i in 0..HEADER_LEN {
            let mut c = b;
            c[i] ^= 1;
            assert!(Header::decode(&c).is_err(), "byte {i}");
        }
    }

    /// A header with a right checksum around whatever one level says.
    fn crafted(zoom: u8, [directory, x0, y0]: [u32; 3], w: u16, h: u16) -> Result<Header, Error> {
        let level = Level { zoom: 9, x0: 1, y0: 1, w: 1, h: 1, directory: 500 };
        let mut b = Header { levels: [Some(level), None, None, None, None, None], ..Header::default() }.encode()?;
        b[ZOOMS_AT] = zoom;
        for (i, v) in [directory, x0, y0].into_iter().enumerate() {
            put32(&mut b, LEVELS_AT + 4 * i, v);
        }
        put16(&mut b, LEVELS_AT + 12, w);
        put16(&mut b, LEVELS_AT + 14, h);
        let crc = crc32(&b[..CRC_AT]);
        put32(&mut b, CRC_AT, crc);
        Header::decode(&b)
    }

    #[test]
    fn levels_must_ascend() {
        let l = |zoom| Some(Level { zoom, x0: 1, y0: 1, w: 1, h: 1, directory: 500 });
        let with = |a, b| Header { levels: [l(a), l(b), None, None, None, None], ..Header::default() }.encode();
        let good = with(9, 12).unwrap();
        assert!(Header::decode(&good).is_ok());
        assert!(with(9, 9).is_err() && with(12, 9).is_err());
        for zoom in [9, 8] {
            let mut b = good;
            b[ZOOMS_AT + 1] = zoom;
            let crc = crc32(&b[..CRC_AT]);
            put32(&mut b, CRC_AT, crc);
            assert_eq!(Header::decode(&b), Err(Error::Corrupt));
        }
    }

    #[test]
    fn crafted_levels_are_refused() {
        assert!(crafted(9, [500, 511, 511], 1, 1).is_ok());
        assert!(crafted(22, [500, (1 << 22) - 1, 0], 1, 1).is_ok());
        for (zoom, at, w, h) in [
            (23, [500, 0, 0], 1, 1),
            (255, [500, 0, 0], 1, 1),
            // Nothing in it, or tiles beyond the edge of the world.
            (9, [500, 0, 0], 0, 1),
            (9, [500, 0, 0], 1, 0),
            (9, [500, 511, 0], 2, 1),
            (9, [500, 0, u32::MAX], 1, 1),
            // A directory that ends beyond 4 GB.
            (9, [u32::MAX, 0, 0], 1, 1),
            (9, [u32::MAX - 7, 0, 0], 1, 1),
            (16, [500, 0, 0], u16::MAX, u16::MAX),
        ] {
            assert_eq!(crafted(zoom, at, w, h), Err(Error::Corrupt), "{zoom} {at:?} {w} {h}");
        }
        assert!(crafted(9, [u32::MAX - 8, 0, 0], 1, 1).is_ok());
    }

    /// Any numbers under a right checksum: what is accepted can be used.
    #[test]
    fn crafted_headers_never_overflow() {
        let mut s = 3u32;
        let mut next = || {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            s >> 8
        };
        let level = |i: u8| Some(Level { zoom: 9 + i, x0: 1, y0: 1, w: 3, h: 2, directory: 500 });
        let good = Header { levels: [0, 1, 2, 3, 4, 5].map(level), names: 900, name_count: 3, ..Header::default() };
        let good = good.encode().unwrap();
        let mut accepted = 0;
        for _ in 0..200_000 {
            let mut b = good;
            for _ in 0..=next() % 3 {
                let at = 6 + next() as usize % (CRC_AT - 6);
                let v = [0, 1, 0x7f, 0x80, 0xff, next() as u8][next() as usize % 6];
                b[at..(at + 1 + next() as usize % 4).min(CRC_AT)].fill(v);
            }
            let crc = crc32(&b[..CRC_AT]);
            put32(&mut b, CRC_AT, crc);
            let Ok(h) = Header::decode(&b) else { continue };
            accepted += 1;
            assert_eq!(h.encode().and_then(|e| Header::decode(&e)), Ok(h));
            assert!(h.fits(1 << 32));
            assert!(h.names.checked_add(4 * h.name_count).is_some());
            assert!(h.text.checked_add(h.text_len.into()).is_some());
            for l in h.levels.iter().flatten() {
                let (x, y) = (l.x0 + u32::from(l.w) - 1, l.y0 + u32::from(l.h) - 1);
                for (x, y) in [(0, 0), (l.x0, l.y0), (x, y), (u32::MAX, u32::MAX), (next(), next())] {
                    assert!(l.entry(x, y).is_none_or(|e| e.checked_add(8).is_some()));
                }
                let _ = h.level_for(l.zoom);
            }
            let _ = h.tile(&[next() as u8; 8]);
        }
        assert!(accepted > 10_000, "{accepted}");
    }

    #[test]
    fn sections_must_lie_in_the_file() {
        let level = Some(Level { zoom: 9, x0: 1, y0: 1, w: 3, h: 2, directory: 500 });
        let h = Header {
            levels: [level, None, None, None, None, None],
            text: 160,
            text_len: 40,
            names: 600,
            name_count: 10,
            tiles: 700,
            ..Header::default()
        };
        assert!(h.fits(700) && !h.fits(699));
        let ends = |h: Header, end| h.fits(end) && !h.fits(end - 1);
        assert!(ends(Header { tiles: 0, ..h }, 640));
        assert!(ends(Header { tiles: 0, name_count: 0, ..h }, 600));
        assert!(ends(Header { tiles: 0, name_count: 0, names: 0, ..h }, 528));
        assert!(!Header { names: u32::MAX, name_count: u32::MAX, ..h }.fits(u32::MAX.into()));
    }

    #[test]
    fn a_tile_over_the_bound_is_refused() {
        let h = Header { tiles: 1000, ..Default::default() };
        let entry = |a: u32, b: u32| {
            let mut e = [0; 8];
            put32(&mut e, 0, a);
            put32(&mut e, 4, b);
            h.tile(&e)
        };
        assert_eq!(entry(5, 5 + MAX_TILE as u32), Ok((1005, MAX_TILE)));
        assert_eq!(entry(5, 6 + MAX_TILE as u32), Err(Error::Corrupt));
        assert_eq!(entry(6, 5), Err(Error::Corrupt));
        assert_eq!(entry(u32::MAX - 5, u32::MAX), Err(Error::Corrupt));
        let big = Header { largest: MAX_TILE as u32 + 1, ..h }.encode().unwrap();
        assert_eq!(Header::decode(&big), Err(Error::Corrupt));
    }

    #[test]
    fn level_addressing() {
        let l = Level { zoom: 14, x0: 10, y0: 20, w: 3, h: 2, directory: 1000 };
        assert_eq!(l.entry(10, 20), Some(1000));
        assert_eq!(l.entry(12, 21), Some(1020));
        for (x, y) in [(9, 20), (13, 20), (10, 19), (10, 22)] {
            assert_eq!(l.entry(x, y), None);
        }
    }

    #[test]
    fn varints() {
        for v in [0, 1, 127, 128, 300, 1 << 21, u32::MAX] {
            let mut b = [0; 5];
            let n = write_varint(v, &mut b);
            let mut r = Reader(&b[..n]);
            assert_eq!((r.varint(), r.0.len()), (Some(v), 0));
        }
        for v in [0, 1, -1, 4000, -4000, i32::MAX, i32::MIN] {
            assert_eq!(unzigzag(zigzag(v)), v);
        }
    }

    #[test]
    fn kinds_match_their_numbers() {
        for (i, k) in Kind::ALL.iter().enumerate() {
            assert_eq!(*k as usize, i);
        }
    }

    #[test]
    fn damaged_tiles_never_panic() {
        let mut seed = 1u32;
        for _ in 0..20_000 {
            let mut b = [0u8; 40];
            for v in &mut b {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                *v = (seed >> 24) as u8 & if seed & 0x300 == 0 { 0xff } else { 0x1f };
            }
            for f in features(&b) {
                f.segments([0, 0, 9, 9], |x, y| (x, y), |_, _, _| {});
                let _ = (f.at(), f.room());
            }
        }
    }
}

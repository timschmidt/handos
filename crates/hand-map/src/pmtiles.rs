//! PMTiles version 3: one file with the tiles of a map, read by ranges.
//!
//! Written from the public specification (github.com/protomaps/PMTiles,
//! spec/v3). To find a tile, read [`HEADER_LEN`] bytes and the root
//! directory; [`find`] gives the tile, or a leaf directory to look in next.
//! Directories are usually packed with gzip; unpacking is the caller's part.

/// Length of the header at the start of the file.
pub const HEADER_LEN: usize = 127;
/// A tile is found within this many directories, or the file is damaged.
pub const MAX_DEPTH: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compression {
    None,
    Gzip,
    /// Brotli, zstd, or not stated.
    Other,
}

/// A range of the file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub at: u64,
    pub len: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub root: Span,
    pub metadata: Span,
    pub leaves: Span,
    pub tiles: Span,
    /// Of directories and metadata.
    pub packing: Compression,
    pub tile_packing: Compression,
    /// Whether the tiles are Mapbox vector tiles.
    pub vector: bool,
    pub min_zoom: u8,
    pub max_zoom: u8,
    /// West, south, east, north in 1e-7 degrees.
    pub bbox: [i32; 4],
}

impl Header {
    /// `None` if this is not a PMTiles file of version 3.
    pub fn decode(b: &[u8; HEADER_LEN]) -> Option<Self> {
        if &b[..7] != b"PMTiles" || b[7] != 3 {
            return None;
        }
        let long = |at: usize| (0..8).fold(0, |v, i| v | u64::from(b[at + i]) << (8 * i));
        let int = |at: usize| i32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
        let span = |at| Span { at: long(at), len: long(at + 8) };
        let packing = |v| match v {
            1 => Compression::None,
            2 => Compression::Gzip,
            _ => Compression::Other,
        };
        Some(Self {
            root: span(8),
            metadata: span(24),
            leaves: span(40),
            tiles: span(56),
            packing: packing(b[97]),
            tile_packing: packing(b[98]),
            vector: b[99] == 1,
            min_zoom: b[100],
            max_zoom: b[101],
            bbox: [int(102), int(106), int(110), int(114)],
        })
    }
}

/// Number of a tile: zoom by zoom, each along a Hilbert curve.
pub fn tile_id(zoom: u8, x: u32, y: u32) -> u64 {
    let zoom = u32::from(zoom.min(31));
    let before = ((1u64 << (2 * zoom)) - 1) / 3;
    let (mut x, mut y, mut d) = (x, y, 0u64);
    for bit in (0..zoom).rev() {
        let s = 1u32 << bit;
        let (rx, ry) = (x & s != 0, y & s != 0);
        d += (u64::from(s) * u64::from(s)) * ((3 * u64::from(rx)) ^ u64::from(ry));
        if !ry {
            if rx {
                (x, y) = (!x, !y);
            }
            (x, y) = (y, x);
        }
        (x, y) = (x & (s - 1), y & (s - 1));
    }
    before + d
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    /// Range within [`Header::tiles`].
    Tile(Span),
    /// Range within [`Header::leaves`]: another directory to look in.
    Leaf(Span),
}

#[derive(Clone, Copy)]
struct Varints<'a>(&'a [u8]);

impl Varints<'_> {
    fn next(&mut self) -> Option<u64> {
        let mut v = 0;
        for shift in (0..64).step_by(7) {
            let (&b, rest) = self.0.split_first()?;
            self.0 = rest;
            v |= u64::from(b & 0x7f) << shift;
            if b < 0x80 {
                return Some(v);
            }
        }
        None
    }

    /// The same bytes after `n` numbers.
    fn after(mut self, n: u64) -> Option<Self> {
        for _ in 0..n {
            self.next()?;
        }
        Some(self)
    }
}

/// A line of a directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The first tile it is about.
    pub id: u64,
    /// How many tiles from there on have this content; 0 for a leaf directory.
    pub run: u64,
    pub span: Span,
}

/// The entries of an unpacked directory by rising number; none if it is
/// incomplete.
pub fn entries(directory: &[u8]) -> impl Iterator<Item = Entry> {
    // Four columns, one after the other: number (as difference), run,
    // length, offset (0: right after the entry before).
    let columns = || {
        let mut ids = Varints(directory);
        let n = ids.next()?;
        let runs = ids.after(n)?;
        let lengths = runs.after(n)?;
        let offsets = lengths.after(n)?;
        offsets.after(n)?;
        Some((n, [ids, runs, lengths, offsets]))
    };
    let (n, mut c) = columns().unwrap_or((0, [Varints(&[]); 4]));
    let mut last = None;
    (0..n).map_while(move |_| {
        let [id, run, len, offset] = c.each_mut().map(Varints::next);
        let before = last.unwrap_or(Entry { id: 0, run: 0, span: Span::default() });
        let at = match offset? {
            0 => last.and(before.span.at.checked_add(before.span.len))?,
            v => v - 1,
        };
        let e = Entry { id: before.id.checked_add(id?)?, run: run?, span: Span { at, len: len? } };
        last = Some(e);
        last
    })
}

/// Look for a tile in an unpacked directory; `None` if it is not there or
/// the directory is damaged.
pub fn find(directory: &[u8], id: u64) -> Option<Found> {
    let e = entries(directory).take_while(|e| e.id <= id).last()?;
    match e.run {
        0 => Some(Found::Leaf(e.span)),
        n => (id - e.id < n).then_some(Found::Tile(e.span)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_numbers() {
        // The examples of the specification.
        for (z, x, y, id) in [(0, 0, 0, 0), (1, 0, 0, 1), (1, 0, 1, 2), (1, 1, 1, 3), (1, 1, 0, 4), (2, 0, 0, 5)] {
            assert_eq!(tile_id(z, x, y), id, "{z}/{x}/{y}");
        }
        assert_eq!(tile_id(12, 3423, 1763), 19_078_479);
        // Every tile of a zoom once, and neighbours in number are neighbours on the map.
        let mut all: Vec<(u64, i32, i32)> =
            (0..64).flat_map(|x| (0..64).map(move |y| (tile_id(6, x, y), x as i32, y as i32))).collect();
        all.sort();
        assert_eq!((all[0].0, all[4095].0), (1365, 1365 + 4095));
        assert!(all.windows(2).all(|w| w[1].0 == w[0].0 + 1 && (w[1].1 - w[0].1).abs() + (w[1].2 - w[0].2).abs() == 1));
    }

    fn directory(entries: &[(u64, u64, u64, u64)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut put = |mut v: u64| {
            while v > 127 {
                out.push(v as u8 | 128);
                v >>= 7;
            }
            out.push(v as u8);
        };
        put(entries.len() as u64);
        let mut last = 0;
        for e in entries {
            put(e.0 - last);
            last = e.0;
        }
        entries.iter().for_each(|e| put(e.1));
        entries.iter().for_each(|e| put(e.2));
        entries.iter().for_each(|e| put(e.3));
        out
    }

    #[test]
    fn directories() {
        // Number, run, length, offset + 1 or 0.
        let d = directory(&[(5, 1, 100, 1), (6, 3, 50, 0), (20, 0, 700, 901), (3000, 1, 1, 0)]);
        let tile = |at, len| Some(Found::Tile(Span { at, len }));
        assert_eq!(find(&d, 4), None);
        assert_eq!(find(&d, 5), tile(0, 100));
        assert_eq!(find(&d, 8), tile(100, 50));
        assert_eq!(find(&d, 9), None);
        assert_eq!(find(&d, 2999), Some(Found::Leaf(Span { at: 900, len: 700 })));
        assert_eq!(find(&d, u64::MAX), None);
        for n in 0..d.len() {
            assert_eq!(find(&d[..n], 3000), None);
        }
        assert_eq!(find(&directory(&[(0, 1, 1, 0)]), 0), None);
    }

    #[test]
    fn damaged_directories_never_panic() {
        let good = directory(&[(5, 1, 100, 1), (6, 3, 50, 0), (20, 0, 700, 901), (3000, 1, 1, 0)]);
        let mut s = 1u32;
        for _ in 0..50_000 {
            let mut d = good.clone();
            for _ in 0..3 {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = (s >> 8) as usize % d.len();
                d[at] = s as u8;
            }
            find(&d, u64::from(s >> 16));
            find(&d, u64::MAX);
        }
    }

    #[test]
    fn header() {
        let mut b = [0u8; HEADER_LEN];
        b[..8].copy_from_slice(b"PMTiles\x03");
        b[8] = 127;
        b[17] = 1;
        b[97..102].copy_from_slice(&[2, 2, 1, 0, 15]);
        b[102..106].copy_from_slice(&(-5i32).to_le_bytes());
        let h = Header::decode(&b).unwrap();
        assert_eq!(
            (h.root, h.packing, h.vector, h.max_zoom),
            (Span { at: 127, len: 256 }, Compression::Gzip, true, 15)
        );
        assert_eq!(h.bbox[0], -5);
        b[7] = 2;
        assert_eq!(Header::decode(&b), None);
    }
}

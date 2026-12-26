//! PMTiles with the Protomaps basemap as a source, from a file or by HTTP
//! range requests, so that a small area of a very large file can be taken.
use super::build::{Map, Share, tiles};
use super::cut::{P, Range, cut};
use super::raster::Pt;
use super::thin::{ZOOMS, from_zoom, name_at};
use super::unproject;
use anyhow::{Context, bail, ensure};
use hand_map::format::{EXTENT, Kind, LatLon, Shape};
use hand_map::gpx::parse_time;
use hand_map::mvt;
use hand_map::pmtiles::{Compression, HEADER_LEN, Header, MAX_DEPTH, Span, entries, tile_id};
use rayon::prelude::*;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::process::{Command, Stdio};

/// One range is never longer, whatever a damaged file says.
const MAX_READ: u64 = 64 << 20;
/// Tiles this near to each other are read together, up to `MAX_JOINED`.
const GAP: u64 = 32 << 10;
const MAX_JOINED: u64 = 8 << 20;
/// Limit for one unpacked tile or directory.
const MAX_UNPACKED: u64 = 128 << 20;
/// More than this at the deepest zoom is surely a forgotten --bbox.
const MAX_TILES: u64 = 2_000_000;

pub fn is_address(input: &str) -> bool {
    input.starts_with("http://") || input.starts_with("https://")
}

enum Source {
    File(File),
    Http(String),
}

impl Source {
    fn open(input: &str) -> anyhow::Result<Self> {
        if is_address(input) {
            return Ok(Self::Http(input.to_owned()));
        }
        Ok(Self::File(File::open(input).with_context(|| input.to_owned())?))
    }

    fn read(&mut self, span: Span) -> anyhow::Result<Vec<u8>> {
        ensure!(span.len <= MAX_READ, "the file asks for a range of {} bytes; it is damaged", span.len);
        if span.len == 0 {
            return Ok(Vec::new());
        }
        let last = span.at.checked_add(span.len - 1).context("damaged range")?;
        let mut out = Vec::new();
        match self {
            Self::File(f) => {
                f.seek(SeekFrom::Start(span.at))?;
                f.take(span.len).read_to_end(&mut out)?;
            }
            // curl is on every developer's PC and saves a TLS library here.
            Self::Http(url) => {
                let mut child = Command::new("curl")
                    .args(["--disable", "--silent", "--show-error", "--fail", "--location", "--globoff"])
                    .args(["--proto", "=http,https", "--connect-timeout", "20", "--max-time", "300", "--retry", "2"])
                    .args(["--range", &format!("{}-{last}", span.at), "--url", url])
                    .stdout(Stdio::piped())
                    .spawn()
                    .context("curl is needed to read from an address")?;
                // One byte more shows a server that sends the whole file.
                let body = child.stdout.take().context("no output")?;
                body.take(span.len + 1).read_to_end(&mut out)?;
                if out.len() as u64 > span.len {
                    let _ = child.kill();
                    let _ = child.wait();
                    bail!("the server does not support range requests; download the file first");
                }
                ensure!(child.wait()?.success(), "reading from the address failed");
            }
        }
        ensure!(out.len() as u64 == span.len, "the file ends too early");
        Ok(out)
    }
}

fn unpack(packing: Compression, bytes: &[u8]) -> anyhow::Result<Vec<u8>> {
    match packing {
        Compression::None => Ok(bytes.to_vec()),
        Compression::Gzip => {
            let mut out = Vec::new();
            flate2::read::MultiGzDecoder::new(bytes).take(MAX_UNPACKED + 1).read_to_end(&mut out)?;
            ensure!(out.len() as u64 <= MAX_UNPACKED, "too much in one piece; the file is damaged");
            Ok(out)
        }
        Compression::Other => bail!("only gzip compression is supported"),
    }
}

/// A tile to read: its number, zoom, column and row.
type Want = (u64, u8, u32, u32);

struct Reader {
    source: Source,
    header: Header,
    found: Vec<(Span, Want)>,
}

impl Reader {
    /// Look for all of `want`, which is sorted, so that each directory is
    /// read once.
    fn search(&mut self, directory: Span, want: &[Want], depth: usize) -> anyhow::Result<()> {
        ensure!(depth < MAX_DEPTH, "directories are nested too deeply; the file is damaged");
        let bytes = unpack(self.header.packing, &self.source.read(directory)?)?;
        let mut all = entries(&bytes).peekable();
        ensure!(all.peek().is_some(), "damaged directory");
        let from = |id: u64| want.partition_point(|w| w.0 < id);
        while let Some(e) = all.next() {
            if e.run == 0 {
                let part = &want[from(e.id)..all.peek().map_or(want.len(), |n| from(n.id)).max(from(e.id))];
                if !part.is_empty() {
                    self.search(within(self.header.leaves, e.span)?, part, depth + 1)?;
                }
            } else {
                let part = &want[from(e.id)..from(e.id.saturating_add(e.run))];
                if !part.is_empty() {
                    let span = within(self.header.tiles, e.span)?;
                    self.found.extend(part.iter().map(|w| (span, *w)));
                }
            }
        }
        Ok(())
    }
}

/// A range that is given from the start of a section.
fn within(section: Span, s: Span) -> anyhow::Result<Span> {
    ensure!(s.at.checked_add(s.len).is_some_and(|end| end <= section.len), "damaged directory");
    Ok(Span { at: section.at.checked_add(s.at).context("damaged directory")?, len: s.len })
}

/// Features of one tile for the zooms of our file that are made from it.
fn convert(tile: &[u8], z: u8, x: u32, y: u32, zooms: &[u8]) -> Share {
    let mut out = Share::default();
    for layer in mvt::layers(tile) {
        let mut room = vec![0; layer.values()];
        for f in layer.features(layer.find_values(&mut room)) {
            let mut parts: Vec<Vec<Pt>> = Vec::new();
            f.points(|part, x, y| {
                parts.resize_with(part + 1, Vec::new);
                parts[part].push((x, y));
            });
            let shape = f.kind.shape();
            if shape == Shape::Point {
                // Points in the margin belong to the next tile.
                parts.retain(|p| p.iter().all(|p| (0..EXTENT).contains(&p.0) && (0..EXTENT).contains(&p.1)));
            }
            let Some(&middle) = parts.first().and_then(|p| p.get(p.len() / 2)) else { continue };
            out.features += 1;
            let base = (f64::from(x) * f64::from(EXTENT), f64::from(y) * f64::from(EXTENT));
            let world = |p: Pt| (base.0 + f64::from(p.0), base.1 + f64::from(p.1));
            if zooms.contains(&ZOOMS[4]) {
                let side = f64::from(1u32 << z) * f64::from(EXTENT);
                let p = world(middle);
                let (lon, lat) = unproject((p.0 / side, p.1 / side));
                let at = LatLon { lat: (lat * 1e7).round() as i32, lon: (lon * 1e7).round() as i32 };
                out.name(f.kind, at, f.name);
            }
            for &zoom in zooms.iter().filter(|&&zoom| zoom >= from_zoom(f.kind).max(f.from.min(ZOOMS[4]))) {
                let deeper = zoom - z;
                let scale = f64::from(1u32 << deeper);
                let parts: Vec<Vec<P>> = parts
                    .iter()
                    .map(|p| p.iter().map(|p| world(*p)).map(|p| (p.0 * scale, p.1 * scale)).collect())
                    .collect();
                let part = |v: u32| (v << deeper, (v << deeper) + (1 << deeper) - 1);
                let name = name_at(f.kind, zoom, f.name, f.number);
                cut(shape, parts, Range { x: part(x), y: part(y) }, &mut |x, y, parts| {
                    if (Kind::City..=Kind::Suburb).contains(&f.kind) {
                        // As from an extract, the second point tells the size.
                        let people = (f.people / 100).min(100_000) as i32;
                        for p in parts {
                            out.put(zoom, x, y, f.kind, name, &[vec![p[0], (p[0].0 + people, p[0].1)]]);
                        }
                    } else {
                        out.put(zoom, x, y, f.kind, name, parts);
                    }
                });
            }
        }
    }
    out
}

/// Fill `map` from the file or address and return the area: west, south,
/// east, north.
pub fn read(input: &str, bbox: Option<[f64; 4]>, map: &mut Map) -> anyhow::Result<[f64; 4]> {
    let mut source = Source::open(input)?;
    let head = source.read(Span { at: 0, len: HEADER_LEN as u64 })?;
    let header = Header::decode(head[..].try_into()?).context("not a PMTiles file of version 3")?;
    ensure!(header.vector, "this file holds pictures; a file with vector tiles is needed");
    ensure!(header.min_zoom <= header.max_zoom && header.max_zoom <= 24, "damaged header");
    let bbox = bbox.unwrap_or_else(|| header.bbox.map(|v| f64::from(v) / 1e7));
    ensure!(bbox[0] < bbox[2] && bbox[1] < bbox[3], "the area is empty: {bbox:?} (order is west,south,east,north)");

    // Where the file does not go as deep as we do, its last zoom is enlarged.
    let mut want: Vec<Want> = Vec::new();
    let from = |zoom: u8| zoom.min(header.max_zoom);
    let mut zooms: Vec<u8> = ZOOMS.into_iter().map(from).filter(|&z| z >= header.min_zoom).collect();
    zooms.dedup();
    for &z in &zooms {
        let r = tiles(z, bbox);
        let n = u64::from(r.x.1 - r.x.0 + 1) * u64::from(r.y.1 - r.y.0 + 1);
        ensure!(n <= MAX_TILES, "{n} tiles at zoom {z} are too many; choose an area with --bbox W,S,E,N");
        want.extend((r.y.0..=r.y.1).flat_map(|y| (r.x.0..=r.x.1).map(move |x| (tile_id(z, x, y), z, x, y))));
    }
    want.sort_unstable();
    let mut r = Reader { source, header, found: Vec::new() };
    r.search(header.root, &want, 0)?;
    ensure!(!r.found.is_empty(), "the file has no tiles in this area");
    if header.max_zoom < ZOOMS[4] {
        println!("the file ends at zoom {}, so there is less detail than the format can hold", header.max_zoom);
    }

    let metadata = unpack(header.packing, &r.source.read(header.metadata)?)?;
    map.data_time = data_time(&String::from_utf8_lossy(&metadata));

    r.found.sort_unstable_by_key(|(s, w)| (s.at, *w));
    let (mut n, mut reads, mut bytes, mut bad) = (0, 0, 0, 0);
    while n < r.found.len() {
        let start = r.found[n].0.at;
        let mut end = start + r.found[n].0.len;
        let mut m = n + 1;
        while let Some((s, _)) = r.found.get(m)
            && s.at <= end + GAP
            && (s.at + s.len).max(end) - start <= MAX_JOINED
        {
            end = end.max(s.at + s.len);
            m += 1;
        }
        let data = r.source.read(Span { at: start, len: end - start })?;
        (reads, bytes) = (reads + 1, bytes + data.len());
        let shares: Vec<Option<Share>> = r.found[n..m]
            .par_iter()
            .map(|(s, (_, z, x, y))| {
                let from_here: Vec<u8> = ZOOMS.into_iter().filter(|&zoom| from(zoom) == *z).collect();
                let tile = &data[(s.at - start) as usize..][..s.len as usize];
                Some(convert(&unpack(header.tile_packing, tile).ok()?, *z, *x, *y, &from_here))
            })
            .collect();
        for s in shares {
            match s {
                Some(s) => map.take(s),
                None => bad += 1,
            }
        }
        n = m;
    }
    ensure!(bad < r.found.len(), "no tile can be unpacked: the file is damaged or packed in another way than gzip");
    if bad > 0 {
        println!("{bad} damaged tiles are missing");
    }
    ensure!(map.features > 0, "no known features; the file needs the layers of the Protomaps basemap");
    println!("{} tiles, {:.1} MB in {reads} reads", r.found.len(), bytes as f64 / 1e6);
    Ok(bbox)
}

/// Age of the data from the metadata, which is JSON; 0 if it does not say.
fn data_time(metadata: &str) -> u32 {
    let mut parts = metadata.split('"').skip_while(|p| !p.ends_with("osmosisreplicationtime"));
    parts.nth(2).and_then(parse_time).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::super::build::tests::Made;
    use super::*;
    use hand_map::format::features;

    fn varint(out: &mut Vec<u8>, mut v: u64) {
        while v > 127 {
            out.push(v as u8 | 128);
            v >>= 7;
        }
        out.push(v as u8);
    }

    fn field(out: &mut Vec<u8>, n: u64, b: &[u8]) {
        varint(out, n << 3 | 2);
        varint(out, b.len() as u64);
        out.extend(b);
    }

    fn packed(v: &[u64]) -> Vec<u8> {
        let mut out = Vec::new();
        v.iter().for_each(|&v| varint(&mut out, v));
        out
    }

    /// A layer with one feature: shape, its parts, and attributes.
    fn layer(tile: &mut Vec<u8>, name: &str, shape: u8, parts: &[&[Pt]], tags: &[(&str, &str)]) {
        let mut g = Vec::new();
        let mut at = (0, 0);
        for part in parts {
            for (i, p) in part.iter().enumerate() {
                match i {
                    0 => g.push(1 | 1 << 3),
                    1 => g.push(2 | (part.len() as u64 - 1) << 3),
                    _ => {}
                }
                let zigzag = |v: i32| u64::from(hand_map::format::zigzag(v));
                g.extend([zigzag(p.0 - at.0), zigzag(p.1 - at.1)]);
                at = *p;
            }
            if shape == 3 {
                g.push(7 | 1 << 3);
            }
        }
        let mut f = Vec::new();
        field(&mut f, 2, &packed(&(0..tags.len() as u64).flat_map(|i| [i, i]).collect::<Vec<_>>()));
        f.extend([3 << 3, shape]);
        field(&mut f, 4, &packed(&g));
        let mut l = Vec::new();
        field(&mut l, 1, name.as_bytes());
        field(&mut l, 2, &f);
        tags.iter().for_each(|t| field(&mut l, 3, t.0.as_bytes()));
        for t in tags {
            let mut v = Vec::new();
            field(&mut v, 1, t.1.as_bytes());
            field(&mut l, 4, &v);
        }
        l.extend([5 << 3, 0x80, 0x20]);
        field(tile, 3, &l);
    }

    fn directory(entries: &[[u64; 4]]) -> Vec<u8> {
        let mut out = vec![entries.len() as u64];
        let mut last = 0;
        out.extend(entries.iter().map(|e| e[0] - std::mem::replace(&mut last, e[0])));
        (1..4).for_each(|i| out.extend(entries.iter().map(|e| e[i])));
        packed(&out)
    }

    fn gzip(b: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(b).unwrap();
        e.finish().unwrap()
    }

    #[test]
    fn a_basemap_becomes_a_map() {
        // One tile at zoom 14, the last of this file, found by way of a leaf
        // directory; our zoom 15 is made from its quarters.
        let (z, x, y) = (14, 8800, 5900);
        let mut tile = Vec::new();
        let sea = [(-64, -64), (1000, -64), (1000, 4160), (-64, 4160)];
        layer(&mut tile, "water", 3, &[&sea], &[("kind", "ocean")]);
        let road = [(1000, 1024), (4160, 1024)];
        layer(&mut tile, "roads", 2, &[&road], &[("kind", "major_road"), ("kind_detail", "primary"), ("name", "Quay")]);
        let town = [(3000, 3000)];
        layer(&mut tile, "places", 1, &[&town], &[("kind", "locality"), ("kind_detail", "town"), ("name", "Ferrow")]);
        layer(
            &mut tile,
            "places",
            1,
            &[&[(4100, 9)]],
            &[("kind", "locality"), ("kind_detail", "town"), ("name", "Next")],
        );
        let source = tile;
        let tile = gzip(&source);
        let id = tile_id(z, x, y);
        let leaf = gzip(&directory(&[[id - 9, 1, 3, 1], [id, 1, tile.len() as u64, 4]]));
        let root = gzip(&directory(&[[5, 0, leaf.len() as u64, 1]]));
        let metadata = gzip(br#"{"name":"x","planetiler:osm:osmosisreplicationtime":"2026-12-01T00:00:00Z"}"#);

        let mut file = vec![0; HEADER_LEN];
        file[..8].copy_from_slice(b"PMTiles\x03");
        file[97..102].copy_from_slice(&[2, 2, 1, 0, z]);
        for (i, part) in [&root, &metadata, &leaf, &[&b"???"[..], &tile].concat()].into_iter().enumerate() {
            let at = file.len() as u64;
            file[8 + 16 * i..][..8].copy_from_slice(&at.to_le_bytes());
            file[16 + 16 * i..][..8].copy_from_slice(&(part.len() as u64).to_le_bytes());
            file.extend(part);
        }
        let path = std::env::temp_dir().join(format!("handos-{}.pmtiles", std::process::id()));
        std::fs::write(&path, &file).unwrap();
        let side = f64::from(1 << z);
        let corner = |dx: f64, dy: f64| unproject(((f64::from(x) + dx) / side, (f64::from(y) + dy) / side));
        let ((w, n), (e, s)) = (corner(0.01, 0.01), corner(0.99, 0.99));
        let input = path.to_str().unwrap();
        let mut map = Map::new("Test".into());
        let bbox = read(input, Some([w, s, e, n]), &mut map).unwrap();
        assert!(map.data_time > 1_790_000_000);
        // Without --bbox the header's empty area is an error, not a panic.
        assert!(read(input, None, &mut Map::new(String::new())).is_err());
        // A file that ends early is, too.
        std::fs::write(&path, &file[..file.len() - 9]).unwrap();
        assert!(read(input, Some([w, s, e, n]), &mut Map::new(String::new())).is_err());
        std::fs::remove_file(&path).unwrap();

        let m = Made::new(map, bbox);
        let names: Vec<_> = m.records().iter().map(|r| (r.name.to_owned(), r.kind)).collect();
        assert_eq!(names, [("Ferrow".to_owned(), Kind::Town), ("Quay".to_owned(), Kind::Primary)]);
        let kinds = |dx, dy| -> Vec<Kind> { features(m.tile(15, 2 * x + dx, 2 * y + dy)).map(|f| f.kind).collect() };
        assert_eq!(kinds(0, 0), [Kind::Water, Kind::Primary]);
        assert_eq!(kinds(1, 0), [Kind::Primary]);
        assert_eq!(kinds(0, 1), [Kind::Water]);
        assert_eq!(kinds(1, 1), [Kind::Town]);
        let town = features(m.tile(15, 2 * x + 1, 2 * y + 1)).next().unwrap();
        assert_eq!(town.at(), Some((6000 - 4096, 6000 - 4096)));

        // What the device makes of the same source, with less memory.
        use hand_map::make;
        let (mut list, mut points) = (vec![0; 1000], vec![make::Point::default(); 100]);
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let mut out = vec![0; hand_map::format::MAX_TILE];
            let work = &mut make::Work { list: &mut list, points: &mut points, stop: &|| false };
            let part = make::Part { deeper: 1, x: dx, y: dy };
            let n = make::tile(&source, 15, part, work, &mut out).len;
            let read = |t: &[u8]| -> Vec<_> {
                let all = features(t).map(|f| {
                    let mut p = Vec::new();
                    f.points(|n, x, y| p.push((n, x, y)));
                    p.sort_unstable();
                    (f.kind, f.name.to_owned(), p)
                });
                all.collect()
            };
            assert_eq!(read(&out[..n]), read(m.tile(15, 2 * x + dx, 2 * y + dy)), "{dx} {dy}");
        }
    }
}

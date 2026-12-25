//! Cutting features into tiles and writing the file.
use super::{osm, project};
use anyhow::{Context, ensure};
use hand_map::format::{BUFFER, EXTENT, HEADER_LEN, Header, Kind, LatLon, Level, Shape, write_varint, zigzag};
use hand_map::names::{MAX_NAME, Record, fold};
use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use std::path::Path;

/// Zooms stored. Those between are drawn from the one below, enlarged.
const ZOOMS: [u8; 4] = [6, 9, 12, 14];
const ATTRIBUTION: &str = "© OpenStreetMap contributors, ODbL (openstreetmap.org/copyright)";

/// The first stored zoom that shows a kind.
fn from_zoom(kind: Kind) -> u8 {
    match kind {
        Kind::Motorway | Kind::Coast | Kind::Water | Kind::Border | Kind::City => 6,
        Kind::Primary | Kind::Wood | Kind::Town => 9,
        Kind::Secondary
        | Kind::Rail
        | Kind::Park
        | Kind::Village
        | Kind::Suburb
        | Kind::Street
        | Kind::Station
        | Kind::Peak => 12,
        _ => 14,
    }
}

type P = (f64, f64);

/// Ramer-Douglas-Peucker. Keeps both ends.
fn simplify(p: &[P], tolerance: f64) -> Vec<P> {
    let mut keep = vec![false; p.len()];
    let mut todo = vec![(0, p.len().saturating_sub(1))];
    while let Some((a, b)) = todo.pop() {
        if b >= p.len() {
            break;
        }
        (keep[a], keep[b]) = (true, true);
        let (d, len2) = ((p[b].0 - p[a].0, p[b].1 - p[a].1), (p[b].0 - p[a].0).powi(2) + (p[b].1 - p[a].1).powi(2));
        let distance = |q: P| {
            let v = (q.0 - p[a].0, q.1 - p[a].1);
            let t = if len2 > 0.0 { ((v.0 * d.0 + v.1 * d.1) / len2).clamp(0.0, 1.0) } else { 0.0 };
            (v.0 - t * d.0).hypot(v.1 - t * d.1)
        };
        if let Some((i, far)) = (a + 1..b).map(|i| (i, distance(p[i]))).max_by(|x, y| x.1.total_cmp(&y.1))
            && far > tolerance
        {
            todo.extend([(a, i), (i, b)]);
        }
    }
    p.iter().zip(keep).filter_map(|(q, k)| k.then_some(*q)).collect()
}

/// Keep the part of a ring with `lo <= coordinate <= hi`, on x or y.
fn clip_ring(p: &[P], y: bool, lo: f64, hi: f64) -> Vec<P> {
    let get = |q: P| if y { q.1 } else { q.0 };
    let half = |p: &[P], at: f64, above: bool| {
        let inside = |q: P| if above { get(q) >= at } else { get(q) <= at };
        let mut out = Vec::with_capacity(p.len() + 4);
        for (i, &b) in p.iter().enumerate() {
            let a = p[(i + p.len() - 1) % p.len()];
            if inside(a) != inside(b) {
                let t = (at - get(a)) / (get(b) - get(a));
                out.push(if y { (a.0 + t * (b.0 - a.0), at) } else { (at, a.1 + t * (b.1 - a.1)) });
            }
            if inside(b) {
                out.push(b);
            }
        }
        out
    };
    half(&half(p, lo, true), hi, false)
}

/// The pieces of a line inside a square.
fn clip_line(p: &[P], (x0, y0): P, (x1, y1): P) -> Vec<Vec<P>> {
    let mut out: Vec<Vec<P>> = Vec::new();
    for s in p.windows(2) {
        let (a, d) = (s[0], (s[1].0 - s[0].0, s[1].1 - s[0].1));
        // Liang-Barsky.
        let (mut t0, mut t1) = (0f64, 1f64);
        for (p, q) in [(-d.0, a.0 - x0), (d.0, x1 - a.0), (-d.1, a.1 - y0), (d.1, y1 - a.1)] {
            if p == 0.0 {
                if q < 0.0 {
                    t1 = -1.0;
                }
            } else if p < 0.0 {
                t0 = t0.max(q / p);
            } else {
                t1 = t1.min(q / p);
            }
        }
        if t0 >= t1 {
            continue;
        }
        let at = |t: f64| (a.0 + t * d.0, a.1 + t * d.1);
        match out.last_mut() {
            Some(l) if t0 == 0.0 && *l.last().unwrap() == a => l.push(at(t1)),
            _ => out.push(vec![at(t0), at(t1)]),
        }
        // Leaving the square ends the piece even if the line returns at once.
        if t1 < 1.0 {
            out.last_mut().unwrap().push((f64::NAN, 0.0));
        }
    }
    for l in &mut out {
        l.retain(|q| !q.0.is_nan());
    }
    out
}

fn varint(out: &mut Vec<u8>, v: u32) {
    let mut b = [0; 5];
    let n = write_varint(v, &mut b);
    out.extend(&b[..n]);
}

fn cut_name(name: &str) -> &str {
    &name[..name.floor_char_boundary(MAX_NAME)]
}

/// Encode a feature whose parts are in tile units; `None` if nothing is left
/// after rounding.
fn encode(kind: Kind, name: &str, parts: &[Vec<P>]) -> Option<Vec<u8>> {
    let least = match kind.shape() {
        Shape::Area => 3,
        Shape::Line => 2,
        Shape::Point => 1,
    };
    let mut body = Vec::new();
    let mut at = (0, 0);
    for part in parts {
        let mut p: Vec<(i32, i32)> = part.iter().map(|q| (q.0.round() as i32, q.1.round() as i32)).collect();
        p.dedup();
        if kind.shape() == Shape::Area && p.len() > 1 && p.first() == p.last() {
            p.pop();
        }
        if p.len() < least {
            continue;
        }
        varint(&mut body, p.len() as u32);
        for q in p {
            varint(&mut body, zigzag(q.0 - at.0));
            varint(&mut body, zigzag(q.1 - at.1));
            at = q;
        }
    }
    if body.is_empty() {
        return None;
    }
    let name = cut_name(name);
    let mut out = vec![kind as u8, name.len() as u8];
    out.extend(name.as_bytes());
    varint(&mut out, body.len() as u32);
    out.extend(body);
    Some(out)
}

fn degrees(p: LatLon) -> P {
    (f64::from(p.lon) / 1e7, f64::from(p.lat) / 1e7)
}

type Tiles = BTreeMap<(u32, u32), Vec<(Kind, Vec<u8>)>>;

/// One stored zoom: the tile rectangle and the features of each tile.
struct Cut {
    zoom: u8,
    x: (u32, u32),
    y: (u32, u32),
    /// By row, then column.
    tiles: Tiles,
}

impl Cut {
    fn new(zoom: u8, [w, s, e, n]: [f64; 4]) -> Self {
        let side = f64::from(1u32 << zoom);
        let (a, b) = (project(w, n), project(e, s));
        let t = |v: f64| ((v * side) as u32).min((1 << zoom) - 1);
        Self { zoom, x: (t(a.0), t(b.0)), y: (t(a.1), t(b.1)), tiles: BTreeMap::new() }
    }

    fn add(&mut self, item: &osm::Item) {
        let scale = f64::from(1u32 << self.zoom) * f64::from(EXTENT);
        // Half a pixel; a quarter at the deepest zoom, which gets enlarged.
        let tolerance = if self.zoom == ZOOMS[3] { 3.0 } else { 8.0 };
        let world = |p: &[LatLon]| -> Vec<P> {
            p.iter()
                .map(|p| {
                    let (lon, lat) = degrees(*p);
                    let (x, y) = project(lon, lat);
                    (x * scale, y * scale)
                })
                .collect()
        };
        let area = item.kind.shape() == Shape::Area;
        let mut parts: Vec<Vec<P>> = Vec::new();
        for part in &item.parts {
            let mut p = world(part);
            if area {
                p.push(p[0]);
            }
            let bounds = p.iter().fold((f64::MAX, f64::MIN, f64::MAX, f64::MIN), |b, q| {
                (b.0.min(q.0), b.1.max(q.0), b.2.min(q.1), b.3.max(q.1))
            });
            // Areas under two pixels each way are noise.
            if area && item.kind != Kind::Building && bounds.1 - bounds.0 < 32.0 && bounds.3 - bounds.2 < 32.0 {
                continue;
            }
            p = simplify(&p, tolerance);
            if area {
                p.pop();
                if p.len() < 3 {
                    continue;
                }
            }
            parts.push(p);
        }
        let all = || parts.iter().flatten();
        if all().next().is_none() {
            return;
        }
        let (e, b) = (f64::from(EXTENT), f64::from(BUFFER));
        let range = |get: fn(&P) -> f64, limit: (u32, u32)| {
            let lo = all().map(get).fold(f64::MAX, f64::min) - b;
            let hi = all().map(get).fold(f64::MIN, f64::max) + b;
            ((lo / e).max(0.0) as u32).max(limit.0)..=((hi / e).max(0.0) as u32).min(limit.1)
        };
        let rows = range(|p| p.1, self.y);
        for x in range(|p| p.0, self.x) {
            let x0 = f64::from(x) * e;
            // Cutting into columns first keeps large areas cheap.
            let column: Vec<Vec<P>> = if area {
                parts.iter().map(|p| clip_ring(p, false, x0 - b, x0 + e + b)).filter(|p| p.len() > 2).collect()
            } else {
                parts.clone()
            };
            if column.is_empty() {
                continue;
            }
            for y in rows.clone() {
                let y0 = f64::from(y) * e;
                let mut cut: Vec<Vec<P>> = match item.kind.shape() {
                    Shape::Area => {
                        column.iter().map(|p| clip_ring(p, true, y0 - b, y0 + e + b)).filter(|p| p.len() > 2).collect()
                    }
                    Shape::Line => {
                        column.iter().flat_map(|p| clip_line(p, (x0 - b, y0 - b), (x0 + e + b, y0 + e + b))).collect()
                    }
                    // A point belongs to exactly one tile.
                    Shape::Point => column
                        .iter()
                        .filter(|p| (p[0].0 / e) as u32 == x && (p[0].1 / e) as u32 == y)
                        .cloned()
                        .collect(),
                };
                cut.iter_mut().flatten().for_each(|p| *p = (p.0 - x0, p.1 - y0));
                if let Some(bytes) = encode(item.kind, &item.name, &cut) {
                    self.tiles.entry((y, x)).or_default().push((item.kind, bytes));
                }
            }
        }
    }
}

/// Search records: one per word of each name. The same street is many ways in
/// OpenStreetMap; it is kept once per 2 km or so.
fn names(items: &[osm::Item], inside: impl Fn(LatLon) -> bool) -> Vec<(String, Vec<u8>)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items.iter().filter(|i| !i.name.is_empty() && !matches!(i.kind, Kind::Border | Kind::Coast)) {
        let line = &item.parts[0];
        let at = line[line.len() / 2];
        let name = cut_name(&item.name);
        if !inside(at)
            || (item.kind.shape() == Shape::Line && !seen.insert((name, item.kind, at.lat / 200_000, at.lon / 200_000)))
        {
            continue;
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
        for (i, _) in key.char_indices().filter(|&(i, c)| c != ' ' && (i == 0 || key.as_bytes()[i - 1] == b' ')) {
            let key = &key[i..];
            let mut r = Record { at, kind: item.kind, key, name }.head().expect("cut to length").to_vec();
            r.extend(key.as_bytes());
            r.extend(name.as_bytes());
            out.push((key.to_owned(), r));
        }
    }
    // Among equal keys the more important kind first: towns before streets.
    let rank = |r: &[u8]| (r[8] < Kind::City as u8, r[8]);
    out.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| rank(&a.1).cmp(&rank(&b.1))).then_with(|| a.1.cmp(&b.1)));
    out
}

pub fn build(input: &Path, output: &Path, bbox: Option<[f64; 4]>, title: Option<&str>) -> anyhow::Result<()> {
    let osm::Extract { items, data_time, broken } = osm::read(input)?;
    let title = title.map(str::to_owned).unwrap_or_else(|| {
        input
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .trim_end_matches(".osm.pbf")
            .trim_end_matches("-latest")
            .to_owned()
    });
    let bytes = assemble(&items, data_time, bbox, &title)?;
    let mut file = std::fs::File::create(output).with_context(|| output.display().to_string())?;
    file.write_all(&bytes)?;
    println!("{}: {:.1} MB from {} features", output.display(), bytes.len() as f64 / 1e6, items.len());
    if broken > 0 {
        println!(
            "{broken} areas are incomplete, usually because the extract's edge cuts them; their closed rings are kept"
        );
    }
    Ok(())
}

pub fn assemble(items: &[osm::Item], data_time: u32, bbox: Option<[f64; 4]>, title: &str) -> anyhow::Result<Vec<u8>> {
    let bbox = match bbox {
        Some(b) => b,
        // Roads and places, not ferries or rivers that run far out.
        None => items.iter().filter(|i| i.kind >= Kind::Path).flat_map(|i| &i.parts).flatten().fold(
            [180.0, 90.0, -180.0, -90.0],
            |b: [f64; 4], p| {
                let (lon, lat) = degrees(*p);
                [b[0].min(lon), b[1].min(lat), b[2].max(lon), b[3].max(lat)]
            },
        ),
    };
    ensure!(bbox[0] < bbox[2] && bbox[1] < bbox[3], "the area is empty: {bbox:?} (order is west,south,east,north)");
    let e7 = |lat: f64, lon: f64| LatLon { lat: (lat * 1e7) as i32, lon: (lon * 1e7) as i32 };
    let (min, max) = (e7(bbox[1], bbox[0]), e7(bbox[3], bbox[2]));

    // Each zoom is independent of the others.
    let cuts: Vec<Cut> = std::thread::scope(|s| {
        let jobs = ZOOMS.map(|zoom| {
            s.spawn(move || {
                let mut cut = Cut::new(zoom, bbox);
                items.iter().filter(|i| from_zoom(i.kind) <= zoom).for_each(|i| cut.add(i));
                cut
            })
        });
        jobs.into_iter().map(|j| j.join().expect("cutting a zoom")).collect()
    });

    let mut out = vec![0; HEADER_LEN];
    let text = format!("{title}\n{ATTRIBUTION}");
    let mut header = Header {
        min,
        max,
        data_time,
        text: out.len() as u32,
        text_len: text.len().try_into().context("the title is too long")?,
        ..Default::default()
    };
    out.extend(text.as_bytes());

    let mut section: Vec<u8> = Vec::new();
    for (n, cut) in cuts.iter().enumerate() {
        let (w, h) = (cut.x.1 - cut.x.0 + 1, cut.y.1 - cut.y.0 + 1);
        let size = |v: u32| u16::try_from(v).context("the area is too wide for one file");
        header.levels[n] = Some(Level {
            zoom: cut.zoom,
            x0: cut.x.0,
            y0: cut.y.0,
            w: size(w)?,
            h: size(h)?,
            directory: out.len() as u32,
        });
        for y in cut.y.0..=cut.y.1 {
            for x in cut.x.0..=cut.x.1 {
                out.extend(u32::try_from(section.len()).context("the file would pass 4 GB")?.to_le_bytes());
                if let Some(t) = cut.tiles.get(&(y, x)) {
                    let mut t: Vec<_> = t.iter().collect();
                    t.sort_by_key(|f| f.0);
                    t.iter().for_each(|f| section.extend(&f.1));
                }
            }
        }
        out.extend((section.len() as u32).to_le_bytes());
    }

    let names = names(items, |p| (min.lat..=max.lat).contains(&p.lat) && (min.lon..=max.lon).contains(&p.lon));
    header.names = out.len() as u32;
    header.name_count = names.len() as u32;
    let mut at = out.len() + 4 * names.len();
    for (_, r) in &names {
        out.extend((at as u32).to_le_bytes());
        at += r.len();
    }
    names.iter().for_each(|(_, r)| out.extend(r));
    header.tiles = out.len() as u32;
    out.append(&mut section);
    ensure!(out.len() <= u32::MAX as usize, "the file would pass 4 GB; use --bbox to make several");
    out[..HEADER_LEN].copy_from_slice(&header.encode().ok().context("the area does not fit the format")?);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hand_map::format::features;

    #[test]
    fn simplify_keeps_corners() {
        let p = [(0.0, 0.0), (5.0, 0.1), (10.0, 0.0), (10.0, 10.0)];
        assert_eq!(simplify(&p, 1.0), [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]);
        assert_eq!(simplify(&p, 0.01).len(), 4);
        assert!(simplify(&[], 1.0).is_empty());
    }

    #[test]
    fn a_line_that_leaves_and_returns_is_two_pieces() {
        let p = [(1.0, 5.0), (20.0, 5.0), (20.0, 6.0), (1.0, 6.0)];
        let c = clip_line(&p, (0.0, 0.0), (10.0, 10.0));
        assert_eq!(c, [vec![(1.0, 5.0), (10.0, 5.0)], vec![(10.0, 6.0), (1.0, 6.0)]]);
        // Straight through, and out and back over the same point.
        assert_eq!(clip_line(&[(-5.0, 5.0), (15.0, 5.0)], (0.0, 0.0), (10.0, 10.0)), [vec![(0.0, 5.0), (10.0, 5.0)]]);
        assert_eq!(clip_line(&[(5.0, 5.0), (15.0, 5.0), (5.0, 5.0)], (0.0, 0.0), (10.0, 10.0)).len(), 2);
    }

    #[test]
    fn rings_are_cut_square() {
        let r = clip_ring(&[(-5.0, -5.0), (15.0, -5.0), (15.0, 15.0), (-5.0, 15.0)], false, 0.0, 10.0);
        assert!(r.len() == 4 && r.iter().all(|p| p.0 == 0.0 || p.0 == 10.0));
    }

    #[test]
    fn a_small_map_reads_back() {
        let p = |lon: f64, lat: f64| LatLon { lat: (lat * 1e7) as i32, lon: (lon * 1e7) as i32 };
        let items = [
            osm::Item {
                kind: Kind::Primary,
                name: "Old Ridge Road".into(),
                parts: vec![vec![p(9.50, 47.10), p(9.56, 47.16)]],
            },
            osm::Item { kind: Kind::Town, name: "Ridge".into(), parts: vec![vec![p(9.53, 47.13)]] },
        ];
        let b = assemble(&items, 5, None, "Test").unwrap();
        let h = Header::decode(b[..HEADER_LEN].try_into().unwrap()).unwrap();
        assert_eq!((h.data_time, h.name_count), (5, 4));
        let word = |at: u32| u32::from_le_bytes(b[at as usize..][..4].try_into().unwrap());
        let (mut roads, mut towns) = (0, 0);
        for l in h.levels.iter().flatten() {
            for i in 0..l.tiles() {
                let at = l.directory + 4 * i;
                for f in features(&b[(h.tiles + word(at)) as usize..(h.tiles + word(at + 4)) as usize]) {
                    roads += usize::from(f.kind == Kind::Primary);
                    towns += usize::from(f.kind == Kind::Town && l.zoom == 14);
                }
            }
        }
        assert!(roads > 3 && towns == 1, "{roads} {towns}");
        // "ridge" sorts before "ridge road"; the town is found first.
        let keys: Vec<Record> = (0..4).map(|i| Record::decode(&b[word(h.names + 4 * i) as usize..]).unwrap()).collect();
        assert_eq!(keys.iter().map(|r| r.key).collect::<Vec<_>>(), ["old ridge road", "ridge", "ridge road", "road"]);
        assert_eq!(keys[1].kind, Kind::Town);
    }
}

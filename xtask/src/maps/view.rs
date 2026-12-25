//! Looking into a map file, with the code the device uses.
use super::project;
use anyhow::{Context, bail};
use hand_map::draw::{Bitmap, Part, SIZE, draw as draw_tile};
use hand_map::format::{Error, HEADER_LEN, Header, Kind, Shape, features};
use hand_map::names::{MAX_RECORD, Record, fold, lower_bound};
use std::collections::HashMap;
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::Path;

struct Map {
    file: File,
    header: Header,
}

impl Map {
    fn open(path: &Path) -> anyhow::Result<Self> {
        let file = File::open(path).with_context(|| path.display().to_string())?;
        let mut b = [0; HEADER_LEN];
        file.read_exact_at(&mut b, 0).context("too short for a map file")?;
        let header = match Header::decode(&b) {
            Ok(h) => h,
            Err(Error::Magic) => bail!("not a map file"),
            Err(Error::Version(v)) => bail!("made by a newer tool (format {v})"),
            Err(Error::Corrupt) => bail!("the header is damaged"),
        };
        Ok(Self { file, header })
    }

    fn read(&self, at: u32, len: usize) -> anyhow::Result<Vec<u8>> {
        let mut b = vec![0; len];
        self.file.read_exact_at(&mut b, u64::from(at)).context("the file is cut short")?;
        Ok(b)
    }

    fn tile(&self, entry: u32) -> anyhow::Result<Vec<u8>> {
        let b = self.read(entry, 8)?;
        let n = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        self.read(self.header.tiles + n(0), n(4).checked_sub(n(0)).context("the tile directory is damaged")? as usize)
    }

    fn text(&self) -> anyhow::Result<(String, String)> {
        let t = String::from_utf8(self.read(self.header.text, usize::from(self.header.text_len))?)?;
        let (title, attribution) = t.split_once('\n').context("no attribution")?;
        Ok((title.to_owned(), attribution.to_owned()))
    }
}

pub fn info(path: &Path) -> anyhow::Result<()> {
    let m = Map::open(path)?;
    let (h, (title, attribution)) = (m.header, m.text()?);
    let d = |v: i32| f64::from(v) / 1e7;
    println!("{title}\n{attribution}");
    println!("area    {:.4},{:.4} to {:.4},{:.4} (lat,lon)", d(h.min.lat), d(h.min.lon), d(h.max.lat), d(h.max.lon));
    println!("data    {} days since 1970", h.data_time / 86_400);
    println!("names   {} search entries", h.name_count);
    for l in h.levels.iter().flatten() {
        let (mut bytes, mut largest, mut kinds) = (0, 0, HashMap::<Kind, usize>::new());
        for i in 0..l.tiles() {
            let t = m.tile(l.directory + 4 * i)?;
            bytes += t.len();
            largest = largest.max(t.len());
            features(&t).for_each(|f| *kinds.entry(f.kind).or_default() += 1);
        }
        println!(
            "zoom {:2} {} x {} tiles, {:.2} MB, largest {} B, {} features",
            l.zoom,
            l.w,
            l.h,
            bytes as f64 / 1e6,
            largest,
            kinds.values().sum::<usize>()
        );
    }
    Ok(())
}

pub fn find(path: &Path, text: &str) -> anyhow::Result<()> {
    let m = Map::open(path)?;
    let mut query = String::new();
    text.chars().for_each(|c| fold(c, |c| query.push(c)));
    let reads = std::cell::Cell::new(0);
    let end = m.file.metadata()?.len();
    let load = |i: u32| -> anyhow::Result<Vec<u8>> {
        reads.set(reads.get() + 2);
        let at = u32::from_le_bytes(m.read(m.header.names + 4 * i, 4)?.try_into().unwrap());
        m.read(at, MAX_RECORD.min((end - u64::from(at)) as usize))
    };
    let start = lower_bound(m.header.name_count, |i| {
        anyhow::Ok(Record::decode(&load(i)?).context("damaged name")?.key < query.as_str())
    })?;
    for i in (start..m.header.name_count).take(12) {
        let b = load(i)?;
        let r = Record::decode(&b).context("damaged name")?;
        if !r.key.starts_with(&query) {
            break;
        }
        println!(
            "{:<40} {:<10} {:.5},{:.5}",
            r.name,
            format!("{:?}", r.kind),
            f64::from(r.at.lat) / 1e7,
            f64::from(r.at.lon) / 1e7
        );
    }
    println!("({} reads)", reads.get());
    Ok(())
}

/// A one-bit picture of any size, 1 is black.
struct Picture {
    w: i32,
    h: i32,
    px: Vec<bool>,
}

impl Picture {
    fn set(&mut self, x: i32, y: i32, v: bool) {
        if (0..self.w).contains(&x) && (0..self.h).contains(&y) {
            self.px[(y * self.w + x) as usize] = v;
        }
    }
}

/// Spleen 6 x 12 from the design packet: rows of each glyph, left bit first.
fn font() -> anyhow::Result<HashMap<char, Vec<u8>>> {
    let bdf = include_str!("../../../design/fonts/spleen-6x12.bdf");
    let mut out = HashMap::new();
    for g in bdf.split("STARTCHAR ").skip(1) {
        let code = g.lines().find_map(|l| l.strip_prefix("ENCODING ")).context("font")?.trim().parse()?;
        let rows = g
            .lines()
            .skip_while(|l| *l != "BITMAP")
            .skip(1)
            .take_while(|l| *l != "ENDCHAR")
            .map(|l| u8::from_str_radix(l, 16))
            .collect::<Result<_, _>>()?;
        if let Some(c) = char::from_u32(code) {
            out.insert(c, rows);
        }
    }
    Ok(out)
}

fn label(p: &mut Picture, font: &HashMap<char, Vec<u8>>, x: i32, y: i32, text: &str) {
    for halo in [true, false] {
        for (i, rows) in text.chars().map(|c| font.get(&c).or(font.get(&'?')).map_or(&[][..], |v| v)).enumerate() {
            for (dy, bits) in rows.iter().enumerate() {
                for dx in (0..6).filter(|dx| bits << dx & 0x80 != 0) {
                    let (px, py) = (x + i as i32 * 6 + dx, y + dy as i32);
                    if halo {
                        (-1..=1).for_each(|a| (-1..=1).for_each(|b| p.set(px + a, py + b, false)));
                    } else {
                        p.set(px, py, true);
                    }
                }
            }
        }
    }
}

pub fn draw(path: &Path, output: &Path, (lat, lon): (f64, f64), zoom: u8, (w, h): (i32, i32)) -> anyhow::Result<()> {
    let m = Map::open(path)?;
    let level = m.header.level_for(zoom).with_context(|| format!("the file starts above zoom {zoom}"))?;
    let deeper = zoom - level.zoom;
    if deeper > Part::MAX_DEEPER {
        bail!("zoom {zoom} is too deep for this file");
    }
    let (cx, cy) = project(lon, lat);
    let side = f64::from(1u32 << zoom) * f64::from(SIZE);
    let (left, top) = ((cx * side) as i32 - w / 2, (cy * side) as i32 - h / 2);
    let mut p = Picture { w, h, px: vec![false; (w * h) as usize] };
    let (mut bits, mut mask) = (Bitmap::WHITE, Bitmap::WHITE);
    let mut labels = Vec::new();
    let mut slowest = std::time::Duration::ZERO;
    for ty in top.div_euclid(SIZE)..=(top + h - 1).div_euclid(SIZE) {
        for tx in left.div_euclid(SIZE)..=(left + w - 1).div_euclid(SIZE) {
            let Some(entry) = level.entry((tx >> deeper) as u32, (ty >> deeper) as u32) else { continue };
            let tile = m.tile(entry)?;
            let low = (1 << deeper) - 1;
            let part = Part { deeper, x: (tx & low) as u16, y: (ty & low) as u16 };
            let start = std::time::Instant::now();
            draw_tile(&tile, zoom, part, &mut bits, &mut mask);
            slowest = slowest.max(start.elapsed());
            for y in 0..SIZE {
                for x in 0..SIZE {
                    p.set(tx * SIZE + x - left, ty * SIZE + y - top, bits.get(x, y));
                }
            }
            // Names: where the middle of a line, or a point, falls.
            for f in features(&tile).filter(|f| !f.name.is_empty()) {
                let mut points = Vec::new();
                f.points(|part, x, y| points.push((part, x, y)));
                let Some(&(_, x, y)) = points.get(points.len() / 2) else { continue };
                let ((ox, oy), d) = ((tx >> deeper, ty >> deeper), i32::from(deeper));
                let at = (((ox * 4096 + x) << d) / 16 - left, ((oy * 4096 + y) << d) / 16 - top);
                let rank = match f.kind {
                    Kind::City => 0,
                    Kind::Town => 1,
                    Kind::Village | Kind::Station => 2,
                    Kind::Suburb | Kind::Peak if zoom >= 13 => 3,
                    Kind::Motorway | Kind::Primary | Kind::Secondary if zoom >= 13 => 4,
                    Kind::Place | Kind::Health if zoom >= 15 => 5,
                    Kind::Street if zoom >= 15 => 6,
                    k if zoom >= 17 && k.shape() == Shape::Point => 7,
                    _ => continue,
                };
                labels.push((rank, f.name.to_owned(), at));
            }
        }
    }
    labels.sort();
    labels.dedup();
    let font = font()?;
    let mut taken: Vec<(i32, i32, i32, i32, String)> = Vec::new();
    for (_, name, (x, y)) in labels {
        let lw = name.chars().count() as i32 * 6;
        let (x, y) = (x - lw / 2, y - 6);
        let clash = taken.iter().any(|t| {
            x < t.2 + 6 && t.0 < x + lw + 6 && y < t.3 + 2 && t.1 < y + 14
                || t.4 == name && (t.0 - x).abs() + (t.1 - y).abs() < 160
        });
        if x < 0 || y < 0 || x + lw > w || y + 12 > h || clash {
            continue;
        }
        label(&mut p, &font, x, y, &name);
        taken.push((x, y, x + lw, y + 12, name));
    }
    label(&mut p, &font, w - 28 * 6 - 1, h - 12, "© OpenStreetMap contributors");
    let mut e = png::Encoder::new(File::create(output)?, w as u32, h as u32);
    e.set_color(png::ColorType::Grayscale);
    e.write_header()?.write_image_data(&p.px.iter().map(|&b| if b { 0 } else { 255 }).collect::<Vec<_>>())?;
    println!(
        "{}: zoom {zoom} from {}, slowest tile {:.2} ms here",
        output.display(),
        level.zoom,
        slowest.as_secs_f64() * 1e3
    );
    Ok(())
}

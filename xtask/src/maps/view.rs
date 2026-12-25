//! Looking into a map file, with the code the device uses.
use super::font::MapFont;
use anyhow::{Context, bail};
use hand_map::draw::{Bitmap, Part, SIZE, draw as draw_tile};
use hand_map::format::{Error, HEADER_LEN, Header, Kind, LatLon, features};
use hand_map::geo::{World, scale_bar};
use hand_map::label::{Face, Font, labels};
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
        if !header.fits(file.metadata()?.len()) {
            bail!("the file is cut short");
        }
        Ok(Self { file, header })
    }

    fn read(&self, at: u32, len: usize) -> anyhow::Result<Vec<u8>> {
        let mut b = vec![0; len];
        self.file.read_exact_at(&mut b, u64::from(at)).context("the file is cut short")?;
        Ok(b)
    }

    fn tile(&self, entry: u32) -> anyhow::Result<Vec<u8>> {
        let b = self.read(entry, 8)?;
        let (at, len) =
            self.header.tile(b[..].try_into()?).ok().context("the tile directory is damaged, or a tile is too long")?;
        self.read(at, len)
    }

    fn text(&self) -> anyhow::Result<(String, String)> {
        let t = String::from_utf8(self.read(self.header.text, usize::from(self.header.text_len))?)?;
        let (title, attribution) = t.split_once('\n').context("no attribution")?;
        Ok((title.to_owned(), attribution.to_owned()))
    }
}

pub fn info(path: &Path, detail: bool) -> anyhow::Result<()> {
    let m = Map::open(path)?;
    let (h, (title, attribution)) = (m.header, m.text()?);
    let d = |v: i32| f64::from(v) / 1e7;
    println!("{title}\n{attribution}");
    println!("area    {:.4},{:.4} to {:.4},{:.4} (lat,lon)", d(h.min.lat), d(h.min.lon), d(h.max.lat), d(h.max.lon));
    println!("data    {} days since 1970", h.data_time / 86_400);
    println!("names   {} search entries", h.name_count);
    for l in h.levels.iter().flatten() {
        let (mut sizes, mut kinds) = (Vec::new(), HashMap::<Kind, (usize, usize)>::new());
        for i in 0..l.tiles() {
            let t = m.tile(l.directory + 4 * i)?;
            sizes.push(t.len());
            let mut before = t.len();
            let mut f = features(&t);
            while let Some(x) = f.next() {
                let k = kinds.entry(x.kind).or_default();
                *k = (k.0 + 1, k.1 + before - f.left());
                before = f.left();
            }
            if before > 0 {
                bail!("tile {i} of zoom {} is damaged", l.zoom);
            }
        }
        sizes.sort_unstable();
        println!(
            "zoom {:2} {} x {} tiles, {:.2} MB, largest {} B, half of those not empty under {} B",
            l.zoom,
            l.w,
            l.h,
            sizes.iter().sum::<usize>() as f64 / 1e6,
            sizes[sizes.len() - 1],
            sizes[(sizes.partition_point(|&s| s == 0) + sizes.len() - 1) / 2],
        );
        if detail {
            let mut kinds: Vec<_> = kinds.into_iter().collect();
            kinds.sort_by_key(|k| std::cmp::Reverse(k.1.1));
            for (kind, (n, bytes)) in kinds {
                println!("        {:<10} {n:8} features {:10.1} kB", format!("{kind:?}"), bytes as f64 / 1e3);
            }
        }
    }
    Ok(())
}

pub fn find(path: &Path, text: &str) -> anyhow::Result<()> {
    let m = Map::open(path)?;
    let mut query = String::new();
    text.chars().for_each(|c| fold(c, |c| query.push(c)));
    let query = query.trim();
    let reads = std::cell::Cell::new(0);
    let end = m.file.metadata()?.len();
    let load = |i: u32| -> anyhow::Result<Vec<u8>> {
        reads.set(reads.get() + 2);
        let at = u32::from_le_bytes(m.read(m.header.names + 4 * i, 4)?.try_into().unwrap());
        m.read(at, MAX_RECORD.min((end - u64::from(at)) as usize))
    };
    let start = lower_bound(m.header.name_count, |i| {
        anyhow::Ok(Record::decode(&load(i)?).context("damaged name")?.key < query)
    })?;
    for i in (start..m.header.name_count).take(12) {
        let b = load(i)?;
        let r = Record::decode(&b).context("damaged name")?;
        if !r.key.starts_with(query) {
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

/// Draw the largest tiles at every zoom they serve and tell the slowest. Times
/// are of this PC; run it under `perf stat` to count instructions.
pub fn time(path: &Path, tiles: usize) -> anyhow::Result<()> {
    let m = Map::open(path)?;
    let font = MapFont::load()?;
    let (mut bits, mut mask) = (Bitmap::WHITE, Bitmap::WHITE);
    let mut drawn = 0;
    for l in m.header.levels.iter().flatten() {
        let mut all = Vec::new();
        for i in 0..l.tiles() {
            let entry = l.directory + 4 * i;
            all.push((
                m.header.tile(m.read(entry, 8)?[..].try_into()?).ok().context("damaged tile directory")?.1,
                entry,
            ));
        }
        all.sort_unstable_by(|a, b| b.cmp(a));
        let last = super::thin::shown(l.zoom);
        for zoom in l.zoom..=last {
            let (mut slow, mut names) = (Vec::new(), Vec::new());
            for &(_, entry) in all.iter().take(tiles) {
                let tile = m.tile(entry)?;
                // Of an enlarged tile, a part in the middle.
                let deeper = zoom - l.zoom;
                let half = (1u16 << deeper) / 2;
                let part = Part { deeper, x: half, y: half };
                // The quickest of a few, so that other work on the PC counts less.
                let best = |f: &mut dyn FnMut()| {
                    let once = |_| {
                        let start = std::time::Instant::now();
                        f();
                        start.elapsed()
                    };
                    (0..5).map(once).min().unwrap_or_default()
                };
                slow.push(best(&mut || draw_tile(&tile, zoom, part, &mut bits, &mut mask)));
                names.push(best(&mut || labels(&tile, zoom, part, &font).paint_on(&font, &mut bits)));
                drawn += 1;
            }
            let max = |v: &[std::time::Duration]| v.iter().max().map_or(0.0, |d| d.as_secs_f64() * 1e3);
            println!("zoom {zoom:2}: slowest tile {:.2} ms, names {:.2} ms", max(&slow), max(&names));
        }
    }
    println!("{drawn} pictures");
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

    fn clear(&mut self, x: i32, y: i32, w: i32, h: i32, v: bool) {
        (y..y + h).for_each(|y| (x..x + w).for_each(|x| self.set(x, y, v)));
    }

    fn text(&mut self, font: &MapFont, mut x: i32, y: i32, text: &str) {
        for c in text.chars() {
            font.pixels(Face::Small, c, &mut |dx, dy| self.set(x + dx, y + dy, true));
            x += font.advance(Face::Small, c);
        }
    }
}

pub struct View {
    pub at: LatLon,
    pub zoom: u8,
    pub size: (i32, i32),
    pub labels: bool,
    /// Scale and attribution over the map.
    pub frame: bool,
}

pub fn draw(path: &Path, output: &Path, view: &View) -> anyhow::Result<()> {
    let View { at, zoom, size: (w, h), .. } = *view;
    let m = Map::open(path)?;
    let font = MapFont::load()?;
    let level = m.header.level_for(zoom).with_context(|| format!("the file starts above zoom {zoom}"))?;
    let deeper = zoom - level.zoom;
    if deeper > Part::MAX_DEEPER {
        bail!("zoom {zoom} is too deep for this file");
    }
    let (cx, cy) = World::new(at).pixel(zoom);
    let (left, top) = (cx - w / 2, cy - h / 2);
    let mut p = Picture { w, h, px: vec![false; (w * h) as usize] };
    let (mut bits, mut mask) = (Bitmap::WHITE, Bitmap::WHITE);
    let (mut slowest, mut slowest_names) = (std::time::Duration::ZERO, std::time::Duration::ZERO);
    for ty in top.div_euclid(SIZE)..=(top + h - 1).div_euclid(SIZE) {
        for tx in left.div_euclid(SIZE)..=(left + w - 1).div_euclid(SIZE) {
            let Some(entry) = level.entry((tx >> deeper) as u32, (ty >> deeper) as u32) else { continue };
            let tile = m.tile(entry)?;
            let low = (1 << deeper) - 1;
            let part = Part { deeper, x: (tx & low) as u16, y: (ty & low) as u16 };
            let start = std::time::Instant::now();
            draw_tile(&tile, zoom, part, &mut bits, &mut mask);
            slowest = slowest.max(start.elapsed());
            if view.labels {
                let start = std::time::Instant::now();
                labels(&tile, zoom, part, &font).paint_on(&font, &mut bits);
                slowest_names = slowest_names.max(start.elapsed());
            }
            for y in 0..SIZE {
                for x in 0..SIZE {
                    p.set(tx * SIZE + x - left, ty * SIZE + y - top, bits.get(x, y));
                }
            }
        }
    }
    if view.frame {
        let credit = "© OpenStreetMap contributors";
        let width: i32 = credit.chars().map(|c| font.advance(Face::Small, c)).sum();
        p.clear(w - width - 8, h - 13, width + 8, 13, false);
        p.text(&font, w - width - 4, h - 10, credit);
        let (metres, px) = scale_bar(at.lat, zoom, 60);
        let px = px as i32;
        p.clear(5, h - 36, px + 8, 17, false);
        p.text(&font, 8, h - 33, &if metres < 1000 { format!("{metres} m") } else { format!("{} km", metres / 1000) });
        p.clear(8, h - 22, px, 2, true);
        p.clear(8, h - 25, 1, 4, true);
        p.clear(7 + px, h - 25, 1, 4, true);
    }
    let mut e = png::Encoder::new(File::create(output)?, w as u32, h as u32);
    e.set_color(png::ColorType::Grayscale);
    e.write_header()?.write_image_data(&p.px.iter().map(|&b| if b { 0 } else { 255 }).collect::<Vec<_>>())?;
    println!(
        "{}: zoom {zoom} from {}, slowest tile {:.2} ms and its names {:.2} ms here",
        output.display(),
        level.zoom,
        slowest.as_secs_f64() * 1e3,
        slowest_names.as_secs_f64() * 1e3
    );
    Ok(())
}

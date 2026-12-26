//! Making a map on the device: tiles of our own from the vector tiles of a
//! PMTiles file, and their name index, both in buffers of fixed size.
//!
//! `cargo xtask maps build` does the same with more care: it joins areas that
//! touch and lines that meet, and leaves out lines beside each other. A PC has
//! the memory for that. Here every shape stays by itself; it is cut to the
//! tile and simplified, and if the tile gets too long ([`MAX_TILE`]), it is
//! made again more coarsely and without what matters least.

use crate::format::{BUFFER, EXTENT, Kind, LatLon, MAX_TILE, MAX_ZOOM, Shape, features, write_varint, zigzag};
use crate::geo::World;
use crate::mvt::{Feature, Layer, layers};
use crate::names::{MAX_NAME, Record, fold};

/// Zooms stored. Those between are drawn from the one below, enlarged.
pub const ZOOMS: [u8; 5] = [6, 9, 11, 13, 15];

/// The deepest zoom drawn from the tiles of a stored one.
pub fn shown(zoom: u8) -> u8 {
    ZOOMS.iter().find(|&&z| z > zoom).map_or(19, |z| z - 1)
}

/// The first stored zoom that holds a kind.
pub fn from_zoom(kind: Kind) -> u8 {
    use Kind::*;
    match kind {
        Motorway | Coast | Sea | Water | Border | City | Lake => 6,
        Primary | Wood | Park | Green | Town | River => 9,
        Secondary | Rail | Village | Peak => 11,
        Street | Track | Path | Stream | Suburb | Station => 13,
        _ => 15,
    }
}

/// The name that a feature needs at a stored zoom; what no label shows only
/// keeps lines apart that could be one.
pub fn name_at<'a>(kind: Kind, zoom: u8, name: &'a str, number: &'a str) -> &'a str {
    use Kind::*;
    let either = |a: &'a str, b: &'a str| if a.is_empty() { b } else { a };
    match kind {
        Border | Coast | Wood | Park | Water | Sea | Building => "",
        Motorway => either(number, name),
        Primary if zoom < 13 => number,
        Primary => either(name, number),
        Secondary if zoom < 13 => "",
        Street | Track | Path | Stream | Service | Rail if zoom < 15 => "",
        _ => name,
    }
}

pub fn cut_name(name: &str) -> &str {
    &name[..name.floor_char_boundary(MAX_NAME)]
}

/// Which part of the source tile the new one shows: the one in column `x`
/// and row `y` of its `2^deeper` × `2^deeper` parts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Part {
    pub deeper: u8,
    pub x: u32,
    pub y: u32,
}

/// A point of the shape that is worked on.
#[derive(Clone, Copy, Debug, Default)]
pub struct Point {
    x: i16,
    y: i16,
    keep: bool,
}

impl Point {
    pub const NONE: Self = Self { x: 0, y: 0, keep: false };
}

/// Memory for [`tile`]. It takes 8 bytes for each point of the longest shape;
/// longer ones lose detail.
pub struct Work<'w> {
    /// One for each feature and each attribute value of the source tile. Of
    /// a tile with more, some features are missing.
    pub list: &'w mut [u32],
    /// At least 16. The time grows with its square, for hostile shapes only;
    /// 4096 are enough.
    pub points: &'w mut [Point],
    /// Asked before each feature: true ends the work at once. A dense tile may
    /// take a small processor long, and somebody may need the memory.
    pub stop: &'w dyn Fn() -> bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Made {
    /// 0 also if it was stopped.
    pub len: usize,
    pub stopped: bool,
    /// Something had to be left out because of a limit.
    pub thinned: bool,
}

/// Zoom 0 to 15.
const MAX_DEEPER: u8 = 15;
/// Shapes reach a little beyond their tile. Farther is damage, and would not
/// fit into the calculations.
const FAR: i32 = 4 * EXTENT;
const LAYERS: usize = 16;
/// Tries, each coarser than the one before.
const TRIES: u8 = 12;
/// In a list entry: 5 bits kind, 4 bits layer, then the place in it.
const PLACE_BITS: u32 = 23;

/// Make the tile of `zoom` that is `part` of `source`, an unpacked vector
/// tile. `out` takes at most [`MAX_TILE`] bytes.
pub fn tile(source: &[u8], zoom: u8, part: Part, work: &mut Work<'_>, out: &mut [u8]) -> Made {
    let mut all: [Option<(Layer<'_>, usize, usize)>; LAYERS] = [None; LAYERS];
    let mut used = 0;
    let mut thinned = false;
    for (slot, layer) in all.iter_mut().zip(layers(source)) {
        let free = work.list.get_mut(used..).unwrap_or_default();
        let n = layer.find_values(free).len();
        *slot = Some((layer, used, used + n));
        used += n;
    }
    let (values, list) = work.list.split_at_mut(used);
    let values = &*values;
    let feature = |entry: u32| {
        let (layer, from, to) = all.get((entry >> PLACE_BITS) as usize & (LAYERS - 1)).copied().flatten()?;
        layer.feature_at(entry & ((1 << PLACE_BITS) - 1), values.get(from..to)?)
    };
    let stopped = Made { stopped: true, ..Made::default() };
    let mut n = 0;
    for (i, slot) in all.iter().enumerate() {
        let Some((layer, ..)) = slot else { continue };
        for place in layer.places() {
            if (work.stop)() {
                return stopped;
            }
            let entry = (i as u32) << PLACE_BITS | place;
            let Some(f) = (place >> PLACE_BITS == 0).then_some(entry).and_then(feature) else { continue };
            if zoom < from_zoom(f.kind).max(f.from.min(ZOOMS[4])) {
                continue;
            }
            let Some(free) = list.get_mut(n) else {
                thinned = true;
                break;
            };
            *free = (f.kind as u32) << (PLACE_BITS + 4) | entry;
            n += 1;
        }
    }
    let list = &mut list[..n];
    // By kind, which is the drawing order; within one as they came.
    list.sort_unstable();
    // Large settlements first, so that their names win.
    let kind = |e: &u32| Kind::from_u8((e >> (PLACE_BITS + 4)) as u8);
    let from = list.partition_point(|e| kind(e) < Some(Kind::City));
    let to = list.partition_point(|e| kind(e) <= Some(Kind::Suburb));
    list[from..to].sort_unstable_by_key(|&e| (kind(&e), core::cmp::Reverse(feature(e).map_or(0, |f| f.people)), e));

    let out = out.split_at_mut_checked(MAX_TILE).map_or_else(|| &mut [][..], |(a, _)| a);
    for level in 0..TRIES {
        let mut w = Writer { out: &mut *out, len: 0, open: None };
        let pen = Pen { zoom, part, level };
        let mut full = false;
        for f in list.iter().filter_map(|&e| feature(e)) {
            if (work.stop)() {
                return stopped;
            }
            full = pen.draw(&f, work.points, &mut w).is_none();
            if full {
                break;
            }
        }
        // Coarser does not help any more: keep what there is.
        if !full || level + 1 == TRIES {
            w.finish();
            return Made { len: w.len, thinned: thinned || full || level > 0, stopped: false };
        }
    }
    Made::default()
}

/// How much a kind matters when a tile is too full, for each pixel of its
/// size; in tenths.
fn weight(kind: Kind) -> u64 {
    use Kind::*;
    match kind {
        Sea | Coast => 1 << 40,
        Motorway => 100_000,
        Border | Primary => 3000,
        Secondary | River | Water => 300,
        Rail => 100,
        Street => 40,
        Track => 20,
        Stream | Building => 15,
        Wood | Park | Path => 10,
        Service => 7,
        k if k <= Lake => 10_000_000,
        Green | Health => 100_000,
        Place | Lodging | Fountain | Toilet => 400,
        _ => 250,
    }
}

/// The tile as it grows. Every method gives `None` when it is full; then it
/// ends with the last whole feature.
struct Writer<'o> {
    out: &'o mut [u8],
    /// Whole features.
    len: usize,
    open: Option<Open>,
}

/// The feature that is being written, behind `Writer::len`.
#[derive(Clone, Copy)]
struct Open {
    kind: Kind,
    name: usize,
    /// Start of its body, for which three bytes of length are kept free.
    body: usize,
    end: usize,
    last: (i32, i32),
}

/// Bytes that a length below [`MAX_TILE`] takes at most.
const LENGTH: usize = 3;

impl Writer<'_> {
    fn put(&mut self, at: &mut usize, b: &[u8]) -> Option<()> {
        let end = *at + b.len();
        self.out.get_mut(*at..end)?.copy_from_slice(b);
        *at = end;
        Some(())
    }

    fn number(&mut self, at: &mut usize, v: u32) -> Option<()> {
        let mut b = [0; 5];
        let n = write_varint(v, &mut b);
        self.put(at, &b[..n])
    }

    /// Begin a feature, or go on with the one before: lines of one kind and
    /// name are one feature. Areas are not, because where two lie on top of
    /// each other there would be a hole.
    fn begin(&mut self, kind: Kind, name: &str, go_on: bool) -> Option<Open> {
        let name = cut_name(name).as_bytes();
        let same = |o: &Open, out: &[u8]| {
            let at = self.len + 2;
            o.kind == kind && out.get(at..at + o.name) == Some(name)
        };
        if let Some(o) = self.open.filter(|o| go_on || (kind.shape() == Shape::Line && same(o, self.out))) {
            return Some(o);
        }
        self.finish();
        let mut at = self.len;
        self.put(&mut at, &[kind as u8, name.len() as u8])?;
        self.put(&mut at, name)?;
        self.put(&mut at, &[0; LENGTH])?;
        Some(Open { kind, name: name.len(), body: at, end: at, last: (0, 0) })
    }

    /// One part with the points that are kept.
    fn part(&mut self, mut o: Open, points: &[Point]) -> Option<()> {
        let mut at = o.end;
        self.number(&mut at, points.iter().filter(|p| p.keep).count() as u32)?;
        for p in points.iter().filter(|p| p.keep) {
            let (x, y) = (i32::from(p.x), i32::from(p.y));
            self.number(&mut at, zigzag(x - o.last.0))?;
            self.number(&mut at, zigzag(y - o.last.1))?;
            o.last = (x, y);
        }
        o.end = at;
        self.open = Some(o);
        Some(())
    }

    /// Write the length of the open feature, and close the gap before its body.
    fn finish(&mut self) {
        let Some(o) = self.open.take() else { return };
        let mut b = [0; 5];
        let n = write_varint((o.end - o.body) as u32, &mut b).min(LENGTH);
        let at = o.body - LENGTH;
        self.out[at..at + n].copy_from_slice(&b[..n]);
        self.out.copy_within(o.body..o.end, at + n);
        self.len = at + n + o.end - o.body;
    }
}

/// One edge of the window to which rings are cut.
#[derive(Clone, Copy)]
struct Edge {
    /// Across x or y, and which side stays.
    y: bool,
    above: bool,
    first: Option<(i64, i64)>,
    last: (i64, i64),
}

const LOW: i64 = -BUFFER as i64;
const HIGH: i64 = (EXTENT + BUFFER) as i64;

impl Edge {
    fn new(y: bool, above: bool) -> Self {
        Self { y, above, first: None, last: (0, 0) }
    }

    fn inside(&self, p: (i64, i64)) -> bool {
        let v = if self.y { p.1 } else { p.0 };
        if self.above { v >= LOW } else { v <= HIGH }
    }

    /// Where the line between two points crosses.
    fn cross(&self, a: (i64, i64), b: (i64, i64)) -> (i64, i64) {
        let at = if self.above { LOW } else { HIGH };
        if self.y {
            (a.0 + (b.0 - a.0) * (at - a.1) / (b.1 - a.1), at)
        } else {
            (at, a.1 + (b.1 - a.1) * (at - a.0) / (b.0 - a.0))
        }
    }
}

/// Sutherland and Hodgman's way to cut a ring, point by point through all
/// edges, so that nothing is stored.
fn feed(edges: &mut [Edge], p: (i64, i64), out: &mut dyn FnMut(i64, i64)) {
    let Some((e, rest)) = edges.split_first_mut() else { return out(p.0, p.1) };
    let inside = e.inside(p);
    if e.first.is_none() {
        e.first = Some(p);
    } else if e.inside(e.last) != inside {
        feed(rest, e.cross(e.last, p), out);
    }
    if inside {
        feed(rest, p, out);
    }
    e.last = p;
}

/// The ring ends: go back to its first point.
fn close(edges: &mut [Edge], out: &mut dyn FnMut(i64, i64)) {
    let Some((e, rest)) = edges.split_first_mut() else { return };
    if let Some(first) = e.first.take()
        && e.inside(e.last) != e.inside(first)
    {
        feed(rest, e.cross(e.last, first), out);
    }
    close(rest, out);
}

/// The part of a line inside the window.
fn cut(a: (i64, i64), b: (i64, i64)) -> Option<((i64, i64), (i64, i64))> {
    let (mut a, mut b) = (a, b);
    for (y, above) in [(false, true), (false, false), (true, true), (true, false)] {
        let e = Edge::new(y, above);
        match (e.inside(a), e.inside(b)) {
            (true, true) => {}
            (false, true) => a = e.cross(a, b),
            (true, false) => b = e.cross(a, b),
            (false, false) => return None,
        }
    }
    Some((a, b))
}

/// Points of a shape after cutting. When there is no more room, every second
/// one goes.
struct Line<'p> {
    points: &'p mut [Point],
    n: usize,
}

impl Line<'_> {
    fn push(&mut self, x: i64, y: i64) {
        let p = Point { x: x as i16, y: y as i16, keep: false };
        if self.n.checked_sub(1).and_then(|i| self.points.get(i)).is_some_and(|q| (q.x, q.y) == (p.x, p.y)) {
            return;
        }
        if self.n == self.points.len() {
            for i in 1..self.n / 2 {
                self.points[i] = self.points[2 * i];
            }
            self.n /= 2;
        }
        if let Some(free) = self.points.get_mut(self.n) {
            *free = p;
            self.n += 1;
        }
    }
}

fn from_to(a: Point, b: Point) -> (i64, i64) {
    (i64::from(b.x) - i64::from(a.x), i64::from(b.y) - i64::from(a.y))
}

/// Ramer, Douglas and Peucker: mark the points between the two ends without
/// which the line would be off by more than `tolerance`. Points from
/// `points.len()` on count from the start again, for rings.
fn simplify(points: &mut [Point], from: usize, to: usize, tolerance: i64) {
    let n = points.len();
    // The longer half waits, so there are never more than its logarithm.
    let mut waiting = [(0, 0); 32];
    let mut depth = 0;
    let (mut a, mut b) = (from, to);
    points[a % n].keep = true;
    points[b % n].keep = true;
    loop {
        let (p, q) = (points[a % n], points[b % n]);
        let d = from_to(p, q);
        let len2 = d.0 * d.0 + d.1 * d.1;
        // Squares of distances, times `len2` where the line has a length.
        let (mut far, mut at) = (tolerance * tolerance * len2.max(1), None);
        for (i, r) in points.iter().enumerate().take(b.min(n)).skip(a + 1) {
            let v = from_to(p, *r);
            let along = v.0 * d.0 + v.1 * d.1;
            let distance = if along <= 0 {
                (v.0 * v.0 + v.1 * v.1) * len2.max(1)
            } else if along >= len2 {
                let w = from_to(q, *r);
                (w.0 * w.0 + w.1 * w.1) * len2
            } else {
                (v.0 * d.1 - v.1 * d.0).pow(2)
            };
            if distance > far {
                (far, at) = (distance, Some(i));
            }
        }
        if let Some(i) = at {
            points[i].keep = true;
            let (short, long) = if i - a < b - i { ((a, i), (i, b)) } else { ((i, b), (a, i)) };
            if let Some(w) = waiting.get_mut(depth) {
                *w = long;
                depth += 1;
            }
            (a, b) = short;
        } else if depth > 0 {
            depth -= 1;
            (a, b) = waiting[depth];
        } else {
            return;
        }
    }
}

/// What is known of an area while its rings come.
#[derive(Default)]
struct Area {
    /// Which way round the rings go that are not holes: the first one's.
    outer: Option<bool>,
    /// The ring that the next holes are in was not left out.
    there: bool,
}

/// Twice the area of a ring; its sign tells which way round it goes.
fn area2(points: &[Point]) -> i64 {
    let next = points.iter().cycle().skip(1);
    let cross = |(a, b): (&Point, &Point)| i64::from(a.x) * i64::from(b.y) - i64::from(b.x) * i64::from(a.y);
    points.iter().zip(next).map(cross).sum()
}

struct Pen {
    zoom: u8,
    part: Part,
    /// 0 is as fine as it gets.
    level: u8,
}

impl Pen {
    /// Units of a tile per pixel where it is shown largest.
    fn unit(&self) -> i64 {
        16 >> (shown(self.zoom) - self.zoom).min(4)
    }

    /// Size in pixels times weight: is it too little for this level?
    fn is_minor(&self, kind: Kind, pixels: u64) -> bool {
        let limit = if self.level == 0 { 0 } else { 5u64 << (2 * self.level) };
        pixels.saturating_mul(weight(kind)) < limit
    }

    fn draw(&self, f: &Feature<'_>, points: &mut [Point], w: &mut Writer<'_>) -> Option<()> {
        let name = name_at(f.kind, self.zoom, f.name, f.number);
        let shift = self.part.deeper.min(MAX_DEEPER);
        let corner = |v: u32| i64::from(v) * i64::from(EXTENT);
        let (left, top) = (corner(self.part.x), corner(self.part.y));
        let near = |v: i32| i64::from(v.clamp(-FAR, FAR));
        let place = |x, y| ((near(x) << shift) - left, (near(y) << shift) - top);
        let mut line = Line { points, n: 0 };
        let mut done = Some(());
        match f.kind.shape() {
            Shape::Point => {
                f.points(|_, x, y| {
                    let (x, y) = place(x, y);
                    // Points in the margin belong to the next tile.
                    let here = |v: i64| (0..i64::from(EXTENT)).contains(&v);
                    if done.is_none() || !here(x) || !here(y) || self.is_minor(f.kind, 10) {
                        return;
                    }
                    let p = Point { x: x as i16, y: y as i16, keep: true };
                    done = w.begin(f.kind, name, false).and_then(|o| w.part(o, &[p]));
                });
            }
            Shape::Line => {
                let mut last = None;
                f.points(|part, x, y| {
                    if done.is_none() {
                        return;
                    }
                    let p = place(x, y);
                    let before = last.replace((part, p)).filter(|l| l.0 == part);
                    let Some((_, before)) = before else {
                        done = self.line(f.kind, name, &mut line, w);
                        return;
                    };
                    let Some((a, b)) = cut(before, p) else { return };
                    // It came in from outside.
                    if a != before {
                        done = self.line(f.kind, name, &mut line, w);
                    }
                    line.push(a.0, a.1);
                    line.push(b.0, b.1);
                });
                done = done.and_then(|()| self.line(f.kind, name, &mut line, w));
            }
            Shape::Area => {
                let fresh = [(false, true), (false, false), (true, true), (true, false)].map(|(y, a)| Edge::new(y, a));
                let mut edges = fresh;
                let (mut ring, mut area) = (None, Area::default());
                f.points(|part, x, y| {
                    if done.is_none() {
                        return;
                    }
                    if ring.replace(part).is_some_and(|r| r != part) {
                        close(&mut edges, &mut |x, y| line.push(x, y));
                        edges = fresh;
                        done = self.ring(f.kind, &mut line, &mut area, w);
                    }
                    feed(&mut edges, place(x, y), &mut |x, y| line.push(x, y));
                });
                if done.is_some() {
                    close(&mut edges, &mut |x, y| line.push(x, y));
                    done = self.ring(f.kind, &mut line, &mut area, w);
                }
            }
        }
        done
    }

    /// Three quarters of a pixel, or a fifth of one at the deepest zoom, which
    /// is enlarged; more with each level.
    fn tolerance(&self) -> i64 {
        let fine = if self.zoom == ZOOMS[4] { 3 } else { (self.unit() * 3 / 4).max(1) };
        fine * (1 + i64::from(self.level.min(5)))
    }

    fn line(&self, kind: Kind, name: &str, line: &mut Line<'_>, w: &mut Writer<'_>) -> Option<()> {
        let n = core::mem::take(&mut line.n);
        let points = &mut line.points[..n];
        if n < 2 {
            return Some(());
        }
        // Within an eighth of the length is good enough here.
        let step = |s: &[Point]| {
            let d = from_to(s[0], s[1]);
            let (a, b) = (d.0.unsigned_abs(), d.1.unsigned_abs());
            a.max(b) + a.min(b) * 3 / 8
        };
        let length: u64 = points.windows(2).map(step).sum();
        if self.is_minor(kind, length / 16) {
            return Some(());
        }
        simplify(points, 0, n - 1, self.tolerance());
        let o = w.begin(kind, name, false)?;
        w.part(o, points)
    }

    fn ring(&self, kind: Kind, line: &mut Line<'_>, state: &mut Area, w: &mut Writer<'_>) -> Option<()> {
        let mut n = core::mem::take(&mut line.n);
        while n > 1 && (line.points[n - 1].x, line.points[n - 1].y) == (line.points[0].x, line.points[0].y) {
            n -= 1;
        }
        let points = &mut line.points[..n];
        let area = area2(points);
        let hole = area != 0 && *state.outer.get_or_insert(area > 0) != (area > 0);
        if hole && !state.there {
            return Some(());
        }
        if !hole {
            state.there = false;
        }
        let area = area.unsigned_abs();
        let unit = self.unit().unsigned_abs();
        let least = if kind == Kind::Building { 128 } else { 512.max(32 * unit * unit) };
        if n < 3 || area < least || self.is_minor(kind, (area / 2).isqrt() / 16) {
            return Some(());
        }
        // Two fixed points: the first one and the one farthest from it.
        let from = points[0];
        let distance = |p: &Point| {
            let d = from_to(from, *p);
            d.0 * d.0 + d.1 * d.1
        };
        let far = points.iter().enumerate().max_by_key(|(_, p)| distance(p)).map_or(0, |(i, _)| i);
        simplify(points, 0, far, self.tolerance());
        simplify(points, far, n, self.tolerance());
        if points.iter().filter(|p| p.keep).count() < 3 {
            return Some(());
        }
        let o = w.begin(kind, "", hole)?;
        state.there = true;
        w.part(o, points)
    }
}

/// The name index of a map in the making. Give it the finished tiles of the
/// deepest zoom, the most important kinds first: when the memory is used up,
/// further names are left out of the search, but stay on the map.
pub struct Names<'n> {
    records: &'n mut [u8],
    used: usize,
    /// Offsets in `records`: one for each word.
    words: &'n mut [u32],
    count: usize,
    /// Offsets of records + 1, by a hash of their name; 0 is free.
    seen: &'n mut [u32],
    taken: usize,
    pub left_out: u32,
    /// How far [`Names::sort_some`] is.
    sorted: usize,
}

impl<'n> Names<'n> {
    /// A name takes about 45 bytes, two words and two of `seen`, which should
    /// not get full.
    pub fn new(records: &'n mut [u8], words: &'n mut [u32], seen: &'n mut [u32]) -> Self {
        seen.fill(0);
        Self { records, used: 0, words, count: 0, seen, taken: 0, left_out: 0, sorted: 0 }
    }

    /// Take the names of the kinds that `want` accepts from tile `x`, `y` of
    /// `zoom`.
    pub fn take(&mut self, tile: &[u8], zoom: u8, x: u32, y: u32, want: impl Fn(Kind) -> bool) {
        for f in features(tile).filter(|f| !f.name.is_empty() && want(f.kind)) {
            // The middle of its first part.
            let (mut n, mut first) = (0, None);
            f.points(|part, _, _| n += usize::from(part == 0));
            let mut i = 0;
            f.points(|_, x, y| {
                if i == n / 2 {
                    first = Some((x, y));
                }
                i += 1;
            });
            let Some((px, py)) = first else { continue };
            let shift = 20u32.saturating_sub(zoom.into());
            let world = |tile: u32, p: i32| {
                let at = (i64::from(tile) * i64::from(EXTENT) + i64::from(p)) << shift;
                at.clamp(0, u32::MAX.into()) as u32
            };
            self.add(f.kind, World { x: world(x, px), y: world(y, py) }.lat_lon(), f.name);
        }
    }

    /// The same street is many features; it is kept once per 2 km or so.
    pub fn add(&mut self, kind: Kind, at: LatLon, name: &str) {
        self.sorted = 0;
        let step = if kind.shape() == Shape::Line { 200_000 } else { 1000 };
        let cell = |at: LatLon| (at.lat / step, at.lon / step);
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut mix = |b: u8| hash = (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        name.bytes().for_each(&mut mix);
        let (a, b) = cell(at);
        a.to_le_bytes().into_iter().chain(b.to_le_bytes()).chain([kind as u8]).for_each(&mut mix);
        let slots = self.seen.len();
        if slots == 0 || self.taken + 1 >= slots {
            self.left_out += 1;
            return;
        }
        let mut slot = (hash ^ hash >> 32) as usize % slots;
        while self.seen[slot] != 0 {
            let known = self.records.get(self.seen[slot] as usize - 1..self.used).and_then(Record::decode);
            if known.is_some_and(|r| r.kind == kind && cell(r.at) == (a, b) && r.name.chars().eq(clean(name))) {
                return;
            }
            slot = (slot + 1) % slots;
        }
        let (used, count) = (self.used, self.count);
        if self.write(kind, at, name).is_some() {
            self.seen[slot] = used as u32 + 1;
            self.taken += 1;
        } else {
            (self.used, self.count) = (used, count);
            self.left_out += 1;
        }
    }

    fn put(&mut self, b: &[u8]) -> Option<()> {
        let end = self.used + b.len();
        self.records.get_mut(self.used..end)?.copy_from_slice(b);
        self.used = end;
        Some(())
    }

    fn write(&mut self, kind: Kind, at: LatLon, name: &str) -> Option<()> {
        let base = self.used;
        let mut done = Some(());
        let mut space = true;
        for c in clean(name) {
            fold(c, |c| {
                let mut b = [0; 4];
                let b = c.encode_utf8(&mut b).as_bytes();
                // No longer than the name itself may be, and one space at a time.
                if done.is_none() || (c == ' ' && space) || self.used - base + b.len() > MAX_NAME {
                    return;
                }
                if space {
                    let word = self.words.get_mut(self.count).map(|w| *w = self.used as u32);
                    self.count += usize::from(word.is_some());
                    done = word;
                }
                space = c == ' ';
                done = done.and_then(|()| self.put(b));
            });
        }
        done?;
        if self.used == base {
            // Nothing to search for; not an error.
            return Some(());
        }
        self.used -= usize::from(space);
        self.put(b"\n")?;
        for c in clean(name) {
            self.put(c.encode_utf8(&mut [0; 4]).as_bytes())?;
        }
        self.put(b"\n")?;
        self.put(&Record { key: "", name: "", at, kind }.tail())
    }

    /// A short piece of the work of [`Names::finish`], which takes seconds for a
    /// large area on a small processor. False if nothing is left to do.
    pub fn sort_some(&mut self) -> bool {
        let records = &self.records[..self.used];
        let words = &mut self.words[..self.count];
        let key = |at: u32| {
            let r = records.get(at as usize..).and_then(Record::decode);
            // Among equal keys the more important kind first: towns before streets.
            r.map(|r| (r.key, r.kind < Kind::City, r.kind, r.name, r.at))
        };
        // Heapsort, which can stop anywhere and needs no more memory: first
        // each parent goes below its larger children, then the largest of all
        // goes to the end, again and again.
        let parents = words.len() / 2;
        for _ in 0..32 {
            let (mut at, len) = if self.sorted < parents {
                (parents - 1 - self.sorted, words.len())
            } else {
                let last = (words.len() + parents).saturating_sub(self.sorted + 1);
                if last == 0 {
                    return false;
                }
                words.swap(0, last);
                (0, last)
            };
            self.sorted += 1;
            let new = key(words[at]);
            loop {
                let left = 2 * at + 1;
                let Some(two) = words[..len].get(left..) else { break };
                let Some(mut large) = two.first().map(|w| key(*w)) else { break };
                let mut child = left;
                if let Some(right) = two.get(1).map(|w| key(*w)).filter(|r| *r > large) {
                    (large, child) = (right, left + 1);
                }
                if new >= large {
                    break;
                }
                words.swap(at, child);
                at = child;
            }
        }
        true
    }

    /// The records, and the offset of each entry of the table in them, in
    /// the order of the table.
    pub fn finish(&mut self) -> (&[u8], &[u32]) {
        while self.sort_some() {}
        (&self.records[..self.used], &self.words[..self.count])
    }
}

/// A name as it is stored.
fn clean(name: &str) -> impl Iterator<Item = char> {
    cut_name(name).chars().filter(|c| !c.is_control())
}

/// Tiles of a zoom that an area touches: first and last column, first and
/// last row. `min` is its south-west corner.
pub fn tiles(zoom: u8, min: LatLon, max: LatLon) -> ((u32, u32), (u32, u32)) {
    let (a, b) = (World::new(min), World::new(max));
    let t = |v: u32| v.checked_shr(32 - u32::from(zoom.min(MAX_ZOOM))).unwrap_or(0);
    ((t(a.x), t(b.x)), (t(b.y), t(a.y)))
}

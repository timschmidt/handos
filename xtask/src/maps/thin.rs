//! From everything that lies in a tile to what is worth drawing.
//!
//! Tiles collect their features in the encoding of the file while the source
//! is read. When a tile is complete, [`finish`] joins areas of one kind,
//! joins streets into long lines, leaves out what would only be drawn over
//! something else, and keeps the tile below [`MAX_TILE`].
use super::cut::simplify_units;
use super::raster::{Mask, Pt, area2};
use hand_map::format::{BUFFER, EXTENT, Kind, MAX_TILE, Shape, features, write_varint, zigzag};
use hand_map::names::MAX_NAME;
use std::collections::HashMap;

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

fn varint(out: &mut Vec<u8>, v: u32) {
    let mut b = [0; 5];
    let n = write_varint(v, &mut b);
    out.extend(&b[..n]);
}

pub fn cut_name(name: &str) -> &str {
    &name[..name.floor_char_boundary(MAX_NAME)]
}

/// Append a feature; false if nothing is left of it after rounding.
pub fn encode(kind: Kind, name: &str, parts: &[Vec<Pt>], out: &mut Vec<u8>) -> bool {
    let least = match kind.shape() {
        Shape::Area => 3,
        Shape::Line => 2,
        Shape::Point => 1,
    };
    let mut body = Vec::new();
    let mut at = (0, 0);
    for part in parts {
        let mut p = part.clone();
        // The second point of a point feature is a size and may be zero.
        if kind.shape() != Shape::Point {
            p.dedup();
        }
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
        return false;
    }
    let name = cut_name(name);
    out.extend([kind as u8, name.len() as u8]);
    out.extend(name.as_bytes());
    varint(out, body.len() as u32);
    out.extend(body);
    true
}

/// Name of a [`Kind::Coast`] line that is no coast but closes the sea where
/// the known area ends. Only used on the way to [`finish`].
pub const OPEN: &str = "?";

/// One line, ring or point of the finished tile.
struct Piece {
    kind: Kind,
    name: String,
    /// More than one part only for areas with holes.
    parts: Vec<Vec<Pt>>,
    /// How much is lost without it; the lowest go first when a tile is full.
    worth: f64,
}

fn length(p: &[Pt]) -> f64 {
    p.windows(2).map(|s| f64::from(s[1].0 - s[0].0).hypot(f64::from(s[1].1 - s[0].1))).sum()
}

/// Weight of a kind when a tile is too full, for each pixel of its size.
fn weight(kind: Kind) -> f64 {
    use Kind::*;
    match kind {
        Sea | Coast => 1e9,
        Motorway => 1e4,
        Border | Primary => 300.0,
        Secondary | River | Water => 30.0,
        Rail => 10.0,
        Street => 4.0,
        Track => 2.0,
        Stream | Building => 1.5,
        Wood | Park | Path => 1.0,
        Service => 0.7,
        k if k <= Lake => 1e6,
        Green | Health => 1e4,
        Place | Lodging | Fountain | Toilet => 40.0,
        _ => 25.0,
    }
}

/// Join lines that meet at their ends. Where more than two meet, the
/// straightest pair goes on as one line.
fn join(lines: Vec<Vec<Pt>>) -> Vec<Vec<Pt>> {
    // An end is a line and a side, 0 for its start.
    let mut nodes: HashMap<Pt, Vec<(usize, usize)>> = HashMap::new();
    for (i, l) in lines.iter().enumerate() {
        nodes.entry(l[0]).or_default().push((i, 0));
        nodes.entry(l[l.len() - 1]).or_default().push((i, 1));
    }
    let out_of = |(i, side): (usize, usize)| {
        let l = &lines[i];
        let (a, b) = if side == 0 { (l[0], l[1]) } else { (l[l.len() - 1], l[l.len() - 2]) };
        let d = (f64::from(b.0 - a.0), f64::from(b.1 - a.1));
        let n = d.0.hypot(d.1).max(1e-9);
        (d.0 / n, d.1 / n)
    };
    let mut link = vec![[None; 2]; lines.len()];
    for ends in nodes.values() {
        let mut pairs = Vec::new();
        for (n, &a) in ends.iter().enumerate() {
            for &b in &ends[n + 1..] {
                let (u, v) = (out_of(a), out_of(b));
                pairs.push((u.0 * v.0 + u.1 * v.1, a, b));
            }
        }
        // Equal angles in an order that does not depend on the hash map.
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
        for (bend, a, b) in pairs {
            // Two that meet are one line at any angle.
            if link[a.0][a.1].is_none() && link[b.0][b.1].is_none() && (ends.len() == 2 || bend < -0.5) {
                (link[a.0][a.1], link[b.0][b.1]) = (Some(b), Some(a));
            }
        }
    }
    let mut used = vec![false; lines.len()];
    let mut out = Vec::new();
    // From free ends first; what is left are loops.
    for free in [true, false] {
        for i in 0..lines.len() {
            for side in 0..2 {
                if used[i] || (free && link[i][side].is_some()) {
                    continue;
                }
                let mut line: Vec<Pt> = Vec::new();
                let mut at = Some((i, side));
                while let Some((i, side)) = at {
                    if std::mem::replace(&mut used[i], true) {
                        break;
                    }
                    let skip = usize::from(!line.is_empty());
                    if side == 0 {
                        line.extend(lines[i].iter().skip(skip));
                    } else {
                        line.extend(lines[i].iter().rev().skip(skip));
                    }
                    at = link[i][1 - side];
                }
                out.push(line);
            }
        }
    }
    out
}

/// Cells along a line, one for each step of a cell's size, with the index of
/// the segment and the position in it.
fn walk(line: &[Pt], cell: i32) -> Vec<(i32, i32, usize, f64)> {
    let mut out = Vec::new();
    let mut left = 0.0;
    for (i, s) in line.windows(2).enumerate() {
        let d = (f64::from(s[1].0 - s[0].0), f64::from(s[1].1 - s[0].1));
        let n = d.0.hypot(d.1);
        while left < n {
            let t = left / n;
            let (x, y) = (f64::from(s[0].0) + t * d.0, f64::from(s[0].1) + t * d.1);
            let c = |v: f64| ((v + f64::from(BUFFER)) / f64::from(cell)).floor() as i32;
            out.push((c(x), c(y), i, t));
            left += f64::from(cell);
        }
        left -= n;
    }
    out
}

/// Take out of `line` what runs along lines drawn before, closer than would
/// leave white between them; `r` is that distance in cells. What stays is
/// entered into `drawn`.
fn uncovered(line: &[Pt], r: i32, drawn: &mut Mask, own: &mut Mask) -> Vec<Vec<Pt>> {
    // Crossings and corners are shorter than this.
    let limit = (3 * r + 6) as usize;
    let steps = walk(line, drawn.cell);
    let mut covered: Vec<bool> = Vec::with_capacity(steps.len());
    for (n, &(x, y, ..)) in steps.iter().enumerate() {
        // The line itself counts too where it comes back beside itself.
        if let Some(&(x, y, ..)) = n.checked_sub(limit).and_then(|n| steps.get(n)) {
            own.stamp(x, y, r, true);
        }
        covered.push(drawn.get(x, y) || own.get(x, y));
    }
    steps.iter().for_each(|&(x, y, ..)| own.stamp(x, y, r, false));

    // Runs to keep, as ranges of steps.
    let mut runs: Vec<(usize, usize)> = Vec::new();
    if !covered.iter().all(|&c| c) {
        let mut n = 0;
        let mut from = 0;
        while n < covered.len() {
            let end = covered[n..].iter().position(|&c| c != covered[n]).map_or(covered.len(), |k| n + k);
            if covered[n] && end - n > limit {
                if n > from {
                    runs.push((from, n));
                }
                from = end;
            }
            n = end;
        }
        if from < covered.len() {
            runs.push((from, covered.len()));
        }
    }
    let mut out = Vec::new();
    for (a, b) in runs {
        let whole = a == 0 && b == steps.len();
        if !whole && b - a < 5 {
            continue;
        }
        // Reach into the covered part, so that the ends meet it.
        let reach = r as usize + 1;
        let (a, b) = (a.saturating_sub(reach), (b + reach).min(steps.len()));
        let point = |s: (i32, i32, usize, f64)| {
            let (p, q) = (line[s.2], line[s.2 + 1]);
            let f = |p: i32, q: i32| (f64::from(p) + s.3 * f64::from(q - p)).round() as i32;
            (f(p.0, q.0), f(p.1, q.1))
        };
        let first = steps[a];
        let mut piece = vec![if a == 0 { line[0] } else { point(first) }];
        if b == steps.len() {
            piece.extend(&line[first.2 + 1..]);
        } else {
            let last = steps[b - 1];
            piece.extend(&line[first.2 + 1..=last.2]);
            piece.push(point(last));
        }
        piece.dedup();
        if piece.len() > 1 {
            out.push(piece);
        }
        steps[a..b].iter().for_each(|&(x, y, ..)| drawn.stamp(x, y, r, true));
    }
    out
}

/// Distance in cells below which two lines of a kind leave no white between
/// them, at the deepest zoom a tile is shown.
fn reach(kind: Kind, zoom: u8) -> i32 {
    match kind {
        Kind::Motorway if zoom == 13 => 4,
        Kind::Primary | Kind::Secondary if zoom == 13 => 3,
        _ => 2,
    }
}

/// Lines that may hide each other.
fn group(kind: Kind) -> u8 {
    match kind {
        Kind::Rail => 1,
        Kind::River | Kind::Stream => 2,
        Kind::Border => 3,
        Kind::Coast => 4,
        _ => 0,
    }
}

type Lines = HashMap<(Kind, String), Vec<Vec<Pt>>>;

fn thin_lines(zoom: u8, lines: Lines, water: Option<&Mask>, out: &mut Vec<Piece>) {
    let units_per_pixel = 16 >> (shown(zoom) - zoom);
    let deepest = zoom == ZOOMS[4];
    let mut joined: Vec<(Kind, String, Vec<Pt>)> =
        lines.into_iter().flat_map(|((k, n), l)| join(l).into_iter().map(move |l| (k, n.clone(), l))).collect();
    // Important kinds first, and of one kind the longest.
    joined.sort_by(|a, b| {
        (b.0.cmp(&a.0))
            .then_with(|| length(&b.2).total_cmp(&length(&a.2)))
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    let mut masks: HashMap<u8, Mask> = HashMap::new();
    let mut own = Mask::new(if deepest { 32 } else { units_per_pixel });
    for (kind, name, line) in joined {
        let pieces = if deepest || kind == Kind::Coast {
            vec![line]
        } else {
            let mask = masks.entry(group(kind)).or_insert_with(|| match water {
                // Water hides the rivers in it.
                Some(w) if group(kind) == 2 && w.cell == units_per_pixel => w.clone(),
                _ => Mask::new(units_per_pixel),
            });
            uncovered(&line, reach(kind, zoom), mask, &mut own)
        };
        for p in pieces {
            // Three quarters of a pixel where the tile is shown largest; the
            // deepest level is enlarged up to 16 times and keeps a fifth of
            // its own pixel.
            let tolerance = if deepest { 3.0 } else { f64::from(units_per_pixel) * 0.75 };
            let p = simplify_units(&p, tolerance, false);
            let size = length(&p);
            if p.len() < 2 || (kind <= Kind::Street && size < f64::from(units_per_pixel) * 3.0) {
                continue;
            }
            out.push(Piece { kind, name: name.clone(), parts: vec![p], worth: size / 16.0 * weight(kind) });
        }
    }
}

/// Rings of a mask, without specks and pinholes of less than `least` cells.
fn rings(mask: &Mask, least: i64, tolerance: f64) -> Vec<Vec<Pt>> {
    let least = 2 * least * i64::from(mask.cell * mask.cell);
    let mut rings = mask.outlines();
    rings.retain(|r| area2(r).abs() >= least);
    rings.iter().map(|r| simplify_units(r, tolerance, true)).filter(|r| r.len() > 2).collect()
}

fn size_of(rings: &[Vec<Pt>]) -> f64 {
    (rings.iter().map(|r| area2(r).abs()).max().unwrap_or(0) as f64 / 2.0).sqrt()
}

/// Areas that may touch and overlap become one, whose rings are pieces of
/// their own only if they are not holes; so it stays whole.
fn union(kind: Kind, cell: i32, areas: &[Vec<Vec<Pt>>], least: i64, out: &mut Vec<Piece>) -> Mask {
    let mut mask = Mask::new(cell);
    areas.iter().for_each(|a| mask.add(&Mask::filled(cell, a)));
    let mut parts = rings(&mask, least, f64::from(cell) * 0.9);
    // A hole runs against the clock; it stays with the ring before it that
    // holds it. Rings come sorted by their top, so that one is already known.
    let mut outer: Vec<Piece> = Vec::new();
    parts.sort_by_key(|r| area2(r) < 0);
    for r in parts {
        if area2(&r) > 0 {
            outer.push(Piece { kind, name: String::new(), parts: vec![r], worth: 0.0 });
            continue;
        }
        let holds = |p: &Piece| {
            let (ring, q) = (&p.parts[0], r[0]);
            let hit = ring.iter().zip(ring.iter().cycle().skip(1)).filter(|(a, b)| {
                (a.1 <= q.1) != (b.1 <= q.1)
                    && f64::from(a.0) + f64::from(q.1 - a.1) * f64::from(b.0 - a.0) / f64::from(b.1 - a.1)
                        <= f64::from(q.0)
            });
            hit.count() % 2 == 1
        };
        // The smallest that holds it. Simplifying can push a hole out of its
        // ring by a pixel; then it was not worth keeping.
        if let Some(p) = outer.iter_mut().filter(|p| holds(p)).min_by_key(|p| area2(&p.parts[0])) {
            p.parts.push(r);
        }
    }
    for p in &mut outer {
        p.worth = size_of(&p.parts[..1]) / 16.0 * weight(kind);
    }
    out.append(&mut outer);
    mask
}

fn bounds(rings: &[Vec<Pt>]) -> (i32, i32, i32, i32) {
    let all = || rings.iter().flatten();
    let f = |get: fn(&Pt) -> i32| (all().map(get).min().unwrap_or(0), all().map(get).max().unwrap_or(0));
    let ((x0, x1), (y0, y1)) = (f(|p| p.0), f(|p| p.1));
    (x0, y0, x1, y1)
}

/// The finished tile, and how many pieces were left out to keep its size.
pub fn finish(zoom: u8, raw: &[u8]) -> (Vec<u8>, usize) {
    let deepest = zoom == ZOOMS[4];
    let units_per_pixel = 16 >> (shown(zoom) - zoom).min(4);
    let (mut lines, mut coast, mut open) = (Lines::new(), Vec::new(), false);
    let (mut green, mut sea, mut water, mut out) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut points: Vec<(Kind, String, Vec<Pt>)> = Vec::new();
    for f in features(raw) {
        let mut parts: Vec<Vec<Pt>> = Vec::new();
        let mut last = usize::MAX;
        f.points(|n, x, y| {
            if n != last {
                parts.push(Vec::new());
                last = n;
            }
            parts.last_mut().expect("just pushed").push((x, y));
        });
        match (f.kind, f.kind.shape()) {
            (Kind::Coast, _) if f.name == OPEN => open = true,
            (Kind::Coast, _) => coast.extend(parts),
            (Kind::Sea, _) => sea.push(parts),
            (Kind::Water, _) => water.push(parts),
            (Kind::Wood | Kind::Park, _) if !deepest => green.push(parts),
            (_, Shape::Area) => {
                let least = if f.kind == Kind::Building { 128.0 } else { 512.0 };
                let parts: Vec<_> = parts
                    .iter()
                    .map(|r| simplify_units(r, 3.0, true))
                    .filter(|r| area2(r).abs() as f64 > least)
                    .collect();
                let worth = size_of(&parts) / 16.0 * weight(f.kind);
                if !parts.is_empty() {
                    out.push(Piece { kind: f.kind, name: String::new(), parts, worth });
                }
            }
            (_, Shape::Line) => lines.entry((f.kind, f.name.to_owned())).or_default().append(&mut parts),
            (_, Shape::Point) => points.extend(parts.into_iter().map(|p| (f.kind, f.name.to_owned(), p))),
        }
    }

    // Wood and park look the same, so where detail does not count they are one.
    if !green.is_empty() {
        union(Kind::Wood, 8, &green, 40, &mut out);
    }
    let mut water_mask = None;
    if open {
        // The sea ends here without a coast: fill it without an outline.
        for parts in sea.drain(..) {
            let tolerance = f64::from(units_per_pixel.min(4)) * 0.75;
            let parts: Vec<_> =
                parts.iter().map(|r| simplify_units(r, tolerance, true)).filter(|r| r.len() > 2).collect();
            out.push(Piece { kind: Kind::Sea, name: String::new(), parts, worth: 1e12 });
        }
        lines.insert((Kind::Coast, String::new()), coast);
    }
    // Sea, harbours and the pieces of a river are one water.
    water.append(&mut sea);
    let whole = (-BUFFER, -BUFFER, EXTENT + BUFFER, EXTENT + BUFFER);
    let covers = |r: &Vec<Vec<Pt>>| {
        r.len() == 1 && bounds(r) == whole && area2(&r[0]).abs() >= 2 * i64::from(EXTENT + 2 * BUFFER).pow(2)
    };
    if let Some(all) = water.iter().find(|w| covers(w)) {
        out.push(Piece { kind: Kind::Water, name: String::new(), parts: all.clone(), worth: 1e12 });
        water_mask = (!deepest).then(|| Mask::filled(units_per_pixel, all));
    } else if !water.is_empty() {
        let boxes: Vec<_> = water.iter().map(|w| bounds(w)).collect();
        let near =
            |a: &(i32, i32, i32, i32), b: &(i32, i32, i32, i32)| a.0 <= b.2 && b.0 <= a.2 && a.1 <= b.3 && b.1 <= a.3;
        let touch = |i: usize| boxes.iter().enumerate().any(|(j, b)| j != i && near(&boxes[i], b));
        if deepest {
            // What stands alone keeps its exact shape.
            let (together, alone): (Vec<_>, Vec<_>) = water.iter().enumerate().partition(|(i, _)| touch(*i));
            for (_, w) in alone {
                let parts: Vec<_> =
                    w.iter().map(|r| simplify_units(r, 3.0, true)).filter(|r| area2(r).abs() > 256).collect();
                let worth = size_of(&parts) / 16.0 * weight(Kind::Water);
                out.push(Piece { kind: Kind::Water, name: String::new(), parts, worth });
            }
            let together: Vec<_> = together.into_iter().map(|(_, w)| w.clone()).collect();
            if !together.is_empty() {
                union(Kind::Water, 2, &together, 40, &mut out);
            }
        } else {
            let mask = union(Kind::Water, units_per_pixel.min(4), &water, 16, &mut out);
            water_mask = Some(if mask.cell == units_per_pixel {
                mask
            } else {
                let mut coarse = Mask::new(units_per_pixel);
                water.iter().for_each(|w| coarse.add(&Mask::filled(units_per_pixel, w)));
                coarse
            });
        }
    }
    thin_lines(zoom, lines, water_mask.as_ref(), &mut out);

    // Large places first; the count of people is only for this order.
    let settlement = |k: Kind| (Kind::City..=Kind::Suburb).contains(&k);
    points.sort_by_key(|(kind, name, p)| {
        let size = p.get(1).map_or(0, |s| (s.0 - p[0].0).max(0));
        (*kind, std::cmp::Reverse(size), name.is_empty(), p[0].1, p[0].0, name.clone())
    });
    for (kind, name, mut p) in points {
        if settlement(kind) || !matches!(kind, Kind::Lake | Kind::Green) {
            p.truncate(1);
        }
        out.push(Piece { kind, name, parts: vec![p], worth: weight(kind) * 10.0 });
    }
    assemble(zoom, out)
}

/// Order the pieces, join those of one kind and name into features, and leave
/// out the least worthy until the tile fits.
fn assemble(zoom: u8, mut pieces: Vec<Piece>) -> (Vec<u8>, usize) {
    let all = pieces.len();
    pieces.retain(|p| p.parts.iter().any(|p| !p.is_empty()));
    loop {
        let bytes = write(zoom, &pieces);
        if bytes.len() <= MAX_TILE {
            return (bytes, all - pieces.len());
        }
        // Points take 2 to 4 bytes; leave out a little less than is needed
        // and look again.
        let mut over = (bytes.len() - MAX_TILE) as f64 + 64.0;
        let mut order: Vec<usize> = (0..pieces.len()).collect();
        order.sort_by(|&a, &b| pieces[a].worth.total_cmp(&pieces[b].worth));
        let mut drop = vec![false; pieces.len()];
        for i in order {
            if over <= 0.0 {
                break;
            }
            drop[i] = true;
            over -=
                pieces[i].parts.iter().map(|p| 1.0 + 3.0 * p.len() as f64).sum::<f64>() + pieces[i].name.len() as f64;
        }
        let mut i = 0;
        pieces.retain(|_| {
            i += 1;
            !drop[i - 1]
        });
    }
}

/// Position along a curve that keeps neighbours together.
fn morton(p: Pt) -> u32 {
    let spread = |v: i32| (0..13).fold(0u32, |a, b| a | ((v + BUFFER).clamp(0, 8191) as u32 >> b & 1) << (2 * b));
    spread(p.0) | spread(p.1) << 1
}

fn write(zoom: u8, pieces: &[Piece]) -> Vec<u8> {
    // Points stay in their order of importance.
    let mut order: Vec<&Piece> = pieces.iter().collect();
    order.sort_by_key(|p| {
        let point = p.kind.shape() == Shape::Point;
        (p.kind, if point { "" } else { &p.name }, if point { 0 } else { morton(p.parts[0][0]) })
    });
    let mut out = Vec::new();
    let mut n = 0;
    while n < order.len() {
        let p = order[n];
        let same = order[n..].iter().take_while(|q| q.kind == p.kind && q.name == p.name).count();
        let run = &order[n..n + same];
        n += same;
        match p.kind.shape() {
            Shape::Point => {
                for p in run {
                    encode(p.kind, &p.name, &p.parts, &mut out);
                }
            }
            Shape::Line => {
                let parts: Vec<_> = run.iter().flat_map(|p| p.parts.iter().cloned()).collect();
                encode(p.kind, &p.name, &parts, &mut out);
            }
            Shape::Area => {
                // Areas are filled even-odd: two that overlap must not be in
                // one feature. Unions never do.
                let united = p.kind == Kind::Water || zoom != ZOOMS[4];
                let (mut together, mut used) = (Vec::new(), (!united).then(|| Mask::new(8)));
                for p in run {
                    let apart = used.as_mut().is_none_or(|used| {
                        let mask = Mask::filled(8, &p.parts);
                        let apart = used.common(&mask) == 0;
                        used.add(&mask);
                        apart
                    });
                    if apart && p.kind != Kind::Sea {
                        together.extend(p.parts.iter().cloned());
                    } else {
                        encode(p.kind, "", &p.parts, &mut out);
                    }
                }
                encode(p.kind, "", &together, &mut out);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_join_at_ends_and_go_straight_over_crossings() {
        // A cross of four arms, given in any direction.
        let arms = vec![
            vec![(0, 0), (100, 0)],
            vec![(200, 5), (100, 0)],
            vec![(100, 0), (100, 100)],
            vec![(100, -100), (100, 0)],
        ];
        let mut out = join(arms);
        out.iter_mut().for_each(|l| {
            if l[0] > l[2] {
                l.reverse();
            }
        });
        out.sort();
        assert_eq!(out, [vec![(0, 0), (100, 0), (200, 5)], vec![(100, -100), (100, 0), (100, 100)]]);
        // Two halves of a loop, and one that is closed already.
        let halves = vec![vec![(0, 0), (9, 0), (9, 9)], vec![(0, 0), (0, 9), (9, 9)]];
        let out = join(halves);
        assert!(out.len() == 1 && out[0].len() == 5 && out[0][0] == out[0][4], "{out:?}");
        let closed = vec![(0, 0), (9, 0), (9, 9), (0, 0)];
        assert_eq!(join(vec![closed.clone()]), [closed]);
    }

    #[test]
    fn a_line_along_another_goes() {
        let (mut drawn, mut own) = (Mask::new(8), Mask::new(8));
        let first = [(0, 1000), (4000, 1000)];
        assert_eq!(uncovered(&first, 2, &mut drawn, &mut own), [first.to_vec()]);
        // Beside it all the way; then turning off in the middle.
        assert!(uncovered(&[(0, 1012), (4000, 1012)], 2, &mut drawn, &mut own).is_empty());
        let off = uncovered(&[(0, 1010), (2000, 1010), (2000, 3000)], 2, &mut drawn, &mut own);
        assert_eq!(off.len(), 1);
        assert_eq!(off[0].last(), Some(&(2000, 3000)));
        assert!(off[0][0].1 < 1040, "it still reaches the first line: {off:?}");
        // One that only crosses stays whole.
        let cross = [(1000, 0), (1000, 2000)];
        assert_eq!(uncovered(&cross, 2, &mut drawn, &mut own), [cross.to_vec()]);
    }

    fn square(x: i32, y: i32, side: i32) -> Vec<Pt> {
        vec![(x, y), (x + side, y), (x + side, y + side), (x, y + side)]
    }

    #[test]
    fn touching_areas_become_one_and_keep_their_holes() {
        let mut raw = Vec::new();
        encode(Kind::Wood, "", &[square(0, 0, 1024), square(256, 256, 256)], &mut raw);
        encode(Kind::Park, "", &[square(1024, 0, 1024)], &mut raw);
        encode(Kind::Wood, "", &[square(3000, 3000, 512)], &mut raw);
        // Nothing but a speck.
        encode(Kind::Wood, "", &[square(3000, 100, 9)], &mut raw);
        let (tile, dropped) = finish(13, &raw);
        assert_eq!(dropped, 0);
        let mut area = 0;
        let mut rings: HashMap<usize, Vec<Pt>> = HashMap::new();
        for (n, f) in features(&tile).enumerate() {
            assert_eq!(f.kind, Kind::Wood);
            f.points(|part, x, y| rings.entry(n * 100 + part).or_default().push((x, y)));
        }
        rings.values().for_each(|r| area += area2(r) / 2);
        assert_eq!(rings.len(), 3);
        let right = 2 * 1024 * 1024 - 256 * 256 + 512 * 512;
        assert!((area - right).abs() < right / 50, "{area} {right}");
    }

    #[test]
    fn worthless_pieces_go_first() {
        let mut raw = Vec::new();
        let mut s = 1u32;
        let mut next = |n: u32| {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((s >> 8) % n) as i32
        };
        for _ in 0..12_000 {
            encode(Kind::Building, "", &[square(next(4000), next(4000), 16 + next(60))], &mut raw);
        }
        encode(Kind::Building, "", &[square(1000, 1000, 900)], &mut raw);
        encode(Kind::Primary, "Main Street", &[vec![(0, 0), (4000, 4000)]], &mut raw);
        let (tile, dropped) = finish(15, &raw);
        assert!(tile.len() <= MAX_TILE && tile.len() > MAX_TILE - 2048, "{}", tile.len());
        assert!(dropped > 100);
        assert!(features(&tile).any(|f| f.name == "Main Street"));
        let mut large = false;
        for f in features(&tile) {
            let mut last = (0, 0);
            f.points(|_, x, y| {
                large |= f.kind == Kind::Building && (x - last.0).abs() == 900;
                last = (x, y);
            });
        }
        assert!(large);
        // The same input gives the same file.
        assert_eq!(finish(15, &raw).0, tile);
    }
}

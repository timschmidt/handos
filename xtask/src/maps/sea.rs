//! The sea. OpenStreetMap has no sea areas, only coastlines: ways with land
//! on their left. This turns the coastlines of an extract into areas.
//!
//! An extract is cut along some border, so its coastlines end somewhere
//! there. Each loose end is first joined to a near loose end (a missing way),
//! or else led out of the map's rectangle over ground that shows no land.
//! Then all stretches are closed along the edge of the rectangle, sea on the
//! right. Rings that contradict what surrounds them are left out, so one
//! wrong way in the data cannot flood a country.
use super::cut::{P, clip_line};
use std::collections::HashMap;

#[derive(Default)]
pub struct Sea {
    /// Rings, even-odd: sea with islands as holes. Outside of the rectangle
    /// nothing is claimed.
    pub rings: Vec<Vec<P>>,
    /// Edges of `rings` that are no coast: the lines that lead out, and the
    /// rectangle where the sea touches it.
    pub open: Vec<Vec<P>>,
    /// Loose ends that were led out, and stretches that had to be left out.
    pub led_out: usize,
    pub left_out: Vec<P>,
}

/// Where there is land for certain: cells with roads or buildings.
pub struct Land {
    pub cell: f64,
    pub cells: std::collections::HashSet<(i32, i32)>,
}

impl Land {
    pub fn key(cell: f64, p: P) -> (i32, i32) {
        ((p.0 / cell).floor() as i32, (p.1 / cell).floor() as i32)
    }

    fn has(&self, p: P) -> bool {
        self.cells.contains(&Self::key(self.cell, p))
    }
}

fn sub(a: P, b: P) -> P {
    (a.0 - b.0, a.1 - b.1)
}
fn cross(a: P, b: P) -> f64 {
    a.0 * b.1 - a.1 * b.0
}
fn dist(a: P, b: P) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

fn length(p: &[P]) -> f64 {
    p.windows(2).map(|s| dist(s[0], s[1])).sum()
}

/// Positive if the ring runs clockwise on the screen (y grows downwards):
/// then its inside is on the right, so a coastline like that encloses sea.
fn area2(ring: &[P]) -> f64 {
    let o = ring[0];
    ring.windows(2).map(|s| cross(sub(s[0], o), sub(s[1], o))).sum()
}

/// Join coastlines where one ends and the next begins. A way drawn against
/// the rule stays apart, since turning it would only guess.
fn chains(ways: &[Vec<P>]) -> Vec<Vec<P>> {
    let key = |p: P| (p.0.to_bits(), p.1.to_bits());
    let mut from: HashMap<_, Vec<usize>> = HashMap::new();
    let mut ends = std::collections::HashSet::new();
    for (i, w) in ways.iter().enumerate().filter(|w| w.1.len() > 1) {
        from.entry(key(w[0])).or_default().push(i);
        ends.insert(key(w[w.len() - 1]));
    }
    let mut used = vec![false; ways.len()];
    let mut out = Vec::new();
    // Begin at loose starts, then take what is left: closed rings.
    for loose in [true, false] {
        for i in 0..ways.len() {
            if used[i] || ways[i].len() < 2 || (loose && ends.contains(&key(ways[i][0]))) {
                continue;
            }
            used[i] = true;
            let mut chain = ways[i].clone();
            while chain[0] != chain[chain.len() - 1] {
                let next = from.get(&key(chain[chain.len() - 1])).and_then(|v| v.iter().find(|&&j| !used[j]));
                let Some(&j) = next else { break };
                used[j] = true;
                chain.extend(&ways[j][1..]);
            }
            out.push(chain);
        }
    }
    out
}

/// All coast segments in a grid, for crossing tests.
struct Grid {
    cell: f64,
    cells: HashMap<(i32, i32), Vec<(P, P)>>,
}

impl Grid {
    fn new(chains: &[Vec<P>], cell: f64) -> Self {
        let mut g = Self { cell, cells: HashMap::new() };
        for s in chains.iter().flat_map(|c| c.windows(2)) {
            let (a, b) = (Land::key(cell, s[0]), Land::key(cell, s[1]));
            for x in a.0.min(b.0)..=a.0.max(b.0) {
                for y in a.1.min(b.1)..=a.1.max(b.1) {
                    g.cells.entry((x, y)).or_default().push((s[0], s[1]));
                }
            }
        }
        g
    }

    /// How often `a b` crosses the coast, not counting where it begins and ends.
    fn crossings(&self, a: P, b: P) -> usize {
        let steps = (dist(a, b) / self.cell * 2.0).ceil().max(1.0) as i32;
        let mut seen = std::collections::HashSet::new();
        for i in 0..=steps {
            let t = f64::from(i) / f64::from(steps);
            let c = Land::key(self.cell, (a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1)));
            for (p, q) in self.cells.get(&c).into_iter().flatten() {
                let d = sub(b, a);
                let (u, v) = (cross(d, sub(*p, a)), cross(d, sub(*q, a)));
                let e = sub(*q, *p);
                let (r, s) = (cross(e, sub(a, *p)), cross(e, sub(b, *p)));
                if ![*p, *q].iter().any(|e| *e == a || *e == b) && (u > 0.0) != (v > 0.0) && (r > 0.0) != (s > 0.0) {
                    seen.insert((p.0.to_bits(), p.1.to_bits()));
                }
            }
        }
        seen.len()
    }
}

/// Lead a loose end out of the rectangle: of many directions, the one that
/// crosses no coast, then little land, then turns least and is short.
fn lead_out(at: P, heading: P, min: P, max: P, coast: &Grid, land: &Land) -> P {
    let size = dist(min, max);
    let ahead = heading.1.atan2(heading.0);
    let mut best = (f64::MAX, at);
    for i in 0..96 {
        let angle = f64::from(i) * std::f64::consts::TAU / 96.0;
        let d = (angle.cos(), angle.sin());
        // Distance to the rectangle's edge, and a little beyond it.
        let t = |d: f64, at: f64, lo: f64, hi: f64| match d {
            d if d > 1e-9 => (hi - at) / d,
            d if d < -1e-9 => (lo - at) / d,
            _ => f64::MAX,
        };
        let far = t(d.0, at.0, min.0, max.0).min(t(d.1, at.1, min.1, max.1));
        let to = |l: f64| (at.0 + d.0 * l, at.1 + d.1 * l);
        let steps = (far / land.cell).ceil() as i32;
        let hits = (1..steps).filter(|&s| land.has(to(f64::from(s) * land.cell))).count() as f64;
        let turn = (angle - ahead).cos();
        let cost = 1000.0 * coast.crossings(at, to(far)) as f64
            + 20.0 * hits / f64::from(steps.max(1))
            + 2.0 * hits.min(10.0)
            + 2.0 * (1.0 - turn)
            + 4.0 * far / size;
        if cost < best.0 {
            best = (cost, to(far + size * 1e-3));
        }
    }
    best.1
}

/// Position along the edge of the rectangle, clockwise on the screen from the
/// north-west corner, 0 to 4.
fn along(p: P, min: P, max: P) -> f64 {
    let (x, y) = ((p.0 - min.0) / (max.0 - min.0), (p.1 - min.1) / (max.1 - min.1));
    let d = [y, 1.0 - x, 1.0 - y, x].map(f64::abs);
    let side = (0..4).min_by(|&a, &b| d[a].total_cmp(&d[b])).unwrap_or(0);
    side as f64 + [x, y, 1.0 - x, 1.0 - y][side].clamp(0.0, 1.0 - 1e-15)
}

fn corner(i: usize, min: P, max: P) -> P {
    [min, (max.0, min.1), max, (min.0, max.1)][i % 4]
}

/// The way from `a` clockwise along the edge to `b`, both included.
fn edge(a: (f64, P), b: (f64, P), min: P, max: P) -> Vec<P> {
    let end = if b.0 >= a.0 { b.0 } else { b.0 + 4.0 };
    let mut out = vec![a.1];
    let mut c = a.0.floor() + 1.0;
    while c < end {
        out.push(corner(c as usize, min, max));
        c += 1.0;
    }
    out.push(b.1);
    out
}

/// Even-odd test against many rings, by rows.
struct Rows {
    min: f64,
    step: f64,
    rows: Vec<Vec<(P, P)>>,
}

impl Rows {
    fn new(min: f64, max: f64) -> Self {
        const N: usize = 4096;
        Self { min, step: (max - min) / N as f64, rows: vec![Vec::new(); N] }
    }
    fn row(&self, y: f64) -> usize {
        (((y - self.min) / self.step).max(0.0) as usize).min(self.rows.len() - 1)
    }
    fn add(&mut self, ring: &[P]) {
        for s in ring.windows(2) {
            for r in self.row(s[0].1.min(s[1].1))..=self.row(s[0].1.max(s[1].1)) {
                self.rows[r].push((s[0], s[1]));
            }
        }
    }
    fn inside(&self, p: P) -> bool {
        let crossed = self.rows[self.row(p.1)]
            .iter()
            .filter(|(a, b)| (a.1 <= p.1) != (b.1 <= p.1) && a.0 + (p.1 - a.1) * (b.0 - a.0) / (b.1 - a.1) <= p.0);
        crossed.count() % 2 == 1
    }
}

/// `ways` are coastlines in units where y grows downwards; the rectangle is
/// `min` to `max`, and nothing beyond it matters.
pub fn sea(ways: &[Vec<P>], min: P, max: P, land: &Land) -> Sea {
    let mut out = Sea::default();
    let mut lines = chains(ways);
    if lines.is_empty() {
        return out;
    }
    let inside = |p: P| p.0 > min.0 && p.0 < max.0 && p.1 > min.1 && p.1 < max.1;
    let size = dist(min, max);

    // Where each loose end would leave the rectangle.
    let grid = Grid::new(&lines, size / 512.0);
    let bits = |p: P| (p.0.to_bits(), p.1.to_bits());
    let mut exits: HashMap<(u64, u64), P> = HashMap::new();
    for l in lines.iter().filter(|l| l[0] != l[l.len() - 1]) {
        // The heading over a stretch, not over the last few metres.
        let heading = |from: &mut dyn Iterator<Item = &P>, end: P| {
            from.fold(None, |h, p| h.or((dist(*p, end) > size / 200.0).then(|| sub(end, *p)))).unwrap_or((1.0, 0.0))
        };
        let (start, end) = (l[0], l[l.len() - 1]);
        if inside(end) {
            exits.insert(bits(end), lead_out(end, heading(&mut l.iter().rev(), end), min, max, &grid, land));
        }
        if inside(start) {
            exits.insert(bits(start), lead_out(start, heading(&mut l.iter(), start), min, max, &grid, land));
        }
    }

    // Join an end to a start if the gap is short: against both stretches,
    // then a way is missing; or against the ways out, then the extract cuts
    // off the inner part of a bay. The shortest gaps first.
    loop {
        let open: Vec<usize> = (0..lines.len()).filter(|&i| lines[i][0] != lines[i][lines[i].len() - 1]).collect();
        let mut best: Option<(f64, usize, usize)> = None;
        for &i in &open {
            let end = lines[i][lines[i].len() - 1];
            for &j in &open {
                let start = lines[j][0];
                let (Some(&a), Some(&b)) = (exits.get(&bits(end)), exits.get(&bits(start))) else { continue };
                let d = dist(end, start);
                let short =
                    if i == j { length(&lines[i]) / 8.0 } else { length(&lines[i]).min(length(&lines[j])) / 4.0 };
                let cut = || d < 0.35 * (dist(end, a) + dist(start, b)) && grid.crossings(end, start) == 0;
                if best.is_none_or(|b| d < b.0) && (d < short.min(size / 50.0) || cut()) {
                    best = Some((d, i, j));
                }
            }
        }
        let Some((_, i, j)) = best else { break };
        out.open.push(vec![lines[i][lines[i].len() - 1], lines[j][0]]);
        if i == j {
            let start = lines[i][0];
            lines[i].push(start);
        } else {
            let next = std::mem::take(&mut lines[j]);
            lines[i].extend(next);
            lines.swap_remove(j);
        }
    }
    for l in &mut lines {
        let (start, end) = (l[0], l[l.len() - 1]);
        if start == end {
            continue;
        }
        if let Some(&to) = exits.get(&bits(end)) {
            out.open.push(vec![end, to]);
            out.led_out += 1;
            l.push(to);
        }
        if let Some(&to) = exits.get(&bits(start)) {
            out.open.push(vec![to, start]);
            out.led_out += 1;
            l.insert(0, to);
        }
    }

    // Stretches from edge to edge, and rings that never leave.
    let (mut stretches, mut rings) = (Vec::new(), Vec::new());
    for l in lines {
        let closed = l[0] == l[l.len() - 1];
        if closed && l.iter().all(|p| inside(*p)) {
            if l.len() > 3 {
                rings.push(l);
            }
            continue;
        }
        let mut pieces = clip_line(&l, min, max);
        // A ring that crosses the edge must not be split where it began.
        if closed && pieces.len() > 1 && inside(l[0]) {
            let first = pieces.swap_remove(0);
            if let Some(last) = pieces.iter_mut().find(|p| p[p.len() - 1] == first[0]) {
                last.extend(&first[1..]);
            }
        }
        let on_edge = |p: P| {
            let e = size * 1e-9;
            (p.0 - min.0).abs() < e || (p.0 - max.0).abs() < e || (p.1 - min.1).abs() < e || (p.1 - max.1).abs() < e
        };
        for p in pieces {
            if on_edge(p[0]) && on_edge(p[p.len() - 1]) {
                stretches.push(p);
            } else {
                out.left_out.push(p[0]);
            }
        }
    }

    // Going clockwise from where a stretch leaves, the next event has to be
    // one that enters. If not, the shorter of the two is wrong.
    let ends = |s: &Vec<P>| {
        let (a, b) = (s[0], s[s.len() - 1]);
        ((along(a, min, max), a), (along(b, min, max), b))
    };
    let next: Vec<usize> = loop {
        let mut events: Vec<(f64, bool, usize)> = Vec::new();
        for (i, s) in stretches.iter().enumerate() {
            let (a, b) = ends(s);
            events.extend([(a.0, true, i), (b.0, false, i)]);
        }
        events.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut next = vec![0; stretches.len()];
        let mut wrong = None;
        for (k, e) in events.iter().enumerate() {
            let f = events[(k + 1) % events.len()];
            if e.1 == f.1 {
                wrong = Some(if length(&stretches[e.2]) < length(&stretches[f.2]) { e.2 } else { f.2 });
                break;
            }
            if !e.1 {
                next[e.2] = f.2;
            }
        }
        match wrong {
            Some(i) => {
                out.left_out.push(stretches.swap_remove(i)[0]);
            }
            None => break next,
        }
    };
    let mut done = vec![false; stretches.len()];
    let mut rows = Rows::new(min.1, max.1);
    for i in 0..stretches.len() {
        let mut ring: Vec<P> = Vec::new();
        let mut k = i;
        while !std::mem::replace(&mut done[k], true) {
            ring.extend(&stretches[k]);
            let e = edge(ends(&stretches[k]).1, ends(&stretches[next[k]]).0, min, max);
            ring.extend(&e);
            out.open.push(e);
            k = next[k];
        }
        if let Some(&first) = ring.first() {
            ring.push(first);
            rows.add(&ring);
            out.rings.push(ring);
        }
    }

    rings.sort_by(|a, b| area2(b).abs().total_cmp(&area2(a).abs()));
    // Without a stretch from edge to edge, the largest ring tells whether the
    // rectangle lies in the sea.
    if out.rings.is_empty() && rings.first().is_some_and(|r| area2(r) < 0.0) {
        let all: Vec<P> = (0..5).map(|i| corner(i, min, max)).collect();
        rows.add(&all);
        out.open.push(all.clone());
        out.rings.push(all);
    }
    // From the largest: an island has to lie in sea, a sea within land.
    for r in rings {
        if rows.inside(r[0]) == (area2(&r) < 0.0) {
            rows.add(&r);
            out.rings.push(r);
        } else {
            out.left_out.push(r[0]);
        }
    }
    out.rings.iter_mut().for_each(|r| {
        r.pop();
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: P = (0.0, 0.0);
    const MAX: P = (100.0, 100.0);

    fn no_land() -> Land {
        Land { cell: 1.0, cells: Default::default() }
    }

    /// A round coast; `island` has land inside, else a lagoon.
    fn round(c: P, r: f64, island: bool) -> Vec<P> {
        let n = 60;
        (0..=n)
            .map(|i| {
                let a = f64::from(i % n) * std::f64::consts::TAU / f64::from(n) * if island { -1.0 } else { 1.0 };
                (c.0 + r * a.cos(), c.1 + r * a.sin())
            })
            .collect()
    }

    fn rows(s: &Sea) -> Rows {
        let mut rows = Rows::new(MIN.1, MAX.1);
        for r in &s.rings {
            let mut r = r.clone();
            r.push(r[0]);
            rows.add(&r);
        }
        rows
    }

    fn is_sea(s: &Sea, p: P) -> bool {
        rows(s).inside(p)
    }

    /// Slow and obvious: sea if the nearest coast has this point on its
    /// right. `None` close to the coast, and where a corner is nearest whose
    /// two sides disagree.
    fn by_nearest(ways: &[Vec<P>], p: P) -> Option<bool> {
        let mut near: Vec<(f64, bool)> = Vec::new();
        for s in ways.iter().flat_map(|w| w.windows(2)) {
            let d = sub(s[1], s[0]);
            let t = (((p.0 - s[0].0) * d.0 + (p.1 - s[0].1) * d.1) / (d.0 * d.0 + d.1 * d.1)).clamp(0.0, 1.0);
            near.push((dist(p, (s[0].0 + t * d.0, s[0].1 + t * d.1)), cross(d, sub(p, s[0])) > 0.0));
        }
        let least = near.iter().map(|n| n.0).fold(f64::MAX, f64::min);
        near.retain(|n| n.0 < least + 1e-9);
        (least > 0.6 && near.iter().all(|n| n.1 == near[0].1)).then(|| near[0].1)
    }

    /// Compare with the nearest-coast rule wherever that is clear.
    fn check(ways: &[Vec<P>]) -> Sea {
        let s = sea(ways, MIN, MAX, &no_land());
        let (rows, mut clear) = (rows(&s), 0);
        for i in 0..50 {
            for j in 0..50 {
                let p = (f64::from(i) * 2.0 + 0.77, f64::from(j) * 2.0 + 0.77);
                if let Some(want) = by_nearest(ways, p) {
                    clear += 1;
                    assert_eq!(rows.inside(p), want, "{p:?}");
                }
            }
        }
        assert!(clear > 1200, "{clear}");
        s
    }

    #[test]
    fn islands_bays_and_lagoons() {
        // One island: everything around it is sea.
        check(&[round((40.0, 40.0), 20.0, true)]);
        // An island with a lagoon with an island, and one across the edge.
        let ways = [
            round((40.0, 40.0), 30.0, true),
            round((40.0, 40.0), 20.0, false),
            round((40.0, 40.0), 8.0, true),
            round((98.0, 80.0), 12.0, true),
        ];
        assert!(check(&ways).left_out.is_empty());
        // An inland sea: the rest is land.
        check(&[round((50.0, 50.0), 20.0, false)]);
        // An island over a corner of the map, and one over two corners.
        check(&[round((3.0, 2.0), 20.0, true)]);
        check(&[round((50.0, 110.0), 70.0, true)]);
    }

    #[test]
    fn mainland_with_a_bay_in_pieces() {
        // Land in the north, a bay cut deep into it, three ways out of order.
        let coast = [(-5.0, 50.0), (30.0, 52.0), (32.0, 10.0), (45.0, 8.0), (50.0, 48.0), (80.0, 55.0), (106.0, 40.0)];
        // Land is on the left of a line to the east.
        let ways = [coast[4..].to_vec(), coast[..3].to_vec(), coast[2..5].to_vec(), round((60.0, 80.0), 6.0, true)];
        let s = check(&ways);
        assert_eq!((s.led_out, s.left_out.len()), (0, 0));
        assert!(is_sea(&s, (40.0, 20.0)) && !is_sea(&s, (20.0, 20.0)) && !is_sea(&s, (60.0, 80.0)));
    }

    #[test]
    fn loose_ends_are_led_out_over_empty_ground() {
        // The extract's edge cuts the coast at both ends inside the map.
        let coast: Vec<P> =
            (0..=30).map(|i| (20.0 + 2.0 * f64::from(i), 50.0 + (f64::from(i) * 0.7).sin() * 3.0)).collect();
        // Roads north of the coast, and in a strip north-east of its end.
        let mut land = no_land();
        for x in 0..100 {
            for y in 0..100 {
                if y < 40 || (x > 82 && y < 56) {
                    land.cells.insert((x, y));
                }
            }
        }
        let s = sea(&[coast], MIN, MAX, &land);
        assert_eq!((s.led_out, s.left_out.len()), (2, 0));
        for x in 0..50 {
            let x = f64::from(x) * 2.0 + 0.5;
            assert!(!is_sea(&s, (x, 30.0)), "{x}: land");
            assert!(is_sea(&s, (x, 80.0)), "{x}: sea");
        }
    }

    #[test]
    fn a_bay_that_the_extract_cuts_is_closed_there() {
        // A coast along the south, and a bay in the north-east whose inner
        // end, towards the edge, belongs to the neighbour.
        let south: Vec<P> = vec![(-1.0, 80.0), (40.0, 80.0), (41.0, 30.0), (70.0, 31.0)];
        let back: Vec<P> = vec![(70.0, 40.0), (55.0, 41.0), (54.0, 80.0), (101.0, 80.0)];
        let s = sea(&[south, back], MIN, MAX, &no_land());
        assert_eq!((s.led_out, s.left_out.len()), (0, 0));
        assert!(is_sea(&s, (65.0, 35.0)) && is_sea(&s, (50.0, 90.0)) && !is_sea(&s, (80.0, 35.0)));
    }

    #[test]
    fn a_missing_way_and_a_wrong_one_do_little_harm() {
        // The way between x = 48 and 51 is missing.
        let line = |a: f64, b: f64| vec![(a, 50.0), ((a + b) / 2.0, 50.0), (b, 50.0)];
        let s = sea(&[line(-1.0, 48.0), line(49.5, 101.0)], MIN, MAX, &no_land());
        assert_eq!((s.led_out, s.left_out.len()), (0, 0));
        assert!(is_sea(&s, (49.0, 51.0)) && !is_sea(&s, (49.0, 49.0)));
        // An island drawn the wrong way round, in the sea, and an island on land.
        let ways = [line(-1.0, 101.0), round((30.0, 80.0), 5.0, false), round((30.0, 20.0), 5.0, true)];
        let s = sea(&ways, MIN, MAX, &no_land());
        assert_eq!(s.left_out.len(), 2);
        assert!(is_sea(&s, (30.0, 80.0)) && !is_sea(&s, (30.0, 20.0)));
        // A second coast against the first: the shorter one goes.
        let mut wrong = vec![(-1.0, 60.0), (50.0, 90.0), (50.0, 101.0)];
        wrong.reverse();
        let ways = [line(-1.0, 101.0), wrong, vec![(-1.0, 70.0), (20.0, 101.0)]];
        let s = sea(&ways, MIN, MAX, &no_land());
        assert!(is_sea(&s, (90.0, 80.0)) && !is_sea(&s, (50.0, 20.0)));
    }

    #[test]
    fn random_archipelagos() {
        let mut s = 11u32;
        let mut next = || {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(s) / 4_294_967_296.0
        };
        for _ in 0..40 {
            let mut islands: Vec<(P, f64)> = Vec::new();
            for _ in 0..40 {
                let (c, r) = ((next() * 120.0 - 10.0, next() * 120.0 - 10.0), 2.0 + next() * 18.0);
                // An island wholly outside is not in the map.
                let seen = c.0 + r > 1.0 && c.0 - r < 99.0 && c.1 + r > 1.0 && c.1 - r < 99.0;
                if seen && islands.iter().all(|i| dist(i.0, c) > i.1 + r + 2.0) {
                    islands.push((c, r));
                }
            }
            check(&islands.iter().map(|i| round(i.0, i.1, true)).collect::<Vec<_>>());
        }
        assert!(sea(&[], MIN, MAX, &no_land()).rings.is_empty());
    }
}

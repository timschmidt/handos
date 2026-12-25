//! Cutting shapes into tiles.
use super::raster::Pt;
use hand_map::format::{BUFFER, EXTENT, Shape};

/// Units of a stored zoom, from the north-west corner of the world.
pub type P = (f64, f64);

/// Inclusive ranges of tiles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    pub x: (u32, u32),
    pub y: (u32, u32),
}

const E: f64 = EXTENT as f64;
const B: f64 = BUFFER as f64;

/// Ramer-Douglas-Peucker. Keeps both ends.
pub fn simplify(p: &[P], tolerance: f64) -> Vec<P> {
    let mut keep = vec![false; p.len()];
    let mut todo = vec![(0, p.len().saturating_sub(1))];
    while let Some((a, b)) = todo.pop() {
        if b >= p.len() {
            break;
        }
        (keep[a], keep[b]) = (true, true);
        let d = (p[b].0 - p[a].0, p[b].1 - p[a].1);
        let len2 = d.0 * d.0 + d.1 * d.1;
        let distance = |q: P| {
            let v = (q.0 - p[a].0, q.1 - p[a].1);
            let t = if len2 > 0.0 { ((v.0 * d.0 + v.1 * d.1) / len2).clamp(0.0, 1.0) } else { 0.0 };
            (v.0 - t * d.0).powi(2) + (v.1 - t * d.1).powi(2)
        };
        if let Some((i, far)) = (a + 1..b).map(|i| (i, distance(p[i]))).max_by(|x, y| x.1.total_cmp(&y.1))
            && far > tolerance * tolerance
        {
            todo.extend([(a, i), (i, b)]);
        }
    }
    p.iter().zip(keep).filter_map(|(q, k)| k.then_some(*q)).collect()
}

/// Simplify a ring without a repeated last point; empty if nothing is left.
pub fn simplify_ring(p: &[P], tolerance: f64) -> Vec<P> {
    if p.len() < 3 {
        return Vec::new();
    }
    // Start at a point that is certainly a corner: the farthest from another.
    let far = |from: P| {
        let d = |q: P| (q.0 - from.0).powi(2) + (q.1 - from.1).powi(2);
        (0..p.len()).max_by(|&a, &b| d(p[a]).total_cmp(&d(p[b]))).unwrap_or(0)
    };
    let first = far(p[0]);
    let closed: Vec<P> = p[first..].iter().chain(&p[..=first]).copied().collect();
    let mut out = simplify(&closed, tolerance);
    out.pop();
    if out.len() < 3 { Vec::new() } else { out }
}

pub fn simplify_units(p: &[Pt], tolerance: f64, ring: bool) -> Vec<Pt> {
    let f: Vec<P> = p.iter().map(|q| (f64::from(q.0), f64::from(q.1))).collect();
    let s = if ring { simplify_ring(&f, tolerance) } else { simplify(&f, tolerance) };
    s.iter().map(|q| (q.0 as i32, q.1 as i32)).collect()
}

/// The part of a ring on one side of a line across x or y.
fn half_ring(p: &[P], y: bool, at: f64, above: bool) -> Vec<P> {
    let get = |q: P| if y { q.1 } else { q.0 };
    let inside = |q: P| if above { get(q) >= at } else { get(q) <= at };
    if p.iter().all(|q| inside(*q)) {
        return p.to_vec();
    }
    let mut out = Vec::with_capacity(p.len() / 2 + 4);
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
}

/// The pieces of a line inside a rectangle.
pub fn clip_line(p: &[P], (x0, y0): P, (x1, y1): P) -> Vec<Vec<P>> {
    let mut out: Vec<Vec<P>> = Vec::new();
    // Whether the last piece is still inside at the end of the last segment.
    let mut open = false;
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
            open = false;
            continue;
        }
        let at = |t: f64| if t == 1.0 { s[1] } else { (a.0 + t * d.0, a.1 + t * d.1) };
        match out.last_mut() {
            Some(l) if open && t0 == 0.0 => l.push(at(t1)),
            _ => out.push(vec![if t0 == 0.0 { a } else { at(t0) }, at(t1)]),
        }
        open = t1 == 1.0;
    }
    out
}

fn bounds(parts: &[Vec<P>]) -> Option<(P, P)> {
    let mut all = parts.iter().flatten();
    let &first = all.next()?;
    Some(all.fold((first, first), |(a, b), q| ((a.0.min(q.0), a.1.min(q.1)), (b.0.max(q.0), b.1.max(q.1)))))
}

/// Cut a shape into the tiles of `limit`; `emit` gets column, row, and the
/// parts in units of the tile, which reach into its buffer.
pub fn cut(shape: Shape, parts: Vec<Vec<P>>, limit: Range, emit: &mut impl FnMut(u32, u32, &[Vec<Pt>])) {
    let Some((lo, hi)) = bounds(&parts) else { return };
    let tiles = |lo: f64, hi: f64, limit: (u32, u32)| {
        let t = |v: f64| (v / E).floor().clamp(0.0, 4e9) as u32;
        (t(lo - B).max(limit.0), t(hi + B).min(limit.1))
    };
    let range = Range { x: tiles(lo.0, hi.0, limit.x), y: tiles(lo.1, hi.1, limit.y) };
    if range.x.0 <= range.x.1 && range.y.0 <= range.y.1 {
        halve(shape, parts, range, emit);
    }
}

/// Halve the range until one tile is left. Large shapes stay cheap, because
/// each level looks at every point once.
fn halve(shape: Shape, parts: Vec<Vec<P>>, r: Range, emit: &mut impl FnMut(u32, u32, &[Vec<Pt>])) {
    if parts.is_empty() {
        return;
    }
    let (w, h) = (r.x.1 - r.x.0, r.y.1 - r.y.0);
    if w == 0 && h == 0 {
        let (x0, y0) = (f64::from(r.x.0) * E, f64::from(r.y.0) * E);
        let parts = keep(shape, &parts, (x0 - B, y0 - B), (x0 + E + B, y0 + E + B));
        let mut units: Vec<Vec<Pt>> = parts
            .iter()
            .map(|p| p.iter().map(|q| ((q.0 - x0).round() as i32, (q.1 - y0).round() as i32)).collect())
            .collect();
        let tile = 0..EXTENT;
        if shape == Shape::Point {
            // A point belongs to exactly one tile, after rounding.
            units.retain(|p| p.first().is_some_and(|q| tile.contains(&q.0) && tile.contains(&q.1)));
        }
        if !units.is_empty() {
            emit(r.x.0, r.y.0, &units);
        }
        return;
    }
    const FAR: f64 = 1e15;
    let y = h > w;
    let (a, b) = if y { r.y } else { r.x };
    let middle = a + (b - a) / 2;
    let edge = f64::from(middle + 1) * E;
    for (range, lo, hi) in [((a, middle), -FAR, edge + B), ((middle + 1, b), edge - B, FAR)] {
        let (min, max) = if y { ((-FAR, lo), (FAR, hi)) } else { ((lo, -FAR), (hi, FAR)) };
        halve(
            shape,
            keep(shape, &parts, min, max),
            if y { Range { y: range, ..r } } else { Range { x: range, ..r } },
            emit,
        );
    }
}

fn keep(shape: Shape, parts: &[Vec<P>], min: P, max: P) -> Vec<Vec<P>> {
    match shape {
        Shape::Area => parts
            .iter()
            .filter_map(|p| {
                let mut p = std::borrow::Cow::Borrowed(p);
                for (y, at, above) in
                    [(false, min.0, true), (false, max.0, false), (true, min.1, true), (true, max.1, false)]
                {
                    if at.abs() < 1e14 {
                        p = std::borrow::Cow::Owned(half_ring(&p, y, at, above));
                    }
                }
                (p.len() > 2).then(|| p.into_owned())
            })
            .collect(),
        Shape::Line => parts.iter().flat_map(|p| clip_line(p, min, max)).collect(),
        // Only the first point is a position.
        Shape::Point => parts
            .iter()
            .filter(|p| (min.0..=max.0).contains(&p[0].0) && (min.1..=max.1).contains(&p[0].1))
            .cloned()
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simplify_keeps_corners() {
        let p = [(0.0, 0.0), (5.0, 0.1), (10.0, 0.0), (10.0, 10.0)];
        assert_eq!(simplify(&p, 1.0), [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]);
        assert_eq!(simplify(&p, 0.01).len(), 4);
        assert!(simplify(&[], 1.0).is_empty());
        assert_eq!(simplify_ring(&p, 1.0).len(), 3);
        assert!(simplify_ring(&p[..2], 1.0).is_empty());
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

    /// Every tile must get what a direct cut of the whole shape gives it.
    #[test]
    fn halving_cuts_like_one_cut() {
        let n = 400;
        let star: Vec<P> = (0..n)
            .map(|i| {
                let (a, r) =
                    (f64::from(i) * 0.0157, if i % 2 == 0 { 30_000.0 } else { 17_000.0 + 20.0 * f64::from(i) });
                (40_000.0 + r * a.cos(), 41_000.0 + r * a.sin())
            })
            .collect();
        let limit = Range { x: (1, 30), y: (0, 13) };
        for shape in [Shape::Area, Shape::Line] {
            let mut tiles = 0;
            cut(shape, vec![star.clone()], limit, &mut |x, y, parts| {
                tiles += 1;
                assert!((1..=30).contains(&x) && y <= 13);
                let (x0, y0) = (f64::from(x) * E, f64::from(y) * E);
                let whole = keep(shape, std::slice::from_ref(&star), (x0 - B, y0 - B), (x0 + E + B, y0 + E + B));
                let size = |p: &[Vec<P>]| -> f64 {
                    p.iter()
                        .map(|r| {
                            let next = r.iter().cycle().skip(1);
                            match shape {
                                Shape::Area => r
                                    .iter()
                                    .zip(next)
                                    .map(|(a, b)| (a.0 - x0) * (b.1 - y0) - (b.0 - x0) * (a.1 - y0))
                                    .sum(),
                                _ => r.windows(2).map(|s| (s[1].0 - s[0].0).hypot(s[1].1 - s[0].1)).sum::<f64>(),
                            }
                        })
                        .sum()
                };
                let got: Vec<Vec<P>> = parts
                    .iter()
                    .map(|p| p.iter().map(|q| (f64::from(q.0) + x0, f64::from(q.1) + y0)).collect())
                    .collect();
                let (a, b) = (size(&got), size(&whole));
                assert!((a - b).abs() <= if shape == Shape::Area { 30_000.0 } else { 20.0 }, "{x},{y}: {a} {b}");
            });
            assert!(tiles > 60, "{tiles}");
        }
        let mut hits = Vec::new();
        let corner = vec![vec![(2.0 * E, 3.0 * E), (100.0, 50.0)]];
        cut(Shape::Point, corner, limit, &mut |x, y, p| hits.push((x, y, p[0].clone())));
        assert_eq!(hits.len(), 1);
        assert_eq!((hits[0].0, hits[0].1, hits[0].2[0]), (2, 3, (0, 0)));
    }
}

//! Thinning a recorded track while it is recorded or read.

use crate::fixed::{ONE, sin_cos};
use crate::format::LatLon;

type V = (i64, i64);

fn cross(a: V, b: V) -> i128 {
    i128::from(a.0) * i128::from(b.1) - i128::from(a.1) * i128::from(b.0)
}

/// Leaves out points that lie within a tolerance of the line between the
/// points kept. Works on a stream of any length and remembers two points.
///
/// `T` is whatever belongs to a point: time, height.
#[derive(Clone, Copy, Debug)]
pub struct Thinner<T> {
    /// Tolerance in units of 1e-7 degree of latitude (11 mm).
    tolerance: i64,
    anchor: Option<LatLon>,
    /// Cosine of the anchor's latitude, 30 bits after the point.
    shrink: i64,
    /// The last point seen, if it is not the anchor.
    last: Option<(LatLon, T)>,
    /// Directions from the anchor that pass every point since by at most the
    /// tolerance: from `right` counter-clockwise to `left`.
    right: V,
    left: V,
    farthest: i64,
}

impl<T: Copy> Thinner<T> {
    pub fn new(tolerance_mm: u32) -> Self {
        Self {
            tolerance: (i64::from(tolerance_mm) * 1000 / 11_132).max(1),
            anchor: None,
            shrink: 0,
            last: None,
            right: (0, 0),
            left: (0, 0),
            farthest: 0,
        }
    }

    fn anchor_at(&mut self, at: LatLon) {
        let angle = i128::from(at.lat) * i128::from(crate::fixed::PI) / 1_800_000_000;
        self.shrink = sin_cos(angle as i64).1 / (ONE >> 30);
        self.anchor = Some(at);
        self.last = None;
        self.farthest = 0;
    }

    /// Take the next point; returns a point to keep, if one is now certain.
    pub fn push(&mut self, at: LatLon, data: T) -> Option<(LatLon, T)> {
        let at = LatLon { lat: at.lat.clamp(-900_000_000, 900_000_000), ..at };
        let Some(anchor) = self.anchor else {
            self.anchor_at(at);
            return Some((at, data));
        };
        if self.within(anchor, at) {
            self.last = Some((at, data));
            return None;
        }
        // The one before still was within reach: keep it, start again there.
        let kept = self.last?;
        self.anchor_at(kept.0);
        self.within(kept.0, at);
        self.last = Some((at, data));
        Some(kept)
    }

    /// The end of the track: the last point, unless it was kept already.
    pub fn finish(&mut self) -> Option<(LatLon, T)> {
        self.anchor = None;
        self.last.take()
    }

    /// Narrow the sector to directions that pass `at`; false if `at` itself
    /// is outside it.
    fn within(&mut self, anchor: LatLon, at: LatLon) -> bool {
        let turn = 3_600_000_000;
        let dl = (i64::from(at.lon) - i64::from(anchor.lon) + turn / 2).rem_euclid(turn) - turn / 2;
        let p: V = ((dl * self.shrink) >> 30, i64::from(at.lat) - i64::from(anchor.lat));
        let square = (p.0 * p.0 + p.1 * p.1) as u64;
        let distance = square.isqrt() as i64;
        let first = self.farthest <= self.tolerance;
        // Going back would lose the turning point.
        if distance + self.tolerance < self.farthest {
            return false;
        }
        if distance <= self.tolerance {
            return true;
        }
        if !first && (cross(self.right, p) < 0 || cross(p, self.left) < 0) {
            return false;
        }
        self.farthest = self.farthest.max(distance);
        // The two tangents from the anchor to the circle around `at`.
        let along = (square - (self.tolerance * self.tolerance) as u64).isqrt() as i64;
        let tangent = |t: i64| -> V {
            let v = (
                i128::from(p.0) * i128::from(along) - i128::from(p.1) * i128::from(t),
                i128::from(p.1) * i128::from(along) + i128::from(p.0) * i128::from(t),
            );
            // Back to 40 bits, so that the next cross product fits.
            let bits = 128 - (v.0.unsigned_abs() | v.1.unsigned_abs()).leading_zeros();
            let drop = bits.saturating_sub(40);
            ((v.0 >> drop) as i64, (v.1 >> drop) as i64)
        };
        let (right, left) = (tangent(-self.tolerance), tangent(self.tolerance));
        if first || cross(self.right, right) > 0 {
            self.right = right;
        }
        if first || cross(left, self.left) > 0 {
            self.left = left;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thin(p: &[LatLon], mm: u32) -> Vec<(LatLon, usize)> {
        let mut t = Thinner::new(mm);
        let mut out: Vec<_> = p.iter().enumerate().filter_map(|(i, &p)| t.push(p, i)).collect();
        out.extend(t.finish());
        out
    }

    /// Distance in metres of `p` from the segment `a b`, in flat coordinates.
    fn off(p: LatLon, a: LatLon, b: LatLon) -> f64 {
        let c = (f64::from(a.lat) / 1e7).to_radians().cos();
        let f = |q: LatLon| (f64::from(q.lon - a.lon) * c * 0.011132, f64::from(q.lat - a.lat) * 0.011132);
        let ((px, py), (bx, by)) = (f(p), f(b));
        let l = bx * bx + by * by;
        let t = if l > 0.0 { ((px * bx + py * by) / l).clamp(0.0, 1.0) } else { 0.0 };
        (px - t * bx).hypot(py - t * by)
    }

    #[test]
    fn every_dropped_point_is_near_the_line() {
        let mut s = 3u32;
        let mut next = || {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(s) / 4_294_967_296.0 - 0.5
        };
        for (lat, step) in [(0.0, 200.0), (47.0, 100.0), (69.0, 2000.0)] {
            // A walk: the heading drifts, and at times turns back.
            let (mut x, mut y, mut heading) = (9.5e7, lat * 1e7, 0.0f64);
            let walk: Vec<LatLon> = (0..20_000)
                .map(|i| {
                    heading += next() * 0.3 + if i % 700 == 0 { 3.0 } else { 0.0 };
                    x += heading.cos() * step + next() * 20.0;
                    y += heading.sin() * step + next() * 20.0;
                    LatLon { lat: y as i32, lon: x as i32 }
                })
                .collect();
            let kept = thin(&walk, 5000);
            assert!(kept.len() < walk.len() / 4, "{} left at step {step}", kept.len());
            assert_eq!((kept[0].1, kept.last().unwrap().1), (0, walk.len() - 1));
            for w in kept.windows(2) {
                for p in &walk[w[0].1..w[1].1] {
                    let d = off(*p, w[0].0, w[1].0);
                    assert!(d < 10.1, "{d} m");
                }
            }
        }
    }

    #[test]
    fn straight_there_and_back() {
        let p = |lon| LatLon { lat: 0, lon };
        let walk: Vec<_> = (0..100).chain((0..100).rev()).map(|i| p(i * 1000)).collect();
        let kept: Vec<i32> = thin(&walk, 1000).iter().map(|k| k.0.lon).collect();
        assert_eq!(kept, [0, 99_000, 0]);
        assert!(thin(&[], 5).is_empty());
        assert_eq!(thin(&[p(1)], 5).len(), 1);
        // Across 180°.
        assert_eq!(thin(&[p(1_799_990_000), p(1_799_999_000), p(-1_799_990_000)], 100).len(), 2);
    }

    #[test]
    fn wild_input_does_not_panic() {
        let v = [i32::MIN, -1_800_000_000, -900_000_000, 0, 900_000_000, 1_800_000_000, i32::MAX];
        let all: Vec<_> = v.iter().flat_map(|&lat| v.iter().map(move |&lon| LatLon { lat, lon })).collect();
        assert!(!thin(&all, u32::MAX).is_empty());
        assert!(!thin(&all, 0).is_empty());
    }
}

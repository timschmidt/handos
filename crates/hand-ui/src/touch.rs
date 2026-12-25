//! From finger positions to taps, holds, drags, swipes and pinches.

use crate::geom::Point;
use crate::tokens::{motion, touch};

/// The main direction of a quick movement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

/// What the fingers did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Gesture {
    /// A finger touched the screen: show the press, do nothing yet.
    Down(Point),
    /// The press became something else, or ended without a tap.
    Cancel,
    Tap(Point),
    /// The finger rested for the hold time. It may drag afterwards.
    Hold(Point),
    /// The finger left after a hold without moving.
    Lift(Point),
    /// The finger moved by `(dx, dy)` since the last event. The first one
    /// carries the whole way from the touch, so that content stays under the
    /// finger. `held` if a hold came before.
    Drag {
        from: Point,
        at: Point,
        dx: i32,
        dy: i32,
        held: bool,
    },
    /// The finger left after a drag; `swipe` if it was moving quickly.
    Drop {
        from: Point,
        at: Point,
        swipe: Option<Dir>,
    },
    /// Two fingers: their middle, how far it moved, and their distance as a
    /// multiple of 1/256 of the distance at the start.
    Pinch {
        at: Point,
        dx: i32,
        dy: i32,
        scale: i32,
    },
    /// The pinch is over.
    PinchEnd,
}

/// Up to two gestures that came out of one report.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Gestures([Option<Gesture>; 2]);

impl Gestures {
    fn push(&mut self, g: Gesture) {
        if let Some(slot) = self.0.iter_mut().find(|s| s.is_none()) {
            *slot = Some(g);
        }
    }
}

impl IntoIterator for Gestures {
    type Item = Gesture;
    type IntoIter = core::iter::Flatten<core::array::IntoIter<Option<Gesture>, 2>>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter().flatten()
    }
}

#[derive(Clone, Copy, Debug)]
enum State {
    Idle,
    /// One finger, not moved yet.
    Down {
        from: Point,
        since: u64,
        held: bool,
    },
    Drag {
        from: Point,
        at: Point,
        held: bool,
    },
    Pinch {
        at: Point,
        start: i32,
    },
    /// A pinch ended or fingers were ignored: wait until all are gone.
    Wait,
}

/// The speed is measured over this time before the finger leaves.
const SWIPE_MS: u64 = 120;
/// A swipe covers at least this many pixels in that time.
const SWIPE_PX: i32 = 30;
const TRAIL: usize = 8;

/// Turns touch reports into gestures. Feed every report to
/// [`Touch::report`], an empty one when the last finger leaves, and call
/// [`Touch::poll`] at the time [`Touch::due`] names.
#[derive(Clone, Copy, Debug)]
pub struct Touch {
    state: State,
    /// The latest positions of a drag.
    trail: [(u64, Point); TRAIL],
    next: usize,
    /// Time that makes a touch a hold, ms.
    pub hold_ms: u64,
}

impl Default for Touch {
    fn default() -> Self {
        Self::new()
    }
}

/// The distance of two points; only used for ratios.
fn distance(a: Point, b: Point) -> i32 {
    let (dx, dy) = (i64::from(a.x - b.x), i64::from(a.y - b.y));
    (dx * dx + dy * dy).unsigned_abs().isqrt() as i32
}

fn middle(a: Point, b: Point) -> Point {
    Point::new((a.x + b.x) / 2, (a.y + b.y) / 2)
}

impl Touch {
    #[must_use]
    pub const fn new() -> Self {
        Self { state: State::Idle, trail: [(0, Point::new(0, 0)); TRAIL], next: 0, hold_ms: motion::HOLD }
    }

    /// When [`Touch::poll`] has something to do, if ever.
    #[must_use]
    pub fn due(&self) -> Option<u64> {
        match self.state {
            State::Down { since, held: false, .. } => Some(since + self.hold_ms),
            _ => None,
        }
    }

    /// Time passed: a resting finger becomes a hold.
    pub fn poll(&mut self, now: u64) -> Option<Gesture> {
        match &mut self.state {
            State::Down { from, since, held } if !*held && now >= *since + self.hold_ms => {
                *held = true;
                Some(Gesture::Hold(*from))
            }
            _ => None,
        }
    }

    fn remember(&mut self, now: u64, p: Point) {
        self.trail[self.next % TRAIL] = (now, p);
        self.next = self.next.wrapping_add(1);
    }

    /// The direction of the last [`SWIPE_MS`], if it was a quick movement.
    fn swipe(&self, now: u64, at: Point) -> Option<Dir> {
        let recent = self.trail.iter().filter(|(t, _)| *t + SWIPE_MS >= now && *t <= now);
        let (_, then) = recent.min_by_key(|(t, _)| *t)?;
        let (dx, dy) = (at.x - then.x, at.y - then.y);
        let (ax, ay) = (dx.abs(), dy.abs());
        if ax.max(ay) < SWIPE_PX || ax.max(ay) < 2 * ax.min(ay) {
            return None;
        }
        Some(match (ax > ay, dx > 0, dy > 0) {
            (true, true, _) => Dir::Right,
            (true, false, _) => Dir::Left,
            (false, _, true) => Dir::Down,
            (false, _, false) => Dir::Up,
        })
    }

    /// A report from the touch controller: every finger's position now.
    pub fn report(&mut self, now: u64, fingers: &[Point]) -> Gestures {
        let mut out = Gestures::default();
        match (self.state, fingers) {
            (State::Idle, [p]) => {
                self.state = State::Down { from: *p, since: now, held: false };
                self.trail = [(now, *p); TRAIL];
                out.push(Gesture::Down(*p));
            }
            (State::Idle | State::Down { .. } | State::Drag { .. }, [a, b, ..]) => {
                match self.state {
                    State::Drag { from, at, .. } => out.push(Gesture::Drop { from, at, swipe: None }),
                    State::Down { .. } => out.push(Gesture::Cancel),
                    _ => {}
                }
                self.state = State::Pinch { at: middle(*a, *b), start: distance(*a, *b).max(1) };
            }
            (State::Down { from, held, .. }, [p]) => {
                let (dx, dy) = (p.x - from.x, p.y - from.y);
                if dx.abs().max(dy.abs()) >= touch::DRAG_START {
                    self.remember(now, *p);
                    self.state = State::Drag { from, at: *p, held };
                    out.push(Gesture::Cancel);
                    out.push(Gesture::Drag { from, at: *p, dx, dy, held });
                }
            }
            (State::Down { from, since, held }, []) => {
                // The hold may be overdue if nobody polled.
                let tap = !held && now < since + self.hold_ms;
                self.state = State::Idle;
                out.push(if tap { Gesture::Tap(from) } else { Gesture::Lift(from) });
            }
            (State::Drag { from, at, held }, [p]) => {
                self.remember(now, *p);
                if *p != at {
                    self.state = State::Drag { from, at: *p, held };
                    out.push(Gesture::Drag { from, at: *p, dx: p.x - at.x, dy: p.y - at.y, held });
                }
            }
            (State::Drag { from, at, .. }, []) => {
                self.state = State::Idle;
                out.push(Gesture::Drop { from, at, swipe: self.swipe(now, at) });
            }
            (State::Pinch { at, start }, [a, b, ..]) => {
                let m = middle(*a, *b);
                self.state = State::Pinch { at: m, start };
                let scale = (i64::from(distance(*a, *b)) * 256 / i64::from(start)) as i32;
                out.push(Gesture::Pinch { at: m, dx: m.x - at.x, dy: m.y - at.y, scale });
            }
            (State::Pinch { .. }, rest) => {
                self.state = if rest.is_empty() { State::Idle } else { State::Wait };
                out.push(Gesture::PinchEnd);
            }
            (State::Wait, []) => self.state = State::Idle,
            (State::Idle, []) | (State::Wait, _) => {}
        }
        out
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    fn p(x: i32, y: i32) -> Point {
        Point::new(x, y)
    }

    /// Plays `(time, fingers)` reports, polling in between.
    fn play(reports: &[(u64, &[Point])]) -> Vec<Gesture> {
        let mut t = Touch::new();
        let mut out = Vec::new();
        for (now, f) in reports {
            if t.due().is_some_and(|d| d <= *now) {
                out.extend(t.poll(*now));
            }
            out.extend(t.report(*now, f));
        }
        out
    }

    #[test]
    fn tap_with_a_trembling_finger() {
        let a = p(50, 60);
        assert_eq!(play(&[(0, &[a]), (20, &[p(54, 57)]), (90, &[])]), [Gesture::Down(a), Gesture::Tap(a)]);
    }

    #[test]
    fn hold_is_not_a_tap() {
        let a = p(50, 60);
        let want = [Gesture::Down(a), Gesture::Hold(a), Gesture::Lift(a)];
        assert_eq!(play(&[(0, &[a]), (510, &[a]), (700, &[])]), want);
    }

    #[test]
    fn drags_add_up_to_the_whole_way() {
        let steps: Vec<Vec<Point>> = (0..40).map(|i| std::vec![p(100 - i, 200 - 3 * i)]).collect();
        let mut r: Vec<(u64, &[Point])> = steps.iter().enumerate().map(|(i, f)| (i as u64 * 16, &f[..])).collect();
        // The finger rests before it leaves: no swipe.
        r.push((900, &steps[39]));
        r.push((1000, &[]));
        let g = play(&r);
        let sum =
            g.iter().fold((0, 0), |s, g| if let Gesture::Drag { dx, dy, .. } = g { (s.0 + dx, s.1 + dy) } else { s });
        assert_eq!(sum, (-39, -117));
        assert_eq!(g.last(), Some(&Gesture::Drop { from: p(100, 200), at: p(61, 83), swipe: None }));
    }

    #[test]
    fn swipes_need_speed_and_a_clear_direction() {
        for (dx, dy, want) in [
            (12, 1, Some(Dir::Right)),
            (-12, 2, Some(Dir::Left)),
            (0, 12, Some(Dir::Down)),
            (1, -12, Some(Dir::Up)),
            (10, 9, None),
            (2, 0, None),
        ] {
            let steps: Vec<Vec<Point>> = (0..12).map(|i| std::vec![p(120 + dx * i, 160 + dy * i)]).collect();
            let mut r: Vec<(u64, &[Point])> = steps.iter().enumerate().map(|(i, f)| (i as u64 * 16, &f[..])).collect();
            r.push((200, &[]));
            let last = play(&r).pop().unwrap();
            assert!(matches!(last, Gesture::Drop { swipe, .. } if swipe == want), "{dx} {dy}: {last:?}");
        }
    }

    #[test]
    fn pinch_ends_when_one_finger_leaves() {
        let g = play(&[
            (0, &[p(100, 100)]),
            (20, &[p(100, 100), p(140, 100)]),
            (40, &[p(90, 100), p(170, 100)]),
            (60, &[p(90, 100)]),
            (80, &[p(20, 100)]),
            (90, &[]),
            (100, &[p(5, 5)]),
        ]);
        let pinch = Gesture::Pinch { at: p(130, 100), dx: 10, dy: 0, scale: 512 };
        assert_eq!(g, [Gesture::Down(p(100, 100)), Gesture::Cancel, pinch, Gesture::PinchEnd, Gesture::Down(p(5, 5))]);
    }
}

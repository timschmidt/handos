//! Recording a track: how far, how high, and a GPX file as it grows.

use core::fmt::Write;
use hand_apps::services::{Fix, LatLon, Trip, TripKey, World};
use hand_map::geo::distance_mm;
use hand_map::gpx::{Point, Writer};
use hand_map::track::Thinner;

/// Worse positions than this, in metres, are left out.
const WORST: u32 = 50;
/// So far a point may lie beside the line that is kept, in millimetres.
const TOLERANCE: u32 = 4000;
/// The height wanders by this much, in metres, without anybody climbing.
const WANDER: i32 = 10;
/// Things for the file that wait for the card: an hour of winding paths.
const WAITING: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Line {
    Start,
    Point {
        at: LatLon,
        height: Option<i32>,
        time: u32,
        /// The number of a place that was marked.
        mark: Option<u16>,
    },
    /// The track goes on after a pause.
    Break,
    End,
}

/// The present track.
pub struct Recorder<'m> {
    points: &'m mut [World],
    len: usize,
    trip: Option<Trip>,
    /// Time passes from here, in seconds since 1970.
    since: Option<u32>,
    thin: Thinner<(Option<i32>, u32)>,
    /// The place up to which the way is counted, and its length in
    /// millimetres.
    counted: Option<LatLon>,
    way: u64,
    /// The lowest height since the last climb.
    low: Option<i32>,
    last: Option<(Fix, u32)>,
    marks: u16,
    waiting: [Option<Line>; WAITING],
    first: usize,
    count: usize,
    writer: Writer,
}

impl<'m> Recorder<'m> {
    /// `points` are those that are drawn; when they are full, every second
    /// one goes.
    pub(crate) fn new(points: &'m mut [World]) -> Self {
        Self {
            points,
            len: 0,
            trip: None,
            since: None,
            thin: Thinner::new(TOLERANCE),
            counted: None,
            way: 0,
            low: None,
            last: None,
            marks: 0,
            waiting: [None; WAITING],
            first: 0,
            count: 0,
            writer: Writer::default(),
        }
    }

    pub(crate) fn trip(&self) -> Option<Trip> {
        self.trip
    }

    pub(crate) fn point(&self, i: usize) -> Option<World> {
        let kept = self.points.get(..self.len).unwrap_or(&[]);
        // The way since the last kept point is shown as well.
        let here = || self.last.filter(|_| i == self.len && self.trip.is_some()).map(|l| World::new(l.0.at));
        kept.get(i).copied().or_else(here)
    }

    fn say(&mut self, l: Line) {
        if self.count == WAITING {
            // Without a card for an hour, the oldest points are lost, but
            // never the file's beginning.
            let second = (self.first + 1) % WAITING;
            if self.waiting[self.first] == Some(Line::Start) {
                self.waiting[second] = Some(Line::Start);
            }
            (self.first, self.count) = (second, self.count - 1);
        }
        self.waiting[(self.first + self.count) % WAITING] = Some(l);
        self.count += 1;
    }

    fn keep(&mut self, (at, (height, time)): (LatLon, (Option<i32>, u32)), mark: Option<u16>) {
        self.say(Line::Point { at, height, time, mark });
        if self.len == self.points.len() {
            for i in 0..self.len / 2 {
                self.points[i] = self.points[2 * i];
            }
            self.len /= 2;
        }
        if let Some(p) = self.points.get_mut(self.len) {
            *p = World::new(at);
            self.len += 1;
        }
    }

    pub(crate) fn key(&mut self, k: TripKey) {
        match (k, self.trip) {
            (TripKey::Start, None) => {
                (self.trip, self.len, self.marks, self.way) = (Some(Trip::default()), 0, 0, 0);
                self.stop();
                self.say(Line::Start);
            }
            (TripKey::Pause, Some(t)) if !t.paused => {
                self.stop();
                self.trip = Some(Trip { paused: true, ..t });
            }
            (TripKey::GoOn, Some(t)) if t.paused => {
                self.trip = Some(Trip { paused: false, ..t });
                self.say(Line::Break);
            }
            (TripKey::Mark, Some(_)) => {
                if let Some((f, time)) = self.last {
                    self.marks += 1;
                    self.keep((f.at, (f.height, time)), Some(self.marks));
                }
            }
            (TripKey::Finish, Some(_)) => {
                self.stop();
                self.say(Line::End);
                self.trip = None;
            }
            _ => {}
        }
    }

    /// The way ends here, for now.
    fn stop(&mut self) {
        if let Some(p) = self.thin.finish() {
            self.keep(p, None);
        }
        (self.since, self.counted, self.low, self.last) = (None, None, None, None);
        self.thin = Thinner::new(TOLERANCE);
    }

    pub(crate) fn take(&mut self, f: &Fix, utc: u32) {
        let Some(t) = self.trip.as_mut().filter(|t| !t.paused && f.accuracy <= WORST) else { return };
        t.seconds += utc.saturating_sub(self.since.unwrap_or(utc));
        self.since = Some(utc);
        // Standing still, the position wanders. What lies within its
        // accuracy is no way.
        let from = *self.counted.get_or_insert(f.at);
        let step = distance_mm(from, f.at);
        if step >= u64::from(f.accuracy.max(5)) * 1000 {
            self.way += step;
            t.metres = (self.way / 1000) as u32;
            self.counted = Some(f.at);
        }
        if let Some(h) = f.height {
            let low = self.low.map_or(h, |l| l.min(h));
            self.low = Some(low);
            if h - low >= WANDER {
                t.climb += (h - low) as u32;
                self.low = Some(h);
            }
        }
        self.last = Some((*f, utc));
        if let Some(p) = self.thin.push(f.at, (f.height, utc)) {
            self.keep(p, None);
        }
    }

    /// Writes what is new for the file; to be called every ten seconds or so.
    /// Returns true when the file is complete: the next text belongs to
    /// another one.
    ///
    /// # Errors
    /// Those of `out`; what was not written comes again.
    pub fn write(&mut self, name: &str, out: &mut impl Write) -> Result<bool, core::fmt::Error> {
        while let Some(l) = self.waiting[self.first].filter(|_| self.count > 0) {
            let mut w = self.writer;
            match l {
                Line::Start => {
                    w = Writer::start(out)?;
                    w.track(out, name)?;
                }
                Line::Point { at, height, time, mark } => {
                    let mut label: hand_ui::Str<8> = hand_ui::Str::new();
                    if let Some(m) = mark {
                        write!(label, "{m}")?;
                    }
                    let height = height.map(|h| h * 100);
                    w.track_point(out, &Point { at, height, time: Some(time), name: &label })?;
                }
                Line::Break => w.segment(out)?,
                Line::End => w.end(out)?,
            }
            self.writer = w;
            (self.first, self.count) = ((self.first + 1) % WAITING, self.count - 1);
            if l == Line::End {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::string::String;
    use std::vec;

    fn fix(north: f64, east: f64, height: i32) -> Fix {
        // On the equator a degree is 111 km both ways, near enough.
        let at = LatLon { lat: (north * 90.0) as i32, lon: (east * 90.0) as i32 };
        Fix { at, accuracy: 8, height: Some(height), ..Fix::default() }
    }

    #[test]
    fn standing_still_is_no_way() {
        let mut points = vec![World::default(); 64];
        let mut r = Recorder::new(&mut points);
        r.key(TripKey::Start);
        for i in 0..3600u32 {
            let a = f64::from(i * i % 628) / 100.0;
            r.take(&fix(3.0 * a.sin(), 3.0 * a.cos(), 100 + (i % 9) as i32 - 4), i);
        }
        assert_eq!(r.trip(), Some(Trip { paused: false, seconds: 3599, metres: 0, climb: 0 }));
    }

    #[test]
    fn climbs_add_up_and_descents_do_not() {
        let mut points = vec![World::default(); 64];
        let mut r = Recorder::new(&mut points);
        r.key(TripKey::Start);
        // Three times 100 m up and down.
        for i in 0..600 {
            let up = if i / 100 % 2 == 0 { i % 100 } else { 99 - i % 100 };
            r.take(&fix(f64::from(i), 0.0, up), i as u32);
        }
        assert!((270..=300).contains(&r.trip().unwrap().climb), "{:?}", r.trip());
    }

    #[test]
    fn a_track_without_end_keeps_its_shape_and_the_file_its_head() {
        let mut points = vec![World::default(); 32];
        let mut r = Recorder::new(&mut points);
        r.key(TripKey::Start);
        // A zigzag of which every corner is kept.
        for i in 0..2000 {
            r.take(&fix(f64::from(i * 50), f64::from(i % 2 * 100), 0), i as u32);
        }
        let n = (0..).take_while(|i| r.point(*i).is_some()).count();
        assert!((16..=33).contains(&n), "{n}");
        assert_eq!(r.point(0), Some(World::new(fix(0.0, 0.0, 0).at)));
        assert_eq!(r.point(n - 1), Some(World::new(fix(1999.0 * 50.0, 100.0, 0).at)));
        r.key(TripKey::Finish);
        let mut out = String::new();
        assert_eq!(r.write("Up & down", &mut out), Ok(true));
        assert!(out.starts_with("<?xml") && out.contains("Up &amp; down") && out.ends_with("</gpx>\n"));
        out.clear();
        assert_eq!((r.write("", &mut out), out.len()), (Ok(false), 0));
    }
}

//! What the motion sensor tells: the numbers and lines of the page Sensors,
//! and the steps of the day.

use core::cell::Cell;
use hand_apps::services::{CHART, Sense};

/// The sensor's numbers for one g.
const G: i32 = 4096;
/// Between two values of the chart, which goes back 30 seconds.
const BEAT_MS: u64 = 30_000 / CHART as u64;
/// Values that are further apart belong to different looks at the page.
const GAP_MS: u64 = 2000;
/// Quarters of an hour in a day.
const QUARTERS: usize = 96;
/// The chart of a lazy day reaches not to the top.
const BUSY: u32 = 400;

/// The day and the quarter of an hour, by the owner's clock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct When {
    pub day: i32,
    /// Since midnight.
    pub minute: u16,
}

/// The steps of one day. The sensor counts them while the device restarts, so
/// a firmware carries [`Walk::WORDS`] over a restart too.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Walk {
    day: Option<i32>,
    /// What the sensor said last. It counts from when it was switched on.
    count: Option<u32>,
    now: u8,
    quarters: [u16; QUARTERS],
}

impl Default for Walk {
    fn default() -> Self {
        Self { day: None, count: None, now: 0, quarters: [0; QUARTERS] }
    }
}

impl Walk {
    pub const WORDS: usize = 5 + QUARTERS / 2;
    const MARK: u32 = 0x7374_6570;

    /// The sensor has begun to count from 0.
    pub const fn begin(&mut self) {
        self.count = Some(0);
    }

    /// The sensor has counted so many. `when` is `None` while nobody knows the
    /// time; steps from then belong to the day that comes to be known.
    pub fn count(&mut self, total: u32, when: Option<When>) {
        self.at(when);
        let new = match self.count.replace(total) {
            Some(before) => total.checked_sub(before).unwrap_or(total),
            // They may be from any day.
            None => 0,
        };
        let q = &mut self.quarters[usize::from(self.now)];
        *q = u16::try_from(u32::from(*q) + new.min(0xffff)).unwrap_or(u16::MAX);
    }

    /// At midnight everything starts anew.
    pub fn at(&mut self, when: Option<When>) {
        let Some(when) = when else { return };
        if self.day.replace(when.day).is_some_and(|d| d != when.day) {
            self.quarters = [0; QUARTERS];
        }
        self.now = (when.minute / 15).min(QUARTERS as u16 - 1) as u8;
    }

    #[must_use]
    pub fn today(&self) -> u32 {
        self.quarters.iter().map(|q| u32::from(*q)).sum()
    }

    /// From midnight to now, over the whole width.
    fn chart(&self, out: &mut [i8; CHART]) {
        let day = &self.quarters[..=usize::from(self.now)];
        let most = day.iter().map(|q| u32::from(*q)).max().unwrap_or(0).max(BUSY);
        for (i, v) in out.iter_mut().enumerate() {
            let q = u32::from(day[i * day.len() / CHART]);
            *v = ((q * 255 / most).cast_signed() - 128) as i8;
        }
    }

    #[must_use]
    pub fn to_words(&self) -> [u32; Self::WORDS] {
        let mut w = [0; Self::WORDS];
        let has = u32::from(self.day.is_some()) | u32::from(self.count.is_some()) << 1;
        w[0] = Self::MARK;
        w[1] = has | u32::from(self.now) << 8;
        w[2] = self.day.unwrap_or(0).cast_unsigned();
        w[3] = self.count.unwrap_or(0);
        for (w, two) in w[4..].iter_mut().zip(self.quarters.chunks(2)) {
            *w = u32::from(two[0]) | u32::from(two[1]) << 16;
        }
        w[Self::WORDS - 1] = sum(&w);
        w
    }

    /// `None` if it is not from [`Walk::to_words`], as after a loss of power.
    #[must_use]
    pub fn from_words(w: &[u32; Self::WORDS]) -> Option<Self> {
        let now = (w[1] >> 8) as u8;
        if w[0] != Self::MARK || w[Self::WORDS - 1] != sum(w) || usize::from(now) >= QUARTERS {
            return None;
        }
        let mut quarters = [0; QUARTERS];
        for (two, w) in quarters.chunks_mut(2).zip(&w[4..]) {
            two.copy_from_slice(&[*w as u16, (*w >> 16) as u16]);
        }
        let day = (w[1] & 1 != 0).then_some(w[2].cast_signed());
        Some(Self { day, count: (w[1] & 2 != 0).then_some(w[3]), now, quarters })
    }
}

fn sum(w: &[u32; Walk::WORDS]) -> u32 {
    w[..Walk::WORDS - 1].iter().fold(0x9e37_79b9, |s, w| (s.rotate_left(5) ^ w).wrapping_mul(0x0100_0193))
}

/// See the [module's](self) description.
#[derive(Debug)]
pub struct Motion {
    /// The sensor works. Before, there are no numbers.
    pub works: bool,
    /// Nobody has the program for it.
    pub lacks: bool,
    pub walk: Walk,
    g: Option<[i16; 3]>,
    line: [[i8; CHART]; 3],
    /// How many values the lines have, at their end.
    len: usize,
    last: u64,
    pub(crate) held: bool,
    /// Somebody wants to see the numbers for g.
    asked: Cell<bool>,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            works: false,
            lacks: false,
            walk: Walk::default(),
            g: None,
            line: [[0; CHART]; 3],
            len: 0,
            last: 0,
            held: false,
            asked: Cell::new(false),
        }
    }
}

impl Motion {
    /// What the sensor feels, at rest 1 g away from the ground.
    pub fn feel(&mut self, g: [i16; 3], ms: u64) {
        if self.held {
            return;
        }
        self.g = Some(g);
        let since = ms.saturating_sub(self.last);
        if self.len > 0 && since < BEAT_MS {
            return;
        }
        if since > GAP_MS {
            self.len = 0;
        }
        // The beat, not the moment: numbers come a bit late or early.
        self.last = if since > 2 * BEAT_MS { ms } else { self.last + BEAT_MS };
        for (line, g) in self.line.iter_mut().zip(g) {
            line.rotate_left(1);
            // Up to 2 g.
            line[CHART - 1] = (i32::from(g) / (2 * G / 128)).clamp(-128, 127) as i8;
        }
        self.len = (self.len + 1).min(CHART);
    }

    /// Whether somebody asked for g since the last call: then it is worth
    /// measuring.
    #[must_use]
    pub fn take_asked(&self) -> bool {
        self.asked.take()
    }

    pub(crate) fn reading(&self, s: Sense) -> [Option<i32>; 3] {
        match s {
            Sense::Motion => {
                self.asked.set(true);
                let round = |v: i16| (i32::from(v) * 100 + G / 2).div_euclid(G);
                self.g.filter(|_| self.works).map_or([None; 3], |g| g.map(|v| Some(round(v))))
            }
            Sense::Steps => [self.works.then(|| self.walk.today().cast_signed()), None, None],
            Sense::Light | Sense::Radio => [None; 3],
        }
    }

    pub(crate) fn chart(&self, s: Sense, k: usize, out: &mut [i8; CHART]) -> bool {
        match s {
            _ if !self.works => return false,
            Sense::Motion if k < 3 && self.len > 0 => {
                *out = self.line[k];
                // Before the first there was nothing: not a value of 0.
                let first = CHART - self.len;
                out[..first].fill(self.line[k][first]);
            }
            Sense::Steps if k == 0 => self.walk.chart(out),
            _ => return false,
        }
        true
    }
}

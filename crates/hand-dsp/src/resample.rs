//! From any sample rate to any other, for stereo in 16 bits.
//!
//! The converter on the board makes its own clock and can do so only for a
//! few rates. The common ones pass untouched and 96 or 192 kHz are divided
//! ([`crate::decimate`]); this is for the rest: 8 to 24 kHz of old
//! recordings and speech, and odd rates.
//!
//! A windowed sinc of [`TAPS`] input samples, looked up at the output's place
//! between two of them. If the two rates have a ratio of small numbers, as
//! 22.05 to 44.1 kHz, the places are few and the table has exactly those;
//! otherwise it has [`PLACES`] and the result is interpolated between two.
//! Flat to 0.4 of the lower rate (0.37 where 64 kHz become 48), and what lies
//! above 0.6 of it is 70 dB down.

use crate::math::sin;
use core::f32::consts::PI;

/// Input samples that one output sample is made of.
pub const TAPS: usize = 32;
/// Places between two input samples that the table has room for.
pub const PLACES: usize = 64;
/// Input samples by which the output comes later.
const DELAY: u32 = TAPS as u32 / 2;
/// The table's 1.0 is `1 << BITS`: sums stay within 32 bits.
const BITS: u32 = 14;

/// A frame: left and right.
pub type Frame = [i16; 2];

#[derive(Debug, Clone)]
pub struct Resampler {
    table: [[i16; TAPS]; PLACES + 1],
    /// The last [`TAPS`] frames, twice, so that they always lie in a row.
    past: [Frame; 2 * TAPS],
    newest: usize,
    /// The ratio of the rates in lowest terms: `up` output samples for `down`
    /// input samples.
    up: u32,
    down: u32,
    /// The next output's place after the newest input, in `1 / up`.
    place: u32,
    /// Inputs until the first output.
    wait: u32,
}

impl Default for Resampler {
    fn default() -> Self {
        Self::new()
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// sin(PI * x) / (PI * x)
fn sinc(x: f32) -> f32 {
    let x = if x < 0. { -x } else { x };
    if x < 1e-4 {
        return 1.;
    }
    let whole = x as i32;
    let s = sin(PI * (x - whole as f32));
    (if whole % 2 == 0 { s } else { -s }) / (PI * x)
}

/// The Bessel function I0, by its series, of the square root of `4 * q`.
fn bessel(q: f32) -> f32 {
    let (mut sum, mut term) = (1., 1.);
    for k in 1..24 {
        term *= q / (k * k) as f32;
        sum += term;
    }
    sum
}

impl Resampler {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            table: [[0; TAPS]; PLACES + 1],
            past: [[0; 2]; 2 * TAPS],
            newest: 0,
            up: 1,
            down: 1,
            place: 0,
            wait: DELAY,
        }
    }

    /// Gets ready for a stream. Rates of 0 count as 1.
    pub fn set(&mut self, from: u32, to: u32) {
        let (from, to) = (from.max(1), to.max(1));
        let g = gcd(from, to);
        (self.up, self.down) = (to / g, from / g);
        // Where the filter cuts, with 1 for half the input's rate.
        let cut = 0.96 * if to < from { to as f32 / from as f32 } else { 1. };
        let places = self.places();
        for (p, row) in self.table.iter_mut().enumerate().take(places as usize + 1) {
            let frac = p as f32 / places as f32;
            let mut taps = [0f32; TAPS];
            let mut sum = 0.;
            for (i, t) in taps.iter_mut().enumerate() {
                let at = i as f32 - (DELAY - 1) as f32 - frac;
                // A Kaiser window with beta 7.
                let u = at / DELAY as f32;
                let window = bessel((1. - u * u).max(0.) * 12.25);
                *t = sinc(cut * at) * window;
                sum += *t;
            }
            // Each place passes a constant unchanged, to the last bit.
            let mut left = 1i32 << BITS;
            for (q, t) in row.iter_mut().zip(&taps) {
                let v = t / sum * (1 << BITS) as f32;
                let v = if v < 0. { v - 0.5 } else { v + 0.5 } as i32;
                left -= v;
                *q = v as i16;
            }
            let middle = if frac < 0.5 { DELAY as usize - 1 } else { DELAY as usize };
            row[middle] = (i32::from(row[middle]) + left) as i16;
        }
        self.reset();
    }

    /// Forgets the sound so far.
    pub fn reset(&mut self) {
        self.past = [[0; 2]; 2 * TAPS];
        (self.newest, self.place, self.wait) = (0, 0, DELAY);
    }

    fn places(&self) -> u32 {
        if self.up <= PLACES as u32 { self.up } else { PLACES as u32 }
    }

    fn at(&self, place: usize) -> [i32; 2] {
        let past = &self.past[self.newest..self.newest + TAPS];
        let mut sum = [0i32; 2];
        for (c, x) in self.table[place.min(PLACES)].iter().zip(past) {
            sum[0] += i32::from(*c) * i32::from(x[0]);
            sum[1] += i32::from(*c) * i32::from(x[1]);
        }
        sum
    }

    /// Takes one frame and gives those that follow from it, in order.
    pub fn feed(&mut self, x: Frame, mut give: impl FnMut(Frame)) {
        self.past[self.newest] = x;
        self.past[self.newest + TAPS] = x;
        self.newest = (self.newest + 1) % TAPS;
        if self.wait > 0 {
            self.wait -= 1;
            return;
        }
        while self.place < self.up {
            let sum = if self.up <= PLACES as u32 {
                self.at(self.place as usize)
            } else {
                let fine = u64::from(self.place) * ((PLACES as u64) << 15) / u64::from(self.up);
                let (p, frac) = ((fine >> 15) as usize, (fine & 0x7fff) as i64);
                let (a, b) = (self.at(p), self.at(p + 1));
                [0, 1].map(|c| a[c] + (((i64::from(b[c]) - i64::from(a[c])) * frac) >> 15) as i32)
            };
            let round = |s: i32| ((s + (1 << (BITS - 1))) >> BITS).clamp(-32768, 32767) as i16;
            give(sum.map(round));
            self.place += self.down;
        }
        self.place -= self.up;
    }

    /// Gives what the last inputs still owe, at the end of the sound.
    pub fn finish(&mut self, mut give: impl FnMut(Frame)) {
        for _ in 0..DELAY {
            self.feed([0; 2], &mut give);
        }
        self.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    fn tone(hz: f64, rate: u32, n: usize) -> impl Iterator<Item = f64> {
        (0..n).map(move |i| (2. * std::f64::consts::PI * hz * i as f64 / f64::from(rate)).sin() * 20_000.)
    }

    fn convert(r: &mut Resampler, x: impl Iterator<Item = Frame>) -> Vec<Frame> {
        let mut out = Vec::new();
        x.for_each(|x| r.feed(x, |y| out.push(y)));
        r.finish(|y| out.push(y));
        out
    }

    /// Against the tone itself, worked out at the other rate.
    #[test]
    fn tones_come_out_as_they_are() {
        let mut r = Resampler::new();
        for (from, to) in [
            (8000, 16_000),
            (11_025, 44_100),
            (12_000, 48_000),
            (22_050, 44_100),
            (24_000, 48_000),
            (37_800, 44_100),
            (64_000, 48_000),
            (50_000, 48_000),
            (22_255, 44_100),
            (44_099, 48_000),
        ] {
            r.set(from, to);
            for part in [0.01, 0.1, 0.3, if to < from { 0.37 } else { 0.4 }] {
                let hz = part * f64::from(from.min(to));
                let n = from as usize / 4;
                let x = tone(hz, from, n).map(|v| [v.round() as i16, -v.round() as i16]);
                let y = convert(&mut r, x);
                let want = (n as u64 * u64::from(to)).div_ceil(u64::from(from));
                assert_eq!(y.len() as u64, want, "{from} to {to}");
                let (mut off, mut count) = (0., 0.);
                for (y, w) in y.iter().zip(tone(hz, to, y.len())).skip(200).take(y.len() - 400) {
                    assert!((i32::from(y[0]) + i32::from(y[1])).abs() <= 1);
                    off += (f64::from(y[0]) - w).powi(2);
                    count += 1.;
                }
                let db = 20. * ((off / count).sqrt() / 14_142.).log10();
                std::println!("{from} to {to}, {hz:.0} Hz: {db:.1} dB");
                assert!(db < -66., "{from} to {to}, {hz} Hz: {db}");
            }
        }
    }

    #[test]
    fn what_the_lower_rate_cannot_hold_is_gone() {
        let mut r = Resampler::new();
        r.set(64_000, 48_000);
        let y = convert(&mut r, tone(30_000., 64_000, 16_000).map(|v| [v as i16; 2]));
        let most = y[200..y.len() - 200].iter().map(|y| y[0].unsigned_abs()).max();
        assert!(most < Some(20), "{most:?}");
    }

    #[test]
    fn a_constant_stays_and_the_loudest_is_not_turned_over() {
        let mut r = Resampler::new();
        for (from, to) in [(8000, 48_000), (47_999, 48_000), (0, 0), (u32::MAX, 1)] {
            r.set(from, to);
            let y = convert(&mut r, (0..500).map(|_| [32_767, -32_768]));
            assert!(y.iter().skip(200).take(100).all(|y| *y == [32_767, -32_768]), "{from}");
        }
        r.set(22_050, 44_100);
        let y = convert(&mut r, (0..500).map(|i| [if i / 7 % 2 == 0 { 32_767 } else { -32_768 }; 2]));
        assert!(y[40..900].iter().enumerate().all(|(i, y)| {
            let i = (i + 40) / 2;
            i % 7 < 2 || i % 7 > 4 || (y[0] > 0) == (i / 7 % 2 == 0)
        }));
    }
}

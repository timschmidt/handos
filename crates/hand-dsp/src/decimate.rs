//! 2× and 4× decimation for 88.2–192 kHz sources with half-band
//! FIR filters.
//!
//! # Coefficients
//!
//! Both filters are Kaiser-windowed half-band low-passes,
//! `h[n] = ½·sinc(n/2)·w_kaiser(n; β)` for `n = −(N−1)/2 … (N−1)/2`, so every
//! even tap except the centre (½) is zero. The tables hold the odd taps
//! `h[2k+1]` (symmetric) in Q2.30, rounded; `tests/decimate.rs` recomputes
//! them from this definition and checks the tables, and measures the
//! response of the quantised filters.
//!
//! | Filter | N | β | Pass band (of input rate) | Ripple | Stop band | Attenuation | Products per output |
//! |---|---|---|---|---|---|---|---|
//! | [`HB81`] | 81 | 9.4 | 0 … 0.2125 | ±0.0002 dB | 0.2875 … 0.5 | ≥ 93.9 dB | 20 + centre |
//! | [`HB27`] | 27 | 10.0 | 0 … 0.1125 | ±0.0001 dB | 0.3875 … 0.5 | ≥ 100 dB | 7 + centre |
//!
//! 2× (88.2/96 kHz → 44.1/48 kHz) uses HB81: flat to 0.425 × the output
//! rate (18.7 kHz at 44.1 kHz, 20.4 kHz at 48 kHz) and alias-free to 94 dB
//! there; only the band 0.425–0.5 × output rate receives aliases (from the
//! transition band, above 18.7 kHz). 94 dB is below the 16-bit dither floor
//! relative to the ultrasonic content of real hi-res recordings (≤ −40 dBFS).
//! The length is a cost decision: the 129-tap design for 0.45 × output rate
//! and 100 dB needed 32 products per output (≈ 60 % more). 4× (176.4/192
//! kHz) runs HB27 first (to 88.2/96 kHz; its narrow pass band suffices
//! because HB81 removes everything above 0.2125 of its rate afterwards),
//! then HB81.
//!
//! Delay: 39 input samples for HB81 (0.41 ms at 96 kHz); HB27 adds 15.
//!
//! Products are 32×32 → upper 32 bits: every output is
//! within 12 units of Q4.27 a stage of the exact sum (−141 dBFS; the noise is
//! below −157 dBFS rms), five bits below a 24-bit sample. The host test
//! compares with the definition in `f64`.
//!
//! The filters have unity gain at DC (sum of taps 1 − 3.5·10⁻⁶) but
//! overshoot on full-scale steps (Gibbs, ≈ 9 %): the chain counts the stage
//! as one that may boost, so the limiter engages.

/// Odd taps `h[2k+1]`, k = 0 … 19, of the 81-tap half-band, Q2.30.
pub const HB81: [i32; 20] = [
    340_834_836,
    -111_112_206,
    63_756_194,
    -42_572_979,
    30_244_268,
    -22_067_787,
    16_243_792,
    -11_932_130,
    8_681_270,
    -6_218_921,
    4_363_555,
    -2_983_419,
    1_976_472,
    -1_260_285,
    766_890,
    -440_101,
    234_003,
    -111_901,
    45_384,
    -13_331,
];

/// Odd taps `h[2k+1]`, k = 0 … 6, of the 27-tap half-band, Q2.30.
pub const HB27: [i32; 7] = [332_310_768, -88_209_806, 33_006_381, -11_056_462, 2_777_812, -403_919, 9_337];

/// Kaiser β and tap counts of the two filters (for the design check).
pub const HB81_DESIGN: (usize, f32) = (81, 9.4);
pub const HB27_DESIGN: (usize, f32) = (27, 10.0);

/// The taps as the filter wants them: Q0.32 (all are below ½), so the
/// upper word of a product has the scale of the sample, in fours. HB27's
/// seven get an eighth of 0, which delays its output by two samples more.
const fn q32<const G: usize>(t: &[i32]) -> [[i32; 4]; G] {
    let mut r = [[0; 4]; G];
    let mut k = 0;
    while k < t.len() {
        assert!(t[k].unsigned_abs() < 1 << 29);
        r[k / 4][k % 4] = t[k] * 4;
        k += 1;
    }
    r
}
static HB81_Q32: [[i32; 4]; 5] = q32(&HB81);
static HB27_Q32: [[i32; 4]; 2] = q32(&HB27);

/// `acc + (h·x)/2³²` rounded down: one product of which only the upper word is
/// needed, where a 64-bit sum takes two and a carry.
#[inline(always)]
fn mac(acc: i32, h: i32, x: i32) -> i32 {
    acc.wrapping_add(((i64::from(h) * i64::from(x)) >> 32) as i32)
}

/// Move `run[from..from + n]` to the front, in pieces that do not overlap.
#[inline(always)]
fn keep(run: &mut [i32], from: usize, n: usize) {
    let mut at = 0;
    while from != 0 && at < n {
        let k = from.min(n - at);
        let (to, rest) = run.split_at_mut(at + from);
        to[at..][..k].copy_from_slice(&rest[..k]);
        at += k;
    }
}

/// One half-band decimating stage with `P` pairs of odd taps (an
/// `N = 4P + 1`-tap design whose outermost taps are even and therefore
/// zero, or an `N = 4P − 1`-tap one).
///
/// An output frame is formed after every second input frame. The odd taps
/// touch only samples of that one's parity, the last `2P`; the centre tap
/// one sample of the other, the one `P − 1` pairs back. So each channel has
/// a run of either parity, in which pair `k` is `w[P−1−k] + w[P+k]`.
///
/// Block-wise: new samples go behind those the next outputs need, and these
/// move to the front once a block, not once a sample. A block is `B` pairs:
/// `E = 2P − 1 + B`, `O = P − 1 + B`.
#[derive(Debug, Clone)]
struct HalfBand<const P: usize, const E: usize, const O: usize> {
    even: [[i32; E]; 2],
    odd: [[i32; O]; 2],
    /// Frames of the block taken in.
    new: usize,
}

/// A stage of any size: the code below exists once, not per filter,
/// channel count and sample type.
struct Stage<'a> {
    taps: &'static [[i32; 4]],
    even: [&'a mut [i32]; 2],
    odd: [&'a mut [i32]; 2],
    new: &'a mut usize,
}

impl<const P: usize, const E: usize, const O: usize> HalfBand<P, E, O> {
    const CHECK: () = assert!(P > 0 && O >= P && E == O + P);

    const fn new() -> Self {
        let () = Self::CHECK;
        Self { even: [[0; E]; 2], odd: [[0; O]; 2], new: 0 }
    }

    #[inline(always)]
    fn stage(&mut self, taps: &'static [[i32; 4]]) -> Stage<'_> {
        debug_assert_eq!(4 * taps.len(), P);
        let ([e0, e1], [o0, o1]) = (&mut self.even, &mut self.odd);
        Stage { taps, even: [e0, e1], odd: [o0, o1], new: &mut self.new }
    }
}

impl Stage<'_> {
    /// Take in frames of `src` (`ch` channels), `>> shift`, until the block
    /// is full; returns how many.
    #[inline(never)]
    fn take(&mut self, src: &[i32], ch: usize, shift: u32) -> usize {
        let p = 4 * self.taps.len();
        let block = self.odd[0].len() + 1 - p;
        let n = (src.len() / ch).min(2 * block - *self.new);
        let (at, begun) = (*self.new / 2, *self.new % 2);
        for (c, (odd, even)) in self.odd.iter_mut().zip(&mut self.even).enumerate().take(ch) {
            let mut src = src[..n * ch].iter().skip(c).step_by(ch).map(|&x| x >> shift);
            let mut even = even[2 * p - 1 + at..].iter_mut();
            // The second sample of a pair begun by the block before.
            if begun == 1
                && let (Some(e), Some(x)) = (even.next(), src.next())
            {
                *e = x;
            }
            for (o, e) in odd[p - 1 + at + begun..].iter_mut().zip(even) {
                let Some(x) = src.next() else { break };
                *o = x;
                // None: the next block completes the pair.
                let Some(x) = src.next() else { break };
                *e = x;
            }
        }
        *self.new += n;
        n
    }

    /// One channel's outputs, to every `ch`-th place of `dst`, two at a
    /// time.
    ///
    /// Pair `k` is `w[P−1−k] + w[P+k]` for the first and `w[P−k] +
    /// w[P+1+k]` for the second: the two share a tap and, with the pair
    /// before, two samples, so three loads serve two products (one output at
    /// a time takes six).
    #[inline(never)]
    fn filter(taps: &[[i32; 4]], even: &[i32], odd: &[i32], dst: &mut [i32], ch: usize) {
        let p = 4 * taps.len();
        let windows = even.windows(2 * p + 1).step_by(2).zip(odd.as_chunks::<2>().0);
        for (d, (w, centre)) in dst.chunks_mut(2 * ch).zip(windows) {
            // Rounded: each product is cut off (−½ on average), so is the
            // half of the centre (−¼).
            let mut a = (centre[0] >> 1) + p as i32 / 2;
            let mut b = (centre[1] >> 1) + p as i32 / 2;
            let (left, right) = w.split_at(p);
            let Some((&mid, right)) = right.split_first() else { return };
            let (mut l1, mut r0) = (mid, mid);
            let sides = left.as_chunks::<4>().0.iter().rev().zip(right.as_chunks::<4>().0);
            for (h, (l, r)) in taps.iter().zip(sides) {
                // Written out, for where the compiler leaves a loop a loop.
                a = mac(a, h[0], l[3].wrapping_add(r0));
                b = mac(b, h[0], l1.wrapping_add(r[0]));
                a = mac(a, h[1], l[2].wrapping_add(r[0]));
                b = mac(b, h[1], l[3].wrapping_add(r[1]));
                a = mac(a, h[2], l[1].wrapping_add(r[1]));
                b = mac(b, h[2], l[2].wrapping_add(r[2]));
                a = mac(a, h[3], l[0].wrapping_add(r[2]));
                b = mac(b, h[3], l[1].wrapping_add(r[3]));
                (l1, r0) = (l[0], r[3]);
            }
            if let Some(d) = d.get_mut(ch) {
                *d = b;
            }
            if let Some(d) = d.first_mut() {
                *d = a;
            }
        }
    }

    /// The outputs of the pairs taken in, to `dst`; returns their number.
    #[inline(never)]
    fn make(&mut self, dst: &mut [i32], ch: usize) -> usize {
        let p = 4 * self.taps.len();
        let made = (*self.new / 2).min(dst.len() / ch);
        *self.new -= 2 * made;
        for (c, (odd, even)) in self.odd.iter_mut().zip(&mut self.even).enumerate().take(ch) {
            Self::filter(self.taps, even, odd, dst.get_mut(c..made * ch).unwrap_or_default(), ch);
            keep(even, made, 2 * p - 1);
            // With the first sample of a pair begun.
            keep(odd, made, p - 1 + *self.new);
        }
        made
    }
}

/// HB81 as a stage, 32 pairs a block.
type Hb81 = HalfBand<20, 71, 51>;
/// HB27 as a stage, 16 pairs a block.
type Hb27 = HalfBand<8, 31, 23>;

/// The decimator: factor 1 (off), 2 or 4.
///
/// RAM: 976 bytes of HB81 runs + 432 bytes of HB27 runs (two channels of
/// `i32`, the past and a block).
#[derive(Debug, Clone)]
pub struct Decimator {
    factor: u8,
    a: Hb27,
    b: Hb81,
}

impl Default for Decimator {
    fn default() -> Self {
        Self::new()
    }
}

impl Decimator {
    #[must_use]
    pub const fn new() -> Self {
        Self { factor: 1, a: Hb27::new(), b: Hb81::new() }
    }

    /// 1, 2 or 4 (anything else is treated as 1). Clears the history.
    pub fn set_factor(&mut self, factor: u8) {
        self.factor = if matches!(factor, 2 | 4) { factor } else { 1 };
        self.reset();
    }

    #[must_use]
    pub fn factor(&self) -> u8 {
        self.factor
    }

    #[must_use]
    pub fn is_active(&self) -> bool {
        self.factor > 1
    }

    pub fn reset(&mut self) {
        (self.a, self.b) = (Hb27::new(), Hb81::new());
    }

    /// Decimate `src` (interleaved frames) into `dst`, Q4.27; returns the output
    /// frame count. `dst` has room for a frame for every `factor` in `src`
    /// and one more.
    #[inline(never)]
    pub fn process(&mut self, mut src: Source<'_>, dst: &mut [i32], channels: usize) -> usize {
        let ch = channels.clamp(1, 2);
        let (mut a, mut b) = (self.a.stage(&HB27_Q32), self.b.stage(&HB81_Q32));
        let (mut out, mut wide) = (0, [0; 32]);
        loop {
            let s = match src {
                Source::I32(s) => s,
                Source::I16(s) => {
                    let n = s.len().min(wide.len()) / ch * ch;
                    for (w, &x) in wide.iter_mut().zip(&s[..n]) {
                        *w = i32::from(x) << 16;
                    }
                    &wide[..n]
                }
            };
            if s.len() < ch {
                break;
            }
            let n = if self.factor == 4 {
                let n = a.take(s, ch, 4);
                // One of its blocks (16 frames) is half of one of `b`'s.
                let mut half = [0; 32];
                let k = a.make(&mut half, ch);
                b.take(&half[..k * ch], ch, 0);
                n
            } else {
                b.take(s, ch, 4)
            };
            if n == 0 {
                break; // `dst` was too short: the blocks are full.
            }
            match &mut src {
                Source::I32(s) => *s = &s[n * ch..],
                Source::I16(s) => *s = &s[n * ch..],
            }
            out += b.make(dst.get_mut(out * ch..).unwrap_or_default(), ch);
        }
        out
    }
}

/// What the decimator reads: left-justified samples of the decoder's block.
#[derive(Debug, Clone, Copy)]
pub enum Source<'a> {
    I16(&'a [i16]),
    I32(&'a [i32]),
}

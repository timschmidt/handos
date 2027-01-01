//! The half-band tables against their documented design, their stop-band
//! attenuation and pass-band ripple, and the decimator's SNR on real
//! signals.

use std::f64::consts::PI;

use hand_dsp::decimate::{Decimator, HB27, HB27_DESIGN, HB81, HB81_DESIGN, Source};
use hand_dsp::fixed::ONE;

/// Modified Bessel function of the first kind, order 0 (power series).
fn i0(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..60 {
        term *= (x / 2.0) * (x / 2.0) / f64::from(k * k);
        sum += term;
    }
    sum
}

/// Odd taps h[2k+1] of a Kaiser-windowed half-band, Q2.30.
fn kaiser_halfband(n: usize, beta: f64) -> Vec<i32> {
    let c = (n - 1) / 2;
    let mut v = Vec::new();
    let mut k = 1;
    while k <= c {
        let x = k as f64;
        let sinc = (PI * x / 2.0).sin() / (PI * x / 2.0);
        let r = 2.0 * (c + k) as f64 / (n - 1) as f64 - 1.0;
        let w = i0(beta * (1.0 - r * r).max(0.0).sqrt()) / i0(beta);
        v.push((0.5 * sinc * w * f64::from(1u32 << 30)).round() as i32);
        k += 2;
    }
    // Trailing zero taps (an N = 4P+1 design's even outermost tap) are not
    // in the table.
    while v.last() == Some(&0) {
        v.pop();
    }
    v
}

#[test]
fn tables_follow_the_documented_design() {
    for (table, (n, beta)) in [(&HB81[..], HB81_DESIGN), (&HB27[..], HB27_DESIGN)] {
        let want = kaiser_halfband(n, f64::from(beta));
        assert_eq!(want.len(), table.len(), "N = {n}");
        for (k, (&w, &t)) in want.iter().zip(table).enumerate() {
            assert!((w - t).abs() <= 1, "N = {n}, tap {k}: {t} vs {w}");
        }
    }
}

/// |H(f)| in dB of the quantised half-band (f as a fraction of its input
/// rate).
fn response_db(table: &[i32], f: f64) -> f64 {
    let w = 2.0 * PI * f;
    let mut re = 0.5;
    for (k, &h) in table.iter().enumerate() {
        re += 2.0 * f64::from(h) / f64::from(1u32 << 30) * (w * (2 * k + 1) as f64).cos();
    }
    20.0 * re.abs().log10()
}

fn band(table: &[i32], f0: f64, f1: f64) -> (f64, f64) {
    let (mut lo, mut hi) = (f64::MAX, f64::MIN);
    for i in 0..=4000 {
        let f = f0 + (f1 - f0) * f64::from(i) / 4000.0;
        let d = response_db(table, f);
        lo = lo.min(d);
        hi = hi.max(d);
    }
    (lo, hi)
}

#[test]
fn stop_band_and_pass_band() {
    // HB81: pass 0 … 0.2125, stop 0.2875 … 0.5.
    let (lo, hi) = band(&HB81, 0.0, 0.2125);
    println!("HB81 pass band ripple {lo:+.6} … {hi:+.6} dB");
    assert!(lo > -0.0002 && hi < 0.0002);
    let (_, stop) = band(&HB81, 0.2875, 0.5);
    println!("HB81 stop band {stop:.1} dB");
    assert!(stop < -93.9);
    // HB27: pass 0 … 0.1125, stop 0.3875 … 0.5.
    let (lo, hi) = band(&HB27, 0.0, 0.1125);
    println!("HB27 pass band ripple {lo:+.6} … {hi:+.6} dB");
    assert!(lo > -0.0001 && hi < 0.0001);
    let (_, stop) = band(&HB27, 0.3875, 0.5);
    println!("HB27 stop band {stop:.1} dB");
    assert!(stop < -100.0);
}

/// Run a stereo sine at `f` Hz (amplitude `amp` of full scale, Q4.27)
/// through a decimator in 64-frame chunks; returns the left output channel.
fn run(factor: u8, rate: f64, f: f64, amp: f64, frames: usize) -> Vec<f64> {
    let mut d = Decimator::new();
    d.set_factor(factor);
    let mut out = Vec::new();
    let mut n = 0;
    while n < frames {
        let (mut src, mut buf) = ([0i32; 128], [0i32; 128]);
        for i in 0..64 {
            let v = (amp * f64::from(ONE) * (2.0 * PI * f * (n + i) as f64 / rate).sin()).round() as i32;
            src[2 * i] = v << 4;
            src[2 * i + 1] = -v << 4;
        }
        let m = d.process(Source::I32(&src), &mut buf, 2);
        for i in 0..m {
            out.push(f64::from(buf[2 * i]) / f64::from(ONE));
            // The right channel (inverted input) is filtered independently.
            // Each of the 20 products is rounded down, for both signs: at
            // most 20 units of Q4.27 apart (−136 dBFS), twice with HB27.
            assert!((buf[2 * i + 1] + buf[2 * i]).abs() <= 30);
        }
        n += 64;
    }
    out
}

/// Fit a sine at `f` (output rate `fs`) and return (amplitude, SNR in dB).
fn fit(y: &[f64], f: f64, fs: f64) -> (f64, f64) {
    let (mut ss, mut sc, mut cc, mut ys, mut yc) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (i, &v) in y.iter().enumerate() {
        let t = 2.0 * PI * f * i as f64 / fs;
        let (s, c) = (t.sin(), t.cos());
        ss += s * s;
        sc += s * c;
        cc += c * c;
        ys += v * s;
        yc += v * c;
    }
    let det = ss * cc - sc * sc;
    let a = (ys * cc - yc * sc) / det;
    let b = (yc * ss - ys * sc) / det;
    let mut err = 0.0;
    let mut sig = 0.0;
    for (i, &v) in y.iter().enumerate() {
        let t = 2.0 * PI * f * i as f64 / fs;
        let m = a * t.sin() + b * t.cos();
        err += (v - m) * (v - m);
        sig += m * m;
    }
    ((a * a + b * b).sqrt(), 10.0 * (sig / err).log10())
}

#[test]
fn decimated_sines_keep_level_and_snr() {
    for (factor, rate) in [(2u8, 96000.0), (2, 88200.0), (4, 192_000.0), (4, 176_400.0)] {
        let out_rate = rate / f64::from(factor);
        for f in [100.0, 1000.0, 6000.0, 15000.0, 18000.0] {
            let y = run(factor, rate, f, 0.9, 32768);
            // Skip the start (filter delay and history fill).
            let (a, snr) = fit(&y[512..], f, out_rate);
            let db = 20.0 * (a / 0.9).log10();
            println!("{factor}× {rate} Hz: {f} Hz level {db:+.5} dB, SNR {snr:.1} dB");
            assert!(db.abs() < 0.001, "level {db}");
            assert!(snr > 110.0, "SNR {snr}");
        }
    }
}

#[test]
fn stop_band_signals_are_removed() {
    // Frequencies whose aliases would land in the audio band.
    for (factor, rate, f) in
        [(2u8, 96000.0, 30000.0), (2, 96000.0, 40000.0), (4, 192_000.0, 30000.0), (4, 192_000.0, 80000.0)]
    {
        let y = run(factor, rate, f, 0.9, 32768);
        let rms = (y[512..].iter().map(|v| v * v).sum::<f64>() / (y.len() - 512) as f64).sqrt();
        let db = 20.0 * (rms * 2f64.sqrt() / 0.9).log10();
        println!("{factor}× {rate} Hz: {f} Hz → {db:.1} dB");
        assert!(db < -93.0, "{f} Hz leaks at {db} dB");
    }
}

/// xorshift32.
fn rng(s: &mut u32) -> u32 {
    *s ^= *s << 13;
    *s ^= *s >> 17;
    *s ^= *s << 5;
    *s
}

/// One stage by the definition, in full precision: `y[m] = Σ h[k]·x[2m+1−k]`
/// (output after every second frame), Q4.27 in and out.
fn direct(taps: &[i32], x: &[f64]) -> Vec<f64> {
    let past = 2 * taps.len() as i64 - 1;
    let at = |i: i64| usize::try_from(i).map_or(0.0, |i| x[i]);
    (0..x.len() as i64 / 2)
        .map(|m| {
            let c = 2 * m + 1 - past;
            let pairs = taps.iter().zip((1..).step_by(2)).map(|(&h, k)| f64::from(h) * (at(c - k) + at(c + k)));
            0.5 * at(c) + pairs.sum::<f64>() / f64::from(1 << 30)
        })
        .collect()
}

/// `src` in pieces of the lengths `next` gives (frames), interleaved out.
fn pieces(factor: u8, ch: usize, src: &[i32], mut next: impl FnMut() -> usize) -> Vec<i32> {
    let mut d = Decimator::new();
    d.set_factor(factor);
    let (mut out, mut at) = (Vec::new(), 0);
    while at < src.len() {
        let n = (next() * ch).min(src.len() - at);
        let mut dst = vec![0; n / usize::from(factor) + 2 * ch];
        let made = d.process(Source::I32(&src[at..at + n]), &mut dst, ch);
        out.extend_from_slice(&dst[..made * ch]);
        at += n;
    }
    out
}

/// Full-scale noise and a full-scale square wave (the filters overshoot on
/// it) against the definition: what the 32-bit products lose is under 12
/// units of Q4.27 a stage (−141 dBFS) and under −150 dBFS rms; nothing
/// clips or wraps.
#[test]
fn output_is_the_definition_to_24_bits() {
    let mut s = 7;
    for ch in [1, 2] {
        let src: Vec<i32> = (0..8192 * ch)
            .map(|i| if i < 4096 * ch { rng(&mut s) as i32 } else { [i32::MIN, i32::MAX][i / ch / 37 % 2] })
            .collect();
        for factor in [2u8, 4] {
            let got = pieces(factor, ch, &src, || 64);
            assert_eq!(got.len(), src.len() / usize::from(factor));
            let (mut worst, mut sum, mut peak) = (0f64, 0f64, 0f64);
            for c in 0..ch {
                let x: Vec<f64> = src.iter().skip(c).step_by(ch).map(|&x| f64::from(x >> 4)).collect();
                // (HB27 has here an eighth pair of zeros.)
                let hb27: [i32; 8] = core::array::from_fn(|k| HB27.get(k).copied().unwrap_or(0));
                let want = if factor == 4 { direct(&HB81, &direct(&hb27, &x)) } else { direct(&HB81, &x) };
                for (&g, w) in got.iter().skip(c).step_by(ch).zip(want) {
                    let e = f64::from(g) - w;
                    worst = worst.max(e.abs());
                    sum += e * e;
                    peak = peak.max(w.abs());
                }
            }
            let rms = 20.0 * ((sum / got.len() as f64).sqrt() / f64::from(ONE)).log10();
            println!("{factor}x {ch} ch: worst {worst:.1}, rms {rms:.1} dBFS, peak {:.3}", peak / f64::from(ONE));
            assert!(worst < f64::from(factor / 2) * 12.0 && rms < -150.0);
            assert!(peak > 1.05 * f64::from(ONE), "the overshoot is in the test");
        }
    }
}

/// Any split of a stream into calls gives the same samples: odd lengths,
/// single frames, empty calls, longer than a block.
#[test]
fn any_split_gives_the_same_output() {
    let mut s = 99;
    let src: Vec<i32> = (0..6000).map(|_| rng(&mut s) as i32).collect();
    for ch in [1, 2] {
        for factor in [2u8, 4] {
            let whole = pieces(factor, ch, &src, || src.len());
            assert_eq!(whole.len() / ch, src.len() / ch / usize::from(factor));
            for n in [1, 2, 3, 5, 31, 63, 64, 65, 128, 129, 1000] {
                assert_eq!(pieces(factor, ch, &src, || n), whole, "{factor}x {ch} ch, {n} frames a call");
            }
            for seed in 1..50 {
                let mut s = seed;
                assert_eq!(pieces(factor, ch, &src, || rng(&mut s) as usize % 200), whole, "seed {seed}");
            }
        }
    }
}

/// Silence and a signal of one 24-bit step stay what they are: no offset
/// from cutting the products off beyond 10 units of Q4.27 a stage (−142 dBFS,
/// two bits below a 24-bit step), and no noise.
#[test]
fn no_offset_and_no_idle_noise() {
    for level in [0, 1 << 8, -(1 << 8)] {
        for factor in [2u8, 4] {
            let out = pieces(factor, 2, &vec![level; 8192], || 64);
            let tail = &out[1000..];
            assert!(tail.iter().all(|&y| y == tail[0]), "constant in, constant out");
            assert!((tail[0] - (level >> 4)).abs() <= 10 * i32::from(factor / 2), "{level}: {}", tail[0]);
        }
    }
}

/// The pass band to 20 kHz (the target): flat at 96 and 192 kHz;
/// at 88.2 and 176.4 kHz the output's half rate is 22.05 kHz and the filter
/// (81 taps) begins to fall at 18.7 kHz.
#[test]
fn level_at_20_khz() {
    for (rate, f, least) in [(96_000.0, 20_000.0, -0.0002), (88_200.0, 18_700.0, -0.0002), (88_200.0, 20_000.0, -0.6)] {
        let db = response_db(&HB81, f / rate);
        println!("{rate} Hz: {f} Hz {db:+.4} dB, its image {:.1} dB", response_db(&HB81, 0.5 - f / rate));
        assert!(db > least && db < 0.0002, "{db}");
    }
}

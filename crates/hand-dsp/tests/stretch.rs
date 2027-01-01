//! The time stretch: tempo over a minute, pitch, distortion, level,
//! transients, the position's time line, gapless joins and ends, and
//! independence of block sizes. `cargo test -p hand-dsp --test stretch --
//! --nocapture` prints the measured tables.

use std::f64::consts::PI;

use hand_dsp::Stretch;
use hand_dsp::stretch::{Plan, STATE_BYTES, STATE_MIN};

const SPEEDS: [u16; 8] = [50, 75, 90, 100, 110, 125, 150, 200];
const RATES: [u32; 7] = [8_000, 11_025, 16_000, 22_050, 32_000, 44_100, 48_000];

thread_local! {
    /// The state's size for [`stretch`].
    static MEM: std::cell::Cell<usize> = const { std::cell::Cell::new(STATE_BYTES) };
}

/// A new state of `MEM` bytes.
fn blank() -> Stretch<'static> {
    let mem = vec![0u32; MEM.get() / 4].leak();
    Stretch::new_in(bytemuck::cast_slice_mut(mem)).unwrap()
}

fn stretch(rate: u32, ch: usize, speed: u16) -> Stretch<'static> {
    let mut s = blank();
    assert!(s.set_format(rate, ch));
    s.set_speed(speed);
    s
}

/// Everything `s` makes of `x`, pushed in blocks of `block` frames and
/// pulled `piece` frames at a time; without the end.
fn feed(s: &mut Stretch<'_>, x: &[i16], ch: usize, block: usize, piece: usize) -> Vec<i16> {
    let mut out = Vec::new();
    let mut buf = vec![0i16; piece * ch];
    for b in x.chunks(block * ch) {
        let mut at = 0;
        let mut idle = 0;
        while at < b.len() {
            let n = s.push(&b[at..]);
            at += n;
            let mut got = 0;
            loop {
                let k = s.pull(&mut buf);
                out.extend_from_slice(&buf[..k]);
                got += k;
                if k < buf.len() {
                    break;
                }
            }
            idle = if n == 0 && got == 0 { idle + 1 } else { 0 };
            assert!(idle < 2, "neither takes source nor gives output");
        }
    }
    out
}

fn finish(s: &mut Stretch<'_>, ch: usize) -> Vec<i16> {
    s.end();
    let mut out = Vec::new();
    let mut buf = vec![0i16; 100 * ch];
    loop {
        let k = s.pull(&mut buf);
        out.extend_from_slice(&buf[..k]);
        if k < buf.len() {
            assert!(s.is_empty());
            return out;
        }
    }
}

fn run(x: &[i16], rate: u32, ch: usize, speed: u16) -> Vec<i16> {
    let mut s = stretch(rate, ch, speed);
    let mut y = feed(&mut s, x, ch, 1152, 256);
    y.extend(finish(&mut s, ch));
    y
}

fn sine(rate: u32, ch: usize, f: f64, amp: f64, frames: usize) -> Vec<i16> {
    (0..frames)
        .flat_map(|i| {
            let v = (amp * 32767.0 * (2.0 * PI * f * i as f64 / f64::from(rate)).sin()).round() as i16;
            std::iter::repeat_n(v, ch)
        })
        .collect()
}

struct Lcg(u32);
impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        f64::from((self.0 >> 8) as i32 - (1 << 23)) / f64::from(1 << 23)
    }
}

/// Something like speech: a glottal pulse train with a moving pitch around
/// `f0` through three formants, syllables of 250 ms with pauses, breath.
fn voice(rate: u32, f0: f64, secs: f64) -> Vec<f64> {
    let r = f64::from(rate);
    let n = (secs * r) as usize;
    let mut rng = Lcg(7);
    let (mut ph, mut z) = (0.0f64, [[0.0f64; 2]; 3]);
    let forms = [(650.0, 90.0), (1150.0, 110.0), (2500.0, 160.0)];
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f64 / r;
        ph += f0 * (1.0 + 0.12 * (2.0 * PI * 0.7 * t).sin()) / r;
        let pulse = if ph >= 1.0 {
            ph -= 1.0;
            1.0
        } else {
            0.0
        };
        let syl = (t / 0.25).fract();
        let env = if syl < 0.8 { (PI * syl / 0.8).sin() } else { 0.0 };
        let mut x = pulse * env + 0.004 * rng.next() * env;
        for (k, &(f, bw)) in forms.iter().enumerate() {
            let q = (-PI * bw / r).exp();
            let y = x + 2.0 * q * (2.0 * PI * f / r).cos() * z[k][0] - q * q * z[k][1];
            z[k] = [y, z[k][0]];
            x = y * (1.0 - q);
        }
        out.push(x);
    }
    let peak = out.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    out.iter().map(|v| v / peak * 0.7).collect()
}

/// Something like music: a bass, a chord, an ostinato with decaying notes,
/// a hi-hat, slightly different left and right.
fn music(rate: u32, secs: f64) -> Vec<i16> {
    let r = f64::from(rate);
    let mut rng = Lcg(3);
    let mut out = Vec::new();
    for i in 0..(secs * r) as usize {
        let t = i as f64 / r;
        let note = [220.0, 277.18, 329.63, 440.0][(t / 0.25) as usize % 4];
        let env = (-(t % 0.25) * 9.0).exp();
        let hat = (-(t % 0.125) * 90.0).exp() * rng.next();
        let bass = (2.0 * PI * 55.0 * t).sin() * 0.25 + (2.0 * PI * 110.0 * t).sin() * 0.08;
        let lead = (2.0 * PI * note * t).sin() + 0.4 * (4.0 * PI * note * t).sin();
        let pad = (2.0 * PI * 164.81 * t).sin() + (2.0 * PI * 246.94 * t).sin();
        for side in [0.8, 1.2] {
            let v = bass + 0.2 * env * lead * side + 0.06 * pad * (2.0 - side) + 0.06 * hat;
            out.push((v * 32767.0) as i16);
        }
    }
    out
}

fn left(x: &[i16], ch: usize) -> Vec<f64> {
    x.chunks_exact(ch).map(|f| f64::from(f[0]) / 32768.0).collect()
}

fn rms_db(x: &[i16]) -> f64 {
    let e: f64 = x.iter().map(|&v| (f64::from(v) / 32768.0).powi(2)).sum();
    10.0 * (e / x.len() as f64).log10()
}

/// The best fitting sine near `f` over `x`: (energy of the rest over the
/// energy of the sine, dB).
fn residual_db(x: &[f64], rate: f64, f: f64) -> f64 {
    let (mut c, mut s, mut cc, mut ss, mut cs) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (i, &v) in x.iter().enumerate() {
        let (b, a) = (2.0 * PI * f * i as f64 / rate).sin_cos();
        c += v * a;
        s += v * b;
        cc += a * a;
        ss += b * b;
        cs += a * b;
    }
    let d = cc * ss - cs * cs;
    let (a, b) = ((c * ss - s * cs) / d, (s * cc - c * cs) / d);
    let (mut e, mut p) = (0.0, 0.0);
    for (i, &v) in x.iter().enumerate() {
        let (q, w) = (2.0 * PI * f * i as f64 / rate).sin_cos();
        let y = a * w + b * q;
        e += (v - y).powi(2);
        p += y * y;
    }
    10.0 * (e / p).log10()
}

/// The mean frequency of a tone in `x` near `f`: the mean phase step of the
/// analytic signal at `f` over windows of 50 ms, median (a cut's phase step
/// spoils its own window only).
fn tone_hz(x: &[f64], rate: f64, f: f64) -> f64 {
    let w = (rate * 0.05) as usize;
    let mut fs = Vec::new();
    for b in x.windows(2 * w).step_by(w / 2) {
        let ph = |from: usize| {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, &v) in b[from..from + w].iter().enumerate() {
                let h = 0.5 - 0.5 * (2.0 * PI * i as f64 / w as f64).cos();
                let (s, c) = (2.0 * PI * f * (from + i) as f64 / rate).sin_cos();
                re += v * c * h;
                im -= v * s * h;
            }
            im.atan2(re)
        };
        let d = (ph(w) - ph(0) + 3.0 * PI).rem_euclid(2.0 * PI) - PI;
        fs.push(f + d / (2.0 * PI * w as f64 / rate));
    }
    fs.sort_by(f64::total_cmp);
    fs[fs.len() / 2]
}

#[test]
fn state_is_4_kib() {
    assert_eq!(STATE_BYTES, 4096);
    for rate in RATES {
        for ch in [1, 2] {
            for sp in SPEEDS {
                let p = Plan::new(rate, ch, sp);
                if sp >= 100 {
                    assert_eq!((p.hop + p.overlap) as u32, rate * 17 / 1000 + rate * 3 / 1000, "20 ms windows");
                }
            }
        }
    }
}

/// 1× changes no sample (and the setting's 1× does not use the stage at
/// all).
#[test]
fn normal_speed_is_bit_exact() {
    let x = music(44_100, 2.0);
    assert_eq!(run(&x, 44_100, 2, 100), x);
}

/// A minute at every speed, rate and channel count: the length is the
/// source's over the speed, within the last piece (≤ 50 ms); the tempo
/// itself (output against the position's time line) is exact to a frame
/// all the way.
#[test]
fn tempo_over_a_minute() {
    for (rate, ch) in [(44_100u32, 2usize), (48_000, 2), (44_100, 1), (22_050, 1)] {
        let mono = voice(rate, 120.0, 60.0);
        let x: Vec<i16> = mono.iter().flat_map(|&v| std::iter::repeat_n((v * 32767.0) as i16, ch)).collect();
        for sp in SPEEDS {
            let mut s = stretch(rate, ch, sp);
            let (mut pushed, mut out) = (0usize, 0usize);
            let mut worst = 0.0f64;
            for b in x.chunks(1152 * ch) {
                let mut at = 0;
                while at < b.len() {
                    at += s.push(&b[at..]);
                    let mut buf = [0i16; 512];
                    let mut k = usize::MAX;
                    while k != 0 {
                        k = s.pull(&mut buf[..256 * ch]);
                        out += k / ch;
                    }
                    let pos = (pushed + at) as f64 / ch as f64 - f64::from(s.pending());
                    worst = worst.max((pos - out as f64 * f64::from(sp) / 100.0).abs());
                }
                pushed += b.len();
            }
            out += finish(&mut s, ch).len() / ch;
            let want = x.len() as f64 / ch as f64 * 100.0 / f64::from(sp);
            let err_ms = (out as f64 - want) * 1000.0 / f64::from(rate);
            println!(
                "{rate} Hz {ch} ch {sp:>3} %: length {err_ms:+.2} ms of {:.2} s, position within {worst:.2} frames",
                want / f64::from(rate)
            );
            assert!(err_ms.abs() <= 50.0, "{rate} {ch} {sp}: {err_ms} ms");
            assert!(worst <= 2.0, "{rate} {ch} {sp}: position off by {worst} frames");
        }
    }
}

/// Tones keep their pitch to a cent and their level, and what is added
/// (THD+N over 100 ms, the median window) stays more than 20 dB under them
/// at every speed; a tone below 1 / the search range is only printed.
#[test]
fn tones_keep_pitch_and_level() {
    for (rate, ch) in [(44_100u32, 2usize), (48_000, 2), (44_100, 1)] {
        let r = f64::from(rate);
        for f in [50.0, 60.0, 80.0, 100.0, 220.0, 440.0, 997.0, 3150.0, 8000.0] {
            let x = sine(rate, ch, f, 0.5, rate as usize * 3);
            let mut line = format!("{rate} Hz {ch} ch {f:>5} Hz:");
            for sp in SPEEDS {
                let y = run(&x, rate, ch, sp);
                let l = left(&y, ch);
                let mid = &l[rate as usize / 4..l.len() - rate as usize / 4];
                let cents = 1200.0 * (tone_hz(mid, r, f) / f).log2();
                let mut rest: Vec<f64> = mid.chunks_exact(rate as usize / 10).map(|w| residual_db(w, r, f)).collect();
                rest.sort_by(f64::total_cmp);
                let thd = rest[rest.len() / 2];
                let lev = rms_db(&y) - rms_db(&x);
                line += &format!(" {sp}%[{cents:+.2}c {thd:.0}dB {lev:+.2}dB]");
                let range = Plan::new(rate, ch, sp).seek as f64 / r;
                if f * range > 1.05 {
                    assert!(cents.abs() <= 1.0, "{line}");
                    assert!(thd <= -20.0, "{line}");
                    assert!(lev.abs() <= 0.1, "{line}");
                }
            }
            println!("{line}");
        }
    }
}

/// Clicks (2 ms bursts, four a second) stay clicks: they come out once, at
/// full level, within 45 ms of their place in time (the range, and what was
/// owed while the cut waited). Before the onsets were watched 15 of 40 were
/// lost at 2× and 39 of 40 heard twice at 0.5×.
#[test]
fn transients() {
    let rate = 44_100u32;
    let n = 40usize;
    for sp in SPEEDS {
        let mut rng = Lcg(11);
        let every = rate as usize / 4;
        let mut x = vec![0i16; n * every * 2];
        for k in 0..n {
            for i in 0..88 {
                let v = (rng.next() * 20_000.0) as i16;
                let at = (k * every + every / 2 + 37 * k % 400 + i) * 2;
                x[at] = v;
                x[at + 1] = v;
            }
        }
        let y = left(&run(&x, rate, 2, sp), 2);
        let (mut lost, mut again, mut worst_db, mut worst_ms) = (0, 0, 0.0f64, 0.0f64);
        for k in 0..n {
            let src = (k * every + every / 2 + 37 * k % 400) as f64;
            let want = src * 100.0 / f64::from(sp);
            let half = (0.05 * f64::from(rate)) as usize;
            let from = want as usize - half;
            let win = &y[from..(from + 2 * half).min(y.len())];
            // Energy per ms against the click's own.
            let burst = |s: &[f64]| s.iter().map(|v| v * v).sum::<f64>();
            let own = burst(&left(&x[src as usize * 2..(src as usize + 88) * 2], 2));
            let e: Vec<f64> = (0..win.len() - 88).step_by(11).map(|i| burst(&win[i..i + 88])).collect();
            let top = (0..e.len()).max_by(|&a, &b| e[a].total_cmp(&e[b])).unwrap();
            let db = 10.0 * (e[top] / own).log10();
            worst_db = worst_db.min(db);
            worst_ms = worst_ms.max(((top * 11 + from) as f64 - want).abs() * 1000.0 / f64::from(rate));
            lost += usize::from(db < -6.0);
            again +=
                usize::from((0..e.len()).any(|i| i.abs_diff(top) * 11 > 176 && 10.0 * (e[i] / own).log10() > -6.0));
        }
        println!("{sp:>3} %: {lost} lost, {again} repeated of {n}; weakest {worst_db:+.1} dB, off by {worst_ms:.1} ms");
        // One click close behind another cut's landing can still go at 2×,
        // and slower one next to a forced cut is heard twice.
        assert!(lost <= usize::from(sp == 200), "{sp}: {lost} lost");
        assert!(again <= if sp == 50 { 6 } else { 2 }, "{sp}: {again} repeated");
        assert!(lost > 0 || (worst_db > -1.0 && worst_ms <= 45.0), "{sp}: {worst_db} dB, {worst_ms} ms");
    }
}

#[test]
fn level_and_peak_of_music_and_voice() {
    for (name, x) in [
        ("music", music(44_100, 10.0)),
        ("voice", { voice(44_100, 110.0, 10.0).iter().flat_map(|&v| [(v * 32767.0) as i16; 2]).collect() }),
    ] {
        let peak = x.iter().map(|v| v.unsigned_abs()).max().unwrap();
        for sp in SPEEDS {
            let mut s = stretch(44_100, 2, sp);
            let y = feed(&mut s, &x, 2, 1152, 256);
            let d = rms_db(&y) - rms_db(&x);
            let cuts = f64::from(s.take_cuts()) / (y.len() as f64 / 88_200.0);
            println!("{name} {sp:>3} %: level {d:+.2} dB, {cuts:.1} cuts/s");
            assert!(d.abs() <= 0.5, "{name} {sp}: {d} dB");
            // Packed, the side has an error of its own.
            let peak = if s.packed() { peak + peak / 50 } else { peak };
            assert!(y.iter().all(|v| v.unsigned_abs() <= peak), "{name} {sp}: over the source's peak");
        }
    }
}

/// What comes out does not depend on how the source is cut into blocks nor
/// on how much is pulled at a time (a decoder's 1,152 frames, FLAC's 4,096,
/// the firmware's pieces of 256). Found while building it (2026-12-25):
/// frames of the gap jumped over at 2× were kept when the same push had
/// made room for them, every few hops the sound jumped by the block size.
#[test]
fn regress_stretch_block_sizes_give_the_same() {
    let x = music(48_000, 3.0);
    for sp in SPEEDS {
        let mut s = stretch(48_000, 2, sp);
        let want = feed(&mut s, &x, 2, 256, 256);
        for (block, piece) in [(1, 1), (7, 3), (256, 256), (1152, 256), (1152, 64), (4096, 1000), (50_000, 97)] {
            let mut s = stretch(48_000, 2, sp);
            let y = feed(&mut s, &x, 2, block, piece);
            let n = y.len().min(want.len());
            assert!(y.len().abs_diff(want.len()) <= 2 * 2 * 48 * 20, "{sp} {block} {piece}");
            assert!(y[..n] == want[..n], "{sp} % in blocks of {block}, pieces of {piece}");
        }
    }
}

/// Speeds changed at any moment: never stuck, no step in the sound larger
/// than the source's own (a tone's), and the position's line goes on.
#[test]
fn speed_changes_while_playing() {
    let x = sine(44_100, 2, 220.0, 0.5, 44_100 * 20);
    let own = x.chunks(2).zip(x[2..].chunks(2)).map(|(a, b)| (i32::from(a[0]) - i32::from(b[0])).abs()).max();
    let mut rng = Lcg(5);
    let mut s = stretch(44_100, 2, 100);
    let (mut y, mut last, mut pushed) = (Vec::new(), 0i64, 0i64);
    for b in x.chunks(2 * 700) {
        s.set_speed(SPEEDS[((rng.next().abs() * 8.0) as usize).min(7)]);
        y.extend(feed(&mut s, b, 2, 700, 128));
        pushed += b.len() as i64 / 2;
        let pos = pushed - i64::from(s.pending());
        assert!(pos >= last, "the position went back: {last} -> {pos}");
        last = pos;
    }
    y.extend(finish(&mut s, 2));
    let step = y.chunks(2).zip(y[2..].chunks(2)).map(|(a, b)| (i32::from(a[0]) - i32::from(b[0])).abs()).max();
    assert!(step.unwrap() <= own.unwrap() + own.unwrap() / 2, "{step:?} against {own:?}");
}

/// Back to 1×: once past the last cut the stage can be left ([`Stretch::
/// is_plain`], `end`), and the source goes on after what it held without a
/// seam, sample for sample.
#[test]
fn back_to_normal_without_a_seam() {
    let x = music(44_100, 4.0);
    for sp in SPEEDS {
        let mut s = stretch(44_100, 2, sp);
        let half = x.len() / 2 / 2304 * 2304;
        let mut y = feed(&mut s, &x[..half], 2, 1152, 256);
        s.set_speed(100);
        let mut at = half;
        while !s.is_plain() {
            y.extend(feed(&mut s, &x[at..at + 512], 2, 256, 256));
            at += 512;
            assert!(at < half + 44_100, "{sp}: never plain");
        }
        let pend = s.pending();
        let rest = finish(&mut s, 2);
        assert_eq!(s.pending(), 0);
        // The held frames are the last ones pushed (the piece may be up to
        // the search range off the nominal place).
        assert_eq!(rest, x[at - rest.len()..at], "{sp}");
        assert!((rest.len() as i32 / 2 - pend).abs() <= 44 * 18, "{sp}");
    }
}

/// A gapless join: the next track's samples simply follow, so the output is
/// that of the two in one file; a seek ([`Stretch::reset`]) starts at the
/// first sample pushed.
#[test]
fn gapless_and_reset() {
    let x = music(44_100, 4.0);
    let (a, b) = x.split_at(2 * 77_777);
    let mut s = stretch(44_100, 2, 125);
    let mut y = feed(&mut s, a, 2, 1152, 256);
    assert!(s.set_format(44_100, 2), "the same format keeps what is held");
    y.extend(feed(&mut s, b, 2, 1152, 256));
    y.extend(finish(&mut s, 2));
    assert_eq!(y, run(&x, 44_100, 2, 125));
    let mut s = stretch(44_100, 2, 150);
    feed(&mut s, a, 2, 1152, 256);
    s.reset();
    assert!(s.is_empty() && s.pending() == 0);
    assert_eq!(feed(&mut s, b, 2, 1152, 256)[..600], b[..600]);
}

/// Streams shorter than a window, silence, full scale, and formats it does
/// not take.
#[test]
fn edges() {
    for sp in SPEEDS {
        for n in [0usize, 1, 100, 131, 749, 750, 1012, 2000, 3000] {
            let x = sine(44_100, 2, 300.0, 1.0, n);
            let y = run(&x, 44_100, 2, sp);
            let want = n * 100 / usize::from(sp);
            assert!((y.len() / 2).abs_diff(want) <= 44 * 35, "{sp} {n}: {}", y.len() / 2);
            assert!(n == 0 || !y.is_empty());
        }
        assert!(run(&vec![0; 40_000], 44_100, 2, sp).iter().all(|&v| v == 0));
        let square: Vec<i16> = (0..40_000).map(|i| if (i / 2) % 100 < 50 { i16::MIN } else { i16::MAX }).collect();
        let _ = run(&square, 44_100, 2, sp);
    }
    let mut s = blank();
    assert!(!s.set_format(96_000, 2) && !s.set_format(44_100, 3) && !s.set_format(4_000, 1));
    assert_eq!((s.push(&[1; 64]), s.pull(&mut [0; 64])), (0, 0));
}

/// Anything in any order (formats, speeds, block sizes, noise, silence and
/// full scale, ends and seeks): never a panic, never stuck, nothing written
/// past what is returned.
#[test]
fn random_use() {
    let mut rng = Lcg(77);
    let mut pick = |n: usize| ((rng.next().abs() * n as f64) as usize).min(n - 1);
    for _ in 0..60 {
        let mut s = blank();
        let (mut pushed, mut pulled) = (0usize, 0usize);
        for _ in 0..400 {
            match pick(40) {
                0 => {
                    let rate = [8000, 11_025, 16_000, 22_050, 32_000, 44_100, 48_000, 96_000][pick(8)];
                    s.set_format(rate, 1 + pick(3));
                }
                1 => s.reset(),
                2 => s.end(),
                3..=6 => s.set_speed(50 + pick(151) as u16),
                _ => {}
            }
            let amp = [0usize, 30, 3000, 65_536][pick(4)];
            let x: Vec<i16> = (0..pick(3000) * 2).map(|_| (pick(amp.max(1)) as i32 - amp as i32 / 2) as i16).collect();
            let took = s.push(&x);
            assert!(took <= x.len());
            pushed += took;
            let mut y = vec![0x55AA; pick(600) * 2];
            let n = s.pull(&mut y);
            assert!(y[n..].iter().all(|&v| v == 0x55AA));
            pulled += n;
            assert!((0..=6000).contains(&s.pending().max(0)), "{}", s.pending());
        }
        s.end();
        let mut y = vec![0; 512];
        let mut left = 100;
        while s.pull(&mut y) > 0 {
            left -= 1;
            assert!(left > 0, "the end never comes");
        }
        assert!(pushed == 0 || pulled > 0 || pushed < 6000);
    }
}

/// A stretch placed in borrowed bytes: at their end, aligned, found again
/// from any slice with the same end, `None` when they are too few.
#[test]
fn place_in_borrowed_memory() {
    let mut mem = vec![0xA5u8; 5000];
    assert!(Stretch::find(&mut mem).is_none(), "garbage");
    for len in [5000, STATE_BYTES, 3001, STATE_MIN + 3] {
        for off in 0..4 {
            let m = &mut mem[off..off + len.min(4990)];
            let mut s = Stretch::new_in(m).unwrap();
            assert!(s.is_empty() && s.speed() == 100);
            assert!(s.set_format(44_100, 2));
            let n = s.push(&[7; 400]);
            assert_eq!(n, 400);
            let mut again = Stretch::find(m).unwrap();
            assert_eq!((again.channels(), again.pending()), (2, 200));
            again.end();
            let mut out = [0; 500];
            assert_eq!(again.pull(&mut out), 400);
            assert_eq!(out[..400], [7; 400]);
        }
    }
    assert!(Stretch::new_in(&mut mem[..STATE_MIN - 1]).is_none());
    // A state with less memory after it than it has (the next track's
    // decoder needs more: the firmware plays the state out first); a small
    // one in more.
    assert!(Stretch::new_in(&mut mem[..4800]).is_some());
    assert!(Stretch::find(&mut mem[4800 - 2352..4800]).is_none());
    assert!(Stretch::new_in(&mut mem[4800 - 2352..4800]).is_some());
    assert!(Stretch::find(&mut mem[..4800]).is_some());
}

/// How far each period of `x` (mono) is from the one before it, dB of its
/// energy: a join that does not fit shows. The lag is the best within 15 %
/// of `period`.
fn roughness_db(x: &[f64], period: usize) -> f64 {
    let (mut e, mut d) = (0.0, 0.0);
    let (lo, hi) = (period * 85 / 100, period * 115 / 100);
    let mut at = hi;
    while at + period <= x.len() {
        let a = &x[at..at + period];
        let own: f64 = a.iter().map(|v| v * v).sum();
        if own > 1e-4 * period as f64 {
            e += own;
            d += (lo..=hi)
                .step_by(2)
                .map(|l| {
                    4.0 * a
                        .iter()
                        .step_by(4)
                        .zip(x[at - l..].iter().step_by(4))
                        .map(|(a, b)| (a - b) * (a - b))
                        .sum::<f64>()
                })
                .fold(f64::MAX, f64::min);
        }
        at += period;
    }
    10.0 * (d / e + 1e-12).log10()
}

/// The state beside Opus in stereo ([`STATE_MIN`]) against the full one:
/// voices of low and high pitch, the image of stereo music.
#[test]
fn small_state_against_the_full_one() {
    let voices = [75.0, 85.0, 100.0, 120.0, 150.0, 200.0, 250.0];
    println!("48 kHz stereo, roughness of a voice in dB (source, full state, small state)");
    for f0 in voices {
        let v = voice(48_000, f0, 4.0);
        let x: Vec<i16> = v.iter().flat_map(|&s| [(s * 32767.0) as i16; 2]).collect();
        let period = (48_000.0 / f0) as usize;
        let mut line = format!("{f0:5} Hz: {:6.1} |", roughness_db(&v, period));
        for sp in [75, 125, 150, 200] {
            let [full, small] = [STATE_BYTES, STATE_MIN].map(|mem| {
                MEM.set(mem);
                roughness_db(&left(&run(&x, 48_000, 2, sp), 2), period)
            });
            line += &format!(" {full:6.1} {small:6.1}");
            assert!(small < full + 1.5, "{f0} Hz at {sp} %: {small} dB, the full state {full} dB");
            line += " |";
        }
        println!("{line}");
    }
    let x = music(48_000, 4.0);
    for mem in [STATE_BYTES, STATE_MIN] {
        MEM.set(mem);
        let mut s = stretch(48_000, 2, 150);
        println!("{mem}: packed {} plan {:?}", s.packed(), Plan::in_bytes(mem, 48_000, 2, 150).0);
        // At 1× through the state: what the packing alone does.
        s.set_speed(100);
        let mut y = feed(&mut s, &x, 2, 960, 256);
        y.extend(finish(&mut s, 2));
        let err: f64 = x.iter().zip(&y).map(|(a, b)| f64::from(a - b).powi(2)).sum();
        let own: f64 = x.iter().map(|&a| f64::from(a).powi(2)).sum();
        let db = 10.0 * (err / own + 1e-12).log10();
        println!("  1x: error {db:.1} dB");
        assert!(db < -50.0);
    }
}

/// Everything above in the small state.
#[test]
fn small_state_passes_the_rest() {
    let tests: [(&str, fn()); 7] = [
        ("tempo", tempo_over_a_minute),
        ("transients", transients),
        ("level", level_and_peak_of_music_and_voice),
        ("block sizes", regress_stretch_block_sizes_give_the_same),
        ("changes", speed_changes_while_playing),
        ("edges", edges),
        ("random", random_use),
    ];
    for (name, t) in tests {
        println!("-- {name}, {STATE_MIN} B");
        MEM.set(STATE_MIN);
        t();
    }
}

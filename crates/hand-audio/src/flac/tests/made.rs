//! Streams made here, from their samples: every way of coding a subframe,
//! every code of the frame header. The encoder works from RFC 9639's
//! formulas (prediction from the samples themselves), so what the decoder
//! must give back is known without another decoder.

use std::vec::Vec;

use crate::crc::{crc8, crc16};

use super::*;

#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Bits {
    fn put(&mut self, v: i64, n: u32) {
        for i in (0..n).rev() {
            self.acc = self.acc << 1 | (v >> i & 1) as u64;
            self.n += 1;
            if self.n == 8 {
                self.out.push(self.acc as u8);
                (self.acc, self.n) = (0, 0);
            }
        }
    }

    fn unary(&mut self, zeros: u32) {
        (0..zeros).for_each(|_| self.put(0, 1));
        self.put(1, 1);
    }

    fn align(&mut self) {
        while self.n > 0 {
            self.put(0, 1);
        }
    }
}

/// How a residual is written.
#[derive(Debug, Clone, Copy)]
struct Rice {
    wide: bool,
    porder: u32,
    /// This partition with plain numbers.
    escape: Option<usize>,
}

const RICE: Rice = Rice { wide: false, porder: 0, escape: None };

#[derive(Debug, Clone)]
enum Sub {
    Constant,
    Verbatim,
    Fixed(usize, Rice),
    /// Coefficients, their precision, the shift.
    Lpc(Vec<i32>, u32, i32, Rice),
}

impl Bits {
    fn residual(&mut self, res: &[i32], bs: usize, order: usize, rice: Rice) {
        self.put(i64::from(rice.wide), 2);
        self.put(i64::from(rice.porder), 4);
        let plen = bs >> rice.porder;
        let mut at = 0;
        for p in 0..1 << rice.porder {
            let part = &res[at..at + plen - if p == 0 { order } else { 0 }];
            at += part.len();
            let bits = if rice.wide { 5 } else { 4 };
            if rice.escape == Some(p) {
                let n = part.iter().map(|&x| 33 - (x ^ x >> 31).leading_zeros()).max().unwrap_or(0);
                self.put(-1, bits);
                self.put(i64::from(n), 5);
                part.iter().for_each(|&x| self.put(i64::from(x), n));
                continue;
            }
            let zigzag = |x: i32| (x << 1 ^ x >> 31) as u32;
            let mean = part.iter().map(|&x| u64::from(zigzag(x))).sum::<u64>() / part.len().max(1) as u64;
            let k = (64 - mean.leading_zeros()).min((1 << bits) - 2);
            self.put(i64::from(k), bits);
            for &x in part {
                self.unary(zigzag(x) >> k);
                self.put(i64::from(zigzag(x)), k);
            }
        }
    }

    /// One channel's samples, `wasted` low bits of them zero.
    fn subframe(&mut self, x: &[i32], bps: u32, wasted: u32, how: &Sub) {
        let x: Vec<i32> = x.iter().map(|&x| x >> wasted).collect();
        let bps = bps - wasted;
        self.put(0, 1);
        self.put(
            match how {
                Sub::Constant => 0,
                Sub::Verbatim => 1,
                Sub::Fixed(order, _) => 8 + *order as i64,
                Sub::Lpc(c, ..) => 31 + c.len() as i64,
            },
            6,
        );
        self.put(i64::from(wasted > 0), 1);
        if wasted > 0 {
            self.unary(wasted - 1);
        }
        // Predicted from the samples before.
        let residual = |order: usize, p: &dyn Fn(usize) -> i64| -> Vec<i32> {
            (order..x.len()).map(|i| (i64::from(x[i]) - p(i)) as i32).collect()
        };
        let at = |i: usize| i64::from(x[i]);
        match how {
            Sub::Constant => self.put(i64::from(x[0]), bps),
            Sub::Verbatim => x.iter().for_each(|&x| self.put(i64::from(x), bps)),
            Sub::Fixed(order, rice) => {
                x[..*order].iter().for_each(|&x| self.put(i64::from(x), bps));
                let res = residual(*order, &|i| match order {
                    0 => 0,
                    1 => at(i - 1),
                    2 => 2 * at(i - 1) - at(i - 2),
                    3 => 3 * at(i - 1) - 3 * at(i - 2) + at(i - 3),
                    _ => 4 * at(i - 1) - 6 * at(i - 2) + 4 * at(i - 3) - at(i - 4),
                });
                self.residual(&res, x.len(), *order, *rice);
            }
            Sub::Lpc(c, precision, shift, rice) => {
                x[..c.len()].iter().for_each(|&x| self.put(i64::from(x), bps));
                self.put(i64::from(precision - 1), 4);
                self.put(i64::from(*shift), 5);
                c.iter().for_each(|&c| self.put(i64::from(c), *precision));
                let res = residual(c.len(), &|i| {
                    c.iter().enumerate().map(|(k, &c)| i64::from(c) * at(i - 1 - k)).sum::<i64>() >> shift
                });
                self.residual(&res, x.len(), c.len(), *rice);
            }
        }
    }
}

/// A frame number as the header has it.
fn utf8(n: u64) -> Vec<u8> {
    if n < 0x80 {
        return std::vec![n as u8];
    }
    let more = (1..=6).find(|&k| n >> (6 * k) < 1 << (6 - k)).unwrap();
    let mut v = std::vec![(0xFF00u32 >> (more + 1)) as u8 | (n >> (6 * more)) as u8];
    v.extend((0..more).rev().map(|k| 0x80 | (n >> (6 * k) & 0x3F) as u8));
    v
}

#[derive(Debug, Clone, Copy)]
struct Head {
    rate: u32,
    bps: u32,
    assign: u8,
    variable: bool,
    /// Write rate and sample size as "see STREAMINFO".
    lazy: bool,
}

/// The size of a block as the header has it: code and extra field.
fn block_code(bs: usize) -> (u8, Vec<u8>) {
    match bs {
        192 => (1, Vec::new()),
        576 | 1152 | 2304 | 4608 => (2 + (bs / 576).ilog2() as u8, Vec::new()),
        _ if bs.is_power_of_two() && bs >= 256 => (8 + (bs / 256).ilog2() as u8, Vec::new()),
        _ if bs <= 256 => (6, std::vec![(bs - 1) as u8]),
        _ => (7, ((bs - 1) as u16).to_be_bytes().to_vec()),
    }
}

fn rate_code(rate: u32) -> (u8, Vec<u8>) {
    let known = [88_200, 176_400, 192_000, 8000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 96_000];
    match known.iter().position(|&r| r == rate) {
        Some(i) => (1 + i as u8, Vec::new()),
        None if rate.is_multiple_of(1000) => (12, std::vec![(rate / 1000) as u8]),
        None if rate < 65_536 => (13, (rate as u16).to_be_bytes().to_vec()),
        None => (14, ((rate / 10) as u16).to_be_bytes().to_vec()),
    }
}

/// A frame of `x` (per channel), number `num`.
fn frame_of(h: Head, num: u64, x: &[Vec<i32>], subs: &[(u32, Sub)]) -> Vec<u8> {
    let (bs_code, bs_extra) = block_code(x[0].len());
    let (sr_code, sr_extra) = if h.lazy { (0, Vec::new()) } else { rate_code(h.rate) };
    let size = match h.bps {
        _ if h.lazy => 0,
        8 => 1,
        12 => 2,
        16 => 4,
        20 => 5,
        _ => 6,
    };
    let mut f = std::vec![0xFF, 0xF8 | u8::from(h.variable), bs_code << 4 | sr_code, h.assign << 4 | size << 1];
    f.extend(utf8(num));
    f.extend(bs_extra);
    f.extend(sr_extra);
    f.push(crc8(0, &f));
    let mut b = Bits { out: f, ..Bits::default() };
    for (c, x) in x.iter().enumerate() {
        let side = matches!((h.assign, c), (8 | 10, 1) | (9, 0));
        let (wasted, how) = &subs[c % subs.len()];
        b.subframe(x, h.bps + u32::from(side), *wasted, how);
    }
    b.align();
    let crc = crc16(0, &b.out);
    b.out.extend(crc.to_be_bytes());
    b.out
}

/// `fLaC` and STREAMINFO.
fn stream(blocks: (u16, u16), rate: u32, channels: u8, bps: u8, total: u64) -> Vec<u8> {
    let mut f = b"fLaC\x80\0\0\x22".to_vec();
    f.extend(blocks.0.to_be_bytes());
    f.extend(blocks.1.to_be_bytes());
    f.extend([0; 6]);
    let x = u64::from(rate) << 44 | u64::from(channels - 1) << 41 | u64::from(bps - 1) << 36 | total;
    f.extend(x.to_be_bytes());
    f.extend([0; 16]);
    f
}

/// Something with a pitch and some noise, `bps` bits, low `wasted` zero.
fn sound(n: usize, seed: u32, bps: u32, wasted: u32) -> Vec<i32> {
    let mut noise = seed.wrapping_mul(2_654_435_761) | 1;
    let max = f64::from(1 << (bps - 1)) * 0.6;
    (0..n)
        .map(|i| {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let tone = (i as f64 * (0.02 + f64::from(seed % 7) * 0.01)).sin() * max;
            let v = tone as i32 + ((noise as i32) >> 28).clamp(-(max as i32) / 8, max as i32 / 8);
            v >> wasted << wasted
        })
        .collect()
}

/// The samples as the decoder hands them out.
fn left_justified(x: &[Vec<i32>], bps: u32) -> Vec<i32> {
    let up = if bps > 16 { 32 } else { 16 } - bps;
    (0..x[0].len()).flat_map(|i| x.iter().map(move |c| c[i] << up)).collect()
}

/// Every step: samples, or an error.
fn play(d: &mut FlacDecoder<'_>, src: &mut SliceSource<'_>, max: usize) -> (Vec<i32>, usize) {
    let (mut out, mut bad) = (Vec::new(), 0);
    while out.len() < max {
        match d.decode(src) {
            Ok(Step::Pcm(PcmBlock::I16(s))) => out.extend(s.iter().map(|&x| i32::from(x))),
            Ok(Step::Pcm(PcmBlock::I32(s))) => out.extend_from_slice(s),
            Ok(Step::NeedData(n)) => {
                assert!(n > src.available() && !src.at_end(), "{n} asked, {} there", src.available());
                src.trickle(4096);
            }
            Ok(Step::EndOfStream) => break,
            Err(DecodeError::Corrupt) => bad += 1,
            Err(e) => panic!("{e:?}"),
        }
    }
    (out, bad)
}

fn opened<R>(f: &[u8], ring: usize, then: impl FnOnce(&mut FlacDecoder<'_>, &mut SliceSource<'_>) -> R) -> R {
    let mut src = if ring == 0 { SliceSource::new(f) } else { SliceSource::ring(f, ring) };
    let hint = ContainerInfo::default();
    let mut arena = std::vec![0u8; FlacDecoder::inspect(&src, &hint).unwrap().arena];
    let (mut d, _) = FlacDecoder::open(&mut src, &mut arena, &hint).unwrap();
    then(&mut d, &mut src)
}

fn played(f: &[u8], ring: usize) -> (Vec<i32>, usize) {
    opened(f, ring, |d, src| play(d, src, usize::MAX))
}

/// Coefficients of a mild predictor of this order: the last sample, the
/// others a little.
fn taps(order: usize, shift: i32) -> Vec<i32> {
    let one = 1 << shift;
    (0..order).map(|k| if k == 0 { one - 9 } else { [5, -3, 2, -1][k % 4] }).collect()
}

/// Every kind of subframe, prediction order, residual coding and sample
/// size, with and without low bits that are zero.
#[test]
fn every_subframe_is_decoded() {
    let rices = [
        RICE,
        Rice { porder: 3, ..RICE },
        Rice { wide: true, porder: 2, escape: None },
        Rice { porder: 2, escape: Some(1), ..RICE },
        Rice { wide: true, porder: 1, escape: Some(0) },
    ];
    let mut subs = std::vec![Sub::Verbatim, Sub::Constant];
    for r in rices {
        subs.extend((0..=4).map(|o| Sub::Fixed(o, r)));
        subs.extend([1, 7, 8, 9, 12, 13, 31, 32].map(|o| Sub::Lpc(taps(o, 10), 12, 10, r)));
    }
    // A shift of 0 and of 15.
    subs.push(Sub::Lpc(std::vec![1], 2, 0, RICE));
    subs.push(Sub::Lpc(std::vec![16_383, -5], 15, 14, RICE));
    for bps in [4u32, 8, 12, 16, 20, 24] {
        let h = Head { rate: 44_100, bps, assign: 0, variable: false, lazy: bps == 4 };
        let mut f = stream((256, 256), 44_100, 1, bps as u8, 0);
        let mut want = Vec::new();
        for (n, how) in subs.iter().enumerate() {
            let wasted = [0, 1, 3][n % 3];
            let x = if matches!(how, Sub::Constant) {
                std::vec![-(1 << wasted); 256]
            } else {
                sound(256, n as u32, bps, wasted)
            };
            f.extend(frame_of(h, n as u64, core::slice::from_ref(&x), &[(wasted, how.clone())]));
            want.extend(left_justified(&[x], bps));
        }
        for ring in [0, MAX_FRAME + 1024] {
            let (got, bad) = played(&f, ring);
            assert_eq!(bad, 0, "{bps} bits");
            let at = got.iter().zip(&want).position(|(a, b)| a != b).map(|i| &subs[i / 256]);
            assert!(got == want, "{bps} bits: {at:?}");
        }
    }
}

/// All rates, sizes and block lengths a header can say, up to 8 channels.
#[test]
fn every_frame_header_is_understood() {
    let rates = [
        88_200, 176_400, 192_000, 8000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 96_000, 64_000, 11_025, 352_800,
    ];
    let sizes = [16, 100, 192, 256, 257, 512, 576, 1000, 1024, 1152, 2048, 2304, 4096, 4608, 5000, 8192];
    for (n, rate) in rates.into_iter().enumerate() {
        for bps in [8u32, 12, 16, 20, 24] {
            let channels = 1 + (n % 8) as u8;
            let h = Head { rate, bps, assign: channels - 1, variable: true, lazy: false };
            let mut f = stream((16, 8192), rate, channels, bps as u8, 0);
            let mut want = Vec::new();
            // Far into a long file: numbers of up to 36 bits.
            let mut num = [0, 0x7F0, 0xFFF0, 0x1F_FFF0, 0x3FF_FFF0, 0x7FFF_FFF0, 0xF_FFFF_0000][n % 7];
            for k in 0..3 {
                let bs = sizes[(n * 5 + bps as usize + k * 7) % sizes.len()];
                let x: Vec<_> = (0..channels).map(|c| sound(bs, u32::from(c) + 1, bps, 0)).collect();
                f.extend(frame_of(h, num, &x, &[(0, Sub::Fixed(2, RICE)), (0, Sub::Verbatim)]));
                num += bs as u64;
                want.extend(left_justified(&x, bps));
            }
            let (got, bad) = played(&f, 0);
            assert!(bad == 0 && got == want, "{rate} Hz, {bps} bits, {channels} channels: {bad}");
        }
    }
}

/// What a damaged (or forged: the checksums are right) frame can say that
/// makes no sense: it is reported, and the frames around it are played.
#[test]
fn nonsense_in_a_frame_costs_that_frame() {
    let h = Head { rate: 44_100, bps: 16, assign: 0, variable: false, lazy: false };
    let sounds: Vec<_> = (0..3).map(|n| sound(256, n + 1, 16, 0)).collect();
    let fixed = Sub::Fixed(4, Rice { porder: 2, ..RICE });
    let lpc = Sub::Lpc(taps(8, 10), 12, 10, RICE);
    // Sets `n` bits from bit `at` of the frame, fixes the checksums.
    let forge = |f: &[u8], at: usize, n: usize, v: u32| {
        let mut f = f.to_vec();
        for i in 0..n {
            let bit = (v >> (n - 1 - i) & 1) as u8;
            let (byte, s) = ((at + i) / 8, 7 - (at + i) % 8);
            f[byte] = f[byte] & !(1 << s) | bit << s;
        }
        if at < 40 {
            f[5] = crc8(0, &f[..5]);
        }
        let end = f.len() - 2;
        let crc = crc16(0, &f[..end]);
        f[end..].copy_from_slice(&crc.to_be_bytes());
        f
    };
    let make = |n: usize, how: &Sub| frame_of(h, n as u64, core::slice::from_ref(&sounds[n]), &[(0, how.clone())]);
    // The header has 6 bytes (block of 256: no extra field), the subframe
    // starts at bit 48.
    let (sub, warm) = (48, 48 + 8);
    let after_fixed = warm + 4 * 16;
    let after_lpc = warm + 8 * 16;
    let cases = [
        ("block size 0", &fixed, 16, 4, 0),
        ("rate 15", &fixed, 20, 4, 15),
        ("other rate", &fixed, 20, 4, 10),
        ("channels 11", &fixed, 24, 4, 11),
        ("two channels", &fixed, 24, 4, 1),
        ("sample size 3", &fixed, 28, 3, 3),
        ("24 bits", &fixed, 28, 3, 6),
        ("32 bits", &fixed, 28, 3, 7),
        ("reserved bit of the header", &fixed, 31, 1, 1),
        ("number of no length", &fixed, 32, 8, 0xFF),
        ("number cut off", &fixed, 32, 8, 0xC1),
        ("larger than the largest block", &fixed, 16, 4, 9),
        ("padding bit", &fixed, sub, 1, 1),
        ("reserved subframe 2", &fixed, sub + 1, 6, 2),
        ("fixed order 5", &fixed, sub + 1, 6, 13),
        ("all bits wasted", &fixed, sub + 7, 18, 1 << 17 | 1),
        ("residual method 2", &fixed, after_fixed, 2, 2),
        ("1024 partitions of 256 samples", &fixed, after_fixed + 2, 4, 10),
        ("partitions shorter than the order", &fixed, after_fixed + 2, 4, 7),
        ("precision 16", &lpc, after_lpc, 4, 15),
        ("negative shift", &lpc, after_lpc + 4, 5, 0b11111),
    ];
    let mut want = sounds[0].clone();
    want.extend(&sounds[2]);
    for (what, how, at, n, v) in cases {
        let mut f = stream((256, 256), 44_100, 1, 16, 0);
        f.extend(make(0, how));
        f.extend(forge(&make(1, how), at, n, v));
        f.extend(make(2, how));
        for ring in [0, MAX_FRAME + 1024] {
            let (got, bad) = played(&f, ring);
            assert!(bad >= 1, "{what}: not noticed");
            assert!(got == want, "{what}: {} samples", got.len());
        }
        // The same frame as the last one of a file.
        f.truncate(f.len() - make(2, how).len());
        let (got, bad) = played(&f, 0);
        // (Without a header nothing says that it was a frame.)
        assert!((bad >= 1 || at < sub) && got == want[..256], "{what}, at the end");
    }
    // A block shorter than the order of its prediction.
    let x = sound(16, 1, 16, 0);
    let mut f = stream((16, 256), 44_100, 1, 16, 0);
    let good = frame_of(h, 0, core::slice::from_ref(&x), &[(0, Sub::Lpc(taps(8, 10), 12, 10, RICE))]);
    // The order is the kind less 31: 32 of 16 samples.
    f.extend(&good);
    f.extend(forge_kind(&good, 63));
    // Order 4 of 2 samples.
    f.extend(forge_kind(&frame_of(h, 0, &[std::vec![5, 6]], &[(0, Sub::Fixed(0, RICE))]), 12));
    assert_eq!(played(&f, 0).0, x);
}

/// A frame with a header of 7 bytes: another kind of subframe.
fn forge_kind(f: &[u8], kind: u8) -> Vec<u8> {
    let mut f = f.to_vec();
    f[7] = kind << 1;
    let end = f.len() - 2;
    let crc = crc16(0, &f[..end]);
    f[end..].copy_from_slice(&crc.to_be_bytes());
    f
}

/// A stream of `blocks` with a seek table of `points` (frame, claimed
/// sample, claimed offset), its length known or not; and its samples.
fn long_stream(
    blocks: &[usize],
    variable: bool,
    total: bool,
    points: &[(u64, u64)],
) -> (Vec<u8>, Vec<i32>, Vec<(u64, u64)>) {
    let n: usize = blocks.iter().sum();
    let x = sound(n, 3, 16, 0);
    let (min, max) = (*blocks.iter().min().unwrap(), *blocks.iter().max().unwrap());
    let mut f = stream((min as u16, max as u16), 44_100, 1, 16, if total { n as u64 } else { 0 });
    if !points.is_empty() {
        f[4] = 0;
        // (A tail that is not a whole point.)
        let len = points.len() * 18 + 5;
        f.push(0x83);
        f.extend(&(len as u32).to_be_bytes()[1..]);
        for &(sample, offset) in points {
            f.extend(sample.to_be_bytes());
            f.extend(offset.to_be_bytes());
            f.extend([0, 0]);
        }
        f.extend([0; 5]);
    }
    let h = Head { rate: 44_100, bps: 16, assign: 0, variable, lazy: false };
    let (mut at, mut starts, audio) = (0, Vec::new(), f.len() as u64);
    for (k, &bs) in blocks.iter().enumerate() {
        starts.push((at as u64, f.len() as u64 - audio));
        let num = if variable { at } else { k } as u64;
        f.extend(frame_of(h, num, &[x[at..at + bs].to_vec()], &[(0, Sub::Fixed(1, RICE))]));
        at += bs;
    }
    (f, x, starts)
}

/// A seek is exact whatever the seek table says: right, too coarse, wrong,
/// out of order, beyond the file; with the length known or not, blocks of
/// one or of many sizes.
///
/// With a wrong table (a file cut without rewriting it) a seek
/// landed where the table said, up to the length of the file too late.
#[test]
fn a_wrong_seek_table_was_believed() {
    let same = [512usize; 200];
    let mixed: Vec<usize> = (0..200).map(|i| [512, 160, 700, 333][i % 4]).collect();
    for (blocks, variable) in [(&same[..], false), (&mixed[..], true)] {
        let (_, _, starts) = long_stream(blocks, variable, true, &[]);
        let placeholder = [(u64::MAX, 0); 3];
        // More than are kept.
        let all = starts.clone();
        let few: Vec<_> = starts.iter().copied().step_by(60).chain(placeholder).collect();
        let shifted: Vec<_> = few.iter().map(|&(s, o)| (s, o + 11)).collect();
        let late: Vec<_> = few.iter().map(|&(s, o)| (s.saturating_sub(3000), o)).collect();
        let early: Vec<_> = few.iter().map(|&(s, o)| (s.saturating_add(3000), o)).collect();
        let outside: Vec<_> = few.iter().map(|&(s, _)| (s, u64::MAX - 5)).collect();
        let backwards: Vec<_> = few.iter().copied().rev().collect();
        let crooked: Vec<_> = few.iter().enumerate().map(|(i, &(s, o))| (s, if i == 2 { 0 } else { o })).collect();
        for (table, points) in
            [&[][..], &all, &few, &shifted, &late, &early, &outside, &backwards, &crooked].into_iter().enumerate()
        {
            for total in [true, false] {
                let (f, x, _) = long_stream(blocks, variable, total, points);
                opened(&f, MAX_FRAME + 1024, |d, src| {
                    let n = x.len();
                    for to in [n / 2, 0, n - 1, 511, 512, n / 3, n / 3 + 1, 40_000, 29_000, n - 5000] {
                        let landed = loop {
                            match d.seek(src, to as u64).unwrap() {
                                SeekStep::Done(f) => break f,
                                SeekStep::NeedData(k) => {
                                    assert!(k > src.available() && !src.at_end());
                                    src.trickle(1000);
                                }
                            }
                        };
                        assert_eq!(landed, to as u64, "table {table}, length known: {total}");
                        let end = n.min(to + 1500);
                        let (got, bad) = play(d, src, end - to);
                        assert!(
                            bad == 0 && got[..end - to] == x[to..end],
                            "table {table}, length known: {total}, blocks vary: {variable}, to {to}"
                        );
                    }
                    // Past the end.
                    let landed = loop {
                        match d.seek(src, n as u64 + 9).unwrap() {
                            SeekStep::Done(f) => break f,
                            SeekStep::NeedData(_) => src.trickle(1000),
                        }
                    };
                    assert_eq!((landed, play(d, src, 1).0.len()), (n as u64, 0), "table {table}, {total}");
                });
            }
        }
    }
}

/// A source that does not know how long the file is.
struct NoLength<'d>(SliceSource<'d>);

impl ByteSource for NoLength<'_> {
    fn peek(&self, n: usize) -> Option<(&[u8], &[u8])> {
        self.0.peek(n)
    }
    fn available(&self) -> usize {
        self.0.available()
    }
    fn consume(&mut self, n: usize) {
        self.0.consume(n);
    }
    fn position(&self) -> u64 {
        self.0.position()
    }
    fn len(&self) -> Option<u64> {
        None
    }
    fn at_end(&self) -> bool {
        self.0.at_end()
    }
}

impl SeekSource for NoLength<'_> {
    fn seek(&mut self, pos: u64) -> Result<(), crate::SourceError> {
        self.0.seek(pos)
    }
}

/// Behind the last frame lies something else (a tag, a picture), or the
/// length of the file is not known.
#[test]
fn seeks_with_a_long_tail_or_no_length() {
    let (mut f, x, _) = long_stream(&[512; 40], false, false, &[]);
    f.extend(std::vec![0u8; 80_000]);
    let hint = ContainerInfo::default();
    let mut arena = std::vec![0u8; 100_000];
    let mut src = NoLength(SliceSource::new(&f));
    let (mut d, _) = FlacDecoder::open(&mut src, &mut arena, &hint).unwrap();
    for to in [15_000, 0, 511, 20_479] {
        assert_eq!(d.seek(&mut src, to), Ok(SeekStep::Done(to)));
        let Ok(Step::Pcm(PcmBlock::I16(s))) = d.decode(&mut src) else { panic!("no sound at {to}") };
        assert_eq!(i32::from(s[0]), x[to as usize]);
    }
    opened(&f, 0, |d, src| {
        for to in [15_000, 0, 511, 20_479] {
            assert_eq!(d.seek(src, to), Ok(SeekStep::Done(to)));
            let (got, _) = play(d, src, usize::MAX);
            assert!(got == x[to as usize..], "{to}");
        }
    });
}

/// A seek into a damaged frame dropped as many samples of the
/// next one as the target lay behind its start.
#[test]
fn a_seek_into_a_damaged_frame_cut_the_next() {
    let (f, x, starts) = long_stream(&[512, 160, 512, 160, 512], true, true, &[]);
    let mut bad = f.clone();
    bad[42 + starts[2].1 as usize + 100] ^= 4;
    opened(&bad, 0, |d, src| {
        assert_eq!(d.seek(src, 672 + 300), Ok(SeekStep::Done(972)));
        let (got, errors) = play(d, src, usize::MAX);
        assert!(errors >= 1);
        assert_eq!(got, x[672 + 512..]);
    });
}

/// The file ends inside the header of its last frame, or anywhere in it.
#[test]
fn files_cut_in_their_last_frame() {
    let (f, x, starts) = long_stream(&[512, 300, 200], true, false, &[]);
    let last = 42 + starts[2].1 as usize;
    for cut in last..f.len() {
        for ring in [0, MAX_FRAME + 1024] {
            assert!(played(&f[..cut], ring).0 == x[..812], "cut at {cut}");
        }
    }
}

/// One channel larger than the decoder asks for at first, and a small frame
/// whose residual claims more than any frame has.
#[test]
fn channels_of_many_bytes() {
    let h = Head { rate: 96_000, bps: 24, assign: 0, variable: false, lazy: false };
    let mut f = stream((8192, 8192), 96_000, 1, 24, 0);
    let mut want = Vec::new();
    for n in 0..3 {
        let x = sound(8192, n + 1, 24, 0);
        f.extend(frame_of(h, u64::from(n), core::slice::from_ref(&x), &[(0, Sub::Verbatim)]));
        want.extend(left_justified(&[x], 24));
    }
    let (got, bad) = played(&f, 64 * 1024);
    assert!(bad == 0 && got == want);
    // The header of another one, order 0, Rice parameter 0, each number 63
    // zeros and a one.
    let endless = [&[8 << 1, 0, 0][..], &[0, 0, 0, 0, 0, 0, 0, 1].repeat(9000)].concat();
    f.extend(&frame_of(h, 3, &[sound(8192, 4, 24, 0)], &[(0, Sub::Verbatim)])[..6]);
    f.extend(&endless);
    let (got, bad) = played(&f, 64 * 1024);
    assert!(bad >= 1 && got == want);

    let h = Head { rate: 44_100, bps: 16, assign: 0, variable: false, lazy: false };
    let x = sound(4096, 1, 16, 0);
    let mut f = stream((4096, 4096), 44_100, 1, 16, 0);
    f.extend(frame_of(h, 0, core::slice::from_ref(&x), &[(0, Sub::Fixed(1, RICE))]));
    let mut head = frame_of(h, 1, core::slice::from_ref(&x), &[(0, Sub::Fixed(0, RICE))]);
    head.truncate(6);
    f.extend(head);
    f.extend(&endless);
    for ring in [0, MAX_FRAME + 1024] {
        let (got, bad) = played(&f, ring);
        assert!(bad >= 1 && got == x, "ring {ring}");
    }
}

/// Files that end inside their metadata: nothing to play, no error.
#[test]
fn files_cut_in_their_metadata() {
    let (f, _, _) = long_stream(&[256; 4], false, true, &[(0, 0), (512, 100)]);
    let audio = 42 + 4 + 41;
    for cut in 42..=audio {
        for ring in [0, MAX_FRAME + 1024] {
            opened(&f[..cut], ring, |d, src| {
                assert_eq!(play(d, src, 1), (Vec::new(), 0), "cut at {cut}");
            });
            // The same with a seek first.
            opened(&f[..cut], ring, |d, src| {
                let landed = loop {
                    match d.seek(src, 300).unwrap() {
                        SeekStep::Done(f) => break f,
                        SeekStep::NeedData(_) => src.trickle(1000),
                    }
                };
                assert!(landed <= 1024);
                assert_eq!(play(d, src, 1), (Vec::new(), 0), "cut at {cut}, after a seek");
            });
        }
    }
    // Data that comes byte by byte is waited for.
    let (_, x, _) = long_stream(&[256; 4], false, true, &[]);
    let mut src = SliceSource::ring(&f, 20_000);
    src.seek(0).unwrap();
    while FlacDecoder::inspect(&src, &ContainerInfo::default()).is_err() {
        src.trickle(1);
    }
    let mut arena = std::vec![0u8; 100_000];
    let (mut d, _) = FlacDecoder::open(&mut src, &mut arena, &ContainerInfo::default()).unwrap();
    let mut got = Vec::new();
    while got.len() < x.len() {
        match d.decode(&mut src).unwrap() {
            Step::Pcm(PcmBlock::I16(s)) => got.extend(s.iter().map(|&x| i32::from(x))),
            Step::NeedData(n) => {
                assert!(n > src.available() && !src.at_end());
                src.trickle(1);
            }
            s => panic!("{s:?}"),
        }
    }
    assert_eq!(got, x);
    // So does a seek.
    let mut src = SliceSource::ring(&f, 20_000);
    let (mut d, _) = FlacDecoder::open(&mut src, &mut arena, &ContainerInfo::default()).unwrap();
    src.seek(42).unwrap();
    while let SeekStep::NeedData(n) = d.seek(&mut src, 700).unwrap() {
        assert!(n > src.available() && !src.at_end());
        src.trickle(1);
    }
    assert_eq!(play(&mut d, &mut src, usize::MAX), (x[700..].to_vec(), 0));
}

#[test]
fn streams_that_are_refused() {
    let inspect = |f: &[u8]| FlacDecoder::inspect(&SliceSource::new(f), &ContainerInfo::default()).map(|_| ());
    let good = stream((16, 4096), 44_100, 2, 16, 0);
    assert_eq!(inspect(&good), Ok(()));
    let refused = |f: &[u8], why| {
        let (mut src, mut arena) = (SliceSource::new(f), [0u8; 64]);
        let opened = FlacDecoder::open(&mut src, &mut arena, &ContainerInfo::default());
        assert_eq!(opened.err(), Some(OpenError::Unsupported(why)));
        assert_eq!(inspect(f), Err(OpenError::Unsupported(why)));
    };
    refused(&good[..41], Unsupported::BadHeader);
    refused(&[b"fLaB", &good[4..]].concat(), Unsupported::NotThisFormat);
    // STREAMINFO not first, or too short.
    refused(&[&good[..4], &[4], &good[5..]].concat(), Unsupported::BadHeader);
    refused(&[&good[..7], &[33], &good[8..]].concat(), Unsupported::BadHeader);
    refused(&stream((16, 15), 44_100, 2, 16, 0), Unsupported::BadHeader);
    refused(&stream((300, 256), 44_100, 2, 16, 0), Unsupported::BadHeader);
    refused(&stream((16, 256), 0, 2, 16, 0), Unsupported::BadHeader);
    refused(&stream((16, 8193), 44_100, 2, 16, 0), Unsupported::FrameTooLarge);
    refused(&stream((16, 256), 44_100, 2, 32, 0), Unsupported::BitDepth(32));
    refused(&stream((16, 256), 44_100, 2, 3, 0), Unsupported::BitDepth(3));
    let mut f = good.clone();
    f[15..18].fill(0xFF);
    refused(&f, Unsupported::FrameTooLarge);
    assert_eq!(
        FlacDecoder::inspect(&SliceSource::ring(&good, 30), &ContainerInfo::default()).map(|_| ()),
        Err(OpenError::NeedData(42))
    );
}

/// Two seek tables with more points together than are kept.
#[test]
fn two_seek_tables() {
    let (_, _, starts) = long_stream(&[512; 60], false, true, &[]);
    let (f, x, _) = long_stream(&[512; 60], false, true, &starts[20..]);
    let (first, _, _) = long_stream(&[512; 60], false, true, &starts[..20]);
    let table = |f: &[u8], n: usize| f[42..42 + 4 + n * 18 + 5].to_vec();
    let mut two = f[..42].to_vec();
    two.extend(table(&first, 20));
    two[42] = 3;
    two.extend(&f[42..]);
    opened(&two, 0, |d, src| {
        for to in [29_000, 0, 15_000] {
            assert_eq!(d.seek(src, to), Ok(SeekStep::Done(to)));
            assert!(play(d, src, usize::MAX).0 == x[to as usize..], "{to}");
        }
    });
}

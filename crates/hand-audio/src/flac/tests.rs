mod made;

use std::vec::Vec;

use md5::{Digest, Md5};

use super::*;
use crate::SliceSource;

/// 0.15 s of two sines, 44.1 kHz stereo 16-bit, `flac -5 -b 1152`.
const S16: &[u8] = include_bytes!("../../tests/data/sine_44100_2.flac");
/// 0.1 s of a sine, 48 kHz mono 24-bit, `flac -8`.
const S24: &[u8] = include_bytes!("../../tests/data/sine_48000_1_24.flac");

fn decode_all(file: &[u8], ring: usize, chunk: usize) -> (StreamInfo, Vec<i32>) {
    let mut src = if ring == 0 { SliceSource::new(file) } else { SliceSource::ring(file, ring) };
    let hint = ContainerInfo::default();
    let plan = FlacDecoder::inspect(&src, &hint).unwrap();
    let mut arena = std::vec![0u8; plan.arena];
    let (mut d, info) = FlacDecoder::open(&mut src, &mut arena, &hint).unwrap();
    let mut out = Vec::new();
    for _ in 0..1_000_000 {
        match d.decode(&mut src) {
            Ok(Step::Pcm(PcmBlock::I16(s))) => out.extend(s.iter().map(|&x| i32::from(x))),
            Ok(Step::Pcm(PcmBlock::I32(s))) => out.extend_from_slice(s),
            Ok(Step::NeedData(n)) => {
                assert!(n > src.available() && !src.at_end() && n <= MAX_FRAME);
                src.trickle(chunk);
            }
            Ok(Step::EndOfStream) => return (info, out),
            Err(e) => panic!("{e:?}"),
        }
    }
    panic!("no end");
}

fn md5_of(pcm: &[i32], wide: bool, bits: u8) -> [u8; 16] {
    let shift = if wide { 32 - u32::from(bits) } else { 16 - u32::from(bits) };
    let bytes = usize::from(bits).div_ceil(8);
    let mut h = Md5::new();
    for &s in pcm {
        h.update(&(s >> shift).to_le_bytes()[..bytes]);
    }
    h.finalize().into()
}

fn streaminfo_md5(file: &[u8]) -> [u8; 16] {
    file[26..42].try_into().unwrap()
}

#[test]
fn md5_matches_16_and_24_bit() {
    let (info, pcm) = decode_all(S16, 0, 0);
    assert_eq!((info.rate, info.channels, info.bits, info.sample), (44100, 2, 16, SampleKind::I16));
    assert_eq!(info.frames, Some(6615));
    assert_eq!(pcm.len(), 6615 * 2);
    assert_eq!(md5_of(&pcm, false, 16), streaminfo_md5(S16));
    let (info, pcm) = decode_all(S24, 0, 0);
    assert_eq!((info.bits, info.sample), (24, SampleKind::I32));
    assert_eq!(md5_of(&pcm, true, 24), streaminfo_md5(S24));
}

#[test]
fn same_output_through_small_rings() {
    let (_, whole) = decode_all(S16, 0, 0);
    for (ring, chunk) in [(MAX_FRAME + 1024, 1000), (MAX_FRAME + 7, 13)] {
        let (_, pcm) = decode_all(S16, ring, chunk);
        assert_eq!(pcm, whole, "ring {ring} chunk {chunk}");
    }
}

#[test]
fn seeks_are_exact() {
    let (_, whole) = decode_all(S16, 0, 0);
    for target in [0u64, 1, 1151, 1152, 3000, 6614, 6615] {
        let mut src = SliceSource::ring(S16, MAX_FRAME + 1024);
        let hint = ContainerInfo::default();
        let mut arena = std::vec![0u8; FlacDecoder::inspect(&src, &hint).unwrap().arena];
        let (mut d, _) = FlacDecoder::open(&mut src, &mut arena, &hint).unwrap();
        let landed = loop {
            match d.seek(&mut src, target).unwrap() {
                SeekStep::Done(f) => break f,
                SeekStep::NeedData(_) => src.refill(),
            }
        };
        assert_eq!(landed, target);
        let mut got = Vec::new();
        while got.len() < 100 {
            match d.decode(&mut src).unwrap() {
                Step::Pcm(PcmBlock::I16(s)) => got.extend(s.iter().map(|&x| i32::from(x))),
                Step::NeedData(_) => src.refill(),
                _ => break,
            }
        }
        let t = target as usize * 2;
        let n = got.len().min(100).min(whole.len() - t);
        assert_eq!(&got[..n], &whole[t..t + n], "target {target}");
    }
}

#[test]
fn corrupt_frames_are_skipped() {
    let mut f = S16.to_vec();
    // Inside the audio (the front holds an 8 KiB PADDING block).
    let mid = f.len() - 3000;
    for b in &mut f[mid..mid + 40] {
        *b ^= 0x5A;
    }
    let mut src = SliceSource::new(&f);
    let hint = ContainerInfo::default();
    let mut arena = std::vec![0u8; FlacDecoder::inspect(&src, &hint).unwrap().arena];
    let (mut d, _) = FlacDecoder::open(&mut src, &mut arena, &hint).unwrap();
    let (mut corrupt, mut samples) = (0, 0);
    for _ in 0..100_000 {
        match d.decode(&mut src) {
            Ok(Step::Pcm(b)) => samples += b.len(),
            Ok(Step::EndOfStream) => break,
            Ok(Step::NeedData(_)) => panic!("all data was there"),
            Err(_) => corrupt += 1,
        }
    }
    assert!(corrupt >= 1, "corrupt {corrupt} samples {samples}");
    // One 1152-sample frame lost, the rest decoded.
    assert_eq!(samples, (6615 - 1152) * 2);
}

/// Verbatim 24-bit stereo frames of 8,192 (left/side, side/right, mid/side
/// and independent by turns), STREAMINFO with this largest frame: a file and
/// its samples.
fn loud_24(frames: usize, max_frame: u32) -> (Vec<u8>, Vec<i32>) {
    const N: usize = 8192;
    let mut f = b"fLaC\x80\0\0\x22".to_vec();
    f.extend([0x20, 0, 0x20, 0, 0, 0, 0]);
    f.extend(&max_frame.to_be_bytes()[1..]);
    // 96 kHz, 2 channels, 24 bits, length unknown; no MD5.
    f.extend([0x17, 0x70, 0x03, 0x70, 0, 0, 0, 0]);
    f.extend([0; 16]);
    let (mut pcm, mut seed) = (Vec::new(), 1u32);
    let mut noise = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed as i32) >> 8
    };
    for n in 0..frames {
        let mode = [8u8, 9, 10, 1][n % 4];
        let head = f.len();
        f.extend([0xFF, 0xF8, 0xD0, mode << 4, n as u8]);
        let c = crate::crc::crc8(0, &f[head..]);
        f.push(c);
        let x: Vec<[i32; 2]> = (0..N).map(|_| [noise(), noise()]).collect();
        let (mut acc, mut bits) = (0u64, 0);
        for c in 0..2 {
            let side = matches!((mode, c), (8 | 10, 1) | (9, 0));
            let mut put = |v: u32, n: u32| {
                acc = acc << n | u64::from(v & ((1 << n) - 1));
                bits += n;
                while bits >= 8 {
                    bits -= 8;
                    f.push((acc >> bits) as u8);
                }
            };
            put(2, 8);
            for &[l, r] in &x {
                let v = match (mode, c) {
                    (8 | 10, 1) | (9, 0) => l - r,
                    (10, 0) => (l + r) >> 1,
                    (8 | 1, 0) => l,
                    _ => r,
                };
                put(v as u32, if side { 25 } else { 24 });
            }
        }
        if bits > 0 {
            f.push((acc << (8 - bits)) as u8);
        }
        let c = crate::crc::crc16(0, &f[head..]);
        f.extend(c.to_be_bytes());
        pcm.extend(x.iter().flatten().map(|&v| v << 8));
    }
    (f, pcm)
}

/// Decode through a ring as full as the reader keeps it at least: half of the
/// device's 128 KB. Errors count, what was decoded stays.
fn through_half_a_ring(f: &[u8]) -> (Vec<i32>, usize) {
    const RING: usize = 64 * 1024;
    let mut src = SliceSource::ring(f, RING);
    let hint = ContainerInfo::default();
    // The music player lends this much.
    let mut arena = std::vec![0u8; 72 * 1024];
    let (mut d, _) = FlacDecoder::open(&mut src, &mut arena, &hint).unwrap();
    let (mut out, mut bad) = (Vec::new(), 0);
    loop {
        match d.decode(&mut src) {
            Ok(Step::Pcm(PcmBlock::I32(s))) => out.extend_from_slice(s),
            Ok(Step::NeedData(n)) => {
                assert!(n <= RING, "{n}: never there");
                src.trickle(4096);
            }
            Ok(Step::EndOfStream) => return (out, bad),
            Err(_) => bad += 1,
            _ => unreachable!(),
        }
    }
}

/// Frames that could not be made smaller (loud 96 kHz files with 24 bits)
/// were refused when they were over 28 KB, and failed one by one when the
/// file did not say how large they are.
#[test]
fn the_largest_frames() {
    for max_frame in [50_192, 0] {
        let (f, pcm) = loud_24(9, max_frame);
        assert_eq!(decode_all(&f, 0, 0).1, pcm);
        let (got, bad) = through_half_a_ring(&f);
        assert_eq!(bad, 0);
        assert!(got == pcm, "{max_frame}");
    }
}

/// Damage in such a frame costs that frame, wherever it is; cut files end.
#[test]
fn a_damaged_large_frame_is_skipped() {
    let (f, pcm) = loud_24(6, 0);
    // The first three have a side channel of 25 bits.
    let frame = 6 + (2 * 8 + 8192 * 49usize).div_ceil(8) + 2;
    for at in [100, frame / 2 + 50, frame - 1] {
        let mut g = f.clone();
        g[42 + 2 * frame + at] ^= 0x10;
        let (got, bad) = through_half_a_ring(&g);
        assert!(bad >= 1);
        let n = 2 * 8192;
        assert!(got[..2 * n] == pcm[..2 * n] && got[2 * n..] == pcm[3 * n..], "{at}");
    }
    for cut in (43..f.len()).step_by(1977) {
        let (got, _) = through_half_a_ring(&f[..cut]);
        assert!(got == pcm[..got.len()], "{cut}");
    }
}

//! Damaged and hostile files, made from the real encoder output in
//! `tests/corpus/<codec>/seed-*`:
//!
//! * every file cut at every byte of its first 640 bytes (where the headers
//!   are) and at spread points beyond, with the format forced and through the
//!   probe: no panic, no broken `NeedData` contract, an end within the budget;
//! * the arena one byte smaller than `inspect` planned: `open` refuses, or
//!   what is decoded is the same; a reused arena decodes what a fresh one does;
//! * length fields of WAV, FLAC and Ogg at their edge values.

#[path = "../fuzz/src/lib.rs"]
mod bodies;

use bodies::drive::{self, Cfg};
use bodies::targets as fuzz;
use hand_audio::{DecodeError, Format, OggCodec, SliceSource, Step, Unsupported};
use hand_testkit::adversarial::{self, edges, put_be, put_le};

const CODECS: [(&str, Format); 5] = [
    ("wav", Format::Wav),
    ("mp3", Format::Mpeg),
    ("flac", Format::Flac),
    ("vorbis", Format::Ogg(OggCodec::Vorbis)),
    ("opus", Format::Ogg(OggCodec::Opus)),
];

/// The seed files of a target, with the fuzz bodies' 3-byte prefix.
fn seeds(target: &str) -> Vec<(String, Vec<u8>)> {
    adversarial::seeds(target)
}

/// `file` decoded through the fuzz bodies (forced decoder, and probed),
/// with selector `sel` (refill pattern) and no seek.
fn decode_both(file: &[u8], sel: u8, force: Format) {
    let mut d = vec![sel, 0, 0];
    d.extend_from_slice(file);
    fuzz::decode_with(&d, Some(force));
    fuzz::decode_any(&d);
}

/// `file` through the forced decoder only (device ring, 509-byte refills).
fn decode_forced(file: &[u8], force: Format) {
    let mut d = vec![3, 0, 0];
    d.extend_from_slice(file);
    fuzz::decode_with(&d, Some(force));
}

/// Cut points: every byte of the first `head` bytes, then `spread` more.
fn cuts(len: usize, head: usize, spread: usize) -> Vec<usize> {
    let mut v: Vec<usize> = (0..len.min(head)).collect();
    if len > head {
        let step = ((len - head) / spread.max(1)).max(1);
        v.extend((head..len).step_by(step));
    }
    v
}

fn truncations(head: usize, spread: usize) {
    for (target, format) in CODECS {
        for (name, seed) in seeds(target) {
            let file = &seed[3..];
            for n in cuts(file.len(), head, spread) {
                eprintln!("{target}/{name} cut at {n}");
                decode_both(&file[..n], 3, format);
            }
        }
    }
}

#[test]
fn every_codec_cut_in_its_headers() {
    truncations(640, 24);
}

#[test]
#[ignore = "long: every byte of every seed (minutes)"]
fn every_codec_cut_at_every_byte() {
    truncations(usize::MAX, 0);
}

/// Decode up to `blocks` PCM blocks of `file` (format forced) with an
/// arena of `arena` bytes prefilled with `fill`; `None` if open refused.
fn decode_with_arena(
    file: &[u8],
    format: Format,
    arena: usize,
    fill: u8,
    blocks: usize,
) -> Option<(Vec<i32>, Option<DecodeError>)> {
    let cfg = Cfg { ring: 32 * 1024, chunk: 4096, arena: usize::MAX, force: Some(format) };
    let mut src = SliceSource::ring(file, cfg.ring);
    let (format, hint) = drive::probe(&mut src, &cfg, None).ok()?;
    // The plan first (inspect), then the open with the arena given.
    let mut big = vec![0u8; 1 << 20];
    let Ok((_, _, plan)) = drive::open(&mut src, &cfg, format, &hint, &mut big) else { return None };
    let mut src = SliceSource::ring(file, cfg.ring);
    src.refill();
    let size = if arena == usize::MAX { plan } else { arena.min(plan + 64) };
    let mut lease = vec![fill; size];
    let Ok((mut d, _)) = hand_audio::any::open(format, &mut src, &mut lease, &hint) else { return None };
    let mut out = Vec::new();
    let mut n = 0;
    let mut err = None;
    for _ in 0..drive::budget(file.len()) {
        match d.decode(&mut src) {
            Ok(Step::Pcm(b)) => {
                match b {
                    hand_audio::PcmBlock::I16(s) => out.extend(s.iter().map(|&x| i32::from(x))),
                    hand_audio::PcmBlock::I32(s) => out.extend_from_slice(s),
                }
                n += 1;
                if n == blocks {
                    break;
                }
            }
            Ok(Step::NeedData(_)) => {
                if hand_audio::ByteSource::at_end(&src) {
                    break;
                }
                src.trickle(4096);
            }
            Ok(Step::EndOfStream) => break,
            Err(DecodeError::Corrupt) => {}
            Err(e) => {
                err = Some(e);
                break;
            }
        }
    }
    assert!(d.arena_used() <= size, "decoder used {} of a {size}-byte arena", d.arena_used());
    Some((out, err))
}

#[test]
fn arena_one_byte_short_and_reused() {
    for (target, format) in CODECS {
        for (name, seed) in seeds(target) {
            let file = &seed[3..];
            let Some(zeroed) = decode_with_arena(file, format, usize::MAX, 0x00, 24) else { continue };
            assert!(
                !matches!(zeroed.1, Some(DecodeError::Unsupported(Unsupported::ArenaTooSmall { .. }))),
                "{target}/{name}: the planned arena is not enough"
            );
            // Planned size exactly, but the arena holds another track's
            // bytes: the same PCM.
            for fill in [0xFFu8, 0xA5, 0x80] {
                let reused = decode_with_arena(file, format, usize::MAX, fill, 24);
                assert_eq!(reused.as_ref(), Some(&zeroed), "{target}/{name}: arena filled with {fill:#x}");
            }
            // One byte short of the plan: refused by `open`, or by the
            // first decode that needs the room (Vorbis parses its set-up
            // header there) with `ArenaTooSmall`, after the same PCM.
            let cfg = Cfg { ring: 0, chunk: 0, arena: 1 << 20, force: Some(format) };
            let plan = drive::decode_file(file, &cfg, None).map_or(0, |d| d.arena_plan);
            if plan > 0 {
                for short in [plan - 1, plan / 2, 0] {
                    if let Some((pcm, err)) = decode_with_arena(file, format, short, 0x5A, 24) {
                        let full = &zeroed.0;
                        assert!(full.starts_with(&pcm), "{target}/{name}: {short}-byte arena decodes differently");
                        if pcm.len() < full.len() || err != zeroed.1 {
                            assert!(
                                matches!(err, Some(DecodeError::Unsupported(Unsupported::ArenaTooSmall { .. }))),
                                "{target}/{name}: {short}-byte arena stopped with {err:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}

/// `f` on a seed with `patch` applied for every edge value of the field.
fn with_field(file: &[u8], off: usize, n: usize, be: bool, real: u64, f: &mut dyn FnMut(&[u8], u64)) {
    if off + n > file.len() {
        return;
    }
    for v in edges(8 * n as u32, real) {
        let mut b = file.to_vec();
        if be {
            put_be(&mut b, off, n, v);
        } else {
            put_le(&mut b, off, n, v);
        }
        f(&b, v);
    }
}

fn le32(b: &[u8], o: usize) -> u64 {
    u64::from(u32::from_le_bytes(b[o..o + 4].try_into().unwrap()))
}

#[test]
fn wav_chunk_lengths_at_their_edges() {
    for (_, seed) in seeds("wav") {
        let file = &seed[3..seed.len().min(3 + 4096)];
        if &file[..4] != b"RIFF" {
            continue;
        }
        // RIFF size, then every chunk's size field in turn.
        with_field(file, 4, 4, false, le32(file, 4), &mut |b, _| decode_both(b, 2, Format::Wav));
        let mut o = 12;
        while o + 8 <= file.len() {
            let len = le32(file, o + 4);
            with_field(file, o + 4, 4, false, len, &mut |b, _| decode_both(b, 2, Format::Wav));
            if &file[o..o + 4] == b"fmt " {
                // Channels, rate, block align, bits at their edges.
                for (f, n) in [(10, 2), (12, 4), (20, 2), (22, 2), (8, 2)] {
                    let real = u64::from(file[o + f]) | u64::from(file[o + f + 1]) << 8;
                    with_field(file, o + f, n, false, real, &mut |b, _| decode_both(b, 2, Format::Wav));
                }
            }
            let next = o as u64 + 8 + len + (len & 1);
            if next > file.len() as u64 {
                break;
            }
            o = next as usize;
        }
    }
}

/// Chunks that nobody knows, with sizes near 2^32, before and behind the
/// format: their ends once did not fit the 32 bits of the device. Run this for
/// such a target too.
#[test]
fn chunks_as_long_as_can_be() {
    let sizes = (0..40).map(|k| u32::MAX - k).chain([1 << 31, (1 << 31) - 1, 1 << 30]);
    for size in sizes {
        for behind in [false, true] {
            let mut wav = b"RIFF\0\0\0\0WAVE".to_vec();
            let mut aiff = b"FORM\0\0\0\0AIFF".to_vec();
            if behind {
                wav.extend(b"fmt \x10\0\0\0\x01\0\x02\0\x44\xac\0\0\x10\xb1\x02\0\x04\0\x10\0");
                aiff.extend(b"COMM\0\0\0\x12\0\x02\0\0\0\x09\0\x10\x40\x0e\xac\x44\0\0\0\0\0\0");
            }
            wav.extend(b"junk");
            wav.extend(size.to_le_bytes());
            aiff.extend(b"junk");
            aiff.extend(size.to_be_bytes());
            for f in [&mut wav, &mut aiff] {
                f.extend([7; 200]);
                decode_both(f, 2, Format::Wav);
            }
        }
    }
}

#[test]
fn flac_metadata_lengths_at_their_edges() {
    for (_, seed) in seeds("flac") {
        let file = &seed[3..seed.len().min(3 + 4096)];
        let Some(start) = file.windows(4).position(|w| w == b"fLaC") else { continue };
        let mut o = start + 4;
        while o + 4 <= file.len() {
            let len = u64::from(file[o + 1]) << 16 | u64::from(file[o + 2]) << 8 | u64::from(file[o + 3]);
            with_field(file, o + 1, 3, true, len, &mut |b, _| decode_both(b, 1, Format::Flac));
            // The block type byte: every type, last flag both ways.
            for t in [0u8, 1, 3, 4, 6, 7, 0x7F, 0x80, 0x84, 0xFF] {
                let mut b = file.to_vec();
                b[o] = t;
                decode_both(&b, 1, Format::Flac);
            }
            if file[o] & 0x7F == 0 && o + 4 + 18 <= file.len() {
                // STREAMINFO: block sizes, frame sizes, rate/channels/bits,
                // total samples.
                for (f, n) in [(0, 2), (2, 2), (4, 3), (7, 3), (10, 4), (14, 4)] {
                    with_field(file, o + 4 + f, n, true, 0, &mut |b, _| decode_both(b, 1, Format::Flac));
                }
            }
            if file[o] & 0x80 != 0 {
                break;
            }
            o += 4 + len as usize;
        }
    }
}

#[test]
fn ogg_page_fields_at_their_edges() {
    for (target, format) in &CODECS[3..] {
        for (_, seed) in seeds(target) {
            let file = &seed[3..seed.len().min(3 + 4096)];
            // The first three pages: segment counts, lacing values, the
            // granule position, the page sequence and the header type.
            let mut o = 0;
            for _ in 0..3 {
                if o + 27 > file.len() || &file[o..o + 4] != b"OggS" || o + 27 + usize::from(file[o + 26]) > file.len()
                {
                    break;
                }
                let segs = usize::from(file[o + 26]);
                for v in edges(8, segs as u64) {
                    let mut b = file.to_vec();
                    b[o + 26] = v as u8;
                    decode_forced(&b, *format);
                    let mut x = vec![0u8, 0, 0];
                    x.extend_from_slice(&b);
                    fuzz::ogg(&x[2..]);
                }
                for i in 0..segs.min(2) {
                    for v in [0u8, 1, 254, 255] {
                        let mut b = file.to_vec();
                        b[o + 27 + i] = v;
                        decode_forced(&b, *format);
                    }
                }
                with_field(file, o + 6, 8, false, 0, &mut |b, _| decode_forced(b, *format));
                with_field(file, o + 18, 4, false, 0, &mut |b, _| decode_forced(b, *format));
                for t in [0u8, 1, 2, 4, 7, 0xFF] {
                    let mut b = file.to_vec();
                    b[o + 5] = t;
                    decode_forced(&b, *format);
                }
                let body: usize = file[o + 27..o + 27 + segs].iter().map(|&x| usize::from(x)).sum();
                o += 27 + segs + body;
            }
        }
    }
}

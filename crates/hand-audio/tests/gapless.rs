//! Gapless play: one stream ring read ahead into the next file, the next
//! decoder opened on the bytes already there, in the same arena. Against each
//! part decoded alone: no sample inserted, lost or changed at any join.

#[path = "../fuzz/src/lib.rs"]
mod bodies;

use bodies::drive::{self, Cfg, decode_file};
use hand_audio::ring::Target;
use hand_audio::{ByteSource, ContainerInfo, DecodeError, OpenError, PcmBlock, Probe, Step, StreamRing};

const DEVICE_RING: usize = 16 * 1024;
const ARENA: usize = 64 * 1024;
const FLAC: &[u8] = include_bytes!("data/sine_44100_2.flac");
const FLAC24: &[u8] = include_bytes!("data/sine_48000_1_24.flac");
const MP3: &[u8] = include_bytes!("data/sine1k_44100_1.mp3");

/// A 16-bit stereo WAV of `frames`, optionally behind an ID3v2 tag of
/// `id3` bytes and followed by a `LIST` chunk (a tag the decoder never
/// reads).
fn wav(frames: &[(i16, i16)], id3: usize, list: bool) -> Vec<u8> {
    let mut v = Vec::new();
    if id3 > 0 {
        let body = id3 - 10;
        v.extend_from_slice(b"ID3\x03\x00\x00");
        // Syncsafe size.
        v.extend((0..4).map(|i| ((body >> (21 - 7 * i)) & 0x7F) as u8));
        v.extend(std::iter::repeat_n(0u8, body));
    }
    let data = frames.len() * 4;
    let extra = if list { 8 + 64 } else { 0 };
    v.extend_from_slice(b"RIFF");
    v.extend(((4 + 24 + 8 + data + extra) as u32).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend(16u32.to_le_bytes());
    v.extend(1u16.to_le_bytes());
    v.extend(2u16.to_le_bytes());
    v.extend(44_100u32.to_le_bytes());
    v.extend((44_100u32 * 4).to_le_bytes());
    v.extend(4u16.to_le_bytes());
    v.extend(16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend((data as u32).to_le_bytes());
    for &(l, r) in frames {
        v.extend(l.to_le_bytes());
        v.extend(r.to_le_bytes());
    }
    if list {
        v.extend_from_slice(b"LIST");
        v.extend(64u32.to_le_bytes());
        v.extend(std::iter::repeat_n(b'x', 64));
    }
    v
}

fn alone(file: &[u8], ext: &str) -> Vec<i32> {
    decode_file(file, &Cfg::device(ARENA), Some(ext)).unwrap().pcm
}

#[test]
fn split_wav_joins_sample_exact() {
    // A continuous signal cut at odd places, the cuts landing anywhere in
    // the ring; a tag after the first part, a tag larger than the ring
    // before the second.
    let sig: Vec<(i16, i16)> =
        (0..100_000i32).map(|i| (((i * 37) % 30_000) as i16, ((i * 91) % 25_000 - 12_000) as i16)).collect();
    for cut in [1usize, 4093, 33_333, 99_999] {
        let a = wav(&sig[..cut], 0, true);
        let b = wav(&sig[cut..], DEVICE_RING + 3000, false);
        let mut arena = vec![0u8; ARENA];
        let (out, corrupt) = decode_gapless(&[&a, &b], &[Some("wav"), Some("wav")], &mut arena).unwrap();
        assert_eq!(corrupt, 0);
        let want: Vec<i32> = sig.iter().flat_map(|&(l, r)| [i32::from(l), i32::from(r)]).collect();
        assert_eq!(out.len(), want.len(), "cut {cut}: samples inserted or lost");
        assert!(out == want, "cut {cut}: first difference at {:?}", out.iter().zip(&want).position(|(x, y)| x != y));
    }
}

#[test]
fn codec_parts_join_as_decoded_alone() {
    let sets: [&[(&[u8], &str)]; 4] = [
        &[(FLAC, "flac"), (FLAC, "flac"), (FLAC, "flac")],
        &[(MP3, "mp3"), (MP3, "mp3"), (MP3, "mp3"), (MP3, "mp3")],
        &[(FLAC24, "flac"), (FLAC24, "flac")],
        // Different codecs one after the other in the same arena.
        &[(MP3, "mp3"), (FLAC, "flac"), (MP3, "mp3"), (FLAC24, "flac")],
    ];
    for set in sets {
        let files: Vec<&[u8]> = set.iter().map(|p| p.0).collect();
        let exts: Vec<Option<&str>> = set.iter().map(|p| Some(p.1)).collect();
        let mut arena = vec![0u8; ARENA];
        let (out, corrupt) = decode_gapless(&files, &exts, &mut arena).unwrap();
        assert_eq!(corrupt, 0);
        let want: Vec<i32> = set.iter().flat_map(|p| alone(p.0, p.1)).collect();
        assert_eq!(out.len(), want.len(), "{exts:?}");
        assert!(out == want, "{exts:?}");
    }
}

/// The storage side: where each file is read.
struct Reader<'d> {
    files: &'d [&'d [u8]],
    /// Index of the current file; read positions of the current and the
    /// next one.
    cur: usize,
    pos: [usize; 2],
}

impl Reader<'_> {
    /// Read while 512 bytes are free, into the current file
    /// until its end, then into the next one. True if anything was read.
    fn fill(&mut self, r: &mut StreamRing<'_>) -> bool {
        let mut any = false;
        while let Some(sp) = r.space(512, 16384) {
            let (k, data) = match sp.target {
                Target::Current => (0, self.files[self.cur]),
                Target::Next => (1, self.files[self.cur + 1]),
            };
            if let Some(p) = sp.seek {
                self.pos[k] = usize::try_from(p).unwrap_or(usize::MAX).min(data.len());
            }
            let n = sp.buf.len().min(data.len() - self.pos[k]);
            sp.buf[..n].copy_from_slice(&data[self.pos[k]..self.pos[k] + n]);
            let t = sp.target;
            self.pos[k] += n;
            if n == 0 {
                r.end(t);
            } else {
                r.wrote(t, n);
                any = true;
            }
        }
        any
    }
}

/// Decode `files` (with their extensions) the way a player
/// does it without gaps. Returns the samples (widened to
/// `i32`) and the corrupt-frame count.
fn decode_gapless(files: &[&[u8]], exts: &[Option<&str>], arena: &mut [u8]) -> Result<(Vec<i32>, u32), String> {
    let mut buf = vec![0u8; DEVICE_RING];
    let mut ring = StreamRing::new(&mut buf);
    let mut rd = Reader { files, cur: 0, pos: [0, 0] };
    let mut out = Vec::new();
    let mut corrupt = 0u32;
    ring.reset(files.first().map(|f| f.len() as u64));
    for i in 0..files.len() {
        if i > 0 {
            // The previous decoder ended: the next stream is current.
            if !ring.hand_over() {
                return Err(format!("part {i}: not read ahead"));
            }
            rd.cur = i;
            rd.pos = [rd.pos[1], 0];
        }
        let ext = exts.get(i).copied().flatten().map(str::as_bytes);
        rd.fill(&mut ring);
        let mut tries = 0u32;
        let format = loop {
            tries += 1;
            if tries > 10_000 {
                return Err(format!("part {i}: probe does not end"));
            }
            match hand_audio::probe(&ring, ext) {
                Probe::Found(f) => break f,
                Probe::Skip(n) => {
                    if usize::try_from(n).is_ok_and(|n| n <= ring.available()) {
                        ring.consume(n as usize);
                    } else {
                        ring.skip_to(ring.position() + n);
                        rd.fill(&mut ring);
                    }
                }
                Probe::NeedData(_) if !ring.eof() => {
                    rd.fill(&mut ring);
                }
                _ => return Err(format!("part {i}: unknown format")),
            }
        };
        let hint = ContainerInfo { format, gapless: None, stream_len: None };
        let plan = loop {
            match hand_audio::any::inspect(format, &ring, &hint) {
                Ok(p) => break p,
                Err(OpenError::NeedData(_)) if !ring.eof() => {
                    if !rd.fill(&mut ring) {
                        return Err(format!("part {i}: inspect needs a larger ring"));
                    }
                }
                Err(e) => return Err(format!("part {i}: {e:?}")),
            }
        };
        let dec_mem = arena.get_mut(..plan.arena).ok_or("arena too small")?;
        let (mut d, _) = hand_audio::any::open(format, &mut ring, dec_mem, &hint).map_err(|e| format!("{e:?}"))?;
        let mut prefetched = false;
        let max = drive::budget(files[i].len());
        for it in 0.. {
            if it > max {
                return Err(format!("part {i}: no end"));
            }
            match d.decode(&mut ring) {
                Ok(Step::Pcm(b)) => {
                    match b {
                        PcmBlock::I16(s) => out.extend(s.iter().map(|&x| i32::from(x))),
                        PcmBlock::I32(s) => out.extend_from_slice(s),
                    }
                    if ring.available() < DEVICE_RING / 2 {
                        rd.fill(&mut ring);
                    }
                }
                Ok(Step::NeedData(_)) => {
                    if ring.eof() {
                        break;
                    }
                    if !rd.fill(&mut ring) {
                        return Err(format!("part {i}: stream needs a larger ring"));
                    }
                }
                Ok(Step::EndOfStream) => break,
                Err(DecodeError::Corrupt) => corrupt += 1,
                Err(e) => return Err(format!("part {i}: {e:?}")),
            }
            // `ReaderAtEnd` → `Prefetch`: read on into the next file.
            if ring.eof() && !prefetched && i + 1 < files.len() {
                prefetched = true;
                ring.begin_next(Some(files[i + 1].len() as u64));
            }
        }
        if !prefetched && i + 1 < files.len() {
            ring.begin_next(Some(files[i + 1].len() as u64));
        }
    }
    Ok((out, corrupt))
}

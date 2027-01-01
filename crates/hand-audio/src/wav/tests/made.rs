//! Files of every container and encoding, of any shape.

use crate::card::Card;
use crate::{MAX_PEEK, SourceError, Unsupported};

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Box {
    Wav,
    Aiff,
    Aifc,
    Au,
}

/// How a file says what is in it.
#[derive(Debug, Clone, Copy)]
struct Kind {
    file: Box,
    /// Format tag, compression type or encoding number.
    code: u32,
    bits: u16,
    /// Bytes of a sample.
    bytes: usize,
}

const KINDS: [Kind; 29] = {
    const fn k(file: Box, code: u32, bits: u16, bytes: usize) -> Kind {
        Kind { file, code, bits, bytes }
    }
    const fn c(code: &[u8; 4], bits: u16, bytes: usize) -> Kind {
        k(Box::Aifc, u32::from_be_bytes(*code), bits, bytes)
    }
    [
        k(Box::Wav, 1, 8, 1),
        k(Box::Wav, 1, 16, 2),
        k(Box::Wav, 1, 20, 3),
        k(Box::Wav, 1, 24, 3),
        k(Box::Wav, 1, 32, 4),
        k(Box::Wav, 3, 32, 4),
        k(Box::Wav, 3, 64, 8),
        k(Box::Wav, 6, 8, 1),
        k(Box::Wav, 7, 8, 1),
        k(Box::Aiff, 0, 8, 1),
        k(Box::Aiff, 0, 12, 2),
        k(Box::Aiff, 0, 16, 2),
        k(Box::Aiff, 0, 24, 3),
        k(Box::Aiff, 0, 32, 4),
        c(b"NONE", 16, 2),
        c(b"twos", 24, 3),
        c(b"sowt", 16, 2),
        c(b"sowt", 24, 3),
        c(b"raw ", 8, 1),
        c(b"fl32", 32, 4),
        c(b"FL64", 64, 8),
        c(b"alaw", 16, 1),
        c(b"ULAW", 16, 1),
        k(Box::Au, 1, 16, 1),
        k(Box::Au, 2, 8, 1),
        k(Box::Au, 3, 16, 2),
        k(Box::Au, 4, 24, 3),
        k(Box::Au, 5, 32, 4),
        k(Box::Au, 6, 32, 4),
    ]
};

impl Kind {
    fn float(self) -> bool {
        match self.file {
            Box::Wav => self.code == 3,
            Box::Aifc => matches!(&self.code.to_be_bytes(), b"fl32" | b"FL64"),
            Box::Au => matches!(self.code, 6 | 7),
            Box::Aiff => false,
        }
    }

    /// The sample from the bytes `s` as they are in the file, as the player
    /// gets it.
    fn value(self, s: &[u8]) -> i32 {
        let law = match (self.file, &self.code.to_be_bytes()) {
            (Box::Wav, [_, _, _, 6]) | (Box::Au, [_, _, _, 27]) | (_, b"alaw") => Some(alaw(s[0])),
            (Box::Wav, [_, _, _, 7]) | (Box::Au, [_, _, _, 1]) | (_, b"ULAW") => Some(ulaw(s[0])),
            _ => None,
        };
        if let Some(v) = law {
            return i32::from(v);
        }
        let little = self.file == Box::Wav || &self.code.to_be_bytes() == b"sowt";
        // Most significant byte first.
        let mut s = s.to_vec();
        if little {
            s.reverse();
        }
        if self.float() {
            let v = if s.len() == 4 {
                f64::from(f32::from_be_bytes(s.try_into().unwrap()))
            } else {
                f64::from_be_bytes(s.try_into().unwrap())
            };
            return (v * 2_147_483_648.0).round_ties_even() as i32;
        }
        if self.bytes == 1 && (self.file == Box::Wav || &self.code.to_be_bytes() == b"raw ") {
            s[0] ^= 0x80;
        }
        s.resize(4, 0);
        let v = i32::from_be_bytes(s.try_into().unwrap());
        if self.bytes > 2 { v } else { v >> 16 }
    }

    /// A file of `data`; `said` is what it says its length is, `extra` are
    /// chunks before the data.
    fn file(self, ch: u16, data: &[u8], said: u32, extra: &[u8]) -> Vec<u8> {
        let block = ch * self.bytes as u16;
        let frames = (data.len() / usize::from(block)) as u32;
        match self.file {
            Box::Wav => {
                let mut f = wav(self.code as u16, ch, 44_100, self.bits, block, &[], 0);
                f.truncate(f.len() - 8);
                [&f, extra, b"data", &said.to_le_bytes(), data].concat()
            }
            Box::Aiff | Box::Aifc => {
                let mut c = [&ch.to_be_bytes()[..], &frames.to_be_bytes(), &self.bits.to_be_bytes()].concat();
                c.extend([0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
                if self.file == Box::Aifc {
                    c.extend(self.code.to_be_bytes());
                    c.extend(b"\x07comment");
                }
                let kind = if self.file == Box::Aiff { b"AIFFCOMM" } else { b"AIFCCOMM" };
                let len = (c.len() as u32).to_be_bytes();
                // Three bytes between the chunk's head and the sound.
                let said = said.wrapping_add(11).to_be_bytes();
                let ssnd = [&b"SSND"[..], &said, &[0, 0, 0, 3, 0, 0, 0, 0], b"gap"].concat();
                [b"FORM\0\0\0\0", &kind[..], &len, &c, extra, &ssnd, data].concat()
            }
            Box::Au => {
                let head = [24 + extra.len() as u32, said, self.code, 44_100, u32::from(ch)];
                [&b".snd"[..], &head.map(u32::to_be_bytes).concat(), extra, data].concat()
            }
        }
    }

    /// A chunk of `n` bytes nobody knows.
    fn chunk(self, n: u32) -> Vec<u8> {
        let size = if self.file == Box::Wav { n.to_le_bytes() } else { n.to_be_bytes() };
        [&b"what"[..], &size, &std::vec![b'?'; n.next_multiple_of(2) as usize]].concat()
    }

    fn data(self, n: usize) -> Vec<u8> {
        let mut x = 0x2545_F491u32;
        let mut out = Vec::new();
        for i in 0..n {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            // Floats a little beyond full scale now and then.
            let v = f64::from(x as i32) / 2_147_483_648.0 * if i % 50 == 0 { 1.5 } else { 0.9 };
            let s = match (self.float(), self.bytes) {
                (true, 4) => (v as f32).to_be_bytes().to_vec(),
                (true, _) => v.to_be_bytes().to_vec(),
                (_, n) => x.to_be_bytes()[..n].to_vec(),
            };
            out.extend(if self.file == Box::Wav { s.into_iter().rev().collect() } else { s });
        }
        out
    }
}

/// A source with nothing in it yet.
fn empty(f: &[u8], ring: usize) -> Card<'_> {
    let mut c = Card::new(f, ring);
    c.s.seek(0).unwrap();
    c
}

fn open<'a>(src: &mut Card<'_>, arena: &'a mut [u8]) -> Result<(WavDecoder<'a>, StreamInfo), OpenError> {
    open_by(src, arena, 1000)
}

/// The header comes in `chunk` bytes at a time.
fn open_by<'a>(
    src: &mut Card<'_>,
    arena: &'a mut [u8],
    chunk: usize,
) -> Result<(WavDecoder<'a>, StreamInfo), OpenError> {
    let hint = ContainerInfo::default();
    loop {
        match WavDecoder::inspect(src, &hint) {
            Err(OpenError::NeedData(n)) => {
                assert!(n > src.available() && n <= MAX_PEEK && !src.at_end());
                src.s.trickle(chunk);
            }
            Err(e) => return Err(e),
            Ok(p) => {
                let (d, info) = WavDecoder::open(src, arena, &hint)?;
                assert_eq!(info, p.info);
                return Ok((d, info));
            }
        }
    }
}

/// Up to `n` samples, and how many blocks were damaged.
fn play(d: &mut WavDecoder<'_>, src: &mut Card<'_>, n: usize) -> (Vec<i32>, u32) {
    let (mut out, mut bad) = (Vec::new(), 0);
    while out.len() < n {
        match d.decode(src) {
            Ok(Step::Pcm(PcmBlock::I16(s))) => out.extend(s.iter().map(|&x| i32::from(x))),
            Ok(Step::Pcm(PcmBlock::I32(s))) => out.extend_from_slice(s),
            Ok(Step::NeedData(n)) => {
                assert!(n > src.available() && n <= MAX_PEEK && !src.at_end());
                src.s.trickle(1000);
            }
            Ok(Step::EndOfStream) => break,
            Err(DecodeError::Corrupt) => bad += 1,
            s => panic!("{s:?}"),
        }
    }
    out.truncate(n);
    (out, bad)
}

fn seek(d: &mut WavDecoder<'_>, src: &mut Card<'_>, to: u64) -> Result<u64, DecodeError> {
    loop {
        match d.seek(src, to)? {
            SeekStep::Done(f) => return Ok(f),
            SeekStep::NeedData(n) => {
                assert!(n > src.available() && !src.at_end());
                src.s.trickle(1000);
            }
        }
    }
}

#[test]
fn every_encoding_in_every_container() {
    for k in KINDS {
        for ch in [1u16, 2, 7] {
            let frames = 1500;
            let data = k.data(frames * usize::from(ch));
            let want: Vec<i32> = data.chunks_exact(k.bytes).map(|s| k.value(s)).collect();
            // Something before it: nothing, a little, more than is looked at.
            for extra in [0, 71, 40_000, 40_001] {
                let mut extra = if extra == 0 { Vec::new() } else { k.chunk(extra) };
                if extra.len() > 40_009 {
                    // Two of them, the second one behind what is looked at.
                    extra.extend(k.chunk(3333));
                }
                let f = k.file(ch, &data, data.len() as u32, &extra);
                let what = std::format!("{k:?}, {ch} channels, {} before", extra.len());
                let mut arena = std::vec![0u8; ARENA];
                let mut src = empty(&f, MAX_PEEK + 100);
                let (mut d, info) = open_by(&mut src, &mut arena, 1).unwrap();
                assert_eq!((info.rate, u16::from(info.channels)), (44_100, ch), "{what}");
                let known = k.file != Box::Wav || extra.len() < 1000;
                assert_eq!(info.frames, known.then_some(frames as u64), "{what}");
                assert_eq!(info.sample == SampleKind::I32, k.bytes > 2, "{what}");
                let wide = if k.float() {
                    32
                } else if k.bytes == 1 && k.bits != 8 {
                    16
                } else {
                    k.bits
                };
                assert!(u16::from(info.bits) == wide || matches!((k.file, k.code), (Box::Wav, 6 | 7)), "{what}");
                assert!(play(&mut d, &mut src, usize::MAX) == (want.clone(), 0), "{what}");
                // Seeks, the first one before anything was played.
                let mut arena = std::vec![0u8; ARENA];
                let mut src = empty(&f, MAX_PEEK + 100);
                let (mut d, _) = open(&mut src, &mut arena).unwrap();
                for to in [1000, 0, 1, frames as u64 - 1, 700, frames as u64, 1 << 40] {
                    let at = to.min(frames as u64);
                    assert_eq!(seek(&mut d, &mut src, to), Ok(at), "{what}");
                    let rest = &want[at as usize * usize::from(ch)..];
                    let rest = &rest[..rest.len().min(600)];
                    assert!(play(&mut d, &mut src, rest.len().max(1)).0 == rest, "{what}, to {to}");
                }
                src.fail = Some(src.seeks);
                assert_eq!(seek(&mut d, &mut src, 40), Err(DecodeError::Source(SourceError::Io)));
                assert_eq!(seek(&mut d, &mut src, 40), Ok(40));
                let from = 40 * usize::from(ch);
                assert!(play(&mut d, &mut src, 10).0 == want[from..from + 10], "{what}");
            }
        }
    }
}

/// Files written to a pipe do not say how long they are (0 or all ones);
/// files that were cut off say too much.
///
/// A seek behind the end of the first kind failed, and the
/// player gave the track up.
#[test]
fn seeks_behind_the_end_of_an_unknown_length() {
    for (k, extra) in [(1, 0), (1, 50_000), (3, 0), (11, 0), (11, 50_000), (25, 0)] {
        let k = KINDS[k];
        let extra = if extra == 0 { Vec::new() } else { k.chunk(extra) };
        let data = k.data(4000);
        let want: Vec<i32> = data.chunks_exact(k.bytes).map(|s| k.value(s)).collect();
        let unknown: &[u32] = match k.file {
            Box::Wav => &[0, u32::MAX, 5_000_000],
            // (0 with the three bytes it adds is what `checked_sub` refuses.)
            Box::Aiff => &[0u32.wrapping_sub(11), 5_000_000],
            _ => &[u32::MAX, 5_000_000],
        };
        for &said in unknown {
            let f = k.file(2, &data, said, &extra);
            let mut arena = std::vec![0u8; ARENA];
            let mut src = empty(&f, MAX_PEEK + 100);
            let (mut d, _) = open(&mut src, &mut arena).unwrap();
            assert!(play(&mut d, &mut src, usize::MAX).0 == want, "{k:?} {said}");
            for to in [2000, 2001, 900_000, u64::MAX] {
                assert_eq!(seek(&mut d, &mut src, to), Ok(2000), "{k:?} {said}");
                assert!(play(&mut d, &mut src, 1).0.is_empty());
            }
            assert_eq!(seek(&mut d, &mut src, 1500), Ok(1500), "{k:?} {said}");
            assert!(play(&mut d, &mut src, usize::MAX).0 == want[3000..]);
        }
    }
}

/// Headers that say what cannot be, or what is not decoded.
#[test]
fn refused_headers() {
    let no = |f: &[u8]| {
        let mut arena = std::vec![0u8; ARENA];
        let hint = ContainerInfo::default();
        let e = WavDecoder::open(&mut SliceSource::new(f), &mut arena, &hint).err();
        assert_eq!(WavDecoder::inspect(&SliceSource::new(f), &hint).err(), e);
        let Some(OpenError::Unsupported(u)) = e else { panic!("{e:?}") };
        u
    };
    // Bytes at `at` replaced.
    let with = |k: Kind, at: usize, b: &[u8]| {
        let mut f = k.file(2, &[0; 64], 64, &[]);
        f[at..at + b.len()].copy_from_slice(b);
        no(&f)
    };
    let (w, a, c, s) = (KINDS[1], KINDS[11], KINDS[14], KINDS[25]);
    let (enc, bad) = (Unsupported::Encoding, Unsupported::BadHeader);
    assert_eq!(with(w, 0, b"RIFX"), Unsupported::NotThisFormat);
    assert_eq!(with(w, 0, b"RF64"), enc);
    assert_eq!(with(w, 8, b"AVI "), Unsupported::NotThisFormat);
    assert_eq!(with(a, 8, b"8SVX"), Unsupported::NotThisFormat);
    assert_eq!(with(w, 12, b"fmt?"), bad, "no format before the data");
    assert_eq!(with(w, 16, &[15]), bad);
    assert_eq!(with(w, 16, &[0, 0x20]), bad);
    assert_eq!(with(w, 20, &[0x55]), enc);
    assert_eq!(with(w, 20, &[0x11]), enc, "IMA of 16 bits");
    assert_eq!(with(w, 20, &[2]), enc);
    assert_eq!(with(w, 20, &[3]), Unsupported::BitDepth(16));
    assert_eq!(with(w, 22, &[0]), Unsupported::Channels(0));
    assert_eq!(with(KINDS[8], 22, &[9]), Unsupported::Channels(9));
    assert_eq!(with(w, 22, &[0, 1]), Unsupported::Channels(255));
    assert_eq!(with(w, 24, &[0; 4]), Unsupported::Rate(0));
    assert_eq!(with(w, 24, &1_000_000u32.to_le_bytes()), Unsupported::Rate(1_000_000));
    assert_eq!(with(w, 32, &[0]), Unsupported::BitDepth(16));
    assert_eq!(with(w, 32, &[10]), Unsupported::BitDepth(16));
    assert_eq!(with(w, 32, &[5]), Unsupported::BitDepth(16));
    assert_eq!(with(w, 34, &[0]), Unsupported::BitDepth(0));
    assert_eq!(with(w, 34, &[17]), Unsupported::BitDepth(17));
    assert_eq!(with(w, 20, &[0xFE, 0xFF]), bad, "the long form without its rest");
    assert_eq!(with(a, 19, &[17]), bad);
    assert_eq!(with(a, 20, &[1]), Unsupported::Channels(255));
    assert_eq!(with(a, 27, &[0]), Unsupported::BitDepth(0));
    assert_eq!(with(a, 27, &[33]), Unsupported::BitDepth(33));
    assert_eq!(with(a, 28, &[0xC0]), Unsupported::Rate(0));
    assert_eq!(with(a, 28, &[0x3F]), Unsupported::Rate(0));
    assert_eq!(with(a, 28, &[0x40, 0x3F]), Unsupported::Rate(0));
    assert_eq!(with(c, 38, b"MAC3"), enc);
    assert_eq!(with(c, 38, b"raw "), enc, "of 16 bits");
    assert_eq!(with(KINDS[16], 27, &[33]), Unsupported::BitDepth(33));
    assert_eq!(with(c, 19, &[20]), bad, "no compression type");
    assert_eq!(with(s, 4, &[0, 0, 0, 23]), bad);
    assert_eq!(with(s, 15, &[23]), enc);
    assert_eq!(with(s, 20, &[1]), Unsupported::Channels(255));
    for k in [w, a, s] {
        let f = k.file(2, &[0; 64], 64, &k.chunk(50));
        let start = f.len() - 64;
        for cut in 0..start {
            let said = match k.file {
                Box::Au => cut >= 24,
                Box::Wav => cut >= 36,
                // Where the sound starts is said in the chunk's first bytes.
                _ => cut >= 38 && !(start - 11..start - 7).contains(&cut),
            };
            let mut arena = std::vec![0u8; ARENA];
            let mut src = empty(&f[..cut], MAX_PEEK + 1);
            // Cut behind what matters: a file without a sound in it.
            match open(&mut src, &mut arena) {
                Ok((mut d, _)) => {
                    assert!(said, "{k:?} {cut}");
                    let mut src2 = src.clone();
                    assert_eq!(play(&mut d, &mut src2, 1), (Vec::new(), 0));
                    assert_eq!(seek(&mut d, &mut src, 5), Ok(0));
                    assert_eq!(play(&mut d, &mut src, 1), (Vec::new(), 0));
                }
                Err(e) => assert!(!said && e == OpenError::Unsupported(bad), "{k:?} {cut} {e:?}"),
            }
        }
    }
    // The long form: tag, valid bits.
    for (valid, tag, want) in [(20u16, 1u16, Ok(20)), (0, 1, Ok(24)), (25, 1, Ok(24)), (24, 0x55, Err(enc))] {
        let mut f = wav(0xFFFE, 1, 44_100, 24, 3, &[], 0);
        f.truncate(f.len() - 8);
        f[16] = 40;
        f.extend([&[22, 0][..], &valid.to_le_bytes(), &[0; 4], &tag.to_le_bytes(), &[0; 14]].concat());
        f.extend(b"data\x03\0\0\0\x01\x02\x03");
        let got = WavDecoder::inspect(&SliceSource::new(&f), &ContainerInfo::default()).map(|p| p.info.bits);
        assert_eq!(got, want.map_err(OpenError::Unsupported));
    }
}

/// A block of `n` bytes: `head` per channel laid out by the caller, then
/// nibbles of any value.
fn nibbles(n: usize, seed: u32) -> Vec<u8> {
    let mut x = seed | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 11) as u8
        })
        .collect()
}

fn ima_block(ch: usize, len: usize, seed: u32) -> (Vec<u8>, Vec<i32>) {
    let mut b = nibbles(len, seed);
    let mut st = std::vec![Ima::default(); ch];
    let mut out = Vec::new();
    for (c, s) in st.iter_mut().enumerate() {
        b[4 * c + 2..4 * c + 4].copy_from_slice(&[(seed % 89) as u8, 0]);
        s.predictor = i32::from(i16::from_le_bytes([b[4 * c], b[4 * c + 1]]));
        s.index = (seed % 89) as i32;
        out.push(s.predictor);
    }
    for g in b[4 * ch..].chunks_exact(4 * ch) {
        for i in 0..8 {
            for (c, s) in st.iter_mut().enumerate() {
                out.push(i32::from(s.expand(g[4 * c + i / 2] >> (i % 2 * 4) & 15)));
            }
        }
    }
    (b, out)
}

fn ms_block(ch: usize, len: usize, seed: u32) -> (Vec<u8>, Vec<i32>) {
    let mut b = nibbles(len, seed);
    let mut st = std::vec![Ms::default(); ch];
    let word = |b: &[u8], i: usize| i32::from(i16::from_le_bytes([b[i], b[i + 1]]));
    for (c, s) in st.iter_mut().enumerate() {
        b[c] = (seed as usize + c) as u8 % 7;
        s.predictor(b[c]);
        let at = ch + 2 * c;
        (s.idelta, s.s1, s.s2) = (word(&b, at), word(&b, at + 2 * ch), word(&b, at + 4 * ch));
    }
    let mut out: Vec<i32> = st.iter().map(|s| s.s2).chain(st.iter().map(|s| s.s1)).collect();
    for (i, n) in b[7 * ch..].iter().flat_map(|b| [b >> 4, b & 15]).enumerate() {
        out.push(i32::from(st[i % ch].expand(n)));
    }
    (b, out)
}

/// ADPCM in blocks up to the largest, the last one short, one in the middle
/// damaged: that one is reported and missing, all else exact; seeks into
/// every part.
#[test]
fn adpcm_blocks_of_every_size() {
    type Make = fn(usize, usize, u32) -> (Vec<u8>, Vec<i32>);
    let kinds: [(u16, Make, &[usize], &[usize]); 2] =
        [(0x11, ima_block, &[1, 2, 6], &[64, 512, 1032, 15_360]), (2, ms_block, &[1, 2], &[32, 256, 1024, 16_384])];
    for (tag, make, channels, sizes) in kinds {
        for &ch in channels {
            for &size in sizes {
                let size = if tag == 2 { size } else { size / (4 * ch) * 4 * ch };
                let last = size / 2 / (4 * ch) * 4 * ch;
                let parts: Vec<_> = [size, size, size, size, last]
                    .iter()
                    .enumerate()
                    .map(|(i, &n)| if n < 8 * ch { make(ch, size, 9) } else { make(ch, n, i as u32 * 31 + 5) })
                    .collect();
                let file = |parts: &[Vec<u8>]| {
                    let mut f = wav(tag, ch as u16, 22_050, 4, size as u16, &parts.concat(), 0);
                    // Bytes too few for another block.
                    f.extend([1, 2, 3]);
                    f
                };
                let blocks: Vec<_> = parts.iter().map(|p| p.0.clone()).collect();
                let want: Vec<i32> = parts.iter().flat_map(|p| p.1.clone()).collect();
                let what = std::format!("{tag}: {ch} channels, {size}");
                let f = file(&blocks);
                let mut arena = std::vec![0u8; ARENA];
                let mut src = empty(&f, MAX_PEEK + 100);
                let (mut d, info) = open(&mut src, &mut arena).unwrap();
                assert_eq!(info.frames, Some((want.len() / ch) as u64), "{what}");
                assert!(play(&mut d, &mut src, usize::MAX) == (want.clone(), 0), "{what}");
                let spb = (parts[0].1.len() / ch) as u64;
                for to in [0, 1, spb - 1, spb, spb * 2 + spb / 2, spb * 4 + 3, u64::MAX] {
                    let at = to.min((want.len() / ch) as u64);
                    assert_eq!(seek(&mut d, &mut src, to), Ok(at), "{what}");
                    let rest = &want[at as usize * ch..];
                    let rest = &rest[..rest.len().min(4000)];
                    assert!(play(&mut d, &mut src, rest.len().max(1)).0 == rest, "{what}, to {to}");
                }
                // Block 1 of an index or predictor there is not.
                let mut hurt = blocks.clone();
                hurt[1][if tag == 2 { ch - 1 } else { 4 * ch - 2 }] = 89;
                let hurt = file(&hurt);
                let mut src = empty(&hurt, MAX_PEEK + 100);
                let (mut d, _) = open(&mut src, &mut arena).unwrap();
                let less = [&want[..spb as usize * ch], &want[2 * spb as usize * ch..]].concat();
                assert!(play(&mut d, &mut src, usize::MAX) == (less, 1), "{what}, damaged");
                // Cut in a block: what is there of it.
                let cut = f.len() - 3 - blocks[4].len() - blocks[3].len() + 7 * ch + 1;
                let (_, got) = run(&f[..cut], MAX_PEEK, 1000);
                assert!(want.starts_with(&got) && got.len() > 3 * spb as usize * ch, "{what}, cut");
            }
        }
    }
}

/// QuickTime's packets of 34 bytes; a damaged one, half a one at the end.
#[test]
fn quicktime_adpcm() {
    let mut data = Vec::new();
    let mut want = Vec::new();
    let mut st = [Ima::default(); 2];
    for i in 0..20 {
        let mut frames = [[0; 2]; 64];
        for (c, s) in st.iter_mut().enumerate() {
            let mut p = nibbles(34, i * 2 + c as u32 + 77);
            p[1] = p[1] & 0x80 | (i * 4) as u8;
            if i == 7 && c == 1 {
                p[1] |= 0x7F;
            }
            let ok = s.qt_header(u16::from_be_bytes([p[0], p[1]]));
            assert_eq!(ok, i != 7 || c != 1);
            if ok {
                for (k, f) in frames.iter_mut().enumerate() {
                    f[c] = i32::from(s.expand_qt(p[2 + k / 2] >> (k % 2 * 4) & 15));
                }
            }
            data.extend(p);
        }
        if i != 7 {
            want.extend(frames.concat());
        }
    }
    data.extend([5; 40]);
    let k = Kind { file: Box::Aifc, code: u32::from_be_bytes(*b"ima4"), bits: 16, bytes: 34 };
    let f = k.file(2, &data, data.len() as u32, &[]);
    let mut arena = std::vec![0u8; ARENA];
    let mut src = empty(&f, MAX_PEEK + 100);
    let (mut d, info) = open(&mut src, &mut arena).unwrap();
    assert_eq!(info.frames, Some(20 * 64));
    assert!(play(&mut d, &mut src, usize::MAX) == (want, 1));
}

/// A source that does not know its length: a file cut off ends when it does.
struct Endless<'a>(SliceSource<'a>);

impl ByteSource for Endless<'_> {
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

#[test]
fn a_cut_file_of_unknown_length() {
    let k = KINDS[2];
    let data = k.data(1001);
    let pcm: Vec<i32> = data.as_chunks::<3>().0.iter().map(|s| k.value(s)).collect();
    let (block, adpcm) = ima_block(2, 512, 3);
    // Half a frame, and half a block, at the end.
    let files = [
        (k.file(2, &data, 90_000, &[]), pcm[..1000].to_vec()),
        (wav(0x11, 2, 8000, 4, 512, &[&block[..], &block[..88]].concat(), 0), [&adpcm[..], &adpcm[..2 * 81]].concat()),
    ];
    for (mut f, want) in files {
        let at = f.windows(4).position(|w| w == b"data").unwrap() + 4;
        f[at..at + 4].copy_from_slice(&90_000u32.to_le_bytes());
        let mut src = Endless(SliceSource::ring(&f, 700));
        let mut arena = std::vec![0u8; ARENA];
        let (mut d, _) = WavDecoder::open(&mut src, &mut arena, &ContainerInfo::default()).unwrap();
        let mut out = Vec::new();
        loop {
            match d.decode(&mut src).unwrap() {
                Step::Pcm(PcmBlock::I16(s)) => out.extend(s.iter().map(|&x| i32::from(x))),
                Step::Pcm(PcmBlock::I32(s)) => out.extend_from_slice(s),
                Step::NeedData(_) => src.0.trickle(100),
                Step::EndOfStream => break,
            }
        }
        assert!(out == want, "{} of {}", out.len(), want.len());
    }
}

use std::vec::Vec;

use super::*;
use crate::SliceSource;

/// 0.3 s of a 1 kHz sine at 44.1 kHz mono, 32 kbit/s, with a LAME tag
/// (made by ffmpeg/libmp3lame).
const SINE: &[u8] = include_bytes!("../../tests/data/sine1k_44100_1.mp3");

fn decode_all(file: &[u8], ring: usize) -> (StreamInfo, Vec<i16>, u32) {
    let mut src = if ring == 0 { SliceSource::new(file) } else { SliceSource::ring(file, ring) };
    let hint = ContainerInfo::default();
    let mut arena = std::vec![0u8; ARENA];
    let (mut d, info) = Mp3Decoder::open(&mut src, &mut arena, &hint).unwrap();
    let (mut out, mut corrupt) = (Vec::new(), 0);
    for _ in 0..1_000_000 {
        match d.decode(&mut src) {
            Ok(Step::Pcm(PcmBlock::I16(s))) => out.extend_from_slice(s),
            Ok(Step::Pcm(_)) => panic!("i32 output"),
            Ok(Step::NeedData(n)) => {
                assert!(n > src.available() && !src.at_end());
                src.refill();
            }
            Ok(Step::EndOfStream) => {
                assert!(matches!(d.decode(&mut src), Ok(Step::EndOfStream)), "goes on after its end");
                return (info, out, corrupt);
            }
            Err(DecodeError::Corrupt) => corrupt += 1,
            Err(e) => panic!("{e:?}"),
        }
    }
    panic!("no end");
}

#[test]
fn gapless_length_and_signal() {
    let (info, pcm, corrupt) = decode_all(SINE, 0);
    assert_eq!(corrupt, 0);
    assert_eq!((info.rate, info.channels), (44100, 1));
    assert_eq!(info.frames, Some(13230));
    assert_eq!(pcm.len(), 13230);
    let peak = pcm.iter().map(|s| i32::from(*s).abs()).max().unwrap_or(0);
    assert!(peak > 3000, "peak {peak}");
    // Same samples through a tiny ring that splits most frames.
    let (_, ring, _) = decode_all(SINE, 1000);
    assert_eq!(ring, pcm);
}

#[test]
fn vbr_tag() {
    // MPEG-1 layer III 128k 44.1k stereo; Xing at 4 + 32; frames=10,
    // LAME delay 576, padding 1000.
    let mut f = std::vec![0u8; 417];
    f[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
    f[36..40].copy_from_slice(b"Info");
    f[40..44].copy_from_slice(&1u32.to_be_bytes());
    f[44..48].copy_from_slice(&10u32.to_be_bytes());
    f[48..52].copy_from_slice(b"LAME");
    let v = (576u32 << 12) | 1000;
    f[48 + 21..48 + 24].copy_from_slice(&v.to_be_bytes()[1..]);
    let h = MpegHeader::parse([0xFF, 0xFB, 0x90, 0x00]).unwrap();
    let t = parse_vbr_tag(&View::new(&f, &[]), &h);
    assert_eq!(t, VbrTag { present: true, frames: Some(10), bytes: None, gapless: Some((576, 1000)) });
}

#[test]
fn seek_is_sample_exact() {
    let (_, all, _) = decode_all(SINE, 0);
    for target in [0u64, 1, 1151, 1152, 5000, 13229] {
        let mut src = SliceSource::ring(SINE, 700);
        let mut arena = std::vec![0u8; ARENA];
        let (mut d, _) = Mp3Decoder::open(&mut src, &mut arena, &ContainerInfo::default()).unwrap();
        loop {
            match d.seek(&mut src, target).unwrap() {
                SeekStep::Done(f) => {
                    assert_eq!(f, target);
                    break;
                }
                SeekStep::NeedData(_) => src.refill(),
            }
        }
        let mut got = Vec::new();
        while got.len() < 64 {
            match d.decode(&mut src).unwrap() {
                Step::Pcm(PcmBlock::I16(s)) => got.extend_from_slice(s),
                Step::NeedData(_) => src.refill(),
                _ => break,
            }
        }
        let t = target as usize;
        let n = got.len().min(64).min(all.len() - t);
        assert_eq!(&got[..n], &all[t..t + n], "target {target}");
    }
}

#[test]
fn garbage_terminates() {
    let mut x = 0x1234_5678u32;
    let mut data: Vec<u8> = (0..20_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect();
    // Sprinkle plausible headers so the decoder locks on and decodes noise.
    for i in (0..data.len() - 4).step_by(417) {
        data[i..i + 4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
    }
    let mut src = SliceSource::ring(&data, 4096);
    let mut arena = std::vec![0u8; ARENA];
    let Ok((mut d, _)) = Mp3Decoder::open(&mut src, &mut arena, &ContainerInfo::default()) else { return };
    for _ in 0..1_000_000 {
        match d.decode(&mut src) {
            Ok(Step::EndOfStream) => return,
            Ok(Step::NeedData(_)) => src.refill(),
            _ => {}
        }
    }
    panic!("no end");
}

/// Every header the stream layer lets through: its frame fits the frame
/// buffer and holds its side information (which is why neither is asked).
#[test]
fn every_frame_length_fits() {
    let mut n = 0;
    for h1 in 0..=255u8 {
        for h2 in 0..=255u8 {
            for h3 in [0x00, 0xC0] {
                let Some(h) = MpegHeader::parse([0xFF, h1, h2, h3]) else { continue };
                if h.layer == 3 && h.bitrate != 0 {
                    let len = h.frame_len(0) as usize;
                    assert!(len <= MAX_FRAME && len >= 6 + side_info_len(&h), "{h:?}: {len}");
                    n += 1;
                }
            }
        }
    }
    // Versions, rates, bit rates; padding, CRC, the private bit, channels.
    assert_eq!(n, 3 * 3 * 14 * 2 * 2 * 2 * 2);
}

/// Offset of the Info tag in [`SINE`], and of its first audio frame.
fn sine_parts() -> (usize, usize) {
    let tag = SINE.windows(4).position(|w| w == b"Info").unwrap();
    let head = tag - 4 - 17;
    let h = MpegHeader::parse(SINE[head..head + 4].try_into().unwrap()).unwrap();
    (tag, head + h.frame_len(0) as usize)
}

/// A file whose Info tag counts 0 frames (its encoder wrote to a
/// pipe) was taken for one without sound and ended at once.
#[test]
fn frame_count_of_zero_played_nothing() {
    let (_, all, _) = decode_all(SINE, 0);
    let (tag, _) = sine_parts();
    let mut f = SINE.to_vec();
    // The counts of frames and of bytes.
    f[tag + 8..tag + 16].fill(0);
    let (info, pcm, corrupt) = decode_all(&f, 1000);
    assert_eq!((info.frames, corrupt), (None, 0));
    // The encoder's delay is still cut off; the padding is not known.
    assert_eq!(pcm[..all.len()], all[..]);
    assert!(pcm.len() > all.len() && pcm.len() < all.len() + 2 * 1152);
}

/// With a frame CRC (`lame -p`) the tag lies where it does
/// without one; it was looked for two bytes on, so the header frame was
/// played and the sound was not cut to its length.
#[test]
fn info_tag_of_a_file_with_checksums() {
    let (want, all, _) = decode_all(SINE, 0);
    let (tag, audio) = sine_parts();
    let mut f = SINE.to_vec();
    f[tag - 4 - 17 + 1] &= !1;
    let (info, pcm, _) = decode_all(&f, 0);
    assert_eq!((info, &pcm), (want, &all));
    // Behind the CRC, as other encoders write it.
    f.copy_within(tag..audio - 2, tag + 2);
    let (info, pcm, _) = decode_all(&f, 0);
    assert_eq!((info, &pcm), (want, &all));
}

/// [`SINE`]'s audio in frames of 40 kbit/s with a CRC: the same sound, the
/// main data as far back in the reservoir as it goes.
fn sine_with_checksums() -> Vec<u8> {
    let (_, mut at) = sine_parts();
    // Side information, and where the main data starts in all of it.
    let (mut side, mut from, mut main) = (Vec::new(), Vec::new(), Vec::new());
    while at + 4 <= SINE.len() {
        let h = MpegHeader::parse(SINE[at..at + 4].try_into().unwrap()).unwrap();
        let len = h.frame_len(0) as usize;
        let s: [u8; 17] = SINE[at + 4..at + 21].try_into().unwrap();
        from.push(main.len() - (usize::from(s[0]) << 1 | usize::from(s[1]) >> 7));
        side.push(s);
        main.extend(&SINE[at + 21..at + len]);
        at += len;
    }
    from.push(main.len());
    // 130 bytes a frame, 23 of them before the main data.
    const ROOM: usize = 130 - 23;
    let mut new = std::vec![0u8; ROOM * side.len()];
    let mut end = 0usize;
    for (i, s) in side.iter_mut().enumerate() {
        let start = end.max((ROOM * i).saturating_sub(511));
        let data = &main[from[i]..from[i + 1]];
        end = start + data.len();
        assert!(start <= ROOM * i && end <= ROOM * (i + 1));
        new[start..end].copy_from_slice(data);
        let back = ROOM * i - start;
        (s[0], s[1]) = ((back >> 1) as u8, s[1] & 0x7F | (back as u8 & 1) << 7);
    }
    let mut f = Vec::new();
    for (s, m) in side.iter().zip(new.chunks(ROOM)) {
        // (The decoder does not check the CRC.)
        f.extend([0xFF, 0xFA, 0x20, 0xC0, 0, 0]);
        f.extend(s);
        f.extend(m);
    }
    f
}

/// Seeks in a stream with CRCs: the walk counts how much main data each
/// frame brings, and goes back far enough to have what the target needs.
#[test]
fn seeks_with_checksums() {
    let (_, audio) = sine_parts();
    let (_, all, _) = decode_all(&SINE[audio..], 4096);
    let f = sine_with_checksums();
    let (_, pcm, corrupt) = decode_all(&f, 4096);
    assert_eq!((pcm.len(), corrupt), (all.len(), 0));
    assert!(pcm == all);
    let frames = all.len() as u64 / 1152;
    for frame in 0..frames {
        let mut src = SliceSource::ring(&f, 4096);
        let mut arena = std::vec![0u8; ARENA];
        let (mut d, _) = Mp3Decoder::open(&mut src, &mut arena, &ContainerInfo::default()).unwrap();
        while let SeekStep::NeedData(_) = d.seek(&mut src, frame * 1152).unwrap() {
            src.refill();
        }
        loop {
            match d.decode(&mut src).unwrap() {
                Step::Pcm(PcmBlock::I16(s)) => {
                    let t = frame as usize * 1152;
                    assert!(*s == all[t..t + s.len()], "frame {frame}");
                    break;
                }
                Step::NeedData(_) => src.refill(),
                _ => panic!("frame {frame}: no sound"),
            }
        }
    }
}

/// The mode extension was read whatever the mode: a mono file
/// with its intensity bit set lost its sound, and in plain stereo one
/// channel was written over by the other. It speaks only in joint stereo.
#[test]
fn the_bits_of_joint_stereo_in_other_modes() {
    for b in 0..=255u8 {
        let h = header::Header([0xFF, 0xFB, 0x90, b]);
        let (joint, ext) = (b >> 6 == 1, b >> 4 & 3);
        assert_eq!((h.is_i_stereo(), h.is_ms_stereo()), (joint && ext & 1 != 0, joint && ext & 2 != 0));
    }
    let (_, audio) = sine_parts();
    let (_, all, _) = decode_all(&SINE[audio..], 0);
    let (mut f, mut at) = (SINE[audio..].to_vec(), 0);
    while at + 4 <= f.len() {
        let h = MpegHeader::parse(f[at..at + 4].try_into().unwrap()).unwrap();
        f[at + 3] |= 0x30;
        at += h.frame_len(0) as usize;
    }
    let (info, pcm, corrupt) = decode_all(&f, 0);
    assert_eq!((info.channels, corrupt), (1, 0));
    assert!(pcm == all);
}

/// A silent frame of 417 bytes: MPEG-1, 128 kbit/s, 44.1 kHz, stereo.
fn silent() -> Vec<u8> {
    let mut f = std::vec![0u8; 417];
    f[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
    f
}

#[test]
fn vbri_header() {
    let mut f = silent();
    f[36..40].copy_from_slice(b"VBRI");
    f[46..50].copy_from_slice(&5000u32.to_be_bytes());
    f[50..54].copy_from_slice(&10u32.to_be_bytes());
    // More frames than it says: the file ends where the header says.
    for _ in 0..12 {
        f.extend(silent());
    }
    let (info, pcm, corrupt) = decode_all(&f, 1000);
    assert_eq!((info.frames, info.delay, corrupt), (Some(11_520), 0, 0));
    // 40,000 bits in 0.261 s.
    assert_eq!(info.bitrate, 153_125);
    assert_eq!(pcm, std::vec![0i16; 2 * 11_520]);
}

/// Delay and padding from outside the stream (iTunes writes them as a
/// comment): what is in the file counts, unless it says nothing.
#[test]
fn gapless_from_the_container() {
    let (_, audio) = sine_parts();
    let hint = ContainerInfo { gapless: Some(crate::Gapless { delay: 1105, padding: 47 }), ..ContainerInfo::default() };
    let info = |f: &[u8]| Mp3Decoder::inspect(&SliceSource::new(f), &hint).unwrap().info;
    assert_eq!((info(SINE).delay, info(SINE).frames), (1105, Some(13_230)));
    assert_eq!((info(&SINE[audio..]).delay, info(&SINE[audio..]).frames), (1105, None));
    // A count of frames, but no word of the encoder's delay.
    let (tag, _) = sine_parts();
    let mut f = SINE.to_vec();
    let count = u32::from_be_bytes(f[tag + 8..tag + 12].try_into().unwrap());
    let lame = tag + SINE[tag..].windows(3).position(|w| w == b"LAM" || w == b"Lav").unwrap();
    f[lame..lame + 4].fill(b'-');
    assert_eq!((info(&f).delay, info(&f).frames), (1105, Some(u64::from(count) * 1152 - 47 - 1105)));
}

/// An APEv2 tag's header or footer.
fn ape(size: u32, flags: u32) -> Vec<u8> {
    let mut v = b"APETAGEX".to_vec();
    for x in [2000, size, 1, flags, 0, 0] {
        v.extend(x.to_le_bytes());
    }
    v
}

/// Tags between two frames (files joined with `cat`): not a sample is lost
/// or added, and nothing in them is taken for sound.
///
/// Behind an APEv2 footer as many bytes were skipped as the tag
/// before it was long, with all the frames in them; and a tag whose header
/// was only partly in the ring was searched for frames.
#[test]
fn tags_in_the_stream_cost_no_sound() {
    let (_, all, _) = decode_all(SINE, 0);
    let (_, audio) = sine_parts();
    let len = |at: usize| MpegHeader::parse(SINE[at..at + 4].try_into().unwrap()).unwrap().frame_len(0);
    // Between the fourth and the fifth frame of sound.
    let at = (0..4).fold(audio, |at, _| at + len(at) as usize);
    // What would be frames, were it not in a tag.
    let trap = SINE[audio..audio + 400].to_vec();
    let mut id3v1 = b"TAG".to_vec();
    id3v1.extend(&trap[..125]);
    let mut id3v2 = b"ID3\x03\x00\x00\x00\x00\x03\x10".to_vec();
    id3v2.extend(&trap);
    let mut whole = ape(432, 0xA000_0000);
    whole.extend(&trap);
    whole.extend(ape(432, 0x8000_0000));
    let footer = ape(432, 0);
    for tag in [id3v1, id3v2, whole, footer] {
        for end in [false, true] {
            let mut f = SINE[..at].to_vec();
            f.extend(&tag);
            f.extend(&SINE[at..]);
            if end {
                f.extend(&tag);
            }
            for ring in [0, 300, 999, 1000, 1003, 1010, 1020] {
                let (_, pcm, corrupt) = decode_all(&f, ring);
                assert_eq!(corrupt, 0, "{:?} ring {ring}", &tag[..4]);
                assert!(pcm == all, "{:?} ring {ring}", &tag[..4]);
            }
        }
    }
}

/// Of files joined with `cat` only the first one was
/// played, up to the count in its Info tag. All of them are now, with their
/// tags stepped over; the first one's sound is exactly what it is alone.
#[test]
fn joined_files_ended_with_the_first() {
    let (one, all, _) = decode_all(SINE, 0);
    let (_, audio) = sine_parts();
    // The parts behind the first: their Info frames are silence.
    let part = SINE[audio..].repeat(20);
    let mut id3v1 = b"TAG".to_vec();
    id3v1.resize(128, 0);
    let mut id3v2 = b"ID3\x03\x00\x00\x00\x00\x03\x10".to_vec();
    id3v2.extend(&SINE[audio..audio + 400]);
    let mut covers = ape(60_000, 0xA000_0000);
    covers.extend(std::vec![0xFFu8; 60_000 - 32]);
    covers.extend(ape(60_000, 0x8000_0000));
    let (_, behind, _) = decode_all(&part, 0);
    for between in [&[][..], &id3v1, &id3v2, &covers, &[id3v1.clone(), id3v2.clone()].concat()] {
        let mut f = SINE.to_vec();
        f.extend(between);
        f.extend(&part);
        f.extend(&id3v1);
        for ring in [0, 1000, 3000, 8192] {
            let (_, pcm, corrupt) = decode_all(&f, ring);
            assert_eq!(corrupt, 0, "ring {ring}");
            assert!(pcm[..all.len()] == all, "ring {ring}: the first part");
            assert_eq!(pcm.len(), all.len() + behind.len(), "ring {ring}");
            // (The first frames blend with what was before them.)
            assert!(pcm[all.len() + 3 * 1152..] == behind[3 * 1152..], "ring {ring}: the others");
        }
    }
    // Whole files: about as long as shown, and a place in the third is found.
    let f = SINE.repeat(20);
    let mut src = SliceSource::ring(&f, 4096);
    let mut arena = std::vec![0u8; ARENA];
    let (mut d, info) = Mp3Decoder::open(&mut src, &mut arena, &ContainerInfo::default()).unwrap();
    let (_, pcm, corrupt) = decode_all(&f, 4096);
    assert_eq!(corrupt, 0);
    let shown = info.frames.unwrap() as usize;
    assert!(shown > 19 * one.frames.unwrap() as usize && shown.abs_diff(pcm.len()) < pcm.len() / 4, "{shown}");
    // Info frames are silence, not noise.
    assert!(pcm.iter().all(|s| i32::from(*s).abs() < 6000));
    let target = 40_000u64;
    while let SeekStep::NeedData(_) = d.seek(&mut src, target).unwrap() {
        src.refill();
    }
    let mut got = Vec::new();
    loop {
        match d.decode(&mut src).unwrap() {
            Step::Pcm(PcmBlock::I16(s)) => got.extend_from_slice(s),
            Step::NeedData(_) => src.refill(),
            _ => break,
        }
    }
    // The same sound to the end; places count the first part's padding.
    assert!(got.len() > 200_000 && pcm.ends_with(&got[..]), "{}", got.len());
    let early = pcm.len() - got.len();
    assert!(target as usize - early < 1152, "{early}");
}

/// What lies behind a file and is not sound stays silent, however long it
/// is, and the end stays exact.
#[test]
fn nothing_behind_the_count_is_played() {
    let (one, all, _) = decode_all(SINE, 0);
    let (_, audio) = sine_parts();
    let mut noise = Vec::new();
    let mut x = 1u32;
    while noise.len() < 400_000 {
        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        noise.push((x >> 24) as u8);
    }
    let len = MpegHeader::parse(SINE[audio..audio + 4].try_into().unwrap()).unwrap().frame_len(0) as usize;
    // Single headers, each with something else where the next should be.
    let mut lone = Vec::new();
    for k in 0..300 {
        lone.extend(&SINE[audio..audio + 4]);
        lone.extend(std::vec![k as u8 & 0x7F; len + 1]);
    }
    // Three frames in a row are not enough, and those of another rate none.
    let three = [&SINE[audio..audio + 3 * len], &std::vec![0; 20_000][..]].concat();
    let mut cover = ape(100_000, 0xA000_0000);
    cover.extend(SINE[audio..].repeat(60).iter().take(100_000 - 32));
    cover.extend(ape(100_000, 0x8000_0000));
    let other = silent().repeat(60);
    let small = SINE[audio..audio + 500].to_vec();
    let mut other_rate = other.clone();
    other_rate.chunks_mut(417).for_each(|f| f[2] = 0x94);
    for behind in [noise, lone, three, cover, other_rate, small, std::vec![0; 50_000], std::vec![0xFF; 50_000]] {
        let mut f = SINE.to_vec();
        f.extend(&behind);
        for ring in [0, 1000, 8192] {
            let (info, pcm, _) = decode_all(&f, ring);
            assert!(pcm == all, "{:?} ring {ring}: {} samples", &behind[..8], pcm.len());
            assert_eq!(info.delay, one.delay);
        }
    }
}

/// A tag that says it is longer than the file, or than any tag.
#[test]
fn tags_with_a_wrong_length() {
    let (_, all, _) = decode_all(SINE, 0);
    // To the end of the file and beyond: the sound before it plays.
    let mut f = SINE.to_vec();
    f.extend(ape(1_000_000, 0x2000_0000));
    f.extend([0u8; 50]);
    for ring in [0, 1000] {
        assert_eq!(decode_all(&f, ring).1, all);
    }
    // Not to be believed: only the header is skipped.
    let (_, audio) = sine_parts();
    let first = audio + MpegHeader::parse(SINE[audio..audio + 4].try_into().unwrap()).unwrap().frame_len(0) as usize;
    let mut f = SINE[..first].to_vec();
    f.extend(ape(u32::MAX, 0x2000_0000));
    f.extend(&SINE[first..]);
    assert_eq!(decode_all(&f, 1000).1, all);
}

/// Bytes that are nothing at all: reported once, then the sound goes on
/// where it was.
#[test]
fn junk_between_frames_is_reported_and_skipped() {
    let (_, all, _) = decode_all(SINE, 0);
    let (_, audio) = sine_parts();
    let h = MpegHeader::parse(SINE[audio..audio + 4].try_into().unwrap()).unwrap();
    let at = audio + h.frame_len(0) as usize;
    let mut f = SINE[..at].to_vec();
    // A stray sync byte, and a header of another rate and layer.
    f.extend([1, 2, 3, 0xFF, 5, 0xFF, 0xFB, 0x94, 0x00, 0xFF, 0xFD, 0x90, 0x00, 7]);
    f.extend(&SINE[at..]);
    for ring in [0, 300] {
        let (_, pcm, corrupt) = decode_all(&f, ring);
        assert_eq!((corrupt, pcm == all), (1, true), "ring {ring}");
    }
}

#[test]
fn what_is_refused_and_what_waits_for_data() {
    let inspect = |s: &SliceSource<'_>| Mp3Decoder::inspect(s, &ContainerInfo::default()).map(|p| p.info.rate);
    // Layer II.
    let mut two = std::vec![0u8; 1253];
    for at in [0, 417, 835] {
        two[at..at + 4].copy_from_slice(&[0xFF, 0xFD, if at == 417 { 0x82 } else { 0x80 }, 0x00]);
    }
    assert_eq!(inspect(&SliceSource::new(&two)), Err(OpenError::Unsupported(Unsupported::Encoding)));
    // No frame in the first 8 KiB: more data is asked for up to there.
    let mut f = std::vec![0u8; 20_000];
    assert_eq!(inspect(&SliceSource::ring(&f, 3000)), Err(OpenError::NeedData(7096)));
    assert_eq!(inspect(&SliceSource::ring(&f, 7000)), Err(OpenError::NeedData(8192)));
    assert_eq!(inspect(&SliceSource::ring(&f, 9000)), Err(OpenError::Unsupported(Unsupported::NotThisFormat)));
    // A frame there, the next one not yet read.
    f.truncate(2000);
    f.extend(silent());
    f.extend(silent());
    assert_eq!(inspect(&SliceSource::ring(&f, 2300)), Err(OpenError::NeedData(2421)));
    assert_eq!(inspect(&SliceSource::ring(&f, 2421)), Ok(44_100));
}

/// Seeks in a file longer than the frame index: it keeps every second, then
/// every fourth frame.
#[test]
fn seeks_beyond_the_index() {
    let (_, audio) = sine_parts();
    let f = SINE[audio..].repeat(60);
    let (info, all, corrupt) = decode_all(&f, 4096);
    assert_eq!((info.frames, corrupt), (None, 0));
    let frames = all.len() / 1152;
    assert!(frames > 2 * INDEX_LEN, "{frames}");
    let mut src = SliceSource::ring(&f, 4096);
    let mut arena = std::vec![0u8; ARENA];
    let (mut d, _) = Mp3Decoder::open(&mut src, &mut arena, &ContainerInfo::default()).unwrap();
    // Forwards first (the index grows by walking), then back and forth.
    for frame in [700, 5, 300, 699, 257, 511, 0, 640] {
        let target = frame * 1152 + 77;
        while let SeekStep::NeedData(_) = d.seek(&mut src, target).unwrap() {
            src.refill();
        }
        let mut got = Vec::new();
        while got.len() < 3000 {
            match d.decode(&mut src).unwrap() {
                Step::Pcm(PcmBlock::I16(s)) => got.extend_from_slice(s),
                Step::NeedData(_) => src.refill(),
                _ => break,
            }
        }
        let t = target as usize;
        got.truncate(3000);
        assert!(got.len() > 1000 && got == all[t..t + got.len()], "frame {frame}");
    }
    assert_eq!(d.stride, 4);
    for (i, e) in d.index[..d.n_index].iter().enumerate() {
        assert_eq!(e[0], 4 * i as u32);
        assert_eq!(f[e[1] as usize], 0xFF);
    }
}

/// Frames cut off inside the header or the side information: no sound, and
/// the next good frame starts afresh.
#[test]
fn frames_too_short_for_their_side_information() {
    let f = silent();
    let mut mem = std::vec![0u8; ARENA];
    let st = Arena::new(&mut mem).one::<State>().unwrap();
    let mut pcm = [7i16; MAX_SAMPLES_PER_FRAME];
    for n in [0, 3, 4, 20, 35] {
        assert_eq!(st.decode_frame(&f[..n], &mut pcm), 0, "{n} bytes");
    }
    assert_eq!(pcm, [7; MAX_SAMPLES_PER_FRAME]);
    assert_eq!(st.decode_frame(&f, &mut pcm), 1152);
    assert_eq!(pcm, [0; MAX_SAMPLES_PER_FRAME]);
}

#[test]
fn bits_past_the_limit_are_zero() {
    let mut b = bits::BitReader::new(&[0xFF, 0xFF, 0xFF], 2);
    assert_eq!(b.get_bits(12), 0xFFF);
    // The buffer has them, the limit does not.
    assert_eq!((b.get_bits(5), b.pos), (0, 17));
}

/// Side information whose tables are the band widths of a header.
fn gr(hdr: header::Header, long: u8, short: u8, kind: u8) -> layer3::GrInfo {
    let mut g: layer3::GrInfo = bytemuck::Zeroable::zeroed();
    (g.n_long_sfb, g.n_short_sfb, g.sfb_kind) = (long, short, kind);
    g.sfb_sr = hdr.my_sample_rate().saturating_sub(1);
    g
}

/// Lengths of the scalefactors and how many there are of each, long, mixed
/// and short, by ISO 13818-3 §2.4.3.2 (`c`: scalefac_compress).
fn lsf_scalefactors(c: u32, intensity: bool) -> ([u32; 4], [[usize; 4]; 3]) {
    let i = c >> 1;
    match (intensity, c) {
        (false, 0..400) => {
            ([(c >> 4) / 5, (c >> 4) % 5, (c % 16) >> 2, c % 4], [[6, 5, 5, 5], [6, 9, 9, 9], [9, 9, 9, 9]])
        }
        (false, 400..500) => {
            ([((c - 400) >> 2) / 5, ((c - 400) >> 2) % 5, c % 4, 0], [[6, 5, 7, 3], [6, 9, 12, 6], [9, 9, 12, 6]])
        }
        (false, _) => ([(c - 500) / 3, (c - 500) % 3, 0, 0], [[11, 10, 0, 0], [15, 18, 0, 0], [18, 18, 0, 0]]),
        (true, 0..360) => ([i / 36, i % 36 / 6, i % 36 % 6, 0], [[7, 7, 7, 0], [6, 15, 12, 0], [12, 12, 12, 0]]),
        (true, 360..488) => (
            [((i - 180) % 64) >> 4, ((i - 180) % 16) >> 2, (i - 180) % 4, 0],
            [[6, 6, 6, 3], [6, 12, 9, 6], [12, 9, 9, 6]],
        ),
        (true, _) => ([(i - 244) / 3, (i - 244) % 3, 0, 0], [[8, 8, 5, 0], [6, 18, 9, 0], [15, 12, 9, 0]]),
    }
}

/// The scalefactors of MPEG-2, for the right channel of intensity stereo
/// the positions in its place: every value of scalefac_compress.
#[test]
fn scalefactors_of_mpeg_2_by_the_standard() {
    let mut seed = 5u32;
    let data: Vec<u8> = (0..64)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 24) as u8
        })
        .collect();
    // MPEG-2, joint stereo with and without intensity.
    for (ext, ch, c) in (0..512).flat_map(|c| [(0x10, 0, c), (0x10, 1, c), (0x00, 1, c)]) {
        let hdr = header::Header([0xFF, 0xF3, 0x90, 0x40 | ext]);
        let (bits, counts) = lsf_scalefactors(c, ext != 0 && ch == 1);
        for (layout, (long, short)) in [(22, 0), (6, 30), (0, 39)].into_iter().enumerate() {
            let mut g = gr(hdr, long, short, 0);
            (g.scalefac_compress, g.global_gain) = (c as u16, 210);
            let mut bs = bits::BitReader::new(&data, 64);
            let (mut ist, mut scf) = ([0u8; 39], [0f32; 40]);
            layer3::decode_scalefactors(hdr, &mut ist, &mut bs, &g, &mut scf, ch);
            // The same, read bit by bit.
            let (mut at, mut k) = (0, 0);
            for (&n, &count) in bits.iter().zip(&counts[layout]) {
                for _ in 0..count {
                    let v = (0..n)
                        .fold(0u32, |v, i| v << 1 | u32::from(data[(at + i) as usize / 8] >> (7 - (at + i) % 8) & 1));
                    at += n;
                    // The largest one: no position.
                    let pos = if n > 0 && v == (1 << n) - 1 { 255 } else { v };
                    let what = (c, ch, ext, layout, k);
                    assert_eq!(u32::from(ist[k]), pos, "{what:?}");
                    // Half a step of 6 dB each, below the band without one.
                    let (got, want) = (f64::from(scf[k] / scf[36]), (-f64::from(v) / 2.0).exp2());
                    if layout == 2 {
                        assert!((got / want - 1.0).abs() < 1e-5, "{what:?}: {got} {want}");
                    }
                    k += 1;
                }
            }
            assert_eq!(bs.pos as u32, at, "{:?}", (c, ch, ext, layout));
        }
    }
}

/// Intensity stereo against the formulas of ISO 11172-3 §2.4.3.4.9.3 and
/// ISO 13818-3 §2.4.3.2: the bands above the right channel's last value are
/// the left one's, divided by position.
#[test]
fn intensity_stereo_by_the_standard() {
    // Header bytes, band layout (long, short, kind), scalefac_compress of
    // the right channel (MPEG-2: its lowest bit is intensity_scale).
    for (h, layout, scale) in [
        ([0xFF, 0xFB, 0x90, 0x50], (22, 0, 0), 0),
        ([0xFF, 0xFB, 0x90, 0x70], (22, 0, 0), 0),
        ([0xFF, 0xFB, 0x90, 0x50], (0, 39, 1), 0),
        ([0xFF, 0xF3, 0x90, 0x50], (22, 0, 0), 0),
        ([0xFF, 0xF3, 0x90, 0x50], (22, 0, 0), 1),
        ([0xFF, 0xF3, 0x90, 0x70], (0, 39, 1), 1),
    ] {
        let hdr = header::Header(h);
        let (long, short, kind) = layout;
        let mut infos = [gr(hdr, long, short, kind); 2];
        infos[1].scalefac_compress = scale;
        let bands: Vec<usize> = infos[0].sfbtab().iter().map(|&w| w as usize).take_while(|&w| w != 0).collect();
        // The right channel is silent from band 9 on.
        let first = 9;
        let below: usize = bands[..first].iter().sum();
        let mut g = [0f32; 1152];
        for (i, v) in g[..576].iter_mut().enumerate() {
            *v = 1.0 + i as f32;
        }
        for (i, v) in g[576..576 + below].iter_mut().enumerate() {
            *v = 0.5 * i as f32 + 0.25;
        }
        let before = g;
        let mut pos = [0u8; 39];
        for (i, p) in pos.iter_mut().enumerate() {
            *p = (i % 9) as u8;
        }
        layer3::intensity_stereo(&mut g, &mut pos, &infos, hdr);
        let ms = h[3] & 0x20 != 0;
        let mut at = 0;
        // (The last bands have no position of their own.)
        for (b, &w) in bands.iter().enumerate().take(bands.len() - 3) {
            let p = (b % 9) as i32;
            let mpeg1 = h[1] == 0xFB;
            for i in at..at + w {
                let (l, r) = (before[i], before[576 + i]);
                let want = if b >= first && (!mpeg1 || p < 7) {
                    // The left channel's scale factors are 3 dB down with
                    // mid/side stereo on (`decode_scalefactors`).
                    let x = l * if ms { 2f32.sqrt() } else { 1.0 };
                    if mpeg1 {
                        let ratio = (p as f32 * core::f32::consts::PI / 12.0).tan();
                        (x * ratio / (1.0 + ratio), x / (1.0 + ratio))
                    } else {
                        let io = if scale == 1 { 0.5f32.sqrt() } else { 0.5f32.powf(0.25) };
                        let k = io.powi((p + 1) / 2);
                        if p % 2 == 1 { (x * k, x) } else { (x, x * k) }
                    }
                } else if ms {
                    (l + r, l - r)
                } else {
                    (l, r)
                };
                let near = |a: f32, b: f32| (a - b).abs() <= 1e-4 * (1.0 + b.abs());
                assert!(
                    near(g[i], want.0) && near(g[576 + i], want.1),
                    "{h:x?} {layout:?} band {b} line {i}: {:?}, not {want:?}",
                    (g[i], g[576 + i])
                );
            }
            at += w;
        }
    }
}

/// The bands without a position of their own take the one before them, or
/// the middle when the right channel reaches there.
#[test]
fn intensity_position_of_the_top_band() {
    let hdr = header::Header([0xFF, 0xFB, 0x90, 0x50]);
    let infos = [gr(hdr, 22, 0, 0); 2];
    for (reach, want) in [(10, 5), (560, 3)] {
        let mut g = [0f32; 1152];
        g[576 + reach] = 1.0;
        let mut pos = [1u8; 39];
        pos[20] = 5;
        layer3::intensity_stereo(&mut g, &mut pos, &infos, hdr);
        assert_eq!(pos[21], want, "right channel up to line {reach}");
    }
}

/// Short blocks go from (window, line) to (line, window) order. The one
/// layout whose bands run past the channel's 576 lines is MPEG-2.5's 8 kHz
/// mixed block: its last band goes on in the memory behind.
#[test]
fn reorder_transposes_every_band() {
    let mut split = 0;
    for h1 in [0xFB, 0xF3, 0xE3] {
        for h2 in [0x90, 0x94, 0x98] {
            for kind in [1u8, 2] {
                let hdr = header::Header([0xFF, h1, h2, 0]);
                let long: u8 = if kind == 1 {
                    0
                } else if hdr.test_mpeg1() {
                    8
                } else {
                    6
                };
                let info = gr(hdr, long, if kind == 1 { 39 } else { 30 }, kind);
                let sfb = &info.sfbtab()[usize::from(long)..];
                // As `decode_granule` cuts it.
                let from = if kind == 1 { 0 } else { 2usize << u32::from(hdr.my_sample_rate() == 2) } * 18;
                let mut mem: Vec<f32> = (0..576 - from + 40).map(|i| i as f32).collect();
                let mut want = mem.clone();
                let mut base = 0;
                for &w in sfb.iter().take_while(|&&w| w != 0).step_by(3) {
                    let w = usize::from(w);
                    for k in 0..3 * w {
                        want[base + k] = mem[base + (k % 3) * w + k / 3];
                    }
                    base += 3 * w;
                }
                split += u32::from(base > 576 - from);
                let (g, spill) = mem.split_at_mut(576 - from);
                layer3::reorder(g, spill, sfb);
                assert_eq!(mem, want, "{h1:x} {h2:x} kind {kind}");
            }
        }
    }
    assert_eq!(split, 1);
}

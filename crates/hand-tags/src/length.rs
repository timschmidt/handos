//! Playing time from the first bytes of a stream, where the format puts it
//! there: FLAC `STREAMINFO`, the MPEG Xing/Info/VBRI header (or the
//! bitrate of a constant-rate stream), WAV `fmt `/`data`, AIFF `COMM`.

use hand_audio::probe::{MpegHeader, Sync, find_mpeg_sync};
use hand_audio::{Format, View};

fn be32(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(o..o + 4)?.try_into().ok()?))
}
fn le32(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}

fn ms(frames: u64, rate: u32) -> Option<u32> {
    (rate != 0).then(|| (frames.saturating_mul(1000) / u64::from(rate)).min(u64::from(u32::MAX)) as u32)
}

/// Milliseconds of audio, from `head` (the bytes at file offset `head_at`,
/// just after any leading ID3v2 tags) and the file length; `None` when
/// they do not tell.
#[must_use]
pub fn duration_ms(format: Format, head: &[u8], head_at: u64, file_len: u64) -> Option<u32> {
    match format {
        Format::Flac => flac(head),
        Format::Mpeg => mpeg(head, file_len.saturating_sub(head_at)),
        Format::Wav => wav(head),
        Format::Aiff => aiff(head),
        _ => None,
    }
}

fn flac(h: &[u8]) -> Option<u32> {
    if h.get(..4)? != b"fLaC" || h.get(4)? & 0x7F != 0 {
        return None;
    }
    let si = h.get(8..26)?;
    let rate = (u32::from(si[10]) << 12) | (u32::from(si[11]) << 4) | (u32::from(si[12]) >> 4);
    let total = (u64::from(si[13] & 0x0F) << 32) | u64::from(be32(si, 14)?);
    if total == 0 {
        return None;
    }
    ms(total, rate)
}

fn mpeg(h: &[u8], stream_len: u64) -> Option<u32> {
    let v = View::new(h, &[]);
    let Sync::Found(at) = find_mpeg_sync(&v, true, 3) else { return None };
    let hdr = MpegHeader::parse(h.get(at..at + 4)?.try_into().ok()?)?;
    let side = match (hdr.version, hdr.channels) {
        (1, 1) => 17,
        (1, _) => 32,
        (_, 1) => 9,
        _ => 17,
    };
    // The tag's frames and bytes; 0 (an encoder that wrote to a pipe) says
    // nothing. With a frame CRC, LAME writes it over the side information's
    // end, others behind that.
    let x = at + 4 + side;
    let mut count = (None, None);
    if let Some(x) = [x, x + 2].into_iter().find(|&x| matches!(h.get(x..x + 4), Some(b"Xing" | b"Info"))) {
        let flags = be32(h, x + 4)?;
        if flags & 1 != 0 {
            count = (Some(be32(h, x + 8)?), be32(h, x + 12).filter(|_| flags & 2 != 0));
        }
    } else if h.get(at + 36..at + 40) == Some(b"VBRI") {
        count = (Some(be32(h, at + 50)?), be32(h, at + 46));
    }
    if let Some(frames) = count.0.filter(|&n| n != 0) {
        let samples = u64::from(frames) * u64::from(hdr.samples);
        // Joined files, as the decoder has it: much longer than the first
        // one's tag says.
        let rest = stream_len.saturating_sub(at as u64);
        let samples = match count.1.map(u64::from) {
            Some(b) if b != 0 && rest > b + (16 << 10) && rest / 2 >= b => samples.saturating_mul(rest) / b,
            _ => samples,
        };
        return ms(samples, hdr.rate);
    }
    // Frames of several bit rates and no count: no length rather than a
    // wrong one.
    let mut next = at;
    while let Some(f) = v.array(next).and_then(MpegHeader::parse).filter(|f| hdr.compatible(f)) {
        if f.bitrate != hdr.bitrate {
            return None;
        }
        next += (f.frame_len(0) as usize).max(4);
    }
    if hdr.bitrate == 0 {
        return None;
    }
    // Constant bitrate: bytes × 8 / kbit/s = ms (trailing tags included;
    // at most 128 + a few hundred bytes).
    let bytes = stream_len.saturating_sub(at as u64);
    Some((bytes.saturating_mul(8) / u64::from(hdr.bitrate)).min(u64::from(u32::MAX)) as u32)
}

/// Where the chunk behind the one at `off` begins; `None` if that is not in
/// `h`. A size may be so near 2^32 that the sum does not fit the device's
/// `usize`.
fn after(h: &[u8], off: usize, size: u32) -> Option<usize> {
    let size = usize::try_from(size).ok()?;
    off.checked_add(8)?.checked_add(size)?.checked_add(size & 1).filter(|o| *o < h.len())
}

fn wav(h: &[u8]) -> Option<u32> {
    if h.get(..4)? != b"RIFF" || h.get(8..12)? != b"WAVE" {
        return None;
    }
    let mut off = 12;
    let mut byte_rate = None;
    while let Some(id) = h.get(off..off + 4) {
        let size = le32(h, off + 4)?;
        if id == b"fmt " {
            byte_rate = le32(h, off + 16);
        } else if id == b"data" {
            let br = byte_rate?;
            return (br != 0).then(|| (u64::from(size) * 1000 / u64::from(br)).min(u64::from(u32::MAX)) as u32);
        }
        off = after(h, off, size)?;
    }
    None
}

/// 80-bit IEEE extended (big endian) → integer (sample rates).
fn ext80(b: &[u8]) -> Option<u32> {
    let exp = i32::from(u16::from_be_bytes([b[0], b[1]]) & 0x7FFF) - 16383;
    let mant = u64::from_be_bytes(b.get(2..10)?.try_into().ok()?);
    if !(0..32).contains(&exp) {
        return None;
    }
    Some((mant >> (63 - exp)) as u32)
}

fn aiff(h: &[u8]) -> Option<u32> {
    if h.get(..4)? != b"FORM" || !matches!(h.get(8..12)?, b"AIFF" | b"AIFC") {
        return None;
    }
    let mut off = 12;
    while let Some(id) = h.get(off..off + 4) {
        let size = be32(h, off + 4)?;
        if id == b"COMM" {
            let c = h.get(off + 8..off + 8 + 18)?;
            let frames = be32(c, 2)?;
            return ms(u64::from(frames), ext80(&c[8..18])?);
        }
        off = after(h, off, size)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    /// Sizes near 2^32 once overflowed the device's 32 bits; run this for
    /// such a target too.
    #[test]
    fn chunks_as_long_as_can_be() {
        for size in (0..40).map(|k| u32::MAX - k).chain([1 << 31, (1 << 31) - 1, 1 << 30]) {
            for (format, magic, kind) in [(Format::Wav, b"RIFF", b"WAVE"), (Format::Aiff, b"FORM", b"AIFF")] {
                let mut h = Vec::from(*magic);
                h.extend_from_slice(&[0; 4]);
                h.extend_from_slice(kind);
                h.extend_from_slice(b"junk\x02\0\0\0ab");
                if format == Format::Aiff {
                    h[16..20].copy_from_slice(&[0, 0, 0, 2]);
                }
                h.extend_from_slice(b"junk");
                h.extend_from_slice(&if format == Format::Wav { size.to_le_bytes() } else { size.to_be_bytes() });
                h.extend_from_slice(&[7; 100]);
                assert_eq!(duration_ms(format, &h, 0, 1 << 20), None);
            }
        }
    }

    #[test]
    fn flac_streaminfo() {
        let mut h = Vec::from(*b"fLaC");
        h.extend_from_slice(&[0x80, 0, 0, 34]);
        let mut si = [0u8; 34];
        // 44100 Hz, 2 ch, 16 bit, 441000 samples = 10 s.
        let rate = 44100u32;
        si[10] = (rate >> 12) as u8;
        si[11] = (rate >> 4) as u8;
        si[12] = ((rate & 0xF) << 4) as u8 | (1 << 1);
        si[13] = 0xF0;
        si[14..18].copy_from_slice(&441_000u32.to_be_bytes());
        h.extend_from_slice(&si);
        assert_eq!(duration_ms(Format::Flac, &h, 0, 1 << 20), Some(10_000));
    }

    #[test]
    fn mpeg_cbr_and_xing() {
        // MPEG-1 layer III 128 kbit/s 44.1 kHz stereo: 417-byte frames.
        let hdr = [0xFF, 0xFB, 0x90, 0x00];
        let mut s = Vec::new();
        for _ in 0..4 {
            s.extend_from_slice(&hdr);
            s.resize(s.len() + 413, 0);
        }
        // 1,600,000 bytes at 128 kbit/s = 100 s.
        assert_eq!(duration_ms(Format::Mpeg, &s, 0, 1_600_000), Some(100_000));
        let mut x = s.clone();
        x[4 + 32..4 + 36].copy_from_slice(b"Xing");
        x[4 + 36..4 + 40].copy_from_slice(&1u32.to_be_bytes());
        x[4 + 40..4 + 44].copy_from_slice(&3828u32.to_be_bytes());
        // 3828 frames × 1152 / 44100 = 99.99 s.
        assert_eq!(duration_ms(Format::Mpeg, &x, 0, 1_600_000), Some(99_996));
    }

    /// The library showed 0:00 for a file whose Info tag
    /// counts 0 frames (the player played it), took a file with checksums
    /// for one of constant rate, and joined files for the first of them.
    #[test]
    fn mpeg_lengths_the_decoder_knew_better() {
        let frame = |at: usize, name: &[u8], count: [u32; 2]| {
            let mut f = std::vec![0u8; 417 * 4];
            f.chunks_mut(417).for_each(|f| f[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x00]));
            f[at..at + 4].copy_from_slice(name);
            f[at + 7] = 3;
            f[at + 8..at + 12].copy_from_slice(&count[0].to_be_bytes());
            f[at + 12..at + 16].copy_from_slice(&count[1].to_be_bytes());
            f
        };
        let len = |f: &[u8], n: u64| duration_ms(Format::Mpeg, f, 0, n);
        // By its bitrate.
        assert_eq!(len(&frame(36, b"Info", [0, 0]), 1_600_000), Some(100_000));
        for at in [36, 38] {
            let f = frame(at, b"Xing", [3828, 800_000]);
            assert_eq!(len(&f, 800_000), Some(99_996), "{at}");
            // A tag with a cover behind it is not sound ...
            assert_eq!(len(&f, 1_500_000), Some(99_996), "{at}");
            // ... three files are.
            assert_eq!(len(&f, 2_400_000), Some(299_990), "{at}");
        }
        let mut v = frame(36, b"VBRI", [0, 0]);
        v[46..50].copy_from_slice(&800_000u32.to_be_bytes());
        v[50..54].copy_from_slice(&3828u32.to_be_bytes());
        assert_eq!(len(&v, 800_000), Some(99_996));
        assert_eq!(len(&v, 1_600_000), Some(199_993));
        // Frames of several bit rates and no count: none rather than a wrong one.
        let of = |kinds: &[(u8, usize)]| -> Vec<u8> {
            let one = |&(b, n): &(u8, usize)| [&[0xFF, 0xFB, b, 0][..], &std::vec![0; n - 4]].concat();
            kinds.iter().flat_map(one).collect()
        };
        assert_eq!(len(&of(&[(0x90, 417); 5]), 1_600_000), Some(100_000));
        assert_eq!(len(&of(&[(0x90, 417), (0x90, 417), (0x90, 417), (0xA0, 522), (0x90, 417)]), 1_600_000), None);
        // Cut in the middle of the tag: nothing is made up.
        assert_eq!(len(&frame(36, b"Info", [3828, 9])[..42], 1_600_000), None);
    }

    #[test]
    fn wav_and_aiff() {
        let mut w = Vec::from(*b"RIFF\0\0\0\0WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&[1, 0, 2, 0]);
        w.extend_from_slice(&44100u32.to_le_bytes());
        w.extend_from_slice(&176_400u32.to_le_bytes());
        w.extend_from_slice(&[4, 0, 16, 0]);
        w.extend_from_slice(b"data");
        w.extend_from_slice(&(176_400u32 * 3).to_le_bytes());
        assert_eq!(duration_ms(Format::Wav, &w, 0, 1 << 22), Some(3000));
        let mut a = Vec::from(*b"FORM\0\0\0\0AIFFCOMM");
        a.extend_from_slice(&18u32.to_be_bytes());
        a.extend_from_slice(&[0, 2]);
        a.extend_from_slice(&88_200u32.to_be_bytes());
        a.extend_from_slice(&[0, 16]);
        // 44100 as 80-bit extended.
        a.extend_from_slice(&[0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
        assert_eq!(duration_ms(Format::Aiff, &a, 0, 1 << 22), Some(2000));
    }

    /// Every beginning of every header, and every byte of it at the values
    /// that hurt: no more than an answer.
    #[test]
    fn cut_and_damaged_headers() {
        let riff = |kind: &[u8; 4]| {
            let mut w = Vec::from(*b"RIFF\0\0\0\0WAVELIST\x03\0\0\0abc\0fmt \x10\0\0\0");
            w[8..12].copy_from_slice(kind);
            w.extend_from_slice(&[1, 0, 2, 0, 0x44, 0xAC, 0, 0, 0x10, 0xB1, 2, 0, 4, 0, 16, 0]);
            w.extend_from_slice(b"data\x40\xC4\x0A\0");
            w
        };
        let mut a = Vec::from(*b"FORM\0\0\0\0AIFCANNO\0\0\0\x03abc\0COMM\0\0\0\x12\0\x02\0\x01\x58\x88\0\x10");
        a.extend_from_slice(&[0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
        let flac = include_bytes!("../../hand-audio/tests/data/sine_44100_2.flac");
        for (format, h, ms) in [
            (Format::Wav, &riff(b"WAVE")[..], Some(4000)),
            (Format::Aiff, &a, Some(2000)),
            (Format::Flac, &flac[..60], Some(150)),
        ] {
            assert_eq!(duration_ms(format, h, 0, 1 << 20), ms, "{format:?}");
            for n in 0..h.len() {
                let got = duration_ms(format, &h[..n], 0, 1 << 20);
                assert!(got.is_none() || got == ms, "{format:?} {n}: {got:?}");
                for v in [0, 1, 0x7F, 0x80, 0xFF] {
                    let mut d = Vec::from(h);
                    d[n] = v;
                    let _ = duration_ms(format, &d, 0, 1 << 20);
                }
            }
        }
        // Another file under the name; a rate of 0 or beyond all rates.
        assert_eq!(duration_ms(Format::Wav, &riff(b"AVI "), 0, 1 << 20), None);
        let mut w = riff(b"WAVE");
        w[40..44].fill(0);
        assert_eq!(duration_ms(Format::Wav, &w, 0, 1 << 20), None);
        for exp in [[0, 0], [0x40, 0x1F], [0x7F, 0xFF]] {
            let k = a.len() - 10;
            a[k..k + 2].copy_from_slice(&exp);
            assert_eq!(duration_ms(Format::Aiff, &a, 0, 1 << 20), None);
        }
        assert_eq!(duration_ms(Format::Ogg(hand_audio::OggCodec::Vorbis), b"OggS", 0, 1 << 20), None);
    }

    /// The tag stands behind the side information, whose length goes by
    /// version and channels.
    #[test]
    fn mpeg_tag_positions() {
        // (header, bytes of a frame, side information, samples, rate)
        for (hdr, size, side, samples, rate) in [
            ([0xFFu8, 0xFB, 0x90, 0x00], 417, 32, 1152u32, 44_100u32),
            ([0xFF, 0xFB, 0x90, 0xC0], 417, 17, 1152, 44_100),
            ([0xFF, 0xF3, 0x90, 0x00], 261, 17, 576, 22_050),
            ([0xFF, 0xF3, 0x90, 0xC0], 261, 9, 576, 22_050),
        ] {
            let mut s = Vec::new();
            for _ in 0..4 {
                s.extend_from_slice(&hdr);
                s.resize(s.len() + size - 4, 0);
            }
            let ms = (1000u64 * u64::from(samples) * 1000 / u64::from(rate)) as u32;
            let mut x = s.clone();
            x[4 + side..8 + side].copy_from_slice(b"Info");
            x[8 + side..12 + side].copy_from_slice(&1u32.to_be_bytes());
            x[12 + side..16 + side].copy_from_slice(&1000u32.to_be_bytes());
            assert_eq!(duration_ms(Format::Mpeg, &x, 0, 100_000), Some(ms), "{hdr:x?}");
            // A tag that counts nothing leaves the bitrate.
            x[11 + side] = 0;
            assert_eq!(
                duration_ms(Format::Mpeg, &x, 0, 100_000),
                duration_ms(Format::Mpeg, &s, 0, 100_000),
                "{hdr:x?}"
            );
        }
    }

    #[test]
    fn unknown_totals() {
        let mut f = Vec::from(&include_bytes!("../../hand-audio/tests/data/sine_44100_2.flac")[..60]);
        f[21] &= 0xF0;
        f[22..26].fill(0);
        assert_eq!(duration_ms(Format::Flac, &f, 0, 1 << 20), None);
    }
}

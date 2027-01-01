use std::vec::Vec;

use super::*;
use crate::SliceSource;

fn corpus(name: &str) -> Vec<u8> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/vorbis");
    // The first three bytes steer the fuzz body.
    std::fs::read(dir.join(name)).unwrap()[3..].to_vec()
}

fn run(d: &mut VorbisDecoder<'_>, src: &mut SliceSource<'_>, max: usize) -> Vec<i16> {
    let mut out = Vec::new();
    for _ in 0..1_000_000 {
        match d.decode(src) {
            Ok(Step::Pcm(PcmBlock::I16(s))) => out.extend_from_slice(s),
            Ok(Step::NeedData(_)) => src.refill(),
            Ok(Step::EndOfStream) => break,
            Ok(_) => unreachable!(),
            Err(e) => std::eprintln!("err {e:?}"),
        }
        if out.len() >= max {
            break;
        }
    }
    out
}

#[test]
fn seek_to_start_matches_linear_decode() {
    let f = corpus("seed-vorbis_q5_44100_2.ogg");
    let mut src = SliceSource::ring(&f, 32 * 1024);
    let mut arena = std::vec![0u8; ARENA_MAX];
    let (mut d, _) = VorbisDecoder::open(&mut src, &mut arena, &ContainerInfo::default()).unwrap();
    let all = run(&mut d, &mut src, usize::MAX);
    std::eprintln!("audio_at {:?} pos {:?}", d.audio_at.map(|a| a.0), d.pos);
    loop {
        match d.seek(&mut src, 0).unwrap() {
            SeekStep::Done(_) => break,
            SeekStep::NeedData(_) => src.refill(),
        }
    }
    let again = run(&mut d, &mut src, 8192);
    std::eprintln!("first {:?}\nagain {:?}", &all[..8], &again[..8]);
    let n = again.len().min(all.len());
    let first = (0..n).position(|i| all[i] != again[i]);
    assert_eq!(first, None);
}

#[test]
fn ring_and_whole_file_agree() {
    for name in ["seed-vorbis_q10_44100_2.ogg", "seed-vorbis_bigcomment_q3.ogg"] {
        let f = corpus(name);
        let mut outs = Vec::new();
        for ring in [0usize, 32 * 1024] {
            let mut src = if ring == 0 { SliceSource::new(&f) } else { SliceSource::ring(&f, ring) };
            let mut arena = std::vec![0u8; ARENA_MAX];
            let (mut d, _) = VorbisDecoder::open(&mut src, &mut arena, &ContainerInfo::default()).unwrap();
            let o = run(&mut d, &mut src, usize::MAX);
            std::eprintln!("{name} ring {ring}: {} samples, end pos {}", o.len(), src.position());
            outs.push(o);
        }
        assert_eq!(outs[0], outs[1], "{name}");
    }
}

/// The audio pages of `f` (those after its headers' two) with `segs`
/// segments each, so that most packets go on over a page's end: zeros behind
/// every packet, which a decoder does not read, make them long enough.
fn small_pages(f: &[u8], segs: usize) -> Vec<Vec<u8>> {
    let at: Vec<usize> = (0..f.len() - 3).filter(|&i| f[i..].starts_with(b"OggS")).collect();
    let mut out = std::vec![f[..at[2]].to_vec()];
    // Segments: bytes, the granule of the packet that ends there.
    let mut list = Vec::new();
    let mut packet = Vec::new();
    for &a in &at[2..] {
        let n = usize::from(f[a + 26]);
        let mut b = a + 27 + n;
        for k in 0..n {
            let l = usize::from(f[a + 27 + k]);
            packet.extend(&f[b..b + l]);
            b += l;
            if l == 255 {
                continue;
            }
            packet.resize(packet.len() + 600, 0);
            let last = f[a + 27 + k + 1..a + 27 + n].iter().all(|&x| x == 255);
            let g = if last { &f[a + 6..a + 14] } else { &[0xFF; 8][..] };
            let whole = packet.len() / 255;
            for (i, c) in (0..=whole).map(|i| (i, &packet[i * 255..packet.len().min(i * 255 + 255)])) {
                list.push((c.to_vec(), if i == whole { g } else { &[0xFF; 8][..] }));
            }
            packet.clear();
        }
    }
    let n = list.len().div_ceil(segs);
    let mut open = false;
    for (k, c) in list.chunks(segs).enumerate() {
        let mut p = b"OggS\0".to_vec();
        p.push(u8::from(open) | if k == n - 1 { 4 } else { 0 });
        p.extend(c.iter().rev().map(|x| x.1).find(|g| **g != [0xFF; 8]).unwrap_or(&[0xFF; 8]));
        p.extend(&f[14..18]);
        p.extend((k as u32 + 2).to_le_bytes());
        p.extend([0; 4]);
        p.push(c.len() as u8);
        p.extend(c.iter().map(|x| x.0.len() as u8));
        c.iter().for_each(|x| p.extend(&x.0));
        let crc = crate::ogg::crc_update(0, &p);
        p[22..26].copy_from_slice(&crc.to_le_bytes());
        out.push(p);
        open = c.last().is_some_and(|x| x.0.len() == 255);
    }
    out
}

/// A page is missing. Between two pages that both began
/// in the middle of a packet the halves of two packets were decoded as one:
/// noise, and nobody was told. Now it is damage like any other: a gap, and
/// the sound before and behind it is the whole file's.
#[test]
fn a_missing_page_is_a_gap_not_noise() {
    // (The seed is cut: its whole pages.)
    let f = corpus("seed-vorbis_q0_44100_2.ogg");
    let f = f[..f.windows(4).rposition(|w| w == b"OggS").unwrap()].to_vec();
    let play = |f: &[u8]| {
        let mut src = SliceSource::ring(f, 32 * 1024);
        let mut arena = std::vec![0u8; ARENA_MAX];
        let (mut d, _) = VorbisDecoder::open(&mut src, &mut arena, &ContainerInfo::default()).unwrap();
        let (mut out, mut damage) = (Vec::new(), 0);
        loop {
            match d.decode(&mut src) {
                Ok(Step::Pcm(PcmBlock::I16(s))) => out.extend_from_slice(s),
                Ok(Step::NeedData(_)) => src.refill(),
                Ok(Step::EndOfStream) => return (out, damage),
                Ok(_) => unreachable!(),
                Err(_) => damage += 1,
            }
        }
    };
    let (all, _) = play(&f);
    let pages = small_pages(&f, 2);
    assert_eq!(play(&pages.concat()), (all.clone(), 0));
    let mut both = 0;
    for gone in pages.len() / 4..pages.len() * 3 / 4 {
        let (got, damage) = play(&[&pages[..gone], &pages[gone + 1..]].concat().concat());
        let (a, b) = (pages[gone][5] & 1 != 0, pages[gone + 1][5] & 1 != 0);
        assert_eq!(damage, usize::from(a), "page {gone}: a packet that began before it");
        both += usize::from(a && b);
        let head = got.iter().zip(&all).take_while(|(x, y)| x == y).count();
        // Behind the gap: found by a piece of the file's end.
        let k = all.len() - 4_000;
        let i = got.windows(64).position(|w| w == &all[k..k + 64]).expect("the end is there");
        let behind = got[..i].iter().rev().zip(all[..k].iter().rev()).take_while(|(x, y)| x == y).count();
        assert_eq!(got[i..], all[k..]);
        // The gap itself: the blend of two blocks that do not belong
        // together at most.
        let strange = i.saturating_sub(behind + head);
        assert!(strange <= 2 * 2048, "page {gone}: {strange} samples");
    }
    assert!(both > 5, "{both}");
}

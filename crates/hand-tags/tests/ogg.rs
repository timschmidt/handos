//! The comments and the length of Ogg files, in every way that pages can cut
//! them, and with damage.

#[path = "../fuzz/src/lib.rs"]
#[allow(dead_code)]
mod bodies;

use hand_tags::window::{Budget, ReadAt, ReadInfo, read_budgeted};
use hand_tags::{Format, OggCodec, Opts, Tags};
use hand_testkit::adversarial::{damaged, prefixes};

struct Mem<'a>(&'a [u8]);

impl ReadAt for Mem<'_> {
    type Error = ();
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> Result<usize, ()> {
        let rest = self.0.get(at as usize..).unwrap_or(&[]);
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        Ok(n)
    }
}

fn read(file: &[u8]) -> (Tags, ReadInfo) {
    let mut tags = Tags::default();
    let format = Format::Ogg(OggCodec::Vorbis);
    let mut window = [0; 4608];
    let (len, budget) = (file.len() as u64, Budget::default());
    let info = read_budgeted(&mut Mem(file), len, format, Opts::default(), &mut window, budget, &mut tags);
    (tags, info.unwrap())
}

fn page(serial: u32, flags: u8, samples: u64, segments: &[u8], body: &[u8]) -> Vec<u8> {
    let mut p = b"OggS\0".to_vec();
    p.push(flags);
    p.extend(samples.to_le_bytes());
    p.extend(serial.to_le_bytes());
    p.extend([0; 8]);
    p.push(segments.len() as u8);
    p.extend_from_slice(segments);
    p.extend_from_slice(body);
    p
}

/// A packet on pages of at most `most` segments, with pages of another stream
/// in between.
fn packet(serial: u32, most: usize, data: &[u8]) -> Vec<u8> {
    let mut lacing = vec![255u8; data.len() / 255];
    lacing.push((data.len() % 255) as u8);
    let (mut out, mut at) = (Vec::new(), 0);
    for part in lacing.chunks(most) {
        let n: usize = part.iter().map(|&n| usize::from(n)).sum();
        out.extend(page(serial, u8::from(at > 0), u64::MAX, part, &data[at..at + n]));
        out.extend(page(99, 0, 5, &[3], b"abc"));
        at += n;
    }
    out
}

fn comments(name: &[u8], items: &[&[u8]]) -> Vec<u8> {
    let mut c = name.to_vec();
    c.extend(6u32.to_le_bytes());
    c.extend_from_slice(b"vendor");
    c.extend((items.len() as u32).to_le_bytes());
    for i in items {
        c.extend((i.len() as u32).to_le_bytes());
        c.extend_from_slice(i);
    }
    c
}

/// `opus`: 3 s and the 312 samples that are cut off; else 2 s.
fn file(opus: bool, most: usize, items: &[&[u8]], last: usize) -> Vec<u8> {
    let (first, name) = if opus {
        (b"OpusHead\x01\x02\x38\x01\x80\xbb\0\0\0\0\0".to_vec(), &b"OpusTags"[..])
    } else {
        let mut h = b"\x01vorbis\0\0\0\0\x02".to_vec();
        h.extend(22_050u32.to_le_bytes());
        h.resize(30, 0);
        (h, &b"\x03vorbis"[..])
    };
    let mut f = page(7, 2, 0, &[first.len() as u8], &first);
    f.extend(page(99, 2, 0, &[1], b"x"));
    f.extend(packet(7, most, &comments(name, items)));
    f.extend(page(7, 0, 1000, &[255; 100], &[0; 25_500]));
    let end = if opus { 144_312 } else { 44_100 };
    let mut lacing = vec![255; last / 255];
    lacing.push((last % 255) as u8);
    f.extend(page(7, 4, end, &lacing, &vec![0x4f; last]));
    f.extend(page(99, 4, 1 << 40, &[0], &[]));
    f
}

#[test]
fn names_and_length_however_the_pages_fall() {
    let picture = [&b"METADATA_BLOCK_PICTURE="[..], &[b'A'; 60_000]].concat();
    let items: [&[u8]; 7] = [
        b"title=Ein St\xc3\xbcck",
        b"ARTIST=Somebody",
        b"no equals sign",
        &picture,
        b"Album=The Album",
        b"TRACKNUMBER=3/12",
        b"DATE=2021-05-06",
    ];
    for opus in [false, true] {
        for most in [1, 2, 200, 255] {
            // With very small pages the picture is out of the budget's reach.
            let items = if most < 200 { &items[..3] } else { &items[..] };
            for last in [0, 200, 4090, 9000, 60_000] {
                let (tags, info) = read(&file(opus, most, items, last));
                assert_eq!((tags.title.as_str(), tags.artist.as_str()), ("Ein St\u{fc}ck", "Somebody"));
                assert_eq!(info.duration_ms, Some(if opus { 3000 } else { 2000 }), "{most} {last}");
                if most >= 200 {
                    assert_eq!((tags.album.as_str(), tags.track, tags.year), ("The Album", 3, 2021), "{most} {info:?}");
                }
            }
        }
    }
}

#[test]
fn every_cut_and_every_damaged_byte() {
    let items: [&[u8]; 3] = [b"TITLE=One", b"ARTIST=Two", b"x"];
    for opus in [false, true] {
        let f = file(opus, 1, &items, 10);
        let through = |d: &[u8]| {
            _ = read(d);
            for sel in [0, 4, 8, 12, 16] {
                bodies::meta(&[&[sel], d].concat());
            }
        };
        prefixes(&f[..700], through);
        damaged(&f[..700], |_, d| through(&[d, &f[700..]].concat()));
        damaged(&f[f.len() - 80..], |_, d| through(&[&f[..f.len() - 80], d].concat()));
    }
    _ = read(&[]);
}

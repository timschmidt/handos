use std::vec::Vec;

use crate::{MAX_PEEK, SeekSource, SliceSource};

use crate::ogg::ranges::{MAX_RANGES, Next, Packet, PageErr, Reader, peek_packets};
use crate::ogg::*;

/// Write one page of `serial` holding `segs` (lacing values) of `body`.
fn page(serial: u32, seq: u32, flags: u8, granule: u64, lacing: &[u8], body: &[u8]) -> Vec<u8> {
    let mut p = b"OggS\0".to_vec();
    p.push(flags);
    p.extend_from_slice(&granule.to_le_bytes());
    p.extend_from_slice(&serial.to_le_bytes());
    p.extend_from_slice(&seq.to_le_bytes());
    p.extend_from_slice(&[0; 4]);
    p.push(lacing.len() as u8);
    p.extend_from_slice(lacing);
    p.extend_from_slice(body);
    let c = crc_update(0, &p);
    p[22..26].copy_from_slice(&c.to_le_bytes());
    p
}

/// Packets laid out into pages of at most `max_segs` segments.
fn stream(packets: &[Vec<u8>], max_segs: usize, serial: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut lac, mut body): (Vec<u8>, Vec<u8>) = (Vec::new(), Vec::new());
    let mut seq = 0;
    let mut continued = false;
    let mut granule = 0u64;
    let mut ends_here = false;
    for (i, p) in packets.iter().enumerate() {
        let mut rest = p.len();
        let mut off = 0;
        loop {
            let l = rest.min(255);
            lac.push(l as u8);
            body.extend_from_slice(&p[off..off + l]);
            off += l;
            rest -= l;
            let finished = l < 255;
            if finished {
                granule = (i as u64 + 1) * 100;
                ends_here = true;
            }
            if lac.len() == max_segs {
                let last = i == packets.len() - 1 && finished;
                let flags = u8::from(continued) | if seq == 0 { 2 } else { 0 } | if last { 4 } else { 0 };
                out.extend(page(serial, seq, flags, if ends_here { granule } else { NO_GRANULE }, &lac, &body));
                seq += 1;
                continued = !finished;
                ends_here = false;
                lac.clear();
                body.clear();
            }
            if finished {
                break;
            }
        }
    }
    if !lac.is_empty() {
        let flags = u8::from(continued) | if seq == 0 { 2 } else { 0 } | 4;
        out.extend(page(serial, seq, flags, granule, &lac, &body));
    }
    out
}

fn read_all(data: &[u8], ring: usize, chunk: usize) -> Vec<(Vec<u8>, u64, bool)> {
    let mut src = SliceSource::ring(data, ring);
    let mut r = Reader::new();
    let mut out = Vec::new();
    for _ in 0..1_000_000 {
        match r.next(&mut src) {
            Next::Packet(p) => {
                let v = View::of(&src);
                let bytes: Vec<u8> = (0..p.len).map(|i| p.byte(&v, i)).collect();
                out.push((bytes, p.granule, p.eos));
                r.commit(&mut src, &p);
            }
            Next::NeedData(n) => {
                assert!(n > src.available() && !src.at_end());
                src.trickle(chunk);
            }
            Next::End => return out,
            Next::Corrupt => {}
        }
    }
    panic!("no end");
}

fn packets() -> Vec<Vec<u8>> {
    [3usize, 255, 0, 600, 1, 70_000 / 13, 254, 510, 2000]
        .iter()
        .enumerate()
        .map(|(i, &n)| (0..n).map(|k| (k * 7 + i) as u8).collect())
        .collect()
}

#[test]
fn packets_across_pages_and_ring_wraps() {
    let ps = packets();
    for segs in [1usize, 3, 17, 255] {
        let data = stream(&ps, segs, 0x1234);
        for (ring, chunk) in [(data.len().max(MAX_PEEK + 1), data.len()), (MAX_PEEK + 1, 333), (MAX_PEEK + 7, 4096)] {
            let got = read_all(&data, ring, chunk);
            let bytes: Vec<Vec<u8>> = got.iter().map(|g| g.0.clone()).collect();
            assert_eq!(bytes, ps, "segs {segs} ring {ring}");
            assert!(got.last().unwrap().2, "eos on the last packet");
            // A granule only on the last packet completing on its page.
            assert!(got.iter().filter(|g| g.1 != NO_GRANULE).all(|g| g.1 % 100 == 0));
        }
    }
}

#[test]
fn foreign_pages_and_damage() {
    let ps = packets();
    let mut data = stream(&ps[..3], 255, 7);
    let other = page(99, 0, 2, 5, &[3], b"xyz");
    data.splice(0..0, other.iter().copied());
    // Our stream first? No: the first page seen is the foreign one, so the
    // reader follows serial 99 and ends at our BOS.
    let got = read_all(&data, data.len(), data.len());
    assert_eq!(got.len(), 1);
    // A damaged byte in the middle: that page is skipped, the rest read.
    let mut data = stream(&ps, 3, 7);
    let mid = data.len() / 2;
    data[mid] ^= 0xFF;
    let got = read_all(&data, data.len().max(MAX_PEEK + 1), 999);
    let lens: Vec<usize> = got.iter().map(|g| g.0.len()).collect();
    let want: Vec<usize> = ps.iter().map(Vec::len).filter(|&l| l != 5384).collect();
    assert_eq!(lens, want, "only the damaged packet is lost");
}

#[test]
fn peek_packets_reads_headers_without_consuming() {
    let ps = packets();
    let data = stream(&ps, 17, 5);
    let v = View::new(&data, &[]);
    let mut out = [Packet::default(); 4];
    peek_packets(&v, true, &mut out).unwrap();
    for (p, want) in out.iter().zip(&ps) {
        let got: Vec<u8> = (0..p.len).map(|i| p.byte(&v, i)).collect();
        assert_eq!(&got, want);
    }
    // Cut short: more bytes are asked for.
    let v = View::new(&data[..100], &[]);
    assert!(matches!(peek_packets(&v, false, &mut out), Err(PageErr::Need(n)) if n > 100));
}

/// Pages of stream 5, numbered: (continued, granule, lacing), the body of
/// every page of its own bytes.
fn pages(list: &[(u8, u64, &[u8])]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for (i, &(flags, granule, lacing)) in list.iter().enumerate() {
        let n: usize = lacing.iter().map(|&l| usize::from(l)).sum();
        let body: Vec<u8> = (0..n).map(|k| (k * 3 + i * 50) as u8).collect();
        out.push(page(5, i as u32, flags, granule, lacing, &body));
    }
    out
}

/// What the reader delivers: the packets' first bytes and lengths, and
/// `None` for each report of damage.
fn events(data: &[u8], ring: usize, chunk: usize) -> Vec<Option<(u8, usize)>> {
    let mut src = SliceSource::ring(data, ring);
    let mut r = Reader::new();
    assert_eq!(r.serial(), None);
    let mut out = Vec::new();
    for _ in 0..1_000_000 {
        match r.next(&mut src) {
            Next::Packet(p) => {
                out.push(Some((p.byte(&View::of(&src), 0), p.len)));
                r.commit(&mut src, &p);
            }
            Next::NeedData(n) => {
                assert!(n > src.available() && n <= MAX_PEEK && !src.at_end());
                src.trickle(chunk);
            }
            Next::End => {
                assert_eq!(r.next(&mut src), Next::End, "it stays at its end");
                assert_eq!(r.serial(), Some(5));
                return out;
            }
            Next::Corrupt => out.push(None),
        }
    }
    panic!("no end");
}

/// A packet that goes on where nothing goes on: its rest was lost with a
/// page, or the stream ended there. The packets after it are read.
#[test]
fn a_packet_without_its_end() {
    let p =
        pages(&[(2, 0, &[9]), (0, 1, &[10, 255, 255]), (1, 2, &[255, 40, 11]), (0, 3, &[12, 13]), (1, 4, &[7, 14])]);
    let ring = MAX_PEEK + 1;
    let of = |k: usize, skip: u8, len: usize| Some(((k * 50) as u8 + skip, len));
    for chunk in [1, 100_000] {
        let whole = events(&p[..4].concat(), ring, chunk);
        let long = of(1, 30, 805);
        assert_eq!(whole, [of(0, 0, 9), of(1, 0, 10), long, of(2, 885u32 as u8, 11), of(3, 0, 12), of(3, 36, 13)]);
        // Page 2 missing.
        let f = [&p[0], &p[1], &p[3]].map(Vec::as_slice).concat();
        assert_eq!(events(&f, ring, chunk), [of(0, 0, 9), of(1, 0, 10), None, of(3, 0, 12), of(3, 36, 13)]);
        // Behind the stream's last page nothing goes on.
        let mut last = p.clone();
        last[1][5] = 4;
        last[1][22..26].fill(0);
        let c = crc_update(0, &last[1]);
        last[1][22..26].copy_from_slice(&c.to_le_bytes());
        assert_eq!(events(&last[..4].concat(), ring, chunk), [whole[0], whole[1], None, whole[3], whole[4], whole[5]]);
        // The end missing: that is an end, not damage.
        for cut in [0, 10, 26, 28, 300, p[2].len() - 12] {
            let f = [&p[0], &p[1], &p[2][..cut]].concat();
            assert_eq!(events(&f, ring, chunk), [of(0, 0, 9), of(1, 0, 10)], "{cut}");
        }
        // Rubbish in the page's place.
        let f = [&p[0], &p[1], &std::vec![b'x'; 500][..], &p[3]].concat();
        let got = events(&f, ring, chunk);
        assert_eq!(got[..2], whole[..2]);
        assert_eq!(got[got.len() - 2..], whole[4..]);
        assert!(got[2..got.len() - 2].iter().all(Option::is_none));
    }
}

/// A missing page. The halves of two packets were joined
/// into one when the pages around the gap both were continued, and a rest
/// without a beginning was taken for a packet: noise. Now only the packets
/// that lie on the page or reach into it are gone.
#[test]
fn a_missing_page_costs_its_packets_only() {
    let ps: Vec<Vec<u8>> =
        (0..60).map(|i| (0..1 + (i * 131) % 700).map(|k| (k * 7 + i * 13) as u8).collect()).collect();
    // The page a packet starts on and the one it ends on.
    for segs in [1usize, 2, 3, 5, 17] {
        let data = stream(&ps, segs, 5);
        let mut at = 0;
        let mut list = Vec::new();
        while at < data.len() {
            let Parse::Page(h) = PageHeader::parse(&View::new(&data[at..], &[])) else { panic!() };
            list.push(&data[at..at + h.total()]);
            at += h.total();
        }
        let mut seg = 0;
        let on: Vec<(usize, usize)> = ps
            .iter()
            .map(|p| {
                let first = seg;
                seg += p.len() / 255 + 1;
                (first / segs, (seg - 1) / segs)
            })
            .collect();
        for gone in 1..list.len() - 1 {
            let f = [&list[..gone], &list[gone + 1..]].concat().concat();
            let got: Vec<Vec<u8>> = read_all(&f, MAX_PEEK + 1, 5000).into_iter().map(|g| g.0).collect();
            let want: Vec<&Vec<u8>> =
                ps.iter().zip(&on).filter(|(_, o)| !(o.0..=o.1).contains(&gone)).map(|(p, _)| p).collect();
            assert!(got.iter().eq(want), "{segs} segments, page {gone}");
        }
        // The file's beginning is missing: from its first whole packet on.
        let got = read_all(&list[2..].concat(), MAX_PEEK + 1, 5000);
        let want = ps.iter().zip(&on).filter(|(_, o)| o.0 >= 2).map(|(p, _)| p);
        assert!(got.iter().map(|g| &g.0).eq(want), "{segs} segments, cut at the front");
    }
}

/// Pages of other streams between the two halves of a packet; one so large
/// that the packet cannot be held whole: it is skipped, the next one read.
#[test]
fn a_packet_around_other_streams_pages() {
    let p = pages(&[(2, 0, &[9]), (0, NO_GRANULE, &[255]), (1, 1, &[8, 20])]);
    let small = page(77, 4, 0, 3, &[100], &[1; 100]);
    let large = page(77, 5, 0, 3, &[255; 120], &[2; 255 * 120]);
    let whole = events(&p.concat(), MAX_PEEK + 1, 5000);
    assert_eq!(whole[1], Some((50, 263)));
    for chunk in [1, 13, 100_000] {
        let f = [&p[0], &p[1], &small, &small, &p[2]].map(Vec::as_slice).concat();
        assert_eq!(events(&f, MAX_PEEK + 1, chunk), whole);
        // The file ends in or after them.
        for cut in [p[2].len(), p[2].len() + 50, p[2].len() + 120] {
            assert_eq!(events(&f[..f.len() - cut], MAX_PEEK + 1, chunk), whole[..1]);
        }
        let f = [&p[0], &p[1], &large, &p[2]].map(Vec::as_slice).concat();
        assert_eq!(events(&f, MAX_PEEK + 1, chunk), [whole[0], None, whole[2]]);
    }
}

/// A packet over more pages than any encoder makes of one.
#[test]
fn a_packet_over_too_many_pages() {
    for (n, ok) in [(MAX_RANGES, true), (MAX_RANGES + 1, false), (100, false)] {
        let mut list: Vec<(u8, u64, &[u8])> = std::vec![(1, NO_GRANULE, &[255u8][..]); n];
        list[0].0 = 2;
        list[n - 1].2 = &[17, 21];
        let f = pages(&list).concat();
        let got = events(&f, MAX_PEEK + 1, 4096);
        assert_eq!(got.last().unwrap().unwrap().1, 21);
        if ok {
            assert_eq!(got[0].unwrap(), (0, 255 * (n - 1) + 17));
        } else {
            assert_eq!(got[..got.len() - 1], [None], "reported once");
        }
    }
}

/// A large page whose damage shows only when all of it is there, which is
/// after the packet that ends in it was taken: what follows is read on from
/// the next page.
#[test]
fn damage_seen_between_next_and_commit() {
    let mut p = pages(&[
        (2, NO_GRANULE, &[255]),
        (1, 1, &[[5].as_slice(), &[255; 30], &[3], &[200; 10]].concat()),
        (0, 2, &[30, 31]),
    ]);
    let n = p[1].len();
    p[1][n - 1] ^= 1;
    let f = p.concat();
    let mut src = SliceSource::ring(&f, MAX_PEEK + 1);
    src.seek(0).unwrap();
    src.trickle(1000);
    let mut r = Reader::new();
    let Next::Packet(first) = r.next(&mut src) else { panic!() };
    assert_eq!(first.len, 260);
    src.refill();
    r.commit(&mut src, &first);
    let mut lens = Vec::new();
    loop {
        match r.next(&mut src) {
            Next::Packet(p) => {
                lens.push(p.len);
                r.commit(&mut src, &p);
            }
            Next::Corrupt => {}
            Next::End => break,
            Next::NeedData(n) => panic!("{n}"),
        }
    }
    assert_eq!(lens, [30, 31]);
}

/// Header packets over several pages, with another stream's in between.
#[test]
fn peek_packets_over_pages() {
    let p = pages(&[(2, 0, &[30]), (0, NO_GRANULE, &[60, 255, 255]), (1, NO_GRANULE, &[255; 3]), (1, 0, &[9, 70])]);
    let other = page(6, 0, 2, 0, &[33], &[9; 33]);
    let f = [&p[0], &other, &p[1], &other, &p[2], &p[3]].map(Vec::as_slice).concat();
    let mut out = [Packet::default(); 4];
    let v = View::new(&f, &[]);
    peek_packets(&v, true, &mut out).unwrap();
    assert_eq!(out.map(|p| p.len), [30, 60, 255 * 5 + 9, 70]);
    assert_eq!(out.map(|p| p.byte(&v, 0)), [0, 50, 230, 177]);
    assert_eq!(out[2].byte(&v, 510), 100, "its second page");
    assert_eq!(out[0].byte(&v, 30), 0, "beyond its end");
    // Every part of it: wait, or no such packets.
    for cut in 0..f.len() {
        let v = View::new(&f[..cut], &[]);
        assert!(matches!(peek_packets(&v, false, &mut out), Err(PageErr::Need(n)) if n > cut), "{cut}");
        assert!(peek_packets(&v, true, &mut out).is_err(), "{cut}");
    }
}

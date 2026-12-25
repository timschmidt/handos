//! Hostile tags: size fields at their edges, every cut and every damaged byte
//! of tagged files, lyrics with impossible lines. Everything goes through the
//! fuzz bodies, which demand an end and an unbroken `NeedData` contract.

#[path = "../fuzz/src/lib.rs"]
mod bodies;

use hand_testkit::adversarial::{self, damaged, edges, prefixes};

/// An ID3v2.3 tag with one frame of `body` (size fields as given).
fn id3(tag_size: u32, frame_id: &[u8; 4], frame_size: u32, body: &[u8], flags: u8) -> Vec<u8> {
    let syncsafe = |v: u32| [(v >> 21) as u8 & 0x7F, (v >> 14) as u8 & 0x7F, (v >> 7) as u8 & 0x7F, v as u8 & 0x7F];
    let mut b = b"ID3\x03\x00".to_vec();
    b.push(flags);
    b.extend(syncsafe(tag_size));
    b.extend_from_slice(frame_id);
    b.extend(frame_size.to_be_bytes());
    b.extend([0, 0]);
    b.extend_from_slice(body);
    b
}

fn meta_all(file: &[u8]) {
    for sel in 0..8u8 {
        let mut d = vec![sel];
        d.extend_from_slice(file);
        bodies::meta(&d);
    }
}

#[test]
fn id3_sizes_and_frames_at_their_edges() {
    // Frame headers as an MP3 file goes on.
    let audio = [0xFF, 0xFB, 0x90, 0x00, 0, 0, 0, 0].repeat(200);
    let frames: [(&[u8; 4], &[u8]); 8] = [
        (b"TIT2", b"\x00Title"),
        (b"TPE1", b"\x01\xFF\xFEA\x00r\x00"),
        (b"TALB", b"\x03Album\x00"),
        (b"APIC", b"\x00image/jpeg\x00\x03\x00\xFF\xD8\xFF"),
        (b"USLT", b"\x00eng\x00lyrics"),
        (b"SYLT", b"\x00eng\x02\x01\x00x\x00\x00\x00\x00\x10"),
        (b"TXXX", b"\x00desc\x00value"),
        (b"COMM", b"\x00eng\x00\x00c"),
    ];
    for (id, body) in frames {
        let real = body.len() as u64;
        for fsize in edges(32, real) {
            for tsize in [0u32, 10, real as u32 + 10, 0x0FFF_FFFF] {
                for flags in [0u8, 0x40, 0x80, 0xFF] {
                    let mut f = id3(tsize, id, fsize as u32, body, flags);
                    meta_all(&f);
                    f.extend_from_slice(&audio);
                    meta_all(&f);
                }
            }
        }
    }
}

#[test]
fn tag_readers_on_every_cut_and_damaged_byte() {
    for (_, seed) in adversarial::seeds("meta") {
        let file = &seed[1..];
        let head = &file[..file.len().min(512)];
        prefixes(head, meta_all);
        damaged(head, |_, d| {
            let mut x = d.to_vec();
            x.extend_from_slice(&file[head.len()..]);
            let mut s = vec![seed[0]];
            s.extend_from_slice(&x);
            bodies::meta(&s);
        });
    }
}

#[test]
fn lyrics_hostile_lines() {
    let lines: [&[u8]; 10] = [
        b"[00:00.00]",
        b"[99:99.99]overflow",
        b"[4294967295:00.00]x",
        b"[-1:00.00]neg",
        b"[00:00.00][00:01.00][00:02.00]repeated stamps",
        b"[ar:\xFF\xFE]",
        b"[",
        b"]]]]",
        b"[00:00.000000000000000000001]",
        b"[offset:-99999999999999999999]",
    ];
    for l in lines {
        let mut f = l.to_vec();
        f.push(b'\n');
        bodies::lyrics(&f);
        bodies::lyrics(&f.repeat(300));
        bodies::lyrics(l);
    }
    bodies::lyrics(&[b'['; 70_000]);
    bodies::lyrics(&vec![b'x'; 70_000]);
}

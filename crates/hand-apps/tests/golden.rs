//! Every scene against its picture in `design/screens`, pixel for pixel.
//!
//! Where the packet itself is wrong, [`KNOWN`] names the area and the reason.
//! Such an area must really differ, so that a corrected packet or program
//! removes its entry.

use hand_apps::fake::rune::Desk;
use hand_apps::scenes::{SCENES, Stage};
use std::fs::File;
use std::path::PathBuf;

/// Scene, area as x, y, width, height, and why the packet is wrong there.
const KNOWN: &[(&str, [usize; 4], &str)] = &[];

/// Maps, where the packet has a drawing of its own and the fake blank paper.
/// `hand-sim` compares maps with pictures of a made-up village.
const MAPS: &[(&str, [usize; 4])] = &[
    ("40-map", [0, 22, 206, 253]),
    ("40-map", [206, 22, 28, 8]),
    ("40-map", [206, 58, 28, 4]),
    ("40-map", [206, 90, 34, 185]),
    ("40-map", [234, 22, 6, 253]),
    ("40-map", [0, 275, 60, 13]),
    // Around the round corners of its two buttons.
    ("40-map", [206, 30, 28, 2]),
    ("40-map", [206, 56, 28, 2]),
    ("40-map", [206, 62, 28, 2]),
    ("40-map", [206, 88, 28, 2]),
    ("41-map-download", [0, 22, 240, 140]),
    ("41c-map-large", [0, 22, 240, 140]),
    ("43-track", [0, 22, 240, 146]),
    // Pictures: the packet has others.
    ("31k-picture", [0, 22, 240, 264]),
    ("73d-send-picture", [36, 69, 168, 165]),
    // Around the question.
    ("r17-permission", [0, 22, 240, 68]),
    ("r17-permission", [0, 90, 12, 140]),
    ("r17-permission", [228, 90, 12, 140]),
    ("r17-permission", [0, 230, 240, 56]),
];

fn load(name: &str) -> Vec<bool> {
    let path = format!("{}/../../design/screens/{name}.png", env!("CARGO_MANIFEST_DIR"));
    let mut d = png::Decoder::new(std::io::BufReader::new(File::open(path).unwrap()));
    d.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = d.read_info().unwrap();
    let mut buf = vec![0; r.output_buffer_size().unwrap()];
    let i = r.next_frame(&mut buf).unwrap();
    assert_eq!((i.width, i.height), (240, 320));
    buf.chunks(i.color_type.samples()).take(240 * 320).map(|p| p[0] < 128).collect()
}

/// Packet, program, and both over each other, side by side: for looking at.
fn save(name: &str, want: &[bool], got: &[bool]) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("golden");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{name}.png"));
    let mut px = Vec::with_capacity(720 * 320 * 3);
    let grey = |b: bool| if b { [0u8; 3] } else { [255; 3] };
    for y in 0..320 {
        let row = |v: &[bool]| (0..240).flat_map(|x| grey(v[y * 240 + x])).collect::<Vec<_>>();
        px.extend(row(want));
        px.extend(row(got));
        for x in 0..240 {
            px.extend(match (want[y * 240 + x], got[y * 240 + x]) {
                (true, true) => [170; 3],
                (false, false) => [255; 3],
                (true, false) => [255, 0, 0],
                (false, true) => [0, 0, 255],
            });
        }
    }
    let mut e = png::Encoder::new(File::create(&path).unwrap(), 720, 320);
    e.set_color(png::ColorType::Rgb);
    e.write_header().unwrap().write_image_data(&px).unwrap();
    path
}

#[test]
fn scenes_match_the_packet() {
    let mut bad = Vec::new();
    for (name, _) in &SCENES {
        let mut stage = Stage::new();
        if name.starts_with('r') {
            // The programs need a desk to be edited and run on.
            let memory = Box::leak(Box::new(hand_apps::bench::Memory::new()));
            stage.sys.rune.desk = Desk::new(memory).map(|d| Box::leak(Box::new(d)));
        }
        assert!(stage.play(name));
        let words = *stage.frame();
        let got: Vec<bool> = (0..240 * 320).map(|i| words[i / 32] >> (8 * (i / 8 % 4) + 7 - i % 8) & 1 == 0).collect();
        let want = load(name);
        let known: Vec<_> = KNOWN.iter().filter(|k| k.0 == *name).collect();
        let mut used = vec![false; known.len()];
        let mut diff = Vec::new();
        // Pictures come in greys on the panel, which this one-bit frame has
        // not: the area counts, not what is in it.
        let grey = stage.shell.grey_area().map(|g| g.0);
        for i in (0..240 * 320).filter(|i| got[*i] != want[*i]) {
            let (x, y) = (i % 240, i / 240);
            if grey.is_some_and(|r| r.contains(hand_ui::Point::new(x as i32, y as i32))) {
                continue;
            }
            let inside = |k: &[usize; 4]| (k[0]..k[0] + k[2]).contains(&x) && (k[1]..k[1] + k[3]).contains(&y);
            if MAPS.iter().any(|m| m.0 == *name && inside(&m.1)) {
                continue;
            }
            match known.iter().position(|k| inside(&k.1)) {
                Some(k) => used[k] = true,
                None => diff.push((x, y)),
            }
        }
        for (k, _) in known.iter().zip(&used).filter(|(_, u)| !**u) {
            bad.push(format!("{name}: no difference left where \"{}\"", k.2));
        }
        if !diff.is_empty() {
            let (l, r) = (diff.iter().map(|d| d.0).min().unwrap(), diff.iter().map(|d| d.0).max().unwrap());
            let (t, b) = (diff[0].1, diff[diff.len() - 1].1);
            let path = save(name, &want, &got);
            bad.push(format!("{name}: {} pixels in x {l}..={r}, y {t}..={b}: {}", diff.len(), path.display()));
        }
    }
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
}

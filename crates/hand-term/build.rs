//! Packs the terminal fonts (BDF) into tables of bits.
//!
//! Box drawing, blocks and braille are left out: `src/shapes.rs` draws them for
//! every size, so that lines meet at the edges of the cells.

use std::fmt::Write;
use std::path::Path;
use std::{env, fs};

const FACES: [(&str, &str); 4] = [
    ("F4X8", "fonts/hand-4x8.bdf"),
    ("F5X8", "../../design/fonts/spleen-5x8.bdf"),
    ("F6X12", "../../design/fonts/spleen-6x12.bdf"),
    ("F8X16", "../../design/fonts/spleen-8x16.bdf"),
];

fn main() {
    let mut out = String::new();
    for (name, path) in FACES {
        println!("cargo::rerun-if-changed={path}");
        let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        pack(&mut out, name, &text).unwrap();
    }
    println!("cargo::rerun-if-changed=build.rs");
    let dir = env::var("OUT_DIR").unwrap();
    fs::write(Path::new(&dir).join("faces.rs"), out).unwrap();
}

fn pack(out: &mut String, name: &str, text: &str) -> std::fmt::Result {
    let (mut width, mut height) = (0, 0);
    let mut code = 0u32;
    let mut glyphs: Vec<(u32, Vec<u8>)> = Vec::new();
    let mut in_bitmap = false;
    for line in text.lines() {
        let mut words = line.split_whitespace();
        let word = words.next().unwrap_or("");
        let mut number = || words.next().and_then(|w| w.parse::<u32>().ok()).unwrap();
        match word {
            "FONTBOUNDINGBOX" => (width, height) = (number(), number()),
            // Fixed cells only: a glyph with a box of its own would be misplaced.
            "BBX" => assert_eq!((number(), number()), (width, height), "{name} {code:x}"),
            "ENCODING" => code = number(),
            "BITMAP" => {
                in_bitmap = true;
                glyphs.push((code, Vec::new()));
            }
            "ENDCHAR" => {
                in_bitmap = false;
                assert_eq!(glyphs.last().unwrap().1.len(), height as usize, "{name} {code:x}");
            }
            _ if in_bitmap => glyphs.last_mut().unwrap().1.push(u8::from_str_radix(word, 16).unwrap()),
            _ => {}
        }
    }
    glyphs.retain(|(c, _)| !matches!(c, 0x7f | 0x23ba..=0x23bd | 0x2500..=0x259f | 0x2800..=0x28ff));
    glyphs.sort();

    let mut ranges: Vec<(u32, u32, usize)> = Vec::new();
    for (i, (c, _)) in glyphs.iter().enumerate() {
        match ranges.last_mut() {
            Some((first, count, _)) if *first + *count == *c => *count += 1,
            _ => ranges.push((*c, 1, i)),
        }
    }
    let bits: Vec<u8> = glyphs.into_iter().flat_map(|g| g.1).collect();
    writeln!(out, "/// {width} by {height} pixels.")?;
    writeln!(out, "pub static {name}: Face = Face {{ width: {width}, height: {height},")?;
    writeln!(out, "    ranges: &{ranges:?},")?;
    writeln!(out, "    bits: &{bits:?} }};")
}

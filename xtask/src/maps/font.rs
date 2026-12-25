//! The map's three faces, from `labels.txt` (written by `fonts.py`).
use anyhow::Context;
use hand_map::label::{Face, Font};
use std::collections::HashMap;

struct Glyph {
    advance: i32,
    top: i32,
    rows: Vec<u16>,
}

pub struct MapFont {
    glyphs: HashMap<(u8, char), Glyph>,
    rows: [(i32, i32); 3],
}

impl MapFont {
    pub fn load() -> anyhow::Result<Self> {
        let mut out = Self { glyphs: HashMap::new(), rows: [(0, 0); 3] };
        for line in include_str!("labels.txt").lines() {
            let f: Vec<&str> = line.split(' ').collect();
            let face: u8 = f[0].parse()?;
            if f[1] == "rows" {
                out.rows[usize::from(face)] = (f[2].parse()?, f[3].parse()?);
                continue;
            }
            let c = char::from_u32(u32::from_str_radix(f[1], 16)?).context("labels.txt")?;
            let rows = f[4..].iter().map(|r| u16::from_str_radix(r, 16)).collect::<Result<_, _>>()?;
            out.glyphs.insert((face, c), Glyph { advance: f[2].parse()?, top: f[3].parse()?, rows });
        }
        Ok(out)
    }

    fn glyph(&self, face: Face, c: char) -> &Glyph {
        self.glyphs.get(&(face as u8, c)).unwrap_or_else(|| &self.glyphs[&(face as u8, '?')])
    }
}

impl Font for MapFont {
    fn advance(&self, face: Face, c: char) -> i32 {
        self.glyph(face, c).advance
    }
    fn rows(&self, face: Face) -> (i32, i32) {
        self.rows[face as usize]
    }
    fn pixels(&self, face: Face, c: char, put: &mut dyn FnMut(i32, i32)) {
        let g = self.glyph(face, c);
        for (y, bits) in (g.top..).zip(&g.rows) {
            (0..16).filter(|x| bits << x & 0x8000 != 0).for_each(|x| put(x, y));
        }
    }
}

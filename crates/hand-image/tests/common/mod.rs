//! Shared test support: the generated pictures, capture sink, feeding
//! modes and image comparison.
#![allow(dead_code)]

use std::sync::OnceLock;

use hand_image::{ByteSource, Decoder, Error, Flow, Frame, Options, Orient, Rgb, RowSink, SliceSource, Step};
use hand_testkit::{Scratch, tool};

/// Background used for alpha blending in all tests.
pub const BG: Rgb = [0x20, 0x40, 0x60];

/// The decoder arena of the Pictures mode.
pub const ARENA: usize = 104 * 1024;

/// Make pictures with the programs of the PC (feature `tools`).
pub const TOOLS: bool = cfg!(feature = "tools");

#[derive(Clone)]
pub struct Case {
    pub name: String,
    pub data: Vec<u8>,
    pub w: u32,
    pub h: u32,
    /// Reference RGBA.
    pub rgba: Vec<u8>,
    pub exact: bool,
    /// Allowed difference per channel for "exact" pictures.
    pub tol: u8,
}

impl Case {
    /// Reference blended over [`BG`] exactly as the decoders blend.
    pub fn reference(&self) -> Vec<Rgb> {
        self.rgba.chunks(4).map(|p| hand_image::blend([p[0], p[1], p[2]], p[3], BG)).collect()
    }

    pub fn is(&self, ext: &str) -> bool {
        self.name.ends_with(ext)
    }
}

/// The pictures that `gen.py` makes, with what other programs decode from them. Made once per test program, in a
/// folder that is gone before the first test looks at them.
pub fn cases() -> Vec<Case> {
    static CASES: OnceLock<Vec<Case>> = OnceLock::new();
    CASES.get_or_init(generate).clone()
}

fn generate() -> Vec<Case> {
    for program in ["magick", "cjpeg", "ffmpeg"] {
        let _ = tool(program);
    }
    let modules = tool("python3").args(["-c", "import numpy, PIL"]).status().unwrap();
    assert!(modules.success(), "this test needs the Python modules numpy and Pillow");
    let dir = Scratch::new("pictures");
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/gen.py");
    let st = tool("python3").arg(script).arg(&*dir).status().unwrap();
    assert!(st.success(), "tests/gen.py failed");
    let m = std::fs::read_to_string(dir.join("manifest.txt")).unwrap();
    let mut v = Vec::new();
    for line in m.lines().filter(|l| !l.is_empty()) {
        let mut it = line.split(' ');
        let (f, r, k) = (it.next().unwrap(), it.next().unwrap(), it.next().unwrap());
        let data = std::fs::read(dir.join(f)).unwrap();
        let rf = std::fs::read(dir.join(r)).unwrap();
        let w = u32::from_le_bytes(rf[0..4].try_into().unwrap());
        let h = u32::from_le_bytes(rf[4..8].try_into().unwrap());
        let (exact, tol) = (k != "lossy", u8::from(k == "near"));
        v.push(Case { name: f.to_string(), data, w, h, rgba: rf[8..].to_vec(), exact, tol });
    }
    v
}

/// Pictures to damage: the made ones, or without the programs those stored for the fuzz target (which carry a
/// selector byte in front). Not for comparing: the stored ones have no reference.
pub fn small_cases() -> Vec<Case> {
    if TOOLS {
        return cases().into_iter().filter(|c| c.data.len() < 300_000).collect();
    }
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/corpus/decode");
    let mut v = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let path = e.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if let Some(name) = name.strip_prefix("seed-") {
            let data = std::fs::read(&path).unwrap()[1..].to_vec();
            let info = decode(&data, ARENA, &mut Capture::default(), Feed::All).info.unwrap();
            let (w, h) = (info.width, info.height);
            v.push(Case { name: name.into(), data, w, h, rgba: Vec::new(), exact: false, tol: 0 });
        }
    }
    v.sort_by(|a, b| a.name.cmp(&b.name));
    assert!(v.len() >= 10);
    v
}

/// Collects every delivered row.
#[derive(Default)]
pub struct Capture {
    /// What `wanted` answers (None: the full size).
    pub want: Option<(u32, u32)>,
    pub frame: Option<Frame>,
    pub rows: Vec<Rgb>,
    pub nrows: u32,
    /// Ask to stop after this many rows.
    pub stop_after: Option<u32>,
}

impl RowSink for Capture {
    fn wanted(&self, w: u32, h: u32, _o: Orient) -> (u32, u32) {
        self.want.unwrap_or((w, h))
    }
    fn begin(&mut self, f: &Frame) {
        assert!(self.frame.is_none(), "begin twice");
        self.frame = Some(*f);
    }
    fn row(&mut self, y: u32, px: &[Rgb]) -> Flow {
        let f = self.frame.expect("row before begin");
        assert_eq!(y, self.nrows, "rows out of order");
        assert!(y < f.height, "too many rows");
        assert_eq!(px.len(), f.width as usize, "row width");
        self.rows.extend_from_slice(px);
        self.nrows += 1;
        if self.stop_after.is_some_and(|n| self.nrows >= n) { Flow::Stop } else { Flow::Continue }
    }
}

impl Capture {
    /// Rows in top-down order (BMP delivers bottom-up).
    pub fn top_down(&self) -> Vec<Rgb> {
        let f = self.frame.unwrap();
        if !f.bottom_up {
            return self.rows.clone();
        }
        let w = f.width as usize;
        self.rows.chunks(w).rev().flatten().copied().collect()
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Feed {
    /// Everything available at once.
    All,
    /// A ring of this capacity, refilled on `NeedData`.
    Ring(usize),
    /// A ring of this capacity, `n` bytes added per `NeedData`.
    Trickle(usize, usize),
}

pub struct Outcome {
    pub result: Result<(), Error>,
    pub used: usize,
    pub info: Option<hand_image::Info>,
}

/// Decode `data` through `sink` with an arena of `arena` bytes.
pub fn decode(data: &[u8], arena: usize, sink: &mut dyn RowSink, feed: Feed) -> Outcome {
    let mut mem = vec![0u8; arena];
    let mut dec = Decoder::new(&mut mem, Options { background: BG });
    let mut src = match feed {
        Feed::All => SliceSource::new(data),
        Feed::Ring(c) | Feed::Trickle(c, _) => SliceSource::ring(data, c),
    };
    let mut result = Ok(());
    for _ in 0..50_000_000u64 {
        match dec.step(&mut src, sink) {
            Ok(Step::Done) => break,
            Ok(Step::Progress) => {}
            Ok(Step::NeedData(n)) => {
                assert!(n <= hand_image::MAX_PEEK, "NeedData({n}) beyond MAX_PEEK");
                assert!(
                    n > src.available() && !src.at_end(),
                    "NeedData({n}) with {} buffered (end {})",
                    src.available(),
                    src.at_end()
                );
                match feed {
                    Feed::All => panic!("NeedData with everything buffered"),
                    Feed::Ring(_) => src.refill(),
                    Feed::Trickle(_, k) => src.trickle(k),
                }
            }
            Err(e) => {
                result = Err(e);
                break;
            }
        }
    }
    Outcome { result, used: dec.arena_used(), info: dec.info() }
}

/// PSNR in dB between two equally long pixel lists.
pub fn psnr(a: &[Rgb], b: &[[f64; 3]]) -> f64 {
    assert_eq!(a.len(), b.len());
    let mut se = 0.0;
    for (p, q) in a.iter().zip(b) {
        for c in 0..3 {
            let d = f64::from(p[c]) - q[c];
            se += d * d;
        }
    }
    let mse = se / (a.len() as f64 * 3.0);
    if mse == 0.0 { f64::INFINITY } else { 10.0 * (255.0 * 255.0 / mse).log10() }
}

pub fn to_f(a: &[Rgb]) -> Vec<[f64; 3]> {
    a.iter().map(|p| [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]).collect()
}

/// Average `s` × `s` blocks (partial blocks at the right and bottom edges).
pub fn box_down(px: &[Rgb], w: u32, h: u32, s: u32) -> (u32, u32, Vec<[f64; 3]>) {
    let (dw, dh) = (w.div_ceil(s), h.div_ceil(s));
    let mut out = Vec::with_capacity((dw * dh) as usize);
    for by in 0..dh {
        for bx in 0..dw {
            let mut acc = [0.0; 3];
            let mut n = 0.0;
            for y in by * s..((by + 1) * s).min(h) {
                for x in bx * s..((bx + 1) * s).min(w) {
                    let p = px[(y * w + x) as usize];
                    for c in 0..3 {
                        acc[c] += f64::from(p[c]);
                    }
                    n += 1.0;
                }
            }
            out.push([acc[0] / n, acc[1] / n, acc[2] / n]);
        }
    }
    (dw, dh, out)
}

/// Area-average resample of `px` (`w` × `h`) to `ow` × `oh`, or bilinear
/// (pixel centres aligned) where enlarging.
pub fn resample(px: &[Rgb], w: u32, h: u32, ow: u32, oh: u32) -> Vec<[f64; 3]> {
    let get = |x: u32, y: u32| px[(y * w + x) as usize];
    let axis = |n_in: u32, n_out: u32, i: u32| -> Vec<(u32, f64)> {
        if n_out <= n_in {
            let a = f64::from(i) * f64::from(n_in) / f64::from(n_out);
            let b = f64::from(i + 1) * f64::from(n_in) / f64::from(n_out);
            let mut v = Vec::new();
            let mut x = a.floor() as u32;
            while f64::from(x) < b && x < n_in {
                let lo = f64::from(x).max(a);
                let hi = f64::from(x + 1).min(b);
                if hi > lo {
                    v.push((x, (hi - lo) / (b - a)));
                }
                x += 1;
            }
            v
        } else {
            let p = ((f64::from(i) + 0.5) * f64::from(n_in) / f64::from(n_out) - 0.5).clamp(0.0, f64::from(n_in - 1));
            let x0 = p.floor() as u32;
            let x1 = (x0 + 1).min(n_in - 1);
            let f = p - f64::from(x0);
            vec![(x0, 1.0 - f), (x1, f)]
        }
    };
    let mut out = Vec::with_capacity((ow * oh) as usize);
    for j in 0..oh {
        let ys = axis(h, oh, j);
        for i in 0..ow {
            let xs = axis(w, ow, i);
            let mut acc = [0.0; 3];
            for &(y, wy) in &ys {
                for &(x, wx) in &xs {
                    let p = get(x, y);
                    for c in 0..3 {
                        acc[c] += f64::from(p[c]) * wx * wy;
                    }
                }
            }
            out.push(acc);
        }
    }
    out
}

/// A grey as a pixel, to compare with [`psnr`].
pub fn grey(v: u8) -> Rgb {
    [v; 3]
}

/// Write an RGB picture as PNM, for looking at.
pub fn save_ppm(path: &std::path::Path, w: u32, h: u32, px: &[Rgb]) {
    let mut d = format!("P6\n{w} {h}\n255\n").into_bytes();
    d.extend_from_slice(px.as_flattened());
    std::fs::write(path, d).unwrap();
}

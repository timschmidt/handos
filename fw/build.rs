//! Packs the design packet's screens into one file: 9,600 bytes each, one bit
//! per pixel, leftmost pixel in the top bit, 1 is white. Greys become a
//! checkerboard or the nearer end.
use std::{env, fs, path::Path};

fn main() {
    println!("cargo:rustc-link-arg=-Tlinkall.x");
    if env::var_os("CARGO_FEATURE_LAB").is_none() {
        return;
    }
    // A file from `cargo xtask maps build`, to time its drawing.
    println!("cargo:rerun-if-env-changed=HANDOS_MAP");
    let map = env::var_os("HANDOS_MAP").map_or(Vec::new(), |f| fs::read(f).unwrap());
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("test.hmap"), map).unwrap();
    // Panel measurements set HAND_SCREENS to a folder of pages that stay put.
    println!("cargo:rerun-if-env-changed=HAND_SCREENS");
    let packet = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("../design/screens");
    let dir = env::var_os("HAND_SCREENS").map_or(packet, Into::into);
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut files: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "png"))
        .collect();
    files.sort();
    let (mut bits, mut names) = (Vec::new(), String::new());
    for f in &files {
        let mut d = png::Decoder::new(std::io::BufReader::new(fs::File::open(f).unwrap()));
        d.set_transformations(png::Transformations::normalize_to_color8());
        let mut r = d.read_info().unwrap();
        let mut px = vec![0; r.output_buffer_size().unwrap()];
        let info = r.next_frame(&mut px).unwrap();
        assert_eq!((info.width, info.height), (240, 320), "{}", f.display());
        let step = info.color_type.samples();
        for (i, c) in px[..240 * 320 * step].chunks(8 * step).enumerate() {
            bits.push(c.chunks(step).enumerate().fold(0u8, |b, (x, p)| {
                let white = match p[0] {
                    0..64 => false,
                    64..192 => (x + i / 30) % 2 == 0,
                    _ => true,
                };
                b << 1 | u8::from(white)
            }));
        }
        names += &format!("{:?},", f.file_stem().unwrap().to_str().unwrap());
    }
    let out = env::var("OUT_DIR").unwrap();
    fs::write(Path::new(&out).join("screens.bin"), bits).unwrap();
    fs::write(Path::new(&out).join("names.rs"), format!("[{names}]")).unwrap();
}

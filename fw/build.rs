//! Compares the three files that have to agree about addresses. For the bench
//! it also packs the design packet's screens into one file: 9,600 bytes each,
//! one bit per pixel, leftmost pixel in the top bit, 1 is white. Greys become a
//! checkerboard or the nearer end.
use std::{env, fs, path::Path};

fn number(s: &str) -> u32 {
    let s = s.trim();
    u32::from_str_radix(s.trim_start_matches("0x"), 16).unwrap_or_else(|_| panic!("no number: {s}"))
}

/// The Rune image is linked for the place of its partition and for its window,
/// and src/flash.rs maps the partitions at 0x3d000000 plus their offset.
fn check_addresses() {
    let dir = env::var("CARGO_MANIFEST_DIR").unwrap();
    let read = |name: &str| {
        println!("cargo:rerun-if-changed={name}");
        fs::read_to_string(Path::new(&dir).join(name)).unwrap()
    };
    let table = read("partitions.csv");
    let part = |name: &str| {
        let line = table.lines().find(|l| l.starts_with(&format!("{name},"))).unwrap_or_else(|| panic!("no {name}"));
        let f: Vec<_> = line.split(',').collect();
        (number(f[3]), number(f[4]))
    };
    let link = read("../fw-rune/link.x");
    let address = |name: &str| {
        let line =
            link.lines().find_map(|l| l.strip_prefix(&format!("{name} = "))).unwrap_or_else(|| panic!("no {name}"));
        number(line.trim_end_matches(';'))
    };
    let (rune, _) = part("rune");
    assert_eq!(address("DATA"), 0x3d00_0000 + rune, "fw-rune/link.x and partitions.csv");
    assert_eq!(address("CODE"), 0x4300_0000 + rune, "fw-rune/link.x and partitions.csv");
    // src/flash.rs, src/trial.rs and tools/install.py rely on these.
    assert_eq!((rune, part("otadata")), (0xa1_0000, (0x9000, 0x2000)));
    assert_eq!((part("ota_0"), part("ota_1")), ((0x1_0000, 0x50_0000), (0x51_0000, 0x50_0000)));
    println!("cargo:rustc-env=RUNE_RAM={:x}", address("RAM"));
}

/// The day before this build, since 1970: no clock can be right that is before
/// it. `SOURCE_DATE_EPOCH` makes two builds the same.
fn tell_day() {
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    let given = env::var("SOURCE_DATE_EPOCH").ok().map(|s| s.parse::<u64>().expect("SOURCE_DATE_EPOCH: seconds"));
    let now = given.unwrap_or_else(|| std::time::UNIX_EPOCH.elapsed().expect("a clock").as_secs());
    println!("cargo:rustc-env=HANDOS_DAY={}", (now / 86_400).saturating_sub(1));
}

fn main() {
    tell_day();
    println!("cargo:rustc-link-arg=-Tlinkall.x");
    println!("cargo:rerun-if-changed=image.x");
    println!("cargo:rustc-link-arg=-Wl,--build-id=sha1");
    println!("cargo:rustc-link-arg=-T{}/image.x", env::var("CARGO_MANIFEST_DIR").unwrap());
    // A build for measuring or for the lab goes to nobody, and may ask for more.
    println!("cargo:rerun-if-env-changed=HAND_PSRAM");
    println!("cargo:rerun-if-changed=psram.x");
    if env::var_os("CARGO_FEATURE_MEASURE").is_none() && env::var_os("HAND_PSRAM").is_none() {
        println!("cargo:rustc-link-arg=-T{}/psram.x", env::var("CARGO_MANIFEST_DIR").unwrap());
    }
    println!("cargo:rerun-if-changed=build.rs");
    check_addresses();
    if env::var_os("CARGO_FEATURE_MEASURE").is_some() {
        // A file from `cargo xtask maps build`, to time its drawing.
        println!("cargo:rerun-if-env-changed=HANDOS_MAP");
        let map = env::var_os("HANDOS_MAP").map_or(Vec::new(), |f| fs::read(f).unwrap());
        fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("test.hmap"), map).unwrap();
    }
    if env::var_os("CARGO_FEATURE_GLASS").is_none() {
        return;
    }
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
    if env::var_os("CARGO_FEATURE_LAB").is_none() {
        files.truncate(8);
    }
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

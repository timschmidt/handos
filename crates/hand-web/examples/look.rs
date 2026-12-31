//! Goes through some pages on a PC and writes what is seen of each to a
//! folder: `cargo run -p hand-web --example look -- FOLDER`.

use hand_sim::script;
use hand_web::device::{Device, Saved};
use std::path::{Path, PathBuf};
use std::time::Instant;

fn picture(d: &Device, path: &Path) {
    let mut all = vec![0; 240 * 320 * 4];
    d.paint(&mut all);
    let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let mut e = png::Encoder::new(file, 240, 320);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(&all).unwrap();
}

fn main() {
    let folder = PathBuf::from(std::env::args().nth(1).expect("a folder"));
    std::fs::create_dir_all(&folder).unwrap();
    let begin = Instant::now();
    let mut d = Device::start(Saved::default(), 0, 1_798_700_000, "Europe/Oslo").unwrap();
    println!("started in {:?}", begin.elapsed());
    let mut ms = 1000;
    let mut go = |d: &mut Device, by: u64| {
        let end = ms + by;
        while ms < end {
            ms += 16;
            d.run(ms);
            if let Some(s) = d.take_said() {
                println!("said: {s:?}");
            }
        }
    };
    go(&mut d, 3000);
    picture(&d, &folder.join("0-first.png"));
    let begin = Instant::now();
    for (i, page) in
        ["calendar", "contacts", "notes", "tasks", "maps", "hosts", "files", "settings", "projects", "music", "find"]
            .iter()
            .enumerate()
    {
        script::run(d.sim(), &format!("open {page}"), 1).unwrap();
        go(&mut d, 60);
        picture(&d, &folder.join(format!("{}-{page}-at-once.png", i + 1)));
        go(&mut d, 2500);
        picture(&d, &folder.join(format!("{}-{page}.png", i + 1)));
    }
    println!("pages in {:?}, {} bytes of changes", begin.elapsed(), d.take_changes().len() * 4096);
}

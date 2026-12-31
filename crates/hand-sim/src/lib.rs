//! The parts of the simulator that need no window: pictures and scripts.
//!
//! This crate runs on a PC only, so it uses `std` and allocates.
#![forbid(unsafe_code)]

pub mod boards;
pub mod card;
pub mod flash;
pub mod jukebox;
pub mod machine;
pub mod neighbours;
pub mod net;
pub mod pty;
pub mod rune;
pub mod script;
pub mod ssh;
pub mod sync;
pub mod village;
pub mod wifi;

use hand_ui::WORDS;
use hand_ui::tokens::screen::{HEIGHT, WIDTH};
use std::io;
use std::path::Path;

/// True where the frame is white, row by row.
pub fn pixels(frame: &[u32; WORDS]) -> impl Iterator<Item = bool> + '_ {
    (0..(WIDTH * HEIGHT) as usize).map(|i| frame[i / 32] >> (8 * (i / 8 % 4) + 7 - i % 8) & 1 != 0)
}

/// Writes a frame as a one-bit PNG, each pixel `scale` × `scale`.
///
/// # Errors
/// When the file cannot be written.
pub fn save_png(frame: &[u32; WORDS], scale: u32, path: &Path) -> io::Result<()> {
    let scale = scale.clamp(1, 16);
    let (w, h) = (WIDTH as u32 * scale, HEIGHT as u32 * scale);
    let white: Vec<bool> = pixels(frame).collect();
    let mut data = Vec::with_capacity((w / 8 * h) as usize);
    for y in 0..h / scale {
        let row: Vec<bool> = (0..w).map(|x| white[(y * WIDTH as u32 + x / scale) as usize]).collect();
        let bytes: Vec<u8> = row.chunks(8).map(|c| c.iter().fold(0, |b, p| b << 1 | u8::from(*p))).collect();
        for _ in 0..scale {
            data.extend(&bytes);
        }
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut e = png::Encoder::new(io::BufWriter::new(std::fs::File::create(path)?), w, h);
    e.set_color(png::ColorType::Grayscale);
    e.set_depth(png::BitDepth::One);
    e.write_header()?.write_image_data(&data)?;
    Ok(())
}

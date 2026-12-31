//! Icons, the drawing of the device and the card for other sites, all made from the design packet and with the fonts of
//! the device, so that nothing is drawn by hand and nothing can differ from it.
use super::{read, write};
use crate::gate::root;
use anyhow::{Context, bail, ensure};
use hand_ui::font::{self, Font};
use std::fs;
use std::io::{BufReader, Cursor};
use std::path::Path;

/// Paper and ink of the site, `site/style.css`.
const PAPER: u8 = 0xf3;
const INK: u8 = 0x15;

/// Width and height of a PNG, from its head.
pub fn size(path: &Path) -> Option<(u32, u32)> {
    let data = fs::read(path).ok()?;
    let at = |n: usize| Some(u32::from_be_bytes(data.get(n..n + 4)?.try_into().ok()?));
    data.starts_with(b"\x89PNG").then_some((at(16)?, at(20)?))
}

/// An SVG of the packet for the inside of a page: no name, as the word beside it says the same, and its white parts in
/// the colour that lies behind it.
fn inline(svg: &str, side: u32) -> anyhow::Result<String> {
    let (head, rest) = svg.split_once('>').context("no svg")?;
    let view = head.split_once("viewBox=\"").and_then(|v| v.1.split_once('"')).context("no viewBox")?.0;
    let (_, drawing) = rest.split_once("</title>").context("no title")?;
    let drawing = drawing.replace('\n', "").replace("\"#fff\"", "\"var(--behind, var(--paper))\"");
    Ok(format!(
        "<svg class=\"icon\" viewBox=\"{view}\" width=\"{side}\" height=\"{side}\" aria-hidden=\"true\" fill=\"none\" \
         stroke-linecap=\"round\" stroke-linejoin=\"round\">{drawing}"
    ))
}

/// An app icon by its name.
pub fn icon(name: &str) -> anyhow::Result<String> {
    inline(&read(&format!("design/icons/app/{name}.svg"))?, 32).with_context(|| name.to_owned())
}

/// The small mark, for the title bar.
pub fn mark() -> String {
    // The test below sees to it that it can be read.
    read("design/logo/handos-mark-small.svg").and_then(|s| inline(&s, 16)).unwrap_or_default()
}

pub fn write_all(out: &Path) -> anyhow::Result<()> {
    write(out, "art/icon.svg", favicon()?)?;
    write(out, "art/icon-32.png", fs::read(root().join("design/logo/handos-32.png"))?)?;
    write(out, "art/icon-180.png", large_icon()?.png()?)?;
    write(out, "art/card.png", card()?.png()?)?;
    write(out, "art/device.svg", device()?)?;
    write(out, "rune/licence.txt", read("crates/hand-reference/licenses/rune-MIT.txt")?)
}

/// The small mark, light where the browser is dark.
fn favicon() -> anyhow::Result<String> {
    let svg = read("design/logo/handos-mark-small.svg")?;
    ensure!(svg.contains("</title>") && svg.contains("fill=\"#fff\""), "the small mark has changed");
    let style = "<style>svg{color:#151515}.palm{fill:#fff}@media(prefers-color-scheme:dark)\
                 {svg{color:#f3f2ee}.palm{fill:#151515}}</style>";
    Ok(svg.replace("</title>", &format!("</title>{style}")).replace("fill=\"#fff\"", "class=\"palm\""))
}

/// The first device of `design/sheets/device.svg` without its screen, which the page puts there itself: at the size at
/// which it is drawn here each dot of the screen is one of the page.
fn device() -> anyhow::Result<String> {
    let sheet = read("design/sheets/device.svg")?;
    let start = sheet.find("<rect x=\"20\" y=\"20\"").context("no first device in the sheet")?;
    let end = sheet.find("<rect x=\"470\"").context("no second device in the sheet")?;
    let body = &sheet[start..end];
    let (before, rest) = body.split_once("<image x=\"65\" y=\"52\" width=\"330\"").context("no screen in the sheet")?;
    let (_, after) = rest.split_once("/>").context("no end of the screen")?;
    // 330 for 240 dots; the screen begins at 33, 24 of 306 x 510.
    Ok(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"19.625 19 420.75 701.25\" width=\"306\" height=\"510\" \
         font-family=\"DejaVu Sans, Verdana, sans-serif\">{before}{after}</svg>\n"
    ))
}

fn large_icon() -> anyhow::Result<Grey> {
    let mut g = Grey::new(180, 180, 255);
    g.picture(&Grey::read("design/logo/handos-128.png")?, 26, 26, 1);
    Ok(g)
}

/// What other sites show beside a link: the title bar of the device four times as large, and Home running off below.
fn card() -> anyhow::Result<Grey> {
    let mut g = Grey::new(1200, 630, PAPER);
    let title = "HandOS";
    let tab = 32 + 64 + 20 + font::UI_BOLD.width(title) * 4 + 32;
    g.fill(0, 0, tab, 88, INK);
    g.fill(0, 88, 1200, 8, INK);
    let mut small = Grey::read("design/logo/handos-16.png")?;
    // White on black, in the tab.
    small.map(|v| if v < 128 { PAPER } else { INK });
    g.picture(&small, 32, 12, 4);
    g.text(&font::UI_BOLD, title, 32 + 64 + 20, 26, 4, PAPER);
    let mut y = 180;
    for (font, scale, line, room) in [
        (&font::HEAD, 4, "A pocket", 76),
        (&font::HEAD, 4, "organiser", 108),
        (&font::UI, 3, "for the T-Deck Pro:", 46),
        (&font::UI, 3, "e-paper, keyboard,", 46),
        (&font::UI, 3, "maps, notes, SSH", 84),
        (&font::UI, 2, "Free, in Rust, in development.", 32),
        (&font::UI, 2, "Not by LilyGO.", 0),
    ] {
        ensure!(48 + font.width(line) * scale < 640, "{line} is too long for the card");
        g.text(font, line, 48, y, scale, INK);
        y += room;
    }
    g.fill(664, 136, 488, 494, INK);
    g.picture(&Grey::read("design/screens/02-launcher.png")?, 668, 140, 2);
    Ok(g)
}

/// A picture in grey, one byte for each dot.
struct Grey {
    w: i32,
    h: i32,
    dots: Vec<u8>,
}

impl Grey {
    fn new(w: i32, h: i32, v: u8) -> Self {
        Self { w, h, dots: vec![v; (w * h) as usize] }
    }

    fn read(path: &str) -> anyhow::Result<Self> {
        let file = fs::File::open(root().join(path)).with_context(|| path.to_owned())?;
        let mut decoder = png::Decoder::new(BufReader::new(file));
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info()?;
        let mut dots = vec![0; reader.output_buffer_size().context("too large")?];
        let info = reader.next_frame(&mut dots)?;
        if info.color_type != png::ColorType::Grayscale {
            bail!("{path} is not in grey");
        }
        dots.truncate(info.buffer_size());
        Ok(Self { w: info.width as i32, h: info.height as i32, dots })
    }

    fn map(&mut self, f: impl Fn(u8) -> u8) {
        self.dots.iter_mut().for_each(|v| *v = f(*v));
    }

    fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, v: u8) {
        for y in y.max(0)..(y + h).min(self.h) {
            for x in x.max(0)..(x + w).min(self.w) {
                self.dots[(y * self.w + x) as usize] = v;
            }
        }
    }

    /// `scale` times as large; what is outside is cut.
    fn picture(&mut self, p: &Grey, x: i32, y: i32, scale: i32) {
        for (i, v) in p.dots.iter().enumerate() {
            let (px, py) = (i as i32 % p.w, i as i32 / p.w);
            self.fill(x + px * scale, y + py * scale, scale, scale, *v);
        }
    }

    /// `y` is the top of the capitals.
    fn text(&mut self, font: &Font, text: &str, mut x: i32, y: i32, scale: i32, v: u8) {
        for c in text.chars() {
            let g = font.glyph(c);
            for (gx, gy) in (0..g.h).flat_map(|gy| (0..g.w).map(move |gx| (gx, gy))) {
                if g.row(gx, gy) >> 31 != 0 {
                    self.fill(x + (g.dx + gx) * scale, y + (g.dy + gy) * scale, scale, scale, v);
                }
            }
            x += g.advance * scale;
        }
    }

    fn png(&self) -> anyhow::Result<Vec<u8>> {
        let mut out = Cursor::new(Vec::new());
        let mut encoder = png::Encoder::new(&mut out, self.w as u32, self.h as u32);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::High);
        encoder.write_header()?.write_image_data(&self.dots)?;
        Ok(out.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_packet_gives_all_that_the_site_draws() {
        assert!(mark().contains("var(--behind") && !mark().contains("title"));
        assert!(icon("calendar").unwrap().starts_with("<svg class=\"icon\" viewBox=\"0 0 32 32\""));
        assert!(icon("nothing").is_err());
        let d = device().unwrap();
        assert!(!d.contains("<image") && d.contains(">Q</text>") && d.matches("rx=\"40\"").count() == 1);
        assert!(favicon().unwrap().contains("class=\"palm\""));
        let c = card().unwrap();
        assert_eq!((c.w, c.h, c.dots.len()), (1200, 630, 1200 * 630));
        let dir = std::env::temp_dir().join(format!("handos-card-{}.png", std::process::id()));
        fs::write(&dir, c.png().unwrap()).unwrap();
        assert_eq!(size(&dir), Some((1200, 630)));
        fs::remove_file(dir).unwrap();
    }
}

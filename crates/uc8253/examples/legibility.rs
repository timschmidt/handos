//! How well moving text can be read: the real scheduler scrolls a list, and
//! a model of the panel says how dark every pixel is while it does.
//!
//! `cargo run --release --example legibility --features graphics`
//!
//! The model is a fit to measurements, not physics. Darkness runs from 0
//! (white) to 1 (boosted black at rest). Each ms of black drive takes a share
//! of what is missing to 1, each ms of white drive a share of the darkness,
//! and after every black pulse a little of it is lost again. That loss is why
//! many short pulses never get as dark as few long ones. A pixel that comes
//! from white answers late.
//!
//! Known, from two films of the bench unit (2026-12-25, ±10 V, about 25 °C):
//! how black builds up and where it ends, with pulses of 2 frames (0.55) and
//! of 8 (0.88), and how it fades. Supposed: that black at 20 V is twice as
//! fast; the boosts at rest agree with that, white pixels were not measured.
use embedded_graphics::{
    mono_font::{MonoTextStyle, ascii::FONT_6X10, ascii::FONT_9X15},
    pixelcolor::BinaryColor,
    prelude::*,
    text::Text,
};
use uc8253::{
    Engine, FastWaveform, Frame, Image, Preset,
    engine::Kind,
    lut::{PLL, SRC_VSH, SRC_VSL, VCOM_LOW, pll_hz},
};

/// Share per ms: black at 10 and 20 V, white at 10 V.
const BLACK: [f32; 2] = [0.0072, 0.0144];
const WHITE: f32 = 0.0125;
/// Share of the darkness that is lost after a black pulse.
const LOSS: f32 = 0.06;
/// A pixel that comes from white answers late: black drive, in ms at 10 V,
/// until about two thirds of its effect are there.
const ONSET: f32 = 25.0;

const W: usize = 240;
const H: usize = 320;
/// The list, without the bars above and below it.
const LIST: std::ops::Range<usize> = 24..296;

struct World {
    engine: Box<Engine>,
    frame: Box<Frame>,
    net: Vec<i32>,
    dark: Vec<f32>,
    /// Black drive since the last white one, in ms at 10 V.
    pushed: Vec<f32>,
    ms: f32,
    /// Time, and time times contrast, since the last [`World::seen`].
    sum: [f32; 3],
    /// What a camera collects in the picture it is taking, for how long, and
    /// what [`rows`] says of its last pictures.
    film: Vec<f32>,
    exposed: f32,
    seen: Vec<f32>,
    log: Option<Vec<(f32, f32)>>,
    refreshes: u32,
}

fn list(f: &mut Frame, at: i32) {
    f.clear(false);
    let names = ["Radios", "Display", "Sound & haptics", "Keys & touch", "Power", "Security", "Storage", "Date & time"];
    let (big, small) =
        (MonoTextStyle::new(&FONT_9X15, BinaryColor::On), MonoTextStyle::new(&FONT_6X10, BinaryColor::On));
    for i in 0..20 {
        let y = 24 + i * 36 - at;
        Text::new(names[i as usize % 8], Point::new(34, y + 15), big).draw(f).unwrap();
        Text::new("Not set, 50 %", Point::new(34, y + 27), small).draw(f).unwrap();
        f.fill_rect(12, y + 10, 12, 12, true);
        f.fill_rect(8, y + 35, 220, 1, true);
    }
    f.fill_rect(0, 0, 240, 24, false);
    f.fill_rect(0, 296, 240, 24, false);
}

impl World {
    fn new(motion: u8, stride: Option<u8>) -> Self {
        let mut engine = Box::new(Engine::new(Preset::FPS30.ladder));
        let p = Preset::FPS30;
        (engine.boosts, engine.boost_units, engine.deepen_refill) = (p.boosts, p.boost_units, p.deepen_refill);
        engine.undo_in_motion(Box::leak(Box::new([0; uc8253::frame::WORDS])));
        (engine.motion_slots, engine.stride) = (motion, stride);
        World {
            engine,
            frame: Box::new(Frame::white()),
            net: vec![0; W * H],
            dark: vec![0.0; W * H],
            pushed: vec![0.0; W * H],
            ms: 0.0,
            sum: [0.0; 3],
            film: vec![0.0; W * H],
            exposed: 0.0,
            seen: vec![],
            log: None,
            refreshes: 0,
        }
    }

    fn waveform(&self, kind: Kind) -> FastWaveform {
        let p = Preset::FPS30;
        let one = p.boost_units * p.pulse;
        match kind {
            Kind::Drive => FastWaveform::dc(PLL, p.pulse),
            Kind::Undo => FastWaveform::undo(PLL, p.pulse, one - p.pulse),
            Kind::Deepen => {
                let (boost, close) = p.deepen_frames(p.pulse);
                FastWaveform::deepen(PLL, boost, close)
            }
            Kind::Clean => FastWaveform::shake(PLL, 4),
            Kind::Stride => FastWaveform::stride(PLL, self.engine.stride.unwrap() * p.pulse - one, one),
        }
    }

    /// One slot: a refresh if there is anything to do. At rest the driver may
    /// deepen black.
    fn slot(&mut self, rest: bool) -> Option<Kind> {
        let changed = self.frame.has_changes();
        let refresh =
            if rest || changed || !self.engine.settled() { self.engine.begin(&mut *self.frame) } else { None };
        let Some(r) = refresh else {
            self.pass(1000.0 / 30.0);
            return None;
        };
        self.engine.commit(&*self.frame);
        self.refreshes += 1;
        let codes: Vec<i8> = (0..W * H)
            .map(|i| {
                let n = self.engine.net_drive(i % W, i / W) as i32;
                (n - std::mem::replace(&mut self.net[i], n)).signum() as i8
            })
            .collect();
        let w = self.waveform(r.kind);
        let ms = 1000.0 / pll_hz(PLL) as f32;
        let mut used = 0.0;
        if r.kind != Kind::Clean {
            for (black, white) in plan(&w, false, ms).iter().zip(&plan(&w, true, ms)) {
                for ((d, c), pushed) in self.dark.iter_mut().zip(&codes).zip(&mut self.pushed) {
                    if *c > 0 {
                        *pushed += black / BLACK[0];
                        *d = 1.0 - (1.0 - *d) * (-black * (1.0 - (-*pushed / ONSET).exp())).exp();
                    } else if *c < 0 {
                        *pushed = 0.0;
                        *d *= (-white).exp();
                    }
                }
                self.pass(ms);
                used += ms;
            }
            for (d, c) in self.dark.iter_mut().zip(&codes) {
                if *c > 0 {
                    *d *= 1.0 - LOSS;
                }
            }
        }
        // Two frames of ground, the upload, and the rest of a slot.
        let upload = if r.kind == Kind::Stride { 4.5 } else { 2.0 };
        self.pass((w.frames() as f32 * ms - used + 2.0 * ms + upload).max(1000.0 / 30.0 - used));
        Some(r.kind)
    }

    /// Black where black is wanted, less the grey where white is wanted.
    fn contrast(&self) -> (f32, f32) {
        let mut sums = [0.0; 4];
        for y in LIST {
            for x in 0..W {
                let i = 2 * usize::from(self.frame.get(x as i32, y as i32));
                sums[i] += self.dark[y * W + x];
                sums[i + 1] += 1.0;
            }
        }
        (sums[2] / sums[3], sums[0] / sums[1])
    }

    fn pass(&mut self, ms: f32) {
        self.ms += ms;
        let (black, grey) = self.contrast();
        self.sum[0] += ms;
        self.sum[1] += ms * (black - grey);
        self.sum[2] += ms * grey;
        for (f, d) in self.film.iter_mut().zip(&self.dark) {
            *f += d * ms;
        }
        self.exposed += ms;
        if self.exposed >= 66.0 {
            self.seen.push(rows(&self.film) / self.exposed);
            self.film.fill(0.0);
            self.exposed = 0.0;
        }
        if let Some(l) = &mut self.log {
            l.push((self.ms, black - grey));
        }
    }

    /// Contrast, and the same as a film shows it, from half a second on if
    /// it lasts so long.
    fn seen(&mut self) -> (f32, f32) {
        let s = std::mem::take(&mut self.sum);
        let film = std::mem::take(&mut self.seen);
        let film = &film[if film.len() > 15 { 8 } else { film.len() / 2 }..];
        (s[1] / s[0], film.iter().sum::<f32>() / film.len() as f32)
    }

    fn rest(&mut self, ms: f32) {
        let end = self.ms + ms;
        while self.ms < end {
            self.slot(self.ms > end - ms + 700.0);
        }
    }
}

/// How much lines of text stand out from the space between them, whatever the
/// sharpness: as `tools/film.py` does with a film.
fn rows(dark: &[f32]) -> f32 {
    let mut sum = 0.0;
    for strip in 0..8 {
        let line: Vec<f32> = LIST.map(|y| dark[y * W + 14 + strip * 17..][..17].iter().sum::<f32>() / 17.0).collect();
        let mean = |y: usize, n: usize| line[y - n / 2..=y + n / 2].iter().sum::<f32>() / (n / 2 * 2 + 1) as f32;
        sum += (20..line.len() - 20).map(|y| (mean(y, 3) - mean(y, 39)).powi(2)).sum::<f32>();
    }
    sum.sqrt()
}

/// The share that every frame of a waveform takes, for black or `white` pixels.
fn plan(w: &FastWaveform, white: bool, ms: f32) -> Vec<f32> {
    let share = |p: &uc8253::lut::Phase| {
        let source = match if white { p.white } else { p.black } {
            SRC_VSH => 1,
            SRC_VSL => -1,
            _ => 0,
        };
        match source + i32::from(p.vcom == VCOM_LOW) {
            0 => 0.0,
            -1 => WHITE,
            v => BLACK[v as usize - 1],
        }
    };
    w.phases.iter().flat_map(|p| std::iter::repeat_n(share(p) * ms, usize::from(p.frames))).collect()
}

fn main() {
    let film = std::env::args().any(|a| a == "film");
    println!("contrast of the list in % of the list at rest, the same as filmed, pictures a second;");
    println!("at the end: ms until a new page has 50 % and 80 % of its contrast");
    println!("{:24}{:>18}{:>18}{:>18}{:>18}{:>18}", "px a second", 36, 71, 143, 286, 571);
    for (name, motion, stride, hold) in [
        ("short, motion 0", 0, None, 1),
        ("short, motion 8", 8, None, 1),
        ("short, held 4 slots", 8, None, 4),
        ("stride 4", 8, Some(4), 1),
        ("stride 4, held 2", 8, Some(4), 2),
        ("stride 8", 8, Some(8), 1),
        ("stride 12", 8, Some(12), 1),
        ("stride 16", 8, Some(16), 1),
        ("stride 20", 8, Some(20), 1),
    ] {
        print!("{name:24}");
        for (speed, ms) in [(36.0, 2800.0), (71.0, 2800.0), (143.0, 1400.0), (286.0, 700.0), (571.0, 350.0)] {
            let mut w = World::new(motion, stride);
            list(&mut w.frame, 0);
            w.rest(3000.0);
            w.seen();
            w.rest(300.0);
            let still = w.seen();
            if film {
                w.log = Some(vec![]);
            }
            let start = w.ms;
            let (mut pictures, mut held, mut at) = (0, 0, 0);
            while w.ms < start + ms {
                let now = ((w.ms - start) / 1000.0 * speed) as i32;
                if held == 0 && now != at {
                    at = now;
                    list(&mut w.frame, at);
                    pictures += 1;
                    held = hold;
                }
                w.slot(false);
                held = u32::saturating_sub(held, 1);
            }
            let (c, film_shows) = w.seen();
            let rate = pictures as f32 / (w.ms - start) * 1000.0;
            print!("{:>7.0} {:>3.0} {:>5.1} ", c / still.0 * 100.0, film_shows / still.1 * 100.0, rate);
            if film {
                w.rest(1000.0);
                let l = w.log.take().unwrap();
                println!("\n{speed}: ");
                let mut next = start;
                for (t, c) in l {
                    if t >= next {
                        print!(" {:.2}:{:.0}", (t - start) / 1000.0, c / still.0 * 100.0);
                        next += 100.0;
                    }
                }
                println!();
            }
        }
        // The list appears on white: ms until it has half its contrast, and
        // four fifths.
        let mut w = World::new(motion, stride);
        list(&mut w.frame, 0);
        w.log = Some(vec![]);
        w.rest(3000.0);
        let l = w.log.take().unwrap();
        let still = l.last().unwrap().1;
        for part in [0.5, 0.8] {
            print!("{:>6.0}", l.iter().find(|(_, c)| *c >= part * still).unwrap().0);
        }
        println!();
    }
}

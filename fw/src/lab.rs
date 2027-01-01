//! Panel experiments over the USB serial port: patterns, single waveforms and
//! page sequences, for the measurements in `tools/panel.py`, and the design
//! packet's screens as pictures. Only in builds with the feature `glass`.
use crate::panel::Display;
use embassy_time::{Duration, Instant, Ticker};
use uc8253::{
    Frame, HEIGHT, WIDTH,
    engine::words_as_bytes,
    lut::{FastWaveform, Phase},
};

const SCREENS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/screens.bin"));
pub const NAMES: &[&str] = &include!(concat!(env!("OUT_DIR"), "/names.rs"));

/// Lab state: which pixels a `pulse` drives, and whether the panel rests between commands.
pub struct Lab {
    white: &'static mut Frame,
    black: &'static mut Frame,
    pub paused: bool,
    /// Waveform settings of `pulse`; the display itself keeps its own.
    pub tcon: u8,
    pub pll: u8,
    pub rail: u8,
    pub discharge: u8,
    /// Milliseconds between power on and the first pulse.
    pub warm: u32,
}

/// Fill a rectangle: `1` sets, `0` clears, `rP.K` sets the rows with
/// `y % P == K` and `cP.K` the columns, and leaves the rest alone.
fn fill(f: &mut Frame, r: [usize; 4], how: &str) {
    let mut n = how[1..].split('.').map(|n| n.parse::<usize>().unwrap_or(0));
    let (period, rest) = (n.next().unwrap_or(0).max(1), n.next().unwrap_or(0));
    for y in r[1]..(r[1] + r[3]).min(HEIGHT) {
        for x in r[0]..(r[0] + r[2]).min(WIDTH) {
            let place = match how.as_bytes()[0] {
                b'r' => y,
                b'c' => x,
                _ => rest,
            };
            if place % period == rest || how.len() == 1 {
                f.set(x as i32, y as i32, how != "0");
            }
        }
    }
}

impl Lab {
    pub fn new() -> Self {
        let wf = FastWaveform::default();
        Self {
            white: crate::memory::psram().write(Frame::white()),
            black: crate::memory::psram().write(Frame::white()),
            paused: false,
            tcon: wf.tcon,
            pll: wf.pll,
            rail: wf.rail,
            discharge: wf.discharge,
            warm: 0,
        }
    }

    /// `f|w|k X Y W H HOW`: draw on the shown frame, or mark pixels that
    /// `pulse` drives white or black.
    pub fn draw<'a>(&mut self, frame: &mut Frame, target: &str, words: &mut impl Iterator<Item = &'a str>) {
        let mut r = [0; 4];
        for v in &mut r {
            *v = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        }
        let how = words.next().unwrap_or("1");
        match target {
            "w" => fill(self.white, r, how),
            "k" => fill(self.black, r, how),
            _ => fill(frame, r, how),
        }
    }

    /// Commands follow each other without the interface until `end`.
    pub async fn run(&mut self, display: &mut Display, frame: &mut Frame, first: &str) {
        self.one(display, frame, first).await;
        let mut tick = Ticker::every(Duration::from_hz(30));
        loop {
            tick.next().await;
            if !self.paused
                && let Err(e) = display.show(frame).await
            {
                println!("hand_display error {e:?}");
            }
            let line = match crate::panel::ORDERS.try_receive() {
                Ok(crate::panel::Order::Lab(line)) => line,
                Ok(crate::panel::Order::Clean) => {
                    println!("hand_clean ok={}", display.cleanup(frame).await.is_ok());
                    continue;
                }
                Ok(crate::panel::Order::Motion(slots)) => {
                    display.engine_mut().motion_slots = slots;
                    continue;
                }
                // A list of its own draws here, not the interface.
                Ok(crate::panel::Order::Stride(crate::panel::Strides::Fixed(pulses, _))) => {
                    display.engine_mut().stride = pulses;
                    continue;
                }
                Ok(crate::panel::Order::Stride(_) | crate::panel::Order::Even) => {
                    println!("hand_error not here");
                    continue;
                }
                Ok(crate::panel::Order::Shake(n)) => {
                    println!("hand_shake ok={}", display.fast_clean(frame, n).await.is_ok());
                    continue;
                }
                // The interface's loop knows how.
                Ok(crate::panel::Order::Off) => {
                    _ = crate::panel::ORDERS.try_send(crate::panel::Order::Off);
                    return;
                }
                Err(_) => continue,
            };
            if line.text() == "end" {
                println!("hand_ok");
                return;
            }
            self.one(display, frame, line.text()).await;
        }
    }

    async fn one(&mut self, display: &mut Display, frame: &mut Frame, line: &str) {
        let mut tick = Ticker::every(Duration::from_hz(30));
        let mut words = line.split_whitespace();
        let (command, mut rest) = (words.next(), words.clone());
        match (command, words.next().and_then(|n| n.parse().ok())) {
            (Some(t @ ("f" | "w" | "k")), _) => {
                self.draw(frame, t, &mut rest);
                println!("hand_ok");
            }
            (Some("pulse"), _) => self.pulse(display, &mut rest).await,
            (Some("pause"), n) => {
                self.paused = n == Some(1);
                println!("hand_ok");
            }
            // Slots of 1/30 s; `flip A B N SLOTS`: N times page A, then B.
            (Some("flip"), Some(a)) => {
                let v = |w: Option<&str>| w.and_then(|w| w.parse::<usize>().ok()).unwrap_or(0);
                let (b, n, slots) = (v(words.next()), v(words.next()), v(words.next()));
                tick.reset();
                let (mut stats, start) = (Stats::default(), Instant::now());
                for page in [a, b].iter().cycle().take(2 * n) {
                    load(frame, page % NAMES.len());
                    for _ in 0..slots {
                        tick.next().await;
                        stats.add(display.show(frame).await.ok().flatten());
                    }
                }
                let _ = display.settle(frame).await;
                stats.print((2 * n * slots) as u32, start);
            }
            (Some("move"), Some(scene)) => {
                // `move SCENE FRAMES`: 0 scrolling stripes, 1 inverting page,
                // 2 a new page every frame. Ends on the moving picture.
                let n = words.next().and_then(|n| n.parse().ok()).unwrap_or(30).min(1800);
                let mut stats = Stats::default();
                // Ticks missed by the command before must not be caught up here.
                tick.reset();
                let start = Instant::now();
                for t in 0..n {
                    tick.next().await;
                    match scene {
                        2 => load(frame, t % NAMES.len()),
                        _ => {
                            for (w, v) in frame.words_mut().iter_mut().enumerate() {
                                let y = w * 32 / uc8253::WIDTH;
                                let black = if scene == 0 { (y + 4 * t) % 32 < 16 } else { t % 2 == 0 };
                                *v = if black { 0 } else { u32::MAX };
                            }
                        }
                    }
                    stats.add(display.show(frame).await.ok().flatten());
                }
                stats.print(n as u32, start);
            }
            (Some("set"), _) => {
                let key = rest.next().unwrap_or("");
                let v: u32 = rest.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                match key {
                    "clean_after" => display.engine_mut().clean_after = v,
                    "shakes" => display.engine_mut().clean_shakes = v as u8,
                    "boosts" => display.engine_mut().boosts = v as u8,
                    "refill" => display.engine_mut().deepen_refill = v as u16,
                    "pll" => self.pll = v as u8,
                    "frames" => display.clean_frames = v as u8,
                    "rail" => self.rail = v as u8,
                    "idle" => display.idle_power_off = v as u16,
                    "warm" => self.warm = v,
                    "discharge" => self.discharge = v as u8,
                    "tcon" => self.tcon = v as u8,
                    _ => println!("hand_error unknown setting"),
                }
                println!("hand_ok");
            }
            (Some("reg"), _) => {
                let mut b = [0; 8];
                let n = rest.zip(&mut b).map(|(w, b)| *b = u8::from_str_radix(w, 16).unwrap_or(0)).count();
                let _ = display.wait().await;
                println!("hand_reg ok={}", display.driver().command(b[0], &b[1..n.max(1)]).await.is_ok());
            }
            (Some("show"), Some(n)) if n < NAMES.len() => {
                load(frame, n);
                let _ = display.settle(frame).await;
                println!("hand_shown {n} {}", NAMES[n]);
            }
            (Some("count"), _) => println!("hand_count {}", NAMES.len()),
            (Some("shake"), Some(n)) => {
                println!("hand_shaken ok={}", display.fast_clean(frame, n as u8).await.is_ok())
            }
            _ => println!("hand_error unknown command"),
        }
    }

    /// `N PHASE...`: N refreshes of up to four phases, each written as
    /// frames, VCOM, black, white and hold level: `3.0.1.2.0`. The charge
    /// model does not see them, so the host keeps them balanced or short.
    async fn pulse<'a>(&mut self, display: &mut Display, words: &mut impl Iterator<Item = &'a str>) {
        let n: u32 = words.next().and_then(|n| n.parse().ok()).unwrap_or(0).min(200);
        let mut wf = FastWaveform::dc(self.pll, 0);
        for (phase, word) in wf.phases.iter_mut().zip(words) {
            let mut v = [0; 5];
            for (v, s) in v.iter_mut().zip(word.split('.')) {
                *v = s.parse().unwrap_or(0);
            }
            *phase = Phase { frames: v[0], vcom: v[1] & 3, black: v[2] & 3, white: v[3] & 3, hold: v[4] & 3 };
        }
        (wf.tcon, wf.rail, wf.discharge) = (self.tcon, self.rail, self.discharge);
        let _ = display.wait().await;
        // White is both bits set, black both clear, and hold is old 0, new 1.
        // A frame's bits are 1 for white, so a mark is a 0 bit.
        for w in self.white.words_mut() {
            *w = !*w;
        }
        let mut ok = display.driver().enter_fast(&wf).await.is_ok();
        ok &= display
            .driver()
            .upload(words_as_bytes(self.white.words()), words_as_bytes(self.black.words()), None)
            .await
            .is_ok();
        for w in self.white.words_mut() {
            *w = !*w;
        }
        embassy_time::Timer::after_millis(self.warm.into()).await;
        for _ in 0..n {
            ok &= display.driver().start_refresh().await.is_ok();
            ok &= display.driver().finish_refresh().await.is_ok();
        }
        // The next `show` programs everything again.
        ok &= display.recover().await.is_ok();
        println!("hand_pulse ok={ok}");
    }
}

/// Refreshes and scheduler time per kind of refresh.
#[derive(Default)]
struct Stats {
    shown: [u32; 4],
    sum: [u32; 4],
    worst: [u32; 4],
}

impl Stats {
    fn add(&mut self, update: Option<uc8253::Update>) {
        if let Some(u) = update {
            let k = u.kind as usize;
            self.shown[k] += 1;
            self.sum[k] += u.cpu_us;
            self.worst[k] = self.worst[k].max(u.cpu_us);
        }
    }

    fn print(&self, frames: u32, start: Instant) {
        let ms = start.elapsed().as_millis() as u32;
        let mean = [0, 1, 2, 3].map(|k| self.sum[k] / self.shown[k].max(1));
        println!(
            "hand_moved fps_x100={} drive_deepen_undo_clean={:?} cpu_mean_us={mean:?} cpu_max_us={:?}",
            (frames as u64 * 100_000 / u64::from(ms.max(1))) as u32,
            self.shown,
            self.worst
        );
    }
}

fn load(frame: &mut Frame, n: usize) {
    let bytes = SCREENS[n * 9600..].as_chunks::<4>().0;
    for (w, b) in frame.words_mut().iter_mut().zip(bytes) {
        *w = u32::from_le_bytes(*b);
    }
}

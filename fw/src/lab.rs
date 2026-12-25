//! Panel experiments over the USB serial port: patterns, single waveforms and
//! page sequences, for the measurements in `tools/panel.py`.
use esp_println::println;
use static_cell::ConstStaticCell;
use uc8253::{
    Frame, HEIGHT, WIDTH,
    engine::words_as_bytes,
    lut::{FastWaveform, Phase},
};

/// Lab state: which pixels a `pulse` drives, and whether `show` runs.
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

static WHITE: ConstStaticCell<Frame> = ConstStaticCell::new(Frame::white());
static BLACK: ConstStaticCell<Frame> = ConstStaticCell::new(Frame::white());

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
            white: WHITE.take(),
            black: BLACK.take(),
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

    /// `N PHASE...`: N refreshes of up to four phases, each written as
    /// frames, VCOM, black, white and hold level: `3.0.1.2.0`. The charge
    /// model does not see them, so the host keeps them balanced or short.
    pub async fn pulse<'a, S, D, B, T>(
        &mut self,
        display: &mut uc8253::FastDisplay<'_, S, D, B, T>,
        words: &mut impl Iterator<Item = &'a str>,
    ) where
        S: embedded_hal_async::spi::SpiDevice,
        D: embedded_hal::digital::OutputPin,
        B: embedded_hal::digital::InputPin + embedded_hal_async::digital::Wait,
        T: embedded_hal_async::delay::DelayNs,
    {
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

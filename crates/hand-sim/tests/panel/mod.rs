//! A UC8253 and its panel, as far as this project knows them: what the
//! controller makes of the bytes on its bus, and how much drive every pixel has
//! had, and how dark it is after that. Tests give the real driver these pins.
//!
//! From the manual and docs of the measurements: both RAM planes keep what was
//! written; a write outside the window goes nowhere; after each refresh the
//! two planes change their parts. Supposed: bytes after the end of a window
//! are ignored, and what a register was not told it keeps.
use core::cell::RefCell;
use core::convert::Infallible;
use embedded_hal::digital::{ErrorType as PinErrorType, InputPin, OutputPin};
use embedded_hal_async::{
    delay::DelayNs,
    digital::Wait,
    spi::{ErrorType, Operation, SpiDevice},
};
use std::rc::Rc;
use uc8253::{
    FastWaveform, Kind, Preset,
    lut::{PLL, SRC_VSH, SRC_VSL, VCOM_LOW, pll_hz},
};

pub const W: usize = 240;
pub const H: usize = 320;
const ROW: usize = W / 8;
/// Gate lines of the fast mode, see `driver::GUARD_ROWS`.
const LINES: usize = 480;
/// Drive of black after the factory's refresh, as the engine counts it: 20
/// pulses of 2 frames.
const BLACK: i16 = 40;

/// One piece of work on the bus: chip select is low all the time.
enum Piece {
    Command(u8),
    Data(Vec<u8>),
}

pub struct Glass {
    /// OLD and NEW, as the commands 10h and 13h write them.
    ram: [Vec<u8>; 2],
    /// First and last byte column, first and last line.
    window: [usize; 4],
    partial: bool,
    /// The factory's waveform, not that of the registers.
    factory: bool,
    /// The planes have changed their parts.
    swapped: bool,
    /// VCOM, then for pixels that turn white, hold, hold, and turn black.
    luts: [[u8; 56]; 5],
    command: u8,
    /// Data bytes since the command.
    at: usize,
    /// Where the next byte of a plane goes.
    place: [usize; 2],
    /// Drive of each pixel in frames of the ordinary voltage, black counted up,
    /// since it was white after a factory refresh.
    pub net: Vec<i16>,
    /// Refreshes that swung VCOM while lines were not scanned.
    pub bare_swings: u32,
}

impl Default for Glass {
    fn default() -> Self {
        Self {
            ram: [vec![0; LINES * ROW], vec![0; LINES * ROW]],
            window: [0, ROW - 1, 0, LINES - 1],
            partial: false,
            factory: true,
            swapped: false,
            luts: [[0; 56]; 5],
            command: 0,
            at: 0,
            place: [0; 2],
            net: vec![0; W * H],
            bare_swings: 0,
        }
    }
}

/// The level of one table in every frame, as a number of rails.
fn levels(table: &[u8; 56]) -> Vec<i16> {
    let level = |b: u8| [0, 1, -1, 0][usize::from(b >> 6)];
    let mut out = Vec::new();
    for _ in 0..table[0] {
        for (pair, times) in [(1, table[5]), (3, table[6])] {
            for _ in 0..times {
                for b in &table[pair..pair + 2] {
                    out.extend(std::iter::repeat_n(level(*b), usize::from(b & 63)));
                }
            }
        }
    }
    out
}

impl Glass {
    fn play(&mut self, p: &Piece) {
        match p {
            Piece::Command(c) => self.command(*c),
            Piece::Data(d) => d.iter().for_each(|b| self.data(*b)),
        }
    }

    fn command(&mut self, c: u8) {
        (self.command, self.at) = (c, 0);
        let first = if self.partial { self.window[2] * ROW + self.window[0] } else { 0 };
        match c {
            0x10 => self.place[0] = first,
            0x13 => self.place[1] = first,
            0x12 => self.refresh(),
            0x91 => self.partial = true,
            0x92 => self.partial = false,
            _ => {}
        }
    }

    fn data(&mut self, b: u8) {
        let i = self.at;
        self.at += 1;
        match self.command {
            0x00 if i == 0 => {
                if b & 1 == 0 {
                    (self.partial, self.factory) = (false, true);
                    self.window = [0, ROW - 1, 0, LINES - 1];
                } else {
                    self.factory = b & 0x20 == 0;
                }
            }
            c @ (0x10 | 0x13) => {
                let plane = usize::from(c == 0x13);
                let [left, right, _, last] = if self.partial { self.window } else { [0, ROW - 1, 0, LINES - 1] };
                let at = self.place[plane];
                if at / ROW > last.min(LINES - 1) {
                    return;
                }
                self.ram[plane][at] = b;
                self.place[plane] = if at % ROW >= right { (at / ROW + 1) * ROW + left } else { at + 1 };
            }
            c @ 0x20..=0x24 if i < 56 => self.luts[usize::from(c - 0x20)][i] = b,
            0x90 => {
                let b = usize::from(b);
                let w = &mut self.window;
                match i {
                    0 => w[0] = (b / 8).min(ROW - 1),
                    1 => w[1] = (b / 8).min(ROW - 1),
                    2 => w[2] = (b & 1) << 8 | w[2] & 0xff,
                    3 => w[2] = w[2] & 0x100 | b,
                    4 => w[3] = (b & 1) << 8 | w[3] & 0xff,
                    5 => w[3] = w[3] & 0x100 | b,
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Drive that this refresh gives to pixels that turn white, hold with NEW
    /// 1, hold with OLD 1, and turn black.
    fn doses(&self) -> [i16; 4] {
        let vcom = levels(&self.luts[0]);
        [1, 2, 3, 4].map(|i| {
            let source = levels(&self.luts[i]);
            let n = source.len().max(vcom.len());
            let at = |v: &[i16], k: usize| v.get(k).copied().unwrap_or(0);
            (0..n).map(|k| at(&source, k) - at(&vcom, k)).sum()
        })
    }

    fn refresh(&mut self) {
        if self.factory {
            for (i, n) in self.net.iter_mut().enumerate() {
                *n = if self.ram[1][i / 8] >> (7 - i % 8) & 1 == 0 { BLACK } else { 0 };
            }
            return;
        }
        let [white, new, old, black] = self.doses();
        let [left, right, first, last] = if self.partial { self.window } else { [0, ROW - 1, 0, LINES - 1] };
        if levels(&self.luts[0]).iter().any(|v| *v != 0) && (first > 0 || last < LINES - 1) {
            self.bare_swings += 1;
        }
        for line in first.max(LINES - H)..=last.min(LINES - 1) {
            let y = LINES - 1 - line;
            for x in left..=right.min(ROW - 1) {
                let (mut a, mut b) = (self.ram[0][line * ROW + x], self.ram[1][line * ROW + x]);
                if self.swapped {
                    (a, b) = (b, a);
                }
                for (bits, dose) in [(a & b, white), (!a & b, new), (a & !b, old), (!a & !b, black)] {
                    if bits == 0 || dose == 0 {
                        continue;
                    }
                    for i in 0..8 {
                        if bits >> (7 - i) & 1 != 0 {
                            self.net[y * W + x * 8 + i] += dose;
                        }
                    }
                }
            }
        }
        self.swapped = !self.swapped;
    }

    /// How long BUSY stays low after this command, in µs.
    fn busy_us(&self, command: u8) -> u64 {
        match command {
            0x12 if self.factory => 3_000_000,
            0x12 => (levels(&self.luts[0]).len() as u64 + 2) * 1_000_000 / 160,
            0x04 => 40_000,
            0x02 => 10_000,
            _ => 0,
        }
    }
}

/// The bus with a panel at its end, and the time, which only passes while
/// something is sent or waited for.
#[derive(Default)]
pub struct Bus {
    pub glass: Glass,
    pub us: u64,
    dc: bool,
    busy_until: u64,
    fell: bool,
}

#[derive(Clone, Default)]
pub struct Wire(pub Rc<RefCell<Bus>>);

impl ErrorType for Wire {
    type Error = Infallible;
}
impl PinErrorType for Wire {
    type Error = Infallible;
}

impl SpiDevice for Wire {
    async fn transaction(&mut self, ops: &mut [Operation<'_, u8>]) -> Result<(), Infallible> {
        let b = &mut *self.0.borrow_mut();
        for op in ops {
            match op {
                Operation::Write(w) => {
                    // 20 MHz, and some µs for each piece of work.
                    b.us += 6 + w.len() as u64 * 8 / 20;
                    let piece = if b.dc { Piece::Data(w.to_vec()) } else { Piece::Command(w[0]) };
                    b.glass.play(&piece);
                    if let Piece::Command(c) = piece {
                        let us = b.glass.busy_us(c);
                        if us > 0 {
                            (b.busy_until, b.fell) = (b.us + us, true);
                        }
                    }
                }
                // The temperature: 25 °C.
                Operation::Read(buf) => buf.fill(25),
                _ => {}
            }
        }
        Ok(())
    }
}

pub struct Dc(pub Wire);
impl PinErrorType for Dc {
    type Error = Infallible;
}
impl OutputPin for Dc {
    fn set_low(&mut self) -> Result<(), Infallible> {
        self.0.0.borrow_mut().dc = false;
        Ok(())
    }
    fn set_high(&mut self) -> Result<(), Infallible> {
        self.0.0.borrow_mut().dc = true;
        Ok(())
    }
}

impl InputPin for Wire {
    fn is_high(&mut self) -> Result<bool, Infallible> {
        self.is_low().map(|l| !l)
    }
    fn is_low(&mut self) -> Result<bool, Infallible> {
        let b = self.0.borrow();
        Ok(b.us < b.busy_until)
    }
}

impl Wait for Wire {
    async fn wait_for_high(&mut self) -> Result<(), Infallible> {
        let b = &mut *self.0.borrow_mut();
        b.us = b.us.max(b.busy_until);
        Ok(())
    }
    async fn wait_for_low(&mut self) -> Result<(), Infallible> {
        Ok(())
    }
    async fn wait_for_rising_edge(&mut self) -> Result<(), Infallible> {
        self.wait_for_high().await
    }
    async fn wait_for_falling_edge(&mut self) -> Result<(), Infallible> {
        self.0.borrow_mut().fell = false;
        core::future::poll_fn(|_| {
            if self.0.borrow().fell { core::task::Poll::Ready(Ok(())) } else { core::task::Poll::Pending }
        })
        .await
    }
    async fn wait_for_any_edge(&mut self) -> Result<(), Infallible> {
        Ok(())
    }
}

pub struct Pause(pub Wire);
impl DelayNs for Pause {
    async fn delay_ns(&mut self, ns: u32) {
        self.0.0.borrow_mut().us += u64::from(ns.div_ceil(1000));
    }
}

/// How dark a pixel is, from 0 for white to 1. The numbers are those of
/// `crates/uc8253/examples/legibility.rs`, which says where they come from.
/// The unit confirmed one thing that follows from them: black that was white
/// for one picture is grey afterwards, though it has all its charge again. The
/// line under the title had 0.72 of its darkness after a menu had slid over it
/// once, and 0.5 after four times; the model says 0.63 and 0.56.
#[derive(Clone, Copy, Debug)]
pub struct Tone {
    pub dark: f32,
    /// Black drive since the last white one, in ms at 10 V.
    pushed: f32,
    net: i16,
}

/// Black as a new page leaves it, with all its boosts.
const FULL: f32 = 0.82;
/// Paler than this it is seen beside black that is whole.
pub const PALE: f32 = 0.70;

impl Tone {
    /// A pixel at rest that has had so much drive.
    pub fn settled(net: i16) -> Self {
        Self { dark: if net > 0 { FULL } else { 0.0 }, pushed: 0.0, net }
    }

    /// After a refresh, with the drive that the pixel has had by now.
    pub fn follow(&mut self, kind: Kind, stride: u8, net: i16) {
        let (p, given) = (Preset::FPS30, net - std::mem::replace(&mut self.net, net));
        if given == 0 {
            return;
        }
        let one = p.boost_units * p.pulse;
        let wave = match kind {
            Kind::Drive => FastWaveform::dc(PLL, p.pulse),
            Kind::Undo => FastWaveform::undo(PLL, p.pulse, one - p.pulse),
            Kind::Deepen => {
                let (boost, close) = p.deepen_frames(p.pulse);
                FastWaveform::deepen(PLL, boost, close)
            }
            Kind::Stride => FastWaveform::stride(PLL, stride * p.pulse - one, one),
            Kind::Clean => return *self = Self::settled(net),
        };
        let ms = 1000.0 / pll_hz(PLL) as f32;
        let mut sum = 0;
        for phase in wave.phases {
            let source = match if given < 0 { phase.white } else { phase.black } {
                SRC_VSH => 1,
                SRC_VSL => -1,
                _ => 0,
            };
            let volts = source + i16::from(phase.vcom == VCOM_LOW);
            for _ in 0..phase.frames {
                sum += volts;
                if volts > 0 {
                    let push = f32::from(volts) * ms;
                    self.pushed += push;
                    self.dark = 1.0 - (1.0 - self.dark) * (-0.0072 * push * (1.0 - (-self.pushed / 25.0).exp())).exp();
                } else if volts < 0 {
                    (self.pushed, self.dark) = (0.0, self.dark * (-0.0125 * ms).exp());
                }
            }
        }
        assert_eq!(sum, given, "{kind:?}");
        if given > 0 {
            self.dark *= 0.94;
        }
    }
}

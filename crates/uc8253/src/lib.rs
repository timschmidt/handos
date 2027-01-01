//! Async UC8253 e-paper driver for the GDEQ031T10 panel of the LilyGO
//! T-Deck Pro, with a continuous 30 FPS update mode.
//!
//! * [`Uc8253`] is the controller driver, generic over the
//!   `embedded-hal-async` SPI, GPIO and delay traits, so it runs on any
//!   embassy HAL.
//! * [`FastDisplay`] adds the drive scheduler in [`engine`]: every call to
//!   [`FastDisplay::show`] issues one short refresh (two 160 Hz frames at
//!   30 FPS) that moves every changed pixel one step toward its target, so
//!   animation runs at the full frame rate while pixels reach full contrast
//!   over the following frames. Images are 1-bit [`Frame`]s or 4-level
//!   [`GrayFrame`]s.
//! * Drive is exactly DC balanced for any content; once nothing changes,
//!   black is deepened with boosted pulses, without flashing.
//!
//! See `README.md` for examples.
#![no_std]
#![deny(missing_docs)]

// The README's examples compile as doctests (`--features graphics`).
#[cfg(all(doctest, feature = "graphics"))]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

pub mod driver;
pub mod engine;
pub mod frame;
pub mod lut;
#[cfg(feature = "selftest")]
pub mod selftest;

pub use driver::{Error, Mode, Rows, Uc8253};
pub use engine::{Engine, Kind, Ladder};
pub use frame::{FRAME_BYTES, Frame, GrayFrame, HEIGHT, Image, ROW_BYTES, Rotation, WIDTH};
pub use lut::FastWaveform;

use embedded_hal::digital::{InputPin, OutputPin};
use embedded_hal_async::{delay::DelayNs, digital::Wait, spi::SpiDevice};
use engine::{Plane, words_as_bytes};
use frame::PAIR_WORDS;
use frame::PAIRS;

/// Frame-rate preset: pulse length and ladder for one frame budget.
///
/// A refresh takes `(pulse + 2)` frames of the 160 Hz controller clock plus
/// the upload, so the pulse sets the highest sustainable frame rate. The
/// ladders and boosts were measured on the T-Deck Pro at 20–30 °C for 30 FPS;
/// 20 and 15 FPS give about the same drive but were not measured since the
/// change to 10 V rails, and neither were the gray levels.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Preset {
    /// Frames per pulse.
    pub pulse: u8,
    /// Charge rungs, in pulses.
    pub ladder: Ladder,
    /// Boosted refreshes given to settled black (0 = no deepening).
    pub boosts: u8,
    /// Drive of one boost in pulses; see [`Preset::deepen_frames`].
    pub boost_units: u8,
    /// Frame slots that earn one deepening refresh
    /// ([`Engine::deepen_refill`]); the presets use one per second.
    pub deepen_refill: u16,
}

impl Preset {
    /// 30 FPS: 2-frame pulses (25 ms refresh).
    pub const FPS30: Preset = Preset {
        pulse: 2,
        ladder: Ladder { light: 5, dark: 9, black: 20, light_tilt: 60, dark_tilt: 110 },
        boosts: 8,
        boost_units: 4,
        deepen_refill: 30,
    };
    /// 20 FPS: 5-frame pulses (44 ms refresh).
    pub const FPS20: Preset = Preset {
        pulse: 5,
        ladder: Ladder { light: 2, dark: 5, black: 12, light_tilt: 60, dark_tilt: 110 },
        boosts: 5,
        boost_units: 2,
        deepen_refill: 20,
    };
    /// 15 FPS: 7-frame pulses (56 ms refresh).
    pub const FPS15: Preset = Preset {
        pulse: 7,
        ladder: Ladder { light: 1, dark: 3, black: 8, light_tilt: 60, dark_tilt: 110 },
        boosts: 4,
        boost_units: 2,
        deepen_refill: 15,
    };

    /// Nominal refresh time in µs (without the upload).
    pub const fn refresh_us(&self) -> u32 {
        (self.pulse as u32 + 2) * 1_000_000 / lut::pll_hz(lut::PLL)
    }

    /// Deepening waveform shape for a pulse of `pulse` frames: `(boost,
    /// close)` frames with `2 * boost + close == boost_units * pulse`, as
    /// many boosted frames as possible and at least one closing frame. For
    /// 30 FPS (2-frame pulses, 4 units): 3 + 2 frames, a 44 ms refresh.
    pub const fn deepen_frames(&self, pulse: u8) -> (u8, u8) {
        let dose = self.boost_units as u16 * pulse as u16;
        let boost = (dose - 1) / 2;
        (boost as u8, (dose - 2 * boost) as u8)
    }
}

/// Pulse-length multiplier for the panel temperature, from the factory
/// (OTP) waveform's black-drive frame counts (136/88/62/48/49 frames for
/// ≤5/≤10/≤15/≤20/≤80 °C): returns `(numerator, denominator)`.
pub const fn temperature_scale(celsius: i8) -> (u8, u8) {
    match celsius {
        i8::MIN..=5 => (14, 5),
        6..=10 => (9, 5),
        11..=15 => (5, 4),
        _ => (1, 1),
    }
}

/// What one [`FastDisplay::show`] call did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Update {
    /// Normal drive or deepening.
    pub kind: Kind,
    /// Row pairs driven (Drive) or boosted (Deepen).
    pub pairs: u32,
    /// Row pairs whose codes were re-sent.
    pub rewritten: u16,
    /// Scanned rows (inclusive).
    pub rows: (u16, u16),
    /// Scanned byte columns (inclusive).
    pub cols: (u8, u8),
    /// CPU time spent on this refresh, µs: planning + encoding +
    /// accounting (0 without a [`clock`](FastDisplay::clock)).
    pub cpu_us: u32,
    /// Of `cpu_us`: encoding the re-sent pairs.
    pub encode_us: u32,
    /// Of `cpu_us`: accounting the refresh (stepping the charges).
    pub commit_us: u32,
}

const CHUNK_PAIRS: usize = 4;

/// An all-white image that takes no memory.
struct White;

impl Image for White {
    fn levels(&self, _: usize) -> (u32, u32) {
        (u32::MAX, u32::MAX)
    }
    fn changes(&self) -> frame::PairSet {
        frame::PairSet::EMPTY
    }
    fn clear_changes(&mut self) {}
    fn mark_all_changed(&mut self) {}
    fn has_gray(&self) -> bool {
        false
    }
    fn planes(&self) -> (&[u32; frame::WORDS], &[u32; frame::WORDS]) {
        static PLANE: [u32; frame::WORDS] = [u32::MAX; frame::WORDS];
        (&PLANE, &PLANE)
    }
    fn mono_byte(&self, _: usize) -> u8 {
        0xff
    }
}

/// The display: controller plus drive scheduler.
pub struct FastDisplay<'e, SPI, DC, BUSY, D> {
    driver: Uc8253<SPI, DC, BUSY, D>,
    engine: &'e mut Engine,
    preset: Preset,
    pulse: u8,
    in_flight: bool,
    idle: u16,
    buf: [u32; CHUNK_PAIRS * PAIR_WORDS],
    /// Power the analog circuits down after this many consecutive
    /// [`show`](Self::show) calls with nothing to do (0 = never). The next
    /// refresh powers up again automatically: PON alone, about 40 ms on
    /// that frame, since registers, LUTs and RAM are kept.
    pub idle_power_off: u16,
    /// Read the controller's temperature sensor at every factory refresh and
    /// lengthen the pulses at low temperature ([`temperature_scale`]).
    /// Needs an `SpiDevice` that implements 3-wire reads.
    pub temperature_compensation: bool,
    /// Last temperature read, °C.
    pub temperature: Option<i8>,
    /// Number of controller recoveries after BUSY timeouts.
    pub recoveries: u32,
    /// Normal-drive waveform override (`None`: [`FastWaveform::dc`] with the
    /// current pulse). Must give black/white-driven pixels exactly one pulse.
    pub drive_waveform: Option<FastWaveform>,
    /// Deepening waveform override (`None`: [`FastWaveform::deepen`] shaped
    /// by [`Preset::deepen_frames`]). Only black-driven pixels may receive
    /// net drive, and exactly [`Engine::boost_units`] pulses of it.
    pub deepen_waveform: Option<FastWaveform>,
    /// Frames of each half of a clean shake, for [`fast_clean`](Self::fast_clean)
    /// and the engine's automatic clean ([`Engine::clean_after`]).
    pub clean_frames: u8,
    /// Clean waveform override, for experiments (`None`:
    /// [`FastWaveform::shake`] with [`clean_frames`](Self::clean_frames)).
    /// It must be exactly DC balanced for white-driven pixels and give
    /// black-driven pixels none.
    pub clean_waveform: Option<FastWaveform>,
    /// Optional microsecond clock; when set, [`Update::cpu_us`] reports the
    /// planning time of each refresh (planning, encoding and accounting,
    /// without bus transfers or waiting).
    pub clock: Option<fn() -> u64>,
}

impl<'e, SPI, DC, BUSY, D> FastDisplay<'e, SPI, DC, BUSY, D>
where
    SPI: SpiDevice,
    DC: OutputPin,
    BUSY: InputPin + Wait,
    D: DelayNs,
{
    /// Create a display. Nothing is sent until the first
    /// [`full_refresh`](Self::full_refresh) or [`cleanup`](Self::cleanup),
    /// which should come first: the engine assumes a white panel until then.
    pub fn new(driver: Uc8253<SPI, DC, BUSY, D>, engine: &'e mut Engine, preset: Preset) -> Self {
        engine.boosts = preset.boosts;
        engine.boost_units = preset.boost_units;
        engine.deepen_refill = preset.deepen_refill;
        Self {
            driver,
            engine,
            preset,
            pulse: preset.pulse,
            in_flight: false,
            idle: 0,
            buf: [0; CHUNK_PAIRS * PAIR_WORDS],
            idle_power_off: 30,
            temperature_compensation: false,
            temperature: None,
            recoveries: 0,
            deepen_waveform: None,
            drive_waveform: None,
            clean_frames: 4,
            clean_waveform: None,
            clock: None,
        }
    }

    /// Low-level driver access.
    pub fn driver(&mut self) -> &mut Uc8253<SPI, DC, BUSY, D> {
        &mut self.driver
    }

    /// Drive scheduler access.
    pub fn engine(&self) -> &Engine {
        self.engine
    }

    /// Mutable drive scheduler access (for example to change
    /// [`Engine::boosts`]).
    pub fn engine_mut(&mut self) -> &mut Engine {
        self.engine
    }

    /// Current preset.
    pub fn preset(&self) -> Preset {
        self.preset
    }

    /// Pulse length in use (the preset's, scaled for temperature).
    pub fn pulse(&self) -> u8 {
        self.pulse
    }

    /// Normal-drive waveform in use.
    pub fn waveform(&self) -> FastWaveform {
        self.drive_waveform.unwrap_or(FastWaveform::dc(lut::PLL, self.pulse))
    }

    fn boost_waveform(&self) -> FastWaveform {
        let (boost, close) = self.preset.deepen_frames(self.pulse);
        self.deepen_waveform.unwrap_or(FastWaveform::deepen(lut::PLL, boost, close))
    }

    fn clean_wf(&self) -> FastWaveform {
        self.clean_waveform.unwrap_or(FastWaveform::shake(lut::PLL, self.clean_frames))
    }

    fn undo_waveform(&self) -> FastWaveform {
        let units = self.preset.boost_units.max(1);
        FastWaveform::undo(lut::PLL, self.pulse, (units - 1) * self.pulse)
    }

    /// How long a refresh with [`Engine::stride`] takes, in µs, without the
    /// upload.
    pub fn stride_us(&self) -> u32 {
        self.stride_waveform().nominal_refresh_us()
    }

    /// Black takes [`Engine::stride`] pulses, white one boost's drive.
    fn stride_waveform(&self) -> FastWaveform {
        let units = self.preset.boost_units.max(1);
        let extra = self.engine.stride.unwrap_or(units).saturating_sub(units);
        FastWaveform::stride(lut::PLL, extra.saturating_mul(self.pulse), units * self.pulse)
    }

    /// As long as the temperature of the panel wants it.
    async fn choose_pulse(&mut self) {
        if self.temperature_compensation
            && let Ok(t) = self.driver.temperature().await
        {
            self.temperature = Some(t);
            let (n, d) = temperature_scale(t);
            let p = (u16::from(self.preset.pulse) * u16::from(n)).div_ceil(u16::from(d));
            self.pulse = p.min(63) as u8;
        }
    }

    /// Show `image` with the factory (OTP) waveform: exact, ~3 s, flashes.
    /// Gray levels show as white (2) and black (1) and are then driven to
    /// their fast-mode levels. Resets the drive model; with
    /// [`temperature_compensation`](Self::temperature_compensation) the
    /// pulse length is re-chosen here.
    pub async fn full_refresh(&mut self, image: &mut impl Image) -> Result<(), Error<SPI::Error>> {
        self.wait().await?;
        self.choose_pulse().await;
        self.driver.full_refresh(image).await?;
        self.engine.sync(image);
        self.driver.enter_fast(&self.waveform()).await
    }

    /// Instead of a [`full_refresh`](Self::full_refresh): the panel still
    /// shows `image` from an earlier run, whose engine had told this charge
    /// ([`Engine::stands`]). Ready after a tenth of a second, and nothing
    /// flashes. Returns false if that cannot be; then a factory refresh has
    /// to come.
    pub async fn take_up(&mut self, image: &mut impl Image, charge: u8) -> Result<bool, Error<SPI::Error>> {
        self.wait().await?;
        self.choose_pulse().await;
        if !self.engine.take_up(image, charge) {
            return Ok(false);
        }
        self.driver.enter_fast(&self.waveform()).await?;
        Ok(true)
    }

    /// Remove all ghosting: factory refresh to white, then draw `image` in
    /// fast mode until it has settled (~4 s in total).
    pub async fn cleanup(&mut self, image: &mut impl Image) -> Result<(), Error<SPI::Error>> {
        self.full_refresh(&mut White).await?;
        image.mark_all_changed();
        while !self.engine.settled() || image.has_changes() {
            self.show(image).await?;
        }
        self.wait().await
    }

    /// Switch to another preset. Needs a factory refresh (the charge units
    /// change), which shows `image`.
    pub async fn set_preset(&mut self, preset: Preset, image: &mut impl Image) -> Result<(), Error<SPI::Error>> {
        self.wait().await?;
        // Before anything changes: pulses of one preset on the ladder of
        // another would drive the pixels too long.
        if !preset.ladder.runs() {
            return Err(Error::Lut(lut::LutError::Frames));
        }
        self.preset = preset;
        self.pulse = preset.pulse;
        self.engine.boosts = preset.boosts;
        self.engine.boost_units = preset.boost_units;
        self.engine.deepen_refill = preset.deepen_refill;
        self.driver.full_refresh(&White).await?;
        self.engine.sync(&mut White);
        if !self.engine.set_ladder(preset.ladder) {
            return Err(Error::Lut(lut::LutError::Frames));
        }
        self.full_refresh(image).await
    }

    /// Wait for the refresh in flight, if any.
    pub async fn wait(&mut self) -> Result<(), Error<SPI::Error>> {
        if self.in_flight {
            self.in_flight = false;
            self.driver.finish_refresh().await?;
        }
        Ok(())
    }

    /// Reset the controller after a BUSY timeout and resynchronise: soft
    /// reset, fast mode again, every row's codes re-sent on the next
    /// refresh. Pixels pulsed by the refresh that hung may be off by one
    /// pulse.
    pub async fn recover(&mut self) -> Result<(), Error<SPI::Error>> {
        self.in_flight = false;
        self.recoveries += 1;
        self.driver.soft_reset().await?;
        self.driver.enter_fast(&self.waveform()).await?;
        self.engine.ram_lost();
        Ok(())
    }

    /// Show `image`: plan one refresh, wait for the previous one, upload the
    /// changed codes and start it, then account it while the panel works.
    /// Returns `None` (and does no work) if nothing needs to change.
    pub async fn show(&mut self, image: &mut impl Image) -> Result<Option<Update>, Error<SPI::Error>> {
        let t0 = self.now();
        let mut planned = image.begin_on(self.engine);
        let mut cpu = self.now() - t0;
        if planned.is_some() && self.driver.mode() == Mode::Off {
            // Wake up: PON if the controller kept its fast-mode setup,
            // otherwise program it again and re-send every row.
            self.wait().await?;
            if !self.driver.resume().await? {
                self.driver.enter_fast(&self.waveform()).await?;
                self.engine.ram_lost();
                let t = self.now();
                planned = image.begin_on(self.engine);
                cpu += self.now() - t;
            }
        }
        let Some(r) = planned else {
            let stale = self.engine.take_idle_rewrite();
            if !stale.is_empty() && self.driver.mode() != Mode::Off {
                self.wait().await?;
                self.upload(image, &stale).await?;
            }
            self.idle = self.idle.saturating_add(1);
            if self.idle_power_off != 0 && self.idle == self.idle_power_off {
                self.wait().await?;
                if matches!(self.driver.mode(), Mode::Fast(_)) {
                    self.driver.power_off().await?;
                }
            }
            return Ok(None);
        };
        self.idle = 0;
        match self.wait().await {
            Err(Error::BusyTimeout) => self.recover().await?,
            r => r?,
        }
        let wf = match r.kind {
            Kind::Drive => self.waveform(),
            Kind::Deepen => self.boost_waveform(),
            Kind::Undo => self.undo_waveform(),
            Kind::Clean => self.clean_wf(),
            Kind::Stride => self.stride_waveform(),
        };
        match self.driver.mode() {
            Mode::Fast(current) if current == wf => {}
            Mode::Fast(_) => self.driver.load_luts(&wf).await?,
            Mode::Off => self.driver.enter_fast(&wf).await?,
        }
        let (rewritten, encode_us) = self.upload(image, &r.rewrite).await?;
        self.driver.set_scan_window(Rows { first: r.first_row, last: r.last_row }, r.first_col, r.last_col).await?;
        let started = self.driver.start_refresh().await;
        self.in_flight = started.is_ok();
        // Half of the pixels were accounted while their codes were written,
        // so this one belongs to them, whether it ran or not.
        let t1 = self.now();
        let pairs = image.commit_on(self.engine);
        if started.is_err() {
            // What the controller holds now, only it knows.
            self.recover().await?;
            started?;
        }
        let commit_us = self.now() - t1;
        Ok(Some(Update {
            kind: r.kind,
            pairs,
            rewritten,
            rows: (r.first_row, r.last_row),
            cols: (r.first_col, r.last_col),
            cpu_us: (cpu + encode_us + commit_us) as u32,
            encode_us: encode_us as u32,
            commit_us: commit_us as u32,
        }))
    }

    fn now(&self) -> u64 {
        self.clock.map_or(0, |c| c())
    }

    async fn upload(&mut self, image: &impl Image, set: &frame::PairSet) -> Result<(u16, u64), Error<SPI::Error>> {
        let mut rewritten = 0;
        let mut cpu = 0;
        let mut p = 0;
        while p < PAIRS {
            if !set.contains(p) {
                p += 1;
                continue;
            }
            let start = p;
            while p < PAIRS && set.contains(p) {
                p += 1;
            }
            rewritten += (p - start) as u16;
            let rows = Rows { first: 2 * start as u16, last: 2 * p as u16 - 1 };
            self.driver.set_window(rows, 0, ROW_BYTES as u8 - 1).await?;
            // RAM holds the panel upside down: send the run bottom row
            // first (see driver::GUARD_ROWS).
            for (cmd, plane) in [(0x10, Plane::Old), (0x13, Plane::New)] {
                self.driver.begin_data(cmd).await?;
                let mut q = p;
                while q > start {
                    let n = (q - start).min(CHUNK_PAIRS);
                    q -= n;
                    let out = &mut self.buf[..n * PAIR_WORDS];
                    let t = self.clock.map_or(0, |c| c());
                    image.encode_on(self.engine, plane, q, out);
                    cpu += self.clock.map_or(0, |c| c()) - t;
                    self.driver.data(words_as_bytes(out)).await?;
                }
            }
        }
        Ok((rewritten, cpu))
    }

    /// Show `image` with every level reached from white: pixels that must
    /// get lighter are first driven to white, then everything climbs to its
    /// level. Slower than [`show`](Self::show) (up to two full transitions,
    /// ≈1.5 s at 30 FPS) but gray levels then look the same whatever was on
    /// the panel before; use it when a new gray image replaces different
    /// content. `scratch` is any gray frame the caller can spare. Returns
    /// once the image is settled (deepening continues with later
    /// [`show`](Self::show) calls).
    pub async fn show_exact(
        &mut self,
        image: &mut impl Image,
        scratch: &mut GrayFrame,
    ) -> Result<(), Error<SPI::Error>> {
        // Pending changes must be planned against the old content first.
        image.mark_all_changed();
        self.engine.via_white(image, scratch);
        self.settle(scratch).await?;
        image.mark_all_changed();
        self.settle(image).await
    }

    /// Erase motion ghosts from white without a factory refresh: settle
    /// `image`, then `shakes` full-panel refreshes in which every settled
    /// white pixel gets a balanced shake of twice
    /// [`clean_frames`](Self::clean_frames) frames ([`FastWaveform::shake`]:
    /// +10 V, −10 V, +10 V; black and gray hold). Eight
    /// shakes of an already clean page leave white about 4 % of the
    /// black-to-white span whiter. White briefly dims during each 63 ms
    /// refresh, a mild flicker rather than the factory flash. Sustained partial motion (for
    /// example smooth scrolling) leaves pixels that last reversed from black
    /// visibly gray even though their drive is balanced; 4 to 8 shakes
    /// (0.3 to 0.6 s) make white uniform again. The engine does this by
    /// itself once the image settles after sustained motion
    /// ([`Engine::clean_after`]); call it to clean at a moment of your
    /// choosing. [`cleanup`](Self::cleanup) remains the exact reset.
    pub async fn fast_clean(&mut self, image: &mut impl Image, shakes: u8) -> Result<(), Error<SPI::Error>> {
        self.settle(image).await?;
        if shakes == 0 {
            return Ok(());
        }
        let r = self.engine.begin_clean();
        let wf = self.clean_wf();
        match self.driver.mode() {
            Mode::Fast(current) if current == wf => {}
            Mode::Fast(_) => self.driver.load_luts(&wf).await?,
            Mode::Off => self.driver.enter_fast(&wf).await?,
        }
        let result = async {
            self.upload(image, &r.rewrite).await?;
            self.driver.set_scan_window(Rows { first: r.first_row, last: r.last_row }, r.first_col, r.last_col).await?;
            for _ in 0..shakes {
                self.driver.start_refresh().await?;
                self.driver.finish_refresh().await?;
            }
            Ok(())
        }
        .await;
        // The RAM now holds clean codes, whatever happened.
        image.commit_on(self.engine);
        self.engine.ram_lost();
        result
    }

    /// Keep refreshing until every pixel has reached its target (normal
    /// drive only; deepening continues with later [`show`](Self::show)
    /// calls).
    pub async fn settle(&mut self, image: &mut impl Image) -> Result<(), Error<SPI::Error>> {
        while !self.engine.settled() || image.has_changes() {
            self.show(image).await?;
        }
        self.wait().await
    }

    /// Finish the drive, deepen, and power the analog circuits down. The
    /// image persists; the next [`show`](Self::show) with a change wakes
    /// the panel.
    pub async fn sleep(&mut self, image: &mut impl Image) -> Result<(), Error<SPI::Error>> {
        while self.show(image).await?.is_some() {}
        self.wait().await?;
        if matches!(self.driver.mode(), Mode::Fast(_)) {
            self.driver.power_off().await?;
        }
        Ok(())
    }
}

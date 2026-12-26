//! Async controller driver over `embedded-hal-async`.
//!
//! Works with any embassy HAL: the SPI device owns chip select, the DC pin is
//! a plain output, BUSY_N is awaited through the async `Wait` trait, and all
//! delays go through `DelayNs`.

use core::pin::pin;
use core::task::Poll;

use embassy_futures::poll_once;
use embassy_futures::select::{Either, select};
use embedded_hal::digital::{InputPin, OutputPin};
use embedded_hal_async::{delay::DelayNs, digital::Wait, spi::SpiDevice};

use crate::frame::Image;
use crate::frame::{FRAME_BYTES, HEIGHT, ROW_BYTES};
use crate::lut::{FastWaveform, LutError, LutSet};

/// Driver error.
#[derive(Debug, Eq, PartialEq)]
pub enum Error<E> {
    /// SPI transfer failed.
    Spi(E),
    /// A GPIO operation failed.
    Pin,
    /// BUSY_N did not return high in time.
    BusyTimeout,
    /// A display refresh did not start (BUSY_N never asserted).
    RefreshNotStarted,
    /// Invalid waveform parameters.
    Lut(LutError),
    /// Operation requires fast mode (call `enter_fast` first).
    NotInFastMode,
    /// Plane slices have the wrong length.
    BadPlane,
}

/// Controller mode as far as the driver knows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    /// Analog power off; registers unknown or OTP.
    Off,
    /// Register LUT fast mode with analog power on.
    Fast(FastWaveform),
}

/// Inclusive row range for windowed uploads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rows {
    /// First row.
    pub first: u16,
    /// Last row (inclusive).
    pub last: u16,
}

impl Rows {
    /// Full panel.
    pub const ALL: Rows = Rows { first: 0, last: HEIGHT as u16 - 1 };

    /// Clamp and make the range at least two rows tall (the controller
    /// requires the window end to exceed its start).
    pub fn normalized(self) -> Rows {
        let last = self.last.min(HEIGHT as u16 - 1);
        let first = self.first.min(last);
        if first == last {
            if last + 1 < HEIGHT as u16 { Rows { first, last: last + 1 } } else { Rows { first: first - 1, last } }
        } else {
            Rows { first, last }
        }
    }
}

/// Unconnected gate lines scanned after the panel's last row in fast mode.
///
/// A VCOM step (the boosted deepening refresh) disturbs the rows the gate
/// scan reaches last in each frame: in a 320-line scan, white in the last
/// ≈50 rows darkens by up to 5 camera codes per boost. Fast mode therefore
/// scans bottom-up (PSR.UD=0) over `HEIGHT + GUARD_ROWS` lines, so the
/// disturbed lines are gate outputs the panel does not use. Panel row `y`
/// lives in RAM row `SCAN_ROWS - 1 - y`; the controller supports 480 gates.
pub const GUARD_ROWS: u16 = 160;
/// Gate lines per frame in fast mode.
pub const SCAN_ROWS: u16 = HEIGHT as u16 + GUARD_ROWS;

/// BUSY deadline for a factory (OTP) refresh.
const FULL_REFRESH_TIMEOUT_US: u32 = 10_000_000;
/// BUSY deadline for power on/off and reset.
const POWER_TIMEOUT_US: u32 = 500_000;

/// The UC8253 controller.
pub struct Uc8253<SPI, DC, BUSY, D> {
    spi: SPI,
    dc: DC,
    busy: BUSY,
    delay: D,
    mode: Mode,
    partial: bool,
    /// Fast-mode settings kept through [`power_off`](Self::power_off).
    parked: Option<FastWaveform>,
}

impl<SPI, DC, BUSY, D> Uc8253<SPI, DC, BUSY, D>
where
    SPI: SpiDevice,
    DC: OutputPin,
    BUSY: InputPin + Wait,
    D: DelayNs,
{
    /// Wrap the bus and pins. Does not touch the hardware.
    pub fn new(spi: SPI, dc: DC, busy: BUSY, delay: D) -> Self {
        Self { spi, dc, busy, delay, mode: Mode::Off, partial: false, parked: None }
    }

    /// Current mode.
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The SPI device, for example to change its clock.
    pub fn spi_mut(&mut self) -> &mut SPI {
        &mut self.spi
    }

    /// Release the bus and pins.
    pub fn release(self) -> (SPI, DC, BUSY, D) {
        (self.spi, self.dc, self.busy, self.delay)
    }

    /// Send one command with optional data.
    pub async fn command(&mut self, command: u8, data: &[u8]) -> Result<(), Error<SPI::Error>> {
        self.dc.set_low().map_err(|_| Error::Pin)?;
        self.spi.write(&[command]).await.map_err(Error::Spi)?;
        if !data.is_empty() {
            self.dc.set_high().map_err(|_| Error::Pin)?;
            self.spi.write(data).await.map_err(Error::Spi)?;
        }
        Ok(())
    }

    /// Send `command` and read `buf.len()` data bytes back.
    ///
    /// The controller answers on its bidirectional SDA line, so the
    /// `SpiDevice` must implement `read` as a 3-wire (half-duplex) read of the
    /// data line, at a clock the controller supports for reads (the bench
    /// firmware uses 1 MHz). On a write-only bus the result is meaningless.
    pub async fn read(&mut self, command: u8, buf: &mut [u8]) -> Result<(), Error<SPI::Error>> {
        self.dc.set_low().map_err(|_| Error::Pin)?;
        self.spi.write(&[command]).await.map_err(Error::Spi)?;
        self.dc.set_high().map_err(|_| Error::Pin)?;
        self.spi.read(buf).await.map_err(Error::Spi)
    }

    /// Read the controller's internal temperature sensor (TSC, R40h), in °C.
    ///
    /// Must not be called while a refresh is running.
    pub async fn temperature(&mut self) -> Result<i8, Error<SPI::Error>> {
        self.wait_idle(POWER_TIMEOUT_US).await?;
        let mut buf = [0u8; 2];
        self.read(0x40, &mut buf).await?;
        Ok(buf[0] as i8)
    }

    /// True while the controller is busy.
    pub fn is_busy(&mut self) -> Result<bool, Error<SPI::Error>> {
        self.busy.is_low().map_err(|_| Error::Pin)
    }

    /// Wait for BUSY_N high, bounded by `timeout_us`.
    pub async fn wait_idle(&mut self, timeout_us: u32) -> Result<(), Error<SPI::Error>> {
        if !self.is_busy()? {
            return Ok(());
        }
        match select(self.busy.wait_for_high(), self.delay.delay_us(timeout_us)).await {
            Either::First(r) => r.map_err(|_| Error::Pin),
            Either::Second(()) => {
                if self.is_busy()? {
                    Err(Error::BusyTimeout)
                } else {
                    Ok(())
                }
            }
        }
    }

    /// Refresh (R12h), and see that it starts. The pin is watched from
    /// before the command: where both cores can stand still for tens of ms,
    /// while the flash erases, a short refresh may be over before anybody
    /// looks at the level, and would count as one that never ran.
    async fn refresh(&mut self) -> Result<(), Error<SPI::Error>> {
        self.dc.set_low().map_err(|_| Error::Pin)?;
        {
            let mut started = pin!(self.busy.wait_for_falling_edge());
            // Only this first look arms the pin.
            let at_once = poll_once(started.as_mut());
            self.spi.write(&[0x12]).await.map_err(Error::Spi)?;
            self.dc.set_high().map_err(|_| Error::Pin)?;
            if let Poll::Ready(r) = at_once {
                return r.map_err(|_| Error::Pin);
            }
            if let Either::First(r) = select(started, self.delay.delay_us(5_000)).await {
                return r.map_err(|_| Error::Pin);
            }
        }
        if self.is_busy()? { Ok(()) } else { Err(Error::RefreshNotStarted) }
    }

    /// Soft reset through PSR.RST_N; registers return to defaults and the
    /// analog outputs float.
    pub async fn soft_reset(&mut self) -> Result<(), Error<SPI::Error>> {
        self.command(0x00, &[0x1e, 0x0d]).await?;
        self.delay.delay_us(1_000).await;
        self.wait_idle(POWER_TIMEOUT_US).await?;
        self.mode = Mode::Off;
        self.partial = false;
        self.parked = None;
        Ok(())
    }

    /// Factory-quality full refresh using the panel's OTP waveform (~3 s)
    /// of the 1-bit rendering of `image` ([`Image::mono_byte`]). Leaves
    /// analog power off. Clears all ghosting.
    pub async fn full_refresh(&mut self, image: &impl Image) -> Result<(), Error<SPI::Error>> {
        if let Mode::Fast(_) = self.mode {
            self.power_off().await?;
        }
        self.soft_reset().await?;
        self.command(0x00, &[0x1f, 0x0d]).await?;
        for cmd in [0x10, 0x13] {
            self.begin_data(cmd).await?;
            let mut buf = [0u8; 240];
            for chunk in 0..FRAME_BYTES / buf.len() {
                for (i, b) in buf.iter_mut().enumerate() {
                    *b = image.mono_byte(chunk * 240 + i);
                }
                self.data(&buf).await?;
            }
        }
        self.command(0x50, &[0x97]).await?;
        self.command(0x04, &[]).await?;
        self.delay.delay_us(1_000).await;
        self.wait_idle(POWER_TIMEOUT_US).await?;
        self.refresh().await?;
        self.wait_idle(FULL_REFRESH_TIMEOUT_US).await?;
        self.power_off().await?;
        self.parked = None;
        Ok(())
    }

    /// Analog power off; registers and RAM are retained, so a fast mode
    /// left this way can [`resume`](Self::resume).
    pub async fn power_off(&mut self) -> Result<(), Error<SPI::Error>> {
        self.wait_idle(FULL_REFRESH_TIMEOUT_US).await?;
        self.command(0x02, &[]).await?;
        self.delay.delay_us(1_000).await;
        self.wait_idle(POWER_TIMEOUT_US).await?;
        self.parked = match self.mode {
            Mode::Fast(w) => Some(w),
            Mode::Off => None,
        };
        self.mode = Mode::Off;
        Ok(())
    }

    /// Power on again into the fast mode that [`power_off`](Self::power_off)
    /// left: registers, LUTs and RAM are kept, so this is only PON (about
    /// 4 times quicker than [`enter_fast`](Self::enter_fast)). Returns
    /// `false` (and does nothing) if there is no such mode to resume.
    pub async fn resume(&mut self) -> Result<bool, Error<SPI::Error>> {
        let Some(wf) = self.parked.take() else {
            return Ok(matches!(self.mode, Mode::Fast(_)));
        };
        self.command(0x04, &[]).await?;
        self.delay.delay_us(1_000).await;
        self.wait_idle(POWER_TIMEOUT_US).await?;
        self.mode = Mode::Fast(wf);
        Ok(true)
    }

    /// Program the fast waveform and power on. The panel content is untouched.
    pub async fn enter_fast(&mut self, waveform: &FastWaveform) -> Result<(), Error<SPI::Error>> {
        let luts = waveform.luts().map_err(Error::Lut)?;
        self.soft_reset().await?;
        // RES=00 (overridden by TRES), REG=1 (register LUT), KW mode,
        // UD=0 (bottom-up, guard lines last, see GUARD_ROWS), SHL, booster on.
        self.command(0x00, &[0x37, 0x0d]).await?;
        let rail = waveform.rail;
        self.command(0x01, &[0x03, 0x10, rail, rail, 0x0d]).await?;
        self.command(0xe3, &[waveform.discharge]).await?;
        self.command(0x61, &[240, (SCAN_ROWS >> 8) as u8, SCAN_ROWS as u8]).await?;
        self.command(0x30, &[waveform.pll]).await?;
        self.command(0x60, &[waveform.tcon]).await?;
        if let Some(vdcs) = waveform.vdcs {
            self.command(0x82, &[vdcs]).await?;
        }
        // Border follows the hold LUT (VBD=01 with DDX=01: LUTWK), so it
        // tracks VCOM during boosts instead of floating; DDX=01; default
        // data interval.
        self.command(0x50, &[0x57]).await?;
        self.write_luts(&luts).await?;
        self.command(0x04, &[]).await?;
        self.delay.delay_us(1_000).await;
        self.wait_idle(POWER_TIMEOUT_US).await?;
        self.mode = Mode::Fast(*waveform);
        Ok(())
    }

    async fn write_luts(&mut self, luts: &LutSet) -> Result<(), Error<SPI::Error>> {
        self.command(0x20, &luts.vcom).await?;
        self.command(0x21, &luts.ww).await?;
        self.command(0x22, &luts.kw).await?;
        self.command(0x23, &luts.wk).await?;
        self.command(0x24, &luts.kk).await
    }

    /// Replace the LUTs while staying in fast mode (for example to change
    /// the pulse length). PLL, TCON, rail and VCOM settings are not rewritten.
    /// Must not be called while a refresh is running.
    pub async fn load_luts(&mut self, waveform: &FastWaveform) -> Result<(), Error<SPI::Error>> {
        if !matches!(self.mode, Mode::Fast(_)) {
            return Err(Error::NotInFastMode);
        }
        let luts = waveform.luts().map_err(Error::Lut)?;
        self.write_luts(&luts).await?;
        self.mode = Mode::Fast(*waveform);
        Ok(())
    }

    /// Send a command byte and leave the bus in data mode; follow with
    /// [`data`](Self::data) calls.
    pub async fn begin_data(&mut self, command: u8) -> Result<(), Error<SPI::Error>> {
        self.dc.set_low().map_err(|_| Error::Pin)?;
        self.spi.write(&[command]).await.map_err(Error::Spi)?;
        self.dc.set_high().map_err(|_| Error::Pin)
    }

    /// Send data bytes for the command started with
    /// [`begin_data`](Self::begin_data).
    pub async fn data(&mut self, bytes: &[u8]) -> Result<(), Error<SPI::Error>> {
        self.spi.write(bytes).await.map_err(Error::Spi)
    }

    /// Set the partial window (R90h, entering partial mode if needed) for
    /// RAM writes: the data that follows must start with the window's
    /// *last* (bottom) row and go upward, because fast mode stores the panel
    /// upside down (see [`GUARD_ROWS`]).
    /// Columns are in bytes (8 pixels), inclusive.
    pub async fn set_window(&mut self, rows: Rows, first_col: u8, last_col: u8) -> Result<(), Error<SPI::Error>> {
        let r = rows.normalized();
        let top = SCAN_ROWS - 1;
        self.window_ram(top - r.last, top - r.first, first_col, last_col).await
    }

    /// Set the window the next refresh scans (rows) and drives (source
    /// columns, bytes, inclusive). A window that reaches the panel's bottom
    /// row also scans the guard lines, so it ends on unused gates.
    pub async fn set_scan_window(&mut self, rows: Rows, first_col: u8, last_col: u8) -> Result<(), Error<SPI::Error>> {
        let r = rows.normalized();
        let top = SCAN_ROWS - 1;
        let first = if usize::from(r.last) == HEIGHT - 1 { 0 } else { top - r.last };
        self.window_ram(first, top - r.first, first_col, last_col).await
    }

    async fn window_ram(
        &mut self,
        first: u16,
        last: u16,
        first_col: u8,
        last_col: u8,
    ) -> Result<(), Error<SPI::Error>> {
        let last_col = last_col.min(ROW_BYTES as u8 - 1);
        let first_col = first_col.min(last_col);
        if !self.partial {
            self.command(0x91, &[]).await?;
            self.partial = true;
        }
        let window =
            [first_col << 3, (last_col << 3) | 7, (first >> 8) as u8, first as u8, (last >> 8) as u8, last as u8, 0x00];
        self.command(0x90, &window).await
    }

    /// Upload drive planes for a fast refresh from full-frame buffers
    /// (panel order, row 0 at the top) and set the scan window to match.
    /// `rows` selects a full-width window (gate scan limited to it); `None`
    /// uploads the whole panel. Used by experiments; [`crate::FastDisplay`]
    /// streams codes instead.
    pub async fn upload(&mut self, old: &[u8], new: &[u8], rows: Option<Rows>) -> Result<(), Error<SPI::Error>> {
        if !matches!(self.mode, Mode::Fast(_)) {
            return Err(Error::NotInFastMode);
        }
        if old.len() != FRAME_BYTES || new.len() != FRAME_BYTES {
            return Err(Error::BadPlane);
        }
        let r = rows.unwrap_or(Rows::ALL).normalized();
        self.set_window(r, 0, ROW_BYTES as u8 - 1).await?;
        for (cmd, plane) in [(0x10, old), (0x13, new)] {
            self.begin_data(cmd).await?;
            for y in (r.first..=r.last).rev() {
                let start = usize::from(y) * ROW_BYTES;
                self.data(&plane[start..start + ROW_BYTES]).await?;
            }
        }
        self.set_scan_window(r, 0, ROW_BYTES as u8 - 1).await
    }

    /// Start a display refresh and return once the controller has begun.
    pub async fn start_refresh(&mut self) -> Result<(), Error<SPI::Error>> {
        if !matches!(self.mode, Mode::Fast(_)) {
            return Err(Error::NotInFastMode);
        }
        self.refresh().await
    }

    /// Wait for a fast refresh to finish.
    pub async fn finish_refresh(&mut self) -> Result<(), Error<SPI::Error>> {
        let timeout = match self.mode {
            Mode::Fast(w) => w.nominal_refresh_us() * 2 + 20_000,
            Mode::Off => FULL_REFRESH_TIMEOUT_US,
        };
        self.wait_idle(timeout).await
    }
}

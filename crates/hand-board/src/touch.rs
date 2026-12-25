//! The touch controller, from Hynitron.
//!
//! LilyGO's code knows several chips at address 0x1A and tries them in turn, so boards may differ. This driver knows
//! the two families with a public description, and finds out which one is there:
//!
//! * **CST328** (CST3xx): registers of 16 bits, up to 5 fingers, reports without a checksum.
//! * **CST66xx and CST3530**: registers of 32 bits, reports with a 16-bit sum. This is the first one LilyGO's code for
//!   the V1.1 board looks for.
//!
//! Which one the bench unit has is not known yet; [`Info::chip`] tells.
//!
//! Coordinates are those of the panel, 240 by 320. LilyGO's code uses the chip's coordinates as they are, without
//! swapping or mirroring. Should the chip state another resolution, they are scaled.
//!
//! **The chip shares an address with the haptic driver for a moment.** The loader of the CST66xx answers at 0x5A
//! (LilyGO code, `hyn_cst66xx.c`), which is the DRV2605's address. Send nothing to 0x5A during [`Touch::start`].
use embedded_hal::digital::OutputPin;
use embedded_hal_async::delay::DelayNs;
use embedded_hal_async::i2c::I2c;

use crate::bus::{Error, Link};

/// Schematic and LilyGO code. The CST66xx document has 0x58 as its default, so LilyGO's chip is set up differently.
pub const ADDRESS: u8 = 0x1A;
/// The panel, in pixels.
pub const WIDTH: u16 = 240;
pub const HEIGHT: u16 = 320;
/// CST328 doc: 5. The CST66xx document has room for 15, LilyGO's code takes 5 at most.
pub const MAX_FINGERS: usize = 5;

/// Both documents ask for 0.1 ms at least. The board's reset line has 10 kOhm and 100 nF, so it needs 1 ms to rise.
const RESET_LOW_MS: u32 = 10;
/// Until the chip answers: 200 ms (CST328 doc), 100 ms (CST66xx doc). LilyGO's code waits for 50 ms only.
const BOOT_MIN_MS: u32 = 100;
const BOOT_MAX_MS: u32 = 400;
const BOOT_STEP_MS: u32 = 20;
/// How long after a reset of this chip address 0x5A is not to be used.
pub const QUIET_MS: u32 = BOOT_MIN_MS;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Chip {
    Cst328,
    Cst66xx,
}

/// What the chip says about itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Info {
    pub chip: Chip,
    /// The chip's own type number.
    pub kind: u16,
    pub firmware: u32,
    /// Its resolution in x and y.
    pub size: (u16, u16),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Finger {
    /// Stays the same while the finger is down.
    pub id: u8,
    pub x: u16,
    pub y: u16,
    /// In the chip's own unit.
    pub pressure: u8,
}

/// All fingers that are on the glass now.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Report {
    fingers: [Finger; MAX_FINGERS],
    count: usize,
}

impl Report {
    pub fn fingers(&self) -> &[Finger] {
        &self.fingers[..self.count]
    }

    /// False when it cannot be true: a finger outside the glass, one twice, too many.
    fn add(&mut self, finger: Finger, size: (u16, u16)) -> bool {
        if self.count == MAX_FINGERS
            || finger.x >= size.0
            || finger.y >= size.1
            || self.fingers().iter().any(|f| f.id == finger.id)
        {
            return false;
        }
        let scale = |at: u16, from: u16, to: u16| (u32::from(at) * u32::from(to) / u32::from(from)) as u16;
        let (x, y) = (scale(finger.x, size.0, WIDTH), scale(finger.y, size.1, HEIGHT));
        self.fingers[self.count] = Finger { x, y, ..finger };
        self.count += 1;
        true
    }
}

/// The length of a CST328 report with five fingers.
pub const CST328_REPORT: usize = 27;
/// The length of a CST66xx report with five fingers.
pub const CST66XX_REPORT: usize = 4 + 5 * MAX_FINGERS;

/// What a report says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Parsed {
    Fingers(Report),
    /// Read before, or not about fingers.
    Nothing,
    Damaged,
}

/// The CST328's report from register 0xD000 on (CST328 doc): 5 bytes for the first finger, then the number of
/// fingers, then 0xAB, then 5 bytes for each further finger. There is no checksum, only the fixed byte and the limits.
#[must_use]
pub fn parse_cst328(data: &[u8; CST328_REPORT], size: (u16, u16)) -> Parsed {
    // The driver overwrites the first byte with 0xAB when it has read a report. All zero: none since the reset.
    if data[0] == 0xAB || data[..7] == [0; 7] {
        return Parsed::Nothing;
    }
    if data[6] != 0xAB {
        return Parsed::Damaged;
    }
    if data[5] & 0x80 != 0 {
        // Printed touch keys, which this board does not have.
        return Parsed::Nothing;
    }
    let count = usize::from(data[5]);
    if count > MAX_FINGERS {
        return Parsed::Damaged;
    }
    let mut report = Report::default();
    for n in 0..count {
        let at = if n == 0 { 0 } else { 2 + 5 * n };
        let f = &data[at..at + 5];
        // 6 is "pressed"; anything else is a finger that has just left.
        if f[0] & 0x0F != 6 {
            continue;
        }
        let x = u16::from(f[1]) << 4 | u16::from(f[3] >> 4);
        let y = u16::from(f[2]) << 4 | u16::from(f[3] & 0x0F);
        if !report.add(Finger { id: f[0] >> 4, x, y, pressure: f[4] }, size) {
            return Parsed::Damaged;
        }
    }
    Parsed::Fingers(report)
}

/// The CST66xx's report from register 0xD0070000 on (CST66xx doc): sum, type, count, then 5 bytes for each finger.
///
/// The sum does not cover type and count. A wrong bit there can hide a finger until the next report, but not invent
/// one.
#[must_use]
pub fn parse_cst66xx(data: &[u8; CST66XX_REPORT], size: (u16, u16)) -> Parsed {
    // The upper half counts printed touch keys (LilyGO code); they come first.
    let (keys, fingers) = (usize::from(data[3] >> 4), usize::from(data[3] & 0x0F));
    if keys + fingers > MAX_FINGERS {
        return Parsed::Damaged;
    }
    let entries = &data[4..4 + 5 * (keys + fingers)];
    let sum = entries.iter().fold(0x55, |sum: u16, b| sum.wrapping_add(u16::from(*b)));
    if sum != u16::from_le_bytes([data[0], data[1]]) {
        return Parsed::Damaged;
    }
    // 0xF0 is a gesture, 0xE0 an ear at the glass: both are off.
    if data[2] != 0xFF {
        return Parsed::Nothing;
    }
    let mut report = Report::default();
    for f in entries[5 * keys..].as_chunks::<5>().0 {
        // 1 is "just pressed", 2 "held", 0 "just left".
        if f[4] >> 4 == 0 {
            continue;
        }
        let x = u16::from(f[3] & 0x0F) << 8 | u16::from(f[0]);
        let y = u16::from(f[3] >> 4) << 8 | u16::from(f[1]);
        if !report.add(Finger { id: f[4] & 0x0F, x, y, pressure: f[2] }, size) {
            return Parsed::Damaged;
        }
    }
    Parsed::Fingers(report)
}

/// While a finger is down, ask this often even without an interrupt, or a lost one leaves the finger there. Guess: a
/// few times the interval of a touch scan.
pub const CHECK_WITH_FINGER_MS: u32 = 100;

pub struct Touch<I, D, R> {
    link: Link<I, D>,
    reset: R,
    info: Option<Info>,
}

impl<I: I2c, D: DelayNs, R: OutputPin> Touch<I, D, R> {
    pub fn new(i2c: I, delay: D, reset: R) -> Self {
        Self { link: Link::new(i2c, delay, ADDRESS), reset, info: None }
    }

    /// What [`Touch::start`] found.
    pub fn info(&self) -> Option<Info> {
        self.info
    }

    /// Resets the chip and finds out which one it is. Takes 110 to 420 ms. Also the way out of [`Touch::sleep`]: a
    /// sleeping chip does not answer on the bus (CST328 doc).
    pub async fn start(&mut self) -> Result<Info, Error<I::Error>> {
        self.info = None;
        // A pin of the ESP32 cannot fail.
        let _ = self.reset.set_low();
        self.link.delay.delay_ms(RESET_LOW_MS).await;
        let _ = self.reset.set_high();
        self.link.delay.delay_ms(BOOT_MIN_MS).await;
        let mut waited = BOOT_MIN_MS;
        loop {
            let error = match self.identify().await {
                Ok(info) => {
                    self.info = Some(info);
                    return Ok(info);
                }
                Err(error) => error,
            };
            if waited >= BOOT_MAX_MS {
                return Err(error);
            }
            self.link.delay.delay_ms(BOOT_STEP_MS).await;
            waited += BOOT_STEP_MS;
        }
    }

    async fn identify(&mut self) -> Result<Info, Error<I::Error>> {
        // The CST66xx first, as LilyGO's code does. To a CST328 this is register 0xD003 of a report: harmless.
        let mut i = [0; 50];
        self.link.read(&[0xD0, 0x03, 0x00, 0x00], &mut i).await?;
        if i[2] == 0xCA && i[3] == 0xCA {
            let info = Info {
                chip: Chip::Cst66xx,
                kind: u16::from_le_bytes([i[0], i[1]]),
                firmware: u32::from_le_bytes([i[32], i[33], i[34], i[35]]),
                size: (u16::from_le_bytes([i[28], i[29]]), u16::from_le_bytes([i[30], i[31]])),
            };
            return if plausible(info.size) { Ok(info) } else { Err(Error::Damaged) };
        }
        // The CST328 shows its data only in the "debug info" mode.
        self.link.write(&[0xD1, 0x01]).await?;
        self.link.delay.delay_ms(10).await;
        let mut i = [0; 24];
        // From 0xD1F4 to 0xD20B: counts, size, mark, type, firmware.
        self.link.read(&[0xD1, 0xF4], &mut i).await?;
        self.link.write(&[0xD1, 0x09]).await?;
        if i[10] != 0xCA || i[11] != 0xCA {
            return Err(Error::WrongChip);
        }
        let info = Info {
            chip: Chip::Cst328,
            kind: u16::from_le_bytes([i[18], i[19]]),
            firmware: u32::from_le_bytes([i[20], i[21], i[22], i[23]]),
            size: (u16::from_le_bytes([i[4], i[5]]), u16::from_le_bytes([i[6], i[7]])),
        };
        if plausible(info.size) { Ok(info) } else { Err(Error::Damaged) }
    }

    /// The fingers on the glass now, or `None` when there is nothing new. Call it when the interrupt line falls, and
    /// every [`CHECK_WITH_FINGER_MS`] while a finger is down.
    ///
    /// A damaged report is read again twice. After an error, treat all fingers as gone; when it stays, call
    /// [`Touch::start`].
    pub async fn read(&mut self) -> Result<Option<Report>, Error<I::Error>> {
        let Some(info) = self.info else { return Err(Error::State) };
        let mut result = Err(Error::Damaged);
        for _ in 0..3 {
            result = match self.read_once(info).await {
                Ok(Parsed::Fingers(report)) => Ok(Some(report)),
                Ok(Parsed::Nothing) => Ok(None),
                Ok(Parsed::Damaged) => Err(Error::Damaged),
                Err(error) => Err(error),
            };
            if result.is_ok() {
                // Tells the chip that the report was read. It keeps a damaged one, so that can be read again.
                self.link
                    .write(match info.chip {
                        Chip::Cst328 => &[0xD0, 0x00, 0xAB],
                        Chip::Cst66xx => &[0xD0, 0x00, 0x02, 0xAB],
                    })
                    .await?;
                break;
            }
        }
        result
    }

    async fn read_once(&mut self, info: Info) -> Result<Parsed, Error<I::Error>> {
        // Always the whole report: 0.7 ms, and no second transfer that could belong to the next report.
        Ok(match info.chip {
            Chip::Cst328 => {
                let mut data = [0; CST328_REPORT];
                self.link.read(&[0xD0, 0x00], &mut data).await?;
                parse_cst328(&data, info.size)
            }
            Chip::Cst66xx => {
                let mut data = [0; CST66XX_REPORT];
                self.link.read(&[0xD0, 0x07, 0x00, 0x00], &mut data).await?;
                parse_cst66xx(&data, info.size)
            }
        })
    }

    /// Deep sleep: 50 uA (CST328 doc), and touching the glass wakes nobody. Without this call the chip slows down by
    /// itself when nobody touches it, to 300 uA, and still notices a finger. Only [`Touch::start`] ends the sleep.
    pub async fn sleep(&mut self) -> Result<(), Error<I::Error>> {
        let Some(info) = self.info.take() else { return Err(Error::State) };
        self.link
            .write(match info.chip {
                Chip::Cst328 => &[0xD1, 0x05],
                Chip::Cst66xx => &[0xD0, 0x00, 0x22, 0xAB],
            })
            .await
    }
}

/// Zero would make scaling impossible, and no chip for this panel has more than 4096 steps (12-bit coordinates).
fn plausible(size: (u16, u16)) -> bool {
    (1..=4096).contains(&size.0) && (1..=4096).contains(&size.1)
}

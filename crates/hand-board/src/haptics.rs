//! The vibration motor, behind a DRV2605 that knows ready-made effects.
//!
//! The chip is off (its EN pin low) between effects: 1.75 uA, against 600 uA while it plays, motor not counted (DRV2605
//! DS 6.5). Its registers keep their values meanwhile (DS 7.4.1).
//!
//! Which motor is fitted is not known; the schematic says only "MOTOR_SMD". Library A is for motors of 1.3 V that may
//! get 3 V for a moment (DS table 1), and is what LilyGO's code uses.
use embedded_hal::digital::OutputPin;
use embedded_hal_async::delay::DelayNs;
use embedded_hal_async::i2c::I2c;

use crate::bus::{Error, Link};

/// DRV2605 DS 7.5. Do not use it while the touch controller starts, see [`crate::touch`].
pub const ADDRESS: u8 = 0x5A;

const STATUS: u8 = 0x00;
const MODE: u8 = 0x01;
const LIBRARY: u8 = 0x03;
const SEQUENCE: u8 = 0x04;
const GO: u8 = 0x0C;
const CONTROL_3: u8 = 0x1D;
/// A step of the sequence with this bit is a pause in units of 10 ms.
const PAUSE: u8 = 0x80;

/// The numbers are those of the chip's effects (DRV2605 DS 11.2, "Waveform Library Effects List").
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Effect {
    /// A key was pressed: "Sharp Tick 3", 60 %.
    Key,
    /// A finger tapped something: "Sharp Tick 1", 100 %.
    Tap,
    /// Something went wrong or was refused: "Double Click", 100 %.
    Refused,
    /// One round of an alarm: "750 ms Alert" twice with a pause. Repeat it until somebody answers.
    Alarm,
}

impl Effect {
    const fn sequence(self) -> [u8; 4] {
        match self {
            Self::Key => [26, 0, 0, 0],
            Self::Tap => [24, 0, 0, 0],
            Self::Refused => [10, 0, 0, 0],
            Self::Alarm => [15, PAUSE | 25, 15, 0],
        }
    }

    /// It is over by then. The data sheet gives no lengths but for the alerts; the others are guesses on the safe side.
    pub const fn longest_ms(self) -> u32 {
        match self {
            Self::Key | Self::Tap => 100,
            Self::Refused => 400,
            Self::Alarm => 2_000,
        }
    }
}

pub struct Haptics<I, D, E> {
    link: Link<I, D>,
    enable: E,
    ready: bool,
}

impl<I: I2c, D: DelayNs, E: OutputPin> Haptics<I, D, E> {
    pub fn new(i2c: I, delay: D, enable: E) -> Self {
        Self { link: Link::new(i2c, delay, ADDRESS), enable, ready: false }
    }

    /// Starts an effect and returns at once. One that still plays is cut short. Wakes the chip when needed; call
    /// [`Haptics::sleep`] after [`Effect::longest_ms`].
    ///
    /// Vibrating is never worth waiting for, so on an error just go on: the next call sets the chip up again.
    pub async fn play(&mut self, effect: Effect) -> Result<(), Error<I::Error>> {
        let result = self.run(effect).await;
        self.ready = result.is_ok();
        result
    }

    async fn run(&mut self, effect: Effect) -> Result<(), Error<I::Error>> {
        let _ = self.enable.set_high();
        if !self.ready {
            // 250 us after power-up (DRV2605 DS 8.3.1).
            self.link.delay.delay_us(300).await;
            // Bits 7 to 5: 3 is the DRV2605, 7 the DRV2605L, the same chip for lower voltages.
            if !matches!(self.link.read_byte(STATUS).await? >> 5, 3 | 7) {
                return Err(Error::WrongChip);
            }
            self.link.write_byte(LIBRARY, 1).await?;
            // Open loop, as the data sheet advises for the ready-made effects (8.3.1), and no measured motor data is
            // needed. The rest of the register is its default.
            self.link.write_byte(CONTROL_3, 0xA0).await?;
        }
        self.link.write_byte(GO, 0).await?;
        // Out of standby, started by the GO bit. Checked, because it is also the sign that the chip was reset.
        self.link.write_byte(MODE, 0).await?;
        let [a, b, c, d] = effect.sequence();
        self.link.write(&[SEQUENCE, a, b, c, d]).await?;
        if self.link.read_byte(LIBRARY).await? != 1 {
            return Err(Error::State);
        }
        self.link.write_byte(GO, 1).await
    }

    /// Whether an effect still plays.
    pub async fn playing(&mut self) -> Result<bool, Error<I::Error>> {
        Ok(self.ready && self.link.read_byte(GO).await? & 1 != 0)
    }

    /// Switches the chip off, and with it the motor, at once. Cannot fail.
    pub fn sleep(&mut self) {
        let _ = self.enable.set_low();
        // The registers stay, but the chip needs its time again.
        self.ready = false;
    }
}

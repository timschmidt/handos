//! The satellite receiver: a u-blox MIA-M10Q on a UART.
//!
//! * [`Decoder`] cuts the stream into messages, of u-blox's binary protocol UBX and of NMEA.
//! * [`Pvt`] is a fix: position, speed, time, each with its accuracy. [`Clock`] makes a time stamp of it.
//! * [`config`] and [`assist`] build the messages to the receiver; [`Gps`] sends them and waits for the answers.
//!
//! # What this board allows
//!
//! * **The receiver has no clock crystal**: RTC_I is open and RTC_O grounded (Schematic), which the manual calls "RTC
//!   not used". While its supply is off it keeps orbits and settings in its backup memory, but not the time. Without
//!   the time it cannot use them for the first seconds. So **give it the time after every power-up**
//!   ([`assist::time`]). Seconds are enough for a warm start; a hot start would need an exact pulse on a pin that is
//!   not connected (MIA manual 4.2.3).
//! * For the same reason the on/off power-save mode and a standby that ends by itself do not work (MIA manual 4.2.3).
//!   Neither is offered. For one fix every few minutes, switch the supply off in between.
//! * Its backup supply is a small cell that charges whenever the board has 3.3 V. The backup takes 28 uA (MIA DS
//!   table 18), which that cell delivers for days, not weeks (guess: 5 mAh, so 7 days).
//! * **Its pins must not be driven while its supply is off** (MIA DS 3.2). Make the ESP32's TX pin an input first; see
//!   [`crate::power::Step::ReleasePins`].
use embassy_futures::select::{Either, select};
use embedded_hal_async::delay::DelayNs;
use embedded_io_async::{Read, Write};

pub mod assist;
pub mod config;
mod nmea;
mod time;
mod ubx;

pub use nmea::{Nmea, NmeaDate, NmeaTime};
pub use time::{Clock, ClockSample, Date, Utc};
pub use ubx::{Decoder, Fix, MAX_PAYLOAD, Message, Pvt, Satellite, Satellites, System, frame};

/// MIA DS table 20. LilyGO's code also tries 9600 baud, which the receiver uses only in its safe mode.
pub const BAUD: u32 = 38_400;

/// How long an answer may take: a second (M10 interface 3.9.1), and the message that is being sent before it.
const ANSWER_MS: u32 = 1_500;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error<E> {
    Uart(E),
    /// No answer. With no message at all either, the receiver is off, or its lines are.
    Silent,
    /// The receiver refused the settings and uses none of them.
    Refused,
}

pub struct Gps<U, D> {
    uart: U,
    delay: D,
    decoder: Decoder,
}

impl<U: Read + Write, D: DelayNs> Gps<U, D> {
    pub fn new(uart: U, delay: D) -> Self {
        Self { uart, delay, decoder: Decoder::new() }
    }

    /// Waits for data and calls `emit` for each complete message in it. May be dropped at any time.
    pub async fn receive(&mut self, emit: impl FnMut(Message<'_>)) -> Result<(), Error<U::Error>> {
        let mut data = [0; 64];
        let count = self.uart.read(&mut data).await.map_err(Error::Uart)?;
        self.decoder.take(&data[..count], emit);
        Ok(())
    }

    /// Sends one frame, as [`frame`] and the functions of [`assist`] build it.
    pub async fn send(&mut self, frame: &[u8]) -> Result<(), Error<U::Error>> {
        self.uart.write_all(frame).await.map_err(Error::Uart)?;
        self.uart.flush().await.map_err(Error::Uart)
    }

    /// Sends settings and waits until the receiver has taken them; tries three times. Call it after every power-up:
    /// the settings go to the receiver's RAM only, so nothing is left behind for other firmware.
    ///
    /// Messages that arrive meanwhile go to `emit`.
    pub async fn configure(
        &mut self,
        settings: &config::Settings,
        mut emit: impl FnMut(Message<'_>),
    ) -> Result<(), Error<U::Error>> {
        let mut buffer = [0; config::FRAME];
        let request = settings.frame(&mut buffer);
        for _ in 0..3 {
            self.send(request).await?;
            let mut answer = None;
            let wait = async {
                while answer.is_none() {
                    let mut data = [0; 64];
                    let count = self.uart.read(&mut data).await.map_err(Error::Uart)?;
                    self.decoder.take(&data[..count], |message| match message {
                        Message::Answer { class, id, accepted } if (class, id) == config::VALSET => {
                            answer = Some(accepted);
                        }
                        other => emit(other),
                    });
                }
                Ok(())
            };
            if let Either::First(result) = select(wait, self.delay.delay_ms(ANSWER_MS)).await {
                result?;
            }
            match answer {
                Some(true) => return Ok(()),
                Some(false) => return Err(Error::Refused),
                None => {}
            }
        }
        Err(Error::Silent)
    }

    /// Puts the receiver to sleep until [`Gps::wake`]: 46 uA (MIA DS table 18), beside the 28 uA that switching off the
    /// supply would cost. Better than that only for minutes: it keeps the orbits, but forgets settings and time as
    /// well.
    pub async fn sleep(&mut self) -> Result<(), Error<U::Error>> {
        let mut buffer = [0; 24];
        let request = config::standby(&mut buffer);
        self.send(request).await
    }

    /// Wakes it from [`Gps::sleep`]. Any edge on its input does (M10 interface 3.16.6). Then configure it again.
    pub async fn wake(&mut self) -> Result<(), Error<U::Error>> {
        self.decoder = Decoder::new();
        self.send(&[0xFF; 4]).await?;
        // Guess: until it listens again.
        self.delay.delay_ms(500).await;
        Ok(())
    }
}

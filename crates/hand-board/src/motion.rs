//! The motion sensor: a BHI260AP, a small computer with an accelerometer and a gyroscope.
//!
//! **It does nothing without firmware from Bosch**, which it keeps in RAM: it must be loaded after every power-on. On
//! this board nothing switches its supply (Schematic), so it stays through sleep and resets of the ESP32, and goes with
//! storage mode or an empty battery. The chip checks the signature of the image, so a damaged one does not run.
//!
//! The image is `firmware/BHI260AP.fw`, 103,676 bytes, unchanged. Bosch publishes it in
//! `boschsensortec/BHI2xy_SensorAPI` as `firmware/bhi260ap/BHI260AP.fw` (commit 177681d) under the BSD 3-clause licence
//! of that repository, which is in `licenses/`. LilyGO's repository has the same bytes. This crate does not contain it:
//! it lies in the image of Rune, beside which the firmware reads it.
//!
//! **Its interrupt line reaches 1.8 V only** (Schematic: supply 1.8 V, straight to GPIO 21), while the ESP32-S3
//! promises to see "high" from 2.475 V. It will mostly work, and may fail with temperature. So the line stays active
//! high, where a level that is not seen means a late event and not an endless one, and the caller also polls every
//! [`CHECK_MS`]. Whether the line can wake the ESP32 has to be tried on the bench.
//!
//! The chip reports what it recognises: movement, tilt, steps, orientation, a hand that picks it up. What the loaded
//! image can do is asked from the chip ([`Motion::sensors`]).
use embedded_hal_async::delay::DelayNs;
use embedded_hal_async::i2c::I2c;
use embedded_io_async::Read;

use crate::bus::{Error, Link};

/// Schematic: the address pin is low.
pub const ADDRESS: u8 = 0x28;
pub const CHECK_MS: u32 = 1_000;

/// The first two bytes of every image (Bosch's code, `BHY2_FW_MAGIC`).
const MAGIC: [u8; 2] = [0x2B, 0x66];
/// The length is sent as a 16-bit number of 4-byte words.
const MAX_IMAGE: usize = 65_535 * 4;
/// Bytes per transfer. At 400 kHz one takes 1.5 ms, so the touch controller and the keyboard never wait long.
const CHUNK: usize = 64;
/// More than this waiting in the chip is taken for a damaged length. Guess: its whole RAM has 256 KB.
const MAX_TRANSFER: usize = 32 * 1024;

// Registers, BHI260AP DS 12.
const COMMAND: u8 = 0x00;
const WAKE_FIFO: u8 = 0x01;
const OTHER_FIFO: u8 = 0x02;
const STATUS_FIFO: u8 = 0x03;
const HOST_CONTROL: u8 = 0x06;
const INTERRUPT_CONTROL: u8 = 0x07;
const RESET: u8 = 0x14;
const PRODUCT: u8 = 0x1C;
const KERNEL_VERSION: u8 = 0x20;
const BOOT_STATUS: u8 = 0x25;
const INTERRUPT_STATUS: u8 = 0x2D;

/// No interrupts for answers to commands and for debug text; active high, level, push-pull.
const INTERRUPTS: u8 = 0b0000_1100;
/// Only sensors that may wake the host may interrupt.
const HOST_ASLEEP: u8 = 1 << 4;

const READY: u8 = 1 << 4;
const VERIFIED: u8 = 1 << 5;
const VERIFY_FAILED: u8 = 1 << 6;

const UPLOAD: u16 = 0x0002;
const BOOT: u16 = 0x0003;
const CONFIGURE: u16 = 0x000D;
const GET_SENSORS: u16 = 0x111F;

/// What the chip can watch for. The numbers are those of BHI260AP DS table 88; all but [`Sensor::StepsQuiet`] and
/// [`Sensor::Acceleration`] may wake the host.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Sensor {
    /// The device began to move. Reports once, then has to be switched on again.
    AnyMotion = 143,
    /// Somebody walks off or drives away with it. Once, 37 uA (BHI260AP DS table 14).
    SignificantMotion = 55,
    /// It was tilted. 37 uA.
    Tilt = 48,
    /// The number of steps since it was switched on. 98 uA.
    Steps = 53,
    /// The same without waking the host: ask for it with a long delay.
    StepsQuiet = 52,
    /// Picked up from a table. Once, 94 uA.
    PickUp = 61,
    /// Upright, on its left or right side, upside down.
    Orientation = 70,
    /// It has not moved for some seconds.
    Stationary = 75,
    /// It moves again.
    Moving = 77,
    /// Corrected acceleration in x, y and z, 4096 steps per g as long as the range is 8 g.
    Acceleration = 4,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    /// The firmware has started; its version.
    Started(u16),
    /// A sensor without a value of its own has seen what it looks for.
    Seen(Sensor),
    Steps(u32),
    /// 0 upright, 1 on its left side, 2 upside down, 3 on its right side (BHI260AP DS table 88).
    Orientation(u8),
    Acceleration([i16; 3]),
    /// The chip's store was full. Events are missing before this one.
    Lost,
    /// The chip has reset itself and needs [`Motion::boot`] again.
    Reset,
}

/// Which sensors the loaded firmware has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sensors(pub [u8; 32]);

impl Sensors {
    pub fn has(&self, sensor: Sensor) -> bool {
        let number = sensor as usize;
        self.0[number / 8] & 1 << (number % 8) != 0
    }
}

/// Takes the chip's stream of events apart, in pieces of any size.
#[derive(Clone, Copy, Debug, Default)]
pub struct Events {
    event: [u8; 27],
    have: usize,
}

impl Events {
    /// Takes the next bytes and calls `emit` for each event of interest. False: a kind of event that does not exist, so
    /// the rest of this transfer cannot be read. Start the next transfer with a new `Events`.
    pub fn take(&mut self, data: &[u8], emit: &mut impl FnMut(Event)) -> bool {
        for byte in data {
            self.event[self.have] = *byte;
            self.have += 1;
            let Some(length) = event_length(self.event[0]) else { return false };
            if self.have == length {
                self.have = 0;
                if let Some(event) = understand(&self.event) {
                    emit(event);
                }
            }
        }
        true
    }

    /// Whether the data ended between two events.
    pub fn complete(&self) -> bool {
        self.have == 0
    }
}

/// The length of an event with its number, from BHI260AP DS table 88. The formats of numbers 112 to 114 are left out:
/// nothing here asks for them, and the data sheet gives one of them two different lengths.
const fn event_length(kind: u8) -> Option<usize> {
    Some(match kind {
        // Padding, filler, and events that are nothing but their number.
        0 | 255 | 48 | 50 | 55 | 57 | 59 | 61 | 67 | 75 | 77 | 94 | 137 | 138 | 140..=143 => 1,
        69 | 70 | 130 | 134 | 144 | 147 | 149 | 245 | 251 => 2,
        63 | 128 | 132 | 146 | 148 | 246 | 252 => 3,
        129 | 133 | 248 | 254 => 4,
        52 | 53 | 131 | 135 | 136 | 139 => 5,
        247 | 253 => 6,
        1 | 3..=7 | 10 | 12..=16 | 19 | 21..=25 | 28 | 29 | 31 | 32 | 43 | 44 | 91..=93 => 7,
        34 | 35 | 37 | 38 | 40 | 41 => 11,
        250 => 18,
        145 => 27,
        _ => return None,
    })
}

fn understand(e: &[u8; 27]) -> Option<Event> {
    let word = |at: usize| i16::from_le_bytes([e[at], e[at + 1]]);
    Some(match e[0] {
        143 => Event::Seen(Sensor::AnyMotion),
        55 => Event::Seen(Sensor::SignificantMotion),
        48 => Event::Seen(Sensor::Tilt),
        61 => Event::Seen(Sensor::PickUp),
        75 => Event::Seen(Sensor::Stationary),
        77 => Event::Seen(Sensor::Moving),
        52 | 53 => Event::Steps(u32::from_le_bytes([e[1], e[2], e[3], e[4]])),
        70 if e[1] < 4 => Event::Orientation(e[1]),
        4 => Event::Acceleration([word(1), word(3), word(5)]),
        // Messages about the stream itself (BHI260AP DS table 99).
        248 | 254 => match e[1] {
            12 => Event::Lost,
            16 => Event::Started(u16::from_le_bytes([e[2], e[3]])),
            19 => Event::Reset,
            _ => return None,
        },
        _ => return None,
    })
}

pub struct Motion<I, D> {
    link: Link<I, D>,
    running: bool,
    /// What the register of that name holds.
    host_control: u8,
}

impl<I: I2c, D: DelayNs> Motion<I, D> {
    pub fn new(i2c: I, delay: D) -> Self {
        Self { link: Link::new(i2c, delay, ADDRESS), running: false, host_control: 0 }
    }

    /// Whether firmware runs in the chip already, as after a reset of the ESP32 alone. Then [`Motion::boot`] is not
    /// needed.
    pub async fn resume(&mut self) -> Result<bool, Error<I::Error>> {
        self.identify().await?;
        let status = self.link.read_byte(BOOT_STATUS).await?;
        let mut version = [0; 2];
        self.link.read_again(&[KERNEL_VERSION], &mut version).await?;
        // Without firmware the version reads as zero (BHI260AP DS 12.1.18).
        self.running = status & READY != 0 && version != [0; 2];
        Ok(self.running)
    }

    async fn identify(&mut self) -> Result<(), Error<I::Error>> {
        // BHI260AP DS 12.1.15.
        if self.link.read_byte(PRODUCT).await? == 0x89 { Ok(()) } else { Err(Error::WrongChip) }
    }

    /// Resets the chip, loads `length` bytes of firmware from `image` and starts it (BHI260AP DS 5.2.1).
    ///
    /// At 400 kHz the 103,676 bytes take 2.7 s or more; other chips get the bus every 1.5 ms. On an error, start again
    /// from the beginning of the image. An image that ends early gives [`Error::Refused`], one that is not signed by
    /// Bosch or arrived damaged [`Error::Damaged`].
    pub async fn boot<R: Read>(&mut self, mut image: R, length: usize) -> Result<(), Error<I::Error>> {
        self.running = false;
        self.host_control = 0;
        if !(CHUNK..=MAX_IMAGE).contains(&length) || !length.is_multiple_of(4) {
            return Err(Error::Refused);
        }
        self.link.write_byte(RESET, 1).await?;
        self.link.delay.delay_ms(2).await;
        self.wait_for_status(READY, 100).await?;
        self.identify().await?;
        self.link.write_byte(INTERRUPT_CONTROL, INTERRUPTS).await?;

        let mut buffer = [0; 5 + CHUNK];
        let mut sent = 0;
        while sent < length {
            // The first transfer starts with the command and the length in words; the others are data only.
            let head = if sent == 0 { 5 } else { 1 };
            let part = CHUNK.min(length - sent);
            let data = &mut buffer[head..head + part];
            if image.read_exact(data).await.is_err() || (sent == 0 && data[..2] != MAGIC) {
                return Err(Error::Refused);
            }
            if sent == 0 {
                let words = ((length / 4) as u16).to_le_bytes();
                let command = UPLOAD.to_le_bytes();
                buffer[1..5].copy_from_slice(&[command[0], command[1], words[0], words[1]]);
            }
            buffer[0] = COMMAND;
            self.link.write(&buffer[..head + part]).await?;
            sent += part;
        }
        // The signature is checked while loading; the rest takes a moment.
        let status = self.wait_for_status(VERIFIED | VERIFY_FAILED, 1_000).await?;
        if status & VERIFY_FAILED != 0 {
            return Err(Error::Damaged);
        }
        self.command(BOOT, &[]).await?;
        // 81 ms (BHI260AP DS table 120).
        self.link.delay.delay_ms(20).await;
        self.wait_for_status(READY, 1_000).await?;
        if self.resume().await? { Ok(()) } else { Err(Error::State) }
    }

    async fn wait_for_status(&mut self, any: u8, limit_ms: u32) -> Result<u8, Error<I::Error>> {
        let mut waited = 0;
        loop {
            // While it starts, the chip may not answer.
            let status = self.link.read_byte(BOOT_STATUS).await;
            match status {
                Ok(status) if status & any != 0 => return Ok(status),
                _ if waited < limit_ms => {}
                Err(error) => return Err(error),
                Ok(_) => return Err(Error::Timeout),
            }
            self.link.delay.delay_ms(5).await;
            waited += 5;
        }
    }

    async fn command(&mut self, command: u16, data: &[u8]) -> Result<(), Error<I::Error>> {
        let mut buffer = [0; 5 + 8];
        let Some(room) = buffer.get_mut(5..5 + data.len()) else { return Err(Error::Refused) };
        room.copy_from_slice(data);
        buffer[1..3].copy_from_slice(&command.to_le_bytes());
        buffer[3..5].copy_from_slice(&(data.len() as u16).to_le_bytes());
        self.link.write(&buffer[..5 + data.len()]).await
    }

    /// Switches a sensor on. `hertz` is how often it looks (1.5625 at least; the chip takes the next higher rate it
    /// has), `delay_ms` how long it may wait before it tells.
    pub async fn enable(&mut self, sensor: Sensor, hertz: f32, delay_ms: u32) -> Result<(), Error<I::Error>> {
        if !hertz.is_finite() || hertz <= 0.0 {
            return Err(Error::Refused);
        }
        self.configure(sensor, hertz, delay_ms.min(0x00FF_FFFF)).await
    }

    pub async fn disable(&mut self, sensor: Sensor) -> Result<(), Error<I::Error>> {
        self.configure(sensor, 0.0, 0).await
    }

    async fn configure(&mut self, sensor: Sensor, hertz: f32, delay_ms: u32) -> Result<(), Error<I::Error>> {
        if !self.running {
            return Err(Error::State);
        }
        let ([a, b, c, d], [x, y, z, _]) = (hertz.to_le_bytes(), delay_ms.to_le_bytes());
        self.command(CONFIGURE, &[sensor as u8, a, b, c, d, x, y, z]).await
    }

    /// Asks which sensors the firmware has.
    pub async fn sensors(&mut self) -> Result<Sensors, Error<I::Error>> {
        if !self.running {
            return Err(Error::State);
        }
        self.command(GET_SENSORS, &[]).await?;
        for _ in 0..20 {
            self.link.delay.delay_ms(5).await;
            if self.link.read_byte(INTERRUPT_STATUS).await? & 1 << 5 == 0 {
                continue;
            }
            // An answer starts with its number and length. The data sheet also promises a length before that (12.1.4);
            // Bosch's own code reads none.
            let mut head = [0; 4];
            self.link.read(&[STATUS_FIFO], &mut head).await?;
            let mut map = [0; 32];
            if head != [0x1F, 0x01, 32, 0] {
                return Err(Error::Damaged);
            }
            self.link.read(&[STATUS_FIFO], &mut map).await?;
            return Ok(Sensors(map));
        }
        Err(Error::Timeout)
    }

    /// Tells the chip whether the host sleeps. While it does, only sensors that may wake it interrupt.
    pub async fn host_asleep(&mut self, asleep: bool) -> Result<(), Error<I::Error>> {
        self.host_control = if asleep { HOST_ASLEEP } else { 0 };
        self.link.write_byte(HOST_CONTROL, self.host_control).await
    }

    /// Fetches all events. Call it when the interrupt line rises, and every [`CHECK_MS`].
    ///
    /// [`Error::State`] means that the chip has lost its firmware: [`Motion::boot`] it again.
    pub async fn service(&mut self, mut emit: impl FnMut(Event)) -> Result<(), Error<I::Error>> {
        if !self.running {
            return Err(Error::State);
        }
        let status = self.link.read_byte(INTERRUPT_STATUS).await?;
        if status & 1 << 7 != 0 {
            self.running = false;
            return Err(Error::State);
        }
        let mut reset = false;
        let mut watch = |event| {
            reset |= event == Event::Reset;
            emit(event);
        };
        if status >> 1 & 0b11 != 0 {
            self.fetch(WAKE_FIFO, &mut watch).await?;
        }
        if status >> 3 & 0b11 != 0 {
            self.fetch(OTHER_FIFO, &mut watch).await?;
        }
        if reset {
            self.running = false;
            return Err(Error::State);
        }
        Ok(())
    }

    /// Reads one of the chip's stores to its end; until then the chip reports nothing new (BHI260AP DS 16).
    async fn fetch(&mut self, channel: u8, emit: &mut impl FnMut(Event)) -> Result<(), Error<I::Error>> {
        let mut length = [0; 2];
        self.link.read(&[channel], &mut length).await?;
        let mut left = usize::from(u16::from_le_bytes(length));
        if left > MAX_TRANSFER {
            // Give this transfer up. The chip offers its data again (BHI260AP DS 12.1.7, with the 2 ms).
            self.link.write_byte(HOST_CONTROL, self.host_control | 1 << channel).await?;
            self.link.delay.delay_ms(2).await;
            self.link.write_byte(HOST_CONTROL, self.host_control).await?;
            return Err(Error::Damaged);
        }
        let mut events = Events::default();
        let mut good = true;
        let mut buffer = [0; CHUNK];
        while left > 0 {
            let part = &mut buffer[..left.min(CHUNK)];
            self.link.read(&[channel], part).await?;
            left -= part.len();
            good = good && events.take(part, emit);
        }
        if good && events.complete() { Ok(()) } else { Err(Error::Damaged) }
    }
}

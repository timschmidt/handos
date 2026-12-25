//! The battery gauge: a BQ27220 that counts what flows in and out of the cell.
//!
//! **Its settings live in RAM.** The chip copies them from its ROM when it gets power (BQ27220 TRM 3.1 and 8), and its
//! defaults describe a cell of 3000 mAh, not the 1400 mAh in this device. As it hangs on the battery itself
//! (Schematic), a corrected value survives resets, sleep, storage mode and a new firmware, but not an empty or removed
//! battery. So: look at [`Reading::design_mah`] at every start, and call [`Gauge::set_design_capacity`] when it is
//! wrong. The chip could be programmed for good, once; this crate does not offer that.
//!
//! **It does not measure the battery's temperature.** Its thermistor pin holds a fixed 10 kOhm resistor (Schematic),
//! and by default it uses its own temperature (TRM, Operation Config A). [`Reading::chip_celsius`] is therefore the
//! temperature of the board beside the cell. The charger may know more, see [`crate::charger`].
use embedded_hal_async::delay::DelayNs;
use embedded_hal_async::i2c::I2c;

use crate::bus::{Error, Link};

/// BQ27220 DS 7.3.1.1.
pub const ADDRESS: u8 = 0x55;
/// Do not read more often than this. The chip allows two of each command per second; more may reset it (BQ27220 DS
/// 7.3.1.3), and then the design capacity is back at 3000 mAh.
pub const READ_MS: u32 = 1_000;
/// The cell, from LilyGO's page about the board. The only value this crate writes.
pub const DESIGN_MAH: u16 = crate::charger::CAPACITY_MAH as u16;
/// The chip takes smaller currents for zero (TRM, "Deadband", default). A device in standby needs less than that, so
/// the gauge cannot measure standby currents.
pub const DEADBAND_MA: u16 = 5;

/// Between two transfers: 66 us at least (BQ27220 DS 7.3.1.3).
const GAP_US: u32 = 100;

const CONTROL: u8 = 0x00;
const OPERATION: u8 = 0x3A;
const DESIGN: u8 = 0x3C;
const SELECT: u8 = 0x3E;
const DATA: u8 = 0x40;
const SUM: u8 = 0x60;
const LENGTH: u8 = 0x61;

/// Full Charge Capacity (0x929D) and Design Capacity (0x929F) of the active profile are neighbours (TRM table 3-2).
const CAPACITIES: u16 = 0x929D;

const SEAL: u16 = 0x0030;
const ENTER_CONFIG: u16 = 0x0090;
const EXIT_CONFIG_AND_START_OVER: u16 = 0x0091;
const EXIT_CONFIG: u16 = 0x0092;
/// The TRM contradicts itself: 3.3 gives 0x8000 twice, the example in 6.1 these two. LilyGO's code uses these.
const UNSEAL: [u16; 2] = [0x0414, 0x3672];
const FULL_ACCESS: [u16; 2] = [0xFFFF, 0xFFFF];

const IN_CONFIG: u16 = 1 << 10;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reading {
    pub battery_mv: u16,
    /// Into the battery is positive. Zero below [`DEADBAND_MA`].
    pub current_ma: i16,
    pub remaining_mah: u16,
    pub full_mah: u16,
    /// What the chip believes the cell holds when new. Everything above is wrong while this is not [`DESIGN_MAH`].
    pub design_mah: u16,
    pub percent: u8,
    /// Full capacity now, in percent of the design.
    pub health: u8,
    pub cycles: u16,
    /// The temperature of the chip, not of the cell.
    pub chip_celsius: i16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Written {
    /// It was right already. The chip was not touched, so what it has learned about the cell stays.
    Before,
    /// Now set. The chip has started over and estimates the charge from the voltage, which is rough at first.
    Now,
}

pub struct Gauge<I, D> {
    link: Link<I, D>,
}

impl<I: I2c, D: DelayNs> Gauge<I, D> {
    pub fn new(i2c: I, delay: D) -> Self {
        Self { link: Link::new(i2c, delay, ADDRESS) }
    }

    /// Reads everything, at most once per [`READ_MS`].
    pub async fn read(&mut self) -> Result<Reading, Error<I::Error>> {
        // Two readings that cannot be true, one second apart, are an error.
        match self.read_once().await {
            Err(Error::Damaged) => {
                self.link.delay.delay_ms(READ_MS).await;
                self.read_once().await
            }
            other => other,
        }
    }

    async fn read_once(&mut self) -> Result<Reading, Error<I::Error>> {
        // Temperature, voltage, status, current; remaining, full; cycles, percent, health; design.
        let a: [u16; 4] = self.words(0x06).await?;
        let b: [u16; 2] = self.words(0x10).await?;
        let c: [u16; 3] = self.words(0x2A).await?;
        let d: [u16; 1] = self.words(DESIGN).await?;
        let reading = Reading {
            battery_mv: a[1],
            current_ma: a[3].cast_signed(),
            remaining_mah: b[0],
            full_mah: b[1],
            design_mah: d[0],
            percent: c[1].min(255) as u8,
            health: c[2].min(255) as u8,
            cycles: c[0],
            chip_celsius: ((i32::from(a[0]) - 2731) / 10) as i16,
        };
        // Far wider than anything that can happen: only to notice garbage.
        let possible = (1_500..=5_000).contains(&reading.battery_mv)
            && (-40..=100).contains(&reading.chip_celsius)
            && reading.current_ma.unsigned_abs() <= 5_000
            && reading.percent <= 100
            && reading.health <= 200
            && reading.full_mah <= 6_000
            && reading.remaining_mah <= 6_000;
        if possible { Ok(reading) } else { Err(Error::Damaged) }
    }

    /// Tells the chip that the cell holds [`DESIGN_MAH`], if it does not know yet. Takes 2 to 5 seconds, during which
    /// it does not count: call it while little current flows. See the module's text for how long this lasts.
    ///
    /// Whatever goes wrong, it leaves the chip counting, with the old value or the new one, and may be called again.
    pub async fn set_design_capacity(&mut self) -> Result<Written, Error<I::Error>> {
        let status = self.words::<1>(OPERATION).await?[0];
        if status & IN_CONFIG != 0 {
            // Left there by a call that was interrupted.
            self.leave_config(EXIT_CONFIG).await?;
        }
        if self.words::<1>(DESIGN).await? == [DESIGN_MAH] {
            return Ok(Written::Before);
        }
        // Bits 2 and 1: 3 is sealed, 2 unsealed, 1 full access (TRM 2.27).
        let access = status >> 1 & 0b11;
        if access == 0 {
            return Err(Error::Damaged);
        }
        if access == 3 {
            for key in UNSEAL {
                self.control(key).await?;
            }
            self.link.delay.delay_ms(5).await;
        }
        if access != 1 {
            for key in FULL_ACCESS {
                self.control(key).await?;
            }
            self.link.delay.delay_ms(5).await;
        }
        let result = self.write_capacities().await;
        if result.is_err() {
            // The chip counts nothing while in this mode, so it must not stay there. It ignores the command elsewhere.
            for _ in 0..3 {
                if self.leave_config(EXIT_CONFIG).await.is_ok() {
                    break;
                }
            }
        }
        // LilyGO's code locks it at the end, too. A failure changes nothing for us.
        let _ = self.control(SEAL).await;
        result?;
        self.link.delay.delay_ms(READ_MS).await;
        if self.words::<1>(DESIGN).await? == [DESIGN_MAH] { Ok(Written::Now) } else { Err(Error::State) }
    }

    async fn write_capacities(&mut self) -> Result<(), Error<I::Error>> {
        self.control(ENTER_CONFIG).await?;
        self.wait_for_config(true).await?;

        // The procedure of TRM 6.1. The values are stored with the high byte first, the address is sent low byte first.
        let [address_high, address_low] = CAPACITIES.to_be_bytes();
        let [high, low] = DESIGN_MAH.to_be_bytes();
        let data = [high, low, high, low];
        self.bytes(SELECT, &[address_low, address_high]).await?;
        self.link.delay.delay_ms(10).await;
        // The chip answers with the address and what is there now. Both must be read back as expected, or the write
        // would go elsewhere: the present design capacity is known from the other command.
        let mut now = [0; 6];
        self.link.read(&[SELECT], &mut now).await?;
        self.pause().await;
        let design = self.words::<1>(DESIGN).await?;
        if now[..2] != [address_low, address_high] || now[4..] != design[0].to_be_bytes() {
            return Err(Error::Damaged);
        }
        self.bytes(DATA, &data).await?;
        let sum = data.iter().fold(address_low.wrapping_add(address_high), |sum, b| sum.wrapping_add(*b));
        // The chip takes the data over when the length is written, and only if the sum is right. The length counts the
        // address, the sum and itself, too.
        self.bytes(SUM, &[!sum]).await?;
        self.bytes(LENGTH, &[data.len() as u8 + 4]).await?;
        self.link.delay.delay_ms(10).await;
        self.leave_config(EXIT_CONFIG_AND_START_OVER).await
    }

    async fn leave_config(&mut self, how: u16) -> Result<(), Error<I::Error>> {
        self.control(how).await?;
        self.wait_for_config(false).await
    }

    /// "May take up to 1 second" (TRM 6.1), "wait at least 2 seconds" (TRM 2.2.21). Asks twice per second at most.
    async fn wait_for_config(&mut self, wanted: bool) -> Result<(), Error<I::Error>> {
        for _ in 0..6 {
            self.link.delay.delay_ms(500).await;
            if (self.words::<1>(OPERATION).await?[0] & IN_CONFIG != 0) == wanted {
                return Ok(());
            }
        }
        Err(Error::State)
    }

    async fn words<const N: usize>(&mut self, command: u8) -> Result<[u16; N], Error<I::Error>> {
        let mut data = [[0; 2]; N];
        self.link.read(&[command], data.as_flattened_mut()).await?;
        self.pause().await;
        Ok(data.map(u16::from_le_bytes))
    }

    async fn control(&mut self, command: u16) -> Result<(), Error<I::Error>> {
        self.bytes(CONTROL, &command.to_le_bytes()).await
    }

    /// One byte per transfer, as the chip wants it above 100 kHz (BQ27220 DS 7.3.1.3).
    async fn bytes(&mut self, first: u8, data: &[u8]) -> Result<(), Error<I::Error>> {
        for (register, byte) in (first..).zip(data) {
            self.link.write_byte(register, *byte).await?;
            self.pause().await;
        }
        Ok(())
    }

    async fn pause(&mut self) {
        self.link.delay.delay_us(GAP_US).await;
    }
}

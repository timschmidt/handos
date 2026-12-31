//! The battery charger: a BQ25896 between USB, battery and the rest of the board.
//!
//! **This module exists to keep a 1400 mAh cell safe.** Settings are choices from short lists, all of them inside
//! limits fixed here. There is no way to ask for more, and every byte passes [`allowed`] on its way to the chip.
//!
//! # What the chip does by itself, and what follows
//!
//! * **After every reset it charges with 2048 mA**, 1.46 times the capacity of this cell (BQ25896 DS, REG04). It does
//!   so before any firmware runs, and with any other firmware that does not set it. This crate can only shorten that
//!   time: call [`Charger::start`] first thing after boot, and [`Charger::check`] every [`CHECK_MS`] while USB is
//!   plugged.
//! * **Its watchdog makes things worse, not better.** When it expires, the chip goes back to those 2048 mA. So the
//!   watchdog is switched off, as in LilyGO's code, and [`Charger::check`] reads the limits back instead.
//! * **When USB is plugged in it raises the input limit to 3.25 A**, because its PSEL pin is tied low (Schematic; DS
//!   9.2.3.3). Switching off that detection (`AUTO_DPDM_EN`) keeps our limit. The hardware limit pin ILIM is shorted,
//!   so the register is the only limit there is.
//! * **It cannot call.** Its interrupt pin is not connected (Schematic), so everything here is polled.
//!
//! # Is the temperature of the battery measured?
//!
//! The chip's TS pin has exactly the two resistors that TI prescribes for a 10 kOhm thermistor of type 103AT, and the
//! battery plug has three pins, the middle one named NTC. The drawing does not connect the two. Without a thermistor
//! the pin would sit at 85 % of its reference, the chip would see "cold" and never charge. So: **a unit that charges
//! has something there**, and [`Measurement::thermistor`] shows on the bench whether it follows the temperature.
//! The gauge does not measure the battery at all, see [`crate::gauge`]. The chip stops below 0 °C and above 60 °C and
//! charges with a fifth of the current below 10 °C and with 200 mV less above 45 °C. These rules stay switched on.
use embedded_hal_async::delay::DelayNs;
use embedded_hal_async::i2c::I2c;

use crate::bus::{Error, Link};

/// BQ25896 DS 9.2.16.5.
pub const ADDRESS: u8 = 0x6B;

/// The cell, from LilyGO's page about the board.
pub const CAPACITY_MAH: u32 = 1400;
/// Half the capacity per hour. Nothing in this crate goes beyond it, tolerance included.
pub const MAX_CHARGE_MA: u32 = CAPACITY_MAH / 2;
/// The chip's own default. With its 0.5 % tolerance the cell sees 4.229 V at most.
pub const MAX_VOLTAGE_MV: u32 = 4208;
/// What LilyGO's code sets. The board does not measure what the USB source can give.
pub const MAX_INPUT_MA: u32 = 1000;

/// How often to call [`Charger::check`] while USB is plugged in.
pub const CHECK_MS: u32 = 5_000;

/// The charge current.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Current {
    /// 256 mA, 0.18 C: gentle, about 6 hours.
    Slow,
    /// 512 mA, 0.37 C, LilyGO's value: about 3 hours.
    #[default]
    Normal,
}

impl Current {
    pub const fn milliamps(self) -> u32 {
        match self {
            Self::Slow => 256,
            Self::Normal => 512,
        }
    }
}

/// The voltage at which the cell counts as full.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Voltage {
    /// 4.096 V: roughly nine tenths of the charge, and slower ageing.
    LongLife,
    /// 4.208 V.
    #[default]
    Full,
}

impl Voltage {
    pub const fn millivolts(self) -> u32 {
        match self {
            Self::LongLife => 4096,
            Self::Full => 4208,
        }
    }
}

/// The most the board takes from USB, charging and running together.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Input {
    /// 100 mA: for a hub that promises nothing.
    Weak,
    /// 500 mA: what every computer gives.
    #[default]
    Usb,
    /// 1000 mA: for a charger. The board cannot find out by itself whether the source is one.
    Adapter,
}

impl Input {
    pub const fn milliamps(self) -> u32 {
        match self {
            Self::Weak => 100,
            Self::Usb => 500,
            Self::Adapter => 1000,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Settings {
    /// False: run from USB, but leave the battery alone.
    pub charge: bool,
    pub current: Current,
    pub voltage: Voltage,
    pub input: Input,
}

const fn current_code(ma: u32) -> u8 {
    (ma / 64) as u8
}
const fn voltage_code(mv: u32) -> u8 {
    ((mv - 3840) / 16) as u8
}
const fn input_code(ma: u32) -> u8 {
    ((ma - 100) / 50) as u8
}

// The lists above stay inside the limits, tolerance included: 10 % for the current (BQ25896 DS 8.5: 10 % at 256 mA, and
// less above).
const _: () = {
    assert!(Current::Slow.milliamps() * 110 / 100 <= MAX_CHARGE_MA && Current::Slow.milliamps().is_multiple_of(64));
    assert!(Current::Normal.milliamps() * 110 / 100 <= MAX_CHARGE_MA && Current::Normal.milliamps().is_multiple_of(64));
    assert!(Voltage::Full.millivolts() <= MAX_VOLTAGE_MV && (Voltage::Full.millivolts() - 3840).is_multiple_of(16));
    assert!(
        Voltage::LongLife.millivolts() <= MAX_VOLTAGE_MV && (Voltage::LongLife.millivolts() - 3840).is_multiple_of(16)
    );
    assert!(Input::Adapter.milliamps() <= MAX_INPUT_MA && Input::Weak.milliamps() >= 100);
};

// Registers and values, all from BQ25896 DS 9.4.
const INPUT: u8 = 0x00;
const ADC: u8 = 0x02;
const SYSTEM: u8 = 0x03;
const CURRENT: u8 = 0x04;
const PRECHARGE: u8 = 0x05;
const VOLTAGE: u8 = 0x06;
const TIMER: u8 = 0x07;
const THERMAL: u8 = 0x08;
const SWITCHES: u8 = 0x09;
const STATUS: u8 = 0x0B;
const FAULT: u8 = 0x0C;
const MEASURED: u8 = 0x0E;
const USB_VOLTAGE: u8 = 0x11;
const PART: u8 = 0x14;

/// System at least 3.5 V (default); the converter that would feed USB from the battery stays off.
const SYSTEM_BASE: u8 = 0b0000_1010;
const CHARGE_ON: u8 = 1 << 4;
/// Before 3.0 V: 128 mA. Full below: 128 mA, 0.09 C (LilyGO code).
const PRECHARGE_VALUE: u8 = 0x11;
/// Switch to full current at 3.0 V, start again 100 mV below full (defaults).
const VOLTAGE_LOW_BITS: u8 = 0b10;
/// Stop when full; watchdog off; safety timer on; a fifth of the current when cool. The timer: 8 or 12 hours.
const TIMER_8H: u8 = 0b1000_1011;
const TIMER_12H: u8 = 0b1000_1101;
/// The time of the watchdog. With 0 it is off.
const WATCHDOG: u8 = 0b0011_0000;
/// No compensation for cable resistance, which would raise the voltage. The chip slows down at 80 °C inside instead of
/// 120 °C, because it warms the cell beside it.
const THERMAL_VALUE: u8 = 0b01;
/// The timer runs at half speed while the chip holds back; 200 mV less when warm.
const SWITCHES_VALUE: u8 = 0b0100_0100;
const BATTERY_OFF: u8 = 1 << 5;
const CONVERT: u8 = 1 << 7;

/// Whether this crate may write that value to that register of the charger. Every write asks here first.
///
/// It looks at the bits only and not at where they come from, so a mistake elsewhere in this module cannot reach the
/// battery. The tests try all 65,536 cases against the limits.
#[must_use]
pub const fn allowed(register: u8, value: u8) -> bool {
    match register {
        // No high impedance, limit pin ignored, at most 1000 mA.
        INPUT => value <= input_code(MAX_INPUT_MA),
        // Conversions only: no search for a higher input current, no detection.
        ADC => value & !CONVERT == 0,
        SYSTEM => value & !CHARGE_ON == SYSTEM_BASE,
        CURRENT => value <= current_code(MAX_CHARGE_MA * 100 / 110),
        PRECHARGE => value == PRECHARGE_VALUE,
        VOLTAGE => value & 0b11 == VOLTAGE_LOW_BITS && value >> 2 <= voltage_code(MAX_VOLTAGE_MV),
        TIMER => value == TIMER_8H || value == TIMER_12H,
        THERMAL => value == THERMAL_VALUE,
        SWITCHES => value & !BATTERY_OFF == SWITCHES_VALUE,
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    NotCharging,
    /// The cell is below 3.0 V and gets a small current.
    Precharge,
    Charging,
    Full,
}

/// The cell's temperature as the charger sees it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Temperature {
    Normal,
    /// Above 45 °C: charged to 200 mV less.
    Warm,
    /// Below 10 °C: charged with a fifth of the current.
    Cool,
    /// Below 0 °C, or no thermistor: not charged.
    Cold,
    /// Above 60 °C: not charged.
    Hot,
}

/// Why charging stopped.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    /// USB gives too much or too little voltage.
    Input,
    /// The chip itself is too hot.
    Overheated,
    /// Not full after 8 or 12 hours. Something is wrong with the cell or the current drawn meanwhile.
    /// Only [`Charger::start`] charges again.
    Timer,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Status {
    /// USB is plugged in and good.
    pub usb: bool,
    pub phase: Phase,
    pub temperature: Temperature,
    pub fault: Option<Fault>,
    /// The battery's voltage is too high.
    pub overvoltage: bool,
    /// The chip had lost its limits and got them back. In between it may have charged with 2048 mA. Worth a line in
    /// the log.
    pub restored: bool,
}

/// The registers that hold the limits, the switch for charging and the chip's own watchdog, as they are.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits([u8; SWITCHES as usize + 1]);

impl Limits {
    /// The chip does not charge, and its watchdog is off: nothing brings its defaults back while nobody looks.
    pub fn rests(&self) -> bool {
        self.0[usize::from(SYSTEM)] & CHARGE_ON == 0 && self.0[usize::from(TIMER)] & WATCHDOG == 0
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
}

/// What the chip's converter measured.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Measurement {
    pub battery_mv: u16,
    pub system_mv: u16,
    /// `None` without USB.
    pub usb_mv: Option<u16>,
    pub charge_ma: u16,
    pub thermistor: Thermistor,
}

/// The voltage at the thermistor pin, in thousandths of its reference.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Thermistor(pub u16);

impl Thermistor {
    /// No thermistor, or below -13 °C: without one, the board's resistors give 852, and the converter ends at 801.
    pub fn missing(self) -> bool {
        self.0 >= 790
    }

    /// The temperature, for a 10 kOhm thermistor of type 103AT, within some 2 °C. That the battery has one is a guess
    /// until this number has followed a real thermometer.
    pub fn celsius(self) -> Option<i16> {
        // Resistance of a 103AT at each temperature, parallel to 30.1 kOhm, against 5.23 kOhm (Schematic). The entries
        // for 0, 10, 45 and 60 °C agree with the chip's own limits of 73.25, 68.25, 44.75 and 34.375 % (DS 8.5).
        const TABLE: [(i32, i32); 9] =
            [(733, 0), (683, 10), (623, 20), (589, 25), (555, 30), (483, 40), (447, 45), (411, 50), (344, 60)];
        let at = i32::from(self.0);
        if self.missing() {
            return None;
        }
        // Outside the table the line of its last step goes on. That is far enough off to be called cold or hot.
        let step = TABLE.windows(2).position(|w| at >= w[1].0).unwrap_or(TABLE.len() - 2);
        let ((r0, t0), (r1, t1)) = (TABLE[step], TABLE[step + 1]);
        Some((t0 + (r0 - at) * (t1 - t0) / (r0 - r1)) as i16)
    }
}

pub struct Charger<I, D> {
    link: Link<I, D>,
    settings: Settings,
    /// How many checks in a row found the limits gone.
    losses: u8,
}

impl<I: I2c, D: DelayNs> Charger<I, D> {
    /// Not charging until [`Charger::start`] says so.
    pub fn new(i2c: I, delay: D) -> Self {
        Self { link: Link::new(i2c, delay, ADDRESS), settings: Settings::default(), losses: 0 }
    }

    pub fn settings(&self) -> Settings {
        self.settings
    }

    /// Writes all settings and reads them back. Charging is off meanwhile, and stays off if anything differs.
    /// Also restarts the safety timer.
    pub async fn start(&mut self, settings: Settings) -> Result<(), Error<I::Error>> {
        self.settings = settings;
        self.losses = 0;
        self.apply().await
    }

    async fn apply(&mut self) -> Result<(), Error<I::Error>> {
        // The address of this chip is also used by others of the family, with other registers.
        if self.link.read_byte(PART).await? & 0b0011_1100 != 0b0000_0100 {
            return Err(Error::WrongChip);
        }
        self.write(SYSTEM, SYSTEM_BASE).await?;
        let values = self.values();
        for (register, value) in values {
            self.write(register, value).await?;
        }
        if self.link.read_byte(SYSTEM).await? & !(1 << 6) != SYSTEM_BASE {
            return Err(Error::State);
        }
        for (register, value) in values {
            if self.link.read_byte(register).await? != value {
                return Err(Error::State);
            }
        }
        // Until here the fault register says that the chip runs on its defaults. That is over, so clear it.
        self.link.read_byte(FAULT).await?;
        if self.settings.charge {
            self.write(SYSTEM, SYSTEM_BASE | CHARGE_ON).await?;
        }
        Ok(())
    }

    /// The registers that hold our limits, and their values. The current first: it is the most dangerous default.
    fn values(&self) -> [(u8, u8); 8] {
        let Settings { current, voltage, input, .. } = self.settings;
        // At 256 mA a full charge takes about 6 hours, too near to 8.
        let timer = if matches!(current, Current::Slow) { TIMER_12H } else { TIMER_8H };
        [
            (CURRENT, current_code(current.milliamps())),
            (TIMER, timer),
            (VOLTAGE, voltage_code(voltage.millivolts()) << 2 | VOLTAGE_LOW_BITS),
            (ADC, 0),
            (INPUT, input_code(input.milliamps())),
            (PRECHARGE, PRECHARGE_VALUE),
            (THERMAL, THERMAL_VALUE),
            (SWITCHES, SWITCHES_VALUE),
        ]
    }

    async fn write(&mut self, register: u8, value: u8) -> Result<(), Error<I::Error>> {
        if !allowed(register, value) {
            return Err(Error::Refused);
        }
        self.link.write_byte(register, value).await
    }

    /// Reads the state, and puts the limits back if the chip has lost them. Call it every [`CHECK_MS`] while USB is
    /// plugged in, and once after USB was plugged.
    ///
    /// When the limits are gone at three checks in a row, charging is switched off and the answer is
    /// [`Error::State`]: a chip that keeps resetting would keep charging with 2048 mA in between.
    pub async fn check(&mut self) -> Result<Status, Error<I::Error>> {
        let mut registers = [0; 12];
        self.link.read_again(&[INPUT], &mut registers).await?;
        // The fault register may not be part of a longer read. The first read gives and clears what has happened, the
        // second what is still true (BQ25896 DS 9.2.16.7, 9.4.13).
        let happened = self.link.read_byte(FAULT).await?;
        let now = self.link.read_byte(FAULT).await?;

        let wanted = SYSTEM_BASE | if self.settings.charge { CHARGE_ON } else { 0 };
        let intact = happened & 0x80 == 0
            && registers[usize::from(SYSTEM)] & !(1 << 6) == wanted
            && self
                .values()
                .iter()
                .all(|(register, value)| registers[usize::from(*register)] & !CONVERT == *value & !CONVERT);
        if intact {
            self.losses = 0;
        } else {
            self.losses += 1;
            if self.losses >= 3 {
                self.settings.charge = false;
                self.losses = 0;
                self.apply().await?;
                return Err(Error::State);
            }
            self.apply().await?;
        }
        let state = registers[usize::from(STATUS)];
        Ok(Status {
            usb: state & 1 << 2 != 0,
            phase: match state >> 3 & 0b11 {
                0 => Phase::NotCharging,
                1 => Phase::Precharge,
                2 => Phase::Charging,
                _ => Phase::Full,
            },
            temperature: match now & 0b111 {
                0 => Temperature::Normal,
                2 => Temperature::Warm,
                3 => Temperature::Cool,
                // 5 is cold. Codes that do not exist count as the state that does not charge.
                6 => Temperature::Hot,
                _ => Temperature::Cold,
            },
            fault: match (happened | now) >> 4 & 0b11 {
                0 => None,
                1 => Some(Fault::Input),
                2 => Some(Fault::Overheated),
                _ => Some(Fault::Timer),
            },
            overvoltage: (happened | now) & 1 << 3 != 0,
            restored: !intact,
        })
    }

    /// Only reads, and nothing that reading would clear: for somebody who wants to know whether the guard has found
    /// everything in order, without doing its work.
    pub async fn look(&mut self) -> Result<Limits, Error<I::Error>> {
        let mut registers = [0; SWITCHES as usize + 1];
        self.link.read_again(&[INPUT], &mut registers).await?;
        // These bits change by themselves or start something.
        registers[usize::from(ADC)] &= !CONVERT;
        registers[usize::from(SYSTEM)] &= !(1 << 6);
        Ok(Limits(registers))
    }

    /// Measures once. Takes up to a second, and the bus is free meanwhile. The converter needs extra current, so do not
    /// call this in standby; the gauge measures the battery for less.
    pub async fn measure(&mut self) -> Result<Measurement, Error<I::Error>> {
        self.write(ADC, CONVERT).await?;
        let mut waited = 0;
        while self.link.read_byte(ADC).await? & CONVERT != 0 {
            // At most 1 s (BQ25896 DS 9.4.3).
            if waited >= 1_500 {
                return Err(Error::Timeout);
            }
            self.link.delay.delay_ms(50).await;
            waited += 50;
        }
        let mut m = [0; 5];
        self.link.read_again(&[MEASURED], &mut m).await?;
        let volts = |code: u8, base: u16| base + 20 * u16::from(code & 0x7F);
        Ok(Measurement {
            battery_mv: volts(m[0], 2304),
            system_mv: volts(m[1], 2304),
            usb_mv: (m[3] & 0x80 != 0).then(|| 2600 + 100 * u16::from(m[3] & 0x7F)),
            charge_ma: 50 * u16::from(m[4] & 0x7F),
            thermistor: Thermistor((21_000 + 465 * u32::from(m[2] & 0x7F)).div_ceil(100) as u16),
        })
    }

    /// **Disconnects the battery.** The board goes dark at once, and the charger draws 12 uA (BQ25896 DS 8.5), beside
    /// the gauge and the 4.2 V converter, which stay on the battery (Schematic).
    ///
    /// **Only plugging in USB ends this.** The chip's wake-up pin is not connected (Schematic), so the side key does
    /// nothing. Say so to the owner before, and save everything first.
    ///
    /// Refused while USB is plugged in: the board would run on, and go dark later, when somebody pulls the plug.
    pub async fn enter_storage(&mut self) -> Result<(), Error<I::Error>> {
        // Not the "kind of source" bits of the status: they may be old, as the detection is off (DS 9.2.3.3).
        let (mut state, mut usb) = ([0], [0]);
        self.link.read_again(&[STATUS], &mut state).await?;
        self.link.read_again(&[USB_VOLTAGE], &mut usb).await?;
        if state[0] & (1 << 2) != 0 || usb[0] & 0x80 != 0 {
            return Err(Error::Refused);
        }
        self.write(SWITCHES, SWITCHES_VALUE | BATTERY_OFF).await
    }
}

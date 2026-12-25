use super::Chip;

/// BQ25896, from its data sheet 9.2 to 9.4. Registers 0x00 to 0x14.
pub struct Bq25896 {
    pub registers: [u8; 21],
    pub usb: bool,
    pub battery_mv: u16,
    /// Code of the thermistor converter: 21 % and 0.465 % per step.
    pub thermistor: u8,
    /// The live part of the fault register: 0 normal, 2 warm, 3 cool, 5 cold, 6 hot.
    pub ntc: u8,
    pub faults: u8,
    latched: u8,
    /// Expired or reset, and nobody has cleared it.
    default_mode: bool,
    fed_us: u64,
    converted_us: Option<u64>,
    pointer: u8,
}

/// The values after a reset (data sheet 9.4).
const RESET: [u8; 21] =
    [0x48, 0x06, 0x11, 0x1A, 0x20, 0x13, 0x5E, 0x9D, 0x03, 0x44, 0x73, 0, 0, 0x12, 0, 0, 0, 0, 0, 0, 0x06];

impl Bq25896 {
    pub fn new() -> Self {
        Self {
            registers: RESET,
            usb: false,
            battery_mv: 3800,
            thermistor: 0x51,
            ntc: 0,
            faults: 0,
            latched: 0,
            default_mode: true,
            fed_us: 0,
            converted_us: None,
            pointer: 0,
        }
    }

    /// Plugs USB in or out. The source detection raises the input limit when nobody has switched it off (9.2.3.3).
    pub fn plug(&mut self, usb: bool) {
        self.usb = usb;
        if usb {
            self.registers[9] &= !(1 << 5);
            if self.registers[2] & 1 != 0 {
                self.registers[0] |= 0x3F;
            }
        }
    }

    pub fn battery_connected(&self) -> bool {
        self.registers[9] & 1 << 5 == 0
    }

    pub fn charging(&self) -> bool {
        self.usb && self.registers[3] & 1 << 4 != 0 && !matches!(self.ntc, 5 | 6)
    }

    /// What it would put into the cell now, in mA and mV.
    pub fn output(&self) -> (u32, u32) {
        (u32::from(self.registers[4] & 0x7F) * 64, 3840 + u32::from(self.registers[6] >> 2) * 16)
    }

    pub fn input_ma(&self) -> u32 {
        100 + 50 * u32::from(self.registers[0] & 0x3F)
    }

    /// Lets the watchdog bite: all but a few registers go back to their defaults (9.3.1, 9.4).
    pub fn tick(&mut self, now_us: u64) {
        let limit = match self.registers[7] >> 4 & 3 {
            0 => return,
            n => 20_000_000 << n,
        };
        if now_us - self.fed_us > limit {
            for (n, value) in RESET.iter().enumerate() {
                if !matches!(n, 0 | 1 | 9 | 0x0D) {
                    self.registers[n] = *value;
                }
            }
            self.registers[2] = self.registers[2] & 1 | RESET[2] & !1;
            self.default_mode = true;
            self.latched |= 0x80;
            self.fed_us = now_us;
        }
    }
}

impl Chip for Bq25896 {
    fn write(&mut self, now_us: u64, data: &[u8]) -> bool {
        self.tick(now_us);
        let Some((register, values)) = data.split_first() else { return true };
        self.pointer = *register;
        for value in values {
            let register = usize::from(self.pointer);
            match register {
                0..=0x0A | 0x0D => self.registers[register] = *value,
                0x14 if value & 0x80 != 0 => self.reset(),
                0x15.. => return false,
                _ => {}
            }
            if register == 2 && value & 0x80 != 0 {
                self.converted_us = Some(now_us + 900_000);
            }
            if register == 3 && value & 0x40 != 0 {
                self.registers[3] &= !0x40;
            }
            if register == 7 {
                self.default_mode = false;
            }
            self.fed_us = now_us;
            self.pointer += 1;
        }
        true
    }

    fn read(&mut self, now_us: u64, data: &mut [u8]) -> bool {
        self.tick(now_us);
        if self.converted_us.is_some_and(|t| t <= now_us) {
            self.converted_us = None;
            self.registers[2] &= 0x7F;
            self.registers[0x0E] = ((self.battery_mv - 2304) / 20) as u8;
            self.registers[0x0F] = ((self.battery_mv + 50 - 2304) / 20) as u8;
            self.registers[0x10] = self.thermistor;
            self.registers[0x11] = if self.usb { 24 } else { 0 };
            self.registers[0x12] = if self.charging() { (self.output().0 / 50) as u8 } else { 0 };
        }
        let single = data.len() == 1;
        for out in data {
            *out = match self.pointer {
                0x0B => u8::from(self.usb) << 2 | u8::from(self.charging()) << 4,
                // No part of a longer read (9.2.16.7): the model gives nonsense.
                0x0C if !single => 0x5A,
                0x0C => {
                    let now = self.faults | self.ntc;
                    let value = self.latched | now | u8::from(self.default_mode) << 7;
                    self.latched = 0;
                    value
                }
                0x11 => self.registers[0x11] | u8::from(self.usb) << 7,
                register => self.registers.get(usize::from(register)).copied().unwrap_or(0),
            };
            self.pointer += 1;
        }
        true
    }

    fn reset(&mut self) {
        self.registers = RESET;
        self.default_mode = true;
        self.latched = 0x80;
        // The source is looked at again.
        self.plug(self.usb);
    }
}

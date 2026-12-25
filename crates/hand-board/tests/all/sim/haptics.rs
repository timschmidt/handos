use super::Chip;

/// DRV2605, from its data sheet 7.4 to 7.6.
pub struct Drv2605 {
    pub registers: [u8; 0x23],
    pub enabled: bool,
    enabled_us: u64,
    plays_until_us: u64,
    /// Sequences that were played.
    pub played: Vec<Vec<u8>>,
    pointer: u8,
}

fn defaults() -> [u8; 0x23] {
    let mut r = [0; 0x23];
    (r[0], r[1], r[3], r[4], r[0x1D]) = (0x60, 0x40, 0x01, 0x01, 0xA0);
    r
}

impl Drv2605 {
    pub fn new() -> Self {
        Self { registers: defaults(), enabled: false, enabled_us: 0, plays_until_us: 0, played: vec![], pointer: 0 }
    }
    pub fn enable_pin(&mut self, now_us: u64, high: bool) {
        if high && !self.enabled {
            self.enabled_us = now_us;
        }
        self.enabled = high;
        if !high {
            self.plays_until_us = 0;
        }
    }
}

impl Chip for Drv2605 {
    fn write(&mut self, now_us: u64, data: &[u8]) -> bool {
        self.pointer = data[0];
        if data.len() > 1 {
            assert!(self.enabled, "registers cannot be written while EN is low");
            assert!(now_us >= self.enabled_us + 250, "not ready yet");
        }
        for value in &data[1..] {
            self.registers[usize::from(self.pointer)] = *value;
            if self.pointer == 0x0C {
                self.plays_until_us = 0;
                if value & 1 != 0 && self.registers[1] == 0 && matches!(self.registers[3], 1..=5) {
                    let steps = self.registers[4..12].iter().copied().take_while(|s| *s != 0).collect();
                    self.played.push(steps);
                    self.plays_until_us = now_us + 50_000;
                }
            }
            self.pointer += 1;
        }
        true
    }
    fn read(&mut self, now_us: u64, data: &mut [u8]) -> bool {
        self.registers[0x0C] = u8::from(now_us < self.plays_until_us);
        for out in data {
            *out = self.registers[usize::from(self.pointer)];
            self.pointer += 1;
        }
        true
    }
    fn reset(&mut self) {
        self.registers = defaults();
        self.plays_until_us = 0;
    }
}

use std::collections::BTreeMap;

use super::Chip;

/// BQ27220, from its data sheet 7.3 and the reference manual, chapters 2, 3 and 6.
pub struct Bq27220 {
    /// Data memory: high byte first.
    pub memory: BTreeMap<u16, u8>,
    pub battery_mv: u16,
    pub current_ma: i16,
    /// Bits of the status: 3 sealed, 2 unsealed, 1 full access.
    pub access: u8,
    /// The design capacity that the command tells, and when it follows the memory: only after starting over, and late.
    told: u16,
    tells_at_us: Option<u64>,
    config_from_us: Option<u64>,
    leaves_at_us: Option<u64>,
    block: [u8; 36],
    control: [u8; 2],
    keys: Vec<u16>,
    /// It takes a block only if sum and length come in one transfer (reference manual 2.31).
    pub wants_word: bool,
    /// Those of the manual do not open it.
    pub other_keys: bool,
    /// It takes nothing, for whatever reason.
    pub deaf: bool,
    /// It misses bytes for the data memory that follow each other faster.
    pub gap_us: u64,
    /// How often it has given up what it had counted.
    pub started_over: u32,
    pointer: u8,
    /// End of the last transfer, for the gap that the chip needs.
    last_us: u64,
    /// When each command was asked for.
    asked: BTreeMap<u8, Vec<u64>>,
}

pub const DEFAULT_MAH: u16 = 3000;

impl Bq27220 {
    pub fn new() -> Self {
        let mut chip = Self {
            memory: BTreeMap::new(),
            battery_mv: 3805,
            current_ma: -120,
            access: 2,
            told: 0,
            tells_at_us: None,
            config_from_us: None,
            leaves_at_us: None,
            block: [0; 36],
            control: [0; 2],
            keys: vec![],
            wants_word: false,
            other_keys: false,
            deaf: false,
            gap_us: 5000,
            started_over: 0,
            pointer: 0,
            last_us: 0,
            asked: BTreeMap::new(),
        };
        chip.reset();
        chip
    }

    fn word(&self, address: u16) -> u16 {
        u16::from_be_bytes([self.memory[&address], self.memory[&(address + 1)]])
    }

    pub fn design(&self) -> u16 {
        self.word(0x929F)
    }
    pub fn full(&self) -> u16 {
        self.word(0x929D)
    }

    pub fn in_config(&self) -> bool {
        self.config_from_us.is_some()
    }

    fn command(&mut self, now_us: u64, command: u16) {
        self.keys.push(command);
        let ends = |keys: &[u16]| self.keys.ends_with(keys);
        if self.other_keys {
        } else if self.access == 3 && ends(&[0x0414, 0x3672]) {
            self.access = 2;
        } else if self.access == 2 && ends(&[0xFFFF, 0xFFFF]) {
            self.access = 1;
        }
        match command {
            0x0030 => self.access = 3,
            0x0090 if self.access != 3 => self.config_from_us = Some(now_us + 900_000),
            0x0091 | 0x0092 if self.in_config() => {
                self.started_over += u32::from(command == 0x0091);
                self.leaves_at_us = Some(now_us + 900_000);
                if command == 0x0091 {
                    self.tells_at_us = Some(now_us + 4_500_000);
                }
            }
            _ => {}
        }
    }

    /// The length was written: takes the block over if length and sum are right.
    fn commit(&mut self, now_us: u64) {
        let length = usize::from(self.block[35]);
        let ready = self.config_from_us.is_some_and(|t| t <= now_us) && self.access == 1 && !self.deaf;
        if !(5..=36).contains(&length) || !ready {
            return;
        }
        let sum = self.block[..length - 2].iter().fold(0, |sum: u8, b| sum.wrapping_add(*b));
        if 255 - sum == self.block[34] {
            let address = u16::from_le_bytes([self.block[0], self.block[1]]);
            for (n, byte) in self.block[2..length - 2].iter().enumerate() {
                self.memory.insert(address + n as u16, *byte);
            }
        }
    }
}

impl Chip for Bq27220 {
    fn write(&mut self, now_us: u64, data: &[u8]) -> bool {
        assert!(now_us >= self.last_us + 66, "the gauge needs 66 us between transfers");
        let word = data.len() == 3 && data[0] == 0x60;
        assert!(data.len() <= 2 || word, "above 100 kHz the gauge wants one byte per write");
        let fast = now_us < self.last_us + self.gap_us;
        self.last_us = now_us + data.len() as u64 * 23;
        self.pointer = data[0];
        if word {
            if self.wants_word {
                self.block[34..].copy_from_slice(&data[1..]);
                self.commit(now_us);
            }
            return true;
        }
        let [register, value] = *data else { return true };
        match register {
            0x3E..=0x61 if fast => {}
            0x00 => self.control[0] = value,
            0x01 => {
                self.control[1] = value;
                self.command(now_us, u16::from_le_bytes(self.control));
            }
            0x3E..=0x61 => {
                self.block[usize::from(register - 0x3E)] = value;
                if register == 0x3F && self.access != 3 {
                    let address = u16::from_le_bytes([self.block[0], value]);
                    for n in 0..32 {
                        self.block[2 + usize::from(n)] = self.memory.get(&(address + n)).copied().unwrap_or(0);
                    }
                }
                if register == 0x61 && !self.wants_word {
                    self.commit(now_us);
                }
            }
            _ => return false,
        }
        true
    }

    fn read(&mut self, now_us: u64, data: &mut [u8]) -> bool {
        let times = self.asked.entry(self.pointer).or_default();
        times.push(now_us);
        // "not more than two times per second", or its watchdog may reset it.
        if let [.., a, _, c] = times.as_slice() {
            assert!(c - a >= 990_000 || self.pointer == 0x3E, "command {:#x} asked too often", self.pointer);
        }
        if self.leaves_at_us.is_some_and(|t| t <= now_us) {
            (self.leaves_at_us, self.config_from_us) = (None, None);
        }
        if self.tells_at_us.is_some_and(|t| t <= now_us) {
            (self.tells_at_us, self.told) = (None, self.design());
        }
        let config = self.config_from_us.is_some_and(|t| t <= now_us);
        let mut all = [0; 0x62];
        let mut put = |at: usize, value: u16| all[at..at + 2].copy_from_slice(&value.to_le_bytes());
        put(0x06, 2731 + 251);
        put(0x08, self.battery_mv);
        put(0x0C, self.current_ma.cast_unsigned());
        put(0x10, self.full() / 2);
        put(0x12, self.full());
        put(0x2A, 7);
        put(0x2C, 50);
        put(0x2E, 100);
        put(0x3A, u16::from(config) << 10 | u16::from(self.access) << 1);
        put(0x3C, self.told);
        all[0x3E..].copy_from_slice(&self.block);
        for out in data.iter_mut() {
            *out = all.get(usize::from(self.pointer)).copied().unwrap_or(0);
            self.pointer += 1;
        }
        self.last_us = now_us + (data.len() as u64 + 1) * 23;
        true
    }

    fn reset(&mut self) {
        let [high, low] = DEFAULT_MAH.to_be_bytes();
        self.memory = [(0x929D, high), (0x929E, low), (0x929F, high), (0x92A0, low)].into();
        // It starts unsealed (reference manual 3.2).
        self.access = 2;
        (self.config_from_us, self.leaves_at_us) = (None, None);
        (self.tells_at_us, self.told) = (None, DEFAULT_MAH);
        self.keys.clear();
        self.block = [0; 36];
    }
}

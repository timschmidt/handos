use std::collections::VecDeque;

use super::Chip;

/// BHI260AP, from its data sheet 4.4, 5.2, 12 to 14.
pub struct Bhi260 {
    /// The image that it accepts; stands for the signature.
    pub good_image: Vec<u8>,
    pub registers: [u8; 0x40],
    /// The settings it got: sensor, hertz, delay.
    pub configured: Vec<(u8, f32, u32)>,
    upload: Vec<u8>,
    expected: usize,
    /// What is waiting in channels 1 to 3.
    channels: [VecDeque<u8>; 3],
    ready_at_us: u64,
    pub running: bool,
    pointer: u8,
    pub largest_transfer: usize,
}

impl Bhi260 {
    pub fn new(good_image: Vec<u8>) -> Self {
        let mut chip = Self {
            good_image,
            registers: [0; 0x40],
            configured: vec![],
            upload: vec![],
            expected: 0,
            channels: Default::default(),
            ready_at_us: 0,
            running: false,
            pointer: 0,
            largest_transfer: 0,
        };
        chip.reset();
        chip
    }

    /// Puts events into the wake-up (0) or the other (1) store, in the frame of data sheet table 87.
    pub fn store(&mut self, channel: usize, events: &[u8]) {
        let mut data = vec![251, 0, 254, 20, 1, 0, 253, 1, 2, 3, 4, 5];
        data.extend_from_slice(events);
        while !data.len().is_multiple_of(4) {
            data.push(0);
        }
        self.store_raw(channel, (data.len() as u16).to_le_bytes(), &data);
    }

    pub fn store_raw(&mut self, channel: usize, length: [u8; 2], data: &[u8]) {
        self.channels[channel].extend(length.iter().chain(data));
    }

    fn command(&mut self, now_us: u64, data: &[u8]) {
        let word = |at: usize| u16::from_le_bytes([data[at], data[at + 1]]);
        match (word(0), self.running) {
            (0x0002, false) => {
                self.expected = usize::from(word(2)) * 4;
                self.upload = data[4..].to_vec();
            }
            (0x0003, false) if self.registers[0x25] & 0x60 == 0x20 => {
                self.registers[0x25] = 0;
                self.ready_at_us = now_us + 81_000;
                self.running = true;
            }
            (0x000D, true) => {
                assert_eq!((word(2), data.len()), (8, 12));
                let rate = f32::from_le_bytes([data[5], data[6], data[7], data[8]]);
                self.configured.push((data[4], rate, u32::from_le_bytes([data[9], data[10], data[11], 0])));
            }
            (0x111F, true) => {
                let mut map = [0; 32];
                for sensor in [4, 48, 52, 53, 55, 70, 143] {
                    map[sensor / 8] |= 1 << (sensor % 8);
                }
                self.channels[2].extend([0x1F, 0x01, 32, 0].iter().chain(&map));
            }
            _ => {}
        }
    }
}

impl Chip for Bhi260 {
    fn write(&mut self, now_us: u64, data: &[u8]) -> bool {
        self.largest_transfer = self.largest_transfer.max(data.len());
        let Some((register, rest)) = data.split_first() else { return true };
        self.pointer = *register;
        match (register, rest) {
            (_, []) => {}
            (0x00, _) if self.expected > self.upload.len() => self.upload.extend(rest),
            (0x00, _) => self.command(now_us, rest),
            (0x14, [1]) => {
                self.reset();
                self.ready_at_us = now_us + 1_300;
            }
            (0x06, [value]) => {
                self.registers[6] = *value;
            }
            (_, [value]) => self.registers[usize::from(*register)] = *value,
            _ => return false,
        }
        assert!(self.expected == 0 || self.upload.len() <= self.expected, "more data than announced");
        if self.expected > 0 && self.upload.len() == self.expected {
            self.registers[0x25] |= if self.upload == self.good_image { 0x20 } else { 0x60 };
            self.expected = 0;
        }
        true
    }

    fn read(&mut self, now_us: u64, data: &mut [u8]) -> bool {
        self.largest_transfer = self.largest_transfer.max(data.len());
        if now_us >= self.ready_at_us {
            self.registers[0x25] |= 0x10;
            self.registers[0x20] = u8::from(self.running) * 0x37;
        }
        let waiting = |n: usize, bit: u8| if self.channels[n].is_empty() { 0 } else { bit };
        self.registers[0x2D] = waiting(0, 1 << 1) | waiting(1, 1 << 3) | waiting(2, 1 << 5);
        if let 1..=3 = self.pointer {
            for out in data {
                *out = self.channels[usize::from(self.pointer) - 1].pop_front().unwrap_or(0);
            }
            return true;
        }
        for out in data {
            *out = self.registers.get(usize::from(self.pointer)).copied().unwrap_or(0);
            self.pointer += 1;
        }
        true
    }

    fn reset(&mut self) {
        self.registers = [0; 0x40];
        self.registers[0x1C] = 0x89;
        self.upload.clear();
        self.expected = 0;
        self.channels = Default::default();
        self.running = false;
        self.ready_at_us = 0;
    }
}

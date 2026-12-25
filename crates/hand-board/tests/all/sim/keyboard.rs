use std::collections::{BTreeSet, VecDeque};

use super::Chip;

/// TCA8418, from its data sheet 8.3 and 8.6.
pub struct Tca8418 {
    pub registers: [u8; 0x2F],
    pub store: VecDeque<u8>,
    held: BTreeSet<u8>,
    pointer: u8,
}

impl Default for Tca8418 {
    fn default() -> Self {
        Self { registers: [0; 0x2F], store: VecDeque::new(), held: BTreeSet::new(), pointer: 0 }
    }
}

impl Tca8418 {
    fn event(&mut self, event: u8) {
        let number = event & 0x7F;
        let (row, column) = ((number - 1) / 10, (number - 1) % 10);
        let in_matrix = self.registers[0x1D] & 1 << row != 0
            && if column < 8 {
                self.registers[0x1E] & 1 << column != 0
            } else {
                self.registers[0x1F] & 1 << (column - 8) != 0
            };
        if !in_matrix {
            return;
        }
        if self.store.len() == 10 {
            // Erratum 8.6.4: without bit 5 there is no overflow interrupt, whatever bit 3 says.
            if self.registers[1] & 1 << 5 == 0 {
                return;
            }
            self.registers[2] |= 1 << 3;
            self.store.pop_front();
        }
        self.store.push_back(event);
        self.registers[2] |= 1;
    }

    pub fn press(&mut self, number: u8) {
        if self.held.insert(number) {
            self.event(0x80 | number);
        }
    }

    pub fn release(&mut self, number: u8) {
        if self.held.remove(&number) {
            self.event(number);
        }
    }

    pub fn interrupt_is_low(&self) -> bool {
        let (config, status) = (self.registers[1], self.registers[2]);
        config & 1 != 0 && status & 1 != 0 || config & 1 << 3 != 0 && status & 1 << 3 != 0
    }
}

impl Chip for Tca8418 {
    fn write(&mut self, _: u64, data: &[u8]) -> bool {
        let Some((register, values)) = data.split_first() else { return true };
        self.pointer = *register;
        for value in values {
            let register = usize::from(self.pointer);
            match register {
                2 => {
                    self.registers[2] &= !value;
                    // The key interrupt stays as long as something is stored.
                    self.registers[2] |= u8::from(!self.store.is_empty());
                }
                3..=0x0D => {}
                0x2F.. => return false,
                _ => self.registers[register] = *value,
            }
            self.pointer += self.registers[1] >> 7;
        }
        true
    }

    fn read(&mut self, _: u64, data: &mut [u8]) -> bool {
        for out in data {
            *out = match self.pointer {
                3 => self.store.len() as u8,
                4 => self.store.pop_front().unwrap_or(0),
                register => self.registers.get(usize::from(register)).copied().unwrap_or(0),
            };
            self.pointer += self.registers[1] >> 7;
        }
        true
    }

    fn reset(&mut self) {
        // Keys that are held are seen as new presses once the matrix is set up; this model leaves that out, which is
        // the harder case for the driver.
        *self = Self::default();
    }
}

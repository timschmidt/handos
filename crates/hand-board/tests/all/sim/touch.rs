use super::Chip;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Cst328,
    Cst66xx,
}

/// The two kinds of touch controllers, from Hynitron's documents.
pub struct Hynitron {
    pub kind: Kind,
    pub size: (u16, u16),
    /// id, x, y, pressure, still down
    pub fingers: Vec<(u8, u16, u16, u8, bool)>,
    pub asleep: bool,
    /// The driver has said that it read the report.
    pub acknowledged: bool,
    in_reset: bool,
    awake_from_us: u64,
    loader_until_us: u64,
    info_mode: bool,
    address: Vec<u8>,
}

impl Hynitron {
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            size: (240, 320),
            fingers: vec![],
            asleep: false,
            acknowledged: true,
            in_reset: false,
            awake_from_us: 0,
            loader_until_us: 0,
            info_mode: false,
            address: vec![],
        }
    }

    pub fn reset_pin(&mut self, now_us: u64, high: bool) {
        if high && self.in_reset {
            // CST328 document: 200 ms. CST66xx document: 100 ms; its loader answers elsewhere until then.
            let boot = if self.kind == Kind::Cst328 { 200_000 } else { 100_000 };
            self.awake_from_us = now_us + boot;
            self.loader_until_us = if self.kind == Kind::Cst66xx { now_us + boot } else { 0 };
            self.asleep = false;
            self.info_mode = false;
            self.fingers.clear();
        }
        self.in_reset = !high;
    }

    pub fn report(&mut self, fingers: &[(u8, u16, u16, u8, bool)]) {
        self.fingers = fingers.to_vec();
        self.acknowledged = false;
    }

    /// The registers from `address` on.
    pub fn memory(&self) -> Vec<u8> {
        let mut m = vec![0; 64];
        match (self.kind, self.address.as_slice()) {
            (Kind::Cst328, [0xD0, 0x00]) => {
                for (n, (id, x, y, p, down)) in self.fingers.iter().enumerate() {
                    let at = if n == 0 { 0 } else { 2 + 5 * n };
                    m[at] = id << 4 | if *down { 6 } else { 0 };
                    m[at + 1] = (x >> 4) as u8;
                    m[at + 2] = (y >> 4) as u8;
                    m[at + 3] = ((x & 15) << 4 | y & 15) as u8;
                    m[at + 4] = *p;
                }
                m[5] = self.fingers.len() as u8;
                m[6] = 0xAB;
                if self.acknowledged {
                    m[0] = 0xAB;
                }
            }
            (Kind::Cst328, [0xD1, 0xF4]) if self.info_mode => {
                m[0] = 24;
                m[4..6].copy_from_slice(&self.size.0.to_le_bytes());
                m[6..8].copy_from_slice(&self.size.1.to_le_bytes());
                m[10..12].copy_from_slice(&[0xCA, 0xCA]);
                m[18..20].copy_from_slice(&[0x28, 0x03]);
                m[20..24].copy_from_slice(&[4, 3, 2, 1]);
            }
            (Kind::Cst66xx, [0xD0, 0x03, 0, 0]) => {
                m[..4].copy_from_slice(&[0x30, 0x35, 0xCA, 0xCA]);
                m[28..30].copy_from_slice(&self.size.0.to_le_bytes());
                m[30..32].copy_from_slice(&self.size.1.to_le_bytes());
                m[32..36].copy_from_slice(&[8, 7, 6, 5]);
            }
            (Kind::Cst66xx, [0xD0, 0x07, 0, 0]) => {
                m[2] = 0xFF;
                m[3] = self.fingers.len() as u8;
                for (n, (id, x, y, p, down)) in self.fingers.iter().enumerate() {
                    let high = (y >> 8 << 4 | x >> 8) as u8;
                    let event = if *down { 2 << 4 } else { 0 };
                    m[4 + 5 * n..9 + 5 * n].copy_from_slice(&[*x as u8, *y as u8, *p, high, event | id]);
                }
                let end = 4 + 5 * self.fingers.len();
                let sum = m[4..end].iter().map(|b| u16::from(*b)).sum::<u16>() + 0x55;
                m[..2].copy_from_slice(&sum.to_le_bytes());
            }
            _ => {}
        }
        m
    }
}

impl Chip for Hynitron {
    fn answers(&self, now_us: u64, address: u8, own: u8) -> bool {
        if now_us < self.loader_until_us {
            return address == 0x5A;
        }
        address == own && !self.in_reset && !self.asleep && now_us >= self.awake_from_us
    }

    fn write(&mut self, _: u64, data: &[u8]) -> bool {
        self.address = data.to_vec();
        match (self.kind, data) {
            (Kind::Cst328, [0xD1, 0x01]) => self.info_mode = true,
            (Kind::Cst328, [0xD1, 0x09]) => self.info_mode = false,
            (Kind::Cst328, [0xD1, 0x05]) | (Kind::Cst66xx, [0xD0, 0x00, 0x22, 0xAB]) => self.asleep = true,
            (Kind::Cst328, [0xD0, 0x00, 0xAB]) | (Kind::Cst66xx, [0xD0, 0x00, 0x02, 0xAB]) => self.acknowledged = true,
            _ => {}
        }
        true
    }

    fn read(&mut self, _: u64, data: &mut [u8]) -> bool {
        data.copy_from_slice(&self.memory()[..data.len()]);
        true
    }

    fn reset(&mut self) {
        self.info_mode = false;
        self.asleep = false;
        self.fingers.clear();
        self.acknowledged = true;
    }
}

//! LoRa settings and how long a packet is on the air.

/// Signal width. The names are kilohertz, rounded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bandwidth {
    Khz7,
    Khz10,
    Khz15,
    Khz20,
    Khz31,
    Khz41,
    Khz62,
    Khz125,
    Khz250,
    Khz500,
}

impl Bandwidth {
    /// 500 kHz divided by this is the exact width.
    const fn divider(self) -> u32 {
        match self {
            Self::Khz7 => 64,
            Self::Khz10 => 48,
            Self::Khz15 => 32,
            Self::Khz20 => 24,
            Self::Khz31 => 16,
            Self::Khz41 => 12,
            Self::Khz62 => 8,
            Self::Khz125 => 4,
            Self::Khz250 => 2,
            Self::Khz500 => 1,
        }
    }

    /// Width in hertz, rounded up.
    pub const fn hz(self) -> u32 {
        500_000u32.div_ceil(self.divider())
    }

    /// Data sheet table 13-48.
    pub(crate) const fn code(self) -> u8 {
        match self {
            Self::Khz7 => 0x00,
            Self::Khz10 => 0x08,
            Self::Khz15 => 0x01,
            Self::Khz20 => 0x09,
            Self::Khz31 => 0x02,
            Self::Khz41 => 0x0A,
            Self::Khz62 => 0x03,
            Self::Khz125 => 0x04,
            Self::Khz250 => 0x05,
            Self::Khz500 => 0x06,
        }
    }
}

/// Chips per symbol as a power of two: slower and further with each step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Spreading {
    Sf5 = 5,
    Sf6,
    Sf7,
    Sf8,
    Sf9,
    Sf10,
    Sf11,
    Sf12,
}

/// Error correction: four data bits are sent as this many.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Coding {
    Of5 = 5,
    Of6,
    Of7,
    Of8,
}

/// Everything two radios must agree on to hear each other, except the coding rate, which travels in the header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    pub frequency_hz: u32,
    pub bandwidth: Bandwidth,
    pub spreading: Spreading,
    pub coding: Coding,
    /// Symbols before the header. Longer lets the other side sleep more while it listens.
    pub preamble: u16,
    /// The two bytes of register 0x0740. 0x1424 marks private networks, 0x3444 public LoRaWAN.
    pub sync_word: u16,
}

pub const SYNC_PRIVATE: u16 = 0x1424;

impl Link {
    pub const fn symbol_us(&self) -> u32 {
        // 2^SF / BW, with BW = 500 kHz / divider: exact in microseconds.
        (2 << self.spreading as u32) * self.bandwidth.divider()
    }

    /// Low data rate optimisation: recommended from 16.38 ms per symbol (data sheet 6.1.1.4).
    pub const fn low_data_rate(&self) -> bool {
        self.symbol_us() >= 16_380
    }

    /// Time on air in microseconds with explicit header and CRC, as this driver always sends.
    ///
    /// The formula is the one of Semtech's SX126x driver, which the data sheet refers to.
    pub const fn airtime_us(&self, len: usize) -> u32 {
        let sf = self.spreading as i32;
        let mut bits = 8 * len as i32 + 16 + 20 - 4 * sf;
        if sf > 6 {
            bits += 8;
        }
        if bits < 0 {
            bits = 0;
        }
        let per_block = 4 * if self.low_data_rate() { sf - 2 } else { sf };
        let blocks = (bits as u32).div_ceil(per_block as u32);
        // Sync word and start of frame are 4.25 symbols, 6.25 for the two fastest rates; the header block is 8.
        let extra_quarters = if sf > 6 { 17 } else { 25 };
        let quarters = 4 * (self.preamble as u64 + 8 + blocks as u64 * self.coding as u64) + extra_quarters;
        let us = quarters * self.symbol_us() as u64 / 4;
        if us > u32::MAX as u64 { u32::MAX } else { us as u32 }
    }
}

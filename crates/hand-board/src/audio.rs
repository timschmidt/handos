//! Rules for the headphone converter, a PCM5102A on LilyGO's small audio board. It has no control bus: it listens to
//! three I2S lines and does what its pins are tied to, so there is a sequence to keep and no driver.
//!
//! What the board fixes (schematic "T-HeadJack V1.0"):
//!
//! * SCK is grounded: the chip makes its own clock from the bit clock. That limits the sample rates, see [`Format`].
//! * FMT is grounded: data in the I2S format. FLT and DEMP are grounded: normal filter, no de-emphasis.
//! * **The mute pin is tied high.** Silence is made with samples, see [`START`] and [`STOP`], or it clicks.
//! * The analogue half gets its 3.3 V from the 4.2 V converter behind [`crate::pins::AUDIO_POWER`], the digital half
//!   from the supply that is always on. So the chip is never off: **0.5 mA, at most 0.8 mA, in every state** (PCM5102A
//!   DS 8.5, power-down), which is a quarter of what standby without mesh may take.
//! * Full scale is 2.1 V (DS 8.5), behind 470 Ohm. For loads below 1 kOhm the data sheet promises nothing, and
//!   headphones have 16 to 300. How loud that is must be tried, starting quietly.

/// A stream the chip accepts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Format {
    pub sample_rate: u32,
    /// Bits per channel on the wire, whether used or not.
    pub slot_bits: u8,
}

impl Format {
    /// `None` for rates it cannot make its own clock for (PCM5102A DS table 11). **8 kHz is not possible**, nor are 11,
    /// 12, 22 and 24: resample to 16, 44.1 or 48 kHz. All rates use 32 bits per channel, the only choice at 16 kHz.
    #[must_use]
    pub const fn new(sample_rate: u32) -> Option<Self> {
        match sample_rate {
            16_000 | 32_000 | 44_100 | 48_000 | 96_000 | 192_000 | 384_000 => Some(Self { sample_rate, slot_bits: 32 }),
            _ => None,
        }
    }

    pub const fn bit_clock(self) -> u32 {
        self.sample_rate * 2 * self.slot_bits as u32
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    /// The 4.2 V converter.
    Power(bool),
    Wait {
        ms: u16,
    },
    /// The three clocks. Without them the chip sleeps (DS 11.5.2).
    Clocks(bool),
    /// So many frames with zeros in both channels.
    Silence {
        frames: u16,
    },
    /// From the present volume to zero, or back.
    Fade {
        ms: u16,
    },
}

/// To start: power, 4 ms until the chip has reset itself (DS 11.4), clocks, and 16 frames until it runs on its own
/// clock (DS 9.3.5.3); some more, as its filter and charge pump also start then (guess).
pub const START: [Action; 5] = [
    Action::Power(true),
    Action::Wait { ms: 10 },
    Action::Clocks(true),
    Action::Silence { frames: 1024 },
    Action::Fade { ms: 10 },
];

/// To stop: after 1024 frames of zeros the chip mutes its output itself (DS 9.3.2.3); the clocks stop at least 3 ms
/// before the power goes (DS 11.2).
pub const STOP: [Action; 5] = [
    Action::Fade { ms: 10 },
    Action::Silence { frames: 1100 },
    Action::Clocks(false),
    Action::Wait { ms: 5 },
    Action::Power(false),
];

//! The two lights: when they shine, and how brightly. The pins and the clock are the firmware's.
//!
//! **Current** (*Schematic*, pages 1, 4 and 7). Both hang on the 3.3 V of a converter for 2 A (SY8089), each behind a
//! transistor S8050.
//!
//! * Keys: 13 white diodes side by side, 2 Ohm for all of them. With 2.9 to 3.0 V over the diodes some 100 mA flow;
//!   more than 300 mA cannot (2.6 V, which is the least such a diode needs, and 0.1 V over the transistor).
//! * Screen: the diodes inside the panel, whose data sheet does not mention them, behind 4.7 Ohm. By the same sum at
//!   most 106 mA.
//!
//! So neither shines for more than [`LIMIT`] of the time: some 50 mA on average for the keys, and at most as much for
//! the screen. To the eye this is three quarters of the full light. And as each has a half of the period for itself,
//! never both draw at once.

/// The length of a period in counts of the 80 MHz clock: 205 us, or 4.9 kHz. Above 3 kHz nobody sees anything of it,
/// also not from the corner of the eye (IEEE 1789). Faster would cost steps at the dark end, see [`LEAST`].
pub const PERIOD: u16 = 1 << 14;
/// The longest pulse, a bit less than half a period.
pub const LIMIT: u16 = 8000;
/// The shortest pulse, 1 us. *Guess*: the transistor needs some tenths of that to close, and more from unit to unit.
/// Shorter pulses would be mostly that.
pub const LEAST: u16 = 80;

/// The pulse for a brightness in percent as the eye sees it: equal steps look equal (CIE 1931 lightness). 0 is dark.
#[must_use]
pub const fn pulse(percent: u8) -> u16 {
    // Of light, in millionths.
    let light = match percent {
        0 => return 0,
        1..=8 => percent as u64 * 1_000_000_000 / 903_296,
        9..=99 => {
            let l = percent as u64 + 16;
            l * l * l * 1_000_000 / (116 * 116 * 116)
        }
        _ => 1_000_000,
    };
    LEAST + ((LIMIT - LEAST) as u64 * light / 1_000_000) as u16
}

/// When the keys are lit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Keys {
    Never,
    /// This board has no light sensor. But whoever wants light on the screen sits in the dark.
    #[default]
    WithScreen,
    /// Also while the screen's light is switched off.
    Always,
}

/// How bright the keys are when the screen gives no measure.
const KEYS_ALONE: u8 = 35;

/// What the owner has chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wish {
    /// In percent, 0 for none.
    pub screen: u8,
    pub keys: Keys,
    /// How long they shine after the last key or finger.
    pub stay_ms: u32,
}

impl Wish {
    /// Screen and keys in percent, while they shine.
    const fn percent(self) -> [u8; 2] {
        let keys = match (self.keys, self.screen) {
            (Keys::Never, _) => 0,
            (Keys::Always, 0) => KEYS_ALONE,
            (_, screen) => screen,
        };
        [self.screen, keys]
    }
}

/// Both lights. All times are in milliseconds of one clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lights {
    wish: Wish,
    /// The last key or finger, unless the device was locked since.
    last: Option<u64>,
}

impl Lights {
    #[must_use]
    pub const fn new() -> Self {
        Self { wish: Wish { screen: 0, keys: Keys::Never, stay_ms: 0 }, last: None }
    }

    /// Takes effect at once, also under the finger that moves the slider.
    pub const fn set(&mut self, wish: Wish) {
        self.wish = wish;
    }

    /// A key or a finger.
    pub const fn touch(&mut self, now: u64) {
        self.last = Some(now);
    }

    /// Dark at once, up to the next key or finger.
    pub const fn lock(&mut self) {
        self.last = None;
    }

    /// What they should do now, in percent: screen and keys. And when to ask
    /// again if nothing happens.
    #[must_use]
    pub fn at(&self, now: u64) -> ([u8; 2], Option<u64>) {
        let end = self.last.map(|t| t + u64::from(self.wish.stay_ms)).filter(|end| *end > now);
        let all = if end.is_some() { self.wish.percent() } else { [0; 2] };
        (all, end.filter(|_| all != [0; 2]))
    }
}

impl Default for Lights {
    fn default() -> Self {
        Self::new()
    }
}

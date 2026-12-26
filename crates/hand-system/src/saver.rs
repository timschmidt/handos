//! The battery saver: what goes off when little is left, and who may end it.
//!
//! It comes on by itself when the battery is low. The owner may end it, or
//! switch on again a single radio; both hold until the battery has been good
//! again and is low once more. What came by itself goes by itself, also what
//! the owner had on before is on again then. What the owner switched on stays.

use hand_apps::services::{Flag, Radio};
use hand_apps::{Low, Notice};

use crate::bare::Bare;

/// How full the battery is, as far as anything depends on it.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub enum Charge {
    #[default]
    Good,
    Low,
    /// The device may go out at any time.
    Empty,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Saver {
    charge: Charge,
    pub(crate) by_itself: bool,
    /// The radios that it keeps off, whatever their switches say.
    pub(crate) hushed: [bool; Radio::ALL.len()],
}

impl Saver {
    /// The one for the mesh stays: it listens for a hundredth of the others.
    const HUSHED: [Radio; 3] = [Radio::Wifi, Radio::Bluetooth, Radio::Gps];

    pub(crate) fn switch(&mut self, on: bool) {
        self.by_itself = false;
        for r in Self::HUSHED {
            self.hushed[r as usize] = on;
        }
    }
}

impl Bare {
    /// Tells how full the battery is, and gets what the owner should hear.
    pub fn set_charge(&mut self, charge: Charge) -> Option<Notice> {
        let before = core::mem::replace(&mut self.saver.charge, charge);
        let on = self.flags[Flag::Saver as usize];
        if charge > before {
            if !on {
                self.switch_saver(true);
                self.saver.by_itself = true;
            }
            return match charge {
                Charge::Empty => Some(Notice::Battery(Low::Empty)),
                // Whoever has it on already knows.
                _ => (!on).then_some(Notice::Battery(Low::Saver)),
            };
        }
        if charge == Charge::Good && self.saver.by_itself {
            self.switch_saver(false);
        }
        None
    }

    pub(crate) fn switch_saver(&mut self, on: bool) {
        self.flags[Flag::Saver as usize] = on;
        self.saver.switch(on);
    }
}

//! Which keys are down.

use crate::Map;
use crate::map::MAX_REPORTS;

/// Keys by their number on HID's page 7.
#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub struct Keys([u32; 8]);

impl core::fmt::Debug for Keys {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        // Which keys are down may be part of a password.
        write!(f, "{} keys", self.0.iter().map(|w| w.count_ones()).sum::<u32>())
    }
}

impl Keys {
    #[must_use]
    pub fn has(&self, key: u8) -> bool {
        self.0[usize::from(key >> 5)] >> (key & 31) & 1 != 0
    }

    pub fn set(&mut self, key: u8, down: bool) {
        let bit = 1 << (key & 31);
        let word = &mut self.0[usize::from(key >> 5)];
        *word = if down { *word | bit } else { *word & !bit };
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0 == [0; 8]
    }

    /// The first key at which two differ.
    fn first_other(&self, to: &Self, mask: &Self) -> Option<u8> {
        let words = self.0.iter().zip(&to.0).zip(&mask.0).enumerate();
        let (i, diff) = words.map(|(i, ((a, b), m))| (i, (a ^ b) & m)).find(|(_, d)| *d != 0)?;
        Some((i * 32) as u8 + diff.trailing_zeros() as u8)
    }
}

/// A key went down or up.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Change {
    pub key: u8,
    pub down: bool,
}

impl core::fmt::Debug for Change {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(if self.down { "a key down" } else { "a key up" })
    }
}

const MODIFIERS: Keys = Keys([0, 0, 0, 0, 0, 0, 0, 0xff]);
const OTHERS: Keys = Keys([!0, !0, !0, !0, !0, !0, !0, 0]);

/// Turns reports into changes. Each report tells all of its keys, so one that
/// got lost can leave no key held once the next has come.
#[derive(Clone, Copy, Debug, Default)]
pub struct Board {
    /// By the place of the report in its map.
    held: [Keys; MAX_REPORTS],
    /// What the changes that were taken add up to.
    told: Keys,
}

impl Board {
    /// A report came, without its number. What it changed can be
    /// [taken](Self::take).
    pub fn report(&mut self, map: &Map, id: u8, data: &[u8]) {
        let place = map.reports().position(|r| r == id);
        if let Some(to) = place.and_then(|i| self.held.get_mut(i))
            && let Some(keys) = map.read(id, data)
        {
            *to = keys;
        }
    }

    /// The keyboard is gone, or nobody knows what it did meanwhile.
    pub fn release(&mut self) {
        self.held = Default::default();
    }

    /// The next change, if there is one. First whatever went up, then the
    /// modifiers that went down, then the keys: of a report that says all at
    /// once, Shift counts for the letter beside it.
    pub fn take(&mut self) -> Option<Change> {
        let mut now = Keys::default();
        for h in &self.held {
            now.0.iter_mut().zip(&h.0).for_each(|(a, b)| *a |= b);
        }
        let up = now.first_other(&self.told, &self.told);
        let key =
            up.or_else(|| self.told.first_other(&now, &MODIFIERS)).or_else(|| self.told.first_other(&now, &OTHERS))?;
        let change = Change { key, down: up.is_none() };
        self.told.set(key, change.down);
        Some(change)
    }
}

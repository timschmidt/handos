//! What each app takes from the battery: the time it was in front, times the
//! current that the gauge showed meanwhile. Nobody can measure one app alone,
//! so radios and music count with whatever was in front.

use crate::services::Battery;

/// Who was in front.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Front {
    /// By its place, as in the switcher.
    App(usize),
    /// The launcher and what belongs to no app.
    Home,
    Locked,
    /// Those for whom there was no place left.
    Others,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Use {
    pub who: Front,
    pub ms: u64,
    /// Current times time; 0 as long as no gauge has answered.
    pub ma_ms: u64,
}

impl Use {
    #[must_use]
    pub fn mah(&self) -> u32 {
        (self.ma_ms / 3_600_000).min(u32::MAX.into()) as u32
    }
}

/// All 20 apps, the other three, and nine programs.
const MOST: usize = 32;

/// Counts from when the unit last ran without USB.
#[derive(Debug)]
pub struct Usage {
    all: [Use; MOST],
    count: usize,
    /// Everything until then is counted.
    until: u64,
    /// On USB nothing is taken from the battery. What was counted before
    /// stays to be read, until the battery is used again.
    paused: bool,
}

impl Usage {
    pub const fn new(now: u64) -> Self {
        Self { all: [Use { who: Front::Others, ms: 0, ma_ms: 0 }; MOST], count: 0, until: now, paused: false }
    }

    /// Time to look at the gauge again.
    #[must_use]
    pub fn is_due(&self, now: u64) -> bool {
        now.saturating_sub(self.until) >= 10_000
    }

    /// `who` was in front since the last call.
    pub fn count(&mut self, now: u64, who: Front, battery: &Battery, on_usb: bool) {
        let ms = now.saturating_sub(self.until);
        self.until = now;
        if on_usb {
            self.paused = true;
            return;
        }
        if core::mem::take(&mut self.paused) {
            self.count = 0;
        }
        let known = self.all.iter().take(self.count).position(|u| u.who == who);
        let i = known.unwrap_or_else(|| {
            // The last place is for all that come later.
            let i = self.count.min(MOST - 1);
            self.count = i + 1;
            self.all[i] = match i {
                _ if i == MOST - 1 => Use { who: Front::Others, ..self.all[i] },
                _ => Use { who, ms: 0, ma_ms: 0 },
            };
            i
        });
        let Some(u) = self.all.get_mut(i) else { return };
        u.ms += ms;
        u.ma_ms += ms * u64::from(battery.milliamps.min(0).unsigned_abs());
        // Those that took most come first.
        let by = |u: &Use| core::cmp::Reverse((u.ma_ms, u.ms));
        let all = self.count.min(MOST - 1);
        self.all.get_mut(..all).unwrap_or(&mut []).sort_unstable_by_key(by);
    }

    #[must_use]
    pub fn all(&self) -> &[Use] {
        self.all.get(..self.count).unwrap_or(&[])
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    const HOUR: u64 = 3_600_000;

    fn battery(milliamps: i16) -> Battery {
        Battery { percent: 50, charging: false, millivolts: 3800, milliamps, hours_left: 0 }
    }

    #[test]
    fn what_was_in_front_is_counted_until_usb_and_anew_after_it() {
        let mut u = Usage::new(1000);
        u.count(1000 + HOUR, Front::App(3), &battery(-10), false);
        u.count(1000 + 2 * HOUR, Front::Locked, &battery(-2), false);
        u.count(1000 + 5 * HOUR, Front::App(3), &battery(-20), false);
        let shown = |u: &Usage| u.all().iter().map(|u| (u.who, u.ms / HOUR, u.mah())).collect::<Vec<_>>();
        let first = [(Front::App(3), 4, 70), (Front::Locked, 1, 2)];
        assert_eq!(shown(&u), first);
        // On USB it stays to be read.
        u.count(1000 + 9 * HOUR, Front::Home, &battery(300), true);
        assert_eq!(shown(&u), first);
        u.count(1000 + 10 * HOUR, Front::Home, &battery(-5), false);
        assert_eq!(shown(&u), [(Front::Home, 1, 5)]);
    }

    #[test]
    fn nothing_is_lost_with_more_programs_than_places() {
        let mut u = Usage::new(0);
        for i in 0..200 {
            u.count((i as u64 + 1) * HOUR, Front::App(i % 60), &battery(-1), false);
        }
        assert_eq!(u.all().len(), MOST);
        assert_eq!(u.all().iter().map(|u| u.ms / HOUR).sum::<u64>(), 200);
        assert_eq!(u.all().last().map(|u| u.who), Some(Front::Others));
        // Without a gauge the time is known all the same, and a clock that
        // went back takes nothing away.
        let mut u = Usage::new(5 * HOUR);
        u.count(0, Front::Home, &Battery::default(), false);
        u.count(HOUR, Front::Home, &Battery::default(), false);
        assert_eq!((u.all()[0].ms, u.all()[0].mah()), (HOUR, 0));
    }
}

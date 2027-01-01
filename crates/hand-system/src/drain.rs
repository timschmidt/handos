//! How full the battery was in each hour of the last week, what was on, and how
//! long it lasts by that.
//!
//! **What is measured.** The gauge tells how much is left, in whole mAh, and
//! [`Drain`] adds up what goes away while there is no USB. The gauge takes less
//! than 5 mA for nothing (its "deadband"), and the device needs less than that
//! while it sleeps. So an hour counts as [`LEAST_MAH`] at least, which comes from
//! data sheets and not from a measurement, and nobody hears of a time before
//! [`ENOUGH_MAH`] were really counted.
//!
//! **Wear.** All of it is in memory and goes into the flash every [`SAVE_MS`],
//! and with everything else before a restart or an empty battery: 524 bytes each
//! time, and a sector of three is erased after seven times. At four a day each
//! sector is erased some 70 times a year, of 100,000.

use hand_apps::services::{Battery, Hour, Was};

/// A week. An [`u8`] has room for it.
pub const HOURS: usize = Hour::MOST;
const HOUR_MS: i64 = 3_600_000;
/// Between two rounds of writing.
pub const SAVE_MS: u64 = 6 * 3_600_000;
/// An estimate looks back so far, and not before it has seen that much go: one
/// percent of the cell.
const LOOK_BACK: usize = 24;
const ENOUGH_MAH: u32 = 14;
/// The least that an hour takes: by data sheets 1.4 to 1.8 mA asleep, and the
/// receiver of the mesh 5.3.
const LEAST_MAH: u32 = 2;
const MESH_MAH: u32 = 5;
/// Out of reach here: the last 3 percent, where the device stores everything.
const RESERVE: u32 = 3;
/// More than any load takes between two looks: the gauge has changed its mind.
const JUMP_MAH: u16 = 20;
const NOBODY: u8 = u8::MAX;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Step {
    /// At its end; [`NOBODY`] has looked.
    percent: u8,
    /// One bit for each [`Was`].
    on: u8,
}

const BLANK: Step = Step { percent: NOBODY, on: 0 };
/// So many hours an estimate looks at, with the running one.
const COUNTED: usize = LOOK_BACK + 1;
const VERSION: u8 = 1;
const HEAD: usize = 8;
/// As it lies in the flash.
pub const SIZE: usize = HEAD + 3 * HOURS;

/// See the [module's](self) description. It takes some 400 bytes.
#[derive(Clone, Debug)]
pub struct Drain {
    /// The running hour first.
    steps: [Step; HOURS],
    /// What the first of them took from the battery, in mAh. Nobody asks for
    /// that of the others, and memory is short.
    spent: [u8; COUNTED],
    /// So many of them are from before the start, behind the others.
    own: u8,
    /// When the running one began, in milliseconds since the start.
    began: i64,
    /// What was kept ends with an hour that began then, in minutes since 1970.
    /// Until somebody knows the time nobody knows how long ago that is, and it
    /// is not shown.
    kept: Option<u32>,
    last_mah: Option<u16>,
    used: bool,
    saved: u64,
}

/// Everything later by so many places.
fn shift<T: Copy>(all: &mut [T], by: usize, blank: T) {
    let by = by.min(all.len());
    all.rotate_right(by);
    all[..by].fill(blank);
}

impl Default for Drain {
    fn default() -> Self {
        Self {
            steps: [BLANK; HOURS],
            spent: [0; COUNTED],
            own: 1,
            began: 0,
            kept: None,
            last_mah: None,
            used: false,
            saved: 0,
        }
    }
}

impl Drain {
    /// Somebody is there.
    pub fn note_use(&mut self) {
        self.used = true;
    }

    /// Counts until now. `ms` is the time since the start, `utc` that since 1970,
    /// if it is known, and `on` what is on, a bit for each [`Was`].
    pub fn tick(&mut self, ms: u64, utc: Option<i64>, battery: &Battery, on_usb: bool, on: u8) {
        let now = ms.cast_signed();
        // Once a minute it is here, so more than one is a clock that jumped.
        for _ in 0..HOURS {
            if now - self.began < HOUR_MS {
                break;
            }
            shift(&mut self.steps, 1, BLANK);
            shift(&mut self.spent, 1, 0);
            self.began += HOUR_MS;
            self.own = (self.own + 1).min(HOURS as u8);
        }
        self.began = self.began.max(now - HOUR_MS);
        if let Some(utc) = utc {
            self.date(now, utc.div_euclid(60));
        }
        let step = &mut self.steps[0];
        step.on |= on;
        for (w, is_so) in [(Was::Used, core::mem::take(&mut self.used)), (Was::Usb, on_usb)] {
            step.on |= u8::from(is_so) << w as u8;
        }
        if !battery.is_known() {
            return;
        }
        step.percent = battery.percent.min(100);
        let left = Some(battery.left_mah).filter(|l| *l > 0 && !on_usb);
        if let (Some(before), Some(left)) = (self.last_mah, left)
            && let Some(gone) = before.checked_sub(left).filter(|g| *g <= JUMP_MAH)
        {
            self.spent[0] = self.spent[0].saturating_add(gone as u8);
        }
        self.last_mah = left;
    }

    /// The time is known: puts what was kept as far back as it belongs.
    /// `minute` is now, since 1970.
    fn date(&mut self, now: i64, minute: i64) {
        let Some(kept) = self.kept.take() else { return };
        let own = usize::from(self.own);
        let running = (now - self.began) / 60_000;
        let first = minute - running - 60 * (i64::from(self.own) - 1);
        let apart = first - i64::from(kept);
        if apart < 0 {
            // One of the two times is wrong, and nobody knows which.
            shift(&mut self.steps[own..], HOURS, BLANK);
            shift(self.spent.get_mut(own..).unwrap_or_default(), HOURS, 0);
            return;
        }
        let hours = usize::try_from(apart / 60).unwrap_or(HOURS);
        if let Some(gap) = hours.checked_sub(1) {
            shift(&mut self.steps[own..], gap, BLANK);
            shift(self.spent.get_mut(own..).unwrap_or_default(), gap, 0);
        } else if own < HOURS {
            // The same hour, and a restart in the middle of it.
            let old = self.steps[own];
            let ours = &mut self.steps[own - 1];
            ours.on |= old.on;
            if ours.percent == NOBODY {
                ours.percent = old.percent;
            }
            self.steps.copy_within(own + 1.., own);
            self.steps[HOURS - 1] = BLANK;
            if let Some(&spent) = self.spent.get(own) {
                self.spent[own - 1] = self.spent[own - 1].saturating_add(spent);
                self.spent.copy_within(own + 1.., own);
                self.spent[COUNTED - 1] = 0;
            }
            self.began -= apart * 60_000;
        }
    }

    /// The hour that was so many before the running one.
    #[must_use]
    pub fn hour(&self, ago: usize) -> Option<Hour> {
        let shown = if self.kept.is_some() { self.own.into() } else { HOURS };
        let s = self.steps.get(..shown)?.get(ago).filter(|s| s.percent != NOBODY)?;
        Some(Hour { percent: s.percent, on: s.on })
    }

    /// Hours until the battery is at [`RESERVE`], if it goes on as in the last
    /// ones, and how many hours those were. `None` as long as too little was
    /// measured for that.
    #[must_use]
    pub fn estimate(&self, ms: u64, battery: &Battery) -> Option<(u16, u16)> {
        let (mut counted, mut mah, mut minutes) = (0, 0, 0);
        for (ago, spent) in self.spent.iter().enumerate() {
            let Some(h) = self.hour(ago).filter(|h| !h.was(Was::Usb)) else { continue };
            let long = if ago == 0 { (ms.cast_signed() - self.began).clamp(0, HOUR_MS) / 60_000 } else { 60 };
            let long = long.unsigned_abs() as u32;
            let spent = u32::from(*spent);
            let least = LEAST_MAH + if h.was(Was::Mesh) { MESH_MAH } else { 0 };
            counted += spent;
            // In sixtieths.
            mah += (spent * 60).max(least * long);
            minutes += long;
        }
        let left = u32::from(battery.left_mah).checked_sub(u32::from(battery.full_mah) * RESERVE / 100)?;
        if counted < ENOUGH_MAH || battery.left_mah == 0 {
            return None;
        }
        // `mah` is in sixtieths, and so are the minutes of an hour.
        let hours = u64::from(left) * u64::from(minutes) / u64::from(mah.max(1));
        Some((u16::try_from(hours).unwrap_or(u16::MAX), minutes.div_ceil(60).min(LOOK_BACK as u32) as u16))
    }

    /// It is time to write this down.
    #[must_use]
    pub fn is_due(&self, ms: u64) -> bool {
        ms.saturating_sub(self.saved) >= SAVE_MS
    }

    /// As it goes into the flash at `ms`, which is `utc`. Without a time it
    /// would belong nowhere.
    pub fn write<'b>(&mut self, ms: u64, utc: Option<i64>, out: &'b mut [u8; SIZE]) -> Option<&'b [u8]> {
        self.saved = ms;
        let minute = utc?.div_euclid(60) - (ms.cast_signed() - self.began) / 60_000;
        let minute = u32::try_from(minute).ok().filter(|_| self.kept.is_none())?;
        out[..4].copy_from_slice(&[VERSION, 0, 0, 0]);
        out[4..HEAD].copy_from_slice(&minute.to_le_bytes());
        let spent = self.spent.iter().copied().chain(core::iter::repeat(0));
        for ((to, s), spent) in out[HEAD..].as_chunks_mut().0.iter_mut().zip(&self.steps).zip(spent) {
            *to = [s.percent, s.on, spent];
        }
        Some(out)
    }

    /// Takes what [`Drain::write`] has left. Once, before the first
    /// [`Drain::tick`].
    pub fn read(&mut self, b: &[u8]) {
        let Some((&[VERSION, 0, 0, 0, a, b, c, d], all)) = b.split_first_chunk() else { return };
        if all.len() != 3 * HOURS {
            return;
        }
        // The running hour is ours.
        for (s, [percent, on, _]) in self.steps[1..].iter_mut().zip(all.as_chunks().0) {
            *s = if *percent <= 100 { Step { percent: *percent, on: *on } } else { BLANK };
        }
        for (to, [_, _, spent]) in self.spent[1..].iter_mut().zip(all.as_chunks().0) {
            *to = *spent;
        }
        self.kept = Some(u32::from_le_bytes([a, b, c, d]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    const MIN: u64 = 60_000;
    /// 24 December 2026, 10:00.
    const NOW: i64 = 1_798_106_400;
    const WIFI: u8 = 1 << Was::Wifi as u8;
    const MESH: u8 = 1 << Was::Mesh as u8;

    fn cell(left_mah: u16) -> Battery {
        let percent = (u32::from(left_mah) * 100 / 1400) as u8;
        Battery { percent, millivolts: 3800, left_mah, full_mah: 1400, ..Battery::default() }
    }

    /// A device, and the battery that it has.
    struct Unit {
        d: Drain,
        ms: u64,
        /// At the start.
        utc: i64,
        knows: bool,
        /// Thousandths of a mAh.
        left: u64,
    }

    impl Unit {
        fn new(left: u16, utc: i64) -> Self {
            Self { d: Drain::default(), ms: 0, utc, knows: true, left: u64::from(left) * 1000 }
        }
        fn time(&self) -> Option<i64> {
            self.knows.then_some(self.utc + (self.ms / 1000) as i64)
        }
        fn run(&mut self, minutes: u64, ma: u64, on: u8, usb: bool) {
            for _ in 0..minutes {
                self.ms += MIN;
                self.left = self.left.saturating_sub(ma * 1000 / 60);
                let b = cell((self.left / 1000) as u16);
                self.d.tick(self.ms, self.time(), &b, usb, on);
            }
        }
        fn estimate(&self) -> Option<(u16, u16)> {
            self.d.estimate(self.ms, &cell((self.left / 1000) as u16))
        }
        fn percents(&self) -> Vec<Option<u8>> {
            (0..HOURS).map(|i| self.d.hour(i).map(|h| h.percent)).collect()
        }
        /// The same device `minutes` later, after a restart.
        fn again(&mut self, minutes: i64) -> Self {
            let (now, mut buf) = (self.time(), [0; SIZE]);
            let mut next = Self::new((self.left / 1000) as u16, now.unwrap() + 60 * minutes);
            next.d.read(self.d.write(self.ms, now, &mut buf).unwrap());
            next
        }
    }

    #[test]
    fn a_week_is_kept_and_no_more() {
        let mut u = Unit::new(1400, NOW);
        u.run(5 * 60 - 1, 70, WIFI, false);
        let all = u.percents();
        assert_eq!(all[..6], [Some(75), Some(80), Some(85), Some(90), Some(95), None]);
        assert!(u.d.hour(1).unwrap().was(Was::Wifi) && !u.d.hour(1).unwrap().was(Was::Used));
        u.d.note_use();
        u.run(1, 0, 0, false);
        assert!(u.d.hour(0).unwrap().was(Was::Used) && !u.d.hour(1).unwrap().was(Was::Used));
        u.run(200 * 60, 0, 0, false);
        assert!(u.percents().iter().all(|p| *p == Some(75)));
        assert!(!u.d.hour(HOURS - 1).unwrap().was(Was::Wifi));
    }

    #[test]
    fn the_time_left_is_what_the_last_day_says() {
        let mut u = Unit::new(1400, NOW);
        u.run(11, 70, 0, false);
        assert_eq!(u.estimate(), None, "one percent is not gone yet");
        u.run(9 * 60 + 49, 70, 0, false);
        // 700 left, 42 of them out of reach.
        assert_eq!(u.estimate(), Some((9, 10)));
        // What was a day ago does not count, and neither does USB.
        u.run(3 * 60, 0, 0, true);
        assert_eq!(u.estimate().unwrap().0, 9);
        u.run(30 * 60, 20, 0, false);
        let (left, over) = u.estimate().unwrap();
        assert!((1..=3).contains(&left) && over == 24, "{left} {over}");
    }

    /// Asleep the gauge counts nothing. That is no reason to promise years.
    #[test]
    fn hours_without_a_count_cost_something() {
        let mut u = Unit::new(1400, NOW);
        u.run(60, 60, 0, false);
        u.run(23 * 60, 0, 0, false);
        let plain = u.estimate().unwrap().0;
        // (60 + 23 * 2) mAh in 24 h, and 1340 - 42 are left.
        assert!((280..=300).contains(&plain), "{plain}");
        let mut u = Unit::new(1400, NOW);
        u.run(60, 60, MESH, false);
        u.run(23 * 60, 0, MESH, false);
        assert!((130..=150).contains(&u.estimate().unwrap().0));
    }

    #[test]
    fn a_gauge_that_changes_its_mind_is_no_use() {
        let mut u = Unit::new(1000, NOW);
        u.run(30, 0, 0, false);
        u.left -= 400_000;
        u.run(30, 0, 0, false);
        u.left += 300_000;
        u.run(30, 0, 0, false);
        assert_eq!(u.estimate(), None);
        // One that believes in another cell says nothing about what is left.
        let mut d = Drain::default();
        for i in 0..300 {
            let b = Battery { percent: 50, millivolts: 3800, ..Battery::default() };
            d.tick(i * MIN, Some(NOW), &b, false, 0);
            assert_eq!(d.estimate(i * MIN, &b), None);
        }
    }

    #[test]
    fn a_restart_leaves_a_gap_as_long_as_it_was() {
        let mut u = Unit::new(1400, NOW);
        u.run(3 * 60 + 10, 70, WIFI, false);
        let before = u.percents();
        // In the same hour it goes on.
        let mut v = u.again(5);
        v.run(1, 0, 0, false);
        assert_eq!(v.percents()[..5], before[..5]);
        assert!(v.d.hour(0).unwrap().was(Was::Wifi));
        v.run(43, 0, 0, false);
        assert_eq!(v.percents()[1], before[1]);
        v.run(1, 0, 0, false);
        assert_eq!(v.percents()[2], before[1]);
        // Five hours later there are four that nobody knows.
        let mut v = u.again(5 * 60);
        v.run(1, 0, 0, false);
        assert_eq!(v.percents()[1..5], [None; 4]);
        assert_eq!(v.percents()[5..9], before[..4]);
        // A month later none is left.
        let mut v = u.again(30 * 24 * 60);
        v.run(1, 0, 0, false);
        assert!(v.percents()[1..].iter().all(Option::is_none));
    }

    #[test]
    fn without_a_clock_the_old_hours_wait() {
        let mut u = Unit::new(1400, NOW);
        u.run(3 * 60, 70, 0, false);
        let before = u.percents();
        let mut v = u.again(600);
        v.knows = false;
        v.run(150, 0, 0, false);
        assert_eq!(v.percents()[..4], [Some(85), Some(85), Some(85), None]);
        assert!(v.d.write(v.ms, None, &mut [0; SIZE]).is_none());
        v.knows = true;
        v.run(1, 0, 0, false);
        assert_eq!(v.percents()[3..12], [None; 9]);
        assert_eq!(v.percents()[12..15], before[..3]);
        // The clock stands before what was kept: one of them is wrong.
        let mut v = u.again(-600);
        v.run(1, 0, 0, false);
        assert!(v.percents()[1..].iter().all(Option::is_none));
    }

    #[test]
    fn damage_does_no_harm() {
        let mut u = Unit::new(1400, NOW);
        u.run(300, 70, 0, false);
        let mut buf = [0; SIZE];
        assert!(u.d.write(u.ms, u.time(), &mut buf).is_some());
        let mut seed = 7u32;
        for round in 0..3000 {
            let mut b = buf;
            for _ in 0..=round % 5 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                b[seed as usize % SIZE] = (seed >> 24) as u8;
            }
            let mut v = Unit::new(900, NOW + i64::from(seed % 100_000));
            v.d.read(&b[..SIZE - round % 3]);
            v.run(70, 100, 0xff, round % 2 == 0);
            assert!(v.percents().iter().flatten().all(|p| *p <= 100));
            _ = v.estimate();
        }
    }
}

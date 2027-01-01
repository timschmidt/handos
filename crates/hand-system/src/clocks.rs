//! What rings: the clock's own alarms, its timer, and the alarms that
//! programs have set. Those of events and tasks are the organiser's;
//! [`Joined::rings`] joins them all.
//!
//! The alarms of the clock are settings and lie in flash, and so does the end
//! of the timer: it goes on after a restart, and rings late if it was over
//! meanwhile. The stopwatch is gone then. Both count the time in which the
//! device slept, by its clock: when that goes ahead of the milliseconds since
//! the start, the difference is added. One that is put forward by hand cannot
//! be told from that.

use crate::bare::Rest;
use crate::joined::Joined;
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::services::*;
use hand_apps::strings::Strings;
use hand_ui::Str;

const DAY: i64 = 86_400;
/// One that comes while another rings waits so long for the owner's answer.
const TURN_MS: u64 = 60_000;
/// An alarm for one day that was missed by more than this, because the device
/// was off, does not ring any more.
pub(crate) const LATE: i64 = 3600;
const LAPS: usize = 32;
/// As many can wait after a snooze.
const SNOOZED: usize = 4;

/// Something that rings.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Ring {
    /// Seconds since 1970.
    at: i64,
    title: Str<48>,
    note: Str<48>,
    /// The id of an alarm of the clock.
    wake: Option<u32>,
}

/// Where the next one comes from.
#[derive(Clone, Copy)]
enum From {
    Snoozed(usize),
    Wake(usize),
    Timer,
    Program,
}

/// See the [module's](self) description.
#[derive(Default)]
pub(crate) struct Clocks {
    /// The alarms of the clock have rung up to here; 0 before the time is
    /// known.
    rung: i64,
    ringing: Option<Ring>,
    snoozed: [Option<Ring>; SNOOZED],
    /// What belongs to the alarm that Undo would bring back.
    thrown: Option<Ring>,
    /// Milliseconds since the start, with those of sleep; what the caller
    /// said last, and the clock then.
    ms: u64,
    told: (u64, i64),
    /// Something rings since then, whoever it belongs to.
    since: u64,
    /// The whole length in seconds, what is left in ms, and since when it
    /// runs.
    timer: (u32, u64, Option<u64>),
    /// The end of a timer that ran before the restart, until the time is
    /// known.
    resume: Option<i64>,
    /// The ms before the last start, and that start.
    watch: (u64, Option<u64>),
    /// Length and end of each lap, in tenths.
    laps: [(u32, u32); LAPS],
    lap_count: usize,
}

impl Clocks {
    /// The timer as it goes to flash: the whole length, what is left in ms if
    /// it stands still, and its end if it runs.
    pub fn timer_bytes(&self, utc: i64) -> [u8; 16] {
        let left = self.left();
        // Without a clock nobody knows how long the restart takes.
        let end = if self.timer.2.is_some() && utc > 0 { utc + left.div_ceil(1000) as i64 } else { 0 };
        let end = self.resume.unwrap_or(end);
        let mut out = [0; 16];
        out[..4].copy_from_slice(&self.timer.0.to_le_bytes());
        // Of one that runs only the end counts, or it would be written anew
        // with each setting.
        let left = if end == 0 { left as u32 } else { 0 };
        out[4..8].copy_from_slice(&left.to_le_bytes());
        out[8..].copy_from_slice(&end.to_le_bytes());
        out
    }

    pub fn load_timer(&mut self, b: &[u8; 16]) {
        let (&[a, b, c, d, e, f, g, h], end) = b.split_first_chunk().unwrap_or((&[0; 8], &[]));
        let end = <[u8; 8]>::try_from(end).map_or(0, i64::from_le_bytes);
        self.timer = (u32::from_le_bytes([a, b, c, d]), u32::from_le_bytes([e, f, g, h]).into(), None);
        self.resume = (end > 0).then_some(end);
    }

    pub fn set_time(&mut self, utc: i64, ms: u64) {
        let awake = ms.saturating_sub(self.told.0);
        let gone = if self.told.1 > 0 { (utc - self.told.1) * 1000 } else { 0 };
        // The clock counts whole seconds; more than a day is a correction.
        let slept = (1000 + awake as i64..DAY * 1000).contains(&gone);
        self.ms += if slept { gone as u64 } else { awake };
        self.told = (ms, utc);
        if let Some(end) = self.resume.take_if(|_| utc > 0) {
            // Of a wrong clock the timer makes no more than it was.
            let left = (end - utc).clamp(0, self.timer.0.into()) as u64;
            (self.timer.1, self.timer.2) = (left * 1000, Some(self.ms));
        }
        // What should have rung while the device was off is over, and after
        // the clock was put back nothing rings twice for a small step.
        if self.rung == 0 || utc < self.rung - LATE {
            self.rung = utc;
        }
    }

    /// Milliseconds that the timer has left.
    fn left(&self) -> u64 {
        self.timer.1.saturating_sub(self.timer.2.map_or(0, |t| self.ms - t))
    }

    pub fn timer(&self) -> Timer {
        let left = self.left().div_ceil(1000) as u32;
        Timer { all: self.timer.0, left, running: self.timer.2.is_some() }
    }

    pub fn start_timer(&mut self, seconds: u32) {
        self.resume = None;
        self.timer = (seconds, u64::from(seconds) * 1000, (seconds > 0).then_some(self.ms));
    }

    pub fn pause_timer(&mut self, pause: bool) {
        let left = self.left();
        (self.timer.1, self.timer.2) = (left, (!pause && left > 0).then_some(self.ms));
    }

    fn tenths(&self) -> u32 {
        ((self.watch.0 + self.watch.1.map_or(0, |t| self.ms - t)) / 100) as u32
    }

    pub fn stopwatch(&self) -> Stopwatch {
        Stopwatch { tenths: self.tenths(), running: self.watch.1.is_some(), laps: self.lap_count }
    }

    pub fn lap(&self, i: usize) -> (u32, u32) {
        self.laps[..self.lap_count].get(i).copied().unwrap_or_default()
    }

    pub fn run_stopwatch(&mut self, run: bool) {
        let gone = self.watch.0 + self.watch.1.map_or(0, |t| self.ms - t);
        self.watch = (gone, run.then_some(self.ms));
    }

    /// After the last place nothing more is noted.
    pub fn add_lap(&mut self) {
        let now = self.tenths();
        let last = self.lap_count.checked_sub(1).map_or(0, |i| self.laps[i].1);
        if let Some(l) = self.laps.get_mut(self.lap_count) {
            *l = (now - last, now);
            self.lap_count += 1;
        }
    }

    pub fn reset_stopwatch(&mut self) {
        (self.watch, self.lap_count) = ((0, None), 0);
    }
}

impl Clocks {
    fn snoozed(&mut self, id: u32) -> Option<&mut Option<Ring>> {
        self.snoozed.iter_mut().find(|r| r.is_some_and(|r| r.wake == Some(id)))
    }
}

/// The alarms of the clock, as the screens change them.
impl<F: NorFlash, R: Rest> Joined<'_, F, R> {
    fn moment(&self, at: i64) -> Moment {
        self.organiser.moment_at(u32::try_from(at).unwrap_or(0))
    }

    pub(crate) fn wake_shown(&self, i: usize) -> Option<Wake> {
        let w = self.rest.wake(i)?;
        let again = self.clocks.snoozed.iter().flatten().find(|r| r.wake == Some(w.id));
        Some(Wake { again: again.map(|r| self.moment(r.at).minute), ..w })
    }

    /// One that comes back begins now: what it would have rung today is over.
    fn begin_wake(&mut self, w: &Wake) -> Wake {
        if w.on && w.days & 0x7f != 0 {
            self.clocks.rung = self.organiser.utc().into();
        }
        self.setting_changed();
        self.wake_of(w)
    }

    pub(crate) fn change_wake(&mut self, i: usize, w: &Wake) {
        let old = self.rest.wake(i).unwrap_or_default();
        if let Some(r) = self.clocks.snoozed(old.id) {
            match r {
                Some(r) if w.again.is_some() => r.title = title(self.words, w),
                r => *r = None,
            }
        }
        // A new name alone does not make it begin anew.
        let same = (old.minute, old.days, old.day, old.on) == (w.minute, w.days, w.day, w.on);
        let w = if same { *w } else { self.begin_wake(w) };
        self.rest.set_wake(i, &w);
        self.setting_changed();
    }

    pub(crate) fn make_wake(&mut self, w: &Wake) -> Option<u32> {
        let w = self.begin_wake(w);
        self.rest.add_wake(&w)
    }

    pub(crate) fn throw_wake(&mut self, i: usize) {
        let Some(w) = self.rest.wake(i) else { return };
        self.clocks.thrown = self.clocks.snoozed(w.id).and_then(Option::take);
        self.rest.trash_wake(i);
        self.setting_changed();
    }

    /// It is as if nothing had been: what would have rung meanwhile does now.
    pub(crate) fn unthrow_wake(&mut self) {
        self.rest.restore_wake();
        if let Some(r) = self.clocks.thrown.take() {
            self.put_off(r);
        }
        self.setting_changed();
    }

    pub(crate) fn wake_rings(&self, i: usize) -> Option<Moment> {
        if !self.rest.knows_time() {
            return None;
        }
        let w = self.rest.wake(i)?;
        let again = self.clocks.snoozed.iter().flatten().find(|r| r.wake == Some(w.id)).map(|r| r.at);
        let now = self.organiser.utc().into();
        let next = self.wake_at(&w, now).filter(|t| w.on && *t > now);
        again.into_iter().chain(next).min().map(|t| self.moment(t))
    }

    /// One that nobody has room for takes the place of the last.
    fn put_off(&mut self, r: Ring) {
        let all = &mut self.clocks.snoozed;
        let free = all.iter().position(Option::is_none).unwrap_or(SNOOZED - 1);
        all[free] = Some(r);
    }
}

fn title(words: &Strings, w: &Wake) -> Str<48> {
    if w.name.trim().is_empty() { words.alarm_word.into() } else { w.name }
}

impl<F: NorFlash, R: Rest> Joined<'_, F, R> {
    /// The time has become known. An alarm that was made before is for the
    /// next time that it is that late.
    pub(crate) fn date_wakes(&mut self) {
        for i in 0.. {
            let Some(w) = self.rest.wake(i) else { break };
            if w.on && w.days & 0x7f == 0 && !(Moment { day: w.day, minute: w.minute }).is_known() {
                let w = self.wake_of(&w);
                self.rest.set_wake(i, &w);
                self.setting_changed();
            }
        }
    }

    /// The owner is in another zone. An alarm keeps its time of day; one that
    /// rings once, and whose time the change has put into the past, is for the
    /// next time that it is that late.
    pub(crate) fn move_wakes(&mut self) {
        self.clocks.rung = self.organiser.utc().into();
        for i in 0.. {
            let Some(w) = self.rest.wake(i) else { break };
            let new = self.wake_of(&w);
            if new != w {
                self.rest.set_wake(i, &new);
                self.setting_changed();
            }
        }
    }

    /// When an alarm of the clock rings next after `after`, in seconds since
    /// 1970. For one that rings once: its time, also if that is over.
    fn wake_at(&self, w: &Wake, after: i64) -> Option<i64> {
        let at = |day: Day| self.organiser.utc_at(i64::from(day) * DAY + i64::from(w.minute) * 60).ok();
        if w.days & 0x7f == 0 {
            return at(w.day);
        }
        let today = self.organiser.moment_at(u32::try_from(after).ok()?).day;
        // Day 0 was a Thursday.
        let days = (today..today + 8).filter(|d| w.days >> (d + 3).rem_euclid(7) & 1 != 0);
        days.filter_map(at).find(|t| *t > after)
    }

    /// What stands below the alarm of an app.
    fn app_note(&self, name: &str) -> Str<48> {
        hand_ui::text!("{name}, {}", self.words.an_app)
    }

    /// The app of this name is gone: what of it was put off does not ring.
    pub(crate) fn forget_snoozed(&mut self, name: &str) {
        let note = self.app_note(name);
        for r in &mut self.clocks.snoozed {
            _ = r.take_if(|r| r.wake.is_none() && r.note == note);
        }
    }

    /// The next one of those that this module knows.
    fn next_ring(&self) -> Option<(Ring, From)> {
        let c = &self.clocks;
        let mut next: Option<(Ring, From)> = None;
        let mut offer = |r: Ring, from| {
            if next.is_none_or(|n| r.at < n.0.at) {
                next = Some((r, from));
            }
        };
        let none = Ring { at: 0, title: Str::new(), note: Str::new(), wake: None };
        for (i, r) in c.snoozed.iter().enumerate().filter_map(|(i, r)| Some((i, (*r)?))) {
            offer(r, From::Snoozed(i));
        }
        if self.rest.knows_time() && c.rung != 0 {
            for (i, w) in (0..).map_while(|i| Some((i, self.rest.wake(i)?))).filter(|w| w.1.on) {
                if let Some(at) = self.wake_at(&w, c.rung) {
                    offer(Ring { at, title: title(self.words, &w), wake: Some(w.id), ..none }, From::Wake(i));
                }
            }
            if let Some((name, at, text)) = self.rune.next_bell(false) {
                // Whatever the text says, HandOS says whose it is.
                offer(Ring { at, title: text.as_str().into(), note: self.app_note(&name), wake: None }, From::Program);
            }
        }
        if c.timer.2.is_some() {
            let at = i64::from(self.organiser.utc()) + c.left().div_ceil(1000) as i64;
            offer(Ring { at, title: self.words.timer_over.into(), ..none }, From::Timer);
        }
        next
    }

    /// Whether something begins to ring now. Use this and not the
    /// organiser's own; the shell must hear
    /// [`Notice::Alarm`](hand_apps::Notice::Alarm) then.
    pub fn rings(&mut self) -> bool {
        let busy = self.clocks.ringing.is_some() || self.organiser.is_ringing();
        if busy && self.ms.saturating_sub(self.clocks.since) < TURN_MS {
            return false;
        }
        let now = i64::from(self.organiser.utc());
        while let Some((ring, from)) = self.next_ring().filter(|r| r.0.at <= now) {
            let mut over = false;
            match from {
                From::Snoozed(i) => self.clocks.snoozed[i] = None,
                From::Timer => {
                    (self.clocks.timer.1, self.clocks.timer.2) = (0, None);
                    self.setting_changed();
                }
                From::Program => self.rune.drop_alarm(),
                From::Wake(i) => {
                    if let Some(w) = self.rest.wake(i).filter(|w| w.days & 0x7f == 0) {
                        over = ring.at < now - LATE;
                        self.rest.set_wake(i, &Wake { on: false, ..w });
                        self.setting_changed();
                    } else {
                        // Of several days that were missed, one rings.
                        self.clocks.rung = now;
                    }
                }
            }
            if !over {
                self.organiser.stop_alarm();
                (self.clocks.ringing, self.clocks.since) = (Some(ring), self.ms);
                return true;
            }
        }
        if self.organiser.rings() {
            (self.clocks.ringing, self.clocks.since) = (None, self.ms);
            return true;
        }
        false
    }

    /// The next time, in seconds since 1970, at which the device must be
    /// awake: something rings, or a program wants to run.
    #[must_use]
    pub fn next_alarm(&self) -> Option<i64> {
        let now = i64::from(self.organiser.utc());
        // One that is due already waits for something else to end.
        let wake = self.rune.next_bell(true).map(|b| if b.1 <= now { now + 60 } else { b.1 });
        let all = [self.organiser.next_alarm(), self.next_ring().map(|r| r.0.at), wake];
        all.into_iter().flatten().min()
    }

    /// For the screens: what rings, or else what rings next.
    pub(crate) fn alarm_shown(&self) -> Option<Alarm> {
        if self.organiser.is_ringing() {
            return self.organiser.alarm();
        }
        let ring = self.clocks.ringing.or_else(|| {
            let first = self.organiser.next_alarm();
            self.next_ring().map(|r| r.0).filter(|r| first.is_none_or(|t| r.at < t))
        });
        let Some(r) = ring else { return self.organiser.alarm() };
        let at = DateTime::at(self.organiser.moment_at(u32::try_from(r.at).unwrap_or(0)));
        Some(Alarm { at, title: r.title, note: r.note, ..Alarm::default() })
    }

    pub(crate) fn snooze_shown(&mut self, minutes: u16) {
        let now = i64::from(self.organiser.utc());
        match self.clocks.ringing.take() {
            Some(r) => self.put_off(Ring { at: now + i64::from(minutes) * 60, ..r }),
            None => self.organiser.snooze(minutes),
        }
    }

    pub(crate) fn stop_shown(&mut self) {
        if self.clocks.ringing.take().is_none() {
            self.organiser.stop_alarm();
        }
    }

    /// One that rings once and is turned on rings the next time it is that
    /// late.
    pub(crate) fn wake_of(&self, w: &Wake) -> Wake {
        let now = i64::from(self.organiser.utc());
        if !w.on || w.days & 0x7f != 0 || self.wake_at(w, now).is_none_or(|t| t > now) {
            return *w;
        }
        let here = self.organiser.moment_at(self.organiser.utc());
        Wake { day: here.day + i32::from(w.minute <= here.minute), ..*w }
    }
}

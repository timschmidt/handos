//! When the drive ends by itself, and what is at the other end of a cable.

/// Why the computer has the card no more.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum End {
    /// The computer has ejected the drive.
    Ejected,
    /// The owner of the device wanted it.
    Asked,
    /// The device was locked.
    Locked,
    /// No computer came.
    Nobody,
    /// It sleeps or has gone, with the cable still in.
    Silent,
    /// The cable was pulled.
    Unplugged,
    /// The time that was set for a trial is over.
    TimeUp,
    /// There was no way to begin.
    Failed,
}

/// How long to wait, in milliseconds.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// For the first computer.
    pub first: u64,
    /// For one that was there. A drive that nobody uses may be put to sleep.
    pub silent: u64,
    /// For all of it, whatever happens. Only for trials.
    pub all: Option<u64>,
}

impl Limits {
    pub const USUAL: Self = Self { first: 60_000, silent: 120_000, all: None };
}

/// The cable counts as pulled after so long without power: a plug can be loose.
const LOOSE: u64 = 2_000;
/// The computer gets so long to see that the drive is empty, before it goes.
const FAREWELL: u64 = 1_000;

/// Decides when it is over.
#[derive(Debug)]
pub struct Judge {
    limits: Limits,
    /// Of the first look.
    began: Option<u64>,
    /// When a computer was last there.
    seen: Option<u64>,
    powered: u64,
    ejected: Option<u64>,
}

impl Judge {
    #[must_use]
    pub const fn new(limits: Limits) -> Self {
        Self { limits, began: None, seen: None, powered: 0, ejected: None }
    }

    /// `now` in milliseconds; whether the cable has power, a computer uses the
    /// drive, and it has ejected it.
    pub fn step(&mut self, now: u64, has_power: bool, is_used: bool, is_ejected: bool) -> Option<End> {
        if self.began.is_none() {
            (self.began, self.powered) = (Some(now), now);
        }
        let over = |since: u64, limit: u64| now.saturating_sub(since) >= limit;
        if has_power {
            self.powered = now;
        }
        if is_used {
            self.seen = Some(now);
        }
        if is_ejected {
            self.ejected.get_or_insert(now);
        }
        let began = self.began.unwrap_or(now);
        if self.ejected.is_some_and(|t| over(t, FAREWELL)) {
            Some(End::Ejected)
        } else if over(self.powered, LOOSE) {
            Some(if is_ejected { End::Ejected } else { End::Unplugged })
        } else if self.limits.all.is_some_and(|all| over(began, all)) {
            Some(End::TimeUp)
        } else {
            match self.seen {
                None => over(began, self.limits.first).then_some(End::Nobody),
                Some(t) => over(t, self.limits.silent).then_some(End::Silent),
            }
        }
    }
}

/// What has changed at the cable.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Link {
    /// A computer is there, for the first time since the cable was put in.
    Computer,
    /// The cable is out.
    Unplugged,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Cable {
    /// It is in, and [`Link::Computer`] was told or need not be.
    Told,
    /// It is in, and nobody has said anything yet.
    Quiet,
    /// It had no power at the last look.
    Loose {
        told: bool,
    },
    Out,
}

/// Tells a computer from a charger, which gives power and is silent. Look about
/// once a second.
#[derive(Clone, Debug)]
pub struct Arrival {
    cable: Cable,
    signs: u32,
}

impl Default for Arrival {
    fn default() -> Self {
        Self::new()
    }
}

impl Arrival {
    /// A cable that is in at the start is not told: after a restart the device
    /// goes on where it was.
    #[must_use]
    pub const fn new() -> Self {
        Self { cable: Cable::Told, signs: 0 }
    }

    /// `signs` is a number that only a computer changes, such as that of the
    /// frames on the bus.
    pub fn step(&mut self, has_power: bool, signs: u32) -> Option<Link> {
        let has_spoken = core::mem::replace(&mut self.signs, signs) != signs;
        let (next, news) = match (self.cable, has_power) {
            (Cable::Told | Cable::Loose { told: true }, true) => (Cable::Told, None),
            // What is heard together with the power may be older than the cable.
            (Cable::Out, true) => (Cable::Quiet, None),
            (Cable::Quiet | Cable::Loose { told: false }, true) if has_spoken => (Cable::Told, Some(Link::Computer)),
            (Cable::Quiet | Cable::Loose { .. }, true) => (Cable::Quiet, None),
            (Cable::Told, false) => (Cable::Loose { told: true }, None),
            (Cable::Quiet, false) => (Cable::Loose { told: false }, None),
            (Cable::Loose { .. }, false) => (Cable::Out, Some(Link::Unplugged)),
            (Cable::Out, false) => (Cable::Out, None),
        };
        self.cable = next;
        news
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits::USUAL;

    /// Looks every quarter of a second from `from` until it is over.
    fn ends(j: &mut Judge, from: u64, look: impl Fn(u64) -> (bool, bool, bool)) -> (u64, End) {
        (from..from + 1_000_000)
            .step_by(250)
            .find_map(|t| {
                let (power, used, ejected) = look(t);
                j.step(t, power, used, ejected).map(|e| (t - from, e))
            })
            .expect("it never ends")
    }

    #[test]
    fn it_never_waits_for_ever() {
        let new = || Judge::new(LIMITS);
        // The clock of the device is anywhere.
        for from in [0, 5_000_000] {
            assert_eq!(ends(&mut new(), from, |_| (true, false, false)), (LIMITS.first, End::Nobody));
            assert_eq!(ends(&mut new(), from, |_| (false, false, false)), (LOOSE, End::Unplugged));
            // It was there for five minutes and slept then.
            let sleeps = |t: u64| (true, t <= from + 300_000, false);
            assert_eq!(ends(&mut new(), from, sleeps), (300_000 + LIMITS.silent, End::Silent));
            // It came too late for the first limit, if it had been used before.
            let pulled = |t: u64| (t <= from + 10_000, t <= from + 10_000, false);
            assert_eq!(ends(&mut new(), from, pulled), (10_000 + LOOSE, End::Unplugged));
        }
        let limits = Limits { all: Some(20_000), ..LIMITS };
        assert_eq!(ends(&mut Judge::new(limits), 0, |_| (true, true, false)), (20_000, End::TimeUp));
    }

    #[test]
    fn a_computer_that_works_is_left_alone() {
        let mut j = Judge::new(LIMITS);
        for t in (0..24 * 3_600_000u64).step_by(1000) {
            // Power and bus may fail for a moment.
            assert_eq!(j.step(t, t % 7_000 != 0, t % 11_000 != 0, false), None, "{t}");
        }
    }

    #[test]
    fn ejecting_ends_it_soon() {
        let mut j = Judge::new(LIMITS);
        assert_eq!(ends(&mut j, 0, |t| (true, true, t >= 5_000)), (5_000 + FAREWELL, End::Ejected));
        // Whoever ejects and pulls the cable at once has done it right.
        let mut j = Judge::new(LIMITS);
        assert_eq!(ends(&mut j, 0, |t| (t < 5_000, t < 5_000, t >= 5_000)).1, End::Ejected);
    }

    #[test]
    fn a_computer_is_told_once_for_each_cable() {
        let mut a = Arrival::new();
        for n in 0..20 {
            assert_eq!(a.step(true, n), None, "it was in at the start");
        }
        assert_eq!(a.step(false, 20), None);
        assert_eq!(a.step(true, 25), None, "only loose");
        assert_eq!(a.step(false, 25), None);
        assert_eq!(a.step(false, 25), Some(Link::Unplugged));
        assert_eq!(a.step(false, 25), None);
        // A charger.
        for _ in 0..100 {
            assert_eq!(a.step(true, 25), None);
        }
        assert_eq!(a.step(true, 26), Some(Link::Computer));
        for n in 27..60 {
            assert_eq!(a.step(true, n), None);
        }
        assert_eq!((a.step(false, 60), a.step(false, 60)), (None, Some(Link::Unplugged)));
        assert_eq!((a.step(true, 61), a.step(true, 62)), (None, Some(Link::Computer)));
    }
}

//! Whose time the clock takes.
//!
//! Time decides which certificates are good, and the answers of time servers
//! are not signed: whoever runs a Wi-Fi can give any time. So:
//!
//! - **What the owner or the satellites say counts at once.**
//! - **What servers say counts if the clock had none,** or if it could be true:
//!   if the clock may be that far off by now, and a minute more. So a clock
//!   that was right stays right, and lies move it by a minute a day.
//! - **Servers that are farther off** are not believed the first time. The
//!   receiver looks, if it may, and other servers are asked half an hour later.
//!   If those say the same, the owner is asked, once. This is also the way out
//!   for a clock whose first time was a lie.
//! - **Nothing is before the day on which the firmware was built.**
//!
//! After a no, or a question that was closed, servers have to fit the clock
//! until the owner or the satellites have set it again.

use crate::bare::Source;

/// Seconds that servers may be off besides what the clock and they may be.
const SPARE: u64 = 60;

/// What becomes of a time from the network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Set the clock.
    Take,
    /// Ask other servers in half an hour; the receiver is wanted now.
    Doubt,
    /// Not taken, and nothing else to do.
    Leave,
}

/// A clock that goes, or a time that somebody tells: seconds since 1970, and
/// how many it may be off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reading {
    pub at: i64,
    pub doubt: u64,
}

/// What is known about the clock besides its time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trust {
    pub by: Source,
    /// The owner was asked and did not want the servers' time.
    refused: bool,
    /// Servers were so many seconds ahead of the clock, too many to believe.
    far: Option<i64>,
    /// The owner is asked about them.
    asks: bool,
}

const REFUSED: u32 = 1 << 8;

impl Trust {
    pub const NEW: Self = Self { by: Source::Hand, refused: false, far: None, asks: false };

    /// The owner or the satellites have set the clock.
    #[must_use]
    pub fn proven(by: Source) -> Self {
        Self { by, ..Self::NEW }
    }

    /// Servers agree on `told`. `clock` is ours, if it has a time, and
    /// `earliest` the day of the build.
    pub fn network(&mut self, clock: Option<Reading>, told: Reading, earliest: i64) -> Verdict {
        if told.at < earliest {
            return Verdict::Leave;
        }
        let ahead = clock.map_or(0, |c| told.at.saturating_sub(c.at));
        let near =
            |ahead: i64, doubt: u64| ahead.unsigned_abs() <= doubt.saturating_add(told.doubt.saturating_add(SPARE));
        if clock.is_none_or(|c| near(ahead, c.doubt)) {
            *self = Self { by: Source::Network, refused: self.refused && clock.is_some(), ..Self::NEW };
            return Verdict::Take;
        }
        if self.refused {
            return Verdict::Leave;
        }
        // Who has set the clock by hand and wants the network's time now need
        // not wait for it.
        let again = self.far.is_some_and(|f| near(ahead.saturating_sub(f), told.doubt));
        if self.asks && !again {
            return Verdict::Leave;
        }
        self.asks |= again || self.by == Source::Hand;
        self.far = Some(ahead);
        if self.asks { Verdict::Leave } else { Verdict::Doubt }
    }

    /// Servers contradict the clock, and nobody has said yet who is right.
    #[must_use]
    pub fn doubts(&self) -> bool {
        self.far.is_some()
    }

    /// The owner is to be asked whether the clock should go forward by so many
    /// seconds.
    #[must_use]
    pub fn question(&self) -> Option<i64> {
        self.far.filter(|_| self.asks)
    }

    /// What they said. Set the clock forward by the result.
    pub fn answer(&mut self, yes: bool) -> Option<i64> {
        let far = self.question()?;
        *self = if yes { Self::proven(Source::Network) } else { Self { by: self.by, refused: true, ..Self::NEW } };
        yes.then_some(far)
    }

    /// For the memory that outlives a restart.
    #[must_use]
    pub fn to_word(self) -> u32 {
        self.by as u32 | if self.refused { REFUSED } else { 0 }
    }

    /// An open question is not kept: the servers are asked again soon.
    #[must_use]
    pub fn of_word(w: u32) -> Self {
        let all = [Source::Hand, Source::Network, Source::Gps];
        let by = all.into_iter().find(|s| *s as u32 == w & 0xff).unwrap_or_default();
        Self { by, refused: w & REFUSED != 0, ..Self::NEW }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The day of the build, and some time later.
    const BUILT: i64 = 1_798_600_000;
    const NOW: i64 = BUILT + 5_000_000;
    const DAY: i64 = 86_400;
    const YEAR: i64 = 365 * DAY;

    fn r(at: i64, doubt: u64) -> Reading {
        Reading { at, doubt }
    }

    fn net(t: &mut Trust, clock: Reading, told: i64) -> Verdict {
        t.network(Some(clock), r(told, 1), BUILT)
    }

    #[test]
    fn the_first_time_is_taken_and_none_before_the_build() {
        let mut t = Trust::NEW;
        assert_eq!(t.network(None, r(BUILT - 1, 1), BUILT), Verdict::Leave);
        assert_eq!(t.network(None, r(NOW, 1), BUILT), Verdict::Take);
        assert_eq!(t.by, Source::Network);
        // Nor with a clock that is so old.
        assert_eq!(net(&mut t, r(BUILT, 1), BUILT - 1), Verdict::Leave);
        assert!(!t.doubts());
    }

    /// A lie came first. The way back costs one question.
    #[test]
    fn a_first_time_that_was_a_lie_does_not_stay() {
        let mut t = Trust::NEW;
        t.network(None, r(NOW + YEAR, 1), BUILT);
        assert_eq!(net(&mut t, r(NOW + YEAR, 1), NOW), Verdict::Doubt);
        assert!(t.doubts() && t.question().is_none(), "the receiver may know it");
        assert_eq!(net(&mut t, r(NOW + YEAR + 1800, 1), NOW + 1800), Verdict::Leave);
        assert_eq!(t.question(), Some(-YEAR));
        assert_eq!(t.answer(true), Some(-YEAR));
        assert_eq!((t, t.answer(true)), (Trust::proven(Source::Network), None));
        assert_eq!(net(&mut t, r(NOW, 1), NOW + 30), Verdict::Take);
    }

    #[test]
    fn a_lie_does_not_move_a_clock_that_is_right() {
        for by in [Source::Network, Source::Gps] {
            let mut t = Trust::proven(by);
            for lie in [NOW - DAY, NOW + YEAR, NOW - 3 * DAY, NOW + 100] {
                assert_eq!(net(&mut t, r(NOW, 4), lie), Verdict::Doubt, "{by:?} {lie}");
                assert_eq!((t.by, t.question()), (by, None), "each says something else");
            }
            // The truth, or the satellites, end the doubt.
            assert_eq!(net(&mut t, r(NOW, 4), NOW + 1), Verdict::Take);
            assert!(!t.doubts());
        }
    }

    #[test]
    fn a_no_is_heard() {
        let mut t = Trust::proven(Source::Gps);
        net(&mut t, r(NOW, 4), NOW + YEAR);
        net(&mut t, r(NOW, 4), NOW + YEAR);
        // While the question waits, others do not change it.
        assert_eq!(net(&mut t, r(NOW, 4), NOW + 2 * YEAR), Verdict::Leave);
        assert_eq!((t.question(), t.answer(false)), (Some(YEAR), None));
        // Not once more, also after a restart, and small steps go on.
        let mut t = Trust::of_word(t.to_word());
        for told in [NOW + YEAR, NOW + YEAR, NOW - DAY, NOW - DAY] {
            assert_eq!(net(&mut t, r(NOW, 4), told), Verdict::Leave);
            assert!(t.question().is_none() && !t.doubts());
        }
        assert_eq!(net(&mut t, r(NOW, 4), NOW + 20), Verdict::Take);
        assert_eq!(net(&mut t, r(NOW, 4), NOW + YEAR), Verdict::Leave);
        // Until somebody who knows has set it.
        let mut t = Trust::proven(Source::Gps);
        assert_eq!(net(&mut t, r(NOW, 4), NOW + YEAR), Verdict::Doubt);
    }

    /// Switched off for a month a clock may be off by a twentieth of it, and
    /// after a year with its crystal alone by half an hour.
    #[test]
    fn an_honest_clock_needs_no_question() {
        for (doubt, off) in [(30 * DAY / 20, 30 * DAY / 25), (YEAR / 20_000, YEAR / 25_000)] {
            for by in [Source::Hand, Source::Network, Source::Gps] {
                let mut t = Trust::proven(by);
                assert_eq!(net(&mut t, r(NOW - off, doubt as u64), NOW), Verdict::Take, "{by:?}");
            }
        }
    }

    #[test]
    fn who_set_it_by_hand_and_wants_the_network_is_asked_at_once() {
        let mut t = Trust::proven(Source::Hand);
        assert_eq!(net(&mut t, r(NOW, 60), NOW + DAY), Verdict::Leave);
        assert_eq!(t.question(), Some(DAY));
    }

    #[test]
    fn over_a_restart() {
        for by in [Source::Hand, Source::Network, Source::Gps] {
            // As older firmware has written it.
            assert_eq!(Trust::of_word(by as u32), Trust::proven(by));
            assert_eq!(Trust::proven(by).to_word(), by as u32);
        }
        assert_eq!(Trust::of_word(u32::MAX).by, Source::Hand);
        let mut t = Trust::proven(Source::Gps);
        net(&mut t, r(NOW, 4), NOW + YEAR);
        assert!(!Trust::of_word(t.to_word()).doubts());
    }
}

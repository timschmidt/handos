//! Whether there is a microphone in a slot.
//!
//! Two microphones can share one data line: each speaks in its half of the clock, and a pin says which half is its own.
//! Where that pin is not connected, nobody knows before listening.

/// So long the filters and the microphone need to come to rest.
const SETTLE_MS: u32 = 120;
/// And so long is listened to.
const LISTEN_MS: u32 = 80;
/// The noise of a real microphone is louder than this, also in a silent room; an idle line gives zeros.
const NOTHING: u16 = 1;

/// Looks at the first sound of a slot, which is not to be recorded.
#[derive(Clone, Copy, Debug)]
pub struct Probe {
    skip: u32,
    left: u32,
    loudest: u16,
}

impl Probe {
    #[must_use]
    pub const fn new(rate: u32) -> Self {
        Self { skip: rate / 1000 * SETTLE_MS, left: rate / 1000 * LISTEN_MS, loudest: 0 }
    }

    /// Takes sound; how much of it was used up, and once enough was heard, whether somebody is there.
    pub fn feed(&mut self, sound: &[i16]) -> (usize, Option<bool>) {
        let skipped = sound.len().min(self.skip as usize);
        self.skip -= skipped as u32;
        let heard = (sound.len() - skipped).min(self.left as usize);
        self.left -= heard as u32;
        for s in &sound[skipped..skipped + heard] {
            self.loudest = self.loudest.max(s.unsigned_abs());
        }
        (skipped + heard, self.is_over().then_some(self.loudest > NOTHING))
    }

    /// Enough was heard.
    #[must_use]
    pub const fn is_over(&self) -> bool {
        self.skip == 0 && self.left == 0
    }

    /// The largest value that was heard.
    #[must_use]
    pub const fn loudest(&self) -> u16 {
        self.loudest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds pieces of all sizes and says how much was used up.
    fn hear(rate: u32, sound: impl Fn(usize) -> i16) -> (usize, bool) {
        let (mut p, mut at) = (Probe::new(rate), 0);
        loop {
            let piece: std::vec::Vec<i16> = (at..at + 1 + at % 700).map(&sound).collect();
            let (used, answer) = p.feed(&piece);
            at += used;
            if let Some(a) = answer {
                return (at, a);
            }
            assert_eq!(used, piece.len());
        }
    }

    #[test]
    fn a_silent_room_is_not_an_idle_line() {
        for rate in [16_000, 48_000] {
            let end = rate as usize / 5;
            // The step at the start, which the filter lets through, is no sound.
            let step = |i: usize| if i < rate as usize / 10 { i16::MIN } else { 0 };
            assert_eq!(hear(rate, step), (end, false));
            assert_eq!(hear(rate, |i| (i % 2) as i16), (end, false));
            assert_eq!(hear(rate, |i| (i * 7919 % 9) as i16 - 4), (end, true));
            assert_eq!(hear(rate, |_| i16::MIN), (end, true));
        }
    }
}

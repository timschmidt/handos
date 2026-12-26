//! One user at a time for a place in memory, on two processor cores.

use core::sync::atomic::{AtomicBool, Ordering};

/// Whoever has it has the place. Given back when it is dropped.
#[must_use]
pub struct Part(&'static AtomicBool);

impl Part {
    /// `None` while somebody else has it.
    pub fn take(of: &'static AtomicBool) -> Option<Self> {
        // Not `then_some`: a `Part` that is made and dropped again gives back
        // what belongs to somebody else.
        (!of.swap(true, Ordering::Acquire)).then(|| Self(of))
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_comes_too_late_takes_nothing_away() {
        static PLACE: AtomicBool = AtomicBool::new(false);
        let first = Part::take(&PLACE);
        assert!(first.is_some());
        for _ in 0..3 {
            assert!(Part::take(&PLACE).is_none());
        }
        drop(first);
        assert!(Part::take(&PLACE).is_some());
        assert!(Part::take(&PLACE).is_some(), "the one before was dropped");
    }

    #[test]
    fn never_two_at_once() {
        static PLACE: AtomicBool = AtomicBool::new(false);
        static INSIDE: AtomicBool = AtomicBool::new(false);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    for _ in 0..20_000 {
                        if let Some(_part) = Part::take(&PLACE) {
                            assert!(!INSIDE.swap(true, Ordering::Relaxed));
                            INSIDE.store(false, Ordering::Relaxed);
                        }
                    }
                });
            }
        });
    }
}

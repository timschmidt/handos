//! The step at the beginning of each session with a computer that takes 27 KB
//! of stack ([`hand_sync::encapsulate`]), done by a thread that has as much.
//!
//! The session runs in the thread of the interface and may be dropped at any
//! time. So it leaves here what it wants and waits, and [`Desk::keep`], a task of
//! the other thread, does it with a copy. One session at a time; what one that
//! was dropped had asked for goes to nobody.
use core::cell::RefCell;
use embassy_sync::blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs};
use embassy_sync::signal::Signal;
use embassy_time::{Duration, with_timeout};
use hand_sync::{Key, PUBLIC, SEALED, encapsulate};
use zeroize::{Zeroize, Zeroizing};

/// So long may the other thread be busy with something else, such as a
/// connection that is being made. It never is for more than a few seconds.
const TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Free,
    Asked,
    Begun,
    /// Whether it was a key.
    Done(bool),
}

struct Work {
    step: Step,
    public: [u8; PUBLIC],
    random: [u8; 32],
    sealed: [u8; SEALED],
    secret: [u8; 32],
}

/// Between the two threads, 2.4 KB. It may lie in PSRAM.
pub struct Desk {
    work: Mutex<Cs, RefCell<Work>>,
    asked: Signal<Cs, ()>,
    done: Signal<Cs, ()>,
}

impl Default for Desk {
    fn default() -> Self {
        Self::new()
    }
}

/// Whoever has asked is gone, with or without an answer.
struct Clean<'a>(&'a Desk);

impl Drop for Clean<'_> {
    fn drop(&mut self) {
        self.0.with(|w| {
            w.step = Step::Free;
            w.random.zeroize();
            w.secret.zeroize();
            // Nobody else's secrets, but nobody's business either.
            w.public.fill(0);
            w.sealed.fill(0);
        });
    }
}

impl Desk {
    #[must_use]
    pub const fn new() -> Self {
        let work =
            Work { step: Step::Free, public: [0; PUBLIC], random: [0; 32], sealed: [0; SEALED], secret: [0; 32] };
        Self { work: Mutex::new(RefCell::new(work)), asked: Signal::new(), done: Signal::new() }
    }

    fn with<T>(&self, f: impl FnOnce(&mut Work) -> T) -> T {
        self.work.lock(|w| f(&mut w.borrow_mut()))
    }

    /// `None` if this is no key, if somebody else is being served, or if the
    /// other thread does not come to it.
    pub async fn seal(&self, public: &[u8; PUBLIC], random: &[u8; 32], sealed: &mut [u8; SEALED]) -> Option<Key> {
        self.with(|w| {
            let free = w.step == Step::Free;
            if free {
                self.done.reset();
                w.step = Step::Asked;
                w.public = *public;
                w.random = *random;
            }
            free.then_some(())
        })?;
        let _clean = Clean(self);
        self.asked.signal(());
        with_timeout(TIMEOUT, self.done.wait()).await.ok()?;
        self.with(|w| {
            *sealed = w.sealed;
            (w.step == Step::Done(true)).then(|| Key::new(w.secret))
        })
    }

    /// Serves one after the other, for ever. `after` each it is time to wipe the
    /// stack that this runs on, down to where nothing is used.
    pub async fn keep(&self, mut after: impl FnMut()) {
        loop {
            self.asked.wait().await;
            if self.work() {
                after();
            }
        }
    }

    /// With a frame of its own, so that the task keeps none of it.
    #[inline(never)]
    fn work(&self) -> bool {
        let Some((public, random)) = self.with(|w| {
            let there = w.step == Step::Asked;
            if there {
                w.step = Step::Begun;
            }
            there.then(|| (w.public, Zeroizing::new(w.random)))
        }) else {
            return false;
        };
        let mut sealed = [0; SEALED];
        let secret = encapsulate(&public, &random, &mut sealed);
        self.with(|w| {
            // Otherwise whoever asked is gone, and perhaps the next one is here
            // already.
            if w.step == Step::Begun {
                w.step = Step::Done(secret.is_some());
                w.sealed = sealed;
                if let Some(s) = &secret {
                    w.secret = **s;
                }
                self.done.signal(());
            }
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};

    /// Of a key pair that belongs to nobody. Any key does here.
    fn public() -> [u8; PUBLIC] {
        // Coefficients of 12 bits, all below 3329.
        core::array::from_fn(|i| if i % 3 == 1 { 0x55 } else { i as u8 & 0x7f })
    }

    fn is_clean(d: &Desk) -> bool {
        d.with(|w| {
            w.step == Step::Free && [&w.public[..], &w.random, &w.sealed, &w.secret].concat().iter().all(|b| *b == 0)
        })
    }

    #[test]
    fn on_another_thread() {
        static DESK: Desk = Desk::new();
        static WIPED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        std::thread::spawn(|| {
            embassy_futures::block_on(DESK.keep(|| _ = WIPED.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
        });
        for i in 0..20 {
            let (mut ours, mut theirs) = ([0; SEALED], [0; SEALED]);
            let secret = embassy_futures::block_on(DESK.seal(&public(), &[i; 32], &mut ours)).unwrap();
            assert_eq!(Some(secret), encapsulate(&public(), &[i; 32], &mut theirs));
            assert!(ours == theirs && is_clean(&DESK));
        }
        // What is no key is told as well.
        assert!(embassy_futures::block_on(DESK.seal(&[0xff; PUBLIC], &[1; 32], &mut [0; SEALED])).is_none());
        // The last one may just be about to say so.
        for _ in 0..1000 {
            if WIPED.load(std::sync::atomic::Ordering::SeqCst) == 21 {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("not wiped each time");
    }

    /// One at a time; and what was asked for by one that is gone reaches nobody.
    #[test]
    fn one_at_a_time() {
        let desk = Desk::new();
        let mut cx = Context::from_waker(Waker::noop());
        let (mut a, mut b) = ([0; SEALED], [0; SEALED]);
        {
            let (public, random) = (public(), [1; 32]);
            let mut first = pin!(desk.seal(&public, &random, &mut a));
            assert!(first.as_mut().poll(&mut cx).is_pending());
            assert!(matches!(pin!(desk.seal(&public, &[2; 32], &mut b)).poll(&mut cx), Poll::Ready(None)));
        }
        // Dropped before anybody took it up.
        assert!(is_clean(&desk) && !desk.work());
        // The next one gets its own.
        let (public, random) = (public(), [3; 32]);
        let secret = {
            let mut next = pin!(desk.seal(&public, &random, &mut a));
            assert!(next.as_mut().poll(&mut cx).is_pending() && desk.work());
            let Poll::Ready(Some(secret)) = next.poll(&mut cx) else { panic!("nothing") };
            secret
        };
        assert_eq!(Some(secret), encapsulate(&public, &random, &mut b));
        assert!(a == b && is_clean(&desk));
    }

    /// The other thread is in the middle of it when the session goes and
    /// another one comes.
    #[test]
    fn what_is_late_goes_to_nobody() {
        let desk = Desk::new();
        let mut cx = Context::from_waker(Waker::noop());
        let (public, mut a) = (public(), [0; SEALED]);
        {
            let mut first = pin!(desk.seal(&public, &[1; 32], &mut a));
            assert!(first.as_mut().poll(&mut cx).is_pending());
            desk.with(|w| w.step = Step::Begun);
        }
        let mut next = pin!(desk.seal(&public, &[2; 32], &mut a));
        assert!(next.as_mut().poll(&mut cx).is_pending());
        // Here the first one's end comes, which finds another step.
        desk.with(|w| assert!(w.step == Step::Asked && w.random == [2; 32]));
        assert!(next.as_mut().poll(&mut cx).is_pending());
        assert!(desk.work());
        assert!(next.poll(&mut cx).is_ready());
    }
}

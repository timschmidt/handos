//! What a queue still has of its past.

use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::channel::Channel;
use hand_system::queue::overwrite;

/// `Finger` has no gaps, which would keep what was on the stack before.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Event {
    Key([u8; 4]),
    Finger([u8; 9]),
}
use Event::*;

type Queue = Channel<NoopRawMutex, Event, 8>;

/// How often this byte is anywhere in it.
fn count(q: &Queue, byte: u8) -> usize {
    // SAFETY: only for the test: some bytes were never written, but the box
    // comes from memory that was.
    let all = unsafe { core::slice::from_raw_parts(std::ptr::from_ref(q).cast::<u8>(), size_of::<Queue>()) };
    (0..all.len()).filter(|i| unsafe { std::ptr::read_volatile(&raw const all[*i]) } == byte).count()
}

#[test]
fn nothing_old_stays_and_nothing_new_goes() {
    for before in 0..20 {
        for waiting in 0..=8 {
            let q: Box<Queue> = unsafe {
                let mut q = Box::<Queue>::new_zeroed();
                q.write(Channel::new());
                q.assume_init()
            };
            for i in 0..before {
                q.try_send(if i % 2 == 0 { Key([0xa7; 4]) } else { Finger([0xa7; 9]) }).unwrap();
                q.try_receive().unwrap();
            }
            assert!(before == 0 || count(&q, 0xa7) > 0);
            for i in 0..waiting {
                q.try_send(Finger([i; 9])).unwrap();
            }
            overwrite(&q, &[Key([0x11; 4]), Finger([0x11; 9])]);
            assert_eq!(count(&q, 0xa7), 0, "{before} {waiting}");
            let left: Vec<_> = std::iter::from_fn(|| q.try_receive().ok()).collect();
            assert_eq!(left, (0..waiting).map(|i| Finger([i; 9])).collect::<Vec<_>>());
        }
    }
}

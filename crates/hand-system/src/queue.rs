//! A queue forgets nothing by itself: what was taken out of it lies there until
//! something else takes the place. Typed codes pass through one.

use embassy_sync::blocking_mutex::raw::RawMutex;
use embassy_sync::channel::Channel;

/// Overwrites what is not waiting in `queue` any more, once with each of
/// `with`: a value writes only the bytes that it has itself, so there should be
/// one for each kind that can hold a secret. What waits stays, in its order
/// and with all that its place holds.
///
/// Nobody may use the queue meanwhile: call it in a critical section.
pub fn overwrite<M: RawMutex, T: Copy, const N: usize>(queue: &Channel<M, T, N>, with: &[T]) {
    let waiting = queue.len();
    for v in with {
        while queue.try_send(*v).is_ok() {}
        // The queue is full. So each goes back to the place that it has just
        // left, and those that fill it come to the front.
        for _ in 0..waiting {
            _ = queue.try_receive().map(|t| queue.try_send(t));
        }
        for _ in waiting..N {
            _ = queue.try_receive();
        }
    }
}

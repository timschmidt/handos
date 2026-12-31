//! What the controller told last about connections, for the console: when, which
//! event, how it went. No address, no key, and nothing that was typed.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use embassy_time::Instant;

const LAST: usize = 16;
static WHAT: [AtomicU32; LAST] = [const { AtomicU32::new(0) }; LAST];
static WHEN: [AtomicU32; LAST] = [const { AtomicU32::new(0) }; LAST];
static NEXT: AtomicU32 = AtomicU32::new(0);

/// Event of the controller, or 0xf0 for a message of a pairing that came and
/// 0xf1 for one that went. Then two bytes of what it says.
pub(crate) fn note(event: u8, a: u8, b: u8) {
    let at = NEXT.fetch_add(1, Relaxed) as usize % LAST;
    WHAT[at].store(u32::from_be_bytes([1, event, a, b]), Relaxed);
    WHEN[at].store(Instant::now().as_millis() as u32, Relaxed);
}

/// The oldest first: milliseconds since the start, event, two bytes.
pub fn last() -> impl Iterator<Item = (u32, u8, u8, u8)> {
    let from = NEXT.load(Relaxed) as usize;
    (0..LAST).filter_map(move |i| {
        let at = (from + i) % LAST;
        match WHAT[at].load(Relaxed).to_be_bytes() {
            [1, event, a, b] => Some((WHEN[at].load(Relaxed), event, a, b)),
            _ => None,
        }
    })
}

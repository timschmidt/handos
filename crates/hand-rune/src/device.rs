//! The other end of `hand_rune_abi::image`: what the entry function of the
//! Rune image calls.

use crate::{Port, Setup};
use core::slice;
use hand_rune_abi::image::Start;
use hand_rune_abi::link::{Link, Side};

struct Image<'a> {
    start: &'a Start,
    link: Link<'a>,
}

impl Port for Image<'_> {
    fn link(&self) -> Link<'_> {
        self.link
    }

    fn now(&self) -> u64 {
        (self.start.now)()
    }

    fn clock(&self) -> i64 {
        (self.start.clock)()
    }

    fn wait(&self, ms: u32) {
        (self.start.wait)(ms);
    }

    fn wake(&self) {
        (self.start.wake)();
    }

    fn give_way(&self) {
        (self.start.give_way)();
    }
}

/// Runs programs until HandOS ends the thread. It returns only if the link is
/// not sound; then there is nobody to talk to.
///
/// The image's allocator must already work.
///
/// # Safety
///
/// `start.link` points to `start.link_words` words that stay valid while this
/// runs, and no other thread uses this crate.
pub unsafe fn serve(start: &Start, setup: Setup) {
    // SAFETY: the caller's promise. The words are atomic, so HandOS may write
    // them at the same time.
    let words = unsafe { slice::from_raw_parts(start.link, start.link_words as usize) };
    if let Ok(link) = Link::join(words) {
        debug_assert_eq!(link.side(), Side::Rune);
        crate::serve(&Image { start, link }, setup);
    }
}

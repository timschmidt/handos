//! How HandOS finds the Rune image and starts it. These two structs are the
//! only things besides bytes that cross the border; both have the layout of
//! C.
//!
//! **What Rune may touch:** its own image, the heap block, the link block, and
//! the five functions of [`Start`], which take and give only numbers. It gets
//! no other pointer into the memory of HandOS, and gives none. So the chip's
//! permission controller can later close everything else to it; the five
//! functions then become a call through the controller's gate.

use core::sync::atomic::AtomicU32;

pub const MAGIC: u32 = u32::from_le_bytes(*b"HRim");

/// The first bytes of the Rune image.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct Header {
    pub magic: u32,
    /// [`VERSION`](crate::VERSION) of the image.
    pub version: u32,
    /// The stack that the thread needs, in bytes, in internal memory or PSRAM.
    pub stack: u32,
    /// The least heap, in bytes.
    pub heap: u32,
    /// Runs on a thread of its own and never returns.
    pub entry: extern "C" fn(&'static Start) -> !,
}

impl Header {
    /// Whether HandOS can start this image.
    #[must_use]
    pub const fn fits(&self) -> bool {
        self.magic == MAGIC && crate::understands(self.version)
    }
}

/// Where the image has its [`reference`], after the header, the length of the
/// file and what its variables take.
const REFERENCE_AT: usize = 28;

/// The reference in a whole image of this version, as `hand-reference` reads
/// it. An image before 3.2 has none, and other bytes in that place.
#[must_use]
pub fn reference(image: &[u8]) -> Option<&[u8]> {
    part(image, 2, REFERENCE_AT)
}

/// Where the image has the [`sensor`]'s program.
const SENSOR_AT: usize = 36;

/// The program of the motion sensor, which has nothing to do with Rune: the
/// firmware has no room for it. An image before 3.3 has none.
#[must_use]
pub fn sensor(image: &[u8]) -> Option<&[u8]> {
    part(image, 3, SENSOR_AT)
}

/// The part whose place and length are at `at`, in images from version 3.`since` on.
fn part(image: &[u8], since: u32, at: usize) -> Option<&[u8]> {
    let word = |at: usize| image.get(at..)?.first_chunk().map(|b| u32::from_le_bytes(*b));
    let version = word(4)?;
    if word(0)? != MAGIC || !crate::understands(version) || version & 0xffff < since {
        return None;
    }
    let from = word(at)? as usize;
    image.get(from..)?.get(..word(at + 4)? as usize).filter(|b| !b.is_empty())
}

/// What HandOS gives to [`Header::entry`]. It stays valid and unchanged for as
/// long as the thread lives.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct Start {
    pub version: u32,
    /// Words in `link`.
    pub link_words: u32,
    /// Prepared with [`Link::create`](crate::link::Link::create).
    pub link: *const AtomicU32,
    /// For the image's allocator alone, aligned to 16 bytes.
    pub heap: *mut u8,
    pub heap_bytes: u32,
    /// Milliseconds since the start.
    pub now: extern "C" fn() -> u64,
    /// Seconds since 1970 in the owner's time zone.
    pub clock: extern "C" fn() -> i64,
    /// Sleeps until HandOS has news for Rune, at most so many milliseconds.
    /// News that came before counts.
    pub wait: extern "C" fn(ms: u32),
    /// Wakes the task of HandOS that reads the link.
    pub wake: extern "C" fn(),
    /// Called again and again while Rune works. It may wait there, so that
    /// something more urgent gets on.
    pub give_way: extern "C" fn(),
}

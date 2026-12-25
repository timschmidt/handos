//! `hand-system`: what stands behind the screens of `hand-apps`.
//!
//! Each module puts one of the working crates behind the service traits.
//! Nothing here allocates; every part gets its memory from outside, in types
//! that can live in PSRAM, and says how much that is:
//!
//! | Part | Large, for PSRAM | Small |
//! |---|---|---|
//! | [`organiser`] | `Full` 1280 KB | |
//! | [`map`] | `Shelf` 232 KB, `Painter` 67 KB | `Map` 13 KB |
//! | [`remote`] | `Paper` 147 KB | `Remote` 11 KB |
//! | [`ssh`] | `Buffers` 29 KB | `Line` 13 KB |
//! | [`keeper`] | `Safe` 177 KB, and 2 MB while a code is checked | `Keeper` 2 KB |
//! | [`dictaphone`] | `Takes` 77 KB, `Tape` 76 KB | `Dictaphone` 1 KB |
//! | [`folder`] | `Rows` 154 KB | `Folder` 4 KB |
//! | [`gallery`] | `Roll` 152 KB, `Darkroom` 395 KB | `Gallery` 1 KB |
//! | [`reader`] | `Desk` 56 KB | `Reader` 1 KB |
//! | [`rune`] | `Memory` 494 KB, `Desk` 161 KB | |
//! | [`talk`] | `Letters` 194 KB | `Talk` 19 KB |
//!
//! Fill the large ones where they stay, as with `StaticCell::init_with`: an
//! optimised build then needs no stack for it. As the first value of a
//! `static` they would all be part of the firmware's image, since an empty
//! `Option` is not all zeros.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod dictaphone;
pub mod folder;
pub mod gallery;
pub mod hosts;
pub mod joined;
pub mod keeper;
pub mod kept;
pub mod map;
pub mod organiser;
pub mod reader;
pub mod remote;
pub mod rune;
mod sheet;
pub mod ssh;
pub mod talk;
mod trip;

pub use joined::Joined;
pub use trip::Recorder;

use core::future::Future;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use embedded_storage_async::nor_flash::ReadNorFlash;

/// What a piece of waiting work has led to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Work {
    /// There is nothing to do.
    Idle,
    /// There may be more: call again soon.
    More,
    /// The same, and the screen may show something else now
    /// ([`Notice::Changed`](hand_apps::Notice::Changed)).
    Changed,
}

/// Whether a partition looks erased, as on a new device: only then may it be
/// formatted without asking. `buf` is scratch of any length.
///
/// # Errors
/// Those of the flash.
pub fn blank<F: ReadNorFlash>(flash: &mut F, buf: &mut [u8]) -> Result<bool, F::Error> {
    // The first sector: a store begins there.
    let end = flash.capacity().min(4096);
    let mut at = 0;
    while at < end && !buf.is_empty() {
        let len = (end - at).min(buf.len());
        let part = &mut buf[..len];
        finish(flash.read(at as u32, part))?;
        if part.iter().any(|b| *b != 0xff) {
            return Ok(false);
        }
        at += part.len();
    }
    Ok(true)
}

/// Runs a future of the record store to its end.
///
/// A screen asks for a row and wants it now. The chip's own flash answers
/// without the help of other tasks, so waiting here is right. A flash whose
/// driver needs other tasks to go on must not be used with this crate.
pub fn finish<T>(f: impl Future<Output = T>) -> T {
    let mut f = pin!(f);
    loop {
        if let Poll::Ready(t) = f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            return t;
        }
        core::hint::spin_loop();
    }
}

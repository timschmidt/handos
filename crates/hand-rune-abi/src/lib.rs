//! `hand-rune-abi`: what HandOS and the Rune image share.
//!
//! Rune is a second flash image, built and linked by itself, perhaps by
//! another compiler. So the two exchange no Rust types, only bytes with a
//! fixed layout and a version number, described in `docs/RUNE-ABI.md`:
//!
//! - [`link`]: one block of shared memory with a ring in each direction.
//! - [`msg`], [`page`], [`value`], [`calls`]: what the messages say.
//! - [`image`]: how HandOS finds and starts the Rune image.
//! - [`package`]: apps as files, which the launcher reads without Rune.
//! - [`host`]: HandOS's side of a running app, for the interface task.
//! - [`view`] (feature `view`): draws an app's page with `hand-ui` and turns
//!   keys and touches into events.
//!
//! No allocation, no `unsafe`, no panic on damaged messages.
#![no_std]
#![forbid(unsafe_code)]

pub mod bytes;
pub mod calls;
pub mod host;
pub mod icons;
pub mod image;
pub mod link;
pub mod msg;
pub mod package;
pub mod page;
pub mod value;
#[cfg(feature = "view")]
pub mod view;

/// The version of everything here: the upper half changes when an old partner
/// would misunderstand, the lower half when something is added.
pub const VERSION: u32 = 3 << 16 | 2;

/// Whether this code can work with a partner of that version. The other may
/// know more functions than this one: unknown calls are refused one by one.
#[must_use]
pub const fn understands(version: u32) -> bool {
    version >> 16 == VERSION >> 16
}

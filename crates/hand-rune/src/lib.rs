//! Runs Rune apps for HandOS: compiles them, calls their functions, and
//! speaks with the interface through the messages of `hand-rune-abi`.
//!
//! Rune needs much memory and can run for ever, so it stays on a thread of its
//! own, and on the device in an image of its own. The interface never waits
//! for it. See `docs/RUNE-ABI.md`.
//!
//! **Allocation and `unsafe`:** Rune works with memory from an allocator and
//! calls functions by name; both are kept to this crate. `unsafe` stands in
//! `env` (Rune's hooks), in `device` (the block of memory that HandOS shares),
//! in `heap`, in `engine` (a running function that borrows from its neighbour in the same
//! struct) and in `api` (Rune wants functions that can be
//! shared between threads, although there is one).

#![no_std]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

mod api;
pub mod device;
mod engine;
mod env;
pub mod heap;
mod json;
mod modules;
mod parts;
#[cfg(feature = "stage")]
pub mod pc;
#[cfg(feature = "stage")]
pub mod sample;
mod ui;
mod value;

pub use api::declarations;
pub use engine::{Port, Setup, last_words, serve};
pub use modules::Set;

/// Bytes that Rune holds now, and the most since the last start of a program.
#[must_use]
pub fn memory() -> (usize, usize) {
    env::memory()
}

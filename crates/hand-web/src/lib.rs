//! HandOS in a browser, for the page `site/try`: the simulator's device with
//! nothing invented behind it ([`hand_sim::machine::Unit`]), on a model of the
//! real panel.
//!
//! | Module | What it does |
//! |---|---|
//! | [`device`] | all of it together, as the page drives it, once for each of the browser's pictures |
//! | [`glass`] | the real driver of the panel into the tests' model of the glass, and what is seen of it |
//! | [`owner`] | who the device belongs to at first: the story of the design packet, moved to today |
//! | [`shell`] | what the terminal reaches here |
//! | `js` | the functions of the page |
//!
//! Everything but `js` also runs on a PC, where the tests are. There is one
//! thread and no executor: like the simulator, this asks everything that could
//! go on whether it does.
//!
//! The crate uses `std` and allocates, as it never runs on the device.
//! `unsafe` stands only in `js`: a page and its module share memory.
#![cfg_attr(not(target_family = "wasm"), forbid(unsafe_code))]

pub mod device;
pub mod glass;
#[cfg(target_family = "wasm")]
mod js;
pub mod owner;
pub mod shell;

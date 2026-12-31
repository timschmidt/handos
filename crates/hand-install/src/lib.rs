//! Installing HandOS on a T-Deck Pro over the loader in the chip's ROM, as the page Install does it.
//!
//! It runs in the browser (`wasm32`) and in tests on the PC, never on the device. So unlike the other library crates it
//! uses `std` and holds whole files in memory: a copy of the flash has 16 MB.
//!
//! It touches nothing by itself. A [`Session`] is given a [`Task`], and each [`Session::step`] says what to do with the
//! port next: write these bytes, read, set the two lines, wait ([`io::Ask`]). The page does it and comes back with the
//! answer. So the module for the browser imports nothing at all, and the tests drive the very same steps against a
//! simulated chip (`sim`, behind a feature that the published module does not have).
//!
//! * [`slip`], [`rom`]: the protocol, after Espressif's documents and its Apache-2.0 library `esp-serial-flasher`.
//! * [`chip`]: reads and writes that are compared with the chip's own MD5.
//! * [`map`], [`look`]: where everything lies, and what is on a device.
//! * [`rules`]: **what may be written, and in which order.** Nothing else decides that, neither the page nor the tasks.
//! * [`signed`]: the only place that knows the format of update files.
//! * [`backup`]: the file with the copy, and whether it is from this device.
//! * [`session`]: the tasks, one after the other.
//! * [`abi`], [`report`]: the same for the page, in numbers, bytes and JSON.
//!
//! No fuse of the chip is ever written: there is no command for it here, and [`rom`] writes to a short list of registers
//! only.
#![forbid(unsafe_op_in_unsafe_fn)]

pub mod abi;
pub mod backup;
pub mod chip;
pub mod io;
pub mod look;
pub mod map;
pub mod report;
pub mod rom;
pub mod rules;
pub mod session;
pub mod signed;
#[cfg(feature = "sim")]
pub mod sim;
pub mod slip;
pub mod stop;

pub use session::{Session, Task};
pub use stop::{Stop, Yes};

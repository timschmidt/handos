//! Keyboards that speak HID, over whatever wire: only logic, for `hand-blue`
//! and the simulator.
//!
//! | Module | From | To |
//! |---|---|---|
//! | [`map`] | the report map, by which a keyboard says how its reports are made | a [`Map`] of 300 bytes |
//! | [`board`] | reports | which keys are down: [`Keys`], and [`Change`]s |
//! | [`layout`] | a key and its modifiers | a character: US, UK or German |
//! | [`typist`] | changes | [`Press`](hand_ui::Press)es as from the built-in keyboard, with repeat |
//!
//! Map and reports come from outside and may be hostile. Nothing here
//! panics on them or takes longer than their length: `tests/damage.rs` and the
//! target `hid` of `cargo xtask soak`. Only keys come out of a report. Movements,
//! buttons, volume and everything else that a device could send is not
//! even read, and there is no way from a report to locking, switching off or
//! recording.
#![no_std]
#![forbid(unsafe_code)]

pub mod board;
pub mod layout;
pub mod map;
pub mod typist;

pub use board::{Board, Change, Keys};
pub use layout::Layout;
pub use map::Map;
pub use typist::Typist;

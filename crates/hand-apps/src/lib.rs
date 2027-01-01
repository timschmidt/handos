//! `hand-apps`: the screens of HandOS and the shell that runs them.
//!
//! Screens draw with `hand-ui` and reach the system only through the traits
//! in [`services`], so the same code runs on the device, in the simulator and
//! in the tests. To add a screen, implement [`Screen`] in `screens/` and add
//! one line to the list in `screens/mod.rs`. The pattern (service traits, a
//! navigation stack of small resume records) comes from Orpheus.
//!
//! [`fake`] is a system with the packet's invented data; [`scenes`] puts the
//! shell into the state of each packet screen.
#![no_std]
#![forbid(unsafe_code)]

pub mod bench;
mod bits;
mod calc;
pub mod fake;
mod names;
pub mod narrator;
pub mod scenes;
pub mod screen;
mod screens;
pub mod services;
pub mod shell;
pub mod strings;
mod units;
mod usage;
pub mod workshop;
pub mod zones;

pub use names::name_trouble;
pub use narrator::Narrator;
pub use screen::{Cx, Low, Message, Nav, Notice, Question, Resume, Screen, Slot};
pub use screens::bench::summary as hardware_summary;
pub use screens::launcher::by_name as app_by_name;
pub use screens::{Id, MapForRune};
pub use services::System;
pub use shell::Shell;

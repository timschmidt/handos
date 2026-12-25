//! The organiser's data: calendar, contacts, tasks and notes, kept in flash.
//!
//! No allocation, no `unsafe`, nothing about the hardware. The caller gives
//! the memory ([`store::Arena`], meant for PSRAM), the flash (the
//! `embedded-storage-async` traits), a clock and randomness ([`store::Env`]).
//!
//! * [`store`]: records by id in an append-only log. A power cut loses at most
//!   the edit in progress. Private records need [`store::Store::unlock`] first.
//!   What does not fit is refused before anything is written, with the missing
//!   amount; [`store::Store::room`] says how full it is. The trash is part of
//!   it. What is made private or deleted for good is also wiped from flash;
//!   [`store::Store::remains`] says when that is done.
//! * [`record`]: what an event, contact, task or note is, and how it is stored.
//!   [`rule`], [`zone`] and [`time`] do the calendar arithmetic.
//! * [`query`]: what the screens show. Everything there works in small steps
//!   and says `Stale` if the data changed under it. [`query::KeptAlarms`] lets
//!   private alarms ring while locked: their times stay in memory, nothing else.
//!   [`query::WhoIs`] finds a contact by its number, compared as in [`phone`].
//! * [`calendar`]: change or delete one occurrence; delete a series, throw it
//!   away, bring it back.
//! * [`messages`]: conversations and messages, in a store of their own that
//!   stays open while the device is locked.
//! * [`ics`], [`vcard`], [`csv`], [`notes`]: files, read and written as streams.
//!   [`import`] brings what they read into the store without doubles
//!   and without undoing newer edits.
//! * [`sync`]: compare two sides, plan, and apply step by step.
//!
//! The futures must run to their end: one that is dropped half way leaves the
//! memory and the flash apart, and the store must then be mounted again.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod calendar;
pub mod csv;
pub mod ics;
pub mod import;
pub mod index;
mod lines;
pub mod messages;
pub mod notes;
pub mod phone;
pub mod query;
pub mod record;
pub mod rule;
mod seal;
pub mod store;
pub mod sync;
pub mod text;
pub mod time;
pub mod vcard;
pub mod wire;
pub mod zone;
mod zone_table;

pub use lines::Problems;

#[cfg(test)]
mod format_tests;
#[cfg(test)]
mod import_tests;
#[cfg(test)]
mod limits_tests;
#[cfg(test)]
mod messages_tests;
#[cfg(test)]
mod query_tests;
#[cfg(test)]
mod store_tests;
#[cfg(test)]
mod sync_tests;
#[cfg(test)]
mod testing;

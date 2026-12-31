//! Keeps a HandOS device's calendar, contacts, tasks and notes in step with
//! a folder of ordinary files, which any other program may read and change.
//!
//! * [`port`]: the cable or the network. * [`doc`] and [`convert`]: files as
//!   pieces, and entries as records. * [`folder`] and [`world`]: what there is
//!   on both sides. * [`plan`]: what is to be done. * [`sync`]: doing it.
//! * [`work`]: what the device and the person hear while it takes long.
//! * [`backup`]: made first, put back on demand. * [`state`]: what is
//!   remembered. * [`put`]: files for the card, which have nothing to do with
//!   the rest.
#![forbid(unsafe_code)]

pub mod backup;
pub mod convert;
pub mod disk;
pub mod doc;
pub mod folder;
pub mod get;
pub mod plan;
pub mod port;
pub mod put;
pub mod state;
pub mod sync;
pub mod trouble;
pub mod work;
pub mod world;

#[cfg(test)]
use hand_pim::store;
#[cfg(test)]
use hand_sync::{
    Changes, Consent, Host, Item, Job, Key, Names, Offer, PUBLIC, Pairing, Partner, Question, Reason, SEALED,
    encapsulate,
};
#[cfg(test)]
#[allow(dead_code, reason = "shared with hand-pim")]
#[path = "../../hand-pim/src/testing.rs"]
mod flash;
#[cfg(test)]
#[allow(dead_code, reason = "shared with hand-sync")]
#[path = "../../hand-sync/src/testing.rs"]
mod testing;
#[cfg(test)]
mod tests;

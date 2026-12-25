//! The companion role of MeshCore: a person's device that sends and receives, but does not repeat for others.
//!
//! Ported from MeshCore, <https://github.com/meshcore-dev/MeshCore>, commit 0ec90837 of 2026-12-10, which is under the
//! MIT licence; its notice is in the file `LICENSE-MeshCore` of this crate and must stay with it. The packet formats,
//! timings and reactions are those of its `Mesh`, `BaseChatMesh` and companion firmware. Tests compare against vectors
//! and running nodes made of the original code, see `tests/original`.
//!
//! [`Node`] is a state machine without input or output of its own. The caller passes packets, time and randomness in,
//! and takes packets to send and [`Event`]s out:
//!
//! 1. For every packet from the radio, call [`Node::receive`].
//! 2. Call [`Node::tick`] until it returns nothing, then [`Node::outgoing`]. Send what it gives and report the result
//!    with [`Node::sent`], [`Node::channel_busy`] or [`Node::refused`].
//! 3. Do both again at [`Node::wake_at`], or when a packet comes.
//! 4. Store contacts that [`Node::take_changed`] names.
//!
//! **What MeshCore protects, and what not.** Direct messages can be read by sender and receiver only. Channel messages
//! can be read and forged by everyone with the channel's key, and the sender's name in them is only text. The check
//! value of a packet has two bytes, so one forged packet in 65 536 is accepted as damaged text from a contact. There
//! are no session keys: who gets hold of an identity can read earlier recordings. Everybody in range sees the first
//! byte of sender and receiver, and a full public key with name in every advert.
#![no_std]

#[cfg(test)]
extern crate std;

mod advert;
mod crypto;
pub mod model;
mod node;
pub mod presets;
mod request;
#[cfg(test)]
mod tests;
mod text;
pub mod uri;
mod wire;

pub use crypto::{Identity, PublicKey};
pub use node::{
    CONTACT_RECORD, Channel, ChannelId, Config, Contact, ContactId, Event, MessageId, Node, Now, Random, Reach,
    SendError, Timing,
};
pub use request::{Request, Status};
pub use text::MAX_TEXT;
pub use wire::{MAX_PACKET, Path};

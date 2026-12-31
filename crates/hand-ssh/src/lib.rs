//! SSH client for HandOS: login, host keys, a shell, single commands, SFTP and jump hosts.
//!
//! The protocol and the cryptography come from the `sunset` crate, see `sunset/HANDOS.md`. This
//! crate adds what an application needs around it:
//!
//! - [`Client`]: one connection. It is driven by awaiting [`Client::next`], answers questions such
//!   as host key and password through [`Event`], and carries one shell, command or tunnel at a time.
//! - [`known`]: which key belongs to which host, in the format of `known_hosts`.
//! - [`key`]: the user's own Ed25519 keys, in the format of OpenSSH.
//! - [`sftp`]: files over a [`Client`]. [`link`]: a connection inside another one, for jump hosts.
//!
//! Nothing is allocated and there are no global variables. The caller gives each connection its
//! [`Memory`], a socket as two halves, the [`Time`] and a source of [`Random`] numbers, and stores
//! keys and hosts. Several connections run side by side, each in its own task.
//!
//! What has been tested against which server, and what has not, is in this crate's README.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

mod client;
pub mod key;
pub mod known;
pub mod link;
mod public;
mod ring;
pub mod sftp;
#[cfg(test)]
mod testing;

pub use client::{Client, Config, Error, Event, Exchange, Exit, Memory, Open, Questions, Refused, Terminal};
pub use public::{Fingerprint, PublicKey};
pub use ring::Stream;

/// Random bytes from the platform's generator.
///
/// Every secret of a connection comes from here, so they must be of cryptographic quality: on an
/// ESP32 that means the hardware generator with the radio or its noise source running. If that is
/// not so, return [`random_failed`]. The connection then ends, or the key isn't made.
pub use sunset::Random;

/// The error of [`Random`], made by [`random_failed`].
pub type RandomError = sunset::Error;

/// What a [`Random`] returns when it can't deliver.
pub fn random_failed() -> RandomError {
    sunset::Error::msg("no random numbers")
}

/// Milliseconds since some moment, which never go backwards.
#[allow(async_fn_in_trait)] // each connection stays in one task
pub trait Time {
    fn now(&self) -> u64;
    async fn sleep(&self, ms: u64);
}

impl<T: Time> Time for &T {
    fn now(&self) -> u64 {
        (**self).now()
    }

    async fn sleep(&self, ms: u64) {
        (**self).sleep(ms).await
    }
}

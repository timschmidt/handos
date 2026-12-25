//! A Reticulum-compatible network stack for small devices, written from
//! `docs/RNS-NOTES.md`, which records every protocol fact with its source.
//! What has been shown to work with the reference program, and what has not,
//! is listed in this crate's README.
//!
//! - [`packet`]: the packet format, addresses, hashes. [`frame`]: TCP, serial and KISS framing.
//! - [`identity`]: keys, signatures, encryption to a destination. [`stamp`]: proof of work.
//! - [`announce`], [`path`]: finding others and being found.
//! - [`link`], [`request`], [`resource`], [`channel`]: everything over a link.
//! - [`lxmf`]: messages. [`post`]: leaving them with a node that keeps them, and collecting ours.
//! - [`node`]: the parts put together for an end device.
//! - [`relay`]: carrying traffic for others. Optional, and off unless you use it.
//!
//! The crate allocates nothing and does no I/O. Time in milliseconds, unix
//! time, random bytes and received packets come from the caller; packets to
//! send go back to it. Tables have fixed sizes chosen by const generics.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod announce;
pub mod bunzip;
pub mod channel;
pub mod crypto;
pub mod frame;
pub mod identity;
pub mod link;
pub mod lxmf;
pub mod msgpack;
pub mod node;
pub mod packet;
pub mod path;
pub mod post;
pub mod relay;
pub mod request;
pub mod resource;
pub mod stamp;

/// Largest packet, headers included.
pub const MTU: usize = 500;

/// Address of a destination, a link or an identity.
pub type Address = [u8; 16];

/// Random bytes from the platform's generator. Keys are made from them, so
/// they must be of cryptographic quality: on an ESP32 that means the hardware
/// generator with the radio or its noise source running.
pub trait Random {
    fn fill(&mut self, out: &mut [u8]);

    fn bytes<const N: usize>(&mut self) -> [u8; N]
    where
        Self: Sized,
    {
        let mut b = [0; N];
        self.fill(&mut b);
        b
    }
}

impl<R: Random> Random for &mut R {
    fn fill(&mut self, out: &mut [u8]) {
        (**self).fill(out)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Shorter or longer than the format allows, or fields contradict each other.
    Malformed,
    /// Valid perhaps, but this crate does not handle it (access codes, split resources, …).
    Unsupported,
    /// A signature, message code or hash did not match.
    Forged,
    /// Too little proof of work.
    Stamp,
    /// The output or a table is too small.
    Full,
    /// Tried too often without an answer. Give up.
    NoAnswer,
    /// Not addressed to us, or not in a state where this makes sense.
    Unexpected,
}

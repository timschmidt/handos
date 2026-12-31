//! What HandOS does on the network, besides SSH and the mesh.
//!
//! - [`http`]: GET with ranges, redirects and one connection kept open;
//!   [`url`] takes addresses apart. [`tls`]: https with verified certificates.
//! - [`sntp`]: the time, and how sure it is.
//! - [`maps`]: a server's list of regions, and downloads that go on after a
//!   break. [`pick`]: an area out of a large PMTiles file. [`tiles`]: single
//!   pictures of a map while it is looked at, and what is not allowed there.
//! - [`update`]: signed firmware, handed to `hand-update`.
//! - [`wifi`]: saved networks and the choice among them. [`portal`]: whether
//!   a network wants its sign-in page first.
//!
//! It runs over `embedded-nal-async` and `embedded-io-async`, so on embassy-net
//! as well as on a PC. Time limits come from `embassy-time`.
//!
//! No server is built in except those for the time, and requests say no more
//! than [`http::USER_AGENT`]: nothing about the owner or the unit.
//!
//! **Memory.** Nothing is allocated, with one exception: the feature `tls`
//! needs `alloc`, because rustls does. It is worth it: the ways without a heap
//! do not check certificates properly (`README.md` has the comparison), and
//! the Wi-Fi driver needs a heap in any case.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(feature = "tls")]
extern crate alloc;
#[cfg(test)]
extern crate std;

use core::pin::Pin;
use core::task::{Context, Poll};

pub mod http;
pub mod maps;
pub mod pick;
pub mod portal;
pub mod sntp;
pub mod tiles;
#[cfg(feature = "tls")]
pub mod tls;
pub mod update;
pub mod url;
pub mod wifi;

/// Runs a future in a stack frame of its own.
///
/// The compiler puts everything that is called from one place only into the
/// frame of its caller, and there it lies also while something else goes on.
/// https needs much stack, below all that waits for it: so what is not on the
/// way to a connection keeps out of that way with this.
pub struct Apart<'f, F>(pub Pin<&'f mut F>);

impl<F: Future> Future for Apart<'_, F> {
    type Output = F::Output;

    #[inline(never)]
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        self.0.as_mut().poll(cx)
    }
}

/// Why something on the network did not work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// This address cannot be used.
    Address,
    /// The server's name was not found.
    Name,
    /// The server does not answer.
    Connect,
    /// This device has too little memory for a connection at the moment.
    Memory,
    /// The connection broke.
    Cut,
    Timeout,
    /// Unencrypted, and not to a device nearby; or a detour from https to http.
    NotEncrypted,
    /// Certificates cannot be checked before the clock is set.
    ClockNotSet,
    /// The random numbers are not random at the moment.
    NoRandom,
    Certificate(Certificate),
    /// No common version or method, or not TLS.
    Tls,
    /// The server's answer, for example 404.
    Status(u16),
    TooManyRedirects,
    /// Not HTTP, or not what was asked for.
    Answer,
    /// The server cannot send a part of a file.
    NoRanges,
    /// The file on the server is another one than at the start.
    Changed,
    /// The provider of this map does not allow it.
    Forbidden,
    /// The file is not one that this device can use.
    Unusable,
    /// The area has too many tiles for one map.
    TooLarge,
    /// So many bytes are missing on the card.
    Full(u64),
    /// Reading or writing the card failed.
    Storage,
    /// Damaged: length or checksum are wrong.
    Damaged,
    Update(hand_update::Error),
}

/// What is wrong with a server's certificate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Certificate {
    Expired,
    NotYetValid,
    /// It is for another name.
    WrongName,
    /// No known authority stands behind it.
    UnknownRoot,
    /// Not readable, a wrong signature, or issued by somebody who may not.
    Damaged,
}

impl Error {
    /// Whether the same may work a little later.
    pub fn passes(self) -> bool {
        match self {
            Error::Name | Error::Connect | Error::Memory | Error::Cut | Error::Timeout | Error::NoRandom => true,
            Error::Status(s) => matches!(s, 408 | 425 | 429 | 500 | 502 | 503 | 504),
            _ => false,
        }
    }
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(self, f)
    }
}

impl core::error::Error for Error {}

impl embedded_io_async::Error for Error {
    fn kind(&self) -> embedded_io_async::ErrorKind {
        use embedded_io_async::ErrorKind as K;
        match self {
            Error::Timeout => K::TimedOut,
            Error::Cut => K::ConnectionReset,
            Error::Memory => K::OutOfMemory,
            Error::Connect | Error::Name => K::NotConnected,
            _ => K::Other,
        }
    }
}

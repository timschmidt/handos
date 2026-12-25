//! Sync with a computer: the protocol, and both of its sides.
//!
//! * [`serve`] is the device's side. It speaks over any byte stream and asks
//!   for everything else through [`Host`]; it knows no hardware.
//! * [`Client`] is the computer's side. What to send and to fetch is decided
//!   there, in the tool `handsync`.
//!
//! **Pairing.** The owner opens a page on the device, which shows six digits
//! ([`Pairing`]), and types them on the computer. Both sides turn them into a
//! strong key with CPace ([`cpace`]). Each code is good for one try, three
//! tries for one opening of the page: guessing succeeds in 3 of a million.
//!
//! **Each session** begins with a Noise handshake with that key ([`noise`]):
//! both sides are certain of each other, everything after it is encrypted,
//! and a key that is stolen later does not open what was recorded before.
//!
//! **What a computer gets.** Nothing while the device is locked, except the
//! word "locked". Nothing before the owner has agreed. Private records only
//! if the owner lets them go this time; otherwise only "something was left
//! out". Never: the vault, messages, programs, keys. Changes on the device
//! need a second yes, and not more is changed than what was shown for it.
//! What is deleted goes to the device's trash.
//!
//! **What it does not protect against.** A partner is a computer the owner
//! trusts: it keeps what it was given, in ordinary files. Whoever copies its
//! disk has the key and can pose as that computer, but still needs the open
//! device and its owner's yes. Somebody on the line sees when a sync takes
//! place and how much is sent, and can break it off.
//!
//! **Broken off anywhere,** nothing is lost: each record is written whole or
//! not at all, and only over the version that the computer has seen. The next
//! sync goes on from there.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

mod client;
mod cpace;
mod device;
mod link;
mod message;
mod noise;
mod partners;

pub use client::{Client, Listed, New, Paired, RANDOM, pair};
pub use device::{Consent, Done, Host, Job, serve};
pub use link::Memory;
pub use message::{COMPUTER, Changes, Count, Entry, KINDS, Record, Started, Want};
pub use noise::Key;
pub use partners::{CODE, MOST, Pairing, Partner, Partners};

use hand_pim::store::Room;

#[cfg(test)]
use hand_pim::store;
#[cfg(test)]
#[allow(dead_code, reason = "shared with hand-pim")]
#[path = "../../hand-pim/src/testing.rs"]
mod flash;
#[cfg(test)]
#[allow(dead_code, reason = "shared with handsync")]
mod testing;
#[cfg(test)]
mod tests;

const VERSION: u8 = 1;
/// Bound into both handshakes: another version gets other keys.
const VERSION_NAME: &[u8] = b"HandOS sync 1";

/// Why the device ended a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Reason {
    Locked = 1,
    /// No partner has this key.
    Unknown = 2,
    /// The page that shows a code is not open, or was tried too often.
    NotPairing = 3,
    WrongCode = 4,
    /// The owner said no.
    Refused = 5,
    /// The store cannot be used now.
    Busy = 6,
    /// There are [`MOST`] partners already.
    TooMany = 7,
    /// It speaks another version of the protocol.
    Version = 8,
    /// Its flash reports an error.
    Store = 9,
    /// More than the owner has agreed to, or what a sync must never touch.
    NotAllowed = 10,
    /// Its store is full, though it did not look so before.
    Full = 11,
    /// Something this version does not know.
    Other = 255,
}

impl Reason {
    fn of(b: u8) -> Self {
        use Reason::*;
        let all = [Locked, Unknown, NotPairing, WrongCode, Refused, Busy, TooMany, Version, Store, NotAllowed, Full];
        all.into_iter().find(|r| *r as u8 == b).unwrap_or(Other)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The other side is gone.
    Cut,
    /// The other side does not answer any more.
    Late,
    /// What came makes no sense, or somebody has changed it on the way.
    Broken,
    /// The device has ended it. Before the handshake this is not certain.
    Ended(Reason),
    /// So much is missing in the device's store; nothing has been changed.
    Full(Room),
}

/// The name of a computer, as its owner sees it.
#[derive(Clone, Copy)]
pub struct Name {
    bytes: [u8; Name::MAX],
    len: u8,
}

impl Name {
    pub const MAX: usize = 32;

    /// Shortened, and without what could make a line look like another.
    pub fn new(name: &str) -> Self {
        let mut n = Name { bytes: [0; Name::MAX], len: 0 };
        let hidden = |c: char| {
            let ranges = ['\u{200b}'..='\u{200f}', '\u{2028}'..='\u{202e}', '\u{2060}'..='\u{206f}'];
            c == '\u{feff}' || ranges.iter().any(|r| r.contains(&c))
        };
        for c in name.trim().chars().filter(|c| !c.is_control() && !hidden(*c)) {
            let at = usize::from(n.len);
            let Some(to) = n.bytes.get_mut(at..at + c.len_utf8()) else { break };
            c.encode_utf8(to);
            n.len += c.len_utf8() as u8;
        }
        if n.len == 0 { Name::new("Computer") } else { n }
    }

    pub fn as_str(&self) -> &str {
        hand_pim::wire::text(self.bytes.get(..self.len.into()).unwrap_or(&[]))
    }
}

impl PartialEq for Name {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for Name {}

impl core::fmt::Debug for Name {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        self.as_str().fmt(f)
    }
}

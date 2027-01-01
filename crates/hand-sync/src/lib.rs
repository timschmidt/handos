//! Sync with a computer: the protocol, and both of its sides.
//!
//! * [`serve`] is the device's side. It speaks over any byte stream and asks
//!   for everything else through [`Host`]; it knows no hardware.
//! * [`Client`] is the computer's side. What to send and to fetch is decided
//!   there, in the tool `handsync`.
//!
//! **Pairing.** The owner opens a page on the device, which shows six digits
//! ([`Pairing`]), and types them on the computer. Both sides turn them into a
//! strong key with CPace (`cpace`), run the handshake of a session with it, and
//! keep another key that comes out of that. Each code is good for one try, three
//! tries for one opening of the page: a stranger who poses as the computer
//! gets in with a chance of 3 in a million. One who poses as the device, on
//! the line in between, gets one guess each time the owner types a code; so
//! after a wrong code the owner should close the page and open it again, and
//! not go on typing if it happens twice.
//!
//! **Each session** begins with a Noise handshake with that key (`noise`):
//! both sides are certain of each other, everything after it is encrypted,
//! and a key that is stolen later does not open what was recorded before.
//!
//! **Quantum computers.** Somebody may record all of this today, by the cable or
//! one day by Wi-Fi, and have a quantum computer in twenty years. It finds the
//! discrete logarithms behind CPace and X25519; it does not break ML-KEM-768,
//! SHA-256 or a key of 256 bits, as far as anybody knows. So
//!
//! * from the recorded pairing they get the six digits and what CPace made of
//!   them, neither of which is worth anything by then, but not the key that the
//!   partners keep: ML-KEM's secret went into it as well;
//! * from the recorded sessions they get nothing, not even if they have got hold
//!   of the kept key too: each session has an ML-KEM exchange of its own.
//!
//! Before version 3 there was none, and then the recorded pairing would have
//! opened everything after it: the kept key came from CPace alone, and the keys
//! of a session from that one and X25519. The sessions without the pairing would
//! have stayed closed, as long as nobody stole the kept key.
//!
//! ML-KEM's messages are encrypted with the key from the code and go into the
//! hash that the tags prove. So whoever is in the middle can change none of them
//! without a guess of the digits, and gets that one guess and nothing to try
//! others on. With a quantum computer that is fast enough to be in the middle
//! *while* the owner pairs they could guess as often as they like; against that
//! there is only the cable.
//!
//! **What a computer gets.** Nothing while the device is locked, except the
//! word "locked". Nothing before the owner has agreed. Private records only
//! if the owner lets them go this time; otherwise only "something was left
//! out". Never: the vault, messages, programs, keys. Changes on the device
//! need a second yes, and not more is changed than what was shown for it.
//! What becomes public by it counts for itself, also if it was in the trash.
//! What is deleted goes to the device's trash, and so does a copy of what is
//! replaced; if there is no room for that, the question says so
//! ([`Question`]). A computer makes new records only under numbers of its own
//! range, so none of the answers tells it that a private one is there: a
//! private record in its own range is one that it has made itself.
//!
//! **Files for the card** come in sessions of their own ([`Files`]). The owner
//! is told how many, how large and where to, and agrees to just that. The
//! computer learns nothing about the card but whether a name is taken, and
//! nothing there is replaced. A file counts only when all of it has come and
//! its SHA-256 is right. If files may be replaced, the question says how many
//! would be, as the device has counted them.
//!
//! **Files from the card** go the other way ([`Fetch`]). The owner is asked for
//! each folder by itself, with the number and size that the device has found.
//! No other file can be had than those that the computer named in the question.
//! Before the yes the computer does not even hear whether there is such a
//! file. Reading ends when the device is locked.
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
#![cfg_attr(not(any(test, feature = "testing")), no_std)]
#![forbid(unsafe_code)]

mod client;
mod cpace;
mod device;
mod kem;
mod link;
mod message;
mod noise;
mod partners;
pub mod port;

pub use client::{Client, Fetch, Files, Listed, New, Next, Paired, Way, pair};
pub use device::{Consent, Done, Host, Job, Question, serve};
pub use kem::{PUBLIC, SEALED, encapsulate};
pub use link::Memory;
pub use message::{COMPUTER, Changes, Count, Entry, ITEM, Item, KINDS, Names, Offer, PIECE, Record, Started, Want};
pub use noise::{Key, RANDOM};
pub use partners::{CODE, MOST, Pairing, Partner, Partners};

use hand_pim::store::Room;

#[cfg(any(test, feature = "testing"))]
use hand_pim::store;
#[cfg(feature = "testing")]
pub mod damage;
#[cfg(any(test, feature = "testing"))]
#[allow(dead_code, reason = "shared with hand-pim")]
#[path = "../../hand-pim/src/testing.rs"]
mod flash;
#[cfg(any(test, feature = "testing"))]
#[allow(dead_code, reason = "shared with handsync")]
mod testing;
#[cfg(test)]
mod tests;

/// Goes up with each change after which one side would misunderstand the other.
/// The device tells a computer with another one [`Reason::Version`].
const VERSION: u8 = 3;
/// Bound into both handshakes: another version gets other keys.
const VERSION_NAME: &[u8] = b"HandOS sync 3";
const _: () = assert!(VERSION_NAME[VERSION_NAME.len() - 1] == b'0' + VERSION);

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
    /// The session went on for too long, or asked for too much.
    TooLong = 12,
    /// There is no card with files, or another one than before.
    NoCard = 13,
    /// The card can only be read, or it failed.
    Card = 14,
    CardFull = 15,
    /// Something of this name is on the card already.
    Exists = 16,
    /// No file can have this name or lie there.
    Path = 17,
    /// All of the file came, and it is not what the computer had.
    Damaged = 18,
    /// The owner has had enough.
    Stopped = 19,
    /// There is no such file or folder on the card.
    Missing = 20,
    /// The owner was asked and did not answer.
    NoAnswer = 21,
    /// The file is not any more what it was a moment ago.
    Changed = 22,
    /// Something this version does not know.
    Other = 255,
}

impl Reason {
    fn of(b: u8) -> Self {
        use Reason::*;
        let all = [Locked, Unknown, NotPairing, WrongCode, Refused, Busy, TooMany, Version, Store, NotAllowed];
        let more = [Full, TooLong, NoCard, Card, CardFull, Exists, Path, Damaged, Stopped, Missing, NoAnswer, Changed];
        all.into_iter().chain(more).find(|r| *r as u8 == b).unwrap_or(Other)
    }

    /// It is about one file, and says nothing against the next.
    fn is_of_one(self) -> bool {
        matches!(self, Reason::Exists | Reason::Path | Reason::Damaged | Reason::Missing | Reason::Changed)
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
    Full {
        missing: Room,
        /// Bytes that emptying the device's trash would give back.
        trash: u32,
    },
}

/// Characters that take no room or turn others around.
#[must_use]
pub fn is_hidden(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
        | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}'
        | '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{1343f}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d159}'
        | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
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
        n.push(name.trim(), Name::MAX);
        if n.len == 0 { Name::new("Computer") } else { n }
    }

    /// As much as fits into `most` bytes.
    fn push(&mut self, text: &str, most: usize) {
        for c in text.chars().filter(|c| !c.is_control() && !is_hidden(*c)) {
            let at = usize::from(self.len);
            let Some(to) = self.bytes[..most].get_mut(at..at + c.len_utf8()) else { break };
            c.encode_utf8(to);
            self.len += c.len_utf8() as u8;
        }
    }

    /// The same with a number behind it, for the second one of a name.
    pub(crate) fn numbered(&self, number: u8) -> Self {
        let mut n = Name { bytes: [0; Name::MAX], len: 0 };
        n.push(self.as_str(), Name::MAX - 2);
        n.push(" ", Name::MAX);
        let digit = [b'0' + number % 10];
        n.push(hand_pim::wire::text(&digit), Name::MAX);
        n
    }

    /// Whether a person could take one for the other: case and spaces do not count.
    pub(crate) fn is_like(&self, other: &Self) -> bool {
        fn plain(n: &Name) -> impl Iterator<Item = char> + '_ {
            n.as_str().chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase)
        }
        plain(self).eq(plain(other))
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

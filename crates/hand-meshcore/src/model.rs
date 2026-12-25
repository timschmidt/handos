//! Contacts, channels and messages as Messages and Maps see them, whatever network they come from.
//!
//! This is a proposal, kept here until a second network exists; it then moves to a crate of its own.
//!
//! **How a Reticulum network would fit.** An address there is a 16 byte hash instead of a 32 byte key, so [`Address`]
//! carries its length. A message to one destination maps to [`Place::Direct`]; groups with a shared key map to
//! [`Place::Channel`]. A proof of receipt is [`Delivery::Delivered`]. Reticulum does not tell which repeater passed a
//! message on, so [`Delivery::Relayed`] stays unused, and the number of hops is known while the way itself is not.
//! Messages may be longer there: ask the network for the limit instead of using a constant. SMS fits the same way, with
//! the phone number as address.

use crate::text::fit;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Network {
    MeshCore,
    Reticulum,
    Sms,
}

/// Who or what, across all networks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Address {
    pub network: Network,
    len: u8,
    bytes: [u8; 32],
}

impl Address {
    pub(crate) const EMPTY: Self = Self { network: Network::MeshCore, len: 0, bytes: [0; 32] };

    /// `None` if longer than 32 bytes.
    pub fn new(network: Network, address: &[u8]) -> Option<Self> {
        let mut bytes = [0; 32];
        bytes.get_mut(..address.len())?.copy_from_slice(address);
        Some(Self { network, len: address.len() as u8, bytes })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }
}

/// A name of up to 32 bytes, always safe to show.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Name {
    len: u8,
    bytes: [u8; 32],
}

impl core::fmt::Debug for Name {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.as_str().fmt(f)
    }
}

impl Name {
    /// Cut to what fits. Control characters become question marks.
    pub fn new(name: &str) -> Self {
        let name = fit(name, 32);
        let mut this = Self { len: name.len() as u8, bytes: [0; 32] };
        this.bytes[..name.len()].copy_from_slice(name.as_bytes());
        for b in &mut this.bytes[..name.len()] {
            if *b < 0x20 || *b == 0x7F {
                *b = b'?';
            }
        }
        this
    }

    /// From outside: up to the first zero or the first byte that is not UTF-8.
    pub(crate) fn from_bytes(bytes: &[u8]) -> Self {
        let bytes = bytes.split(|b| *b == 0).next().unwrap_or(&[]);
        Self::new(bytes.utf8_chunks().next().map_or("", |chunk| chunk.valid()))
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len as usize]).unwrap_or("")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Kind {
    Person,
    Repeater,
    Room,
    Sensor,
    Unknown,
}

/// Millionths of a degree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    latitude: i32,
    longitude: i32,
}

impl Position {
    /// `None` if it is not on the globe, and for 0/0, which devices without a position send.
    pub fn new(latitude: i32, longitude: i32) -> Option<Self> {
        let valid = latitude.unsigned_abs() <= 90_000_000 && longitude.unsigned_abs() <= 180_000_000;
        (valid && (latitude, longitude) != (0, 0)).then_some(Self { latitude, longitude })
    }

    pub fn latitude(&self) -> i32 {
        self.latitude
    }

    pub fn longitude(&self) -> i32 {
        self.longitude
    }
}

/// How well the last hop was heard. Over repeaters, this says nothing about the sender itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Signal {
    pub rssi_dbm: i16,
    pub snr_quarter_db: i8,
}

impl Signal {
    /// One to four bars, by the distance to where LoRa stops working: -7.5 dB at spreading factor 7, and 2.5 dB lower
    /// for each step.
    pub fn bars(&self, spreading_factor: u8) -> u8 {
        let margin = self.snr_quarter_db as i32 + 30 + 10 * (spreading_factor as i32 - 7);
        match margin {
            ..12 => 1,
            12..28 => 2,
            28..48 => 3,
            _ => 4,
        }
    }
}

/// Whether a message can be one that was sent long ago. The network protects from forged messages, but not from
/// somebody who records a real one and sends it again later. Show the message in any case: the sender's clock may
/// simply be wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freshness {
    /// Sent after all others from there, by the sender's clock.
    New,
    /// Not sent after the last one from there, or a first one that is more than a day old. It is a copy, or it was
    /// delayed, or the sender's clock was set back.
    Old,
    /// Sent more than a day in the future by our clock, so its time proves nothing.
    Ahead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contact {
    pub address: Address,
    pub name: Name,
    pub kind: Kind,
    pub position: Option<Position>,
    /// Seconds since 1970, by our clock.
    pub last_heard: Option<u32>,
    /// Only if heard without a repeater in between.
    pub signal: Option<Signal>,
    /// Repeaters in between, if known.
    pub hops: Option<u8>,
    pub favourite: bool,
    /// The owner has answered or added them. Others may be forgotten when room is needed.
    pub lasting: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Channel {
    pub network: Network,
    /// Which one, in the network's own numbering.
    pub number: u16,
    pub name: Name,
    pub key_bits: u16,
    /// The key is widely known, so everyone can read along.
    pub public: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Also a room: its messages come from the room's address.
    Direct(Address),
    Channel {
        network: Network,
        number: u16,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Author<'a> {
    Me,
    /// Proven by a key.
    Contact(Address),
    /// Claimed by the message, as in channels, or known by the first bytes of a key only, as in rooms.
    Claimed(&'a str),
    Prefix([u8; 4]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Waiting,
    Sent,
    /// Somebody passed it on. In a channel that is the best news there is.
    Relayed {
        by: Option<Name>,
    },
    Delivered,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Message<'a> {
    pub place: Place,
    pub author: Author<'a>,
    pub text: &'a str,
    /// By the sender's clock, which may be wrong. Sort by the time of arrival.
    pub sent_at: u32,
    /// Of received ones, where the network can tell.
    pub freshness: Option<Freshness>,
    pub signal: Option<Signal>,
    pub hops: Option<u8>,
    /// For messages of our own.
    pub delivery: Option<Delivery>,
}

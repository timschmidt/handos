//! Known destinations and the way to them, and the packets that ask for a way.

use crate::announce::Announce;
use crate::crypto::sha256;
use crate::identity::Public;
use crate::packet::{Header, Kind, NameHash, Packet, PacketBuf, To, name_hash, plain_address};
use crate::stamp::{self, MARK, STAMP, Work};
use crate::{Address, Error, Random};
use core::cmp::Reverse;

/// Everybody listens to this plain destination: the name `rnstransport.path.request`.
pub fn request_address() -> Address {
    plain_address(&name_hash("rnstransport.path.request"))
}

/// A question for the way to a destination.
#[derive(Clone, Copy, Debug)]
pub struct PathRequest {
    pub wanted: Address,
    /// Transport id of whoever asks; for an end device any random number will do.
    pub from: Address,
    /// Different for every question.
    pub tag: [u8; 16],
    pub stamp: [u8; STAMP],
}

impl PathRequest {
    /// Work for one question: 2^15.8 hashes for [`Work::PATH_REQUEST`].
    pub fn stamp_search(wanted: &Address, tag: &[u8; 16], work: Work, rng: &mut impl Random) -> stamp::Search {
        stamp::Search::new(&[wanted, tag], work, rng)
    }

    pub fn build(&self) -> Result<PacketBuf, Error> {
        let h = Header::new(Kind::Data, To::Plain, request_address(), 0);
        PacketBuf::with(&h, &[&self.wanted, &self.from, &self.tag, &MARK, &self.stamp])
    }

    /// The same for every copy of one question, whoever passes it on.
    pub fn mark(&self) -> [u8; 32] {
        sha256(&[&self.wanted, &self.tag])
    }

    /// The caller has checked that the packet is for [`request_address`].
    /// Questions are not carried on as they are; one that says so is refused.
    pub fn parse(p: &Packet, least: Work) -> Result<Self, Error> {
        if p.header.hops != 0 {
            return Err(Error::Unexpected);
        }
        let d: &[u8; 64] = p.data.try_into().map_err(|_| Error::Malformed)?;
        if d[48] != MARK[0] {
            return Err(Error::Malformed);
        }
        let part = |at: usize| core::array::from_fn(|i| d[at + i]);
        let r = Self { wanted: part(0), from: part(16), tag: part(32), stamp: core::array::from_fn(|i| d[50 + i]) };
        stamp::check(&[&r.wanted, &r.tag], &r.stamp, least)?;
        Ok(r)
    }
}

/// One known destination. 168 bytes.
#[derive(Clone, Copy, Debug)]
pub struct Path {
    pub address: Address,
    pub public: Public,
    pub name: NameHash,
    pub ratchet: Option<[u8; 32]>,
    /// Work a link to it must show; nothing if it did not say.
    pub link_cost: Work,
    pub hops: u8,
    /// Next transport node, unless it is a direct neighbour.
    pub via: Option<Address>,
    /// Number of the interface it was heard on.
    pub interface: u8,
    /// Time in its newest announce, by its own clock.
    pub announced: u64,
    /// When we heard it, by the caller's clock in ms.
    pub heard: u64,
    /// Never dropped to make room: a contact, for example.
    pub keep: bool,
    /// For the caller, who may note here what the newest announce says: the work that a
    /// message must show, for example. Nothing after each announce.
    pub note: Work,
}

impl Path {
    /// The transport node to address a packet to. A direct neighbour needs none.
    pub fn next(&self) -> Option<Address> {
        if self.hops > 1 { self.via } else { None }
    }
}

/// A path not renewed for this long is taken for gone: a week, in ms.
pub const OLD: u64 = 7 * 24 * 3_600_000;

/// The `N` destinations heard most recently, and those marked to keep. When it is
/// full, paths older than [`OLD`] go first. Then the interface with the most of them loses its
/// oldest, so interfaces with few destinations keep theirs longer.
pub struct PathTable<const N: usize> {
    paths: [Option<Path>; N],
}

impl<const N: usize> Default for PathTable<N> {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Learned {
    /// Not known before.
    New,
    /// Newer than what we had.
    Updated,
    /// Seen already, or older.
    Stale,
    /// The table holds only paths to keep.
    NoRoom,
}

impl<const N: usize> PathTable<N> {
    pub const fn new() -> Self {
        Self { paths: [None; N] }
    }

    pub fn get(&self, address: &Address) -> Option<&Path> {
        self.iter().find(|p| p.address == *address)
    }

    pub fn get_mut(&mut self, address: &Address) -> Option<&mut Path> {
        self.paths.iter_mut().flatten().find(|p| p.address == *address)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Path> {
        self.paths.iter().flatten()
    }

    pub fn clear(&mut self) {
        self.paths.iter_mut().for_each(|p| *p = None);
    }

    /// Keeps these for good and no others.
    pub fn keep_only(&mut self, wanted: impl Fn(&Address) -> bool) {
        self.paths.iter_mut().flatten().for_each(|p| p.keep = wanted(&p.address));
    }

    pub fn forget(&mut self, address: &Address) {
        if let Some(p) = self.paths.iter_mut().find(|p| p.is_some_and(|p| p.address == *address)) {
            *p = None;
        }
    }

    /// Whether an announce of this time would change anything.
    pub fn is_news(&self, address: &Address, time: u64) -> bool {
        self.get(address).is_none_or(|p| time > p.announced)
    }

    /// Takes over a checked announce. A later time wins, whatever the distance.
    pub fn learn(&mut self, a: &Announce, interface: u8, now: u64) -> Learned {
        let mut new = Path {
            address: a.address,
            public: a.public,
            name: a.name,
            ratchet: a.ratchet,
            link_cost: a.stamp.map_or(Work::NONE, |s| s.link_cost),
            hops: a.hops,
            via: a.via,
            interface,
            announced: a.time,
            heard: now,
            keep: false,
            note: Work::NONE,
        };
        if let Some(old) = self.get_mut(&a.address) {
            if a.time <= old.announced {
                return Learned::Stale;
            }
            new.keep = old.keep;
            *old = new;
            return Learned::Updated;
        }
        // When the table is full, the oldest path of the interface with the most of them
        // goes. So a large network on Wi-Fi does not push out the few neighbours on the radio.
        let on = |interface: u8| self.iter().filter(|p| p.interface == interface).count();
        let slots = self.paths.iter().enumerate();
        let slot = slots.filter(|(_, p)| p.is_none_or(|p| !p.keep)).min_by_key(|(_, p)| match p {
            None => (0, Reverse(0), 0),
            Some(p) if now.saturating_sub(p.heard) >= OLD => (1, Reverse(0), p.heard),
            Some(p) => (2, Reverse(on(p.interface)), p.heard),
        });
        match slot.map(|(i, _)| i) {
            Some(i) => {
                self.paths[i] = Some(new);
                Learned::New
            }
            None => Learned::NoRoom,
        }
    }
}

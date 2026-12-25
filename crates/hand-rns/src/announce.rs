//! Announces: a destination makes its key known, and with it the way there.

use crate::identity::{Identity, Public};
use crate::packet::{Header, Kind, NameHash, Packet, PacketBuf, To, address, context};
use crate::stamp::{self, MARK, STAMP, Work};
use crate::{Address, Error, MTU, Random};

const FIXED: usize = 64 + 10 + 10;
const TRAILER: usize = 2 + STAMP + 2;
/// Most application data in an announce with ratchet and stamp, counting the
/// second address a transport node adds.
pub const MAX_APP_DATA: usize = MTU - 35 - FIXED - 32 - 64 - TRAILER;

/// Proof of work for a destination, made once, and the work it asks of those who open links.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Stamp {
    pub bytes: [u8; STAMP],
    pub link_cost: Work,
}

/// A received announce. [`Announce::parse`] has checked the signature and the address.
/// [`Announce::read`] has not.
#[derive(Clone, Copy, Debug)]
pub struct Announce<'a> {
    pub address: Address,
    pub public: Public,
    pub name: NameHash,
    /// Unix time at the sender. Decides which of two announces is newer.
    pub time: u64,
    pub ratchet: Option<[u8; 32]>,
    pub app_data: &'a [u8],
    pub stamp: Option<Stamp>,
    /// Hops to the destination: 1 for a direct neighbour.
    pub hops: u8,
    /// The transport node that repeated it, which is the next hop on the way there.
    pub via: Option<Address>,
    /// It answers a path request.
    pub response: bool,
}

/// What a stamp is tied to.
fn stamped<'a>(address: &'a Address, public: &'a Public, name: &'a NameHash) -> [&'a [u8]; 3] {
    [address, &public.0, name]
}

/// Work to be done once for a destination. On average 2^25 hashes for
/// [`Work::ANNOUNCE`]: seconds on a PC, a quarter of an hour or more on the device. Hand
/// out the [`stamp::Job`] and keep the result: it stays valid.
pub fn stamp_search(identity: &Identity, name: &NameHash, work: Work, rng: &mut impl Random) -> stamp::Search {
    let address = address(name, &identity.hash());
    stamp::Search::new(&stamped(&address, identity.public(), name), work, rng)
}

impl<'a> Announce<'a> {
    pub fn parse(p: &Packet<'a>) -> Result<Self, Error> {
        let a = Self::read(p)?;
        a.check(p)?;
        Ok(a)
    }

    /// Reads without the slow check, to drop old ones early. Follow with [`Self::check`].
    pub fn read(p: &Packet<'a>) -> Result<Self, Error> {
        let h = &p.header;
        if h.kind != Kind::Announce || h.to != To::Single {
            return Err(Error::Unexpected);
        }
        let (fixed, rest) = p.data.split_first_chunk::<FIXED>().ok_or(Error::Malformed)?;
        let (ratchet, rest) = if h.flag {
            let (r, rest) = rest.split_first_chunk::<32>().ok_or(Error::Malformed)?;
            (Some(*r), rest)
        } else {
            (None, rest)
        };
        let (_, tail) = rest.split_first_chunk::<64>().ok_or(Error::Malformed)?;
        let public = Public(core::array::from_fn(|i| fixed[i]));
        let name = core::array::from_fn(|i| fixed[64 + i]);
        let (app_data, stamp) = match tail.split_last_chunk::<TRAILER>() {
            Some((app, t)) if t[0] == MARK[0] => {
                let bytes = core::array::from_fn(|i| t[2 + i]);
                (app, Some(Stamp { bytes, link_cost: Work(u16::from_le_bytes([t[16], t[17]])) }))
            }
            _ => (tail, None),
        };
        let time = fixed[79..].iter().fold(0, |t, &b| t << 8 | u64::from(b));
        let response = h.context == context::PATH_RESPONSE;
        let (hops, via) = (h.hops.saturating_add(1), h.via);
        Ok(Self { address: h.address, public, name, time, ratchet, app_data, stamp, hops, via, response })
    }

    /// Checks that the owner of the address made this announce, given the packet it was read from.
    pub fn check(&self, p: &Packet) -> Result<(), Error> {
        if address(&self.name, &self.public.hash()) != p.header.address {
            return Err(Error::Forged);
        }
        let at = FIXED + if self.ratchet.is_some() { 32 } else { 0 };
        let (head, rest) = p.data.split_at_checked(at).ok_or(Error::Malformed)?;
        let (signature, tail) = rest.split_at_checked(64).ok_or(Error::Malformed)?;
        let mut signed = PacketBuf::EMPTY;
        [&self.address, head, tail].iter().try_for_each(|d| signed.push(d))?;
        self.public.verify(signed.as_bytes(), signature)
    }

    /// Work shown by the stamp.
    pub fn work(&self) -> Work {
        let Some(s) = &self.stamp else { return Work::NONE };
        let [a, b, c] = stamped(&self.address, &self.public, &self.name);
        Work::of(&crate::crypto::sha256(&[a, b, c, &s.bytes]))
    }
}

/// What goes into an announce of our own.
#[derive(Clone, Copy)]
pub struct Contents<'a> {
    pub name: NameHash,
    /// Public ratchet key, to be used instead of the identity's.
    pub ratchet: Option<[u8; 32]>,
    pub app_data: &'a [u8],
    pub stamp: Option<Stamp>,
}

impl Contents<'_> {
    /// `time` is unix time and must never go back, or others keep the older announce.
    pub fn build(
        &self,
        identity: &Identity,
        time: u64,
        response: bool,
        rng: &mut impl Random,
    ) -> Result<PacketBuf, Error> {
        if self.app_data.len() > MAX_APP_DATA {
            return Err(Error::Full);
        }
        let address = address(&self.name, &identity.hash());
        let mut trailer = [0; TRAILER];
        let trailer = match &self.stamp {
            Some(s) => {
                trailer[..2].copy_from_slice(&MARK);
                trailer[2..16].copy_from_slice(&s.bytes);
                trailer[16..].copy_from_slice(&s.link_cost.0.to_le_bytes());
                &trailer[..]
            }
            None => &[],
        };
        let random: [u8; 5] = rng.bytes();
        let time = time.to_be_bytes();
        let head: [&[u8]; 5] =
            [&identity.public().0, &self.name, &random, &time[3..], self.ratchet.as_ref().map_or(&[], |r| &r[..])];
        let mut signed = PacketBuf::EMPTY;
        signed.push(&address)?;
        head.iter().chain([&self.app_data, &trailer]).try_for_each(|p| signed.push(p))?;
        let signature = identity.sign(signed.as_bytes());

        let ctx = if response { context::PATH_RESPONSE } else { context::NONE };
        let mut header = Header::new(Kind::Announce, To::Single, address, ctx);
        header.flag = self.ratchet.is_some();
        let mut p = PacketBuf::with(&header, &head)?;
        [&signature[..], self.app_data, trailer].iter().try_for_each(|d| p.push(d))?;
        Ok(p)
    }
}

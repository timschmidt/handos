//! Proof of work. A stamp is a few bytes that give a hash with an unusually
//! small value; finding them takes work, checking them one hash.

use crate::crypto::sha256;
use crate::{Address, Error, Random};
use curve25519_dalek::{EdwardsPoint, Scalar, constants::ED25519_BASEPOINT_POINT};
use sha2::{Digest, Sha256};
use x25519_dalek::StaticSecret;

/// A stamp in a packet.
pub const STAMP: usize = 14;
/// Marks a stamp in announces and path requests; the second byte is always 0 so far.
pub(crate) const MARK: [u8; 2] = [0xc1, 0x00];

/// Work in 1/256 of a doubling: 25.5 means 2^25.5 hashes on average.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub struct Work(pub u16);

impl Work {
    pub const NONE: Self = Self(0);
    /// What the reference program makes and asks for by default.
    pub const ANNOUNCE: Self = Self(25 * 256);
    pub const ANNOUNCE_LEAST: Self = Self(23 * 256 + 128);
    pub const PATH_REQUEST: Self = Self(15 * 256 + 205);
    pub const LINK: Self = Self(12 * 256 + 128);

    pub const fn whole(bits: u8) -> Self {
        Self((bits as u16) << 8)
    }

    /// Work shown by a hash: 256 − log2 of it, rounded down.
    pub fn of(hash: &[u8; 32]) -> Self {
        let zeros = hash.iter().take_while(|&&b| b == 0).count();
        if zeros > 23 {
            return Self(u16::MAX);
        }
        let head = u64::from_be_bytes(core::array::from_fn(|i| hash[zeros + i]));
        let z = head.leading_zeros();
        let bits = zeros as u32 * 8 + z;
        // The leading digits as a number from 1 to 2, then its log2 bit by bit by squaring.
        let first = head << z;
        let (mut m, mut log) = (first, 0u32);
        for _ in 0..8 {
            let sq = u128::from(m) * u128::from(m);
            let two = (sq >> 127) as u32;
            log = log << 1 | two;
            m = (sq >> (63 + two)) as u64;
        }
        // Rounded down, so any remainder of the logarithm costs one step. Only 1 has none.
        let exact = first == 1 << 63;
        let v = bits * 256 + 256 - log - u32::from(!exact);
        Self(v.min(u32::from(u16::MAX)) as u16)
    }
}

/// Looks for a stamp of `N` bytes in small portions, so that it can run beside other work.
pub struct Search<const N: usize = STAMP> {
    start: Sha256,
    stamp: [u8; N],
    least: Work,
}

impl<const N: usize> Search<N> {
    /// `about` is what the stamp is tied to, joined.
    pub fn new(about: &[&[u8]], least: Work, rng: &mut impl Random) -> Self {
        const { assert!(N >= 8, "the counter needs 8 bytes") }
        let mut start = Sha256::new();
        about.iter().for_each(|p| start.update(p));
        Self { start, stamp: rng.bytes(), least }
    }

    /// Tries `n` more.
    pub fn step(&mut self, n: u32) -> Option<[u8; N]> {
        for _ in 0..n {
            let hash = self.start.clone().chain_update(self.stamp).finalize().into();
            if Work::of(&hash) >= self.least {
                return Some(self.stamp);
            }
            for b in self.stamp.iter_mut().rev().take(8) {
                *b = b.wrapping_add(1);
                if *b != 0 {
                    break;
                }
            }
        }
        None
    }

    /// Runs to the end. For small values, or on a PC.
    pub fn run(mut self) -> [u8; N] {
        loop {
            if let Some(s) = self.step(u32::MAX) {
                return s;
            }
        }
    }
}

/// Checks a stamp.
pub fn check(about: &[&[u8]], stamp: &[u8], least: Work) -> Result<(), Error> {
    let mut h = Sha256::new();
    about.iter().for_each(|p| h.update(p));
    let work = Work::of(&h.chain_update(stamp).finalize().into());
    if work >= least { Ok(()) } else { Err(Error::Stamp) }
}

/// The temporary keys of a link we open.
pub struct LinkKeys {
    pub(crate) exchange: StaticSecret,
    pub(crate) exchange_public: [u8; 32],
    pub(crate) signing: ed25519_dalek::SigningKey,
}

/// Looks for link keys that carry enough work for a destination.
///
/// The work lies in the public keys themselves. Making a new key pair for each
/// try would cost a full multiplication, so the secret number goes up by 8 and
/// the public point by eight base points: one addition a try. Steps of 8 keep
/// the number in the form X25519 demands.
pub struct LinkSearch {
    about: Address,
    least: Work,
    signing: ed25519_dalek::SigningKey,
    signing_public: [u8; 32],
    secret: [u8; 32],
    point: EdwardsPoint,
    step: EdwardsPoint,
}

impl LinkSearch {
    pub fn new(destination: &Address, least: Work, rng: &mut impl Random) -> Self {
        let signing = ed25519_dalek::SigningKey::from_bytes(&rng.bytes());
        let mut secret: [u8; 32] = rng.bytes();
        secret[0] &= 0xf8;
        secret[31] = secret[31] & 0x7f | 0x40;
        // Leaves room to count up without touching the fixed top bits. One in 2^14 keys is changed.
        if secret[31] == 0x7f && secret[30] == 0xff {
            secret[30] = 0;
        }
        Self {
            about: *destination,
            least,
            signing_public: signing.verifying_key().to_bytes(),
            signing,
            point: EdwardsPoint::mul_base(&Scalar::from_bytes_mod_order(secret)),
            step: ED25519_BASEPOINT_POINT.mul_by_cofactor(),
            secret,
        }
    }

    pub fn step(&mut self, n: u32) -> Option<LinkKeys> {
        for _ in 0..n {
            let public = self.point.to_montgomery().to_bytes();
            if link_work(&self.about, &public, &self.signing_public) >= self.least {
                let exchange = StaticSecret::from(self.secret);
                return Some(LinkKeys { exchange, exchange_public: public, signing: self.signing.clone() });
            }
            self.point += self.step;
            let mut carry = 8u16;
            for b in &mut self.secret {
                carry += u16::from(*b);
                *b = carry as u8;
                carry >>= 8;
                if carry == 0 {
                    break;
                }
            }
        }
        None
    }

    pub fn run(mut self) -> LinkKeys {
        loop {
            if let Some(k) = self.step(u32::MAX) {
                return k;
            }
        }
    }
}

impl Drop for LinkSearch {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.secret);
    }
}

/// Work in a link request's keys.
pub fn link_work(destination: &Address, exchange: &[u8; 32], signing: &[u8; 32]) -> Work {
    Work::of(&sha256(&[destination, signing, exchange]))
}

/// Work in an identity's own keys.
pub fn identity_work(public: &crate::identity::Public) -> Work {
    Work::of(&sha256(&[&public.signing_key(), &public.exchange_key()]))
}

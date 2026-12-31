//! Proof of work. A stamp is a few bytes that give a hash with an unusually
//! small value; finding them takes work, checking them one hash.

use crate::crypto::{sha256, sha256_then};
use crate::identity::Signing;
use crate::{Address, Error, Random};
use curve25519_dalek::{EdwardsPoint, Scalar, constants::ED25519_BASEPOINT_POINT};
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

/// The core of SHA-256, so that a hash unit in hardware can take it over.
/// Proof of work is nothing but this, many times.
pub trait Sha256 {
    /// Mixes one block into the state.
    fn compress(&mut self, state: &mut [u32; 8], block: &[u8; 64]);
}

/// SHA-256 in software.
#[derive(Clone, Copy, Debug, Default)]
pub struct Software;

impl Sha256 for Software {
    fn compress(&mut self, state: &mut [u32; 8], block: &[u8; 64]) {
        sha2::block_api::compress256(state, core::slice::from_ref(block));
    }
}

const BLOCK: usize = 64;
const START: [u32; 8] =
    [0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f, 0x9b05_688c, 0x1f83_d9ab, 0x5be0_cd19];
/// Most bytes a stamp is tied to: the 90 of an announce.
const MAX_ABOUT: usize = 96;
/// Size of a [`Job`] in writing.
pub const JOB: usize = 4 + MAX_ABOUT + 32;

/// A search for a stamp of `N` bytes: what for, how hard, and how far it has
/// come. Holds nothing secret, so any PC or phone can do the work. The result
/// is checked with [`Job::accepts`], so the helper need not be trusted either.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Job<const N: usize = STAMP> {
    about: [u8; MAX_ABOUT],
    len: u8,
    least: Work,
    next: [u8; N],
}

impl<const N: usize> Job<N> {
    /// `about` is what the stamp is tied to, joined; at most 96 bytes. The search
    /// begins at a random place, so several helpers can each get a job of their own.
    pub fn new(about: &[&[u8]], least: Work, rng: &mut impl Random) -> Self {
        const { assert!(N >= 8 && N <= 32, "the counter needs 8 bytes, the written job has room for 32") }
        let (mut b, mut len) = ([0; MAX_ABOUT], 0);
        for p in about {
            // Everything stamped in this protocol fits.
            let n = p.len().min(MAX_ABOUT - len);
            b[len..len + n].copy_from_slice(&p[..n]);
            len += n;
        }
        Self { about: b, len: len as u8, least, next: rng.bytes() }
    }

    pub fn least(&self) -> Work {
        self.least
    }

    /// The same job from another random place: for a second helper, or a second processor core.
    pub fn elsewhere(&self, rng: &mut impl Random) -> Self {
        Self { next: rng.bytes(), ..*self }
    }

    /// Whether this stamp does it.
    pub fn accepts(&self, stamp: &[u8; N]) -> bool {
        check(&[&self.about[..self.len.into()]], stamp, self.least).is_ok()
    }

    /// For sending or storing: `N | length | work, 2 bytes | about, 96 | next try, 32`.
    /// A format of this crate, not of Reticulum.
    pub fn to_bytes(&self) -> [u8; JOB] {
        let mut b = [0; JOB];
        b[..2].copy_from_slice(&[N as u8, self.len]);
        b[2..4].copy_from_slice(&self.least.0.to_be_bytes());
        b[4..4 + MAX_ABOUT].copy_from_slice(&self.about);
        b[4 + MAX_ABOUT..][..N].copy_from_slice(&self.next);
        b
    }

    pub fn from_bytes(b: &[u8; JOB]) -> Result<Self, Error> {
        if usize::from(b[0]) != N || usize::from(b[1]) > MAX_ABOUT {
            return Err(Error::Malformed);
        }
        Ok(Self {
            about: core::array::from_fn(|i| b[4 + i]),
            len: b[1],
            least: Work(u16::from_be_bytes([b[2], b[3]])),
            next: core::array::from_fn(|i| b[4 + MAX_ABOUT + i]),
        })
    }

    /// Blocks to hash for each try: one, or two if the stamp is long.
    pub fn blocks(&self) -> usize {
        (usize::from(self.len) % BLOCK + N + 9).div_ceil(BLOCK)
    }
}

/// Works on a [`Job`] in small portions, so that it can run beside other work.
/// To put it away, keep [`Search::job`]; [`Search::from`] goes on from there.
pub struct Search<const N: usize = STAMP> {
    job: Job<N>,
    /// After the blocks that do not change.
    state: [u32; 8],
    /// The rest, padded as SHA-256 demands, with the stamp at `at`.
    tail: [u8; 2 * BLOCK],
    blocks: usize,
    at: usize,
    /// Leading zero bits that a good hash has at least. Settles nearly every try.
    zeros: u32,
}

impl<const N: usize> From<Job<N>> for Search<N> {
    fn from(job: Job<N>) -> Self {
        let about = &job.about[..usize::from(job.len).min(MAX_ABOUT)];
        let (whole, rest) = about.as_chunks::<BLOCK>();
        let mut state = START;
        whole.iter().for_each(|b| Software.compress(&mut state, b));
        let (at, blocks) = (rest.len(), job.blocks());
        let mut tail = [0; 2 * BLOCK];
        tail[..at].copy_from_slice(rest);
        tail[at + N] = 0x80;
        let bits = 8 * (about.len() + N) as u64;
        tail[blocks * BLOCK - 8..blocks * BLOCK].copy_from_slice(&bits.to_be_bytes());
        // Work w needs a hash of at most 2^(256 - w).
        let zeros = (u32::from(job.least.0).div_ceil(256)).saturating_sub(1).min(32);
        Self { job, state, tail, blocks, at, zeros }
    }
}

impl<const N: usize> Search<N> {
    /// See [`Job::new`].
    pub fn new(about: &[&[u8]], least: Work, rng: &mut impl Random) -> Self {
        Job::new(about, least, rng).into()
    }

    /// The job with everything done so far taken off.
    pub fn job(&self) -> Job<N> {
        self.job
    }

    /// Tries `n` more.
    pub fn step(&mut self, n: u32) -> Option<[u8; N]> {
        self.step_with(&mut Software, n)
    }

    /// Tries `n` more, hashing with `sha`.
    pub fn step_with(&mut self, sha: &mut (impl Sha256 + ?Sized), n: u32) -> Option<[u8; N]> {
        for _ in 0..n {
            let stamp = self.job.next;
            self.tail[self.at..self.at + N].copy_from_slice(&stamp);
            let mut state = self.state;
            for b in &self.tail.as_chunks::<BLOCK>().0[..self.blocks] {
                sha.compress(&mut state, b);
            }
            if state[0].leading_zeros() >= self.zeros && Work::of(&bytes(&state)) >= self.job.least {
                return Some(stamp);
            }
            for b in self.job.next.iter_mut().rev().take(8) {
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

impl Search {
    /// [`step_with`](Self::step_with) that is built here, with the settings of
    /// this crate, and not with those of whoever has the hash unit. Drawn into
    /// their function it would get theirs.
    #[inline(never)]
    pub fn step_on(&mut self, sha: &mut dyn Sha256, n: u32) -> Option<[u8; STAMP]> {
        self.step_with(sha, n)
    }
}

fn bytes(state: &[u32; 8]) -> [u8; 32] {
    core::array::from_fn(|i| state[i / 4].to_be_bytes()[i % 4])
}

/// Checks a stamp.
pub fn check(about: &[&[u8]], stamp: &[u8], least: Work) -> Result<(), Error> {
    let work = Work::of(&sha256_then(about, stamp));
    if work >= least { Ok(()) } else { Err(Error::Stamp) }
}

/// The temporary keys of a link we open.
pub struct LinkKeys {
    pub(crate) exchange: StaticSecret,
    pub(crate) exchange_public: [u8; 32],
    pub(crate) signing: Signing,
}

impl LinkKeys {
    /// Given keys, for a destination that asks for no work: X25519 and Ed25519, both private.
    pub fn from_bytes(exchange: [u8; 32], signing: [u8; 32]) -> Self {
        let exchange = StaticSecret::from(exchange);
        let exchange_public = x25519_dalek::PublicKey::from(&exchange).to_bytes();
        Self { exchange, exchange_public, signing: Signing::from_seed(&signing) }
    }
}

/// Points made ready together. They share one division, the costliest step by far.
const BATCH: usize = 16;

/// Looks for link keys that carry enough work for a destination.
///
/// The work lies in the public keys themselves. Making a new key pair for each
/// try would cost a full multiplication, so the secret number of the signing
/// key goes up by one and its public point by the base point: one addition a
/// try. This search holds secret keys and must not be handed out. 2.8 kB.
pub struct LinkSearch {
    about: Address,
    least: Work,
    exchange: StaticSecret,
    exchange_public: [u8; 32],
    secret: Scalar,
    point: EdwardsPoint,
    /// Public keys ready to try, from `tried` on. The first belongs to `secret`.
    ready: [[u8; 32]; BATCH],
    tried: usize,
    /// Random, as the rules for signatures want it.
    prefix: [u8; 32],
}

impl LinkSearch {
    pub fn new(destination: &Address, least: Work, rng: &mut impl Random) -> Self {
        let exchange = StaticSecret::from(rng.bytes::<32>());
        let secret = Scalar::from_bytes_mod_order_wide(&rng.bytes());
        Self {
            about: *destination,
            least,
            exchange_public: x25519_dalek::PublicKey::from(&exchange).to_bytes(),
            exchange,
            secret,
            point: EdwardsPoint::mul_base(&secret),
            ready: [[0; 32]; BATCH],
            tried: BATCH,
            prefix: rng.bytes(),
        }
    }

    /// Tries `n` more. Every 16th takes longer.
    pub fn step(&mut self, n: u32) -> Option<LinkKeys> {
        for _ in 0..n {
            if self.tried == BATCH {
                let points: [EdwardsPoint; BATCH] = core::array::from_fn(|_| {
                    let p = self.point;
                    self.point += ED25519_BASEPOINT_POINT;
                    p
                });
                self.ready = EdwardsPoint::compress_batch(&points).map(|p| p.to_bytes());
                self.tried = 0;
            }
            let public = &self.ready[self.tried];
            if link_work(&self.about, &self.exchange_public, public) >= self.least {
                let signing = Signing::from_parts(self.secret, self.prefix, public)?;
                return Some(LinkKeys {
                    exchange: self.exchange.clone(),
                    exchange_public: self.exchange_public,
                    signing,
                });
            }
            self.tried += 1;
            self.secret += Scalar::ONE;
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
        zeroize::Zeroize::zeroize(&mut self.prefix);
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

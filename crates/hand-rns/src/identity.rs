//! Keys: signing, and encryption of single packets to a destination.

use crate::crypto::{TokenKey, derive, hash16, open, seal, short};
use crate::packet::{Header, Kind, Packet, PacketBuf, To};
use crate::{Address, Error, Random};
use curve25519_dalek::Scalar;
use ed25519_dalek::hazmat::{ExpandedSecretKey, raw_sign};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use x25519_dalek::{PublicKey, StaticSecret};

/// Most bytes in one encrypted packet to a destination.
pub const MAX_SEALED: usize = 383;

/// The public half: X25519 key, then Ed25519 key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Public(pub [u8; 64]);

impl Public {
    pub fn hash(&self) -> Address {
        hash16(&[&self.0])
    }

    pub fn exchange_key(&self) -> [u8; 32] {
        core::array::from_fn(|i| self.0[i])
    }

    pub fn signing_key(&self) -> [u8; 32] {
        core::array::from_fn(|i| self.0[32 + i])
    }

    pub fn verify(&self, message: &[u8], signature: &[u8]) -> Result<(), Error> {
        verify(&self.signing_key(), message, signature)
    }

    /// Encrypts for this identity, with its newest ratchet key if it has announced one.
    /// Writes temporary key and token; returns the length.
    pub fn seal(
        &self,
        ratchet: Option<&[u8; 32]>,
        rng: &mut impl Random,
        parts: &[&[u8]],
        out: &mut [u8],
    ) -> Result<usize, Error> {
        let secret = StaticSecret::from(rng.bytes::<32>());
        let their = ratchet.copied().unwrap_or(self.exchange_key());
        let key = derive(&agree(&secret, &their)?, &self.hash());
        let (head, body) = out.split_at_mut_checked(32).ok_or(Error::Full)?;
        head.copy_from_slice(PublicKey::from(&secret).as_bytes());
        Ok(32 + seal(&key, rng, parts, body)?)
    }
}

pub(crate) fn verify(key: &[u8; 32], message: &[u8], signature: &[u8]) -> Result<(), Error> {
    let key = VerifyingKey::from_bytes(key).map_err(|_| Error::Forged)?;
    let sig = Signature::from_slice(signature).map_err(|_| Error::Malformed)?;
    key.verify_strict(message, &sig).map_err(|_| Error::Forged)
}

/// A signing key as the number itself, not the seed it usually comes from:
/// keys that carry work are found by counting that number up.
pub(crate) struct Signing {
    key: ExpandedSecretKey,
    public: VerifyingKey,
}

impl Signing {
    /// None if the public key is not the one of this number.
    pub(crate) fn from_parts(scalar: Scalar, prefix: [u8; 32], public: &[u8; 32]) -> Option<Self> {
        Some(Self::new(ExpandedSecretKey { scalar, hash_prefix: prefix })).filter(|s| s.public.as_bytes() == public)
    }

    /// Signing with a public key of another number would reveal the secret one, so it is always made here.
    fn new(key: ExpandedSecretKey) -> Self {
        Self { public: VerifyingKey::from(&key), key }
    }

    pub(crate) fn from_seed(seed: &[u8; 32]) -> Self {
        Self::new(ExpandedSecretKey::from(seed))
    }

    pub(crate) fn public(&self) -> [u8; 32] {
        self.public.to_bytes()
    }

    pub(crate) fn sign(&self, message: &[u8]) -> [u8; 64] {
        raw_sign::<sha2::Sha512>(&self.key, message, &self.public).to_bytes()
    }
}

/// A shared secret, unless the other key is one that makes it predictable.
pub(crate) fn agree(ours: &StaticSecret, theirs: &[u8; 32]) -> Result<[u8; 32], Error> {
    let s = ours.diffie_hellman(&PublicKey::from(*theirs));
    if s.was_contributory() { Ok(s.to_bytes()) } else { Err(Error::Forged) }
}

/// An identity with its private keys, which are wiped when it is dropped.
#[derive(Clone)]
pub struct Identity {
    exchange: StaticSecret,
    signing: SigningKey,
    public: Public,
    hash: Address,
}

impl Identity {
    /// From the 64 private bytes, in the reference program's order.
    pub fn from_bytes(private: &[u8; 64]) -> Self {
        let exchange = StaticSecret::from(core::array::from_fn::<u8, 32, _>(|i| private[i]));
        let signing = SigningKey::from_bytes(&core::array::from_fn(|i| private[32 + i]));
        let mut public = [0; 64];
        public[..32].copy_from_slice(PublicKey::from(&exchange).as_bytes());
        public[32..].copy_from_slice(signing.verifying_key().as_bytes());
        let public = Public(public);
        Self { exchange, signing, public, hash: public.hash() }
    }

    pub fn generate(rng: &mut impl Random) -> Self {
        Self::from_bytes(&rng.bytes())
    }

    /// The private bytes, for encrypted storage.
    pub fn to_bytes(&self) -> [u8; 64] {
        let mut b = [0; 64];
        b[..32].copy_from_slice(self.exchange.as_bytes());
        b[32..].copy_from_slice(self.signing.as_bytes());
        b
    }

    pub fn public(&self) -> &Public {
        &self.public
    }

    pub fn hash(&self) -> Address {
        self.hash
    }

    pub fn sign(&self, message: &[u8]) -> [u8; 64] {
        self.signing.sign(message).to_bytes()
    }

    pub(crate) fn signing(&self) -> Signing {
        Signing::from_seed(self.signing.as_bytes())
    }

    /// Decrypts a packet sent to one of our destinations. The packet does not say
    /// which key it used, so the ratchets are tried first, newest first.
    pub fn open<'a, 'r>(
        &self,
        ratchets: impl IntoIterator<Item = &'r Ratchet>,
        data: &[u8],
        out: &'a mut [u8],
    ) -> Result<&'a mut [u8], Error> {
        let (their, token) = data.split_at_checked(32).ok_or(Error::Malformed)?;
        let their: [u8; 32] = core::array::from_fn(|i| their[i]);
        let mut found = None;
        for secret in ratchets.into_iter().map(|r| &r.0).chain([&self.exchange]) {
            let key = derive(&agree(secret, &their)?, &self.hash);
            // Twice for the right key: the borrow of `out` cannot leave the loop.
            if open(&key, token, out).is_ok() {
                found = Some(key);
                break;
            }
        }
        open(&found.ok_or(Error::Forged)?, token, out)
    }
}

/// A short-lived key announced in place of the identity's own, so that a later
/// loss of the identity does not reveal old messages. Changed by the caller now
/// and then; old ones are kept as long as messages may be under way, up to 30 days:
/// see [`crate::node::Node::ratchets`].
#[derive(Clone)]
pub struct Ratchet(pub(crate) StaticSecret);

impl Ratchet {
    pub fn from_bytes(private: [u8; 32]) -> Self {
        Self(StaticSecret::from(private))
    }

    pub fn generate(rng: &mut impl Random) -> Self {
        Self::from_bytes(rng.bytes())
    }

    pub fn to_bytes(&self) -> [u8; 32] {
        self.0.to_bytes()
    }

    pub fn public(&self) -> [u8; 32] {
        PublicKey::from(&self.0).to_bytes()
    }
}

/// A destination shared by everybody who has its key. Reaches direct neighbours
/// only, as transport nodes do not carry its packets, and nobody confirms them.
#[derive(Clone)]
pub struct Group {
    pub address: Address,
    key: TokenKey,
}

impl Group {
    /// The key is passed on by other means, with the address: that of the reference
    /// program holds an identity made at random, so it does not follow from the name.
    pub fn new(address: Address, key: TokenKey) -> Self {
        Self { address, key }
    }

    pub fn seal(&self, parts: &[&[u8]], rng: &mut impl Random) -> Result<PacketBuf, Error> {
        let mut p = PacketBuf::new(&Header::new(Kind::Data, To::Group, self.address, 0));
        p.append(|room| seal(&self.key, rng, parts, room))?;
        Ok(p)
    }

    /// Reads a packet from [`crate::node::Event::Shared`].
    pub fn open<'a>(&self, p: &Packet, out: &'a mut [u8]) -> Result<&'a [u8], Error> {
        if p.header.to != To::Group || p.header.address != self.address {
            return Err(Error::Unexpected);
        }
        open(&self.key, p.data, out).map(|b| &*b)
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.key);
    }
}

/// Confirms a single packet to one of our destinations, given its hash.
pub fn prove(identity: &Identity, hash: &[u8; 32]) -> Result<PacketBuf, Error> {
    let header = Header::new(Kind::Proof, To::Single, short(hash), 0);
    PacketBuf::with(&header, &[&identity.sign(hash)])
}

/// Kept by the sender of a single packet to recognise its confirmation.
#[derive(Clone, Copy, Debug)]
pub struct Receipt {
    pub hash: [u8; 32],
    signing: [u8; 32],
}

impl Receipt {
    pub fn new(sent: &PacketBuf, to: &Public) -> Self {
        Self { hash: sent.hash(), signing: to.signing_key() }
    }

    /// Whether this is the receiver's signed confirmation. It may or may not repeat the hash.
    pub fn confirmed_by(&self, p: &Packet) -> bool {
        let signature = match p.data.split_at_checked(32) {
            Some((h, s)) if p.data.len() == 96 && *h == self.hash => s,
            _ => p.data,
        };
        p.header.kind == Kind::Proof
            && p.header.address == short::<16>(&self.hash)
            && verify(&self.signing, &self.hash, signature).is_ok()
    }
}

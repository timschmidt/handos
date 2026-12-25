//! Keys, signatures and the packet cipher. All primitives come from the RustCrypto and dalek crates.

use aes::Aes128;
use aes::cipher::{BlockCipherDecrypt, BlockCipherEncrypt, KeyInit as _};
use curve25519_dalek::edwards::CompressedEdwardsY;
use ed25519_dalek::hazmat::{ExpandedSecretKey, raw_sign};
use ed25519_dalek::{Signature, VerifyingKey};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256, Sha512};
use zeroize::Zeroize;

pub(crate) const BLOCK: usize = 16;
pub(crate) const MAC: usize = 2;

/// A node's address and the key others encrypt to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PublicKey(pub [u8; 32]);

impl PublicKey {
    pub(crate) fn verify(&self, message: &[u8], signature: &[u8; 64]) -> bool {
        // Not `verify_strict`: we must accept what other MeshCore nodes accept.
        VerifyingKey::from_bytes(&self.0)
            .is_ok_and(|key| ed25519_dalek::Verifier::verify(&key, message, &Signature::from_bytes(signature)).is_ok())
    }
}

/// A key pair. Whoever has it is this node.
#[derive(Clone)]
pub struct Identity {
    /// Scalar and signing prefix, as MeshCore stores and exports them.
    private: [u8; 64],
    public: PublicKey,
}

impl core::fmt::Debug for Identity {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Identity({:02x?})", &self.public.0[..4])
    }
}

impl Identity {
    /// Make an identity from 32 bytes of true randomness. `None` for one in 128 seeds: addresses that begin with 00 or
    /// FF are reserved. Try again with another.
    pub fn from_seed(seed: &[u8; 32]) -> Option<Self> {
        let mut private: [u8; 64] = Sha512::digest(seed).into();
        private[0] &= 248;
        private[31] = private[31] & 63 | 64;
        Self::from_bytes(&private)
    }

    /// Restore from [`to_bytes`](Self::to_bytes), or from another MeshCore device's exported private key.
    pub fn from_bytes(private: &[u8; 64]) -> Option<Self> {
        let expanded = ExpandedSecretKey::from_bytes(private);
        let public = PublicKey(VerifyingKey::from(&expanded).to_bytes());
        (public.0[0] != 0 && public.0[0] != 0xFF).then_some(Self { private: *private, public })
    }

    /// The private key. Keep it secret.
    pub fn to_bytes(&self) -> [u8; 64] {
        self.private
    }

    pub fn public(&self) -> PublicKey {
        self.public
    }

    pub(crate) fn sign(&self, message: &[u8]) -> [u8; 64] {
        let expanded = ExpandedSecretKey::from_bytes(&self.private);
        let public = VerifyingKey::from(&expanded);
        raw_sign::<Sha512>(&expanded, message, &public).to_bytes()
    }

    /// Overwrites the private key where it lies. What is left is no identity: put another in its place.
    pub(crate) fn wipe(&mut self) {
        self.private.zeroize();
        self.public.0.zeroize();
    }

    /// The secret shared with another node, or `None` if its key is not a usable one.
    pub(crate) fn shared(&self, other: &PublicKey) -> Option<[u8; 32]> {
        let mut scalar = [0; 32];
        scalar.copy_from_slice(&self.private[..32]);
        let point = CompressedEdwardsY(other.0).decompress()?.to_montgomery();
        let secret = point.mul_clamped(scalar).to_bytes();
        // Zero comes from keys made to give everyone the same secret.
        (secret != [0; 32]).then_some(secret)
    }
}

/// SHA-256 over several parts, cut to N bytes.
pub(crate) fn hash<const N: usize>(parts: &[&[u8]]) -> [u8; N] {
    let mut sha = Sha256::new();
    for part in parts {
        sha.update(part);
    }
    let full = sha.finalize();
    let mut out = [0; N];
    out.copy_from_slice(&full[..N]);
    out
}

fn mac(key: &[u8], parts: &[&[u8]]) -> [u8; MAC] {
    // A key of any length is accepted, so the other branch never runs.
    let Ok(mut hmac) = <Hmac<Sha256> as hmac::KeyInit>::new_from_slice(key) else { return [0; MAC] };
    for part in parts {
        hmac.update(part);
    }
    let full = hmac.finalize().into_bytes();
    [full[0], full[1]]
}

/// The code that marks a flood packet as belonging to a region.
pub(crate) fn region_code(key: &[u8; 16], kind: u8, payload: &[u8]) -> u16 {
    match u16::from_le_bytes(mac(key, &[&[kind], payload])) {
        0 => 1,
        0xFFFF => 0xFFFE,
        code => code,
    }
}

fn cipher(secret: &[u8; 32]) -> Aes128 {
    let mut key = [0; 16];
    key.copy_from_slice(&secret[..16]);
    Aes128::new(&key.into())
}

/// Length of [`seal`]'s result.
pub(crate) const fn sealed_len(plain: usize) -> usize {
    MAC + plain.div_ceil(BLOCK) * BLOCK
}

/// Encrypt and authenticate: MAC, then AES-128 blocks, the last one filled with zeros. `None` if `out` is too short.
pub(crate) fn seal(secret: &[u8; 32], plain: &[u8], out: &mut [u8]) -> Option<usize> {
    let len = sealed_len(plain.len());
    let (tag, body) = out.get_mut(..len)?.split_at_mut(MAC);
    body.fill(0);
    body[..plain.len()].copy_from_slice(plain);
    let aes = cipher(secret);
    for block in body.as_chunks_mut::<BLOCK>().0 {
        aes.encrypt_block(block.into());
    }
    tag.copy_from_slice(&mac(secret, &[body]));
    Some(len)
}

/// Check and decrypt. The result keeps the zeros that filled the last block.
pub(crate) fn open<'a>(secret: &[u8; 32], sealed: &[u8], out: &'a mut [u8]) -> Option<&'a mut [u8]> {
    let (tag, body) = sealed.split_at_checked(MAC)?;
    if body.is_empty() || !body.len().is_multiple_of(BLOCK) || mac(secret, &[body]) != tag {
        return None;
    }
    let out = out.get_mut(..body.len())?;
    out.copy_from_slice(body);
    let aes = cipher(secret);
    for block in out.as_chunks_mut::<BLOCK>().0 {
        aes.decrypt_block(block.into());
    }
    Some(out)
}

//! Two signatures under each update: Ed25519, and SLH-DSA-SHA2-128s (FIPS 205),
//! which a quantum computer does not break either. A file counts only if both
//! are right, so a fault in one of the two schemes, or in its crate, is not
//! enough to forge one.
//!
//! Why SLH-DSA and not ML-DSA: it rests on nothing but SHA-256, on which the
//! rest of an update rests too, and a key that is built in for years should not
//! hang on the younger mathematics of lattices. One check takes 24 KB of stack
//! here, against 101 KB for ML-DSA-44 and 155 KB for ML-DSA-65 (added up from
//! the machine code of slh-dsa 0.2.0 and ml-dsa 0.1.3), and no more flash. The
//! price is a signature of 7,856 bytes instead of 2,420, which is nothing beside
//! a firmware, and a third of a second for signing on the PC.
//!
//! Neither crate was ever audited by somebody independent; both say so.

use ed25519_dalek::{Signature, VerifyingKey};
use slh_dsa::Sha2_128s;

use crate::header::SIGNED_LEN;

const ED25519: usize = 64;
const SLH_DSA: usize = 7856;
/// Bytes of both signatures: Ed25519 first.
pub(crate) const SIGNATURES_LEN: usize = ED25519 + SLH_DSA;

/// Bytes of a [`PublicKey`].
pub const KEY_LEN: usize = 64;
/// Who may sign: a public key of Ed25519 and, behind it, one of SLH-DSA. They
/// belong together: one signature by each of two owners is none.
pub type PublicKey = [u8; KEY_LEN];

/// In front of what Ed25519 signs, and the context of SLH-DSA. So neither
/// signature can be taken for one that was made for something else.
pub(crate) type Purpose = [u8; 16];
/// Of the start of an update file.
pub(crate) const UPDATE: &Purpose = b"HandOS update 3\0";
/// Of a [`Poster`](crate::Poster).
pub(crate) const POSTER: &Purpose = b"HandOS poster 1\0";

fn labelled(purpose: &Purpose, signed: &[u8; SIGNED_LEN]) -> [u8; size_of::<Purpose>() + SIGNED_LEN] {
    let mut m = [0; size_of::<Purpose>() + SIGNED_LEN];
    m[..purpose.len()].copy_from_slice(purpose);
    m[purpose.len()..].copy_from_slice(signed);
    m
}

/// Whether both signatures are those of `key`. The quick one goes first, so a
/// file from somebody else costs little.
pub(crate) fn is_signed(
    purpose: &Purpose,
    signed: &[u8; SIGNED_LEN],
    signatures: &[u8; SIGNATURES_LEN],
    key: &PublicKey,
) -> bool {
    let (Some((ed, slh)), Some((ed_key, slh_key))) =
        (signatures.split_first_chunk::<ED25519>(), key.split_first_chunk::<32>())
    else {
        return false;
    };
    by_ed25519(purpose, signed, ed, ed_key) && by_slh_dsa(purpose, signed, slh, slh_key)
}

#[inline(never)]
fn by_ed25519(purpose: &Purpose, signed: &[u8; SIGNED_LEN], signature: &[u8; ED25519], key: &[u8; 32]) -> bool {
    // The strict check also refuses keys of small order, with which one
    // signature would fit many messages.
    VerifyingKey::from_bytes(key)
        .is_ok_and(|k| k.verify_strict(&labelled(purpose, signed), &Signature::from_bytes(signature)).is_ok())
}

/// Its frame has 21 KB: the crate copies the signature. By itself, so that
/// nothing else is called on top of that.
#[inline(never)]
fn by_slh_dsa(purpose: &Purpose, signed: &[u8; SIGNED_LEN], signature: &[u8], key: &[u8]) -> bool {
    let key = slh_dsa::VerifyingKey::<Sha2_128s>::try_from(key);
    let signature = slh_dsa::Signature::<Sha2_128s>::try_from(signature);
    matches!((key, signature), (Ok(k), Ok(s)) if k.try_verify_with_context(signed, purpose, &s).is_ok())
}

/// Both secret keys.
#[cfg(feature = "sign")]
pub struct Secret {
    ed25519: ed25519_dalek::SigningKey,
    slh_dsa: slh_dsa::SigningKey<Sha2_128s>,
}

#[cfg(feature = "sign")]
impl Secret {
    /// Random bytes that make both keys: 32 for Ed25519, three times 16 for
    /// SLH-DSA.
    pub const SEED: usize = 32 + 3 * 16;

    /// The same bytes make the same keys.
    #[must_use]
    pub fn from_seed(seed: &[u8; Secret::SEED]) -> Secret {
        let mut ed = [0; 32];
        ed.copy_from_slice(&seed[..32]);
        // By the names of FIPS 205: SK.seed, SK.prf, PK.seed.
        let slh_dsa = slh_dsa::SigningKey::slh_keygen_internal(&seed[32..48], &seed[48..64], &seed[64..]);
        Secret { ed25519: ed25519_dalek::SigningKey::from_bytes(&ed), slh_dsa }
    }

    #[must_use]
    pub fn public(&self) -> PublicKey {
        let mut key = [0; KEY_LEN];
        key[..32].copy_from_slice(&self.ed25519.verifying_key().to_bytes());
        key[32..].copy_from_slice(&slh_dsa::signature::Keypair::verifying_key(&self.slh_dsa).to_bytes());
        key
    }

    /// The start of a file: these bytes and both signatures of them, whatever
    /// they say. Always the same for the same bytes.
    #[must_use]
    pub fn seal(&self, signed: &[u8; SIGNED_LEN]) -> [u8; crate::HEADER_LEN] {
        self.seal_for(UPDATE, signed)
    }

    /// The same for the start of a [`Poster`](crate::Poster).
    #[must_use]
    pub fn seal_poster(&self, signed: &[u8; SIGNED_LEN]) -> [u8; crate::HEADER_LEN] {
        self.seal_for(POSTER, signed)
    }

    fn seal_for(&self, purpose: &Purpose, signed: &[u8; SIGNED_LEN]) -> [u8; crate::HEADER_LEN] {
        let ed = ed25519_dalek::Signer::sign(&self.ed25519, &labelled(purpose, signed)).to_bytes();
        let mut head = [0; crate::HEADER_LEN];
        head[..SIGNED_LEN].copy_from_slice(signed);
        head[SIGNED_LEN..SIGNED_LEN + ED25519].copy_from_slice(&ed);
        // It fails only for a context of more than 255 bytes.
        if let Ok(s) = self.slh_dsa.try_sign_with_context(signed, purpose, None) {
            head[SIGNED_LEN + ED25519..].copy_from_slice(&s.to_bytes());
        }
        head
    }
}

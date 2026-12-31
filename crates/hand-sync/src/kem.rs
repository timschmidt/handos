//! ML-KEM-768 (FIPS 203), the part of the handshake that a quantum computer
//! does not open. The computer makes a new key pair for each session, and the
//! device only ever encapsulates.
//!
//! The mathematics is the crate `ml-kem`, the same that SSH uses. It was never
//! audited by somebody independent, and says so; that is one reason why X25519
//! stays beside it.

use crate::noise::Key;
use ml_kem::{B32, EncapsulationKey, MlKem768};

/// Bytes of the public key.
pub const PUBLIC: usize = 1184;
/// Bytes of the sealed secret.
pub const SEALED: usize = 1088;

/// Makes a secret from `random` and seals it for `public`. `None` if that is no
/// key. **It takes 27 KB of stack,** where the secret and what it was made from
/// may stay: whoever has a thread for it wipes that afterwards.
#[inline(never)]
pub fn encapsulate(public: &[u8; PUBLIC], random: &[u8; 32], sealed: &mut [u8; SEALED]) -> Option<Key> {
    let key = EncapsulationKey::<MlKem768>::new(public.into()).ok()?;
    let (text, mut shared) = key.encapsulate_deterministic(&B32::from(*random));
    sealed.copy_from_slice(&text);
    let secret = Key::new(shared.into());
    zeroize::Zeroize::zeroize(shared.as_mut_slice());
    Some(secret)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ml_kem::{DecapsulationKey, KeyExport, kem::Decapsulate};

    /// NIST's own tests for ML-KEM-768 (usnistgov/ACVP-Server, FIPS 203): one
    /// for encapsulation and two for decapsulation, the second with a sealed
    /// secret that was changed. The crate's own tests take theirs from others.
    #[test]
    fn as_nist_has_it() {
        let mut rest = &include_bytes!("../tests/data/acvp-ml-kem.bin")[..];
        let mut next = |n: usize| {
            let (a, b) = rest.split_at(n);
            rest = b;
            a
        };
        let (public, random, sealed, secret) = (next(PUBLIC), next(32), next(SEALED), next(32));
        let mut out = [0; SEALED];
        let public: &[u8; PUBLIC] = public.try_into().unwrap();
        let made = encapsulate(public, random.try_into().unwrap(), &mut out).unwrap();
        assert_eq!((&out[..], &made[..]), (sealed, secret));
        for _ in 0..2 {
            let (key, sealed, secret) = (next(2400), next(SEALED), next(32));
            #[allow(deprecated, reason = "NIST gives this form of the key")]
            let key = DecapsulationKey::<MlKem768>::from_expanded(key.try_into().unwrap()).unwrap();
            assert_eq!(key.decapsulate(sealed.try_into().unwrap())[..], *secret);
        }
        assert!(rest.is_empty());
    }

    #[test]
    fn what_is_no_key() {
        let good = DecapsulationKey::<MlKem768>::from_seed([5; 64].into()).encapsulation_key().to_bytes();
        let good: [u8; PUBLIC] = good.into();
        assert!(encapsulate(&good, &[1; 32], &mut [0; SEALED]).is_some());
        // Two numbers of 12 bits that are not below 3329.
        let mut bad = good;
        bad[..3].fill(0xff);
        assert!(encapsulate(&bad, &[1; 32], &mut [0; SEALED]).is_none());
    }
}

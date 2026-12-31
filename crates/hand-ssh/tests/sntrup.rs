//! The copy of `sntrup761`, which nobody has audited: published vectors, and input from hostile
//! servers.
#![cfg(feature = "pq")]

use sntrup761::{CIPHERTEXT_SIZE, Ciphertext, DecapsulationKey, EncapsulationKey, generate_key_from_seed};

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
}

/// Repeatable numbers.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn fill(&mut self, b: &mut [u8]) {
        b.iter_mut().for_each(|b| *b = (self.next() >> 32) as u8);
    }
}

/// Secret key, ciphertext and shared secret of draft-josefsson-ntruprime-streamlined-00.
#[test]
fn published_vectors() {
    let text = include_str!("data/sntrup761");
    let v: Vec<_> = text.lines().map(|l| bytes(l.split_once(' ').unwrap().1)).collect();
    assert_eq!(v.len(), 6);
    for v in v.chunks(3) {
        let key = DecapsulationKey::try_from(&v[0][..]).unwrap();
        let sent = Ciphertext::try_from(&v[1][..]).unwrap();
        assert_eq!(key.decapsulate(&sent).as_ref(), &v[2][..]);
    }
}

#[test]
fn both_sides_agree() {
    for i in 0..20 {
        let (public, secret) = generate_key_from_seed([i; 32]);
        assert_eq!(EncapsulationKey::from(&secret), public);
        let (sent, shared) = public.encapsulate_deterministic([i ^ 0xa5; 32]);
        assert_eq!(secret.decapsulate(&sent).as_ref(), shared.as_ref());
    }
}

/// Whatever a server sends gives some secret that it can't know, and never a panic: sums that run
/// over would be one here.
#[test]
fn damaged_ciphertexts() {
    let mut rng = Rng(4);
    let (public, secret) = generate_key_from_seed([1; 32]);
    let (sent, shared) = public.encapsulate_deterministic([2; 32]);
    let good: [u8; CIPHERTEXT_SIZE] = sent.as_ref().try_into().unwrap();
    for round in 0..600 {
        let mut b = good;
        match round % 4 {
            0 => b[rng.next() as usize % CIPHERTEXT_SIZE] ^= 1 << (rng.next() % 8),
            1 => rng.fill(&mut b),
            2 => {
                let at = rng.next() as usize % CIPHERTEXT_SIZE;
                rng.fill(&mut b[at..]);
            }
            _ => b.fill(rng.next() as u8),
        }
        if b != good {
            assert_ne!(secret.decapsulate(&Ciphertext::from(b)).as_ref(), shared.as_ref(), "{round}");
        }
    }
    for length in [0, CIPHERTEXT_SIZE - 1, CIPHERTEXT_SIZE + 1] {
        assert!(Ciphertext::try_from(&vec![0; length][..]).is_err());
    }
}

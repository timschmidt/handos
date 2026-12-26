//! CPace as in draft-irtf-cfrg-cpace-20, with ristretto255 and SHA-512: two
//! sides that know the same short code get the same strong key. Whoever does
//! not know the code gets one guess for each run and learns nothing that
//! would help to try codes elsewhere.
//!
//! There is no maintained crate for it. Only the few lines that put the
//! pieces together are ours; curve and hash come from reviewed crates, and
//! the draft's test vectors are checked below.

use curve25519_dalek::ristretto::{CompressedRistretto, RistrettoPoint};
use curve25519_dalek::scalar::Scalar;
use curve25519_dalek::traits::IsIdentity;
use sha2::{Digest, Sha512};
use zeroize::{Zeroize, Zeroizing};

pub const POINT: usize = 32;
/// Names this run; the side that starts chooses it at random.
pub const RUN: usize = 16;
const NAME: &[u8] = b"CPaceRistretto255";
const BLOCK: usize = 128;

/// Each part with its length in front. All of ours are below 128 bytes, where
/// the draft's length is one byte.
fn add(h: &mut Sha512, parts: &[&[u8]]) {
    for p in parts {
        h.update([p.len() as u8]);
        h.update(p);
    }
}

fn generator(code: &[u8], channel: &[u8], run: &[u8; RUN]) -> RistrettoPoint {
    let mut h = Sha512::new();
    let zeros = (BLOCK - 1).saturating_sub(1 + code.len() + 1 + NAME.len());
    add(&mut h, &[NAME, code, &[0; BLOCK][..zeros], channel, run]);
    let mut wide = Zeroizing::new([0; 64]);
    h.finalize_into((&mut *wide).into());
    RistrettoPoint::from_uniform_bytes(&wide)
}

/// One side's part of a run.
pub struct Half {
    secret: Scalar,
    /// To be sent to the other side.
    pub public: [u8; POINT],
}

impl Drop for Half {
    fn drop(&mut self) {
        self.secret.zeroize();
    }
}

impl Half {
    /// `random` must be new for each run. Code and channel are short: below
    /// 100 bytes each.
    pub fn new(code: &[u8], channel: &[u8], run: &[u8; RUN], random: &[u8; 64]) -> Self {
        Self::with(code, channel, run, Scalar::from_bytes_mod_order_wide(random))
    }

    fn with(code: &[u8], channel: &[u8], run: &[u8; RUN], secret: Scalar) -> Self {
        let mut g = generator(code, channel, run);
        let public = (g * secret).compress().to_bytes();
        g.zeroize();
        Half { secret, public }
    }

    fn shared(&self, theirs: &[u8; POINT]) -> Option<Zeroizing<[u8; POINT]>> {
        let p = Zeroizing::new(CompressedRistretto(*theirs).decompress()? * self.secret);
        (!p.is_identity()).then(|| Zeroizing::new(p.compress().to_bytes()))
    }

    /// The key, if the other side's part is a sound one. Whether the codes
    /// were the same shows only when the key is used. `first` says whether
    /// this is the side that began.
    pub fn finish(&self, run: &[u8; RUN], theirs: &[u8; POINT], first: bool) -> Option<Zeroizing<[u8; 64]>> {
        let k = self.shared(theirs)?;
        let (a, b) = if first { (&self.public, theirs) } else { (theirs, &self.public) };
        Some(key(run, &k, [a, &[]], [b, &[]]))
    }
}

fn key(run: &[u8; RUN], k: &[u8; POINT], a: [&[u8]; 2], b: [&[u8]; 2]) -> Zeroizing<[u8; 64]> {
    let mut h = Sha512::new();
    add(&mut h, &[b"CPaceRistretto255_ISK", run, k]);
    add(&mut h, &a);
    add(&mut h, &b);
    let mut out = Zeroizing::new([0; 64]);
    h.finalize_into((&mut *out).into());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex<const N: usize>(s: &str) -> [u8; N] {
        core::array::from_fn(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
    }

    /// Appendix B.3 of the draft.
    #[test]
    fn published_vectors() {
        let run = hex("7e4b4791d6a8ef019b936c79fb7f2c57");
        let channel = b"\x0bA_initiator\x0bB_responder";
        let g = generator(b"Password", channel, &run).compress().to_bytes();
        assert_eq!(g, hex("222b6b195fe84b1652badb6f6a3ae3d24341e7306967f0b8115b40d5698c7e56"));
        let scalar = |s| Scalar::from_canonical_bytes(hex(s)).unwrap();
        let a = scalar("da3d23700a9e5699258aef94dc060dfda5ebb61f02a5ea77fad53f4ff0976d08");
        let b = scalar("d2316b454718c35362d83d69df6320f38578ed5984651435e2949762d900b80d");
        let a = Half::with(b"Password", channel, &run, a);
        let b = Half::with(b"Password", channel, &run, b);
        assert_eq!(a.public, hex("d6bac480f2c386c394efc7c47adb9925dcd2630b64f240c50f8d0eec482b9157"));
        assert_eq!(b.public, hex("3ea7e0b19560d7c0b0f5734f63b955286dfa8232b5ebe63324e2d9e7433f7258"));
        let k = a.shared(&b.public).unwrap();
        assert_eq!(k, b.shared(&a.public).unwrap());
        assert_eq!(*k, hex("80b69a8a76457ab6a4d7f887a4bf6b55a2f80ac19c333f917a05fc9887c8b40f"));
        let isk = key(&run, &k, [&a.public, b"ADa"], [&b.public, b"ADb"]);
        let wanted = "b69effbf61b51d56401c0f65601abe428de8206feaaf0e32198896dcae7b35cd\
                      2b38950a39dfd5d4a79164614c2984f7daa460b588c1e80c3fa2068af7900447";
        assert_eq!(*isk, hex(wanted));
    }

    #[test]
    fn same_code_same_key() {
        let run = [7; RUN];
        let half = |code: &[u8], r| Half::new(code, b"x", &run, &[r; 64]);
        let (a, b, c) = (half(b"123456", 1), half(b"123456", 2), half(b"123457", 3));
        assert_eq!(a.finish(&run, &b.public, true).unwrap(), b.finish(&run, &a.public, false).unwrap());
        assert_ne!(a.finish(&run, &c.public, true).unwrap(), c.finish(&run, &a.public, false).unwrap());
        // The neutral point, and bytes that are no point.
        assert!(a.finish(&run, &[0; 32], true).is_none() && a.finish(&run, &[0xff; 32], true).is_none());
    }
}

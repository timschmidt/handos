//! The handshake `Noise_NNpsk0_25519_ChaChaPoly_SHA256` (noiseprotocol.org,
//! revision 34): both sides prove that they know the key made when pairing,
//! and each session gets new keys that nobody can work out later, not even
//! with that key.
//!
//! Written out for this one pattern, without allocation, over reviewed
//! crates. The tests talk to `snow`, which is written by others.

use chacha20poly1305::aead::{AeadInOut, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce, Tag};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::Zeroizing;

const NAME: &[u8] = b"Noise_NNpsk0_25519_ChaChaPoly_SHA256";
pub const KEY: usize = 32;
pub const TAG: usize = 16;
/// Each of the two messages: a public key and a tag over nothing.
pub const HELLO: usize = 32 + TAG;

pub type Key = Zeroizing<[u8; KEY]>;

/// One direction of a session.
pub struct Cipher {
    cipher: ChaCha20Poly1305,
    count: u64,
}

impl Cipher {
    fn new(key: &[u8; KEY]) -> Self {
        Cipher { cipher: ChaCha20Poly1305::new(key.into()), count: 0 }
    }

    #[cfg(test)]
    pub fn test(key: u8) -> Self {
        Cipher::new(&[key; KEY])
    }

    fn nonce(&mut self) -> Option<Nonce> {
        let mut n = [0; 12];
        n[4..].copy_from_slice(&self.count.to_le_bytes());
        self.count = self.count.checked_add(1)?;
        Some(n.into())
    }

    /// Encrypts in place.
    pub fn seal(&mut self, bound: &[u8], text: &mut [u8]) -> Option<[u8; TAG]> {
        let n = self.nonce()?;
        self.cipher.encrypt_inout_detached(&n, bound, text.into()).ok().map(Into::into)
    }

    /// Decrypts in place. A message that was changed, repeated, left out or
    /// moved does not open.
    pub fn open(&mut self, bound: &[u8], text: &mut [u8], tag: &[u8; TAG]) -> Option<()> {
        let n = self.nonce()?;
        self.cipher.decrypt_inout_detached(&n, bound, text.into(), &Tag::from(*tag)).ok()
    }
}

/// Noise's "symmetric state".
struct State {
    chain: Key,
    hash: [u8; 32],
    key: Key,
}

impl State {
    /// Up to the public key of the side that begins.
    fn new(psk: &Key, prologue: &[u8], first: &PublicKey) -> Self {
        let name = Sha256::digest(NAME).into();
        let mut s = State { chain: Zeroizing::new(name), hash: name, key: Key::default() };
        s.mix_hash(prologue);
        let mut out = Zeroizing::new([0; 96]);
        s.expand(&**psk, &mut *out);
        s.chain.copy_from_slice(&out[..32]);
        s.mix_hash(&out[32..64]);
        s.key.copy_from_slice(&out[64..]);
        s.public(first);
        s
    }

    fn mix_hash(&mut self, data: &[u8]) {
        self.hash = Sha256::new().chain_update(self.hash).chain_update(data).finalize().into();
    }

    fn expand(&self, input: &[u8], out: &mut [u8]) {
        // Fails only for more than 8160 bytes.
        _ = Hkdf::<Sha256>::new(Some(&*self.chain), input).expand(&[], out);
    }

    fn mix_key(&mut self, input: &[u8]) {
        let mut out = Zeroizing::new([0; 64]);
        self.expand(input, &mut *out);
        self.chain.copy_from_slice(&out[..32]);
        self.key.copy_from_slice(&out[32..]);
    }

    /// Token `e`, which with a shared key also goes into the keys.
    fn public(&mut self, key: &PublicKey) {
        self.mix_hash(key.as_bytes());
        self.mix_key(key.as_bytes());
    }

    /// Token `ee`.
    fn agree(&mut self, ours: &StaticSecret, theirs: &PublicKey) -> Option<()> {
        let shared = ours.diffie_hellman(theirs);
        shared.was_contributory().then(|| self.mix_key(shared.as_bytes()))
    }

    /// An empty text, encrypted: shows that the keys are the same. Each key
    /// is used once.
    fn tag(&mut self) -> Option<[u8; TAG]> {
        let tag = Cipher::new(&self.key).seal(&self.hash, &mut [])?;
        self.mix_hash(&tag);
        Some(tag)
    }

    fn check(&mut self, tag: &[u8; TAG]) -> Option<()> {
        Cipher::new(&self.key).open(&self.hash, &mut [], tag)?;
        self.mix_hash(tag);
        Some(())
    }

    /// The keys for what the first side sends, and for what it gets.
    fn split(self) -> (Cipher, Cipher) {
        let mut out = Zeroizing::new([[0; 32]; 2]);
        self.expand(&[], out.as_flattened_mut());
        (Cipher::new(&out[0]), Cipher::new(&out[1]))
    }
}

fn message(public: &PublicKey, tag: [u8; TAG]) -> [u8; HELLO] {
    let mut m = [0; HELLO];
    m[..32].copy_from_slice(public.as_bytes());
    m[32..].copy_from_slice(&tag);
    m
}

fn parts(m: &[u8; HELLO]) -> (PublicKey, [u8; TAG]) {
    (PublicKey::from(core::array::from_fn::<u8, 32, _>(|i| m[i])), core::array::from_fn(|i| m[32 + i]))
}

/// The computer's side between the two messages.
pub struct Begun {
    state: State,
    secret: StaticSecret,
}

/// Returns the first message. `random` must be new each time.
pub fn begin(psk: &Key, prologue: &[u8], random: &[u8; 32]) -> Option<(Begun, [u8; HELLO])> {
    let secret = StaticSecret::from(*random);
    let public = PublicKey::from(&secret);
    let mut state = State::new(psk, prologue, &public);
    let tag = state.tag()?;
    Some((Begun { state, secret }, message(&public, tag)))
}

impl Begun {
    /// The keys to send and to receive with.
    pub fn finish(mut self, answer: &[u8; HELLO]) -> Option<(Cipher, Cipher)> {
        let (public, tag) = parts(answer);
        self.state.public(&public);
        self.state.agree(&self.secret, &public)?;
        self.state.check(&tag)?;
        Some(self.state.split())
    }
}

/// The device's side: the answer, and the keys to send and to receive with.
/// `None` if the other side does not know this key. An old first message sent
/// again gets an answer too; only the first message after this one shows that
/// there is somebody with the key.
pub fn answer(
    psk: &Key,
    prologue: &[u8],
    first: &[u8; HELLO],
    random: &[u8; 32],
) -> Option<([u8; HELLO], Cipher, Cipher)> {
    let (theirs, tag) = parts(first);
    let mut state = State::new(psk, prologue, &theirs);
    state.check(&tag)?;
    let secret = StaticSecret::from(*random);
    let public = PublicKey::from(&secret);
    state.public(&public);
    state.agree(&secret, &theirs)?;
    let message = message(&public, state.tag()?);
    let (from_first, to_first) = state.split();
    Some((message, to_first, from_first))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROLOGUE: &[u8] = b"test";

    fn theirs(psk: &[u8; 32]) -> snow::Builder<'_> {
        let b = snow::Builder::new("Noise_NNpsk0_25519_ChaChaPoly_SHA256".parse().unwrap());
        b.prologue(PROLOGUE).unwrap().psk(0, psk).unwrap()
    }

    /// Texts both ways, ours on one side and snow on the other.
    fn talk(send: &mut Cipher, recv: &mut Cipher, snow: &mut snow::TransportState) {
        for i in 0..5u8 {
            let (mut text, mut out) = (vec![i; 100 * usize::from(i)], [0; 1000]);
            let tag = send.seal(&[], &mut text).unwrap();
            text.extend(tag);
            let n = snow.read_message(&text, &mut out).unwrap();
            assert_eq!(out[..n], vec![i; 100 * usize::from(i)]);
            let n = snow.write_message(b"back", &mut out).unwrap();
            let (text, tag) = out[..n].split_last_chunk_mut::<TAG>().unwrap();
            recv.open(&[], text, tag).unwrap();
            assert_eq!(text, b"back");
        }
    }

    #[test]
    fn agrees_with_snow() {
        let psk = Zeroizing::new([42; 32]);
        let mut empty = [0; 0];
        // We begin.
        let mut s = theirs(&psk).build_responder().unwrap();
        let (begun, first) = begin(&psk, PROLOGUE, &[3; 32]).unwrap();
        assert_eq!(s.read_message(&first, &mut empty).unwrap(), 0);
        let mut m = [0; HELLO];
        assert_eq!(s.write_message(&[], &mut m).unwrap(), HELLO);
        let (mut send, mut recv) = begun.finish(&m).unwrap();
        talk(&mut send, &mut recv, &mut s.into_transport_mode().unwrap());
        // They begin.
        let mut s = theirs(&psk).build_initiator().unwrap();
        assert_eq!(s.write_message(&[], &mut m).unwrap(), HELLO);
        let (back, mut send, mut recv) = answer(&psk, PROLOGUE, &m, &[4; 32]).unwrap();
        assert_eq!(s.read_message(&back, &mut empty).unwrap(), 0);
        talk(&mut send, &mut recv, &mut s.into_transport_mode().unwrap());
    }

    #[test]
    fn nothing_changed_opens() {
        let (psk, other) = (Zeroizing::new([1; 32]), Zeroizing::new([2; 32]));
        let (_, first) = begin(&psk, PROLOGUE, &[3; 32]).unwrap();
        assert!(answer(&other, PROLOGUE, &first, &[4; 32]).is_none());
        assert!(answer(&psk, b"other", &first, &[4; 32]).is_none());
        let (back, mut send, _) = answer(&psk, PROLOGUE, &first, &[4; 32]).unwrap();
        for i in 0..HELLO * 8 {
            let flip = |m: &[u8; HELLO]| {
                let mut m = *m;
                m[i / 8] ^= 1 << (i % 8);
                m
            };
            // The highest bit of a public key does not count, but it is hashed.
            assert!(answer(&psk, PROLOGUE, &flip(&first), &[4; 32]).is_none());
            assert!(begin(&psk, PROLOGUE, &[3; 32]).unwrap().0.finish(&flip(&back)).is_none());
        }
        let (_, mut recv) = begin(&psk, PROLOGUE, &[3; 32]).unwrap().0.finish(&back).unwrap();
        let mut a = *b"one";
        let mut b = *b"two";
        let (ta, tb) = (send.seal(b"x", &mut a).unwrap(), send.seal(b"x", &mut b).unwrap());
        // In another order, with other surroundings, twice.
        assert!(recv.open(b"x", &mut b.clone(), &tb).is_none());
        recv.count = 0;
        assert!(recv.open(b"y", &mut a.clone(), &ta).is_none());
        recv.count = 0;
        assert!(recv.open(b"x", &mut a.clone(), &ta).is_some());
        assert!(recv.open(b"x", &mut a, &ta).is_none());
    }

    /// Public keys that make every shared secret zero.
    #[test]
    fn weak_keys() {
        let psk = Zeroizing::new([1; 32]);
        for weak in [[0; 32], core::array::from_fn(|i| u8::from(i == 0))] {
            let public = PublicKey::from(weak);
            let mut s = State::new(&psk, PROLOGUE, &public);
            let first = message(&public, s.tag().unwrap());
            assert!(answer(&psk, PROLOGUE, &first, &[4; 32]).is_none());
        }
    }
}

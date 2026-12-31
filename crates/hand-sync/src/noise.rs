//! The handshake `Noise_NNpsk0+hfs_25519+MLKEM768_ChaChaPoly_SHA256`
//! (noiseprotocol.org, revision 34, and its extension for hybrid forward
//! secrecy): both sides prove that they know the key made when pairing, and
//! each session gets new keys that nobody can work out later, not even with that
//! key. X25519 sees to that today, and ML-KEM-768 on the day when somebody has a
//! quantum computer and a recording from now. One of the two is enough.
//!
//! The messages are `e, e1` and `e, ee, ekem1` by the names of that extension.
//!
//! Written out for this one pattern, without allocation, over crates that others
//! have written. The tests talk to `snow`, which is written by others too.

use crate::kem::{PUBLIC, SEALED};
use chacha20poly1305::aead::{AeadInOut, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce, Tag};
use hkdf::Hkdf;
use ml_kem::{DecapsulationKey, KeyExport, MlKem768, kem::Decapsulate};
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::Zeroizing;

const NAME: &[u8] = b"Noise_NNpsk0+hfs_25519+MLKEM768_ChaChaPoly_SHA256";
const LASTING: &[u8] = b"HandOS sync 3 partners";
pub const KEY: usize = 32;
pub const TAG: usize = 16;
/// The first message, and the answer.
pub const HELLO: usize = 32 + PUBLIC + TAG + TAG;
pub const ANSWER: usize = 32 + SEALED + TAG + TAG;
/// Random bytes for the first one: X25519's secret and the seed of ML-KEM's.
pub const RANDOM: usize = 32 + 64;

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
    /// With the present key. The next one comes with a count of its own.
    cipher: Cipher,
}

impl State {
    /// Up to the public key of the side that begins.
    fn new(psk: &Key, prologue: &[u8], first: &PublicKey) -> Self {
        let name = Sha256::digest(NAME).into();
        let mut s = State { chain: Zeroizing::new(name), hash: name, cipher: Cipher::new(&[0; KEY]) };
        s.mix_hash(prologue);
        let mut out = Zeroizing::new([0; 96]);
        s.expand(&**psk, &[], &mut *out);
        s.chain.copy_from_slice(&out[..32]);
        s.mix_hash(&out[32..64]);
        s.public(first);
        s
    }

    fn mix_hash(&mut self, data: &[u8]) {
        self.hash = Sha256::new().chain_update(self.hash).chain_update(data).finalize().into();
    }

    fn expand(&self, input: &[u8], info: &[u8], out: &mut [u8]) {
        // Fails only for more than 8160 bytes.
        _ = Hkdf::<Sha256>::new(Some(&*self.chain), input).expand(info, out);
    }

    fn mix_key(&mut self, input: &[u8]) {
        let mut out = Zeroizing::new([[0; 32]; 2]);
        self.expand(input, &[], out.as_flattened_mut());
        self.chain.copy_from_slice(&out[0]);
        self.cipher = Cipher::new(&out[1]);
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

    /// Encrypts in place. Of nothing, the tag still shows that the keys are the
    /// same.
    fn seal(&mut self, text: &mut [u8], tag: &mut [u8; TAG]) -> Option<()> {
        *tag = self.cipher.seal(&self.hash, text)?;
        self.hash = self.with(text, tag);
        Some(())
    }

    fn open(&mut self, text: &mut [u8], tag: &[u8; TAG]) -> Option<()> {
        let hash = self.with(text, tag);
        self.cipher.open(&self.hash, text, tag)?;
        self.hash = hash;
        Some(())
    }

    fn with(&self, text: &[u8], tag: &[u8; TAG]) -> [u8; 32] {
        Sha256::new().chain_update(self.hash).chain_update(text).chain_update(tag).finalize().into()
    }

    /// `first`: for the side that began.
    fn split(self, first: bool) -> Keys {
        let mut out = Zeroizing::new([[0; 32]; 2]);
        self.expand(&[], &[], out.as_flattened_mut());
        let mut lasting = Key::default();
        let mut info = [0; LASTING.len() + 32];
        info[..LASTING.len()].copy_from_slice(LASTING);
        info[LASTING.len()..].copy_from_slice(&self.hash);
        self.expand(&[], &info, &mut *lasting);
        let (to, from) = if first { (&out[0], &out[1]) } else { (&out[1], &out[0]) };
        Keys { send: Cipher::new(to), receive: Cipher::new(from), lasting }
    }
}

/// What a handshake gives.
pub struct Keys {
    pub send: Cipher,
    pub receive: Cipher,
    /// For the partners to keep, if they have just met. It comes from all that
    /// went into the handshake and is bound to every byte of it. Noise itself
    /// has no such key; the label keeps it apart from the other two.
    pub lasting: Key,
}

/// A message: X25519's public key, what is ML-KEM's and its tag, and a tag
/// over nothing.
type Parts<'m> = (&'m mut [u8; 32], &'m mut [u8], &'m mut [u8; TAG], &'m mut [u8; TAG]);

fn parts(m: &mut [u8]) -> Option<Parts<'_>> {
    let (public, rest) = m.split_first_chunk_mut()?;
    let (rest, end) = rest.split_last_chunk_mut()?;
    let (kem, tag) = rest.split_last_chunk_mut()?;
    Some((public, kem, tag, end))
}

/// The computer's side between the two messages.
pub struct Begun {
    state: State,
    secret: StaticSecret,
    kem: DecapsulationKey<MlKem768>,
}

/// Writes the first message. `random` must be new each time.
pub fn begin(psk: &Key, prologue: &[u8], random: &[u8; RANDOM], first: &mut [u8; HELLO]) -> Option<Begun> {
    let (own, seed) = random.split_first_chunk::<32>()?;
    let secret = StaticSecret::from(*own);
    let kem = DecapsulationKey::from_seed(seed.try_into().ok()?);
    let public = PublicKey::from(&secret);
    let mut state = State::new(psk, prologue, &public);
    let (e, e1, tag, end) = parts(first)?;
    e.copy_from_slice(public.as_bytes());
    e1.copy_from_slice(&kem.encapsulation_key().to_bytes());
    state.seal(e1, tag)?;
    state.seal(&mut [], end)?;
    Some(Begun { state, secret, kem })
}

impl Begun {
    /// `answer` is decrypted in place.
    pub fn finish(mut self, answer: &mut [u8; ANSWER]) -> Option<Keys> {
        let (e, sealed, tag, end) = parts(answer)?;
        let public = PublicKey::from(*e);
        self.state.public(&public);
        self.state.agree(&self.secret, &public)?;
        self.state.open(sealed, tag)?;
        // A secret that was sealed wrongly gives another one, and the next tag
        // shows it.
        let shared = Zeroizing::new(<[u8; 32]>::from(self.kem.decapsulate((&*sealed).try_into().ok()?)));
        self.state.mix_key(&*shared);
        self.state.open(&mut [], end)?;
        Some(self.state.split(true))
    }
}

/// The device's side between the two messages.
pub struct Heard {
    state: State,
    theirs: PublicKey,
}

/// Decrypts the first message in place; [`public`] then finds the key in it.
/// `None` if the other side does not know this key: `first` is good for nothing
/// then. An old first message sent again passes too; only the first message
/// after the answer shows that there is somebody with the key.
pub fn hear(psk: &Key, prologue: &[u8], first: &mut [u8; HELLO]) -> Option<Heard> {
    let (e, e1, tag, end) = parts(first)?;
    let theirs = PublicKey::from(*e);
    let mut state = State::new(psk, prologue, &theirs);
    state.open(e1, tag)?;
    state.open(&mut [], end)?;
    Some(Heard { state, theirs })
}

/// ML-KEM's public key in a message that [`hear`] has decrypted.
pub fn public(first: &[u8; HELLO]) -> Option<&[u8; PUBLIC]> {
    first[32..].first_chunk()
}

/// Where in the answer the sealed secret belongs, before [`Heard::answer`].
pub fn sealed(answer: &mut [u8; ANSWER]) -> Option<&mut [u8; SEALED]> {
    answer[32..].first_chunk_mut()
}

impl Heard {
    /// Completes the answer, in which the sealed secret lies already; `shared`
    /// is that secret.
    pub fn answer(mut self, random: &[u8; 32], shared: &Key, answer: &mut [u8; ANSWER]) -> Option<Keys> {
        let (e, sealed, tag, end) = parts(answer)?;
        let secret = StaticSecret::from(*random);
        let public = PublicKey::from(&secret);
        e.copy_from_slice(public.as_bytes());
        self.state.public(&public);
        self.state.agree(&secret, &self.theirs)?;
        self.state.seal(sealed, tag)?;
        self.state.mix_key(&**shared);
        self.state.seal(&mut [], end)?;
        Some(self.state.split(false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kem::encapsulate;
    use snow::params::{CipherChoice, DHChoice, HashChoice, KemChoice, NoiseParams};
    use snow::resolvers::{BoxedCryptoResolver, CryptoResolver, DefaultResolver};
    use snow::types;

    const PROLOGUE: &[u8] = b"test";

    /// What snow is made of, and ML-KEM-768 in place of Kyber1024, the only one
    /// that it knows by name. So the handshake is theirs, and only the
    /// mathematics the same as ours; NIST's tests are for that.
    struct With768;

    impl CryptoResolver for With768 {
        fn resolve_rng(&self) -> Option<Box<dyn types::Random>> {
            DefaultResolver.resolve_rng()
        }

        fn resolve_dh(&self, choice: &DHChoice) -> Option<Box<dyn types::Dh>> {
            DefaultResolver.resolve_dh(choice)
        }

        fn resolve_hash(&self, choice: &HashChoice) -> Option<Box<dyn types::Hash>> {
            DefaultResolver.resolve_hash(choice)
        }

        fn resolve_cipher(&self, choice: &CipherChoice) -> Option<Box<dyn types::Cipher>> {
            DefaultResolver.resolve_cipher(choice)
        }

        fn resolve_kem(&self, _: &KemChoice) -> Option<Box<dyn types::Kem>> {
            Some(Box::new(Kem768 { key: DecapsulationKey::from_seed([0; 64].into()), public: [0; PUBLIC] }))
        }
    }

    struct Kem768 {
        key: DecapsulationKey<MlKem768>,
        public: [u8; PUBLIC],
    }

    impl types::Kem for Kem768 {
        fn name(&self) -> &'static str {
            "MLKEM768"
        }

        fn pub_len(&self) -> usize {
            PUBLIC
        }

        fn ciphertext_len(&self) -> usize {
            SEALED
        }

        fn shared_secret_len(&self) -> usize {
            32
        }

        fn generate(&mut self, rng: &mut dyn types::Random) {
            let mut seed = [0; 64];
            rng.try_fill_bytes(&mut seed).unwrap();
            self.key = DecapsulationKey::from_seed(seed.into());
            self.public = self.key.encapsulation_key().to_bytes().into();
        }

        fn pubkey(&self) -> &[u8] {
            &self.public
        }

        fn encapsulate(
            &self,
            public: &[u8],
            shared: &mut [u8],
            text: &mut [u8],
        ) -> Result<(usize, usize), snow::Error> {
            let made = encapsulate(public.try_into().unwrap(), &[77; 32], text.try_into().unwrap()).unwrap();
            shared.copy_from_slice(&*made);
            Ok((32, SEALED))
        }

        fn decapsulate(&self, text: &[u8], shared: &mut [u8]) -> Result<usize, snow::Error> {
            shared.copy_from_slice(&self.key.decapsulate(text.try_into().unwrap()));
            Ok(32)
        }
    }

    fn theirs(psk: &[u8; 32]) -> snow::Builder<'_> {
        let mut p: NoiseParams = "Noise_NNpsk0+hfs_25519+Kyber1024_ChaChaPoly_SHA256".parse().unwrap();
        // The name is hashed as it is.
        p.name = String::from_utf8(NAME.to_vec()).unwrap();
        let with: BoxedCryptoResolver = Box::new(With768);
        snow::Builder::with_resolver(p, with).prologue(PROLOGUE).unwrap().psk(0, psk).unwrap()
    }

    /// Texts both ways, ours on one side and snow on the other.
    fn talk(keys: &mut Keys, snow: &mut snow::TransportState) {
        for i in 0..5u8 {
            let (mut text, mut out) = (vec![i; 100 * usize::from(i)], [0; 1000]);
            let tag = keys.send.seal(&[], &mut text).unwrap();
            text.extend(tag);
            let n = snow.read_message(&text, &mut out).unwrap();
            assert_eq!(out[..n], vec![i; 100 * usize::from(i)]);
            let n = snow.write_message(b"back", &mut out).unwrap();
            let (text, tag) = out[..n].split_last_chunk_mut::<TAG>().unwrap();
            keys.receive.open(&[], text, tag).unwrap();
            assert_eq!(text, b"back");
        }
    }

    fn first(psk: &Key, prologue: &[u8]) -> (Begun, [u8; HELLO]) {
        let mut m = [0; HELLO];
        (begin(psk, prologue, &[3; RANDOM], &mut m).unwrap(), m)
    }

    /// All that the device does.
    fn answer(psk: &Key, prologue: &[u8], first: &[u8; HELLO]) -> Option<([u8; ANSWER], Keys)> {
        let (mut first, mut out) = (*first, [0; ANSWER]);
        let heard = hear(psk, prologue, &mut first)?;
        let shared = encapsulate(public(&first)?, &[5; 32], sealed(&mut out)?)?;
        let keys = heard.answer(&[4; 32], &shared, &mut out)?;
        Some((out, keys))
    }

    #[test]
    fn agrees_with_snow() {
        let psk = Zeroizing::new([42; 32]);
        let mut empty = [0; 0];
        // We begin.
        let mut s = theirs(&psk).build_responder().unwrap();
        let (begun, m) = first(&psk, PROLOGUE);
        assert_eq!(s.read_message(&m, &mut empty).unwrap(), 0);
        let mut m = [0; ANSWER];
        assert_eq!(s.write_message(&[], &mut m).unwrap(), ANSWER);
        let mut keys = begun.finish(&mut m).unwrap();
        talk(&mut keys, &mut s.into_transport_mode().unwrap());
        // They begin.
        let mut s = theirs(&psk).build_initiator().unwrap();
        let mut m = [0; HELLO];
        assert_eq!(s.write_message(&[], &mut m).unwrap(), HELLO);
        let (back, mut keys) = answer(&psk, PROLOGUE, &m).unwrap();
        assert_eq!(s.read_message(&back, &mut empty).unwrap(), 0);
        talk(&mut keys, &mut s.into_transport_mode().unwrap());
    }

    #[test]
    fn nothing_changed_opens() {
        let (psk, other) = (Zeroizing::new([1; 32]), Zeroizing::new([2; 32]));
        let (_, m) = first(&psk, PROLOGUE);
        assert!(answer(&other, PROLOGUE, &m).is_none());
        assert!(answer(&psk, b"other", &m).is_none());
        let (back, mut theirs) = answer(&psk, PROLOGUE, &m).unwrap();
        // The highest bit of a public key does not count, but it is hashed.
        for i in 0..HELLO * 8 {
            let mut m = m;
            m[i / 8] ^= 1 << (i % 8);
            assert!(hear(&psk, PROLOGUE, &mut m).is_none(), "{i}");
        }
        for i in (0..ANSWER * 8).filter(|i| i / 8 < 40 || i / 8 >= ANSWER - 40 || i % 13 == 0) {
            let mut back = back;
            back[i / 8] ^= 1 << (i % 8);
            assert!(first(&psk, PROLOGUE).0.finish(&mut back).is_none(), "{i}");
        }
        let mut ours = first(&psk, PROLOGUE).0.finish(&mut back.clone()).unwrap();
        assert_eq!(ours.lasting, theirs.lasting);
        let mut a = *b"one";
        let mut b = *b"two";
        let (ta, tb) = (theirs.send.seal(b"x", &mut a).unwrap(), theirs.send.seal(b"x", &mut b).unwrap());
        // In another order, with other surroundings, twice.
        let recv = &mut ours.receive;
        assert!(recv.open(b"x", &mut b.clone(), &tb).is_none());
        recv.count = 0;
        assert!(recv.open(b"y", &mut a.clone(), &ta).is_none());
        recv.count = 0;
        assert!(recv.open(b"x", &mut a.clone(), &ta).is_some());
        assert!(recv.open(b"x", &mut a, &ta).is_none());
    }

    /// Every one of the three secrets counts, by itself, for the keys of the
    /// session and for the lasting one. That is what this handshake is for: who
    /// has broken two of them has nothing.
    #[test]
    fn each_secret_counts() {
        let run = |psk: u8, x: u8, kem: u8| {
            let (theirs, mut state) = (
                PublicKey::from(&StaticSecret::from([9; 32])),
                State::new(&Zeroizing::new([psk; 32]), PROLOGUE, &PublicKey::from([9; 32])),
            );
            state.agree(&StaticSecret::from([x; 32]), &theirs).unwrap();
            state.mix_key(&[kem; 32]);
            // The same messages, as far as anybody sees.
            state.hash = [0; 32];
            let mut keys = state.split(true);
            (keys.lasting.to_vec(), keys.send.seal(&[], &mut []), keys.receive.seal(&[], &mut []))
        };
        let good = run(1, 1, 1);
        assert_eq!(run(1, 1, 1), good);
        for (a, b, c) in [(2, 1, 1), (1, 2, 1), (1, 1, 2)] {
            let other = run(a, b, c);
            assert!(other.0 != good.0 && other.1 != good.1 && other.2 != good.2, "{a} {b} {c}");
        }
        assert!(good.1 != good.2);
    }

    /// Public keys that make every shared secret zero.
    #[test]
    fn weak_keys() {
        let psk = Zeroizing::new([1; 32]);
        for weak in [[0; 32], core::array::from_fn(|i| u8::from(i == 0))] {
            let mut m = first(&psk, PROLOGUE).1;
            hear(&psk, PROLOGUE, &mut m).unwrap();
            let (e, e1, tag, end) = parts(&mut m).unwrap();
            *e = weak;
            let mut s = State::new(&psk, PROLOGUE, &PublicKey::from(weak));
            s.seal(e1, tag).unwrap();
            s.seal(&mut [], end).unwrap();
            assert!(hear(&psk, PROLOGUE, &mut m.clone()).is_some());
            assert!(answer(&psk, PROLOGUE, &m).is_none());
        }
    }
}

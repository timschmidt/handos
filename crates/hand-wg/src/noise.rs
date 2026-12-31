//! The handshake: section 5.4 of the paper, both sides of it. Nothing here knows
//! the time or keeps a session.

use blake2::digest::{FixedOutput, KeyInit, Update, consts::U16};
use blake2::{Blake2s256, Blake2sMac, Digest};
use chacha20poly1305::aead::{AeadInOut, inout::InOutBuf};
use chacha20poly1305::{ChaCha20Poly1305, XChaCha20Poly1305};
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

pub const INITIATION: usize = 148;
pub const RESPONSE: usize = 92;
pub const COOKIE: usize = 64;
/// Before the packet in a message with data, and the tag behind it.
pub const HEAD: usize = 16;
pub const TAG: usize = 16;

pub const STAMP: usize = 12;
pub type Key = [u8; 32];

const CONSTRUCTION: &[u8] = b"Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s";
const IDENTIFIER: &[u8] = b"WireGuard v1 zx2c4 Jason@zx2c4.com";

fn hash(parts: [&[u8]; 2]) -> Key {
    let mut h = Blake2s256::new();
    parts.iter().for_each(|p| Digest::update(&mut h, p));
    h.finalize().into()
}

/// BLAKE2s with a key, 16 bytes of it.
pub fn mac(key: &[u8], parts: [&[u8]; 2]) -> [u8; 16] {
    // The keys are 32 or 16 bytes long, and up to 32 is allowed.
    let Ok(mut m) = Blake2sMac::<U16>::new_from_slice(key) else { return [0; 16] };
    parts.iter().for_each(|p| Update::update(&mut m, p));
    m.finalize_fixed().into()
}

/// HMAC, for a key of 32 bytes.
fn hmac(key: &Key, parts: [&[u8]; 2]) -> Key {
    let mut pad = Zeroizing::new([0x36; 64]);
    pad.iter_mut().zip(key).for_each(|(p, k)| *p ^= k);
    let mut inner = Blake2s256::new();
    Digest::update(&mut inner, *pad);
    parts.iter().for_each(|p| Digest::update(&mut inner, p));
    let inner: Key = inner.finalize().into();
    pad.iter_mut().for_each(|p| *p ^= 0x36 ^ 0x5c);
    hash([&*pad, &inner])
}

/// The paper's `Kdf` with up to three results.
fn kdf<const N: usize>(key: &Key, input: &[u8]) -> Zeroizing<[Key; N]> {
    let secret = Zeroizing::new(hmac(key, [input, &[]]));
    let mut out = Zeroizing::new([[0; 32]; N]);
    let mut last = Zeroizing::new([0; 32]);
    for (i, o) in out.iter_mut().enumerate() {
        // The first has nothing before it.
        let before: &[u8] = if i == 0 { &[] } else { &*last };
        *o = hmac(&secret, [before, &[i as u8 + 1]]);
        *last = *o;
    }
    out
}

fn nonce(counter: u64) -> [u8; 12] {
    let mut n = [0; 12];
    n[4..].copy_from_slice(&counter.to_le_bytes());
    n
}

/// Seals `text`, of which the last [`TAG`] bytes are room for the tag.
pub fn seal(key: &Key, counter: u64, text: &mut [u8], also: &[u8]) {
    let Some((plain, tag)) = text.split_last_chunk_mut::<TAG>() else { return };
    let cipher = ChaCha20Poly1305::new(key.into());
    // It fails above 256 GB.
    if let Ok(t) = cipher.encrypt_inout_detached(&nonce(counter).into(), also, InOutBuf::from(plain)) {
        *tag = t.into();
    }
}

/// Opens it in place; the last [`TAG`] bytes are no text. If it is wrong,
/// nothing of `text` may be used.
#[must_use]
pub fn open(key: &Key, counter: u64, text: &mut [u8], also: &[u8]) -> bool {
    let Some((sealed, tag)) = text.split_last_chunk_mut::<TAG>() else { return false };
    let cipher = ChaCha20Poly1305::new(key.into());
    cipher.decrypt_inout_detached(&nonce(counter).into(), also, InOutBuf::from(sealed), &(*tag).into()).is_ok()
}

/// The public key that belongs to a secret one.
#[must_use]
pub fn public_key(private: &Key) -> Key {
    PublicKey::from(&StaticSecret::from(*private)).to_bytes()
}

/// `None` if the other key is one of those with which every secret gives the
/// same.
fn agree(private: &Key, public: &Key) -> Option<Zeroizing<Key>> {
    let shared = StaticSecret::from(*private).diffie_hellman(&PublicKey::from(*public));
    shared.was_contributory().then(|| Zeroizing::new(shared.to_bytes()))
}

/// Who both sides are. What never changes is reckoned once.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Pair {
    private: Key,
    public: Key,
    theirs: Key,
    shared: Key,
    /// Both static keys agreed on.
    both: Key,
    /// For `mac1` of what we send, and of what we get.
    mac_out: Key,
    mac_in: Key,
    cookie_out: Key,
    cookie_in: Key,
}

/// Two keys for data.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Keys {
    pub send: Key,
    pub receive: Key,
}

/// Chaining key and hash, between two messages.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct Chain {
    key: Key,
    hash: Key,
}

impl Chain {
    fn new(responder: &Key) -> Self {
        let key = hash([CONSTRUCTION, &[]]);
        Self { key, hash: hash([&hash([&key, IDENTIFIER]), responder]) }
    }

    fn mix_hash(&mut self, what: &[u8]) {
        self.hash = hash([&self.hash, what]);
    }

    fn mix_key(&mut self, what: &[u8]) {
        self.key = kdf::<1>(&self.key, what)[0];
    }

    fn mix_key_and_get(&mut self, what: &[u8]) -> Zeroizing<Key> {
        let k = kdf::<2>(&self.key, what);
        self.key = k[0];
        Zeroizing::new(k[1])
    }

    fn seal(&mut self, key: &Key, text: &mut [u8]) {
        seal(key, 0, text, &self.hash);
        self.mix_hash(text);
    }

    fn open(&mut self, key: &Key, text: &mut [u8]) -> bool {
        let sealed = hash([&self.hash, text]);
        let good = open(key, 0, text, &self.hash);
        self.hash = sealed;
        good
    }

    /// The end of both sides, from the preshared key on.
    fn finish(&mut self, shared: &Key) -> Zeroizing<Key> {
        let k = kdf::<3>(&self.key, shared);
        self.key = k[0];
        self.mix_hash(&k[1]);
        Zeroizing::new(k[2])
    }

    fn keys(&self) -> Zeroizing<[Key; 2]> {
        kdf::<2>(&self.key, &[])
    }
}

/// What the side that began remembers until it is answered.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Begun {
    chain: Chain,
    ephemeral: Key,
}

/// What an initiation says, once it is known to come from the other side.
pub struct Asked {
    chain: Chain,
    ephemeral: Key,
    pub sender: u32,
    pub stamp: [u8; STAMP],
}

fn word(b: &[u8], at: usize) -> u32 {
    b.get(at..).and_then(|b| b.first_chunk()).map_or(0, |b| u32::from_le_bytes(*b))
}

impl Pair {
    /// `None` if the other side's key is no key.
    pub fn new(private: &Key, theirs: &Key, shared: &Key) -> Option<Self> {
        let public = public_key(private);
        let label = |label: &[u8], key: &Key| hash([label, key]);
        Some(Self {
            private: *private,
            public,
            theirs: *theirs,
            shared: *shared,
            both: *agree(private, theirs)?,
            mac_out: label(b"mac1----", theirs),
            mac_in: label(b"mac1----", &public),
            cookie_out: label(b"cookie--", theirs),
            cookie_in: label(b"cookie--", &public),
        })
    }

    pub fn begin(&self, ephemeral: &Key, sender: u32, stamp: &[u8; STAMP], m: &mut [u8; INITIATION]) -> Option<Begun> {
        *m = [0; INITIATION];
        let mut chain = Chain::new(&self.theirs);
        m[0] = 1;
        m[4..8].copy_from_slice(&sender.to_le_bytes());
        let public = public_key(ephemeral);
        m[8..40].copy_from_slice(&public);
        chain.mix_key(&public);
        chain.mix_hash(&public);
        let key = chain.mix_key_and_get(&*agree(ephemeral, &self.theirs)?);
        m[40..72].copy_from_slice(&self.public);
        chain.seal(&key, &mut m[40..88]);
        let key = chain.mix_key_and_get(&self.both);
        m[88..100].copy_from_slice(stamp);
        chain.seal(&key, &mut m[88..116]);
        Some(Begun { chain, ephemeral: *ephemeral })
    }

    /// The other side of [`Pair::begin`]. `None` for anybody else's. `m` is
    /// spoilt.
    pub fn asked(&self, m: &mut [u8; INITIATION]) -> Option<Asked> {
        let mut chain = Chain::new(&self.public);
        let sender = word(m, 4);
        let ephemeral: Key = *m[8..].first_chunk()?;
        chain.mix_key(&ephemeral);
        chain.mix_hash(&ephemeral);
        let key = chain.mix_key_and_get(&*agree(&self.private, &ephemeral)?);
        if !chain.open(&key, &mut m[40..88]) || m[40..72] != self.theirs {
            return None;
        }
        let key = chain.mix_key_and_get(&self.both);
        if !chain.open(&key, &mut m[88..116]) {
            return None;
        }
        Some(Asked { chain, ephemeral, sender, stamp: *m[88..].first_chunk()? })
    }

    pub fn answer(&self, asked: &Asked, ephemeral: &Key, sender: u32, m: &mut [u8; RESPONSE]) -> Option<Keys> {
        *m = [0; RESPONSE];
        let mut chain = asked.chain.clone();
        m[0] = 2;
        m[4..8].copy_from_slice(&sender.to_le_bytes());
        m[8..12].copy_from_slice(&asked.sender.to_le_bytes());
        let public = public_key(ephemeral);
        m[12..44].copy_from_slice(&public);
        chain.mix_key(&public);
        chain.mix_hash(&public);
        chain.mix_key(&*agree(ephemeral, &asked.ephemeral)?);
        chain.mix_key(&*agree(ephemeral, &self.theirs)?);
        let key = chain.finish(&self.shared);
        chain.seal(&key, &mut m[44..60]);
        let [receive, send] = *chain.keys();
        Some(Keys { send, receive })
    }

    /// The other side of [`Pair::answer`], with its number for us.
    pub fn answered(&self, begun: &Begun, m: &mut [u8; RESPONSE]) -> Option<(Keys, u32)> {
        let mut chain = begun.chain.clone();
        let public: Key = *m[12..].first_chunk()?;
        chain.mix_key(&public);
        chain.mix_hash(&public);
        chain.mix_key(&*agree(&begun.ephemeral, &public)?);
        chain.mix_key(&*agree(&self.private, &public)?);
        let key = chain.finish(&self.shared);
        if !chain.open(&key, &mut m[44..60]) {
            return None;
        }
        let [send, receive] = *chain.keys();
        Some((Keys { send, receive }, word(m, 4)))
    }

    /// Puts both seals at the end of a message of the handshake.
    pub fn stamp_macs(&self, m: &mut [u8], cookie: Option<&[u8; 16]>) -> [u8; 16] {
        let Some((body, macs)) = m.split_last_chunk_mut::<32>() else { return [0; 16] };
        let first = mac(&self.mac_out, [body, &[]]);
        macs[..16].copy_from_slice(&first);
        let second = cookie.map_or([0; 16], |c| mac(c, [body, &first]));
        macs[16..].copy_from_slice(&second);
        first
    }

    /// Whoever sent this knows at least our public key.
    #[must_use]
    pub fn is_for_us(&self, m: &[u8]) -> bool {
        let Some((body, macs)) = m.split_last_chunk::<32>() else { return false };
        equal(&mac(&self.mac_in, [body, &[]]), &macs[..16])
    }

    /// Whoever sent this has got our cookie at the address that it was made for.
    #[must_use]
    pub fn has_cookie(m: &[u8], cookie: &[u8; 16]) -> bool {
        let Some((body, second)) = m.split_last_chunk::<16>() else { return false };
        equal(&mac(cookie, [body, &[]]), second)
    }

    /// Tells the sender of `m` a cookie, instead of an answer.
    pub fn give_cookie(&self, m: &[u8], cookie: &[u8; 16], nonce: &[u8; 24], out: &mut [u8; COOKIE]) {
        let Some((_, macs)) = m.split_last_chunk::<32>() else { return };
        *out = [0; COOKIE];
        out[0] = 3;
        out[4..8].copy_from_slice(&m[4..8]);
        out[8..32].copy_from_slice(nonce);
        out[32..48].copy_from_slice(cookie);
        let cipher = XChaCha20Poly1305::new((&self.cookie_in).into());
        let text = InOutBuf::from(&mut out[32..48]);
        if let Ok(tag) = cipher.encrypt_inout_detached(nonce.into(), &macs[..16], text) {
            out[48..].copy_from_slice(&tag);
        }
    }

    /// Reads a cookie. `first` is the first seal of what we had sent.
    pub fn take_cookie(&self, m: &mut [u8; COOKIE], first: &[u8; 16]) -> Option<[u8; 16]> {
        let nonce: [u8; 24] = *m[8..].first_chunk()?;
        let tag: [u8; TAG] = *m[48..].first_chunk()?;
        let cipher = XChaCha20Poly1305::new((&self.cookie_out).into());
        let text = InOutBuf::from(&mut m[32..48]);
        cipher.decrypt_inout_detached(&nonce.into(), first, text, &tag.into()).ok()?;
        m[32..].first_chunk().copied()
    }
}

/// Without telling by the time it takes where the first difference is.
fn equal(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && core::hint::black_box(a.iter().zip(b).fold(0, |d, (a, b)| d | (a ^ b))) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> std::string::String {
        b.iter().map(|b| std::format!("{b:02x}")).collect()
    }

    /// RFC 7693, appendix B, and the first keyed vector of its authors.
    #[test]
    fn known_hashes() {
        assert_eq!(hex(&hash([b"a", b"bc"])), "508c5e8c327c14e2e1a72ba34eeb452f37458b209ed63a294d999b4c86675982");
    }

    /// The two starting values that every implementation has as constants.
    #[test]
    fn known_beginning() {
        let c = Chain::new(&[0; 32]);
        assert_eq!(hex(&c.key), "60e26daef327efc02ec335e2a025d2d016eb4206f87277f52d38d1988b78cd36");
        assert_eq!(
            hex(&hash([&c.key, IDENTIFIER])),
            "2211b361081ac566691243db458ad5322d9c6c662293e8b70ee19c65ba079ef3"
        );
    }

    #[test]
    fn both_sides_agree() {
        for shared in [[0; 32], [9; 32]] {
            let (a, b) = ([1; 32], [2; 32]);
            let us = Pair::new(&a, &public_key(&b), &shared).unwrap();
            let them = Pair::new(&b, &public_key(&a), &shared).unwrap();
            let (mut first, mut second) = ([0; INITIATION], [0; RESPONSE]);
            let begun = us.begin(&[3; 32], 77, &[5; STAMP], &mut first).unwrap();
            us.stamp_macs(&mut first, None);
            assert!(them.is_for_us(&first) && !us.is_for_us(&first));
            let asked = them.asked(&mut first).unwrap();
            assert_eq!((asked.sender, asked.stamp), (77, [5; STAMP]));
            let theirs = them.answer(&asked, &[4; 32], 88, &mut second).unwrap();
            let (ours, sender) = us.answered(&begun, &mut second).unwrap();
            assert_eq!((ours.send, ours.receive, sender), (theirs.receive, theirs.send, 88));
        }
    }

    /// Another preshared key on one side, and the answer is not taken.
    #[test]
    fn the_preshared_key_counts() {
        let (a, b) = ([1; 32], [2; 32]);
        let us = Pair::new(&a, &public_key(&b), &[7; 32]).unwrap();
        let them = Pair::new(&b, &public_key(&a), &[8; 32]).unwrap();
        let (mut first, mut second) = ([0; INITIATION], [0; RESPONSE]);
        let begun = us.begin(&[3; 32], 77, &[5; STAMP], &mut first).unwrap();
        let asked = them.asked(&mut first).unwrap();
        them.answer(&asked, &[4; 32], 88, &mut second).unwrap();
        assert!(us.answered(&begun, &mut second).is_none());
    }

    #[test]
    fn a_key_that_gives_everybody_the_same_is_none() {
        assert!(Pair::new(&[1; 32], &[0; 32], &[0; 32]).is_none());
    }

    #[test]
    fn a_cookie_goes_to_whom_it_was_made_for() {
        let (a, b) = ([1; 32], [2; 32]);
        let us = Pair::new(&a, &public_key(&b), &[0; 32]).unwrap();
        let them = Pair::new(&b, &public_key(&a), &[0; 32]).unwrap();
        let (mut m, mut c) = ([0; INITIATION], [0; COOKIE]);
        us.begin(&[3; 32], 77, &[5; STAMP], &mut m).unwrap();
        let first = us.stamp_macs(&mut m, None);
        them.give_cookie(&m, &[6; 16], &[7; 24], &mut c);
        assert_eq!(us.take_cookie(&mut c.clone(), &[0; 16]), None);
        assert_eq!(us.take_cookie(&mut c, &first), Some([6; 16]));
        us.stamp_macs(&mut m, Some(&[6; 16]));
        assert!(them.is_for_us(&m) && Pair::has_cookie(&m, &[6; 16]) && !Pair::has_cookie(&m, &[7; 16]));
    }
}

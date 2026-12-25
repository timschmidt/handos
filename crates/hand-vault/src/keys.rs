//! The keys in memory, and sealing with them.
//!
//! One random master key exists only while a lock is being opened. From it
//! follows one pair of keys per purpose (HKDF-SHA256, RFC 5869), and only
//! those stay. None of them leads to another or back to the master key.
//!
//! **Nonces.** Data is sealed with XChaCha20-Poly1305. The same nonce under
//! the same key for two different messages would reveal both, so the nonce is
//! not left to chance or to a counter: it is the first 24 bytes of
//! HMAC-SHA256, under a key of its own, over 24 random bytes, the context and
//! the message. Two different messages therefore get different nonces even if
//! the random generator is broken and repeats itself; it would take two
//! inputs with the same 192 bits of HMAC, for which one has to seal about
//! 2^96 messages. If message, context and random bytes are all the same, the
//! sealed bytes are the same too, and reveal only that. A counter would be
//! worse: restoring a backup of the flash turns it back.

use crate::secret::{SHALLOW, Secret, scrub};
use crate::{Error, Random};
use chacha20poly1305::aead::AeadInOut;
use chacha20poly1305::{Tag, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

const NONCE: usize = 24;
const TAG: usize = 16;
/// First byte of everything sealed.
const VERSION: u8 = 1;
/// Where the message begins in sealed data.
pub(crate) const START: usize = 1 + NONCE;
/// How much longer sealed data is.
pub const OVERHEAD: usize = START + TAG;

/// What a key is for. The stores of `hand-pim` have theirs too, and seal by
/// themselves: [`Keys::records`] and [`Keys::messages`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Purpose {
    /// Vault entries other than SSH keys.
    Vault = 2,
    Ssh = 3,
    /// The device's mesh identities and channel keys.
    Mesh = 4,
    Wifi = 5,
}

const RECORDS: usize = 0;
const MESSAGES: usize = 5;
const COUNT: usize = 6;
/// These are wiped by [`Keys::lock`], those behind them are not.
const OWNER: usize = 3;
const INFO: [&[u8]; COUNT] = [
    b"HandOS 1 private records",
    b"HandOS 1 vault",
    b"HandOS 1 SSH",
    b"HandOS 1 mesh",
    b"HandOS 1 Wi-Fi",
    b"HandOS 1 messages",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Since the start nobody has unlocked: nothing is readable.
    Empty,
    /// Locked. The keys for mesh, Wi-Fi and messages are here, so that messages
    /// go on arriving.
    Locked,
    Open,
}

/// All keys. Give it one fixed place in internal memory.
pub struct Keys {
    pairs: [Secret<64>; COUNT],
    state: State,
    used: u64,
}

impl Default for Keys {
    fn default() -> Self {
        Self::new()
    }
}

impl Keys {
    pub const fn new() -> Self {
        Keys { pairs: [const { Secret::new() }; COUNT], state: State::Empty, used: 0 }
    }

    pub(crate) fn fill(&mut self, master: &Secret<32>, now: u64) -> Result<(), Error> {
        let done = expand(master, &mut self.pairs);
        scrub::<SHALLOW>();
        done?;
        (self.state, self.used) = (State::Open, now);
        Ok(())
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// The key for `hand-pim`'s private records.
    pub fn records(&self) -> Result<&[u8; 32], Error> {
        match self.state {
            State::Open => self.pairs[RECORDS].0.first_chunk().ok_or(Error::Locked),
            _ => Err(Error::Locked),
        }
    }

    /// The key for `hand-pim`'s message log. It is there while locked too, so
    /// that messages can be stored, but not before the first unlocking.
    /// Everything in that log is then readable to whoever reads this memory.
    pub fn messages(&self) -> Result<&[u8; 32], Error> {
        match self.state {
            State::Empty => Err(Error::Locked),
            State::Locked | State::Open => self.pairs[MESSAGES].0.first_chunk().ok_or(Error::Locked),
        }
    }

    pub fn sealer(&self, purpose: Purpose) -> Result<Sealer<'_>, Error> {
        let i = purpose as usize - 1;
        let there = match self.state {
            State::Empty => false,
            State::Locked => i >= OWNER,
            State::Open => true,
        };
        self.pairs.get(i).filter(|_| there).map(Sealer).ok_or(Error::Locked)
    }

    /// Wipe everything that is the owner's alone. Call `hand-pim`'s `lock`
    /// too, and drop open entries and lists.
    pub fn lock(&mut self) {
        self.pairs[..OWNER].iter_mut().for_each(Secret::wipe);
        if self.state == State::Open {
            self.state = State::Locked;
        }
    }

    /// Wipe everything, before switching off or by the owner's choice.
    pub fn forget(&mut self) {
        self.pairs.iter_mut().for_each(Secret::wipe);
        self.state = State::Empty;
    }

    /// The owner did something. `now` is milliseconds since the start.
    pub fn touch(&mut self, now: u64) {
        self.used = self.used.max(now);
    }

    /// Locks after `limit` milliseconds without [`Keys::touch`], and says
    /// whether it did. A clock that went backwards locks at once.
    pub fn tick(&mut self, now: u64, limit: u64) -> bool {
        let due = self.state == State::Open && now.checked_sub(self.used).is_none_or(|idle| idle >= limit);
        if due {
            self.lock();
        }
        due
    }
}

#[inline(never)]
fn expand(master: &Secret<32>, pairs: &mut [Secret<64>; COUNT]) -> Result<(), Error> {
    let h = Hkdf::<Sha256>::from_prk(&master.0).map_err(|_| Error::Malformed)?;
    for (pair, info) in pairs.iter_mut().zip(INFO) {
        h.expand(info, &mut pair.0).map_err(|_| Error::Malformed)?;
    }
    Ok(())
}

/// What the message belongs to, so that sealed data cannot be moved to
/// another place unseen: the hash of all parts, each with its length.
fn bind(context: &[&[u8]]) -> [u8; 32] {
    let mut h = Sha256::new();
    for part in [&b"HandOS sealed 1"[..]].iter().chain(context) {
        h.update((part.len() as u32).to_le_bytes());
        h.update(part);
    }
    h.finalize().into()
}

/// Seals and opens with the keys of one purpose.
pub struct Sealer<'k>(&'k Secret<64>);

impl<'k> Sealer<'k> {
    pub(crate) fn from_pair(pair: &'k Secret<64>) -> Self {
        Sealer(pair)
    }

    fn halves(&self) -> Result<(&[u8; 32], &[u8; 32]), Error> {
        let (a, b) = self.0.0.split_first_chunk().ok_or(Error::Malformed)?;
        Ok((a, b.first_chunk().ok_or(Error::Malformed)?))
    }

    /// Writes [`OVERHEAD`] bytes more than `plain` has and returns them. The
    /// same `context` is needed to open.
    pub fn seal<'b>(
        &self,
        context: &[&[u8]],
        plain: &[u8],
        out: &'b mut [u8],
        random: &mut impl Random,
    ) -> Result<&'b mut [u8], Error> {
        let out = out.get_mut(..plain.len() + OVERHEAD).ok_or(Error::NoSpace)?;
        let mut salt = [0; NONCE];
        random.fill(&mut salt)?;
        let done = self.seal_with(&salt, &bind(context), plain, out);
        scrub::<SHALLOW>();
        done?;
        Ok(out)
    }

    #[inline(never)]
    fn seal_with(&self, salt: &[u8; NONCE], bound: &[u8; 32], plain: &[u8], out: &mut [u8]) -> Result<(), Error> {
        let (cipher_key, nonce_key) = self.halves()?;
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(nonce_key).map_err(|_| Error::Malformed)?;
        mac.update(salt);
        mac.update(bound);
        mac.update(plain);
        let hash: [u8; 32] = mac.finalize().into_bytes().into();
        let nonce: &[u8; NONCE] = hash.first_chunk().ok_or(Error::Malformed)?;

        let (version, rest) = out.split_first_mut().ok_or(Error::NoSpace)?;
        let (nonce_out, rest) = rest.split_first_chunk_mut::<NONCE>().ok_or(Error::NoSpace)?;
        let (body, tag_out) = rest.split_last_chunk_mut::<TAG>().ok_or(Error::NoSpace)?;
        (*version, *nonce_out) = (VERSION, *nonce);
        body.copy_from_slice(plain);
        let cipher = XChaCha20Poly1305::new(cipher_key.into());
        let tag = cipher.encrypt_inout_detached(&XNonce::from(*nonce), bound, body.into());
        *tag_out = tag.map_err(|_| Error::NoSpace)?.into();
        Ok(())
    }

    /// Opens in place. The caller wipes the result, for example by keeping
    /// `sealed` in a buffer that is wiped when dropped.
    pub fn open<'b>(&self, context: &[&[u8]], sealed: &'b mut [u8]) -> Result<&'b mut [u8], Error> {
        let done = self.open_with(&bind(context), sealed);
        scrub::<SHALLOW>();
        done?;
        let end = sealed.len().saturating_sub(TAG);
        sealed.get_mut(START..end).ok_or(Error::Refused)
    }

    #[inline(never)]
    fn open_with(&self, bound: &[u8; 32], sealed: &mut [u8]) -> Result<(), Error> {
        let (&mut version, rest) = sealed.split_first_mut().ok_or(Error::Refused)?;
        if version != VERSION {
            return Err(Error::Malformed);
        }
        let (nonce, rest) = rest.split_first_chunk_mut::<NONCE>().ok_or(Error::Refused)?;
        let (body, tag) = rest.split_last_chunk_mut::<TAG>().ok_or(Error::Refused)?;
        let cipher = XChaCha20Poly1305::new(self.halves()?.0.into());
        // The tag is checked before anything is decrypted.
        cipher
            .decrypt_inout_detached(&XNonce::from(*nonce), bound, body.into(), &Tag::from(*tag))
            .map_err(|_| Error::Refused)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Broken, TestRandom, hex};

    fn keys() -> Keys {
        let mut k = Keys::new();
        k.fill(&Secret([7; 32]), 1000).unwrap();
        k
    }

    /// RFC 5869, test case 1, the step used here.
    #[test]
    fn rfc_5869() {
        let prk = hex("077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5");
        let mut out = [0; 42];
        Hkdf::<Sha256>::from_prk(&prk).unwrap().expand(&hex("f0f1f2f3f4f5f6f7f8f9"), &mut out).unwrap();
        let okm = "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865";
        assert_eq!(out[..], hex(okm));
    }

    /// RFC 4231, test case 2, and FIPS 180-2's "abc".
    #[test]
    fn hmac_and_hash() {
        let mut m = Hmac::<Sha256>::new_from_slice(b"Jefe").unwrap();
        m.update(b"what do ya want for nothing?");
        let mac = "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843";
        assert_eq!(m.finalize().into_bytes()[..], hex(mac));
        let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(Sha256::digest(b"abc")[..], hex(hash));
    }

    /// Appendix A.3.1 of draft-irtf-cfrg-xchacha-03, the call used here.
    #[test]
    fn xchacha() {
        let text = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let key: [u8; 32] = core::array::from_fn(|i| 0x80 + i as u8);
        let nonce: [u8; 24] = core::array::from_fn(|i| 0x40 + i as u8);
        let mut b = text.to_vec();
        let c = XChaCha20Poly1305::new(&key.into());
        let ad = hex("50515253c0c1c2c3c4c5c6c7");
        let tag = c.encrypt_inout_detached(&nonce.into(), &ad, b.as_mut_slice().into()).unwrap();
        assert_eq!(b[..16], hex("bd6d179d3e83d43b9576579493c0e939"));
        assert_eq!(tag[..], hex("c0875924c1c7987947deafd8780acf49"));
    }

    /// Made and read by other software: tests/data/make.py.
    #[test]
    fn sealed_elsewhere() {
        for line in include_str!("../tests/data/sealed.txt").lines() {
            let f: Vec<Vec<u8>> = line.split(' ').map(hex).collect();
            let pair = Secret(f[0].clone().try_into().unwrap());
            let mut b = f[4].clone();
            assert_eq!(Sealer(&pair).open(&[&f[1], &f[2]], &mut b).unwrap(), f[3], "{line}");
            // The nonce rule too, not only what a reader needs.
            let mut random = |out: &mut [u8]| out.copy_from_slice(&f[5]);
            struct Fixed<'a>(&'a mut dyn FnMut(&mut [u8]));
            impl Random for Fixed<'_> {
                fn fill(&mut self, out: &mut [u8]) -> Result<(), crate::NoRandom> {
                    (self.0)(out);
                    Ok(())
                }
            }
            let mut out = vec![0; f[4].len()];
            let s = Sealer(&pair).seal(&[&f[1], &f[2]], &f[3], &mut out, &mut Fixed(&mut random)).unwrap();
            assert_eq!(s, f[4]);
        }
    }

    #[test]
    fn any_change_is_refused() {
        let k = keys();
        let s = k.sealer(Purpose::Wifi).unwrap();
        let mut buf = [0; 100];
        let sealed = s.seal(&[b"net", b"home"], b"password", &mut buf, &mut TestRandom::new()).unwrap().to_vec();
        assert_eq!(sealed.len(), 8 + OVERHEAD);
        assert_eq!(s.open(&[b"net", b"home"], &mut sealed.clone()).unwrap(), b"password");
        for context in [&[&b"net"[..], b"work"][..], &[b"nethome"], &[b"neth", b"ome"], &[b"net", b"home", b""], &[]] {
            assert_eq!(s.open(context, &mut sealed.clone()).err(), Some(Error::Refused));
        }
        hand_testkit::adversarial::damaged(&sealed, |_, b| {
            assert!(s.open(&[b"net", b"home"], &mut b.to_vec()).is_err());
        });
        hand_testkit::adversarial::prefixes(&sealed, |b| {
            assert!(s.open(&[b"net", b"home"], &mut b.to_vec()).is_err());
        });
        let other = k.sealer(Purpose::Mesh).unwrap();
        assert_eq!(other.open(&[b"net", b"home"], &mut sealed.clone()).err(), Some(Error::Refused));
        assert_eq!(s.seal(&[], &[0; 60], &mut buf, &mut TestRandom::new()).err(), Some(Error::NoSpace));
    }

    /// With a generator that always gives the same, nonces still differ
    /// whenever message, context or key do.
    #[test]
    fn nonces_differ_with_a_broken_generator() {
        let k = keys();
        let mut seen = std::collections::HashSet::new();
        let mut count = 0;
        for purpose in [Purpose::Vault, Purpose::Ssh, Purpose::Mesh, Purpose::Wifi] {
            let s = k.sealer(purpose).unwrap();
            for context in [&b"a"[..], b"b", b""] {
                for n in 0..2000u32 {
                    let mut out = [0; 60];
                    let sealed = s.seal(&[context], &n.to_le_bytes(), &mut out, &mut Broken).unwrap();
                    seen.insert(sealed[1..25].to_vec());
                    count += 1;
                }
            }
        }
        assert_eq!(seen.len(), count);
    }

    #[test]
    fn what_stays_after_locking() {
        let mut k = Keys::new();
        let have = |k: &Keys| {
            let sealers = [Purpose::Vault, Purpose::Ssh, Purpose::Mesh, Purpose::Wifi].map(|p| k.sealer(p).is_ok());
            [&sealers[..], &[k.messages().is_ok()]].concat()
        };
        assert_eq!((k.state(), k.records(), have(&k)), (State::Empty, Err(Error::Locked), vec![false; 5]));
        k.lock();
        assert_eq!(k.state(), State::Empty);
        k.fill(&Secret([7; 32]), 0).unwrap();
        assert!(k.records().is_ok() && have(&k) == [true; 5]);
        let all: std::collections::HashSet<Vec<u8>> =
            k.pairs.iter().flat_map(|p| p.0.chunks(32)).map(<[u8]>::to_vec).collect();
        assert_eq!(all.len(), 12, "every key is different");
        k.lock();
        assert_eq!(
            (k.state(), k.records(), have(&k)),
            (State::Locked, Err(Error::Locked), vec![false, false, true, true, true])
        );
        assert!(k.pairs[..OWNER].iter().all(|p| p.0 == [0; 64]));
        k.forget();
        assert_eq!((k.state(), have(&k)), (State::Empty, vec![false; 5]));
        assert!(k.pairs.iter().all(|p| p.0 == [0; 64]));
    }

    #[test]
    fn locks_by_itself() {
        let mut k = keys();
        assert!(!k.tick(1999, 1000));
        k.touch(1999);
        assert!(!k.tick(2998, 1000) && k.tick(2999, 1000));
        assert_eq!(k.state(), State::Locked);
        assert!(!k.tick(9999, 1000), "only once");
        let mut k = keys();
        assert!(k.tick(999, 1000), "clock went backwards");
    }
}

//! Signed update files for tests, with keys that belong to nobody.
use hand_update::{HEADER_LEN, Header, Poster, PublicKey, SIGNED_LEN, Secret};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::Mutex;

/// Somebody who makes updates. Signing takes a third of a second and always gives the same, and some tests need the same
/// file thousands of times: so each start of a file is signed once.
pub struct Maker {
    pub secret: Secret,
    pub public: PublicKey,
    done: Mutex<BTreeMap<[u8; SIGNED_LEN], [u8; HEADER_LEN]>>,
}

impl Maker {
    /// Another number is somebody else.
    pub fn new(number: u8) -> Self {
        let secret = Secret::from_seed(&[number; Secret::SEED]);
        Self { public: secret.public(), secret, done: Mutex::new(BTreeMap::new()) }
    }

    /// The start of an update file.
    pub fn seal(&self, header: &Header) -> [u8; HEADER_LEN] {
        self.once(header.to_signed_bytes(), |s| self.secret.seal(s))
    }

    /// The small file that a server has beside this update file.
    pub fn poster(&self, board: u32, build: u32, version: &str, file: &[u8], notes: &str) -> Vec<u8> {
        let hash = Sha256::digest(file).into();
        let p = Poster::of(board, build, version, file.len() as u64, hash, notes).unwrap();
        [&self.once(p.to_signed_bytes(), |s| self.secret.seal_poster(s))[..], notes.as_bytes()].concat()
    }

    fn once(&self, signed: [u8; SIGNED_LEN], seal: impl Fn(&[u8; SIGNED_LEN]) -> [u8; HEADER_LEN]) -> [u8; HEADER_LEN] {
        let known = self.done.lock().unwrap().get(&signed).copied();
        known.unwrap_or_else(|| {
            let head = seal(&signed);
            self.done.lock().unwrap().insert(signed, head);
            head
        })
    }
}

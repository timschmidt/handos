//! Signed update files for tests, with keys that belong to nobody.
use hand_update::{HEADER_LEN, Header, PublicKey, SIGNED_LEN, Secret};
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
        let signed = header.to_signed_bytes();
        let known = self.done.lock().unwrap().get(&signed).copied();
        known.unwrap_or_else(|| {
            let head = self.secret.seal(&signed);
            self.done.lock().unwrap().insert(signed, head);
            head
        })
    }
}

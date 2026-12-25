//! Public keys: of hosts, and of the user.

use base64ct::{Base64, Base64Unpadded, Encoding};
use core::fmt;
use sha2::{Digest, Sha256};

pub(crate) const ED25519: &str = "ssh-ed25519";

/// Bytes of an Ed25519 public key in SSH form: name and key, each with its length.
pub(crate) const BLOB: usize = 4 + ED25519.len() + 4 + 32;

/// An Ed25519 public key. `Display` gives the text that goes into `authorized_keys`,
/// without a comment.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PublicKey(pub [u8; 32]);

impl PublicKey {
    pub(crate) fn blob(&self) -> [u8; BLOB] {
        let mut b = [0; BLOB];
        b[3] = ED25519.len() as u8;
        b[4..15].copy_from_slice(ED25519.as_bytes());
        b[18] = 32;
        b[19..].copy_from_slice(&self.0);
        b
    }

    /// The key in SSH form, if it is an Ed25519 key.
    pub(crate) fn from_blob(b: &[u8]) -> Option<Self> {
        let key = PublicKey(b.get(19..)?.try_into().ok()?);
        (key.blob() == b).then_some(key)
    }

    /// Reads a line as in a `.pub` file. The comment is ignored.
    pub fn from_openssh(line: &str) -> Option<Self> {
        let mut words = line.split_ascii_whitespace();
        if words.next()? != ED25519 {
            return None;
        }
        let mut b = [0; BLOB + 2];
        Self::from_blob(Base64::decode(words.next()?, &mut b).ok()?)
    }

    pub fn fingerprint(&self) -> Fingerprint {
        Fingerprint(Sha256::digest(self.blob()).into())
    }
}

impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut b = [0; BLOB.div_ceil(3) * 4];
        write!(f, "{ED25519} {}", Base64::encode(&self.blob(), &mut b).map_err(|_| fmt::Error)?)
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fingerprint().fmt(f)
    }
}

/// SHA-256 of a public key. `Display` prints it as OpenSSH does: `SHA256:q79w…`, 50 characters.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Fingerprint(pub [u8; 32]);

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut b = [0; 43];
        write!(f, "SHA256:{}", Base64Unpadded::encode(&self.0, &mut b).map_err(|_| fmt::Error)?)
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

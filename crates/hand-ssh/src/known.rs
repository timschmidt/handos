//! Which key belongs to which host.
//!
//! The application stores [`KnownHost`] entries, one line of text each in the
//! format of OpenSSH's `known_hosts`, and hands them all to [`check`] when it
//! connects.

use crate::public::{ED25519, Fingerprint, PublicKey};
use base64ct::{Base64, Encoding};
use core::borrow::Borrow;
use core::fmt::{self, Write};
use heapless::String;
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use sha2::{Digest, Sha256};

/// Longest host field of an entry: one name of the greatest length, or several short ones.
pub const MAX_NAME: usize = 264;

/// The key of a host, or of several.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct KnownHost {
    name: Name,
    mark: Mark,
    key: Key,
}

#[derive(Clone, PartialEq, Eq, Debug)]
#[allow(clippy::large_enum_variant)] // there is no heap to move it to
enum Name {
    /// Names and patterns, separated by commas.
    Plain(String<MAX_NAME>),
    /// HMAC-SHA1 of the name, so that the file does not tell which hosts are known.
    Hashed { salt: [u8; 20], hash: [u8; 20] },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mark {
    None,
    /// `@revoked`: this key must never be accepted.
    Revoked,
    /// `@cert-authority`: of no use here, certificates are not supported.
    Authority,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Key {
    Ed25519(PublicKey),
    /// A key type we can't use. Kept to say that the host is not entirely new.
    Other(Fingerprint),
}

/// Why a line of a `known_hosts` file is not an entry.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LineError {
    /// Empty or a comment. Not a mistake.
    Empty,
    /// More names than fit in [`MAX_NAME`].
    TooLong,
    /// Not in the format of `known_hosts`.
    Malformed,
}

/// What is known about a host and the key it shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    /// The host has shown this key before.
    Known,
    /// Nothing is known. A person must compare the fingerprint.
    New {
        /// Keys of another type are known for this host. That deserves a word of warning:
        /// it is normal for a file made by another program, and otherwise suspicious.
        other_type: bool,
    },
    /// The host has another key than before: it was set up anew, or somebody is in between.
    Changed { was: Fingerprint },
    /// The key was marked as revoked.
    Revoked,
}

/// The name under which OpenSSH files a host: lower case, with the port if it isn't 22.
/// `None` if it is too long, or could be taken for something else.
pub(crate) fn file_name(host: &str, port: u16) -> Option<String<MAX_NAME>> {
    // Also what a list, a pattern, a comment or a hash would start with or contain
    if host.is_empty() || host.bytes().any(|b| b <= b' ' || b == 0x7f || b",*?!|#@[]".contains(&b)) {
        return None;
    }
    let mut s = String::new();
    let r = if port == 22 { s.push_str(host).map_err(|_| fmt::Error) } else { write!(s, "[{host}]:{port}") };
    r.ok()?;
    s.make_ascii_lowercase();
    Some(s)
}

fn name_hash(salt: &[u8; 20], name: &str) -> [u8; 20] {
    match Hmac::<Sha1>::new_from_slice(salt) {
        Ok(mut h) => {
            h.update(name.as_bytes());
            h.finalize().into_bytes().into()
        }
        // HMAC takes keys of any length
        Err(_) => [0; 20],
    }
}

impl KnownHost {
    /// An entry with the name in plain text. `None` for a name that can't be a host.
    pub fn new(host: &str, port: u16, key: PublicKey) -> Option<Self> {
        Some(Self { name: Name::Plain(file_name(host, port)?), mark: Mark::None, key: Key::Ed25519(key) })
    }

    /// An entry that doesn't show the name of the host. `salt` must be random.
    pub fn hashed(host: &str, port: u16, key: PublicKey, salt: [u8; 20]) -> Option<Self> {
        let hash = name_hash(&salt, &file_name(host, port)?);
        Some(Self { name: Name::Hashed { salt, hash }, mark: Mark::None, key: Key::Ed25519(key) })
    }

    /// Whether this entry is about a host, for instance to delete it when its key was replaced.
    pub fn is_for(&self, host: &str, port: u16) -> bool {
        file_name(host, port).is_some_and(|n| self.matches(&n))
    }

    /// The key, if it is of the type that we use.
    pub fn key(&self) -> Option<PublicKey> {
        match self.key {
            Key::Ed25519(k) => Some(k),
            Key::Other(_) => None,
        }
    }

    fn matches(&self, name: &str) -> bool {
        match &self.name {
            Name::Hashed { salt, hash } => name_hash(salt, name) == *hash,
            Name::Plain(list) => {
                let mut found = false;
                for p in list.split(',') {
                    match p.strip_prefix('!') {
                        Some(p) if glob(p.as_bytes(), name.as_bytes()) => return false,
                        Some(_) => (),
                        None => found |= glob(p.as_bytes(), name.as_bytes()),
                    }
                }
                found
            }
        }
    }

    /// Reads a line of a `known_hosts` file.
    pub fn from_line(line: &str) -> Result<Self, LineError> {
        use LineError::*;
        let mut words = line.split_ascii_whitespace();
        let mut first = words.next().ok_or(Empty)?;
        if first.starts_with('#') {
            return Err(Empty);
        }
        let mut mark = Mark::None;
        if first.starts_with('@') {
            mark = match first {
                "@revoked" => Mark::Revoked,
                "@cert-authority" => Mark::Authority,
                _ => return Err(Malformed),
            };
            first = words.next().ok_or(Malformed)?;
        }
        let name = if let Some(h) = first.strip_prefix("|1|") {
            let (salt, hash) = h.split_once('|').ok_or(Malformed)?;
            Name::Hashed { salt: bytes20(salt).ok_or(Malformed)?, hash: bytes20(hash).ok_or(Malformed)? }
        } else if first.starts_with('|') {
            return Err(Malformed);
        } else {
            let mut n: String<MAX_NAME> = first.try_into().map_err(|_| TooLong)?;
            n.make_ascii_lowercase();
            Name::Plain(n)
        };
        let kind = words.next().ok_or(Malformed)?;
        let text = words.next().ok_or(Malformed)?;
        let key = if kind == ED25519 {
            let mut b = [0; 64];
            let b = Base64::decode(text, &mut b).map_err(|_| Malformed)?;
            Key::Ed25519(PublicKey::from_blob(b).ok_or(Malformed)?)
        } else {
            Key::Other(other_fingerprint(kind, text).ok_or(Malformed)?)
        };
        Ok(Self { name, mark, key })
    }

    /// Writes the entry as a line for a `known_hosts` file, without a line end.
    /// Fails for keys of types that we don't use, they are not kept in full.
    pub fn write_line(&self, out: &mut impl Write) -> fmt::Result {
        let Key::Ed25519(key) = &self.key else { return Err(fmt::Error) };
        out.write_str(match self.mark {
            Mark::None => "",
            Mark::Revoked => "@revoked ",
            Mark::Authority => "@cert-authority ",
        })?;
        match &self.name {
            Name::Plain(n) => out.write_str(n)?,
            Name::Hashed { salt, hash } => {
                let (mut a, mut b) = ([0; 28], [0; 28]);
                let salt = Base64::encode(salt, &mut a).map_err(|_| fmt::Error)?;
                let hash = Base64::encode(hash, &mut b).map_err(|_| fmt::Error)?;
                write!(out, "|1|{salt}|{hash}")?;
            }
        }
        write!(out, " {key}")
    }
}

fn bytes20(text: &str) -> Option<[u8; 20]> {
    let mut b = [0; 21];
    Base64::decode(text, &mut b).ok()?.try_into().ok()
}

/// Fingerprint of a key of any length, from its base64 text. `None` if that isn't a key named `kind`.
fn other_fingerprint(kind: &str, text: &str) -> Option<Fingerprint> {
    let mut h = Sha256::new();
    let mut head = heapless::Vec::<u8, 64>::new();
    let mut buf = [0; 48];
    let mut rest = text;
    if rest.is_empty() {
        return None;
    }
    while !rest.is_empty() {
        let (part, r) = rest.split_at_checked(rest.len().min(64))?;
        let b = Base64::decode(part, &mut buf).ok()?;
        h.update(b);
        let n = b.len().min(head.capacity() - head.len());
        head.extend_from_slice(&b[..n]).ok()?;
        rest = r;
    }
    let len = u32::from_be_bytes(head.get(..4)?.try_into().ok()?) as usize;
    let named = len == kind.len() && head.get(4..4 + len)? == kind.as_bytes();
    named.then(|| Fingerprint(h.finalize().into()))
}

/// `*` stands for any characters, `?` for one.
fn glob(p: &[u8], s: &[u8]) -> bool {
    let (mut i, mut j) = (0, 0);
    let mut star = None;
    while j < s.len() {
        match p.get(i) {
            Some(b'*') => {
                star = Some((i, j));
                i += 1;
            }
            Some(&c) if c == b'?' || c == s[j] => {
                i += 1;
                j += 1;
            }
            _ => {
                // Let the last star take one more
                let Some((si, sj)) = star else { return false };
                star = Some((si, sj + 1));
                i = si + 1;
                j = sj + 1;
            }
        }
    }
    p[i..].iter().all(|c| *c == b'*')
}

/// Looks up what is known about the key that a host shows. `known` must be all that is stored,
/// or at least every entry that [is for](KnownHost::is_for) this host.
pub fn check<K: Borrow<KnownHost>>(
    host: &str,
    port: u16,
    key: &PublicKey,
    known: impl IntoIterator<Item = K>,
) -> Verdict {
    let Some(name) = file_name(host, port) else {
        return Verdict::New { other_type: false };
    };
    let (mut same, mut was, mut other_type) = (false, None, false);
    for k in known {
        let k = k.borrow();
        if k.mark == Mark::Authority || !k.matches(&name) {
            continue;
        }
        match k.key {
            Key::Ed25519(e) if k.mark == Mark::Revoked => {
                if e == *key {
                    return Verdict::Revoked;
                }
            }
            Key::Other(_) if k.mark == Mark::Revoked => (),
            Key::Ed25519(e) if e == *key => same = true,
            Key::Ed25519(e) => was = Some(e.fingerprint()),
            Key::Other(_) => other_type = true,
        }
    }
    match was {
        _ if same => Verdict::Known,
        Some(was) => Verdict::Changed { was },
        None => Verdict::New { other_type },
    }
}

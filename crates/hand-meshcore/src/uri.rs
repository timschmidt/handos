//! Contacts, channels and regions as text, for codes to scan and links to share.

use core::fmt::{self, Write};

use crate::crypto::{PublicKey, hash};
use crate::model::{Kind, Name};
use crate::node::{Channel, Contact};

/// The key for [`Config::region`](crate::Config::region) that belongs to a public region name such as `#seattle`.
pub fn region_key(name: &str) -> [u8; 16] {
    hash(&[name.as_bytes()])
}

fn escape(name: &str, out: &mut impl Write) -> fmt::Result {
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.write_char(b as char)?;
        } else {
            write!(out, "%{b:02X}")?;
        }
    }
    Ok(())
}

/// Undo the escapes. `None` if the result is not text or too long for a name.
fn unescape(text: &str) -> Option<Name> {
    let mut bytes = [0; 32];
    let mut len = 0;
    let mut rest = text.as_bytes();
    while let Some((&b, after)) = rest.split_first() {
        rest = after;
        let b = match b {
            b'%' => {
                let (digits, after) = rest.split_first_chunk::<2>()?;
                rest = after;
                hex::<1>(core::str::from_utf8(digits).ok()?)?[0]
            }
            b'+' => b' ',
            b => b,
        };
        *bytes.get_mut(len)? = b;
        len += 1;
    }
    Some(Name::new(core::str::from_utf8(&bytes[..len]).ok()?))
}

fn hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let digits = text.as_bytes();
    if digits.len() != 2 * N {
        return None;
    }
    let mut out = [0; N];
    for (byte, pair) in out.iter_mut().zip(digits.as_chunks::<2>().0) {
        let [a, b] = pair.map(|d| (d as char).to_digit(16));
        *byte = (a? << 4 | b?) as u8;
    }
    Some(out)
}

fn field<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    query.split('&').find_map(|f| f.strip_prefix(name)?.strip_prefix('='))
}

impl Channel {
    /// An invitation: whoever sees it can read and write in the channel.
    pub fn write_uri(&self, out: &mut impl Write) -> fmt::Result {
        out.write_str("meshcore://channel/add?name=")?;
        escape(self.name.as_str(), out)?;
        out.write_str("&secret=")?;
        self.key().iter().try_for_each(|b| write!(out, "{b:02x}"))
    }

    pub fn from_uri(uri: &str) -> Option<Self> {
        let query = uri.trim().strip_prefix("meshcore://channel/add?")?;
        let name = unescape(field(query, "name")?)?;
        let secret = field(query, "secret")?;
        match hex::<16>(secret) {
            Some(key) => Some(Self::new(name.as_str(), &key)),
            None => Some(Self::with_long_key(name.as_str(), &hex(secret)?)),
        }
    }
}

impl Contact {
    pub fn write_uri(&self, out: &mut impl Write) -> fmt::Result {
        write_contact(self.name.as_str(), &self.key, self.kind, out)
    }

    pub fn from_uri(uri: &str) -> Option<Self> {
        let query = uri.trim().strip_prefix("meshcore://contact/add?")?;
        let kind = match field(query, "type")? {
            "1" => Kind::Person,
            "2" => Kind::Repeater,
            "3" => Kind::Room,
            "4" => Kind::Sensor,
            _ => return None,
        };
        Some(Self::new(PublicKey(hex(field(query, "public_key")?)?), unescape(field(query, "name")?)?.as_str(), kind))
    }
}

/// Also for our own card, with the key of our identity.
pub fn write_contact(name: &str, key: &PublicKey, kind: Kind, out: &mut impl Write) -> fmt::Result {
    out.write_str("meshcore://contact/add?name=")?;
    escape(name, out)?;
    out.write_str("&public_key=")?;
    key.0.iter().try_for_each(|b| write!(out, "{b:02x}"))?;
    let number = match kind {
        Kind::Person | Kind::Unknown => 1,
        Kind::Repeater => 2,
        Kind::Room => 3,
        Kind::Sensor => 4,
    };
    write!(out, "&type={number}")
}

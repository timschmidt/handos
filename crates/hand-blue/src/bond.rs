//! What is kept of a paired keyboard.

use hand_ui::Str;

const NAME: usize = 24;
/// Cut at so many bytes, always between two characters.
pub type Name = Str<NAME>;

/// So many keyboards can be paired at a time.
pub const MAX_BONDS: usize = 4;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Address {
    /// The first byte is the last one that people write.
    pub bytes: [u8; 6],
    /// Chosen by the device itself, and not given to it by its maker.
    pub random: bool,
}

impl Address {
    /// One that changes every few minutes. Who has the device's identity key
    /// can tell whose it is.
    #[must_use]
    pub const fn is_private(&self) -> bool {
        self.random && self.bytes[5] >> 6 == 1
    }

    /// A fixed one for us, from random bytes.
    #[must_use]
    pub const fn fixed(mut dice: [u8; 6]) -> Self {
        dice[5] |= 0xc0;
        // All ones is none, and neither is all zeros but for the mark.
        dice[0] = if dice[0] == 0xff || dice[0] == 0 { 0x5a } else { dice[0] };
        Self { bytes: dice, random: true }
    }
}

/// The keys must not get into a log: this has no `Debug` that shows them.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Bond {
    pub name: Name,
    /// Where it was met, or for one whose address changes, who it is.
    pub address: Address,
    /// Only of one whose address changes.
    pub identity: Option<[u8; 16]>,
    pub key: [u8; 16],
    /// The passkey was typed: nobody stood in between.
    pub checked: bool,
}

impl core::fmt::Debug for Bond {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("a bond")
    }
}

/// Of the part that is sealed.
pub const SECRET: usize = 40;

impl Bond {
    /// Everything but the name, to be sealed.
    #[must_use]
    pub fn secret(&self) -> [u8; SECRET] {
        let mut out = [0; SECRET];
        out[0] = u8::from(self.address.random) | u8::from(self.checked) << 1 | u8::from(self.identity.is_some()) << 2;
        out[2..8].copy_from_slice(&self.address.bytes);
        out[8..24].copy_from_slice(&self.key);
        out[24..40].copy_from_slice(&self.identity.unwrap_or_default());
        out
    }

    #[must_use]
    pub fn open(name: Name, secret: &[u8]) -> Option<Self> {
        let s: &[u8; SECRET] = secret.try_into().ok()?;
        if s[0] & !7 != 0 || s[1] != 0 {
            return None;
        }
        let mut bond = Self { name, address: Address::default(), identity: None, key: [0; 16], checked: s[0] & 2 != 0 };
        bond.address.random = s[0] & 1 != 0;
        bond.address.bytes.copy_from_slice(&s[2..8]);
        bond.key.copy_from_slice(&s[8..24]);
        if s[0] & 4 != 0 {
            let mut id = [0; 16];
            id.copy_from_slice(&s[24..40]);
            bond.identity = Some(id);
        }
        Some(bond)
    }
}

/// Names are the choice of whoever sends them.
#[must_use]
pub fn clean(bytes: &[u8]) -> Name {
    let mut out = Name::new();
    let mut put = |c: char| {
        // Whole characters, or none after the first that has no room.
        out.len() + c.len_utf8() <= NAME && {
            out.push(c);
            true
        }
    };
    for part in bytes.utf8_chunks() {
        for c in part.valid().chars() {
            if !put(if c.is_control() { '?' } else { c }) {
                return out;
            }
        }
        if !part.invalid().is_empty() && !put('?') {
            return out;
        }
    }
    out
}

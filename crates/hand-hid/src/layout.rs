//! What is printed on a key. HID numbers the places of an American keyboard;
//! which character lies there is for the computer to know, as no keyboard says
//! it.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Layout {
    #[default]
    Us,
    Uk,
    German,
}

/// An accent that waits for its letter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Dead {
    Acute,
    Grave,
    Circumflex,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sign {
    Char(char),
    Dead(Dead),
}

impl Dead {
    /// The accent by itself.
    #[must_use]
    pub const fn alone(self) -> char {
        match self {
            Dead::Acute => '´',
            Dead::Grave => '`',
            Dead::Circumflex => '^',
        }
    }

    /// The letter with this accent, if there is one in Latin-1.
    #[must_use]
    pub fn on(self, letter: char) -> Option<char> {
        let (from, to) = match self {
            Dead::Acute => ("aeiouyAEIOUY", "áéíóúýÁÉÍÓÚÝ"),
            Dead::Grave => ("aeiouAEIOU", "àèìòùÀÈÌÒÙ"),
            Dead::Circumflex => ("aeiouAEIOU", "âêîôûÂÊÎÔÛ"),
        };
        from.chars().zip(to.chars()).find(|p| p.0 == letter).map(|p| p.1)
    }
}

/// Keys 0x1e to 0x27, the digits: plain and with Shift.
type Row = [&'static [u8; 10]; 2];
const US_DIGITS: Row = [b"1234567890", b"!@#$%^&*()"];
const GERMAN_DIGITS: Row = [b"1234567890", b"!\"\0$%&/()="];

/// The keys that differ, each with what it gives plain, with Shift and with
/// AltGr. A space stands for nothing, since no such key gives one.
const US: &[(u8, [char; 3])] = &[
    (0x2d, ['-', '_', ' ']),
    (0x2e, ['=', '+', ' ']),
    (0x2f, ['[', '{', ' ']),
    (0x30, [']', '}', ' ']),
    (0x31, ['\\', '|', ' ']),
    (0x32, ['\\', '|', ' ']),
    (0x33, [';', ':', ' ']),
    (0x34, ['\'', '"', ' ']),
    (0x35, ['`', '~', ' ']),
    (0x36, [',', '<', ' ']),
    (0x37, ['.', '>', ' ']),
    (0x38, ['/', '?', ' ']),
    (0x64, ['\\', '|', ' ']),
];
/// Before those of the American one.
const UK: &[(u8, [char; 3])] = &[
    (0x04, ['a', 'A', 'á']),
    (0x08, ['e', 'E', 'é']),
    (0x0c, ['i', 'I', 'í']),
    (0x12, ['o', 'O', 'ó']),
    (0x18, ['u', 'U', 'ú']),
    (0x1f, ['2', '"', ' ']),
    (0x20, ['3', '£', ' ']),
    (0x21, ['4', '$', '€']),
    (0x31, ['#', '~', ' ']),
    (0x32, ['#', '~', ' ']),
    (0x34, ['\'', '@', ' ']),
    (0x35, ['`', '¬', '¦']),
];
const GERMAN: &[(u8, [char; 3])] = &[
    (0x08, ['e', 'E', '€']),
    (0x10, ['m', 'M', 'µ']),
    (0x14, ['q', 'Q', '@']),
    (0x1c, ['z', 'Z', ' ']),
    (0x1d, ['y', 'Y', ' ']),
    (0x1f, ['2', '"', '²']),
    (0x20, ['3', '§', '³']),
    (0x24, ['7', '/', '{']),
    (0x25, ['8', '(', '[']),
    (0x26, ['9', ')', ']']),
    (0x27, ['0', '=', '}']),
    (0x2d, ['ß', '?', '\\']),
    (0x2f, ['ü', 'Ü', ' ']),
    (0x30, ['+', '*', '~']),
    (0x31, ['#', '\'', ' ']),
    (0x32, ['#', '\'', ' ']),
    (0x33, ['ö', 'Ö', ' ']),
    (0x34, ['ä', 'Ä', ' ']),
    (0x36, [',', ';', ' ']),
    (0x37, ['.', ':', ' ']),
    (0x38, ['-', '_', ' ']),
    (0x64, ['<', '>', '|']),
];
/// 0x54 to 0x63: the numeric block, which always types. 0x58 is its Enter.
const BLOCK: &[u8; 16] = b"/*-+\n1234567890.";

impl Layout {
    pub const ALL: [Self; 3] = [Self::Us, Self::Uk, Self::German];

    /// Whether the right Alt key is one for third signs, and no Alt.
    #[must_use]
    pub const fn has_alt_gr(self) -> bool {
        !matches!(self, Self::Us)
    }

    /// What `key` types. Caps Lock is for letters only.
    #[must_use]
    pub fn sign(self, key: u8, shift: bool, alt_gr: bool, caps: bool) -> Option<Sign> {
        let level = if alt_gr { 2 } else { usize::from(shift) };
        if self == Self::German {
            match (key, level) {
                (0x2e, 0) => return Some(Sign::Dead(Dead::Acute)),
                (0x2e, 1) => return Some(Sign::Dead(Dead::Grave)),
                (0x35, 0) => return Some(Sign::Dead(Dead::Circumflex)),
                (0x35, 1) => return Some(Sign::Char('°')),
                (0x2e | 0x35, _) => return None,
                (0x63, _) => return Some(Sign::Char(',')),
                _ => {}
            }
        }
        let own = match self {
            Self::Us => &[][..],
            Self::Uk => UK,
            Self::German => GERMAN,
        };
        let row = own.iter().chain(US).find(|r| r.0 == key).map(|r| r.1);
        let c = match key {
            0x2c => ' ',
            0x67 => '=',
            0x54..=0x63 => char::from(BLOCK[usize::from(key - 0x54)]),
            _ if let Some(row) = row => row[level],
            _ if level == 2 => ' ',
            0x04..=0x1d => char::from(key - 4 + if shift { b'A' } else { b'a' }),
            0x1e..=0x27 => {
                let rows = if self == Self::German { GERMAN_DIGITS } else { US_DIGITS };
                char::from(rows[level][usize::from(key - 0x1e)])
            }
            _ => return None,
        };
        let c = if caps && level < 2 { swap(c) } else { c };
        (c >= ' ' && (c != ' ' || key == 0x2c)).then_some(Sign::Char(c))
    }
}

fn swap(c: char) -> char {
    match c {
        // Its capital would be two letters.
        'ß' => c,
        _ if c.is_lowercase() => c.to_uppercase().next().unwrap_or(c),
        _ if c.is_uppercase() => c.to_lowercase().next().unwrap_or(c),
        _ => c,
    }
}

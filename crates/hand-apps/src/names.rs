//! Names that an app from someone else may not have, because the owner could
//! take it for a part of HandOS. The owner's own apps may be called anything:
//! they have a diamond in the title.

use crate::strings::Strings;
use hand_ui::font::UI_BOLD;

/// Words that speak for the system, also in the middle of a name. The names of
/// the apps, such as Music, are only kept as a whole: a "Music quiz" is no
/// disguise.
const WORDS: [&str; 3] = ["handos", "settings", "vault"];
/// Names that HandOS has for its own pages, beside those of its apps.
const PAGES: [&str; 12] =
    ["home", "pin", "lock", "unlock", "security", "system", "password", "recovery", "update", "find", "power", "wifi"];
/// The plain letters of U+00C0 to U+017F, those with accents and tails.
const PLAIN: &str = "aaaaaaaceeeeiiiidnooooo*ouuuuypsaaaaaaaceeeeiiiidnooooo*ouuuuypy\
                     aaaaaaccccccccddddeeeeeeeeeegggggggghhhhiiiiiiiiiiiijjkkklllllllll\
                     lnnnnnnnnnoooooooorrrrrrssssssssttttttuuuuuuuuuuuuwwyyyzzzzzzs";

/// Why an app from someone else cannot have this name, as a sentence.
#[must_use]
pub fn name_trouble(name: &str, s: &Strings) -> Option<&'static str> {
    if !name.chars().all(is_plain) || name.trim() != name || name.contains("  ") || mixes_alphabets(name) {
        return Some(s.name_is_strange);
    }
    is_ours(name, s).then_some(s.name_is_ours)
}

/// A character that is seen as what it is, wherever a name stands.
fn is_plain(c: char) -> bool {
    match c {
        // Too much like an l.
        '|' => false,
        ' '..='~' => true,
        '·' | '–' | '’' => true,
        c => c.is_alphanumeric() && UI_BOLD.has(c),
    }
}

/// A word with letters of two alphabets, of which many look the same.
fn mixes_alphabets(name: &str) -> bool {
    let alphabet = |c: char| match c {
        '\u{370}'..='\u{3ff}' => 2,
        '\u{400}'..='\u{52f}' => 4,
        c if c.is_alphabetic() => 1,
        _ => 0u8,
    };
    words(name).any(|w| w.chars().fold(0, |all, c| all | alphabet(c)).count_ones() > 1)
}

fn words(name: &str) -> impl Iterator<Item = &str> + Clone {
    name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty())
}

/// Whether it looks like the name of an app or a page of HandOS. Case, spaces,
/// signs, accents, a number at an end and a last "s" do not count.
fn is_ours(name: &str, s: &Strings) -> bool {
    let whole = || s.apps.iter().chain(&PAGES).copied();
    let without_number = name.trim_matches(|c: char| !c.is_alphabetic());
    let is = |ours: &str, theirs: &str| bare(shape(theirs)).eq(bare(shape(ours)));
    whole().chain(WORDS).any(|ours| is(ours, name) || is(ours, without_number))
        // One word of it, or two that were parted.
        || WORDS.iter().any(|ours| {
            let next = words(name).skip(1).map(Some).chain([None]);
            words(name).zip(next).any(|(a, b)| {
                is(ours, a) || b.is_some_and(|b| bare(shape(a).chain(shape(b))).eq(bare(shape(ours))))
            })
        })
}

/// Without an "s" at the end.
fn bare(letters: impl Iterator<Item = char>) -> impl Iterator<Item = char> {
    let mut letters = letters.peekable();
    core::iter::from_fn(move || {
        let c = letters.next()?;
        (c != 's' || letters.peek().is_some()).then_some(c)
    })
}

/// The letters of a text, those that look alike as one: "rn" is an "m".
fn shape(text: &str) -> impl Iterator<Item = char> + '_ {
    let mut letters = text.chars().flat_map(char::to_lowercase).filter_map(letter).peekable();
    core::iter::from_fn(move || {
        let c = letters.next()?;
        let pair = match (c, letters.peek()) {
            ('r', Some('n')) => 'm',
            ('v', Some('v')) => 'w',
            ('c', Some('l')) => 'd',
            _ => return Some(c),
        };
        letters.next();
        Some(pair)
    })
}

fn letter(c: char) -> Option<char> {
    let c = match c {
        '\u{c0}'..='\u{17f}' => PLAIN.as_bytes().get(c as usize - 0xc0).map_or(c, |b| char::from(*b)),
        c => c,
    };
    Some(match c {
        '0' | 'о' | 'ο' | 'ό' | 'º' | 'σ' => 'o',
        '1' | 'i' | '!' | 'і' | 'ї' | 'ι' | 'ί' | 'ϊ' | 'ӏ' | '¹' => 'l',
        '3' | 'е' | 'ё' | 'ε' | 'έ' | 'є' => 'e',
        '5' | '$' | 'ѕ' => 's',
        '4' | '@' | 'а' | 'α' | 'ά' | 'ª' => 'a',
        '6' | 'в' | 'β' | 'ь' => 'b',
        '7' | 'т' | 'τ' => 't',
        '9' | 'q' => 'g',
        '2' => 'z',
        'с' | 'ϲ' => 'c',
        'р' | 'ρ' => 'p',
        'м' => 'm',
        'к' | 'κ' => 'k',
        'н' => 'h',
        'п' | 'η' | 'ή' => 'n',
        'у' | 'ү' | 'γ' => 'y',
        'х' | 'χ' => 'x',
        'ν' => 'v',
        'υ' | 'ύ' | 'µ' | 'μ' => 'u',
        'ј' => 'j',
        c if c.is_alphanumeric() => c,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strings::EN;

    #[test]
    fn every_letter_with_an_accent_has_a_plain_one() {
        assert_eq!(PLAIN.len(), 0x180 - 0xc0);
        for (c, plain) in
            [('Ä', 'a'), ('é', 'e'), ('ñ', 'n'), ('ş', 's'), ('ţ', 't'), ('Ž', 'z'), ('ł', 'l'), ('ů', 'u')]
        {
            assert_eq!(letter(c), Some(plain).map(|p| letter(p).unwrap()), "{c}");
        }
    }

    #[test]
    fn a_disguise_is_seen() {
        let ours = EN.apps.iter().copied();
        let like = [
            "settings",
            "SETTINGS",
            "Sett1ngs",
            "Set-tings",
            "Settings 2",
            "2 Settings",
            "Settings.",
            "Setting",
            "Settinqs",
            "Šėttīngş",
            "Settings Pro",
            "My Vault",
            "Vau1t",
            "Vaul7",
            "HandOS",
            "Hand OS",
            "HandOS Update",
            "Hand-OS help",
            "PIN",
            "P.I.N.",
            "Lock",
            "Unlock",
            "Passwords",
            "Wi-Fi",
            "Garnes",
            "Ca1cu1ator",
            "Маρѕ",
        ];
        for name in ours.chain(like) {
            assert!(name_trouble(name, &EN).is_some(), "{name}");
        }
    }

    #[test]
    fn signs_that_deceive_are_seen() {
        for name in [
            "S\u{435}ttings",
            "Sеttιngѕ",
            "Ti\u{200b}des",
            "\u{202e}sedit",
            "Ti\u{ad}des",
            "Tides\u{a0}",
            "Tides ",
            "Ti  des",
            "T\u{456}des",
            "Ｔides",
            "Vauⅼt",
            "Vau|t",
            "Tide\u{301}s",
            "Tides\u{3164}",
            "Tides\u{fe0f}",
            "\u{e0041}Tides",
        ] {
            assert_eq!(name_trouble(name, &EN), Some(EN.name_is_strange), "{name:?}");
        }
    }

    #[test]
    fn an_honest_name_is_taken() {
        for name in [
            "Tides",
            "Tide clock",
            "Music quiz",
            "Habits",
            "2048",
            "C & D",
            "Прилив",
            "Παλίρροια",
            "Ebbe & Flut",
            "Größen",
            "Pin golf",
            "Lock picks",
            "Notebook",
            "Map of Oslo",
            "Phonetics",
            "Tea timer 2",
            "Second-hand osprey",
            "Łódź",
            "?",
        ] {
            assert_eq!(name_trouble(name, &EN), None, "{name}");
        }
    }
}

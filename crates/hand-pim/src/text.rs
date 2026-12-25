//! Finding words. A query is a few words; each must be the start of some word
//! of the record, in any order, whatever the case and accents.

use crate::record::{Kind, TEXTS, TITLES};

const MAX_WORDS: usize = 4;
const MAX_QUERY: usize = 48;

/// Folds one character and gives the bytes of the result. Whatever is no
/// letter or digit becomes a space.
fn fold(c: char, mut out: impl FnMut(u8)) {
    match c {
        'a'..='z' | '0'..='9' => out(c as u8),
        'A'..='Z' => out(c as u8 | 0x20),
        '\'' | '.' => {}
        '\0'..='\x7f' => out(b' '),
        // Accents that the shared table leaves alone.
        'ё' | 'Ё' => fold('е', out),
        _ => hand_map::names::fold(c, |c| c.encode_utf8(&mut [0; 4]).bytes().for_each(&mut out)),
    }
}

/// Writes the folded words of `s` with one space between them, as much as
/// fits, and returns the length.
pub(crate) fn fold_into(s: &str, out: &mut [u8]) -> usize {
    let mut n = 0;
    for c in s.chars() {
        let from = n;
        let mut fits = true;
        fold(c, |b| {
            if b == b' ' && (n == 0 || out.get(n - 1).is_none_or(|b| *b <= b' ')) {
                return;
            }
            match out.get_mut(n) {
                Some(o) => {
                    *o = b;
                    n += 1;
                }
                None => fits = false,
            }
        });
        if !fits {
            n = from;
            break;
        }
    }
    while n > 0 && out.get(n - 1) == Some(&b' ') {
        n -= 1;
    }
    n
}

/// What the owner typed, folded and cut into words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Query {
    text: [u8; MAX_QUERY],
    /// Start and end of each word.
    words: [(u8, u8); MAX_WORDS],
    count: u8,
}

impl Query {
    /// Words past the fourth, and text past 48 bytes, are not looked at.
    pub fn new(s: &str) -> Self {
        let mut q = Query { text: [0; MAX_QUERY], words: [(0, 0); MAX_WORDS], count: 0 };
        let n = fold_into(s, &mut q.text);
        let mut start = 0;
        for i in 0..=n {
            if (i == n || q.text[i] == b' ')
                && i > start
                && let Some(w) = q.words.get_mut(usize::from(q.count))
            {
                *w = (start as u8, i as u8);
                q.count += 1;
            }
            if i == n || q.text[i] == b' ' {
                start = i + 1;
            }
        }
        q
    }

    /// Matches everything.
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    fn word(&self, i: usize) -> &[u8] {
        let (a, b) = self.words[i];
        &self.text[usize::from(a)..usize::from(b)]
    }

    fn all(&self) -> u8 {
        (1 << self.count) - 1
    }

    /// Whether text that is folded already matches; bytes up to a space
    /// separate words.
    pub(crate) fn matches_folded(&self, text: &[u8]) -> bool {
        (0..usize::from(self.count)).all(|i| {
            let w = self.word(i);
            let mut rest = text;
            loop {
                if rest.starts_with(w) {
                    return true;
                }
                match rest.iter().position(|b| *b <= b' ') {
                    Some(p) => rest = &rest[p + 1..],
                    None => return false,
                }
            }
        })
    }

    pub fn matches(&self, text: &str) -> bool {
        let mut m = Matcher::new(self);
        text.bytes().for_each(|b| m.byte(b));
        m.found == self.all()
    }
}

const LOST: u8 = 0xff;

/// Follows a text that arrives in pieces.
#[derive(Clone, Debug)]
struct Matcher<'q> {
    query: &'q Query,
    /// How far each query word matches the present word.
    at: [u8; MAX_WORDS],
    found: u8,
    /// A character still incomplete.
    held: [u8; 4],
    held_len: u8,
}

impl<'q> Matcher<'q> {
    fn new(query: &'q Query) -> Self {
        Matcher { query, at: [0; MAX_WORDS], found: 0, held: [0; 4], held_len: 0 }
    }

    /// The next text does not belong to the word before.
    fn gap(&mut self) {
        self.at = [0; MAX_WORDS];
        self.held_len = 0;
    }

    fn byte(&mut self, b: u8) {
        if b < 0x80 {
            self.held_len = 0;
            return self.char(b as char);
        }
        if b >= 0xc0 {
            self.held_len = 0;
        }
        let n = usize::from(self.held_len);
        if n < 4 {
            self.held[n] = b;
            self.held_len += 1;
        }
        if let Ok(s) = core::str::from_utf8(&self.held[..usize::from(self.held_len)]) {
            let c = s.chars().next();
            self.held_len = 0;
            if let Some(c) = c {
                self.char(c);
            }
        }
    }

    fn char(&mut self, c: char) {
        // Chinese and Japanese put no spaces between words.
        if ('\u{2e80}'..'\u{fb00}').contains(&c) && !('\u{ac00}'..'\u{d7b0}').contains(&c) {
            self.at.iter_mut().filter(|a| **a == LOST).for_each(|a| *a = 0);
        }
        fold(c, |b| self.folded(b));
    }

    fn folded(&mut self, b: u8) {
        if b <= b' ' {
            self.at = [0; MAX_WORDS];
            return;
        }
        for i in 0..usize::from(self.query.count) {
            let at = self.at[i];
            if at == LOST {
                continue;
            }
            let w = self.query.word(i);
            self.at[i] = LOST;
            if w.get(usize::from(at)) == Some(&b) {
                if usize::from(at) + 1 == w.len() {
                    self.found |= 1 << i;
                } else {
                    self.at[i] = at + 1;
                }
            }
        }
    }
}

/// Looks through the contents of a record that come in pieces of any size.
#[derive(Clone, Debug)]
pub(crate) struct Scan<'q> {
    matcher: Matcher<'q>,
    state: State,
    /// Words found in the title.
    title: u8,
    note: bool,
}

#[derive(Clone, Copy, Debug)]
enum State {
    Version,
    Tag,
    Len { tag: u8, len: u32, shift: u8 },
    Body { tag: u8, left: u32 },
}

impl<'q> Scan<'q> {
    pub fn new(query: &'q Query, kind: Kind) -> Self {
        Scan { matcher: Matcher::new(query), state: State::Version, title: 0, note: kind == Kind::NOTE }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        let mut rest = bytes;
        while let Some((&b, after)) = rest.split_first() {
            if let State::Body { tag, left } = self.state {
                let n = rest.len().min(left as usize);
                let (body, after) = rest.split_at(n);
                if tag >= TITLES {
                    self.text(tag, body);
                }
                rest = after;
                let left = left - n as u32;
                self.state = if left == 0 { State::Tag } else { State::Body { tag, left } };
                continue;
            }
            rest = after;
            self.state = match self.state {
                State::Version => State::Tag,
                State::Tag => {
                    self.matcher.gap();
                    State::Len { tag: b, len: 0, shift: 0 }
                }
                State::Len { tag, len, shift } => {
                    let len = len | u32::from(b & 0x7f).checked_shl(u32::from(shift)).unwrap_or(0);
                    match (b & 0x80, len) {
                        (0, 0) => State::Tag,
                        (0, _) => State::Body { tag, left: len },
                        _ => State::Len { tag, len, shift: shift.saturating_add(7) },
                    }
                }
                s => s,
            };
        }
    }

    fn text(&mut self, tag: u8, body: &[u8]) {
        for &b in body {
            self.matcher.byte(b);
            if self.note && b == b'\n' {
                // The title of a note is its first line.
                self.title |= self.matcher.found;
                self.note = false;
            }
        }
        if tag < TEXTS || self.note {
            self.title |= self.matcher.found;
        }
    }

    pub fn found(&self) -> bool {
        self.matcher.found == self.matcher.query.all()
    }

    /// All words are in the name or title.
    pub fn in_title(&self) -> bool {
        self.title == self.matcher.query.all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::{Event, Note};

    #[test]
    fn words() {
        let q = |q: &str, t: &str| Query::new(q).matches(t);
        assert!(q("ridge", "Sam: on the Ridge by noon"));
        assert!(q("noon rid", "Sam: on the ridge by noon"));
        assert!(!q("idge", "ridge"));
        assert!(q("cafe lind", "Café Lindqvist") && q("CAFÉ", "cafe"));
        assert!(q("елка", "Ёлка") && q("москва", "в Москве и Москва"));
        assert!(q("京都", "東京都") && !q("ridges", "ridge s"));
        assert!(q("", "anything") && q(" , ", ""));
        assert!(!q("one two three four", "one two three"));
        assert!(q("o'brien", "OBrien") && q("868", "whip, 868 MHz"));
    }

    #[test]
    fn folded_and_streamed_agree() {
        let words = ["ridge", "Rid", "e", "é", "Straße", "x.y", "o-p", "Ж", "", "ss", "st", "x"];
        let mut x = crate::testing::Random(3);
        let mut pick = |n: usize| (0..n).map(|_| words[x.below(words.len())]).collect::<Vec<_>>().join(" ");
        for _ in 0..20_000 {
            let (q, t) = (Query::new(&pick(2)), pick(4));
            let mut b = [0; 100];
            let n = fold_into(&t, &mut b);
            assert_eq!(q.matches(&t), q.matches_folded(&b[..n]), "{q:?} {t}");
        }
    }

    #[test]
    fn pieces_of_any_size() {
        let e = Event { title: "Ridge walk", place: "Hütte", notes: "Bring rope", uid: "secret", ..Event::default() };
        let mut b = [0; 128];
        let content = e.encode(&mut b).unwrap();
        for size in 1..content.len() {
            let look = |q: &str| {
                let q = Query::new(q);
                let mut s = Scan::new(&q, Kind::EVENT);
                content.chunks(size).for_each(|c| s.feed(c));
                (s.found(), s.in_title())
            };
            assert_eq!(look("walk ridge"), (true, true));
            assert_eq!(look("ridge hutte rope"), (true, false));
            assert_eq!(look("secret"), (false, false));
            // The end of one field and the start of the next are not one word.
            assert_eq!(look("walkhutte"), (false, false));
        }
        let q = Query::new("boots");
        let mut b = [0; 64];
        let mut look = |text| {
            let mut s = Scan::new(&q, Kind::NOTE);
            s.feed(Note { text, uid: "" }.encode(&mut b).unwrap());
            (s.found(), s.in_title())
        };
        assert_eq!(
            (look("Hut\nboots"), look("Boots\noff"), look("boots")),
            ((true, false), (true, true), (true, true))
        );
    }
}

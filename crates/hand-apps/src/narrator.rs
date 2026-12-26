//! The screen reader: it hears what is [told](hand_ui::Told) while a picture is
//! drawn, and works out what of it is worth saying.
//!
//! The owner of the device decides when that happens: it hands
//! [`Narrator::listen`] to [`Shell::draw`](crate::Shell::draw) in place of its
//! surface, and asks [`Narrator::say`] once [`Narrator::due`] is reached. By
//! then nothing slides any more and nobody hurries on.
//!
//! What is said:
//!
//! * a new screen, sheet or menu: its name, then what has the focus, then the
//!   rest from top to bottom;
//! * back on an old one: only what has the focus;
//! * another focus: what has it now;
//! * the same one: what changed of it, in a text field only what was typed or
//!   deleted;
//! * news at the edge: once, before all else.
//!
//! What changes by itself elsewhere stays unsaid. So does whatever is drawn
//! with [`quiet_text`](hand_ui::Canvas::quiet_text), such as the clock.
//!
//! Of a password, a code or a key it says that it is hidden, and does not even
//! keep it. Only [`Key::Speak`](hand_ui::Key::Speak) says it, once: `sym` and
//! the space bar. It says again what has the focus. Where something hidden is
//! out of its reach, as on the page with the recovery code, it says that.

use crate::strings::Strings;
use hand_ui::tokens::layout;
use hand_ui::{Rect, Surface, Told};

/// Bytes of text on one picture, and of what is said at once.
const TEXT: usize = 1536;
/// Pieces of it.
const PIECES: usize = 112;
/// The screen, a sheet, something over it, a toast and a banner.
const LAYERS: usize = 5;
/// Pieces no further apart in height stand in one line.
const LEVEL: i32 = 5;
/// So long nothing new may be drawn.
const CALM_MS: u64 = 150;
/// But this is the longest: a caret may blink, a clock may run.
const PATIENCE_MS: u64 = 600;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum What {
    Text {
        from: u16,
        to: u16,
        goes_on: bool,
    },
    /// Without a text, unless somebody asked for it.
    Hidden {
        from: u16,
        to: u16,
        apart: bool,
    },
    Switch(bool),
    Level(u8),
}

#[derive(Clone, Copy, Debug)]
struct Piece {
    layer: u8,
    at: Rect,
    what: What,
}

#[derive(Clone, Copy, Debug, Default)]
struct Layer {
    /// When it was opened; nothing for news.
    opened: Option<u64>,
    focus: Option<Rect>,
    /// The focus is in a text that is being typed.
    typing: bool,
}

/// What one picture says.
struct Scene {
    text: [u8; TEXT],
    len: usize,
    pieces: [Piece; PIECES],
    count: usize,
    layers: [Layer; LAYERS],
    depth: usize,
    /// The owner asked: letter by letter, and with what is hidden.
    asked: Option<(bool, bool)>,
}

/// A text without anything that can be said.
fn is_mute(text: &str) -> bool {
    text.chars().all(|c| c.is_whitespace() || "…•·–—-●○".contains(c))
}

impl Scene {
    const fn new() -> Self {
        const NONE: Piece = Piece { layer: 0, at: Rect::new(0, 0, 0, 0), what: What::Switch(false) };
        const EMPTY: Layer = Layer { opened: None, focus: None, typing: false };
        Self {
            text: [0; TEXT],
            len: 0,
            pieces: [NONE; PIECES],
            count: 0,
            layers: [EMPTY; LAYERS],
            depth: 0,
            asked: None,
        }
    }

    /// Nothing of the old text stays in memory.
    fn clear(&mut self) {
        self.text[..self.len].fill(0);
        (self.len, self.count, self.depth) = (0, 0, 0);
    }

    /// Neither does what is hidden, once it was said.
    fn clear_hidden(&mut self) {
        for p in &mut self.pieces[..self.count] {
            if let What::Hidden { from, to, .. } = &mut p.what {
                self.text[usize::from(*from)..usize::from(*to)].fill(0);
                *to = *from;
            }
        }
    }

    /// Keeps a text, as far as there is room.
    fn keep(&mut self, text: &str) -> (u16, u16) {
        let from = self.len;
        let fits = &text[..text.floor_char_boundary(TEXT - from)];
        self.len += fits.len();
        self.text[from..self.len].copy_from_slice(fits.as_bytes());
        (from as u16, self.len as u16)
    }

    fn open(&mut self, opened: Option<u64>) {
        if let Some(l) = self.layers.get_mut(self.depth) {
            *l = Layer { opened, ..Layer::default() };
            self.depth += 1;
        }
    }

    fn add(&mut self, at: Rect, what: What) {
        let layer = self.depth.saturating_sub(1) as u8;
        if let Some(p) = self.pieces.get_mut(self.count) {
            *p = Piece { layer, at, what };
            self.count += 1;
        }
    }

    fn hear(&mut self, told: Told<'_>) {
        let top = self.depth.checked_sub(1).and_then(|i| self.layers.get_mut(i));
        match told {
            Told::Layer(opened) => self.open(Some(opened)),
            Told::News => self.open(None),
            Told::Focus(at) => top.into_iter().for_each(|l| (l.focus, l.typing) = (Some(at), false)),
            Told::Field(at) => top.into_iter().for_each(|l| (l.focus, l.typing) = (Some(at), true)),
            Told::Switch { at, on } => self.add(at, What::Switch(on)),
            Told::Level { at, percent } => self.add(at, What::Level(percent)),
            Told::Speak { letters, secrets } => self.asked = Some((letters, secrets)),
            _ if self.count >= PIECES => {}
            Told::Hidden { at, text, apart } => {
                let (from, to) = self.keep(if self.asked.is_some_and(|a| a.1) { text } else { "" });
                self.add(at, What::Hidden { from, to, apart });
            }
            Told::Text { at, text, goes_on } if !is_mute(text) => {
                let (from, to) = self.keep(text);
                if from < to {
                    self.add(at, What::Text { from, to, goes_on });
                }
            }
            Told::Text { .. } => {}
        }
    }

    fn text(&self, p: &Piece) -> &str {
        let (What::Text { from, to, .. } | What::Hidden { from, to, .. }) = p.what else { return "" };
        self.text.get(from.into()..to.into()).and_then(|b| core::str::from_utf8(b).ok()).unwrap_or("")
    }

    fn all(&self) -> &[Piece] {
        &self.pieces[..self.count]
    }

    /// The layer that keys act on.
    fn top(&self) -> Option<(u8, &Layer)> {
        self.layers[..self.depth].iter().enumerate().rev().find(|l| l.1.opened.is_some()).map(|(i, l)| (i as u8, l))
    }

    /// The text in the title bar, if this layer has one.
    fn title(&self, layer: u8) -> Option<usize> {
        self.all().iter().position(|p| {
            p.layer == layer && matches!(p.what, What::Text { .. }) && p.at.y < layout::TITLE_BAR && p.at.x < 120
        })
    }

    /// Puts the pieces that `take` chooses in the order in which one reads.
    fn read<'a>(&self, places: &'a mut [u8; PIECES], take: impl Fn(usize, &Piece) -> bool) -> &'a [u8] {
        let mut n = 0;
        for (i, p) in self.all().iter().enumerate() {
            if take(i, p) {
                places[n] = i as u8;
                n += 1;
            }
        }
        // What stands side by side is not level to the pixel. That is no order
        // for a sort of the library, which may refuse it.
        let before = |a: u8, b: u8| {
            let [a, b] = [a, b].map(|i| self.pieces[usize::from(i)].at);
            let down = b.centre().y - a.centre().y;
            if down.abs() <= LEVEL { a.x < b.x } else { down > 0 }
        };
        for i in 1..n {
            let mut k = i;
            while k > 0 && before(places[k], places[k - 1]) {
                places.swap(k, k - 1);
                k -= 1;
            }
        }
        &places[..n]
    }

    /// What is inside of the focus. A slider and a field have no name in
    /// there: it stands to the left.
    fn focused<'a>(&self, layer: u8, focus: Rect, places: &'a mut [u8; PIECES]) -> &'a [u8] {
        let inside = |p: &Piece| p.layer == layer && focus.contains(p.at.centre());
        let named = self.all().iter().any(|p| inside(p) && matches!(p.what, What::Text { .. }));
        let bare = !named || self.layers.get(usize::from(layer)).is_some_and(|l| l.typing);
        let row = Rect::new(0, focus.y, focus.x, focus.h);
        self.read(places, |_, p| inside(p) || bare && p.layer == layer && row.contains(p.at.centre()))
    }

    fn is_same(&self, a: &Piece, other: &Self, b: &Piece) -> bool {
        match (a.what, b.what) {
            (What::Text { .. }, What::Text { .. }) => self.text(a) == other.text(b),
            // Codes change by themselves, and a letter more is no news either.
            (What::Hidden { .. }, What::Hidden { .. }) => true,
            (a, b) => a == b,
        }
    }
}

/// Said as a word, it can be understood: a password can not.
fn is_word(text: &str) -> bool {
    text.chars().all(|c| c.is_ascii_lowercase() || c == ' ')
}

/// What will be said.
struct Words {
    text: [u8; TEXT],
    len: usize,
}

impl Words {
    fn clear(&mut self) {
        self.text[..self.len].fill(0);
        self.len = 0;
    }

    fn push(&mut self, s: &str) {
        let s = &s[..s.floor_char_boundary(TEXT - self.len)];
        self.text[self.len..][..s.len()].copy_from_slice(s.as_bytes());
        self.len += s.len();
    }

    /// After a pause, unless it goes on with what was said.
    fn add(&mut self, s: &str, goes_on: bool) {
        if self.len > 0 {
            self.push(if goes_on { " " } else { "\n" });
        }
        self.push(s);
    }

    fn piece(&mut self, scene: &Scene, p: &Piece, words: &Strings) {
        match p.what {
            What::Text { goes_on, .. } => self.add(scene.text(p), goes_on),
            // Six words of a phrase are one secret.
            What::Hidden { .. } if self.str().ends_with(words.hidden) => {}
            What::Hidden { .. } => self.add(words.hidden, false),
            What::Switch(on) => self.add(if on { words.on } else { words.off }, false),
            What::Level(percent) => {
                let mut s = hand_ui::Str::<8>::new();
                _ = core::fmt::write(&mut s, format_args!("{percent} %"));
                self.add(&s, false);
            }
        }
    }

    /// On request: letter by letter if somebody wants that, or nobody could
    /// understand it otherwise.
    fn slowly(&mut self, scene: &Scene, p: &Piece, letters: bool, words: &Strings) {
        let text = scene.text(p);
        let spells = match p.what {
            What::Text { .. } => letters,
            What::Hidden { .. } if text.is_empty() => return self.piece(scene, p, words),
            What::Hidden { .. } => letters || !is_word(text),
            _ => return self.piece(scene, p, words),
        };
        if !spells {
            return self.add(text, matches!(p.what, What::Text { goes_on: true, .. }));
        }
        for c in text.chars() {
            let mut one = [0; 4];
            match c {
                ' ' => self.add(words.space_word, false),
                c if c.is_uppercase() => {
                    self.add(words.capital, false);
                    self.add(c.encode_utf8(&mut one), true);
                }
                c => self.add(c.encode_utf8(&mut one), false),
            }
        }
    }

    fn str(&self) -> &str {
        core::str::from_utf8(&self.text[..self.len]).unwrap_or("")
    }
}

/// The part of `new` that `old` had not, or if there is none, what is gone.
fn difference<'a>(old: &'a str, new: &'a str) -> &'a str {
    let same = |a: &mut dyn Iterator<Item = (char, char)>| -> usize {
        a.take_while(|(x, y)| x == y).map(|(x, _)| x.len_utf8()).sum()
    };
    let start = same(&mut old.chars().zip(new.chars()));
    let (old, new) = (&old[start..], &new[start..]);
    let end = same(&mut old.chars().rev().zip(new.chars().rev()));
    let (old, new) = (&old[..old.len() - end], &new[..new.len() - end]);
    if new.is_empty() { old } else { new }
}

/// See the [module's](self) description. 13 KB.
pub struct Narrator {
    /// The last picture, and the one that was spoken of last.
    now: Scene,
    said: Scene,
    words: Words,
    /// When the first and the last picture came that nobody has spoken of.
    waits: Option<(u64, u64)>,
}

impl Default for Narrator {
    fn default() -> Self {
        Self::new()
    }
}

/// Passes on what is drawn, and listens.
pub struct Heard<'a> {
    under: &'a mut dyn Surface,
    scene: &'a mut Scene,
}

impl Surface for Heard<'_> {
    fn size(&self) -> (i32, i32) {
        self.under.size()
    }
    fn write(&mut self, x: i32, y: i32, mask: u32, black: u32) {
        self.under.write(x, y, mask, black);
    }
    fn read(&self, x: i32, y: i32) -> u32 {
        self.under.read(x, y)
    }
    fn tell(&mut self, what: Told<'_>) {
        self.scene.hear(what);
    }
}

impl Narrator {
    #[must_use]
    pub const fn new() -> Self {
        Self { now: Scene::new(), said: Scene::new(), words: Words { text: [0; TEXT], len: 0 }, waits: None }
    }

    /// The surface for the next picture, which is drawn now.
    pub fn listen<'a>(&'a mut self, under: &'a mut dyn Surface, now: u64) -> Heard<'a> {
        self.now.clear();
        self.waits = Some((self.waits.map_or(now, |w| w.0), now));
        Heard { under, scene: &mut self.now }
    }

    /// When to call [`Narrator::say`], if nothing is drawn before.
    #[must_use]
    pub fn due(&self) -> Option<u64> {
        self.waits.map(|(first, last)| (last + CALM_MS).min(first + PATIENCE_MS))
    }

    /// Something of what it heard is still there.
    #[must_use]
    pub fn has_spoken(&self) -> bool {
        self.now.count + self.said.count + self.words.len > 0 || self.waits.is_some()
    }

    /// Forgets all it heard, in memory too: the device was locked, or nobody
    /// listens any more. What it hears next is new to it.
    pub fn forget(&mut self) {
        self.now.clear();
        self.said.clear();
        self.words.clear();
        self.waits = None;
        (self.now.asked, self.said.asked) = (None, None);
    }

    /// What it gave out has been passed on: it may have been a secret.
    pub fn wipe(&mut self) {
        self.words.clear();
    }

    /// What is to be said now, in place of all that is still being said. Then
    /// [`wipe`](Self::wipe) it.
    pub fn say(&mut self, now: u64, words: &Strings) -> Option<&str> {
        if self.due().is_none_or(|t| now < t) {
            return None;
        }
        self.waits = None;
        self.words.clear();
        self.news(words);
        match self.now.asked.take() {
            Some((letters, _)) => self.again(letters, words),
            None => self.screen(words),
        }
        self.now.clear_hidden();
        core::mem::swap(&mut self.now, &mut self.said);
        Some(self.words.str()).filter(|s| !s.is_empty())
    }

    fn news(&mut self, words: &Strings) {
        let (new, old) = (&self.now, &self.said);
        let is_news = |s: &Scene, p: &Piece| s.layers.get(usize::from(p.layer)).is_some_and(|l| l.opened.is_none());
        let known = |p: &Piece| old.all().iter().any(|q| is_news(old, q) && new.is_same(p, old, q));
        let mut places = [0; PIECES];
        for i in new.read(&mut places, |_, p| is_news(new, p) && !known(p)) {
            self.words.piece(new, &new.pieces[usize::from(*i)], words);
        }
    }

    /// What the owner asked for.
    fn again(&mut self, letters: bool, words: &Strings) {
        let new = &self.now;
        let Some((layer, top)) = new.top() else { return };
        let is_hidden = |p: &Piece| p.layer == layer && matches!(p.what, What::Hidden { .. });
        let is_apart = |p: &Piece| p.layer == layer && matches!(p.what, What::Hidden { apart: true, .. });
        let mut places = [0; PIECES];
        let focused = top.focus.map_or(&[][..], |at| new.focused(layer, at, &mut places));
        let mut others = [0; PIECES];
        let chosen = if focused.iter().any(|i| is_hidden(&new.pieces[usize::from(*i)])) {
            focused
        } else if new.all().iter().any(is_apart) {
            // With their names, which stand to the left.
            let names = |p: &Piece, q: &Piece| {
                is_apart(q) && p.at.x < q.at.x && (p.at.centre().y - q.at.centre().y).abs() <= LEVEL
            };
            let is_name = |p: &Piece| {
                p.layer == layer && matches!(p.what, What::Text { .. }) && new.all().iter().any(|q| names(p, q))
            };
            new.read(&mut others, |_, p| is_apart(p) || is_name(p))
        } else if focused.is_empty() {
            new.read(&mut others, |_, p| p.layer == layer)
        } else {
            focused
        };
        for p in chosen.iter().map(|i| &new.pieces[usize::from(*i)]) {
            // The name of something hidden is not what is asked for.
            let name = !is_hidden(p) && chosen.iter().any(|i| is_hidden(&new.pieces[usize::from(*i)]));
            self.words.slowly(new, p, letters && !name, words);
        }
    }

    fn screen(&mut self, words: &Strings) {
        let (new, old) = (&self.now, &self.said);
        let Some((layer, top)) = new.top() else { return };
        let was = old.top();
        let title = new.title(layer);
        let same_title = was.is_some_and(|(l, _)| match (title, old.title(l)) {
            (Some(a), Some(b)) => new.text(&new.pieces[a]) == old.text(&old.pieces[b]),
            (a, b) => a.is_none() && b.is_none(),
        });
        // A note has its first line for a title.
        let types = top.typing && was.is_some_and(|(_, w)| w.typing && w.opened == top.opened);
        let same_title = same_title || types;
        let since = |l: &Layer| l.opened.unwrap_or(0);
        let mut places = [0; PIECES];
        let focused = top.focus.map_or(&[][..], |at| new.focused(layer, at, &mut places));
        let out = &mut self.words;
        let mut say = |i: usize| out.piece(new, &new.pieces[i], words);

        let (is_new, is_old) =
            was.map_or((true, false), |(_, w)| (since(top) > since(w) || !same_title, since(top) < since(w)));
        if is_new && !is_old {
            title.into_iter().for_each(&mut say);
            focused.iter().map(|i| usize::from(*i)).filter(|i| Some(*i) != title).for_each(&mut say);
            let mut rest = [0; PIECES];
            let is_rest = |i: usize, p: &Piece| {
                p.layer == layer && Some(i) != title && !focused.iter().any(|f| usize::from(*f) == i)
            };
            new.read(&mut rest, is_rest).iter().for_each(|i| say(usize::from(*i)));
            return;
        }
        if is_old {
            let title = title.filter(|_| focused.is_empty());
            return focused.iter().map(|i| usize::from(*i)).chain(title).for_each(say);
        }
        // The same screen as before.
        let mut before = [0; PIECES];
        let old_focus = was.and_then(|(l, w)| Some((l, w.focus?)));
        let before = old_focus.map_or(&[][..], |(l, at)| old.focused(l, at, &mut before));
        let pair = |k: usize| Some((new.pieces.get(usize::from(*focused.get(k)?))?, before.get(k)));
        let same = |k: usize| {
            pair(k).is_some_and(|(a, b)| b.is_some_and(|b| new.is_same(a, old, &old.pieces[usize::from(*b)])))
        };
        let stayed = old_focus.map(|f| f.1) == top.focus;
        if top.typing && was.is_some_and(|w| w.1.typing) && stayed {
            // One line of a text changes at a time.
            let changed = (0..focused.len().max(before.len())).find(|k| !same(*k));
            let piece = |all: &[u8], k| all.get(k).copied().map(usize::from);
            if let Some(k) = changed {
                let a = piece(focused, k).map_or("", |i| new.text(&new.pieces[i]));
                let b = piece(before, k).map_or("", |i| old.text(&old.pieces[i]));
                let changed = difference(b, a);
                if !changed.trim().is_empty() {
                    out.add(changed, false);
                }
            }
        } else if stayed && focused.len() == before.len() && same(0) {
            (0..focused.len()).filter(|k| !same(*k)).for_each(|k| say(focused[k].into()));
        } else if !stayed || focused.len() != before.len() || (0..focused.len()).any(|k| !same(k)) {
            focused.iter().for_each(|i| say((*i).into()));
        }
    }
}

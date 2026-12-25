//! What all texts share: the clipboard and the way back.

use crate::edit::Edit;
use crate::string::{Str, TextBuf};

/// Room of the clipboard, and of the deleted text that can come back, in
/// bytes. Nothing larger can be cut or deleted at once: there is no "Save",
/// so what cannot be undone is not done.
pub const TEXT_ROOM: usize = 2048;
const STEPS: usize = 24;

/// One change: at `at`, `added` bytes took the place of `removed` bytes that
/// lie in [`TextTools::gone`].
#[derive(Clone, Copy, Debug, Default)]
struct Step {
    at: usize,
    added: usize,
    removed: usize,
}

/// The clipboard, and the last changes of the text that is being edited.
/// Whoever runs the screens owns one and lends it to each pass with
/// [`Ui::with_tools`](crate::Ui::with_tools).
#[derive(Clone, Debug)]
pub struct TextTools {
    pub clip: Str<TEXT_ROOM>,
    copies: u32,
    /// Whose changes these are, and how long that text was after the last.
    owner: u32,
    last_owner: u32,
    len: usize,
    steps: [Step; STEPS],
    count: usize,
    /// The removed bytes of all steps, one after the other.
    gone: Str<TEXT_ROOM>,
}

/// Why a change was refused. Nothing was changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refused {
    /// The text is full.
    NoRoom,
    /// More than [`TEXT_ROOM`] at once.
    TooLong,
}

impl Default for TextTools {
    fn default() -> Self {
        Self::new()
    }
}

impl TextTools {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            clip: Str::new(),
            copies: 0,
            owner: 0,
            last_owner: 0,
            len: 0,
            steps: [Step { at: 0, added: 0, removed: 0 }; STEPS],
            count: 0,
            gone: Str::new(),
        }
    }

    /// Forgets the changes of another text, and those that no longer fit
    /// because something else changed the text meanwhile.
    fn meet(&mut self, st: &mut Edit, buf: &dyn TextBuf) {
        if st.owner == 0 {
            self.last_owner = self.last_owner.wrapping_add(1).max(1);
            st.owner = self.last_owner;
        }
        if self.owner != st.owner || self.len != buf.text().len() {
            self.count = 0;
            self.gone.clear();
        }
        (self.owner, self.len) = (st.owner, buf.text().len());
    }

    fn forget_oldest(&mut self) {
        if self.count == 0 {
            return;
        }
        self.gone.splice(0..self.steps[0].removed, "");
        self.steps.copy_within(1..self.count, 0);
        self.count -= 1;
    }

    /// Replaces the selection by `s` so that it can be undone.
    ///
    /// # Errors
    /// Says why nothing was changed.
    pub fn replace(&mut self, st: &mut Edit, buf: &mut dyn TextBuf, s: &str) -> Result<(), Refused> {
        self.meet(st, buf);
        st.settle(buf.text());
        let r = st.selection();
        if r.len() > TEXT_ROOM {
            return Err(Refused::TooLong);
        }
        while self.count == STEPS || self.gone.len() + r.len() > TEXT_ROOM {
            self.forget_oldest();
        }
        let (kept, from) = (buf.text().get(r.clone()).unwrap_or(""), self.gone.len());
        let step = Step { at: r.start, added: s.len(), removed: kept.len() };
        self.gone.push_str(kept);
        if !st.insert(buf, s) {
            self.gone.splice(from..self.gone.len(), "");
            return Err(Refused::NoRoom);
        }
        self.len = buf.text().len();
        if !self.join(step, s, buf.text()) {
            self.steps[self.count] = step;
            self.count += 1;
        }
        Ok(())
    }

    /// Typing goes back word by word, and deleting key by key as one: adds a
    /// small step to the one before if they belong together.
    fn join(&mut self, step: Step, s: &str, text: &str) -> bool {
        let Some(last) = self.count.checked_sub(1).and_then(|i| self.steps.get_mut(i)) else { return false };
        let one = |s: &str| s.chars().count() == 1;
        if step.removed == 0 && one(s) && last.added > 0 && last.at + last.added == step.at {
            let before = text.get(..step.at).and_then(|t| t.chars().next_back());
            let new_word = before.is_some_and(|c| !c.is_alphanumeric()) && s.chars().all(char::is_alphanumeric);
            if new_word || s == "\n" {
                return false;
            }
            last.added += step.added;
            return true;
        }
        let start = self.gone.len() - step.removed;
        let key: Str<4> = self.gone.get(start..).filter(|k| one(k)).unwrap_or("").into();
        if step.added == 0 && last.added == 0 && !key.is_empty() && step.at + step.removed == last.at {
            // What was deleted later stands before what was deleted first.
            self.gone.splice(start..start + step.removed, "");
            self.gone.splice(start - last.removed..start - last.removed, &key);
            last.at = step.at;
            last.removed += step.removed;
            return true;
        }
        false
    }

    /// Takes the last change back and puts the caret there. False if there
    /// is none.
    pub fn undo(&mut self, st: &mut Edit, buf: &mut dyn TextBuf) -> bool {
        self.meet(st, buf);
        let Some(i) = self.count.checked_sub(1) else { return false };
        let step = self.steps[i];
        let from = self.gone.len() - step.removed;
        let ok = buf.splice(step.at..step.at + step.added, self.gone.get(from..).unwrap_or(""));
        self.gone.splice(from..self.gone.len(), "");
        self.count = i;
        if ok {
            st.set(step.at + step.removed, false);
        }
        self.len = buf.text().len();
        ok
    }

    /// Puts the selection on the clipboard.
    ///
    /// # Errors
    /// [`Refused::TooLong`] if it does not fit; the clipboard stays as it was.
    pub fn copy(&mut self, text: &str) -> Result<(), Refused> {
        if text.len() > TEXT_ROOM {
            return Err(Refused::TooLong);
        }
        // Something shorter must not leave the end of a password behind it.
        self.clip.wipe();
        self.clip.push_str(text);
        self.copies = self.copies.wrapping_add(1);
        Ok(())
    }

    /// Changes with every copy.
    #[must_use]
    pub fn copies(&self) -> u32 {
        self.copies
    }

    /// Overwrites the clipboard: it may have held a password.
    pub fn forget_clip(&mut self) {
        self.clip.wipe();
    }

    /// Overwrites what could have been undone, when the device locks.
    pub fn forget_steps(&mut self) {
        self.gone.wipe();
        (self.count, self.owner) = (0, 0);
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::edit::Move;
    use std::{string::String, vec::Vec};

    fn type_all(t: &mut TextTools, e: &mut Edit, b: &mut dyn TextBuf, s: &str) {
        for c in s.chars() {
            t.replace(e, b, c.encode_utf8(&mut [0; 4])).unwrap();
        }
    }

    #[test]
    fn typing_goes_back_word_by_word() {
        let (mut t, mut e, mut b) = (TextTools::new(), Edit::default(), Str::<64>::new());
        type_all(&mut t, &mut e, &mut b, "cold boots, größer");
        let mut seen = Vec::new();
        while t.undo(&mut e, &mut b) {
            seen.push(String::from(b.as_str()));
        }
        assert_eq!(seen, ["cold boots, ", "cold ", ""]);
    }

    #[test]
    fn deleted_text_comes_back_whole() {
        let (mut t, mut b) = (TextTools::new(), Str::<64>::from("one zwölf three"));
        let mut e = Edit::at("one zwölf".len());
        for _ in 0..4 {
            e.go(&b, Move::Left, true);
            t.replace(&mut e, &mut b, "").unwrap();
        }
        assert_eq!(b, "one z three");
        e.select_all(&b);
        t.replace(&mut e, &mut b, "x").unwrap();
        assert_eq!(b, "x");
        assert!(t.undo(&mut e, &mut b));
        assert_eq!(b, "one z three");
        assert!(t.undo(&mut e, &mut b));
        assert_eq!((b.as_str(), e.caret()), ("one zwölf three", "one zwölf".len()));
        assert!(!t.undo(&mut e, &mut b));
    }

    #[test]
    fn another_text_or_an_outside_change_ends_the_way_back() {
        let (mut t, mut a, mut b) = (TextTools::new(), Str::<8>::new(), Str::<8>::new());
        let (mut ea, mut eb) = (Edit::default(), Edit::default());
        type_all(&mut t, &mut ea, &mut a, "one");
        type_all(&mut t, &mut eb, &mut b, "two");
        assert!(!t.undo(&mut ea, &mut a));
        type_all(&mut t, &mut ea, &mut a, "!");
        a.push_str("??");
        assert!(!t.undo(&mut ea, &mut a));
        assert_eq!((a.as_str(), b.as_str()), ("one!??", "two"));
    }

    #[test]
    fn what_cannot_be_undone_is_refused() {
        let mut t = TextTools::new();
        let mut b = Str::<5000>::from(String::from_utf8(std::vec![b'a'; 3000]).unwrap().as_str());
        let mut e = Edit::default();
        e.select_all(&b);
        assert_eq!(t.replace(&mut e, &mut b, "x"), Err(Refused::TooLong));
        assert_eq!(b.len(), 3000);
        let mut b = Str::<4>::from("abcd");
        assert_eq!(t.replace(&mut Edit::at(1), &mut b, "x"), Err(Refused::NoRoom));
        assert_eq!(b, "abcd");
    }

    /// Any mixture of changes can be taken back, step by step, against a
    /// plain list of all earlier texts.
    #[test]
    fn random_changes_go_back_through_earlier_texts() {
        let mut seed = 7u32;
        let mut rnd = |n: usize| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as usize % n
        };
        for _ in 0..300 {
            let (mut t, mut b, mut e) = (TextTools::new(), Str::<96>::from("Grüße vom Pier"), Edit::at(5));
            let mut past = std::vec![String::from(b.as_str())];
            for _ in 0..rnd(60) {
                match rnd(6) {
                    0 => e.set(rnd(96), false),
                    1 => e.set(rnd(96), true),
                    2 => e.go(&b, Move::Left, true),
                    n => {
                        let s = ["", "a", "é", "two words", " ", "\n"][rnd(6)];
                        if n == 3 && e.selection().is_empty() {
                            e.go(&b, Move::Left, true);
                        }
                        if t.replace(&mut e, &mut b, s).is_ok() {
                            past.push(b.as_str().into());
                        }
                    }
                }
                e.settle(&b);
            }
            let mut n = 0;
            let mut at = past.len();
            while t.undo(&mut e, &mut b) {
                // Each step lands on an earlier text.
                at = past[..at].iter().rposition(|p| *p == b.as_str()).expect("an earlier text");
                e.settle(&b);
                n += 1;
            }
            assert!(
                n + 1 >= STEPS || at == 0 || at == past.len() || past[..=at].iter().all(|p| *p == past[at]),
                "{n} {at}"
            );
        }
    }
}

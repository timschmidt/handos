//! The caret and selection of a text being edited.

use crate::font::Font;
use crate::string::TextBuf;
use core::ops::Range;

/// Where the caret is, what is selected and which line is at the top. The
/// text itself lives in a [`TextBuf`]; positions are byte offsets, and any
/// that do not fit the text are pulled to the nearest character.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Edit {
    caret: usize,
    /// The selection's other end.
    anchor: usize,
    /// Start of the first visible line of a text area, or the first visible
    /// character of a field.
    pub(crate) top: usize,
    /// Column that up and down return to after a short line.
    goal: Option<i32>,
    /// The caret moved, so that the view must follow.
    pub(crate) follow: bool,
    /// Names this text in [`TextTools`](crate::TextTools); 0 at first.
    pub(crate) owner: u32,
    /// A finger rests on the text; its menu opens when it leaves.
    pub(crate) held: bool,
    /// A password: nothing of it goes to the clipboard or the undo steps.
    pub(crate) secret: bool,
    /// A screen reader does not say it by itself.
    pub(crate) unsaid: bool,
    /// `top` belongs to lines of large text.
    pub(crate) large: bool,
}

/// One move of the caret.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Move {
    Left,
    Right,
    WordLeft,
    WordRight,
    LineStart,
    LineEnd,
    Start,
    End,
}

impl Edit {
    /// The caret at the end of `text`.
    #[must_use]
    pub fn at_end(text: &str) -> Self {
        Self::at(text.len())
    }

    #[must_use]
    pub fn at(caret: usize) -> Self {
        Self { caret, anchor: caret, follow: true, ..Self::default() }
    }

    #[must_use]
    pub fn caret(&self) -> usize {
        self.caret
    }

    /// The selected bytes; empty when nothing is selected.
    #[must_use]
    pub fn selection(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    /// Pulls every position onto a character of `text`.
    pub fn settle(&mut self, text: &str) {
        self.caret = text.floor_char_boundary(self.caret);
        self.anchor = text.floor_char_boundary(self.anchor);
        self.top = text.floor_char_boundary(self.top);
    }

    /// Puts the caret at `to`; with `select` the other end stays.
    pub fn set(&mut self, to: usize, select: bool) {
        self.caret = to;
        if !select {
            self.anchor = to;
        }
        self.goal = None;
        self.follow = true;
    }

    pub fn select_all(&mut self, text: &str) {
        self.anchor = 0;
        self.caret = text.len();
        self.goal = None;
    }

    /// Selects the word around `at`.
    pub fn select_word(&mut self, text: &str, at: usize) {
        let at = text.floor_char_boundary(at);
        let (before, after) = text.split_at(at);
        let part = |c: char| !c.is_alphanumeric();
        self.anchor = before.rfind(part).map_or(0, |i| i + before[i..].chars().next().map_or(1, char::len_utf8));
        self.caret = after.find(part).map_or(text.len(), |i| at + i);
        self.goal = None;
    }

    /// Replaces the selection, or inserts at the caret. False if the text is
    /// full.
    pub fn insert(&mut self, buf: &mut dyn TextBuf, s: &str) -> bool {
        self.settle(buf.text());
        let r = self.selection();
        let at = r.start + s.len();
        let ok = buf.splice(r, s);
        if ok {
            self.set(at, false);
        }
        ok
    }

    /// Deletes the selection, or the character before the caret. False if
    /// there is nothing to delete.
    pub fn backspace(&mut self, buf: &mut dyn TextBuf) -> bool {
        self.settle(buf.text());
        if self.selection().is_empty() {
            self.caret = moved(buf.text(), self.caret, Move::Left);
        }
        !self.selection().is_empty() && self.insert(buf, "")
    }

    /// Deletes the selection, or the character behind the caret. False if
    /// there is nothing to delete.
    pub fn delete(&mut self, buf: &mut dyn TextBuf) -> bool {
        self.settle(buf.text());
        if self.selection().is_empty() {
            self.caret = moved(buf.text(), self.caret, Move::Right);
        }
        !self.selection().is_empty() && self.insert(buf, "")
    }

    /// Moves the caret. Without `select`, a selection first collapses to the
    /// side of the move.
    pub fn go(&mut self, text: &str, m: Move, select: bool) {
        self.settle(text);
        let sel = self.selection();
        let to = match m {
            Move::Left if !select && !sel.is_empty() => sel.start,
            Move::Right if !select && !sel.is_empty() => sel.end,
            _ => moved(text, self.caret, m),
        };
        self.set(to, select);
    }

    /// Moves by lines of a column `w` pixels wide, `n` down or `-n` up.
    /// False if the caret was on the first or last line already.
    pub fn go_lines(&mut self, text: &str, font: &Font, w: i32, n: i32, select: bool) -> bool {
        self.settle(text);
        let mut line = line_of(text, font, w, self.caret);
        let goal = self.goal.unwrap_or_else(|| {
            font.width(text.get(line.clone()).unwrap_or("").get(..self.caret - line.start).unwrap_or(""))
        });
        let first = line.start;
        for _ in 0..n.unsigned_abs() {
            let next =
                if n > 0 { line_after(text, font, w, line.start) } else { line_before(text, font, w, line.start) };
            let Some(l) = next else { break };
            line = l;
        }
        if line.start == first {
            return false;
        }
        self.set(line.start + column(text.get(line).unwrap_or(""), font, goal), select);
        self.goal = Some(goal);
        true
    }
}

/// The byte in `line` whose left edge is nearest to `x`.
#[must_use]
pub fn column(line: &str, font: &Font, x: i32) -> usize {
    let mut pen = 0;
    for (i, c) in line.char_indices() {
        let a = font.advance(c);
        if x < pen + (a + 1) / 2 {
            return i;
        }
        pen += a;
    }
    line.len()
}

fn moved(text: &str, at: usize, m: Move) -> usize {
    let (before, after) = text.split_at(text.floor_char_boundary(at));
    let at = before.len();
    match m {
        Move::Left => before.char_indices().next_back().map_or(0, |(i, _)| i),
        Move::Right => at + after.chars().next().map_or(0, char::len_utf8),
        Move::WordLeft => {
            let t = before.trim_end_matches(|c: char| !c.is_alphanumeric());
            t.char_indices().rev().take_while(|(_, c)| c.is_alphanumeric()).last().map_or(0, |(i, _)| i)
        }
        Move::WordRight => {
            let t = after.trim_start_matches(|c: char| !c.is_alphanumeric());
            text.len() - t.trim_start_matches(char::is_alphanumeric).len()
        }
        Move::LineStart => before.rfind('\n').map_or(0, |i| i + 1),
        Move::LineEnd => at + after.find('\n').unwrap_or(after.len()),
        Move::Start => 0,
        Move::End => text.len(),
    }
}

/// The lines of the paragraph that holds byte `at`, as shown in a column of
/// `w` pixels.
fn paragraph<'t>(text: &'t str, font: &'t Font, w: i32, at: usize) -> impl Iterator<Item = Range<usize>> + 't {
    let mut next = Some(moved(text, at, Move::LineStart));
    let end = moved(text, at, Move::LineEnd);
    core::iter::from_fn(move || {
        let start = next.filter(|s| *s <= end)?;
        let (n, more) = font.break_line(text.get(start..end)?, w);
        next = more.map(|m| start + m);
        Some(start..start + n)
    })
}

/// The shown line that holds byte `at`.
pub(crate) fn line_of(text: &str, font: &Font, w: i32, at: usize) -> Range<usize> {
    paragraph(text, font, w, at).take_while(|l| l.start <= at).last().unwrap_or(0..0)
}

/// The shown line after the one that starts at `start`.
pub(crate) fn line_after(text: &str, font: &Font, w: i32, start: usize) -> Option<Range<usize>> {
    let (_, next) = font.break_line(text.get(start..)?, w);
    let start = start + next?;
    let (n, _) = font.break_line(text.get(start..)?, w);
    Some(start..start + n)
}

/// The shown line before the one that starts at `start`.
pub(crate) fn line_before(text: &str, font: &Font, w: i32, start: usize) -> Option<Range<usize>> {
    let before = start.checked_sub(1)?;
    Some(line_of(text, font, w, text.floor_char_boundary(before)))
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::font::UI;
    use crate::string::Str;
    use std::vec::Vec;

    #[test]
    fn typing_selecting_and_deleting() {
        let mut t = Str::<32>::from("cold boots");
        let mut e = Edit::at_end(&t);
        assert!(e.insert(&mut t, "-7"));
        e.go(&t, Move::WordLeft, false);
        e.go(&t, Move::Left, true);
        assert_eq!(&t[e.selection()], "-");
        assert!(e.insert(&mut t, "é"));
        assert_eq!(t, "cold bootsé7");
        assert!(e.backspace(&mut t));
        e.select_word(&t, 7);
        assert_eq!(&t[e.selection()], "boots7");
        assert!(e.backspace(&mut t));
        assert_eq!(t, "cold ");
        e.go(&t, Move::Start, false);
        assert!(!e.backspace(&mut t));
        assert!(e.delete(&mut t));
        assert_eq!((t.as_str(), e.caret()), ("old ", 0));
        e.go(&t, Move::End, true);
        assert!(e.delete(&mut t), "the selection goes as with Backspace");
        assert_eq!(t, "");
        assert!(!e.delete(&mut t));
        let mut t = Str::<8>::from("aéb");
        let mut e = Edit::at(1);
        assert!(e.delete(&mut t));
        assert_eq!((t.as_str(), e.caret()), ("ab", 1));
    }

    #[test]
    fn a_full_text_refuses_more() {
        let mut t = Str::<4>::from("abcd");
        let mut e = Edit::at(2);
        assert!(!e.insert(&mut t, "x"));
        assert_eq!((t.as_str(), e.caret()), ("abcd", 2));
    }

    /// Lines found from any byte agree with breaking the whole text once.
    #[test]
    fn lines_agree_with_breaking_from_the_start() {
        let text =
            "The case detunes it: measure with the lid on.\n\nAsk Sam for the analyser, überlangesWortOhneEnde\n";
        for w in [30, 77, 120, 300] {
            let mut all: Vec<Range<usize>> = Vec::new();
            let mut at = Some(0);
            while let Some(s) = at {
                let (n, next) = UI.break_line(&text[s..], w);
                all.push(s..s + n);
                at = next.map(|k| s + k);
            }
            for (i, l) in all.iter().enumerate() {
                assert_eq!(line_of(text, &UI, w, l.start), *l);
                assert_eq!(line_after(text, &UI, w, l.start), all.get(i + 1).cloned());
                assert_eq!(line_before(text, &UI, w, l.start), i.checked_sub(1).map(|i| all[i].clone()));
            }
            // Down through all lines and up again keeps the column.
            let mut e = Edit::at(2);
            let mut n = 1;
            while e.go_lines(text, &UI, w, 1, false) {
                n += 1;
            }
            assert_eq!(n, all.len());
            while e.go_lines(text, &UI, w, -1, false) {}
            assert_eq!(e.caret(), 2);
        }
    }

    /// No position, however wrong, may break an edit.
    #[test]
    fn wrong_positions_are_pulled_into_the_text() {
        for i in 0..12 {
            let mut t = Str::<16>::from("é€ß");
            let mut e = Edit::at(i);
            e.anchor = 11 - i;
            e.go(&t, Move::Right, true);
            assert!(e.insert(&mut t, "x"));
            e.select_word(&t, i);
            e.go_lines(&t, &UI, 10, 1, false);
        }
    }
}

//! The editor: the text with a caret, a selection, undo and marks. How it
//! helps while typing is in [`assist`](crate::assist).

use core::ops::Range;

use hand_term::width;

use crate::assist::{Assist, Helpers};
use crate::lex::{Lexer, State};
use crate::log::Log;
use crate::text::{Full, Line, Text};
use crate::undo::{Journal, Spot};

/// Marks that are kept, normally the errors of the last run.
pub const MARKS: usize = 32;
/// Bytes that typing leaves free, so that one key never stops half way.
pub const RESERVE: usize = 256;
/// Bytes the lexer goes over at a key press at most. The rest waits for
/// [`Editor::work`].
pub(crate) const LEX_NOW: usize = 4096;
/// Columns to the next stop of a tab.
pub(crate) const TAB: usize = 4;

/// The memory of an editor, meant for PSRAM.
pub struct Memory<'m> {
    /// The largest text.
    pub text: &'m mut [u8],
    /// The largest number of lines.
    pub lines: &'m mut [Line],
    /// Steps to undo; a word typed costs its letters and 25 bytes.
    pub undo: &'m mut [u8],
    /// Changes since the last [`Project::flush`](crate::project::Project::flush), 1 to 4 KB.
    /// May be empty without a project.
    pub log: &'m mut [u8],
}

/// A place that is underlined, such as an error. It moves with the text.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Mark {
    pub start: usize,
    pub end: usize,
    /// For the caller, such as the number of the message.
    pub tag: u16,
}

/// The parts of an editor that change with every change of the text.
pub(crate) struct Core<'m> {
    pub text: Text<'m>,
    pub log: Log<'m>,
    marks: [Mark; MARKS],
    mark_count: usize,
    /// The lexer's states are right up to the first line. Behind the second,
    /// each fits to the one before it, but the first of them may be wrong.
    stale: Option<(usize, usize)>,
    pub helpers: Helpers,
    pub revision: u32,
}

impl Core<'_> {
    pub fn change(&mut self, r: Range<usize>, new: &str) -> Result<(), Full> {
        let line = self.text.line_of(r.start);
        let (gone, came) = self.text.replace(r.clone(), new)?;
        let (old, len) = (r.len(), new.len());
        self.log.add(r.start, old, new);
        for m in &mut self.marks[..self.mark_count] {
            m.start = moved(m.start, r.start, old, len, true);
            m.end = moved(m.end, r.start, old, len, false).max(m.start);
        }
        self.helpers.moved(&r, len);
        self.revision = self.revision.wrapping_add(1);
        self.stale = Some(match self.stale {
            None => (line, line + came),
            Some((from, to)) => {
                let to = if to > line { (to.max(line + gone) - gone + came).max(line + came) } else { line + came };
                (from.min(line), to)
            }
        });
        Ok(())
    }

    pub fn is_stale(&self) -> bool {
        self.stale.is_some()
    }

    /// Goes on with the lexer for about `budget` bytes, or to `line`.
    pub fn lex(&mut self, mut budget: usize, line: usize) {
        while let Some((from, to)) = self.stale {
            if from >= line || budget == 0 {
                return;
            }
            let state = Lexer::line(&self.text, from).after_line();
            let next = from + 1;
            if next >= self.text.lines() || from >= to && self.text.state(next) == state {
                self.stale = None;
                return;
            }
            self.text.set_state(next, state);
            self.stale = Some((next, to.max(next)));
            budget = budget.saturating_sub(self.text.end(from) - self.text.start(from) + 8);
        }
    }
}

/// Where a position goes when `old` bytes at `at` become `new` ones. `push`:
/// what is put exactly there goes before it.
pub(crate) fn moved(p: usize, at: usize, old: usize, new: usize, push: bool) -> usize {
    if p < at || p == at && (old > 0 || !push) {
        p
    } else if p >= at + old {
        p - old + new
    } else {
        at
    }
}

/// What the last command was, to join keys to one step.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Type,
    Erase,
    Other,
}

/// A move of the caret.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Move {
    Left,
    Right,
    /// Lines of the text. For rows on the screen see [`View::go`](crate::View::go).
    Up,
    Down,
    WordLeft,
    WordRight,
    /// To the first letter of the line, then to its very start.
    LineStart,
    LineEnd,
    /// To the empty line before or after this part of the text.
    BlockUp,
    BlockDown,
    /// To the other bracket, or to the one that is open here.
    Bracket,
    Start,
    End,
}

pub struct Editor<'m> {
    pub(crate) core: Core<'m>,
    pub(crate) journal: Journal<'m>,
    pub(crate) anchor: usize,
    pub(crate) caret: usize,
    goal: Option<usize>,
    /// Anchor and caret for the undo step that begins with the next change.
    spot: Option<Spot>,
    kind: Kind,
    /// Where the last command left the caret.
    rest: usize,
    /// Columns of one level.
    pub indent: usize,
    pub assist: Assist,
}

impl<'m> Editor<'m> {
    /// `None` without memory for a line.
    pub fn new(m: Memory<'m>) -> Option<Editor<'m>> {
        Some(Editor {
            core: Core {
                text: Text::new(m.text, m.lines)?,
                log: Log::new(m.log),
                marks: [Mark::default(); MARKS],
                mark_count: 0,
                stale: None,
                helpers: Helpers::default(),
                revision: 0,
            },
            journal: Journal::new(m.undo),
            anchor: 0,
            caret: 0,
            goal: None,
            spot: None,
            kind: Kind::Other,
            rest: 0,
            indent: 4,
            assist: Assist::default(),
        })
    }

    pub fn text(&self) -> &Text<'m> {
        &self.core.text
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    /// Line and column of the caret, from 0. Wide characters are two columns.
    pub fn place(&self) -> (usize, usize) {
        let line = self.text().line_of(self.caret);
        (line, self.column(self.caret))
    }

    /// The selected bytes; empty when nothing is selected.
    pub fn selection(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    /// Changes with every change of the text.
    pub fn revision(&self) -> u32 {
        self.core.revision
    }

    /// Differs from what was loaded or saved.
    pub fn is_modified(&self) -> bool {
        !self.journal.is_saved()
    }

    /// The text as it is now is safely stored.
    pub fn set_saved(&mut self) {
        self.journal.set_saved();
        self.kind = Kind::Other;
    }

    // Loading.

    /// Empties everything, for another file.
    pub fn clear(&mut self) {
        let len = self.text().len();
        // Nothing can fail when nothing is added.
        _ = self.core.change(0..len, "");
        self.core.text.set_state(0, State::START);
        self.core.stale = None;
        self.core.mark_count = 0;
        self.core.helpers = Helpers::default();
        self.core.log.clear();
        (self.anchor, self.caret, self.rest) = (0, 0, 0);
        self.reset_history(true);
    }

    pub(crate) fn reset_history(&mut self, saved: bool) {
        self.journal.clear(saved);
        self.kind = Kind::Other;
        self.goal = None;
    }

    /// Adds a part of a file at the end, without a step to undo. Carriage
    /// returns are left out.
    pub fn load(&mut self, part: &str) -> Result<(), Full> {
        for s in part.split_inclusive('\r') {
            let len = self.text().len();
            self.core.change(len..len, s.trim_end_matches('\r'))?;
        }
        self.core.log.clear();
        Ok(())
    }

    // Changes.

    /// Begins a command. Keys of one kind that follow each other are one step.
    pub(crate) fn begin(&mut self, kind: Kind) {
        let joins = kind != Kind::Other
            && kind == self.kind
            && self.caret == self.anchor
            && self.caret == self.rest
            && !self.journal.is_saved()
            && !self.journal.can_redo()
            && self.journal.can_undo();
        self.spot = (!joins).then_some((self.anchor, self.caret));
        self.kind = kind;
        self.goal = None;
    }

    /// The next change begins a new step even if it is of the same kind.
    pub(crate) fn part(&mut self) {
        self.kind = Kind::Other;
    }

    /// Letters typed next belong to the step that just ended.
    pub(crate) fn goes_on_typing(&mut self) {
        self.kind = Kind::Type;
    }

    pub(crate) fn finish(&mut self) {
        self.spot = None;
        self.rest = self.caret;
        self.journal.settle((self.anchor, self.caret));
    }

    /// One replacement of the present step. The caret does not follow.
    pub(crate) fn apply(&mut self, r: Range<usize>, new: &str) -> Result<(), Full> {
        let r = self.text().floor(r.start)..self.text().floor(r.end.max(r.start));
        if r.is_empty() && new.is_empty() {
            return Ok(());
        }
        if !self.text().fits(&r, new) {
            return Err(Full);
        }
        let old = self.core.text.bytes(r.clone());
        if self.spot.is_some() || !self.journal.extend(&r, old, new.as_bytes()) {
            self.journal.push(self.spot.take(), r.start, old, new.as_bytes());
        }
        self.core.change(r, new)
    }

    /// [`Full`] unless one key's worth of text fits.
    pub(crate) fn reserve(&self) -> Result<(), Full> {
        let (bytes, lines) = self.text().room();
        if bytes < RESERVE || lines < 4 { Err(Full) } else { Ok(()) }
    }

    /// Puts text in place of the selection, as it is: for pasting.
    pub fn insert(&mut self, s: &str) -> Result<(), Full> {
        let mut r = self.selection();
        // All or nothing, as it goes in by parts.
        if !self.text().fits(&r, s) {
            return Err(Full);
        }
        self.begin(Kind::Other);
        let mut at = r.start;
        for part in s.split('\r') {
            self.apply(r, part)?;
            at += part.len();
            r = at..at;
        }
        self.set_caret(at);
        self.finish();
        Ok(())
    }

    /// Replaces any range, for example to put in a completed name. The caret
    /// goes behind it.
    pub fn replace(&mut self, r: Range<usize>, s: &str) -> Result<(), Full> {
        self.begin(Kind::Other);
        let start = self.text().floor(r.start);
        let done = self.apply(r, s);
        if done.is_ok() {
            self.set_caret(start + s.len());
        }
        self.finish();
        done
    }

    pub(crate) fn set_caret(&mut self, at: usize) {
        (self.caret, self.anchor) = (at, at);
    }

    /// Deletes a range as one key does.
    pub(crate) fn erase(&mut self, r: Range<usize>) {
        self.begin(Kind::Erase);
        let start = r.start;
        _ = self.apply(r, "");
        self.set_caret(start);
        self.finish();
    }

    /// Deletes the selection, or the character behind the caret.
    pub fn delete(&mut self) {
        let mut r = self.selection();
        if r.is_empty() {
            r.end = self.text().next(r.end);
        }
        self.erase(r);
    }

    pub fn delete_word_left(&mut self) {
        let mut r = self.selection();
        if r.is_empty() {
            r.start = self.word_left(r.start);
        }
        self.erase(r);
    }

    pub fn delete_word_right(&mut self) {
        let mut r = self.selection();
        if r.is_empty() {
            r.end = self.word_right(r.end);
        }
        self.erase(r);
    }

    /// Deletes the lines of the selection.
    pub fn delete_lines(&mut self) {
        let lines = self.selected_lines();
        let mut r = self.text().start(lines.start)..self.text().start(lines.end);
        if lines.end == self.text().lines() {
            r = r.start.saturating_sub(1)..self.text().len();
        }
        self.part();
        self.erase(r);
        self.part();
    }

    /// Undoes the last step. False if there is none.
    pub fn undo(&mut self) -> bool {
        self.goal = None;
        let mut any = false;
        while let Some(r) = self.journal.back() {
            any = true;
            let old = str::from_utf8(self.journal.bytes(r.old.clone())).unwrap_or("");
            // It fitted before.
            _ = self.core.change(r.at..r.at + r.new.len(), old);
            if r.first {
                (self.anchor, self.caret) = r.before;
                break;
            }
        }
        self.kind = Kind::Other;
        self.settle();
        any
    }

    pub fn redo(&mut self) -> bool {
        self.goal = None;
        let mut any = false;
        let mut after = (self.anchor, self.caret);
        while let Some(r) = self.journal.forward(any) {
            any = true;
            let new = str::from_utf8(self.journal.bytes(r.new.clone())).unwrap_or("");
            _ = self.core.change(r.at..r.at + r.old.len(), new);
            if r.first {
                after = r.after;
            }
        }
        (self.anchor, self.caret) = after;
        self.kind = Kind::Other;
        self.settle();
        any
    }

    pub fn can_undo(&self) -> bool {
        self.journal.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.journal.can_redo()
    }

    /// Pulls the caret into the text.
    fn settle(&mut self) {
        self.caret = self.text().floor(self.caret);
        self.anchor = self.text().floor(self.anchor);
    }

    /// The typing so far is a step of its own: after a pause.
    pub fn pause(&mut self) {
        self.part();
    }

    // Lines.

    /// The lines that the selection touches.
    pub fn selected_lines(&self) -> Range<usize> {
        let r = self.selection();
        let (first, mut last) = (self.text().line_of(r.start), self.text().line_of(r.end));
        // A selection up to the start of a line does not mean that line.
        if last > first && r.end == self.text().start(last) {
            last -= 1;
        }
        first..last + 1
    }

    /// The first position in a line that is not a blank.
    pub(crate) fn first_letter(&self, line: usize) -> usize {
        let (mut at, end) = (self.text().start(line), self.text().end(line));
        while at < end && matches!(self.text().byte(at), b' ' | b'\t') {
            at += 1;
        }
        at
    }

    pub(crate) fn is_blank(&self, line: usize) -> bool {
        self.first_letter(line) == self.text().end(line)
    }

    /// Changes the start of every selected line, from the last to the first.
    /// `f` gives the place, the bytes to remove there, and what to put.
    fn each_line(
        &mut self,
        grow: usize,
        f: impl Fn(&Self, usize) -> Option<(Range<usize>, &'static str)>,
    ) -> Result<(), Full> {
        let lines = self.selected_lines();
        if lines.len() * grow > self.text().room().0 {
            return Err(Full);
        }
        self.begin(Kind::Other);
        // What is put where a selection begins belongs to it.
        let push = self.anchor == self.caret;
        for line in lines.rev() {
            if let Some((r, new)) = f(self, line) {
                self.apply(r.clone(), new)?;
                self.anchor = moved(self.anchor, r.start, r.len(), new.len(), push);
                self.caret = moved(self.caret, r.start, r.len(), new.len(), push);
            }
        }
        self.finish();
        Ok(())
    }

    /// Moves the lines of the selection one level to the right.
    pub fn indent(&mut self) -> Result<(), Full> {
        let step = spaces(self.indent);
        let one = self.anchor == self.caret;
        self.each_line(step.len(), |e, line| {
            let at = e.text().start(line);
            (one || !e.is_blank(line)).then_some((at..at, step))
        })
    }

    /// And to the left.
    pub fn outdent(&mut self) {
        let step = self.indent;
        // Nothing is added, so nothing can fail.
        _ = self.each_line(0, |e, line| {
            let at = e.text().start(line);
            let mut n = 0;
            while n < step && e.text().byte(at + n) == b' ' {
                n += 1;
            }
            if n == 0 && e.text().byte(at) == b'\t' {
                n = 1;
            }
            (n > 0).then_some((at..at + n, ""))
        });
    }

    /// Makes comments of the selected lines, or code if all are comments.
    pub fn toggle_comment(&mut self) -> Result<(), Full> {
        let lines = self.selected_lines();
        let is_comment = |e: &Self, line| {
            let at = e.first_letter(line);
            e.text().is_at(at, "//") && !matches!(e.text().byte(at + 2), b'/' | b'!')
        };
        let mut filled = lines.clone().filter(|&l| !self.is_blank(l)).peekable();
        let any = filled.peek().is_some();
        let mut left = usize::MAX;
        let mut all = any;
        for line in filled {
            left = left.min(self.first_letter(line) - self.text().start(line));
            all &= is_comment(self, line);
        }
        if all {
            return self.each_line(0, |e, line| {
                let at = e.first_letter(line);
                let n = if e.text().byte(at + 2) == b' ' { 3 } else { 2 };
                (!e.is_blank(line)).then_some((at..at + n, ""))
            });
        }
        self.each_line(3, |e, line| {
            let at = if any { e.text().start(line) + left } else { e.first_letter(line) };
            (!any || !e.is_blank(line)).then_some((at..at, "// "))
        })
    }

    // Moving.

    /// Columns between the start of the line and `at`.
    pub fn column(&self, at: usize) -> usize {
        let start = self.text().start(self.text().line_of(at));
        let mut col = 0;
        for c in self.text().parts(start..at).into_iter().flat_map(str::chars) {
            col += columns(c, col);
        }
        col
    }

    /// The position in a line that is nearest to a column.
    pub fn at_column(&self, line: usize, col: usize) -> usize {
        let (mut at, mut x) = (self.text().start(line), 0);
        for c in self.text().parts(at..self.text().end(line)).into_iter().flat_map(str::chars) {
            let w = columns(c, x);
            if x + w > col {
                break;
            }
            x += w;
            at += c.len_utf8();
        }
        at
    }

    pub fn go(&mut self, m: Move, select: bool) {
        let selected = self.selection();
        let goal = self.goal;
        let to = match m {
            // Without shift, an arrow goes to that end of the selection.
            Move::Left if !select && !selected.is_empty() => selected.start,
            Move::Right if !select && !selected.is_empty() => selected.end,
            Move::Left => self.text().prev(self.caret),
            Move::Right => self.text().next(self.caret),
            Move::Up | Move::Down => {
                let line = self.text().line_of(self.caret);
                let col = goal.unwrap_or_else(|| self.column(self.caret));
                let to = match m {
                    Move::Up if line == 0 => 0,
                    Move::Up => self.at_column(line - 1, col),
                    _ if line + 1 == self.text().lines() => self.text().len(),
                    _ => self.at_column(line + 1, col),
                };
                self.go_to(to, select);
                self.goal = Some(col);
                return;
            }
            Move::WordLeft => self.word_left(self.caret),
            Move::WordRight => self.word_right(self.caret),
            Move::LineStart => {
                let line = self.text().line_of(self.caret);
                let letter = self.first_letter(line);
                if self.caret == letter { self.text().start(line) } else { letter }
            }
            Move::LineEnd => self.text().end(self.text().line_of(self.caret)),
            Move::BlockUp => {
                let mut line = self.text().line_of(self.caret);
                while line > 0 && self.is_blank(line) {
                    line -= 1;
                }
                while line > 0 && !self.is_blank(line) {
                    line -= 1;
                }
                self.text().start(line)
            }
            Move::BlockDown => {
                let mut line = self.text().line_of(self.caret);
                let last = self.text().lines() - 1;
                while line < last && self.is_blank(line) {
                    line += 1;
                }
                while line < last && !self.is_blank(line) {
                    line += 1;
                }
                if self.is_blank(line) { self.text().start(line) } else { self.text().len() }
            }
            Move::Bracket => match self.partner(usize::MAX) {
                Some(p) if self.caret <= p.0 + 1 && self.caret >= p.0 => p.1,
                Some(p) => p.0,
                None => self.enclosing(self.caret, usize::MAX).unwrap_or(self.caret),
            },
            Move::Start => 0,
            Move::End => self.text().len(),
        };
        self.go_to(to, select);
    }

    /// Puts the caret somewhere; with `select` the other end stays.
    pub fn go_to(&mut self, at: usize, select: bool) {
        self.caret = self.text().floor(at);
        if !select {
            self.anchor = self.caret;
        }
        self.goal = None;
        self.kind = Kind::Other;
    }

    /// To a line and column, both from 0.
    pub fn go_line(&mut self, line: usize, col: usize) {
        let line = line.min(self.text().lines() - 1);
        self.go_to(self.at_column(line, col), false);
    }

    pub(crate) fn goal(&self) -> Option<usize> {
        self.goal
    }

    pub(crate) fn set_goal(&mut self, col: usize) {
        self.goal = Some(col);
    }

    pub(crate) fn word_left(&self, mut at: usize) -> usize {
        while self.text().char_before(at).is_some_and(char::is_whitespace) {
            at = self.text().prev(at);
        }
        let kind = self.text().char_before(at).map(is_word);
        while self.text().char_before(at).is_some_and(|c| Some(is_word(c)) == kind && !c.is_whitespace()) {
            at = self.text().prev(at);
        }
        at
    }

    pub(crate) fn word_right(&self, mut at: usize) -> usize {
        let kind = self.text().char_at(at).map(is_word);
        while self.text().char_at(at).is_some_and(|c| Some(is_word(c)) == kind && !c.is_whitespace()) {
            at = self.text().next(at);
        }
        while self.text().char_at(at).is_some_and(char::is_whitespace) {
            at = self.text().next(at);
        }
        at
    }

    /// The name that `at` is in or behind.
    pub fn word_at(&self, at: usize) -> Range<usize> {
        let (mut start, mut end) = (at, at);
        while self.text().char_before(start).is_some_and(is_word) {
            start = self.text().prev(start);
        }
        while self.text().char_at(end).is_some_and(is_word) {
            end = self.text().next(end);
        }
        start..end
    }

    pub fn select(&mut self, r: Range<usize>) {
        self.go_to(r.start, false);
        self.go_to(r.end, true);
    }

    pub fn select_all(&mut self) {
        self.select(0..self.text().len());
    }

    pub fn select_line(&mut self) {
        let lines = self.selected_lines();
        self.select(self.text().start(lines.start)..self.text().start(lines.end));
    }

    /// Selects the word, then what is between the brackets around it, then
    /// with them, and so on.
    pub fn select_more(&mut self) {
        let now = self.selection();
        let word = self.word_at(self.caret);
        if now.is_empty() && !word.is_empty() {
            return self.select(word);
        }
        let around =
            self.enclosing(now.start, usize::MAX).and_then(|open| Some((open, self.close_of(open, usize::MAX)?)));
        match around {
            Some((open, close)) if now == (open + 1..close) => self.select(open..close + 1),
            Some((open, close)) if close >= now.end => self.select(open + 1..close),
            _ => self.select_all(),
        }
    }

    // Marks.

    /// Replaces all marks; those after the first [`MARKS`] are dropped.
    pub fn set_marks(&mut self, marks: impl IntoIterator<Item = Mark>) {
        self.core.mark_count = 0;
        for m in marks.into_iter().take(MARKS) {
            let (start, end) = (self.text().floor(m.start), self.text().floor(m.end));
            self.core.marks[self.core.mark_count] = Mark { start, end: end.max(start), ..m };
            self.core.mark_count += 1;
        }
    }

    pub fn marks(&self) -> &[Mark] {
        &self.core.marks[..self.core.mark_count]
    }

    /// The next mark behind the caret, or the first.
    pub fn go_next_mark(&mut self) -> Option<Mark> {
        let next = self.marks().iter().filter(|m| m.start > self.caret).min_by_key(|m| m.start);
        let m = *next.or_else(|| self.marks().iter().min_by_key(|m| m.start))?;
        self.go_to(m.start, false);
        Some(m)
    }

    // Work that can wait.

    /// Goes on with what a key press left undone, for about `budget` bytes of
    /// text (4096 take about a millisecond). True when all is done. Call it
    /// while no key is waiting, and update the view when it was not done.
    pub fn work(&mut self, budget: usize) -> bool {
        self.core.lex(budget, usize::MAX);
        if self.core.is_stale() {
            return false;
        }
        // The next key finds the gap where it needs it.
        if self.text().gap_from(self.caret) > 0 {
            let at = self.caret;
            self.core.text.near(at, budget);
        }
        self.text().gap_from(self.caret) == 0
    }

    /// Makes the states right down to a line, if that is not far.
    pub(crate) fn lex_to(&mut self, line: usize) {
        self.core.lex(LEX_NOW, line);
    }
}

/// Part of a name.
pub(crate) fn is_word(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

/// Columns of a character at column `x`.
pub(crate) fn columns(c: char, x: usize) -> usize {
    match c {
        '\t' => TAB - x % TAB,
        // Control characters are shown as one cell, marks as none.
        c => width(c).unwrap_or(1).into(),
    }
}

/// So many spaces, at most 64.
pub(crate) fn spaces(n: usize) -> &'static str {
    const BLANK: &str = "                                                                ";
    &BLANK[..n.min(BLANK.len())]
}

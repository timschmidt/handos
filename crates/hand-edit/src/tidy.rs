//! Puts a file in order without joining or dividing lines.

use crate::edit::{Editor, Kind, spaces};
use crate::lex::{Class, Lexer, Token};
use crate::text::Full;

/// Brackets inside each other whose indentation is remembered.
const DEEPEST: usize = 48;

impl Editor<'_> {
    /// Sets the indentation by the brackets, takes blanks away at the ends of
    /// lines, and leaves one of several empty lines. The user's line breaks
    /// stay, and so does everything within a line. One step to undo.
    ///
    /// Takes time for the whole text; it is for a menu, not for a key.
    pub fn tidy(&mut self) -> Result<(), Full> {
        while !self.work(usize::MAX) {}
        self.part();
        self.begin(Kind::Other);
        self.set_caret(self.caret);
        // The caret stays at its letter.
        let mut own = self.text().line_of(self.caret);
        let from_end = self.last_letter(own).saturating_sub(self.caret);
        // Indentation of the lines that opened a bracket.
        let mut open = [0; DEEPEST];
        let mut depth = 0;
        // Of the statement that lines with a dot belong to.
        let mut base = 0;
        // The line above ended in an operator, and it was the first.
        let mut goes_on = false;
        let mut blank = true;
        let mut line = 0;
        let mut done = Ok(());
        while line < self.text().lines() && done.is_ok() {
            let start = self.text().start(line);
            let first = self.first_letter(line);
            let code = Lexer::line(self.text(), line).state().is_code();
            if code && self.is_blank(line) {
                if blank && line + 1 < self.text().lines() {
                    done = self.apply(start..self.text().start(line + 1), "");
                    own -= usize::from(own > line);
                } else {
                    done = self.apply(start..self.text().end(line), "");
                    blank = true;
                    line += 1;
                }
                continue;
            }
            blank = false;
            let mut indent = self.column(first);
            let mut leading = true;
            let mut last = None::<Token>;
            for t in Lexer::line(self.text(), line) {
                if t.class == Class::Space {
                    continue;
                }
                if t.nest < 0 {
                    depth = usize::saturating_sub(depth, 1);
                }
                if leading && code && t.start == first {
                    let inner = depth.checked_sub(1).map_or(0, |d| open[d.min(DEEPEST - 1)] + self.indent);
                    indent = match () {
                        _ if t.nest < 0 => open[depth.min(DEEPEST - 1)],
                        _ if t.first == b'.' && t.end == t.start + 1 => base,
                        _ if goes_on => inner + self.indent,
                        _ => inner,
                    };
                    if t.first != b'.' {
                        // Below `])` the dots stand under it.
                        base = indent + if t.nest < 0 { 0 } else { self.indent };
                    }
                }
                leading = false;
                if t.nest > 0 {
                    open[depth.min(DEEPEST - 1)] = indent;
                    depth += 1;
                }
                if !matches!(t.class, Class::Comment | Class::Doc) {
                    last = Some(t);
                }
            }
            goes_on = last.is_some_and(|t| t.class == Class::Operator && t.first != b'|');
            // Blanks at the end, unless they are inside of a string.
            let ends = line + 1 == self.text().lines() || Lexer::line(self.text(), line + 1).state().is_code();
            let end = self.text().end(line);
            let mut to = end;
            while ends && to > first && matches!(self.text().byte(to - 1), b' ' | b'\t') {
                to -= 1;
            }
            done = self.apply(to..end, "");
            // Only what differs, to keep the step small.
            if code && done.is_ok() && !(first - start == indent && self.text().byte(start) != b'\t') {
                done = self.apply(start..first, "").and_then(|()| {
                    let mut left = indent;
                    while left > 0 {
                        let s = spaces(left);
                        self.apply(start..start, s)?;
                        left -= s.len();
                    }
                    Ok(())
                });
            }
            line += 1;
        }
        // One line feed ends the file.
        while done.is_ok()
            && let Some(last) = self.text().lines().checked_sub(2)
            && self.is_blank(last + 1)
            && self.is_blank(last)
        {
            done = self.apply(self.text().start(last)..self.text().len(), "");
        }
        let own = own.min(self.text().lines() - 1);
        let at = self.last_letter(own).saturating_sub(from_end).max(self.text().start(own));
        self.set_caret(self.text().floor(at));
        self.finish();
        self.part();
        done
    }

    /// Where the blanks at the end of a line begin.
    fn last_letter(&self, line: usize) -> usize {
        let (start, mut end) = (self.text().start(line), self.text().end(line));
        while end > start && matches!(self.text().byte(end - 1), b' ' | b'\t') {
            end -= 1;
        }
        end
    }
}

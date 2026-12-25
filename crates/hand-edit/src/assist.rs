//! Help while typing Rune on a keyboard without `{ } [ ] | = < >`, after the
//! rules of design/README.md, "Typing code".
//!
//! - Brackets and quotes come in pairs, and the closing one is typed over.
//! - Enter ends the line: it goes past brackets that were closed for you, puts
//!   the `;` or `,`, or opens the block after `fn name`, `if a > b`, `loop`
//!   and so on. On the empty last line of a block it leaves the block, and
//!   takes the `;` back if the line above is the value of the block.
//! - Space after `let name` puts the `=`, and after `for name` the `in`.
//! - `$` is `=`, and in a template `${}`. `#` is `#{ }`, a comma brings its
//!   blank, and a dot after the name of a module is `::`.
//!
//! Undo takes back a key with all that was put in for it. [`Editor::new_line`] is an Enter without help, and
//! [`Assist`] switches each part off. Names and arguments, which need a table
//! of functions, are the work of [`Completer`](crate::Completer).

use core::ops::Range;

use crate::edit::{Editor, Kind, is_word, moved, spaces};
use crate::lex::{Class, Lexer, State, Token};
use crate::text::Full;

/// What is done for the user.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Assist {
    /// Closing brackets and quotes.
    pub pairs: bool,
    /// `{ }` after a line that needs them.
    pub blocks: bool,
    /// `;` and `,` at the end of a line.
    pub ends: bool,
    /// `=` after `let name` and `in` after `for name`.
    pub words: bool,
    /// More for `$`, `#` and `,`.
    pub signs: bool,
    /// What a function gets that was typed without: every one of an app begins
    /// with the state. `start` and `main` get `()`, and in an `impl` it is
    /// `(self)`.
    pub args: &'static str,
    /// Names after which a dot becomes `::`, unless a variable has that name.
    pub modules: &'static [&'static str],
}

impl Assist {
    /// No help at all.
    pub const NONE: Assist =
        Assist { pairs: false, blocks: false, ends: false, words: false, signs: false, args: "()", modules: &[] };
}

impl Default for Assist {
    fn default() -> Self {
        Assist { pairs: true, blocks: true, ends: true, words: true, signs: true, args: "(s)", modules: &[] }
    }
}

/// What `mic` and a letter types in code, as on the sheet of signs
/// (screen `r07-signs`). The line feed is an Enter without help.
pub fn symbol(key: char) -> Option<&'static str> {
    const SIGNS: [&str; 26] = [
        "~", "()", "!=", "\\", "&", "^", "==", "=>", "{", "::", "&&", "||", "\n", "#{", "}", "|", "=", "<", "`", ">",
        "]", "..", "%", ">=", "[", "<=",
    ];
    SIGNS.get((key as usize).checked_sub('a' as usize)?).copied()
}

/// Macros that stand for a value, unlike `println!`.
const VALUE_MACROS: [&str; 4] = ["format", "stringify", "file", "line"];

const CLOSERS: usize = 24;

/// Places of what was put in for the user. They move with the text.
#[derive(Clone, Default)]
pub(crate) struct Helpers {
    /// Closing brackets that may be typed over, the newest last.
    closers: [usize; CLOSERS],
    count: usize,
    /// The newest `;`.
    semi: Option<usize>,
    /// Typing these characters here again does nothing: they were put in.
    echo: Option<(usize, &'static str)>,
}

impl Helpers {
    pub fn moved(&mut self, r: &Range<usize>, new: usize) {
        // They stand on a character: gone if that is.
        let go = |p: usize| {
            let gone = r.contains(&p);
            (!gone).then(|| moved(p, r.start, r.len(), new, true)).map(|q| if p == r.end { r.start + new } else { q })
        };
        let mut kept = 0;
        for i in 0..self.count {
            if let Some(p) = go(self.closers[i]) {
                self.closers[kept] = p;
                kept += 1;
            }
        }
        self.count = kept;
        self.semi = self.semi.and_then(go);
        self.echo = None;
    }

    pub fn add(&mut self, at: usize) {
        if self.count == CLOSERS {
            self.closers.copy_within(1.., 0);
            self.count -= 1;
        }
        self.closers[self.count] = at;
        self.count += 1;
    }

    /// These characters stand before `at` already, or will be behind it, and
    /// typing them there does nothing.
    pub fn echo_at(&mut self, at: usize, s: &'static str) {
        self.echo = (!s.is_empty()).then_some((at, s));
    }

    fn has(&self, at: usize) -> bool {
        self.closers[..self.count].contains(&at)
    }

    fn take(&mut self, at: usize) -> bool {
        let i = self.closers[..self.count].iter().position(|&p| p == at);
        if let Some(i) = i {
            self.closers.copy_within(i + 1..self.count, i);
            self.count -= 1;
        }
        i.is_some()
    }
}

/// Words that a block follows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Head {
    Fn,
    /// `struct` and `enum`.
    Type,
    /// `impl`.
    Items,
    Match,
    /// `if`, `while` and `for`: something must stand between.
    Test,
    /// `else`, `loop` and `async`.
    Bare,
}

/// What a bracket holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Holds {
    Code,
    Items,
    /// Arms of a `match`.
    Arms,
    /// Things with commas between them.
    List,
    /// The expression in a template.
    Template,
}

/// What a line consists of, up to some place.
#[derive(Clone, Copy, Debug)]
struct Summary {
    first: Option<Token>,
    /// The one before the last, and the last. Comments do not count.
    prev: Option<Token>,
    last: Option<Token>,
    /// Brackets opened and not closed on this line.
    open: usize,
    /// The word whose block has not come yet, and `open` at that place.
    head: Option<(Head, usize)>,
    /// `|a, b|` is the last thing.
    closure: bool,
    /// Has a `=` or the like outside all brackets.
    assigns: bool,
    /// Has a `=>` outside all brackets.
    arm: bool,
    /// The state at the end.
    state: State,
    /// Ends inside this token: a comment, string and so on.
    inside: Option<Class>,
}

impl Editor<'_> {
    fn is(&self, t: Option<Token>, s: &str) -> bool {
        t.is_some_and(|t| t.end - t.start == s.len() && self.text().is_at(t.start, s))
    }

    /// Reads a line up to `to`, which may be its end.
    fn summary(&self, line: usize, to: usize) -> Summary {
        let mut lexer = Lexer::line(self.text(), line);
        let mut s = Summary {
            first: None,
            prev: None,
            last: None,
            open: 0,
            head: None,
            closure: false,
            assigns: false,
            arm: false,
            state: lexer.state(),
            inside: None,
        };
        let mut pipe = false;
        while lexer.pos() < to {
            let Some(t) = lexer.next() else { break };
            if t.end > to {
                // Between two blanks nothing is cut.
                s.inside = Some(t.class).filter(|&c| c != Class::Space);
                break;
            }
            s.state = lexer.state();
            if matches!(t.class, Class::Space | Class::Comment | Class::Doc) {
                // A comment to the end of the line goes on behind its end.
                if t.class != Class::Space && t.end == to && self.text().is_at(t.start, "//") {
                    s.inside = Some(t.class);
                }
                continue;
            }
            let starts_value = match s.last {
                None => true,
                Some(l) => {
                    matches!(l.first, b'(' | b',' | b'=' | b'{' | b';' | b'[' | b':') && l.class != Class::Str
                        || matches!(l.class, Class::Operator)
                        || self.is(s.last, "return")
                        || self.is(s.last, "move")
                        || self.is(s.last, "async")
                }
            };
            s.closure = false;
            if t.nest > 0 {
                if t.first == b'{' && s.head.is_some_and(|h| h.1 == s.open) {
                    s.head = None;
                }
                s.open += 1;
            } else if t.nest < 0 {
                s.open = s.open.saturating_sub(1);
                if s.head.is_some_and(|h| h.1 > s.open) {
                    s.head = None;
                }
            } else if self.is(Some(t), "|") {
                s.closure = pipe;
                pipe = !pipe && starts_value;
            } else if self.is(Some(t), "||") {
                s.closure = starts_value;
            } else if self.is(Some(t), "=>") {
                s.head = None;
                s.arm |= s.open == 0;
            } else if t.class == Class::Operator && s.open == 0 && self.text().byte(t.end - 1) == b'=' {
                s.assigns |= !["==", "!=", "<=", ">=", "..="].iter().any(|o| self.is(Some(t), o));
            } else if t.class == Class::Keyword
                && let Some(h) = self.head(t)
            {
                s.head = Some((h, s.open));
            }
            s.first = s.first.or(Some(t));
            (s.prev, s.last) = (s.last, Some(t));
        }
        s
    }

    fn head(&self, t: Token) -> Option<Head> {
        const WORDS: [(&str, Head); 12] = [
            ("fn", Head::Fn),
            ("struct", Head::Type),
            ("enum", Head::Type),
            ("impl", Head::Items),
            ("mod", Head::Items),
            ("match", Head::Match),
            ("select", Head::Match),
            ("if", Head::Test),
            ("while", Head::Test),
            ("for", Head::Test),
            ("else", Head::Bare),
            ("loop", Head::Bare),
        ];
        WORDS.iter().find(|w| self.is(Some(t), w.0)).map(|w| w.1)
    }

    // Brackets.

    /// The bracket that is open at `at`, not looking further back than about
    /// `budget` bytes.
    pub(crate) fn enclosing(&self, at: usize, budget: usize) -> Option<usize> {
        const MOST: usize = 32;
        let mut line = self.text().line_of(at);
        let mut to = at;
        // Closing brackets that were passed and wait for their partner.
        let mut closed = 0;
        loop {
            let (mut open, mut count) = ([0; MOST], 0);
            let mut surplus = 0;
            for t in Lexer::line(self.text(), line) {
                if t.end > to {
                    break;
                }
                if t.nest > 0 {
                    // Too many on one line: the outer ones are forgotten.
                    if count == MOST {
                        open.copy_within(1.., 0);
                        count -= 1;
                    }
                    open[count] = t.end - 1;
                    count += 1;
                } else if t.nest < 0 {
                    if count > 0 { count -= 1 } else { surplus += 1 }
                }
            }
            if count > closed {
                return Some(open[count - 1 - closed]);
            }
            closed = closed - count + surplus;
            if line == 0 || at - self.text().start(line) > budget {
                return None;
            }
            line -= 1;
            to = self.text().end(line);
        }
    }

    /// The bracket that closes the one at `open`.
    pub(crate) fn close_of(&self, open: usize, budget: usize) -> Option<usize> {
        let mut depth = 0;
        for line in self.text().line_of(open)..self.text().lines() {
            if self.text().start(line) > open.saturating_add(budget) {
                break;
            }
            for t in Lexer::line(self.text(), line).filter(|t| t.end > open) {
                depth += i32::from(t.nest);
                if t.nest < 0 && depth <= 0 {
                    return Some(t.start);
                }
            }
        }
        None
    }

    /// The pair of brackets of which one is at the caret, before or behind it.
    pub fn partner(&self, budget: usize) -> Option<(usize, usize)> {
        let line = self.text().line_of(self.caret);
        let mut found = None;
        for t in Lexer::line(self.text(), line) {
            if t.start > self.caret {
                break;
            }
            // The one behind the caret counts more, except behind a closing one.
            if t.nest != 0
                && (t.end == self.caret || t.end - 1 == self.caret && !found.is_some_and(|f: Token| f.nest < 0))
            {
                found = Some(t);
            }
        }
        let t = found?;
        if t.nest > 0 {
            Some((t.end - 1, self.close_of(t.end - 1, budget)?))
        } else {
            Some((self.enclosing(t.start, budget)?, t.start))
        }
    }

    /// What the bracket at `open` holds.
    pub(crate) fn holds(&self, open: usize) -> Holds {
        if self.text().byte(open) != b'{' {
            return Holds::List;
        }
        let line = self.text().line_of(open);
        let s = self.summary(line, open);
        if s.state.is_template() || s.inside == Some(Class::Template) {
            return Holds::Template;
        }
        match s.head {
            Some((Head::Match, _)) => return Holds::Arms,
            Some((Head::Type, _)) => return Holds::List,
            Some((Head::Items, _)) => return Holds::Items,
            Some(_) => return Holds::Code,
            None => {}
        }
        match s.last {
            _ if self.is(s.last, "#") || self.is(s.first, "use") => Holds::List,
            // `Point { x: 1 }`
            Some(t) if t.class == Class::Ident && !s.closure => Holds::List,
            _ => Holds::Code,
        }
    }

    // Typing.

    /// A key with a character.
    pub fn type_char(&mut self, c: char) -> Result<(), Full> {
        self.reserve()?;
        if c == '\n' {
            return self.enter();
        }
        let line = self.text().line_of(self.caret);
        self.lex_to(line);
        let selection = self.selection();
        if !selection.is_empty() {
            return self.type_over(c, selection);
        }
        let at = self.caret;
        if let Some((_, echo)) = self.core.helpers.echo.take().filter(|e| e.0 == at)
            && let Some(rest) = echo.strip_prefix(c)
        {
            self.core.helpers.echo = (!rest.is_empty()).then_some((at, rest));
            return Ok(());
        }
        let next = self.text().char_at(at);
        let before = self.text().char_before(at);
        let s = self.summary(line, at);
        if self.is_closer(c) {
            // In `#{ a: 1 }` a blank is before it.
            let blanks = if s.state.is_code() { self.blanks(at) } else { at };
            if self.text().char_at(blanks) == Some(c) && self.core.helpers.take(blanks) {
                if blanks > at && before == Some(' ') {
                    // There is one already.
                    self.begin(Kind::Type);
                    self.apply(at..blanks, "")?;
                    self.set_caret(at + 1);
                    self.finish();
                } else {
                    self.go_to(blanks + 1, false);
                }
                return Ok(());
            }
        }
        let code = s.state.is_code() && s.inside.is_none();
        let template = s.state.is_template();

        // Something else on the next line: the `;` above stays.
        if self.is_blank(line) && !matches!(c, '.' | '}') {
            self.core.helpers.semi = None;
        }

        // A new step for each word, and for each line.
        let starts_word = !c.is_whitespace() && before.is_none_or(char::is_whitespace);
        if starts_word || !is_word(c) && !c.is_whitespace() && before.is_some_and(char::is_whitespace) {
            self.part();
        }
        if code && c == '}' && self.close_block(line)? {
            return Ok(());
        }
        let free = next.is_none_or(|n| n.is_whitespace() || matches!(n, ')' | ']' | '}' | ',' | ';' | '`' | '"'));
        let pairs = self.assist.pairs;
        let close = match c {
            '(' if code && free => ")",
            '[' if code && free && !self.is_fresh_object(line) => "]",
            '{' if code && free => "}",
            '{' if template && before == Some('$') => "}",
            '$' if template => "{}",
            '"' if code && free && !before.is_some_and(|b| is_word(b) && !self.is(s.last, "b")) => "\"",
            '`' if code && free && !before.is_some_and(is_word) => "`",
            '|' if code && free && self.starts_closure(&s) => "|",
            _ => "",
        };
        if pairs && !close.is_empty() {
            self.part();
            self.begin(Kind::Type);
            self.put(at, encode(c, &mut [0; 4]))?;
            self.put(at + 1, close)?;
            self.core.helpers.add(at + close.len());
            self.set_caret(at + close.len());
            if c == '$' {
                self.core.helpers.echo = Some((self.caret, "{"));
            }
        } else if code && self.type_help(c, line, &s, free)? {
        } else {
            self.begin(Kind::Type);
            self.put(at, encode(c, &mut [0; 4]))?;
            self.set_caret(at + c.len_utf8());
            self.finish();
            return Ok(());
        }
        self.finish();
        // A comma is too common to be a step of its own.
        if c != ',' {
            self.part();
        }
        Ok(())
    }

    /// Characters that become more, or something else. False if this one does
    /// not; then nothing has happened.
    fn type_help(&mut self, c: char, line: usize, s: &Summary, free: bool) -> Result<bool, Full> {
        let at = self.caret;
        let end = self.text().end(line);
        let (text, echo) = match c {
            '.' if self.continue_chain(line)? => return Ok(true),
            '.' if self.is_module(s, line) => ("::", ":"),
            ' ' if self.assist.words && self.wants_equals(s, line) => (" = ", "= "),
            ' ' if self.assist.words && at == end && s.last.is_some_and(|t| t.end == at) => {
                if self.is(s.prev, "for") && s.last.is_some_and(|t| t.class == Class::Ident) {
                    (" in ", "")
                } else if self.is(s.prev, "in") && self.is(s.last, "in") && self.is(s.first, "for") {
                    // Typed by someone who did not see that it was there.
                    self.part();
                    self.begin(Kind::Other);
                    self.apply(at - 2..at, "")?;
                    self.set_caret(at - 2);
                    return Ok(true);
                } else {
                    return Ok(false);
                }
            }
            '$' if self.assist.signs => ("=", ""),
            // At the left edge of a file `#` begins an attribute.
            '#' if self.assist.signs && self.assist.pairs && free && self.enclosing(at, 0x4000).is_some() => {
                self.part();
                self.begin(Kind::Other);
                self.put(at, "#{  }")?;
                self.core.helpers.add(at + 4);
                self.set_caret(at + 3);
                self.core.helpers.echo = Some((at + 3, "{ "));
                return Ok(true);
            }
            '[' | '!' if self.is_fresh_object(line) => {
                self.part();
                self.begin(Kind::Other);
                self.apply(at - 2..at + 2, if c == '[' { "[]" } else { "!" })?;
                self.set_caret(at - 1);
                if c == '[' {
                    self.core.helpers.add(at - 1);
                }
                return Ok(true);
            }
            ',' if self.assist.signs && free && !self.is_blank(line) => {
                self.begin(Kind::Type);
                let next = self.text().char_at(at);
                // The blank of `#{ a }` is not that of the comma.
                let there = next == Some(' ') && self.text().byte(self.blanks(at)) != b'}';
                self.put(at, if there { "," } else { ", " })?;
                self.set_caret(at + 2);
                self.core.helpers.echo = Some((at + 2, " "));
                return Ok(true);
            }
            'e' if self.assist.blocks
                && at == end
                && end - self.first_letter(line) == 3
                && self.text().is_at(end - 3, "els") =>
            {
                self.part();
                self.begin(Kind::Other);
                self.put(at, "e")?;
                self.set_caret(at + 1);
                self.join_else()?;
                return Ok(true);
            }
            _ => return Ok(false),
        };
        self.part();
        self.begin(Kind::Other);
        self.put(at, text)?;
        self.set_caret(at + text.len());
        if !echo.is_empty() {
            self.core.helpers.echo = Some((self.caret, echo));
        }
        Ok(true)
    }

    /// The first position from `at` that is not a blank.
    fn blanks(&self, mut at: usize) -> usize {
        while self.text().byte(at) == b' ' {
            at += 1;
        }
        at
    }

    /// `#{ }` with the caret in it is all there is on the line.
    fn is_fresh_object(&self, line: usize) -> bool {
        let first = self.first_letter(line);
        self.caret == first + 3
            && self.text().is_at(first, "#{  }")
            && self.text().end(line) == first + 5
            && self.core.helpers.has(first + 4)
    }

    /// The name of a module is before the caret, and it is no variable.
    fn is_module(&self, s: &Summary, line: usize) -> bool {
        let Some(name) = s.last.filter(|t| t.end == self.caret && t.class == Class::Ident) else { return false };
        if self.is(s.prev, ".") || self.is(s.prev, "::") || !self.assist.modules.iter().any(|m| self.is(s.last, m)) {
            return false;
        }
        // Used without `::` in this function: then it is a variable.
        let same = |t: &Token| {
            t.class == Class::Ident
                && t.end - t.start == name.end - name.start
                && (0..name.end - name.start).all(|i| self.text().byte(t.start + i) == self.text().byte(name.start + i))
        };
        let mut l = line;
        loop {
            let mut dot = false;
            for t in Lexer::line(self.text(), l).take_while(|t| t.start < name.start) {
                if same(&t) && !dot && !self.text().is_at(t.end, "::") {
                    return false;
                }
                dot = t.first == b'.' && t.end == t.start + 1;
            }
            let top = Lexer::line(self.text(), l).next().is_some_and(|t| t.class != Class::Space);
            if l == 0 || top && l < line || name.start - self.text().start(l) > 0x4000 {
                return true;
            }
            l -= 1;
        }
    }

    /// A character of the second keyboard level, see [`symbol`].
    pub fn type_symbol(&mut self, key: char) -> Result<(), Full> {
        match symbol(key).unwrap_or("") {
            "\n" => self.new_line(),
            "#{" if self.assist.signs => self.type_char('#'),
            "()" if self.assist.pairs => self.type_char('('),
            s => {
                // Exactly these signs.
                let assist = self.assist;
                self.assist.signs = false;
                let done = s.chars().try_for_each(|c| self.type_char(c));
                self.assist = assist;
                done
            }
        }
    }

    fn is_closer(&self, c: char) -> bool {
        matches!(c, ')' | ']' | '}' | '"' | '`' | '|')
    }

    fn put(&mut self, at: usize, s: &str) -> Result<(), Full> {
        self.apply(at..at, s)
    }

    /// With text selected, a bracket or quote goes around it.
    fn type_over(&mut self, c: char, r: Range<usize>) -> Result<(), Full> {
        let close = match c {
            '(' => ")",
            '[' => "]",
            '{' => "}",
            '"' => "\"",
            '`' => "`",
            _ => "",
        };
        self.begin(Kind::Other);
        if self.assist.pairs && !close.is_empty() {
            self.put(r.end, close)?;
            self.put(r.start, encode(c, &mut [0; 4]))?;
            (self.anchor, self.caret) = (r.start + 1, r.end + 1);
            self.finish();
        } else {
            self.apply(r.clone(), encode(c, &mut [0; 4]))?;
            self.set_caret(r.start + c.len_utf8());
            self.finish();
            // Typing goes on in the same step.
            self.goes_on_typing();
        }
        Ok(())
    }

    fn starts_closure(&self, s: &Summary) -> bool {
        match s.last {
            None => false,
            Some(t) => {
                matches!(t.first, b'(' | b',') && t.end == t.start + 1
                    || self.is(s.last, "=")
                    || self.is(s.last, "return")
                    || self.is(s.last, "move")
                    || self.is(s.last, "async")
            }
        }
    }

    /// `let name` or `let (a, b)` before the caret, and nothing behind it.
    fn wants_equals(&self, s: &Summary, line: usize) -> bool {
        self.is(s.first, "let")
            && !s.assigns
            && s.open == 0
            && s.prev.is_some()
            && s.last
                .is_some_and(|t| t.end == self.caret && (t.class == Class::Ident || t.nest < 0 || self.is(s.last, "_")))
            && self.text().end(line) == self.caret
    }

    /// `.` at the start of a line goes on with the line above: its `;` goes.
    fn continue_chain(&mut self, line: usize) -> Result<bool, Full> {
        let start = self.text().start(line);
        let semi = self.core.helpers.semi;
        if line == 0 || !self.is_blank(line) || semi.is_none() || semi != self.text().end(line - 1).checked_sub(1) {
            return Ok(false);
        }
        let Some(semi) = semi else { return Ok(false) };
        // Below `])` it stands under the statement.
        let first = self.chain_start(line - 1);
        let below = matches!(self.text().byte(self.first_letter(first)), b')' | b']' | b'}');
        let indent = self.first_letter(first) - self.text().start(first) + if below { 0 } else { self.indent };
        self.part();
        self.begin(Kind::Other);
        self.apply(start..self.text().end(line), spaces(indent))?;
        self.put(start + indent, ".")?;
        self.apply(semi..semi + 1, "")?;
        self.set_caret(start + indent);
        Ok(true)
    }

    /// `else` before the caret, below the end of a block: it goes up to the
    /// brace.
    pub(crate) fn join_else(&mut self) -> Result<(), Full> {
        let line = self.text().line_of(self.caret);
        let (from, to) = (self.first_letter(line), self.text().end(line));
        if line == 0 || !self.assist.blocks || self.caret != to || to - from != 4 || !self.text().is_at(from, "else") {
            return Ok(());
        }
        let above = self.text().end(line - 1);
        if above > 0 && self.text().byte(above - 1) == b'}' {
            self.apply(above..from, " ")?;
            self.set_caret(above + 5);
        }
        Ok(())
    }

    /// `}` on an empty line. True if that was all.
    fn close_block(&mut self, line: usize) -> Result<bool, Full> {
        if !self.is_blank(line) {
            return Ok(false);
        }
        if let Some(brace) = self.brace_below(line).filter(|&b| self.assist.blocks && self.core.helpers.has(b)) {
            self.begin(Kind::Other);
            let brace = self.leave_block(line, brace)?;
            self.core.helpers.take(brace);
            self.set_caret(brace + 1);
            self.finish();
            return Ok(true);
        }
        let Some(open) = self.enclosing(self.caret, 0x4000) else { return Ok(false) };
        let first = self.text().line_of(open);
        let indent = self.first_letter(first) - self.text().start(first);
        self.begin(Kind::Other);
        let start = self.text().start(line);
        self.apply(start..self.text().end(line), spaces(indent))?;
        self.put(start + indent, "}")?;
        self.set_caret(start + indent + 1);
        self.finish();
        Ok(true)
    }

    // Enter.

    /// Enter: ends the line, see the [module](crate::assist).
    pub fn enter(&mut self) -> Result<(), Full> {
        self.reserve()?;
        let line = self.text().line_of(self.selection().start);
        self.lex_to(line);
        self.begin(Kind::Other);
        let done = self.enter_step();
        self.finish();
        done
    }

    /// A line feed with the indentation, and nothing else.
    pub fn new_line(&mut self) -> Result<(), Full> {
        self.reserve()?;
        self.begin(Kind::Other);
        let done = self.break_line();
        self.finish();
        done
    }

    fn enter_step(&mut self) -> Result<(), Full> {
        if !self.selection().is_empty() {
            return self.break_line();
        }
        let line = self.text().line_of(self.caret);
        let end = self.text().end(line);
        let s = self.summary(line, self.caret);
        if !s.state.is_code() || matches!(s.inside, Some(Class::Str | Class::Template | Class::Comment | Class::Doc)) {
            return self.enter_text(line, &s);
        }
        if self.is_blank(line) {
            if self.assist.blocks
                && let Some(brace) = self.brace_below(line)
            {
                let brace = self.leave_block(line, brace)?;
                let mut past = brace + 1;
                self.core.helpers.take(brace);
                while self.core.helpers.take(past) {
                    past += 1;
                }
                self.set_caret(past);
                let line = self.text().line_of(brace);
                if !(brace..past).any(|at| self.text().byte(at) == b'}') {
                    // A list is mostly a part of something.
                    return Ok(());
                }
                // Functions have an empty line between them.
                let top = self.text().start(line) == brace;
                self.end_line(line)?;
                return if top { self.break_line() } else { Ok(()) };
            }
            return self.break_line();
        }
        // Between two braces, or after `|x|` with brackets behind it.
        let mut rest = self.caret;
        while rest < end && self.text().byte(rest) == b' ' {
            rest += 1;
        }
        let opened = |c| s.last.is_some_and(|t| t.nest > 0 && t.first == c);
        let next = self.text().byte(rest);
        if opened(b'{') && next == b'}' || opened(b'[') && next == b']' {
            let mut from = self.caret;
            while self.text().byte(from - 1) == b' ' {
                from -= 1;
            }
            return self.open_block(line, from..rest, "", false);
        }
        if s.closure && self.assist.blocks {
            return self.open_block(line, self.caret..rest, " {", true);
        }
        let mut past = rest;
        while past < end && self.core.helpers.has(self.blanks(past)) {
            past = self.blanks(past) + 1;
        }
        if past < end {
            return self.break_line();
        }
        // `[a, ]` was going to have one more.
        if rest < end
            && let Some(comma) = s.last.filter(|t| t.first == b',' && t.end == t.start + 1)
        {
            let blanks = if self.text().byte(end - 1) == b'}' { 1 } else { 0 };
            self.apply(comma.start..rest - blanks.min(rest - comma.end), "")?;
            return self.end_line(line);
        }
        for at in rest..end {
            self.core.helpers.take(at);
        }
        self.end_line(line)
    }

    /// Ends a line at its end and begins the next one.
    fn end_line(&mut self, line: usize) -> Result<(), Full> {
        let end = self.text().end(line);
        self.set_caret(end);
        let s = self.summary(line, end);
        let Some(last) = s.last else { return self.break_line() };
        if matches!(s.inside, Some(Class::Str | Class::Template))
            || !s.state.is_code()
            || last.end != end && s.inside.is_none()
        {
            // A trailing blank or comment. The rest is about what is before it.
            if !s.state.is_code() || matches!(s.inside, Some(Class::Str | Class::Template)) {
                return self.break_line();
            }
        }
        if self.assist.blocks && last.end == end && last.class == Class::Ident && self.is(s.prev, "fn") && s.open == 0 {
            let method = self
                .enclosing(last.start, 0x4000)
                .is_some_and(|o| self.is(self.summary(self.text().line_of(o), o).first, "impl"));
            let args = match () {
                _ if ["start", "main", "new"].iter().any(|n| self.is(s.last, n)) => "()",
                _ if method => "(self)",
                _ => self.assist.args,
            };
            self.put(end, args)?;
            let end = end + args.len();
            return self.open_block(line, end..end, " {", true);
        }
        if self.assist.blocks
            && last.end == end
            && let Some(text) = self.block_after(&s)
        {
            return self.open_block(line, end..end, text, true);
        }
        if self.assist.ends
            && s.open == 0
            && let Some(c) = self.end_of(line, &s)
        {
            self.put(last.end, c)?;
            if c == ";" {
                self.core.helpers.semi = Some(last.end);
            }
            self.set_caret(self.text().end(line));
        }
        self.break_line()
    }

    /// What opens the block that this line needs.
    fn block_after(&self, s: &Summary) -> Option<&'static str> {
        let last = s.last?;
        if s.closure || self.is(s.last, "=>") {
            return Some(" {");
        }
        let (head, at) = s.head?;
        let complete = matches!(last.class, Class::Ident | Class::Number | Class::Str | Class::Char | Class::Byte)
            || last.class == Class::Template
            || last.nest < 0
            || ["true", "false", "self", "Self", "await", "?"].iter().any(|w| self.is(s.last, w));
        match head {
            _ if at != s.open => None,
            Head::Bare => self.head(last).map(|_| " {"),
            // `struct P(a, b);` and `mod name;`
            Head::Type if last.nest < 0 => None,
            Head::Items if self.is(s.prev, "mod") => None,
            _ => complete.then_some(" {"),
        }
    }

    /// Opens a block in place of `r`, with the caret on its empty line.
    fn open_block(&mut self, line: usize, r: Range<usize>, open: &str, close: bool) -> Result<(), Full> {
        let indent = self.indent_of(line);
        let mut at = r.start;
        self.apply(r, open)?;
        at += open.len();
        self.put(at, "\n")?;
        self.put(at + 1, spaces(indent + self.indent))?;
        let caret = at + 1 + spaces(indent + self.indent).len();
        self.put(caret, "\n")?;
        self.put(caret + 1, spaces(indent))?;
        let brace = caret + 1 + spaces(indent).len();
        if close {
            self.put(brace, "}")?;
            self.core.helpers.add(brace);
        }
        self.set_caret(caret);
        Ok(())
    }

    /// The `;` or `,` that is missing at the end of a line.
    fn end_of(&self, line: usize, s: &Summary) -> Option<&'static str> {
        let (first, last) = (s.first?, s.last?);
        if first.class == Class::Attribute || last.class == Class::Attribute {
            return None;
        }
        let word = ["true", "false", "self", "Self", "await", "break", "continue", "return", "yield"];
        let value = matches!(last.class, Class::Ident | Class::Number | Class::Str | Class::Char | Class::Byte)
            || last.class == Class::Template
            || last.nest < 0
            || self.is(s.last, "?")
            || word.iter().any(|w| self.is(s.last, w));
        // The next line goes on with this one.
        let below = (line + 1..self.text().lines()).find(|&l| !self.is_blank(l));
        if !value || below.is_some_and(|l| self.text().byte(self.first_letter(l)) == b'.') {
            return None;
        }
        let block = last.first == b'}' && last.nest < 0;
        let holds = self.enclosing(self.beginning(first), 0x4000).map_or(Holds::Items, |o| self.holds(o));
        let item =
            ["use", "const", "static", "mod", "struct"].iter().any(|w| self.is(s.first, w) || self.is(s.first, "pub"));
        match holds {
            Holds::Items if item && !(block && !self.is(s.first, "use")) => Some(";"),
            Holds::Arms if s.arm && !block => Some(","),
            Holds::List => Some(","),
            Holds::Code if !block => Some(";"),
            // `let x = match y { ... }` is a statement, `if y { ... }` not.
            Holds::Code => {
                let open = self.enclosing(last.start, 0x4000)?;
                let from = self.text().line_of(open);
                let s = self.summary(from, open);
                (s.assigns || self.is(s.first, "let") || self.is(s.first, "return") || !self.is_statement(&s))
                    .then_some(";")
            }
            _ => None,
        }
    }

    /// Where the statement began whose last line begins with this token.
    fn beginning(&self, mut first: Token) -> usize {
        while first.nest < 0
            && let Some(open) = self.enclosing(first.start, 0x4000)
        {
            let line = self.text().line_of(open);
            match self.summary(line, open + 1).first {
                Some(t) if t.start < first.start => first = t,
                _ => break,
            }
        }
        first.start
    }

    /// Begins with a word that makes a statement of a block.
    fn is_statement(&self, s: &Summary) -> bool {
        s.last.is_none()
            || s.first
                .is_some_and(|t| t.nest < 0 || self.head(t).is_some() || t.class == Class::Ident && t.first == b'\'')
            || self.is(s.first, "async")
            || self.is(s.first, "pub")
    }

    /// The closing bracket that comes next below an empty line.
    fn brace_below(&self, line: usize) -> Option<usize> {
        let at = self.first_letter(line + 1);
        (line + 1 < self.text().lines() && matches!(self.text().byte(at), b'}' | b']' | b')')).then_some(at)
    }

    /// Removes the empty last line of a block. Returns where its brace is.
    fn leave_block(&mut self, line: usize, brace: usize) -> Result<usize, Full> {
        let mut brace = brace;
        if line > 0 {
            let r = self.text().end(line - 1)..self.text().end(line);
            brace -= r.len();
            self.apply(r, "")?;
            // The last line is the value of the block.
            let above = line - 1;
            if let Some(semi) = self.core.helpers.semi
                && semi + 1 == self.text().end(above)
                && self.is_value(self.statement_start(above))
                && !self.is_loop(brace)
            {
                self.apply(semi..semi + 1, "")?;
                brace -= 1;
            }
        }
        Ok(brace)
    }

    /// The brace that closes is that of a loop, which has no value.
    fn is_loop(&self, brace: usize) -> bool {
        let Some(open) = self.enclosing(brace, 0x4000).filter(|&o| self.text().byte(o) == b'{') else { return false };
        let s = self.summary(self.text().line_of(open), open);
        ["for", "while", "loop"].iter().any(|w| self.is(s.first, w)) || s.first.is_some_and(|t| t.first == b'\'')
    }

    /// The statement that begins on this line may be the value of a block.
    fn is_value(&self, line: usize) -> bool {
        let s = self.summary(line, self.text().end(line));
        let words = ["let", "return", "break", "continue", "use", "const"];
        // Of the macros only a few give something: `format!(…)` may be the
        // last line of a function, `println!(…)` is not meant so.
        let gives = |t: Token| t.class != Class::Macro || VALUE_MACROS.iter().any(|m| self.is(Some(t), m));
        !s.assigns && !words.iter().any(|w| self.is(s.first, w)) && s.first.is_some_and(gives)
    }

    /// The line where the chain of `.name()` lines began. Not further than
    /// the brackets that end above it.
    fn chain_start(&self, mut line: usize) -> usize {
        while line > 0 && self.text().byte(self.first_letter(line)) == b'.' {
            line -= 1;
        }
        line
    }

    /// The line where the statement began that ends on this one.
    fn statement_start(&self, line: usize) -> usize {
        let first = Lexer::line(self.text(), self.chain_start(line)).find(|t| t.class != Class::Space);
        first.map_or(line, |t| self.text().line_of(self.beginning(t)))
    }

    fn indent_of(&self, line: usize) -> usize {
        self.column(self.first_letter(line))
    }

    /// A line feed at the caret, and the indentation that fits.
    fn break_line(&mut self) -> Result<(), Full> {
        let mut r = self.selection();
        let line = self.text().line_of(r.start);
        let s = self.summary(line, r.start);
        let code = s.state.is_code() && !matches!(s.inside, Some(Class::Str | Class::Template));
        let mut indent = 0;
        if code {
            let end = self.text().end(self.text().line_of(r.end));
            while r.end < end && self.text().byte(r.end) == b' ' {
                r.end += 1;
            }
            // No blanks are left at the end of the line.
            let start = self.text().start(line);
            while r.start > start && self.text().byte(r.start - 1) == b' ' {
                r.start -= 1;
            }
            indent = self.column(self.first_letter(line).min(self.caret.max(r.start)));
            if s.open > 0 {
                indent += self.indent;
                // The other bracket goes to a line of its own.
                let closes = matches!(self.text().byte(r.end), b')' | b']' | b'}') && r.end < end;
                if closes && s.last.is_some_and(|t| t.nest > 0) {
                    return self.open_block(line, r, "", false);
                }
            } else if s.last.is_some_and(|t| t.end == t.start + 1 && matches!(t.first, b';' | b',') || t.nest < 0) {
                indent = self.indent_of(self.statement_start(line));
            } else if s.last.is_some_and(|t| t.class == Class::Operator && t.first != b'|') {
                // Only the first line of an expression moves the others.
                let above = line.checked_sub(1).map(|l| self.summary(l, self.text().end(l)));
                if !above.is_some_and(|a| a.last.is_some_and(|t| t.class == Class::Operator)) {
                    indent += self.indent;
                }
            }
        }
        let at = r.start;
        self.apply(r, "\n")?;
        self.put(at + 1, spaces(indent))?;
        self.set_caret(at + 1 + spaces(indent).len());
        Ok(())
    }

    /// Enter in a comment, string or template.
    fn enter_text(&mut self, line: usize, s: &Summary) -> Result<(), Full> {
        let first = self.first_letter(line);
        let rest = self.caret..self.text().end(line);
        if !matches!(s.inside, Some(Class::Comment | Class::Doc)) || !s.state.is_code() {
            // Blanks would become part of the text.
            let indent = if s.state.is_comment() { self.indent_of(line) } else { 0 };
            // Unless only the closing quote is left.
            let closers = rest.clone().all(|at| self.core.helpers.has(at));
            if !rest.is_empty() && closers && !s.state.is_comment() {
                rest.clone().for_each(|at| _ = self.core.helpers.take(at));
                return self.end_line(line);
            }
            let at = self.caret;
            self.put(at, "\n")?;
            self.put(at + 1, spaces(indent))?;
            self.set_caret(at + 1 + spaces(indent).len());
            return Ok(());
        }
        let sign = ["/// ", "//! ", "// "].into_iter().find(|s| self.text().is_at(first, s.trim_end()));
        let indent = self.indent_of(line);
        let Some(sign) = sign.filter(|s| self.caret >= first + s.len() - 1 && (*s != "// " || !rest.is_empty())) else {
            if s.first.is_some() && rest.is_empty() {
                // Behind a statement.
                return self.end_line(line);
            }
            return self.break_line();
        };
        if self.text().end(line) <= first + sign.len() {
            // An empty comment line ends the comment.
            self.apply(first..self.text().end(line), "")?;
            self.set_caret(first);
            return Ok(());
        }
        let at = self.caret;
        self.put(at, "\n")?;
        self.put(at + 1, spaces(indent))?;
        let next = at + 1 + spaces(indent).len();
        self.put(next, sign)?;
        self.set_caret(next + sign.len());
        Ok(())
    }

    // Deleting.

    /// Deletes the selection or what is before the caret: a character, both
    /// of an empty pair of brackets, or one level of indentation.
    pub fn backspace(&mut self) {
        let r = self.selection();
        if !r.is_empty() {
            return self.erase(r);
        }
        let at = self.caret;
        if at == 0 {
            return;
        }
        let line = self.text().line_of(at);
        let (start, letter) = (self.text().start(line), self.first_letter(line));
        if at > start && at <= letter {
            let n = (at - start - 1) % self.indent.max(1) + 1;
            let blanks = (1..=n).take_while(|i| self.text().byte(at - i) == b' ').count().max(1);
            return self.erase(at - blanks..at);
        }
        let before = self.text().prev(at);
        if at >= 3 && self.text().is_at(at - 3, "#{  }") && self.core.helpers.has(at + 1) {
            return self.erase(at - 3..at + 2);
        }
        let pair =
            matches!(self.text().byte(before), b'(' | b'[' | b'{' | b'"' | b'`' | b'|') && self.core.helpers.has(at);
        self.erase(before..at + pair as usize);
    }
}

fn encode(c: char, b: &mut [u8; 4]) -> &str {
    c.encode_utf8(b)
}

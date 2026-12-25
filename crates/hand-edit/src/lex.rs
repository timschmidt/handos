//! Divides Rune source into tokens, starting at any line.
//!
//! Written after the lexer of Rune 0.15 (commit 01004d6), whose rules hold
//! even where they surprise: there are no raw strings, block comments do not
//! nest, and the two characters after `/*` never belong to its end. Unlike
//! Rune's lexer this one goes on after a mistake.
//!
//! What a line needs to know of those before it is a [`State`] of four bytes.

use unicode_ident::{is_xid_continue, is_xid_start};

use crate::text::Text;

/// What a piece of source is. The same classes as in `rune::highlight`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    Space,
    Comment,
    Doc,
    Keyword,
    Ident,
    Number,
    Str,
    Char,
    Byte,
    Template,
    Attribute,
    /// A name directly before `!`.
    Macro,
    Punctuation,
    Operator,
    /// Nothing that Rune knows.
    Error,
}

/// One token, or the part of it that lies on this line.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Token {
    pub class: Class,
    /// Its first character. For a bracket that is the bracket, also for the
    /// two around an expression in a template; for a word with more than one
    /// character it says nothing.
    pub first: u8,
    /// A bracket that counts: +1 opens, -1 closes, 0 is none.
    pub nest: i8,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Code,
    Str,
    Bytes,
    Comment,
    Doc,
    /// The text of a template literal.
    Template,
}

/// Most templates inside each other. Deeper ones are shown as mistakes.
const DEEPEST: u32 = 4;
const LEVEL: u32 = 0x1f;

/// Where the lexer stands between two tokens.
///
/// Bits: 0 to 2 mode, 3 and 4 characters to skip in a comment or tokens before
/// the bracket of an attribute, 5 to 7 templates we are in, 8 to 27 open
/// braces in each of them, 28 to 31 brackets open in an attribute.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct State(u32);

impl State {
    pub const START: State = State(0);
    /// Not worked out yet.
    pub(crate) const UNKNOWN: State = State(u32::MAX);

    /// A state to go on with, even if it is not known.
    pub(crate) fn or_start(self) -> State {
        if self == State::UNKNOWN { State::START } else { self }
    }

    pub(crate) fn bits(self) -> u32 {
        self.0
    }

    fn mode(self) -> Mode {
        match self.0 & 7 {
            1 => Mode::Str,
            2 => Mode::Bytes,
            3 => Mode::Comment,
            4 => Mode::Doc,
            5 => Mode::Template,
            _ => Mode::Code,
        }
    }

    fn set_mode(&mut self, m: Mode) {
        self.0 = self.0 & !7 | m as u32;
    }

    fn skip(self) -> u32 {
        self.0 >> 3 & 3
    }

    fn set_skip(&mut self, n: u32) {
        self.0 = self.0 & !(3 << 3) | n << 3;
    }

    fn depth(self) -> u32 {
        self.0 >> 5 & 7
    }

    fn set_depth(&mut self, d: u32) {
        self.0 = self.0 & !(7 << 5) | d << 5;
    }

    /// Open braces in the innermost template's expression; 0 in its text.
    fn level(self) -> u32 {
        match self.depth() {
            0 => 0,
            d => self.0 >> (3 + 5 * d) & LEVEL,
        }
    }

    fn set_level(&mut self, n: u32) {
        let at = 3 + 5 * self.depth();
        self.0 = self.0 & !(LEVEL << at) | n.min(LEVEL) << at;
    }

    fn attribute(self) -> u32 {
        self.0 >> 28
    }

    fn set_attribute(&mut self, n: u32) {
        self.0 = self.0 & 0x0fff_ffff | n.min(15) << 28;
    }

    /// Between two tokens of code, not inside a string or comment.
    pub fn is_code(self) -> bool {
        self.mode() == Mode::Code
    }

    /// In the text of a template literal.
    pub fn is_template(self) -> bool {
        self.mode() == Mode::Template
    }

    pub fn is_comment(self) -> bool {
        matches!(self.mode(), Mode::Comment | Mode::Doc)
    }
}

/// Goes over a part of a line.
#[derive(Clone)]
pub struct Lexer<'t, 'm> {
    text: &'t Text<'m>,
    pos: usize,
    end: usize,
    state: State,
}

impl<'t, 'm> Lexer<'t, 'm> {
    /// A whole line. `None` lines, those behind the last, have no tokens.
    pub fn line(text: &'t Text<'m>, line: usize) -> Lexer<'t, 'm> {
        Lexer { text, pos: text.start(line), end: text.end(line), state: text.state(line).or_start() }
    }

    /// From `pos`, where the state is `state`, to `end` on the same line.
    /// Strings and comments are cut there, other tokens go on to their end.
    pub(crate) fn part(text: &'t Text<'m>, pos: usize, end: usize, state: State) -> Lexer<'t, 'm> {
        Lexer { text, pos, end, state }
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// The state at the start of the next line, once this one is done.
    pub(crate) fn after_line(mut self) -> State {
        while self.next().is_some() {}
        // The line feed counts as a character of a comment.
        if self.state.is_comment() && self.state.skip() > 0 {
            self.state.set_skip(self.state.skip() - 1);
        }
        self.state
    }

    fn peek(&self) -> Option<char> {
        if self.pos < self.end { self.text.char_at(self.pos) } else { None }
    }

    fn peek2(&self) -> Option<char> {
        self.text.char_at(self.text.next(self.pos))
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn eat(&mut self, b: u8) -> bool {
        let yes = self.pos < self.end && self.text.byte(self.pos) == b;
        self.pos += yes as usize;
        yes
    }

    /// Up to the quote, or to the end of this part.
    fn quoted(&mut self) {
        while self.pos < self.end {
            match self.text.byte(self.pos) {
                b'"' => {
                    self.pos += 1;
                    return self.state.set_mode(Mode::Code);
                }
                b'\\' => self.escape(),
                _ => self.pos += 1,
            }
        }
    }

    /// A backslash and what follows, which may be the line feed.
    fn escape(&mut self) {
        self.pos += 1;
        if self.text.byte(self.pos) != b'\n' {
            self.pos = self.text.next(self.pos);
        }
    }

    fn comment(&mut self) {
        while self.pos < self.end {
            if self.state.skip() > 0 {
                self.bump();
                self.state.set_skip(self.state.skip() - 1);
            } else if self.text.byte(self.pos) == b'*' && self.text.byte(self.pos + 1) == b'/' {
                self.pos += 2;
                return self.state.set_mode(Mode::Code);
            } else {
                self.pos += 1;
            }
        }
    }

    fn template(&mut self) -> (Class, u8, i8) {
        let start = self.pos;
        while self.pos < self.end {
            match self.text.byte(self.pos) {
                b'$' if self.pos > start => break,
                b'$' => {
                    self.pos += 1;
                    if !self.eat(b'{') {
                        // Rune refuses it.
                        return (Class::Error, b'$', 0);
                    }
                    self.state.set_level(1);
                    self.state.set_mode(Mode::Code);
                    return (Class::Template, b'{', 1);
                }
                b'`' => {
                    self.pos += 1;
                    self.state.set_level(0);
                    self.state.set_depth(self.state.depth() - 1);
                    self.state.set_mode(Mode::Code);
                    break;
                }
                b'\\' => self.escape(),
                _ => self.pos += 1,
            }
        }
        (Class::Template, b'`', 0)
    }

    fn number(&mut self, first: char) {
        let mut hex = false;
        if first == '0' && matches!(self.peek(), Some('x' | 'b' | 'o')) {
            hex = self.bump() == Some('x');
        }
        let (mut fraction, mut exponent) = (false, false);
        while let Some(c) = self.peek() {
            match c {
                'e' if !exponent && !hex => {
                    self.bump();
                    (exponent, fraction) = (true, true);
                    if matches!(self.peek(), Some('+' | '-')) {
                        self.bump();
                    }
                }
                '.' if !fraction => {
                    // `1..2` and `1.max(2)`
                    if matches!(self.peek2(), Some('a'..='z' | 'A'..='Z' | '_' | '.')) {
                        return;
                    }
                    self.bump();
                    fraction = true;
                }
                c if c == '_' || c.is_alphanumeric() => {
                    self.bump();
                }
                _ => return,
            }
        }
    }

    /// `'a'`, or a label such as `'outer`.
    fn char_or_label(&mut self) -> Class {
        let (mut label, mut count) = (true, 0);
        while let Some(c) = self.peek() {
            match c {
                '\\' => {
                    self.bump();
                    if self.bump().is_none() {
                        return Class::Error;
                    }
                    label = false;
                    count += 1;
                }
                '\'' => {
                    self.bump();
                    return if count > 0 { Class::Char } else { Class::Error };
                }
                '0'..='9' | 'a'..='z' => {
                    self.bump();
                    count += 1;
                }
                _ if label && count > 0 => return Class::Ident,
                c if c.is_control() => return Class::Error,
                _ => {
                    self.bump();
                    label = false;
                    count += 1;
                }
            }
        }
        if label && count > 0 { Class::Ident } else { Class::Error }
    }

    /// Behind `b'`. The first character is taken as it is, even a quote.
    fn byte(&mut self) -> Class {
        self.bump();
        loop {
            match self.bump() {
                Some('\\') if self.bump().is_none() => return Class::Error,
                Some('\'') => return Class::Byte,
                Some(c) if !c.is_control() => {}
                _ => return Class::Error,
            }
        }
    }

    fn word(&mut self, start: usize) -> Class {
        while self.peek().is_some_and(is_xid_continue) {
            self.bump();
        }
        let mut name = [0; 8];
        match self.text.copy(start..self.pos, &mut name) {
            Some("_") => Class::Punctuation,
            Some(s) if keyword(s) => Class::Keyword,
            _ if self.text.byte(self.pos) == b'!' && self.text.byte(self.pos + 1) != b'=' => Class::Macro,
            _ => Class::Ident,
        }
    }

    fn code(&mut self, c: char) -> (Class, i8) {
        let start = self.pos - c.len_utf8();
        let next = self.peek().unwrap_or('\n');
        let class = match (c, next) {
            ('/', '/') => {
                let doc = match self.text.byte(self.pos + 1) {
                    b'!' => true,
                    b'/' => self.text.byte(self.pos + 2) != b'/',
                    _ => false,
                };
                self.pos = self.end;
                if doc { Class::Doc } else { Class::Comment }
            }
            ('/', '*') => {
                self.pos += 1;
                let doc = match self.text.byte(self.pos) {
                    b'!' => true,
                    b'*' => !matches!(self.text.byte(self.pos + 1), b'*' | b'/'),
                    _ => false,
                };
                self.state.set_mode(if doc { Mode::Doc } else { Mode::Comment });
                self.state.set_skip(2);
                self.comment();
                if doc { Class::Doc } else { Class::Comment }
            }
            ('b', '\'') => {
                self.pos += 1;
                self.byte()
            }
            ('b', '"') => {
                self.pos += 1;
                self.state.set_mode(Mode::Bytes);
                self.quoted();
                Class::Str
            }
            ('"', _) => {
                self.state.set_mode(Mode::Str);
                self.quoted();
                Class::Str
            }
            ('\'', _) => self.char_or_label(),
            ('`', _) if self.state.depth() < DEEPEST => {
                self.state.set_depth(self.state.depth() + 1);
                self.state.set_level(0);
                self.state.set_mode(Mode::Template);
                Class::Template
            }
            ('0'..='9', _) => {
                self.number(c);
                Class::Number
            }
            ('=' | '-', '>') | (':', ':') => {
                self.pos += 1;
                Class::Punctuation
            }
            ('<' | '>' | '.', _) if next == c => {
                self.pos += 1;
                self.eat(b'=');
                Class::Operator
            }
            ('&' | '|', _) if next == c => {
                self.pos += 1;
                Class::Operator
            }
            ('+' | '-' | '*' | '/' | '%' | '&' | '^' | '|' | '<' | '>' | '=' | '!', _) => {
                self.eat(b'=');
                Class::Operator
            }
            ('(' | '[', _) => return (Class::Punctuation, 1),
            (')' | ']', _) => return (Class::Punctuation, -1),
            ('{', _) => {
                if self.state.level() > 0 {
                    self.state.set_level(self.state.level() + 1);
                }
                return (Class::Punctuation, 1);
            }
            ('}', _) => {
                match self.state.level() {
                    0 => {}
                    1 => {
                        self.state.set_level(0);
                        self.state.set_mode(Mode::Template);
                        return (Class::Template, -1);
                    }
                    n => self.state.set_level(n - 1),
                }
                return (Class::Punctuation, -1);
            }
            (',' | ':' | '#' | '.' | ';' | '?' | '@' | '$' | '~', _) => Class::Punctuation,
            _ if c == '_' || is_xid_start(c) => self.word(start),
            _ => Class::Error,
        };
        (class, 0)
    }

    /// The class inside or at the start of an attribute, and its brackets.
    fn attribute(&mut self, before: State, start: usize, first: u8, nest: i8) -> bool {
        let lead = before.skip();
        if self.state.attribute() > 0 {
            self.state.set_attribute(self.state.attribute().saturating_add_signed(nest.into()));
        } else if !before.is_code() {
            return false;
        } else if lead > 0 {
            self.state.set_skip(lead - 1);
            if lead == 1 {
                self.state.set_attribute(1);
            }
        } else if first == b'#' && self.pos == start + 1 && self.state.depth() == 0 {
            let lead = match (self.text.byte(self.pos), self.text.byte(self.pos + 1)) {
                (b'[', _) => 1,
                (b'!', b'[') => 2,
                _ => return false,
            };
            self.state.set_skip(lead);
        } else {
            return false;
        }
        true
    }
}

impl Iterator for Lexer<'_, '_> {
    type Item = Token;

    fn next(&mut self) -> Option<Token> {
        let start = self.pos;
        if start >= self.end {
            return None;
        }
        let before = self.state;
        let mut first = self.text.byte(start);
        let (mut class, mut nest) = (Class::Str, 0);
        match before.mode() {
            Mode::Str | Mode::Bytes => self.quoted(),
            Mode::Comment | Mode::Doc => {
                self.comment();
                class = if before.mode() == Mode::Doc { Class::Doc } else { Class::Comment };
            }
            Mode::Template => (class, first, nest) = self.template(),
            Mode::Code => {
                let c = self.bump()?;
                if c.is_whitespace() {
                    while self.peek().is_some_and(char::is_whitespace) {
                        self.bump();
                    }
                    return Some(Token { class: Class::Space, first, nest, start, end: self.pos });
                }
                if start == 0 && c == '#' && self.text.is_at(0, "#!") && self.text.byte(2) != b'[' {
                    self.pos = self.end;
                    return Some(Token { class: Class::Comment, first, nest, start, end: self.pos });
                }
                (class, nest) = self.code(c);
            }
        }
        // Brackets inside a template are not those of the attribute.
        let outside = if before.depth() == 0 && self.state.depth() == 0 { nest } else { 0 };
        if self.attribute(before, start, first, outside) && !matches!(class, Class::Comment | Class::Error) {
            class = Class::Attribute;
        }
        Some(Token { class, first, nest, start, end: self.pos })
    }
}

/// All words that Rune keeps for itself, also those without a use yet.
pub static KEYWORDS: [&str; 53] = [
    "Self", "abstract", "alignof", "as", "async", "await", "become", "break", "const", "continue", "crate", "default",
    "do", "else", "enum", "extern", "false", "final", "fn", "for", "if", "impl", "in", "is", "let", "loop", "macro",
    "match", "mod", "move", "mut", "not", "offsetof", "override", "priv", "proc", "pub", "pure", "ref", "return",
    "select", "self", "sizeof", "static", "struct", "super", "true", "typeof", "unsafe", "use", "virtual", "while",
    "yield",
];

fn keyword(s: &str) -> bool {
    // Most names are sorted out by this, and it is quick.
    (2..=8).contains(&s.len()) && s.as_bytes()[1].is_ascii_lowercase() && KEYWORDS.binary_search(&s).is_ok()
}

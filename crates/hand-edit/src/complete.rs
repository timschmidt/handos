//! Names to choose from while typing, and what Enter does with them.
//!
//! The nearest words above the caret come first, then those below, Rune's own
//! words, modules, and other functions of a table that the caller passes in.
//! After a dot it is fields and methods, after `::` what is in there, and
//! after `fn` what is used and not written yet. There is no knowledge of types
//! beyond what a line such as `let list = []` says.
//!
//! [`Completer::start`] takes a bounded time, looking at some 4 KB of text.
//! [`Completer::step`] goes on when there is time, and the list only gets
//! longer or better.

use core::ops::Range;

use crate::edit::{Editor, Kind, is_word};
use crate::lex::{Class, KEYWORDS, Lexer, Token};
use crate::text::Full;

/// Choices kept, the best first.
pub const CHOICES: usize = 12;
/// Longer names are not offered, in bytes.
pub const NAME_MAX: usize = 48;
/// Bytes looked at before Enter takes a name, and for brackets.
const NEAR: usize = 4096;
/// Those of them that [`Completer::start`] looks at.
const FIRST: usize = 1024;

/// A function, type or constant of Rune or HandOS.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Entry<'a> {
    /// `gui::button`, `Vec::push`, `println!`.
    pub path: &'a str,
    /// `(text, action)`; empty if it is no function.
    pub args: &'a str,
    /// The type of the result, if it has one worth knowing: `Vec`.
    pub gives: &'a str,
    /// One line.
    pub help: &'a str,
    /// Called on a value: `list.push(x)`.
    pub method: bool,
}

impl<'a> Entry<'a> {
    fn name(&self) -> &'a str {
        &self.path[self.name_at()..]
    }

    /// What is before the name: a module or type.
    fn home(&self) -> &'a str {
        &self.path[..self.name_at().saturating_sub(2)]
    }

    /// Where the name begins. For each key every entry is asked.
    fn name_at(&self) -> usize {
        self.path.bytes().rposition(|b| b == b':').map_or(0, |i| i + 1)
    }

    /// The name of an argument, empty behind the last.
    pub fn arg(&self, i: usize) -> &'a str {
        self.args.trim_matches(['(', ')']).split(", ").nth(i).unwrap_or("")
    }

    /// Takes something between its brackets.
    fn has_args(&self) -> bool {
        self.args.len() > 2
    }
}

/// Where the letters of a name are.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum From {
    Text(usize, usize),
    Keyword(usize),
    /// An entry, and which bytes of its path.
    Table(usize, usize, usize),
}

/// What a name stands for, for an icon or letter beside it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sense {
    /// Seen somewhere in the text.
    Word,
    /// A function of this file.
    Fn,
    /// Another declaration of this file.
    Item,
    Field,
    Keyword,
    /// From the table.
    Table,
}

/// Scores: a name that begins as typed, in the same letters or in others, and
/// less for each later place in its group.
const SAME: i32 = 1 << 29;
const OTHER_CASE: i32 = 1 << 28;
const GROUP: i32 = 1 << 24;

#[derive(Clone, Copy, Debug)]
pub struct Choice {
    from: From,
    pub sense: Sense,
    score: i32,
}

impl Choice {
    const NONE: Choice = Choice { from: From::Keyword(0), sense: Sense::Word, score: 0 };

    /// The entry of the table that this is, for its arguments and help.
    pub fn entry(&self) -> Option<usize> {
        match self.from {
            From::Table(i, _, _) => Some(i),
            _ => None,
        }
    }

    /// The name as it is put in.
    pub fn name<'b>(&self, ed: &Editor<'_>, table: &[Entry<'b>], buf: &'b mut [u8; NAME_MAX]) -> &'b str {
        match self.from {
            From::Text(a, b) => ed.text().copy(a..b, buf).unwrap_or(""),
            From::Keyword(i) => KEYWORDS.get(i).copied().unwrap_or(""),
            From::Table(i, a, b) => table.get(i).and_then(|e| e.path.get(a..b)).unwrap_or(""),
        }
    }
}

/// What stands before the word that is being typed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum After {
    Nothing,
    /// A value and a dot. Where the name of the value is, if it has one.
    Dot(usize, usize),
    /// `path::`, where the path is.
    Path(usize, usize),
    /// `fn`: what is used and not written yet.
    Fn,
}

/// The type of a value, as far as it is known.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Type {
    Unknown,
    Known(&'static str),
    Text(usize, usize),
    /// The result of an entry.
    Of(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    /// Lines from the caret up, then down from it; after `fn` from the start.
    Words(usize),
    /// Lines from the start, for what is inside of the path.
    Inside {
        line: usize,
        depth: usize,
        within: Option<usize>,
    },
    /// Lines from the start, to take out the functions that are there.
    Written(usize),
    Done,
}

#[derive(Clone, Debug)]
pub struct Completer {
    choices: [Choice; CHOICES],
    count: usize,
    word: Range<usize>,
    after: After,
    of: Type,
    phase: Phase,
    /// The word is one of the names already.
    whole: bool,
    revision: u32,
    /// Bytes still to be looked at before Enter may choose.
    rest: usize,
}

impl Default for Completer {
    fn default() -> Self {
        Self::new()
    }
}

impl Completer {
    pub const fn new() -> Self {
        Completer {
            choices: [Choice::NONE; CHOICES],
            count: 0,
            word: 0..0,
            after: After::Nothing,
            of: Type::Unknown,
            phase: Phase::Done,
            whole: false,
            revision: 0,
            rest: 0,
        }
    }

    /// The best first. None once the word is complete, so that Enter is a new
    /// line again.
    pub fn choices(&self) -> &[Choice] {
        if self.whole { &[] } else { &self.choices[..self.count] }
    }

    /// The choice that Enter takes and that is to be marked. A function whose
    /// name fits only without its module is offered but not marked.
    pub fn marked(&self) -> Option<usize> {
        self.choices().first().filter(|c| c.score >= OTHER_CASE).map(|_| 0)
    }

    /// The letters typed so far. They end at the caret.
    pub fn word(&self) -> Range<usize> {
        self.word.clone()
    }

    /// Nothing more will be found.
    pub fn is_done(&self) -> bool {
        self.phase == Phase::Done
    }

    /// Begins for the word before the caret, after every key. Offers nothing
    /// inside text and comments, for numbers, and before the first letter
    /// unless a `.` or `::` is there.
    pub fn start(&mut self, ed: &mut Editor<'_>, table: &[Entry<'_>]) {
        let line = ed.text().line_of(ed.caret());
        ed.lex_to(line);
        *self = Completer { revision: ed.revision(), ..Completer::new() };
        let caret = ed.caret();
        // In the middle of a word it is being corrected.
        if ed.text().char_at(caret).is_some_and(is_word) {
            return;
        }
        let word = ed.word_at(caret).start..caret;
        self.word = word.clone();
        // The last tokens before the word.
        let (mut last, mut before) = (None, None);
        // In the brackets behind `fn name`, or between the `|` of a closure.
        let (mut header, mut pipe) = (None, false);
        let mut depth = 0;
        let start = ed.text().start(line);
        for t in Lexer::line(ed.text(), line) {
            if t.start >= word.start {
                break;
            }
            if t.end > word.start || t.end == caret && matches!(t.class, Class::Comment | Class::Doc) {
                // The word is only a part of this one.
                return;
            }
            if t.class != Class::Space {
                depth += i32::from(t.nest);
                if is(ed, t, "fn") {
                    header = Some(depth);
                } else if t.first == b'{' || header.is_some_and(|d| t.nest < 0 && depth <= d) {
                    header = None;
                }
                if is(ed, t, "|") {
                    pipe = !pipe && last.is_some_and(|l: Token| l.nest > 0 || matches!(l.first, b',' | b'='));
                }
                (before, last) = (last, Some(t));
            }
        }
        let inside = Lexer::part(ed.text(), start, word.start, ed.text().state(line).or_start());
        let end = inside.clone().last().map_or(inside.state(), |_| {
            let mut l = inside.clone();
            while l.next().is_some() {}
            l.state()
        });
        let digit = ed.text().char_at(word.start).is_some_and(|c| c.is_ascii_digit());
        if !end.is_code() || !word.is_empty() && digit {
            return;
        }
        self.after = match last {
            Some(t) if t.end == t.start + 1 && t.first == b'.' => match before {
                Some(b) if b.class == Class::Ident || is(ed, b, "self") => After::Dot(b.start, b.end),
                Some(b) => {
                    self.of = if b.first == b')' { self.result(ed, table, b.start) } else { literal(b) };
                    After::Dot(0, 0)
                }
                // A chain that began further up.
                None => {
                    let end = ed.text().end(line.max(1) - 1);
                    if ed.text().char_before(end) == Some(')') {
                        self.of = self.result(ed, table, end - 1);
                    }
                    After::Dot(0, 0)
                }
            },
            Some(t) if is(ed, t, "::") => {
                let mut at = t.start;
                while at > start
                    && (is_word(ed.text().char_before(at).unwrap_or(' ')) || ed.text().byte(at - 1) == b':')
                {
                    at = ed.text().prev(at);
                }
                After::Path(at, t.start)
            }
            Some(t) if is(ed, t, "fn") => After::Fn,
            _ => After::Nothing,
        };
        // Names that are being made up here.
        let names = ["struct", "enum", "mod", "let", "for", "const", "static"];
        let new = pipe || header.is_some_and(|d| depth > d) || last.is_some_and(|t| names.iter().any(|w| is(ed, t, w)));
        if new || word.is_empty() && matches!(self.after, After::Nothing | After::Fn) {
            return;
        }
        if let After::Dot(a, b) = self.after
            && a < b
        {
            self.receiver(ed, table, a..b);
        }
        if self.after == After::Nothing {
            let mut buf = [0; NAME_MAX];
            let typed = ed.text().copy(self.word.clone(), &mut buf).unwrap_or("");
            for (i, k) in KEYWORDS.iter().enumerate() {
                // Words that Rune keeps but does not use yet are no help.
                if begins_alike(k, typed) && !UNUSED.contains(k) {
                    self.offer(ed, table, From::Keyword(i), Sense::Keyword, GROUP + i as i32);
                }
            }
        }
        self.table(ed, table);
        self.phase = match self.after {
            After::Path(..) => Phase::Inside { line: 0, depth: 0, within: None },
            _ => Phase::Words(0),
        };
        self.rest = NEAR;
        self.step(ed, table, FIRST);
    }

    /// Goes on for about `budget` bytes of text. True if the list changed.
    /// Does nothing once the text is another one.
    pub fn step(&mut self, ed: &mut Editor<'_>, table: &[Entry<'_>], budget: usize) -> bool {
        if self.revision != ed.revision() {
            self.phase = Phase::Done;
        }
        let before = self.choices;
        let count = self.count;
        self.rest = self.rest.saturating_sub(budget);
        let mut left = budget;
        while left > 0 && self.phase != Phase::Done {
            let line = match self.phase {
                Phase::Words(n) => {
                    let lines = ed.text().lines();
                    let own = ed.text().line_of(self.word.end);
                    let line = match n {
                        _ if self.after == After::Fn => n,
                        n if n <= own => own - n,
                        n => n,
                    };
                    // What comes now is further away than all there is.
                    let full = self.count == CHOICES && self.choices[CHOICES - 1].score > SAME - GROUP;
                    if line >= lines || full && self.after == After::Nothing {
                        self.phase = if self.after == After::Fn { Phase::Written(0) } else { Phase::Done };
                        continue;
                    }
                    self.phase = Phase::Words(n + 1);
                    self.words(ed, table, line, n);
                    Some(line)
                }
                Phase::Inside { line, depth, within } => {
                    if line >= ed.text().lines() {
                        self.phase = Phase::Done;
                        break;
                    }
                    let (depth, within) = self.inside(ed, table, line, depth, within);
                    self.phase = Phase::Inside { line: line + 1, depth, within };
                    Some(line)
                }
                Phase::Written(line) => {
                    let end = line >= ed.text().lines() || self.count == 0;
                    self.phase = if end { Phase::Done } else { Phase::Written(line + 1) };
                    if !end {
                        self.written(ed, line);
                    }
                    (!end).then_some(line)
                }
                Phase::Done => None,
            };
            left = left.saturating_sub(line.map_or(8, |l| ed.text().end(l) - ed.text().start(l) + 8));
        }
        let same = |a: &Choice, b: &Choice| a.from == b.from;
        count != self.count || !self.choices().iter().zip(&before).all(|(a, b)| same(a, b))
    }

    /// What Enter does in code: it takes the marked choice, or else goes to
    /// the next argument of a call that is in the table, or else it is
    /// [`Editor::enter`].
    ///
    /// The choices are those since the last [`start`](Self::start), which is
    /// for keys that type or delete. After a move of the caret there are none,
    /// so that Enter in the middle of old text only divides the line.
    pub fn enter(&mut self, ed: &mut Editor<'_>, table: &[Entry<'_>]) -> Result<(), Full> {
        // A quick Enter gets the same as a slow one.
        if self.rest > 0 {
            self.step(ed, table, self.rest);
        }
        if self.revision == ed.revision()
            && self.word.end == ed.caret()
            && let Some(i) = self.marked()
        {
            return self.accept(ed, table, i);
        }
        *self = Completer::new();
        if next_argument(ed, table)? { Ok(()) } else { ed.enter() }
    }

    /// Puts a choice in, and for a function the brackets that it needs, with
    /// the quotes of an argument that is always a text. The caret goes to its
    /// first argument, or behind it.
    pub fn accept(&mut self, ed: &mut Editor<'_>, table: &[Entry<'_>], i: usize) -> Result<(), Full> {
        let Some(c) = self.choices().get(i).copied().filter(|_| self.revision == ed.revision()) else { return Ok(()) };
        ed.reserve()?;
        let mut buf = [0; NAME_MAX];
        let name = c.name(ed, table, &mut buf);
        let r = self.word.start..ed.word_at(self.word.end).end;
        let next = ed.text().char_at(r.end);
        let entry = match c.from {
            From::Table(i, _, end) => table.get(i).map(|e| (e, end == e.path.len())),
            _ => None,
        };
        // Between two brackets; `None`: only the name.
        let args = match (c.from, entry) {
            // The table does not say what a macro takes.
            (From::Table(..), Some((_, true))) if name.ends_with('!') => Some(match name {
                "format!" | "print!" | "println!" | "panic!" => "\"\"",
                "file!" | "line!" => "",
                _ => " ",
            }),
            (_, Some((e, true))) if !e.args.is_empty() => Some(if e.has_args() { signs(e.arg(0)) } else { "" }),
            // A handler is given by its name.
            (From::Text(..), _) if wants_fn(ed, table) => None,
            (From::Text(_, end), _) if c.sense == Sense::Fn => Some(if takes_args(ed, end) { " " } else { "" }),
            _ => None,
        }
        .filter(|_| next != Some('('));
        let module = entry.is_some_and(|e| !e.1) && next != Some(':');
        ed.part();
        ed.begin(Kind::Other);
        ed.apply(r.clone(), name)?;
        let mut at = r.start + name.len();
        if module {
            ed.apply(at..at, "::")?;
            at += 2;
        }
        if let Some(args) = args {
            ed.apply(at..at, "()")?;
            at += 1;
            if args.is_empty() {
                at += 1;
            } else {
                ed.core.helpers.add(at);
                at = pair(ed, at, args)?;
            }
        }
        ed.set_caret(at);
        if name == "else" {
            ed.join_else()?;
        }
        ed.finish();
        ed.part();
        // Whoever types these as well does not get them twice.
        let echo = match args {
            Some("") | None => "",
            Some("\"\"") => "\"",
            Some(_) if c.sense == Sense::Fn => "(",
            Some(_) => "",
        };
        ed.core.helpers.echo_at(ed.caret(), if module { ":" } else { echo });
        *self = Completer::new();
        Ok(())
    }

    /// Adds a name if it fits what was typed. `rank`: how many are better.
    fn offer(&mut self, ed: &Editor<'_>, table: &[Entry<'_>], from: From, sense: Sense, rank: i32) {
        let (mut a, mut b) = ([0; NAME_MAX], [0; NAME_MAX]);
        // The text is asked last: most names differ in the first letter.
        if let From::Text(start, end) = from
            && (end - start > NAME_MAX || start == self.word.start || !self.may_fit(ed, start))
        {
            return;
        }
        let choice = Choice { from, sense, score: 0 };
        let name = choice.name(ed, table, &mut a);
        let Some(typed) = ed.text().copy(self.word.clone(), &mut b) else { return };
        let score = match name.get(..typed.len()) {
            Some(s) if s == typed => SAME - rank,
            Some(s) if s.eq_ignore_ascii_case(typed) => OTHER_CASE + GROUP * 8 - rank,
            _ => return,
        };
        if name.len() == typed.len() {
            self.whole |= !name.is_empty() && self.after != After::Fn;
            return;
        }
        let mut c = [0; NAME_MAX];
        if let Some(i) = (0..self.count).find(|&i| self.choices[i].name(ed, table, &mut c) == name) {
            // A function that is known as one stays one.
            if self.choices[i].score >= score {
                if matches!(sense, Sense::Fn | Sense::Item) && self.choices[i].sense == Sense::Word {
                    (self.choices[i].sense, self.choices[i].from) = (sense, from);
                }
                return;
            }
            self.choices.copy_within(i + 1..self.count, i);
            self.count -= 1;
        }
        self.insert(Choice { score, ..choice });
    }

    fn insert(&mut self, choice: Choice) {
        let at = self.choices[..self.count].partition_point(|c| c.score >= choice.score);
        if at < CHOICES {
            let end = self.count.min(CHOICES - 1);
            self.choices.copy_within(at..end, at + 1);
            self.choices[at] = choice;
            self.count = end + 1;
        }
    }

    fn may_fit(&self, ed: &Editor<'_>, start: usize) -> bool {
        self.word.is_empty() || {
            let (a, b) = (ed.text().byte(start), ed.text().byte(self.word.start));
            a.eq_ignore_ascii_case(&b) || a >= 0x80 || a == b'_'
        }
    }

    /// Looks for the last `let` with this name in the function, to know what
    /// the value before the dot is.
    fn receiver(&mut self, ed: &Editor<'_>, table: &[Entry<'_>], name: Range<usize>) {
        let own = ed.text().line_of(name.start);
        for line in (0..=own).rev() {
            let mut last = [None::<Token>; 3];
            for t in Lexer::line(ed.text(), line).take_while(|t| t.start < name.start) {
                if t.class == Class::Space {
                    continue;
                }
                if let [Some(a), Some(b), Some(c)] = last
                    && is(ed, a, "let")
                    && is(ed, c, "=")
                {
                    self.learn(ed, table, (b.start, b.end), t);
                }
                last = [last[1], last[2], Some(t)];
            }
            // Not further than the function.
            let top = ed.first_letter(line) == ed.text().start(line) && !ed.is_blank(line) && line < own;
            if self.of != Type::Unknown || top || name.start - ed.text().start(line) > NEAR {
                return;
            }
        }
    }

    /// What the call gives that ends with the bracket at `close`.
    fn result(&self, ed: &Editor<'_>, table: &[Entry<'_>], close: usize) -> Type {
        let i = ed.enclosing(close, NEAR).and_then(|open| called(ed, table, open)).and_then(|c| c.1);
        i.filter(|&i| !table[i].gives.is_empty()).map_or(Type::Unknown, Type::Of)
    }

    /// `let v = t`: if `v` is the value before the dot, what is it?
    fn learn(&mut self, ed: &Editor<'_>, table: &[Entry<'_>], v: (usize, usize), t: Token) {
        let After::Dot(a, b) = self.after else { return };
        let same = b - a == v.1 - v.0 && (0..b - a).all(|i| ed.text().byte(a + i) == ed.text().byte(v.0 + i));
        if !same || a == b {
            return;
        }
        self.of = literal(t);
        if t.class != Class::Ident {
            return;
        }
        // `Name::new()`, `Name { }` or a function of the table.
        let mut end = t.end;
        while ed.text().is_at(end, "::") {
            end = ed.word_at(end + 2).end;
        }
        let known = table.iter().position(|e| e.path.len() == end - t.start && ed.text().is_at(t.start, e.path));
        self.of = match known {
            Some(i) if !table[i].gives.is_empty() => Type::Of(i),
            _ if ed.text().char_at(t.start).is_some_and(char::is_uppercase) => Type::Text(t.start, t.end),
            _ => Type::Unknown,
        };
    }

    fn is_type(&self, ed: &Editor<'_>, table: &[Entry<'_>], name: &str) -> Option<bool> {
        match self.of {
            Type::Unknown => None,
            Type::Known(k) => Some(k == name),
            Type::Text(a, b) => Some(b - a == name.len() && ed.text().is_at(a, name)),
            Type::Of(i) => Some(table[i].gives == name),
        }
    }

    fn table(&mut self, ed: &Editor<'_>, table: &[Entry<'_>]) {
        let mut buf = [0; NAME_MAX];
        let typed = ed.text().copy(self.word.clone(), &mut buf).unwrap_or("");
        for (i, e) in table.iter().enumerate() {
            let (len, home) = (e.path.len(), e.home());
            let name = len - e.name().len();
            let place = i as i32;
            match self.after {
                After::Dot(..) if e.method => {
                    let type_name = home.rsplit("::").next().unwrap_or(home);
                    // Those of its type, then fields, then others.
                    let group = self.is_type(ed, table, type_name).map_or(2, |yes| if yes { 0 } else { 3 });
                    self.offer(ed, table, From::Table(i, name, len), Sense::Table, group * GROUP + place);
                }
                After::Dot(..) | After::Fn => {}
                After::Path(a, b) => {
                    // The next part of every path that begins like this.
                    let size = b - a;
                    if len > size + 2 && e.path.as_bytes()[size] == b':' && ed.text().is_at(a, &e.path[..size]) {
                        let rest = &e.path[size + 2..];
                        let end = size + 2 + rest.find("::").unwrap_or(rest.len());
                        self.offer(ed, table, From::Table(i, size + 2, end), Sense::Table, GROUP + place);
                    }
                }
                After::Nothing if e.method => {}
                After::Nothing => {
                    let group = if name > 0 { 2 } else { 3 };
                    if typed.is_empty() || begins_alike(e.path, typed) {
                        let end = e.path.find("::").unwrap_or(len);
                        self.offer(ed, table, From::Table(i, 0, end), Sense::Table, group * GROUP + place);
                    }
                    // The name alone finds the whole path, if some of it was
                    // typed.
                    if name > 0 && typed.len() > 1 && len <= NAME_MAX && e.path[name..].starts_with(typed) {
                        self.insert(Choice { from: From::Table(i, 0, len), sense: Sense::Table, score: -place });
                    }
                }
            }
        }
    }

    /// A word that is offered as a module with its `::`.
    fn is_module(&self, ed: &Editor<'_>, table: &[Entry<'_>], t: Token) -> bool {
        let len = t.end - t.start;
        ed.text().is_at(t.end, "::")
            && self.may_fit(ed, t.start)
            && table.iter().any(|e| {
                !e.method && e.path.as_bytes().get(len) == Some(&b':') && ed.text().is_at(t.start, &e.path[..len])
            })
    }

    /// Names on one line, the `n`th that is looked at.
    fn words(&mut self, ed: &Editor<'_>, table: &[Entry<'_>], line: usize, n: usize) {
        const MOST: i32 = 512;
        let mut last = None::<Token>;
        for (i, t) in Lexer::line(ed.text(), line).enumerate() {
            if matches!(t.class, Class::Space | Class::Comment | Class::Doc) {
                continue;
            }
            // Below the caret and after `fn` the first is the nearest.
            let i = (i as i32).min(MOST - 1);
            let down = self.after == After::Fn || t.start > self.word.start;
            let rank = n as i32 * MOST + if down { i } else { MOST - 1 - i };
            let after = |s: &str| last.is_some_and(|l| is(ed, l, s));
            let from = From::Text(t.start, t.end);
            let next = ed.text().byte(t.end);
            let key = next == b':' && ed.text().byte(t.end + 1) != b':';
            let name = t.class == Class::Ident && t.first != b'\'';
            let method = after("fn") && ed.text().is_at(t.end, "(self");
            let items = ["struct", "enum", "mod", "const", "static"];
            match self.after {
                After::Dot(..) if name && method => self.offer(ed, table, from, Sense::Fn, GROUP + rank),
                After::Dot(..) if name && (key || after(".") && next != b'(') => {
                    self.offer(ed, table, from, Sense::Field, GROUP + rank);
                }
                After::Fn if name && !key && !after("fn") && !after(".") && !ed.text().is_at(t.end, "::") => {
                    self.offer(ed, table, from, Sense::Word, rank);
                }
                After::Nothing if t.class == Class::Keyword => self.offer(ed, table, from, Sense::Keyword, rank),
                After::Nothing if name && after("fn") && !method => self.offer(ed, table, from, Sense::Fn, rank),
                After::Nothing if name && items.into_iter().any(after) => {
                    self.offer(ed, table, from, Sense::Item, rank);
                }
                After::Nothing if name && !method && !after("::") && !self.is_module(ed, table, t) => {
                    self.offer(ed, table, from, Sense::Word, rank);
                }
                _ => {}
            }
            last = Some(t);
        }
    }

    /// Takes a function that begins on this line out of the choices.
    fn written(&mut self, ed: &Editor<'_>, line: usize) {
        let mut last = None;
        for t in Lexer::line(ed.text(), line).filter(|t| t.class != Class::Space) {
            if last.is_some_and(|l| is(ed, l, "fn")) {
                let (mut a, mut b) = ([0; NAME_MAX], [0; NAME_MAX]);
                let name = ed.text().copy(t.start..t.end, &mut a);
                if let Some(i) = (0..self.count).find(|&i| Some(self.choices[i].name(ed, &[], &mut b)) == name) {
                    self.choices.copy_within(i + 1..self.count, i);
                    self.count -= 1;
                }
            }
            last = Some(t);
        }
    }

    /// Names on one line that belong to the path before the caret: variants of
    /// that enum, functions of that type, items of that module.
    fn inside(
        &mut self,
        ed: &Editor<'_>,
        table: &[Entry<'_>],
        line: usize,
        mut depth: usize,
        mut within: Option<usize>,
    ) -> (usize, Option<usize>) {
        let After::Path(a, b) = self.after else { return (0, None) };
        // Those written first come first.
        let mut rank = (line as i32).min(GROUP / 512 - 1) * 512;
        // Only the last part of the path is a name of this file.
        let mut from = b;
        while from > a && ed.text().byte(from - 1) != b':' {
            from -= 1;
        }
        let len = b - from;
        let named = |t: Token| {
            t.end - t.start == len && (0..len).all(|i| ed.text().byte(t.start + i) == ed.text().byte(from + i))
        };
        let mut last: Option<Token> = None;
        let mut opens = false;
        for t in Lexer::line(ed.text(), line) {
            if matches!(t.class, Class::Space | Class::Comment | Class::Doc | Class::Attribute) {
                continue;
            }
            let after = |s: &str| last.is_some_and(|l| is(ed, l, s));
            if t.nest > 0 {
                depth += 1;
                if opens && t.first == b'{' {
                    within = Some(depth);
                    opens = false;
                }
            } else if t.nest < 0 {
                depth = depth.saturating_sub(1);
                within = within.filter(|&w| depth >= w);
            } else if t.class == Class::Ident {
                let place = From::Text(t.start, t.end);
                rank += 1;
                if ["enum", "impl", "mod"].into_iter().any(after) && named(t) {
                    opens = true;
                } else if within == Some(depth) {
                    let start = last.is_none_or(|l| matches!(l.first, b'{' | b',') || l.nest < 0);
                    if after("fn") {
                        self.offer(ed, table, place, Sense::Fn, rank);
                    } else if start || ["struct", "enum", "mod", "const"].into_iter().any(after) {
                        self.offer(ed, table, place, Sense::Item, rank);
                    }
                }
            }
            last = Some(t);
        }
        (depth, within)
    }
}

/// Kept for later by Rune, without a meaning today.
static UNUSED: [&str; 19] = [
    "abstract", "alignof", "become", "default", "do", "extern", "final", "macro", "mut", "offsetof", "override",
    "priv", "proc", "pure", "ref", "sizeof", "typeof", "virtual", "unsafe",
];

fn is(ed: &Editor<'_>, t: Token, s: &str) -> bool {
    t.end - t.start == s.len() && ed.text().is_at(t.start, s)
}

/// The first letters are the same or differ only in case.
fn begins_alike(a: &str, b: &str) -> bool {
    a.bytes().next().zip(b.bytes().next()).is_some_and(|(a, b)| a.eq_ignore_ascii_case(&b))
}

/// The type of a value that begins or ends with this token.
fn literal(t: Token) -> Type {
    match t.class {
        Class::Str if t.first != b'b' => Type::Known("String"),
        Class::Template => Type::Known("String"),
        Class::Punctuation if matches!(t.first, b'[' | b']') => Type::Known("Vec"),
        Class::Punctuation if t.first == b'#' => Type::Known("Object"),
        Class::Char => Type::Known("char"),
        _ => Type::Unknown,
    }
}

/// The signs of an argument that is always a text or a list, by its name.
fn signs(arg: &str) -> &'static str {
    match arg {
        "title" | "text" | "label" | "name" | "key" | "question" | "verb" | "url" | "format" => "\"\"",
        "parts" | "values" | "texts" => "[]",
        _ => " ",
    }
}

/// Puts a pair of signs at `at`, unless they are blank, and returns the place
/// between them.
fn pair(ed: &mut Editor<'_>, at: usize, signs: &str) -> Result<usize, Full> {
    if signs == " " || !ed.assist.pairs {
        return Ok(at);
    }
    ed.apply(at..at, signs)?;
    ed.core.helpers.add(at + 1);
    Ok(at + 1)
}

/// The argument at the caret is a function, given by its name.
fn wants_fn(ed: &Editor<'_>, table: &[Entry<'_>]) -> bool {
    let arg = call(ed, table).and_then(|c| Some(table.get(c.entry?)?.arg(c.arg)));
    arg == Some("fn")
}

/// At the end of an argument, goes to the next one: with the comma, and with
/// the quotes or brackets that it always has. False if there is none, or
/// nothing was written yet.
pub fn next_argument(ed: &mut Editor<'_>, table: &[Entry<'_>]) -> Result<bool, Full> {
    let (from, line) = (ed.caret(), ed.text().line_of(ed.caret()));
    if !ed.selection().is_empty() {
        return Ok(false);
    }
    // Past the quote that closes the argument.
    let quote = matches!(ed.text().byte(from), b'"' | b'`') as usize;
    let last = ed.text().char_before(from);
    if ed.text().byte(from + quote) != b')' || quote == 0 && last.is_none_or(|c| "([{ ,".contains(c)) {
        return Ok(false);
    }
    ed.go_to(from + quote, false);
    let next = call(ed, table).and_then(|c| Some(table.get(c.entry?)?.arg(c.arg + 1))).unwrap_or("");
    let ends = Lexer::line(ed.text(), line).any(|t| t.end == from + quote);
    if next.is_empty() || !ends {
        ed.go_to(from, false);
        return Ok(false);
    }
    ed.reserve()?;
    let at = from + quote;
    ed.part();
    ed.begin(Kind::Other);
    ed.apply(at..at, ", ")?;
    let signs = signs(next);
    let at = pair(ed, at + 2, signs)?;
    ed.set_caret(at);
    ed.finish();
    ed.part();
    ed.core.helpers.echo_at(at, if signs == "\"\"" { "\"" } else { "" });
    Ok(true)
}

/// A function of the text wants something between its brackets.
fn takes_args(ed: &Editor<'_>, name_end: usize) -> bool {
    !["()", "(self)", ""].iter().any(|s| !s.is_empty() && ed.text().is_at(name_end, s))
}

/// The call that the caret is in.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Call {
    /// The name with its path.
    pub name: Range<usize>,
    /// Which argument, from 0.
    pub arg: usize,
    /// The entry of the table, if there is one that fits.
    pub entry: Option<usize>,
}

/// The call around the caret, to show its arguments.
pub fn call(ed: &Editor<'_>, table: &[Entry<'_>]) -> Option<Call> {
    let open = ed.enclosing(ed.caret(), NEAR).filter(|&o| ed.text().byte(o) == b'(')?;
    let (name, entry) = called(ed, table, open)?;
    let mut arg = 0;
    let mut depth = 0;
    let from = ed.text().line_of(open);
    for line in from..=ed.text().line_of(ed.caret()) {
        for t in Lexer::line(ed.text(), line).filter(|t| t.start > open).take_while(|t| t.end <= ed.caret()) {
            depth += i32::from(t.nest);
            arg += usize::from(depth == 0 && t.class == Class::Punctuation && t.first == b',');
        }
    }
    Some(Call { name, arg, entry })
}

/// The name before the bracket of a call, and its entry in the table.
fn called(ed: &Editor<'_>, table: &[Entry<'_>], open: usize) -> Option<(Range<usize>, Option<usize>)> {
    let mut start = open;
    while start > 0 && ed.text().char_before(start).is_some_and(|c| is_word(c) || matches!(c, ':' | '!')) {
        start = ed.text().prev(start);
    }
    let name = start..open;
    if name.is_empty() {
        return None;
    }
    let method = start > 0 && ed.text().byte(start - 1) == b'.';
    let fits = |e: &Entry<'_>| {
        let s = if method { e.name() } else { e.path };
        e.method == method && s.len() == open - start && ed.text().is_at(start, s)
    };
    Some((name, table.iter().position(fits)))
}

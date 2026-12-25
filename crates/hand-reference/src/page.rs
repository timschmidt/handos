//! An unpacked page: its lines, rows, links and examples.

use core::fmt;

use crate::format::{form, line, mark};
use crate::{Entry, Id};

/// What a line is. It decides font, indent and frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Heading,
    Text,
    /// One point of a list.
    Item,
    /// Something to look out for.
    Note,
    /// How the function is called.
    Declaration,
    Code,
    /// What the example above prints.
    Output,
    /// Pages with more about it: only links with commas between them.
    See,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Style {
    #[default]
    Plain,
    /// Code inside a text.
    Code,
    Bold,
    Keyword,
    /// A text or a number in code.
    Literal,
    Comment,
}

/// How a piece of text looks and where it leads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub style: Style,
    pub link: Option<Id>,
}

impl Look {
    pub(crate) const PLAIN: Self = Self { style: Style::Plain, link: None };

    /// The look after the mark `c`, whose link follows in `rest`; and how many
    /// bytes of `rest` belong to it. `None` if `c` is no mark.
    fn after(c: char, rest: &str) -> Option<(Self, usize)> {
        let style = |style| Some((Self { style, link: None }, 0));
        match c {
            mark::END => style(Style::Plain),
            mark::CODE => style(Style::Code),
            mark::BOLD => style(Style::Bold),
            mark::KEYWORD => style(Style::Keyword),
            mark::LITERAL => style(Style::Literal),
            mark::COMMENT => style(Style::Comment),
            mark::LINK => {
                let digits = rest.as_bytes().first_chunk::<3>().filter(|d| d.iter().all(|b| (48..112).contains(b)));
                let n = digits.map(|d| d.iter().fold(0u32, |n, b| n << 6 | u32::from(b - 48)));
                let link = n.and_then(|n| u16::try_from(n).ok()).map(Id);
                Some((Self { style: Style::Plain, link }, if digits.is_some() { 3 } else { 0 }))
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span<'p> {
    pub text: &'p str,
    pub look: Look,
}

/// The pieces of a line or row that look the same.
#[derive(Clone, Debug)]
pub struct Spans<'p> {
    rest: &'p str,
    look: Look,
}

impl<'p> Spans<'p> {
    pub(crate) fn new(text: &'p str, look: Look) -> Self {
        Self { rest: text, look }
    }
}

impl<'p> Iterator for Spans<'p> {
    type Item = Span<'p>;

    fn next(&mut self) -> Option<Span<'p>> {
        loop {
            let first = self.rest.chars().next()?;
            let after = &self.rest[first.len_utf8()..];
            if let Some((look, used)) = Look::after(first, after) {
                (self.look, self.rest) = (look, &after[used..]);
                continue;
            }
            let end = self.rest.find(|c| Look::after(c, "").is_some()).unwrap_or(self.rest.len());
            let (text, rest) = self.rest.split_at(end);
            self.rest = rest;
            return Some(Span { text, look: self.look });
        }
    }
}

/// The columns and letters of the caller.
pub trait Measure {
    /// Pixels for a line of this kind.
    fn width(&self, kind: LineKind) -> i32;
    /// Pixels that a letter takes.
    fn advance(&self, kind: LineKind, style: Style, c: char) -> i32;
}

/// One page, unpacked.
#[derive(Clone, Copy, Debug)]
pub struct Page<'m> {
    pub entry: Entry<'m>,
    pub(crate) text: &'m str,
}

impl<'m> Page<'m> {
    /// The lines with their marks.
    pub(crate) fn lines(&self) -> impl Iterator<Item = (LineKind, &'m str)> + use<'m> {
        self.text.lines().filter_map(split)
    }

    /// The page in rows on the screen.
    pub fn rows<M: Measure>(&self, measure: M) -> Rows<'m, M> {
        Rows { rest: self.text, line: None, example: 0, measure }
    }

    /// The examples that can be tried.
    #[must_use]
    pub fn examples(&self) -> Examples<'m> {
        Examples { rest: self.text }
    }

    /// The pages that this one leads to.
    pub fn links(&self) -> impl Iterator<Item = Id> + use<'m> {
        self.lines().flat_map(|l| Spans::new(l.1, Look::PLAIN)).filter_map(|s| s.look.link)
    }
}

/// Kind and text of a line. `None` for the start of an example and for lines
/// that this version does not know.
fn split(text: &str) -> Option<(LineKind, &str)> {
    let kind = match *text.as_bytes().first()? {
        line::HEADING => LineKind::Heading,
        line::TEXT => LineKind::Text,
        line::ITEM => LineKind::Item,
        line::NOTE => LineKind::Note,
        line::DECLARATION => LineKind::Declaration,
        line::CODE => LineKind::Code,
        line::OUTPUT => LineKind::Output,
        line::SEE => LineKind::See,
        _ => return None,
    };
    Some((kind, &text[1..]))
}

/// One row on the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'m> {
    pub kind: LineKind,
    /// The first row of its line; the others go on with it.
    pub first: bool,
    /// The number of the example that starts with this row, for "Try".
    pub example: Option<usize>,
    text: &'m str,
    look: Look,
}

impl<'m> Row<'m> {
    /// Pieces from left to right.
    #[must_use]
    pub fn spans(&self) -> Spans<'m> {
        Spans::new(self.text, self.look)
    }
}

/// The rows of a page, from the top.
#[derive(Clone, Debug)]
pub struct Rows<'m, M> {
    rest: &'m str,
    /// What is left of the present line, and its look there.
    line: Option<(LineKind, &'m str, Look)>,
    /// Examples that can be tried so far.
    example: usize,
    measure: M,
}

impl<'m, M: Measure> Iterator for Rows<'m, M> {
    type Item = Row<'m>;

    fn next(&mut self) -> Option<Row<'m>> {
        let (mut first, mut example) = (false, None);
        let (kind, text, look) = match self.line.take() {
            Some(l) => l,
            None => loop {
                if self.rest.is_empty() {
                    return None;
                }
                let (text, rest) = self.rest.split_once('\n').unwrap_or((self.rest, ""));
                self.rest = rest;
                if can_try(text) {
                    example = Some(self.example);
                    self.example += 1;
                }
                if let Some((kind, text)) = split(text) {
                    first = true;
                    break (kind, text, Look::PLAIN);
                }
            },
        };
        let (shown, next) = self.cut(kind, text, look);
        self.line = next.map(|(at, look)| (kind, &text[at..], look));
        Some(Row { kind, first, example, text: &text[..shown], look })
    }
}

impl<M: Measure> Rows<'_, M> {
    /// How many bytes go into this row, and where the next one starts. Breaks
    /// at spaces; a word that is wider than the row is cut.
    fn cut(&self, kind: LineKind, text: &str, mut look: Look) -> (usize, Option<(usize, Look)>) {
        let width = self.measure.width(kind);
        let (mut x, mut at, mut space, mut letters, mut indent) = (0, 0, None, 0, false);
        while let Some(c) = text[at..].chars().next() {
            let after = at + c.len_utf8();
            if let Some((l, used)) = Look::after(c, &text[after..]) {
                (look, at) = (l, after + used);
                continue;
            }
            x += self.measure.advance(kind, look.style, c);
            // A space may hang over the edge: nothing of it is seen. The
            // indent of code is no place to break.
            if c == ' ' {
                if letters > 0 {
                    space = Some((at, after, look));
                }
                indent |= letters == 0;
            } else if x > width && (letters > 0 || indent) {
                // An indent that fills the row alone has it for itself.
                let (end, next, look) = space.unwrap_or((at, at, look));
                return (end, Some((next, look)));
            } else {
                letters += 1;
            }
            at = after;
        }
        (text.len(), None)
    }
}

fn can_try(text: &str) -> bool {
    matches!(text.as_bytes(), [line::EXAMPLE, form, ..] if form::around(*form).is_some())
}

/// An example as a program. Writing it (`write!(out, "{example}")`) gives the
/// source for a new project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Example<'m> {
    form: u8,
    /// Lines of code, and what follows them.
    lines: &'m str,
}

impl fmt::Display for Example<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (before, after) = form::around(self.form).unwrap_or_default();
        f.write_str(before)?;
        for l in self.lines.lines().map_while(|l| l.strip_prefix(line::CODE as char)) {
            if !before.is_empty() && !l.is_empty() {
                f.write_str("    ")?;
            }
            Spans::new(l, Look::PLAIN).try_for_each(|s| f.write_str(s.text))?;
            f.write_str("\n")?;
        }
        f.write_str(after)
    }
}

/// The examples of a page that can be tried.
#[derive(Clone, Debug)]
pub struct Examples<'m> {
    rest: &'m str,
}

impl<'m> Iterator for Examples<'m> {
    type Item = Example<'m>;

    fn next(&mut self) -> Option<Example<'m>> {
        while !self.rest.is_empty() {
            let (text, rest) = self.rest.split_once('\n').unwrap_or((self.rest, ""));
            self.rest = rest;
            if can_try(text) {
                return Some(Example { form: text.as_bytes()[1], lines: rest });
            }
        }
        None
    }
}

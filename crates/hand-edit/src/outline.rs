//! What a file declares: functions, structs, enums, modules and constants.
//!
//! Only the word and the name behind it count, so code that does not compile
//! has an outline too. How deep an item is follows from the indentation when
//! the brackets do not fit.

use crate::edit::Editor;
use crate::lex::{Class, Lexer, Token};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sort {
    Fn,
    Struct,
    Enum,
    /// `impl Name`: the name is that of the type.
    Impl,
    Mod,
    /// `const` and `static`.
    Const,
}

/// A declaration. 16 bytes; the name is in the text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Item {
    pub sort: Sort,
    /// How many items it is inside of.
    pub depth: u8,
    pub line: u32,
    /// Where the name is.
    pub name: u32,
    pub len: u16,
}

impl Item {
    pub const NONE: Item = Item { sort: Sort::Fn, depth: 0, line: 0, name: 0, len: 0 };

    pub fn range(&self) -> core::ops::Range<usize> {
        self.name as usize..self.name as usize + self.len as usize
    }
}

/// Goes through the text by and by, as a long one takes some milliseconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct Outline {
    revision: Option<u32>,
    line: usize,
    count: usize,
    /// There were more items than places for them.
    pub cut: bool,
    /// Columns of the items around, the outermost first.
    around: [u8; 8],
    depth: usize,
}

impl Outline {
    pub fn new() -> Self {
        Self::default()
    }

    /// Goes on for about `budget` bytes, from the start after a change. True
    /// when `items` has them all, see [`count`](Self::count).
    pub fn step(&mut self, ed: &mut Editor<'_>, items: &mut [Item], budget: usize) -> bool {
        if self.revision != Some(ed.revision()) {
            *self = Outline { revision: Some(ed.revision()), ..Outline::default() };
        }
        // The states of the lexer first, or strings would be taken for code.
        ed.core.lex(budget, usize::MAX);
        if ed.core.is_stale() {
            return false;
        }
        let mut left = budget;
        while self.line < ed.text().lines() {
            if left == 0 {
                return false;
            }
            self.read(ed, items);
            left = left.saturating_sub(ed.text().end(self.line) - ed.text().start(self.line) + 8);
            self.line += 1;
        }
        true
    }

    /// Items found so far.
    pub fn count(&self) -> usize {
        self.count
    }

    fn read(&mut self, ed: &Editor<'_>, items: &mut [Item]) {
        let text = ed.text();
        // A keyword that waits for its name.
        let mut sort = None;
        let mut first = true;
        for t in Lexer::line(text, self.line) {
            if matches!(t.class, Class::Space | Class::Comment | Class::Doc | Class::Attribute) {
                continue;
            }
            if let Some(s) = sort.take()
                && matches!(t.class, Class::Ident | Class::Macro)
            {
                self.add(ed, items, s, t);
            } else if t.class == Class::Keyword {
                let is = |s: &str| t.end - t.start == s.len() && text.is_at(t.start, s);
                sort = match () {
                    _ if is("fn") => Some(Sort::Fn),
                    _ if is("struct") => Some(Sort::Struct),
                    _ if is("enum") => Some(Sort::Enum),
                    _ if is("impl") => Some(Sort::Impl),
                    _ if is("mod") => Some(Sort::Mod),
                    _ if is("const") || is("static") => Some(Sort::Const),
                    _ => None,
                };
            }
            if first && t.nest < 0 {
                // A bracket that closes at this column ends what is deeper.
                let col = ed.column(t.start);
                while self.depth > 0 && usize::from(self.around[self.depth - 1]) >= col {
                    self.depth -= 1;
                }
            }
            first = false;
        }
    }

    fn add(&mut self, ed: &Editor<'_>, items: &mut [Item], sort: Sort, t: Token) {
        let col = ed.column(ed.first_letter(self.line)).min(255);
        while self.depth > 0 && usize::from(self.around[self.depth - 1]) >= col {
            self.depth -= 1;
        }
        let len = (t.end - t.start).min(usize::from(u16::MAX)) as u16;
        let item = Item { sort, depth: self.depth as u8, line: self.line as u32, name: t.start as u32, len };
        match items.get_mut(self.count) {
            Some(i) => {
                *i = item;
                self.count += 1;
            }
            None => self.cut = true,
        }
        if self.depth < self.around.len() {
            self.around[self.depth] = col as u8;
            self.depth += 1;
        }
    }
}

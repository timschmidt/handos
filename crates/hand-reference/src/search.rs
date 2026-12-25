//! Finding pages.

use crate::format::MAX_PAGES;
use crate::{Entry, Id, Kind, Reference};

/// The most hits that a search keeps.
pub const MAX_HITS: usize = 60;
/// More words in a query do not make it better.
const MAX_TERMS: usize = 8;

/// The result of a search, best first, and the room to make it.
pub struct Found {
    score: [u16; MAX_PAGES],
    /// How many of the query's words each page has.
    terms: [u8; MAX_PAGES],
    hits: [u16; MAX_HITS],
    len: usize,
    /// Pages that fit, also those beyond the last hit.
    pub all: usize,
}

impl Found {
    #[must_use]
    pub const fn new() -> Self {
        Self { score: [0; MAX_PAGES], terms: [0; MAX_PAGES], hits: [0; MAX_HITS], len: 0, all: 0 }
    }

    /// The pages, best first.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = Id> + '_ {
        self.hits[..self.len].iter().map(|h| Id(*h))
    }

    #[must_use]
    pub fn best(&self) -> Option<Id> {
        self.iter().next()
    }

    fn clear(&mut self) {
        self.score.fill(0);
        self.terms.fill(0);
        (self.len, self.all) = (0, 0);
    }

    fn raise(&mut self, id: Id, score: u16) {
        if let Some(s) = self.score.get_mut(usize::from(id.0)) {
            *s = score.max(*s);
        }
    }

    /// Puts the best pages in order. With equal scores the page order counts.
    fn sort(&mut self) {
        for (i, s) in self.score.iter().enumerate().filter(|s| *s.1 > 0) {
            self.all += 1;
            let at = self.hits[..self.len].partition_point(|h| self.score[usize::from(*h)] >= *s);
            if at < MAX_HITS {
                self.len = (self.len + 1).min(MAX_HITS);
                self.hits.copy_within(at..self.len - 1, at + 1);
                self.hits[at] = i as u16;
            }
        }
    }
}

impl Default for Found {
    fn default() -> Self {
        Self::new()
    }
}

fn starts(text: &str, with: &str) -> bool {
    text.as_bytes().get(..with.len()).is_some_and(|t| t.eq_ignore_ascii_case(with.as_bytes()))
}

fn contains(text: &str, part: &str) -> bool {
    text.as_bytes().windows(part.len().max(1)).any(|w| w.eq_ignore_ascii_case(part.as_bytes()))
}

/// Whether `path` ends with the parts of `end`: `std::vec::Vec` with `Vec`,
/// but not `BitVec`.
fn ends(path: &str, end: &str) -> bool {
    let Some(at) = path.len().checked_sub(end.len()) else { return false };
    let before = &path.as_bytes()[..at];
    path.as_bytes()[at..].eq_ignore_ascii_case(end.as_bytes()) && (before.is_empty() || before.ends_with(b"::"))
}

/// Points for a name, 0 if it does not fit.
fn by_name(e: &Entry<'_>, query: &str) -> u16 {
    // `push(`, `list.push` and `println!` mean the name.
    let query = query.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '_');
    let query = query.rsplit('.').next().unwrap_or(query);
    let q = query.trim_matches(|c: char| !c.is_alphanumeric() && c != '_');
    if q.is_empty() {
        return 0;
    }
    // The same name often belongs to a type and to functions.
    let bonus = match e.kind {
        Kind::Chapter => 40,
        Kind::Module | Kind::Type | Kind::Trait => 30,
        Kind::Macro => 20,
        Kind::Function | Kind::Constant => 10,
        Kind::Method => 0,
    } + if e.is_handos() { 5 } else { 0 }
        // `ui::list` before `ui::List`.
        + if e.name.ends_with(q) { 25 } else { 0 };
    let score = if e.name.eq_ignore_ascii_case(q) || ends(e.name, q) || e.topics().any(|t| t.eq_ignore_ascii_case(q)) {
        900
    } else if starts(e.short(), q) || e.topics().any(|t| starts(t, q)) {
        600
    } else if q.len() >= 3 && q.contains("::") && contains(e.name, q) {
        500
    } else if q.len() >= 3 && contains(e.short(), q) {
        400
    } else {
        return 0;
    };
    score + bonus
}

/// A number with seven bits to a byte, and what follows.
fn varint(b: &[u8]) -> Option<(usize, &[u8])> {
    let mut n = 0;
    for (i, v) in b.iter().enumerate().take(4) {
        n |= usize::from(v & 127) << (7 * i);
        if v & 128 == 0 {
            return Some((n, &b[i + 1..]));
        }
    }
    None
}

impl<'a> Reference<'a> {
    /// Word number `n` of the index and its list of pages.
    fn word(&self, n: usize) -> Option<(&'a [u8], &'a [u8])> {
        let b = self.index.get(u32::from_le_bytes(*self.words.get(n)?) as usize..)?;
        let (len, rest) = b.split_first()?;
        rest.split_at_checked(usize::from(*len))
    }

    /// Adds the pages that have a word starting with `term`.
    fn by_word(&self, term: &str, number: u8, found: &mut Found) {
        let mut small = [0; 32];
        let Some(small) = small.get_mut(..term.len()) else { return };
        small.copy_from_slice(term.as_bytes());
        small.make_ascii_lowercase();
        let from = {
            let (mut a, mut b) = (0, self.words.len());
            while a < b {
                let middle = a.midpoint(b);
                if self.word(middle).is_some_and(|w| w.0 < &*small) { a = middle + 1 } else { b = middle }
            }
            a
        };
        for n in from..self.words.len() {
            let Some((word, list)) = self.word(n).filter(|w| w.0.starts_with(small)) else { return };
            let points = if word.len() == small.len() { 12 } else { 5 };
            let Some((count, mut list)) = varint(list) else { return };
            let mut page = 0;
            for _ in 0..count {
                let Some((v, rest)) = varint(list) else { return };
                list = rest;
                page += v >> 1;
                let Some(terms) = found.terms.get_mut(page).filter(|_| page < self.len()) else { return };
                // Only pages that have all the words before this one.
                if *terms == number || *terms == number + 1 {
                    *terms = number + 1;
                    let points = if v & 1 == 1 { points * 3 } else { points };
                    found.score[page] = found.score[page].saturating_add(points).min(390);
                }
            }
        }
    }

    /// Finds pages while the query is typed: by name (`push`, `Vec::pu`,
    /// `ui::`), by topic (`dialog`), and by words in the text, of which all
    /// must be there and the last may be unfinished.
    pub fn search(&self, query: &str, found: &mut Found) {
        found.clear();
        let query = query.trim();
        let mut number = 0;
        for term in query.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|t| !t.is_empty()).take(MAX_TERMS) {
            self.by_word(term, number, found);
            number += 1;
        }
        for (s, t) in found.score.iter_mut().zip(&found.terms) {
            if *t < number {
                *s = 0;
            }
        }
        for e in self.entries() {
            found.raise(e.id, by_name(&e, query));
        }
        found.sort();
    }

    /// Finds the page for the word at byte `at` of a line of code: a keyword,
    /// a function with its path, a macro, or a method after a point. For a
    /// method that several types have, all of them are found.
    pub fn look_up(&self, line: &str, at: usize, found: &mut Found) {
        const EXACT: u16 = 10;
        found.clear();
        let part = |c: char| c.is_alphanumeric() || c == '_' || c == ':';
        let at = (0..=at.min(line.len())).rev().find(|i| line.is_char_boundary(*i)).unwrap_or(0);
        let start = line[..at].char_indices().rev().take_while(|c| part(c.1)).last().map_or(at, |c| c.0);
        // On `ui` in `ui::list` it is the module that is meant.
        let word = |c: char| part(c) && c != ':';
        let end = line[at..].find(|c| !word(c)).map_or(line.len(), |i| at + i);
        let path = line[start..end].trim_matches(':');
        if path.is_empty() {
            return;
        }
        let method = line[..start].ends_with('.') && !line[..start].ends_with("..");
        let is_macro = line[end..].starts_with('!') && !line[end..].starts_with("!=");
        for e in self.entries() {
            let fits = ends(e.name, path) || e.topics().any(|t| t == path);
            // Capital letters count here: `Vec` is no `vec`.
            let exact = e.short() == path.rsplit("::").next().unwrap_or(path) || e.kind == Kind::Chapter;
            let kind = match e.kind {
                Kind::Method => method || path.contains("::"),
                Kind::Macro => is_macro,
                _ => !method && !is_macro,
            };
            if fits && kind {
                let score = if exact { EXACT } else { 1 } + u16::from(e.kind != Kind::Chapter);
                found.raise(e.id, score);
            }
        }
        // `ui::list` does not mean `ui::List`, but better that than nothing.
        if found.score.iter().any(|s| *s >= EXACT) {
            found.score.iter_mut().filter(|s| **s < EXACT).for_each(|s| *s = 0);
        }
        found.sort();
    }

    /// What can stand at the end of `before`, the text up to the cursor: after
    /// `ui::pa` functions of `ui`, after `.pu` methods, otherwise modules,
    /// macros and types. In page order; a name that several types have comes
    /// several times.
    pub fn complete<'s>(&self, before: &'s str) -> impl Iterator<Item = Entry<'a>> + use<'a, 's> {
        let part = |c: &(usize, char)| c.1.is_alphanumeric() || c.1 == '_' || c.1 == ':';
        let start = before.char_indices().rev().take_while(part).last().map_or(before.len(), |c| c.0);
        let typed = &before[start..];
        let method = before[..start].ends_with('.') && !before[..start].ends_with("..");
        let (path, name) = typed.rsplit_once("::").map_or((None, typed), |(p, n)| (Some(p), n));
        self.entries().filter(move |e| {
            e.kind != Kind::Chapter
                && e.short().starts_with(name)
                && match path {
                    Some(p) => !p.is_empty() && ends(e.path(), p),
                    None if method => e.kind == Kind::Method,
                    None => !name.is_empty() && matches!(e.kind, Kind::Module | Kind::Macro | Kind::Type),
                }
        })
    }
}

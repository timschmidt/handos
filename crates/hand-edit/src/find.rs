//! Finding and replacing.

use core::ops::Range;

use crate::edit::{Editor, Kind, is_word};
use crate::text::Full;

/// How to compare.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Find {
    /// `A` and `a` are different.
    pub case: bool,
    /// Only whole words.
    pub word: bool,
}

impl Editor<'_> {
    /// The end of `what` if it is at `at`.
    fn matches(&self, at: usize, what: &str, how: Find) -> Option<usize> {
        let mut to = at;
        for w in what.chars() {
            let c = self.text().char_at(to)?;
            if c != w && (how.case || !c.to_lowercase().eq(w.to_lowercase())) {
                return None;
            }
            to += c.len_utf8();
        }
        let inside = |c: Option<char>| c.is_some_and(is_word);
        let part = inside(self.text().char_before(at)) || inside(self.text().char_at(to));
        (to > at && !(how.word && part)).then_some(to)
    }

    /// The first place at or behind `from`.
    pub fn find(&self, what: &str, from: usize, how: Find) -> Option<Range<usize>> {
        let first = what.chars().next()?;
        let mut from = self.text().floor(from);
        loop {
            // Most of the time goes into this search for the first byte.
            let mut skip = 0;
            for part in self.text().bytes(from..self.text().len()) {
                let hit = if !first.is_ascii() || !how.case && matches!(first, 'k' | 'K' | 's' | 'S') {
                    // Two letters outside ASCII have these as small letters.
                    part.iter().position(|&b| b >= 0x80 || b.eq_ignore_ascii_case(&(first as u32 as u8)))
                } else if how.case {
                    part.iter().position(|&b| b == first as u8)
                } else {
                    let (a, b) = (first.to_ascii_lowercase() as u8, first.to_ascii_uppercase() as u8);
                    part.iter().position(|&x| x == a || x == b)
                };
                skip += hit.unwrap_or(part.len());
                if hit.is_some() {
                    break;
                }
            }
            from += skip;
            if from >= self.text().len() {
                return None;
            }
            if self.text().byte(from) & 0xc0 != 0x80
                && let Some(end) = self.matches(from, what, how)
            {
                return Some(from..end);
            }
            from += 1;
        }
    }

    /// The last place that ends at or before `to`.
    pub fn find_back(&self, what: &str, to: usize, how: Find) -> Option<Range<usize>> {
        let mut at = self.text().floor(to);
        while at > 0 {
            at = self.text().prev(at);
            if let Some(end) = self.matches(at, what, how).filter(|&end| end <= to) {
                return Some(at..end);
            }
        }
        None
    }

    /// Selects the next place, going on at the other end of the text. True if
    /// there is one.
    pub fn find_next(&mut self, what: &str, how: Find) -> bool {
        let from = self.selection().end;
        let hit = self.find(what, from, how).or_else(|| self.find(what, 0, how));
        self.show(hit)
    }

    pub fn find_previous(&mut self, what: &str, how: Find) -> bool {
        let to = self.selection().start;
        let hit = self.find_back(what, to, how).or_else(|| self.find_back(what, self.text().len(), how));
        self.show(hit)
    }

    fn show(&mut self, hit: Option<Range<usize>>) -> bool {
        if let Some(r) = hit.clone() {
            self.select(r);
        }
        hit.is_some()
    }

    /// How many places there are, counting no further than `most`.
    pub fn count(&self, what: &str, how: Find, most: usize) -> usize {
        let (mut n, mut from) = (0, 0);
        while n < most
            && let Some(r) = self.find(what, from, how)
        {
            n += 1;
            from = r.end;
        }
        n
    }

    /// Replaces the selection if it is a match, and goes to the next. True if
    /// it replaced something.
    pub fn replace_next(&mut self, what: &str, new: &str, how: Find) -> Result<bool, Full> {
        let r = self.selection();
        let hit = !r.is_empty() && self.matches(r.start, what, how) == Some(r.end);
        if hit {
            self.replace(r, new)?;
        }
        self.find_next(what, how);
        Ok(hit)
    }

    /// Replaces all places in one step. Returns their number. On [`Full`]
    /// nothing was changed.
    pub fn replace_all(&mut self, what: &str, new: &str, how: Find) -> Result<usize, Full> {
        // First see whether it fits.
        let (mut from, mut n, mut old) = (0, 0, 0);
        while let Some(r) = self.find(what, from, how) {
            (from, n, old) = (r.end, n + 1, old + r.len());
        }
        let (bytes, lines) = self.text().room();
        // While it is done, no more is needed than at the start or the end.
        if n * new.len() > bytes + old || n * new.matches('\n').count() > lines {
            return Err(Full);
        }
        self.begin(Kind::Other);
        let mut from = 0;
        let mut done = 0;
        while done < n
            && let Some(r) = self.find(what, from, how)
        {
            from = r.start + new.len();
            let (start, len) = (r.start, r.len());
            self.apply(r, new)?;
            for p in [&mut self.anchor, &mut self.caret] {
                *p = crate::edit::moved(*p, start, len, new.len(), false);
            }
            done += 1;
        }
        self.finish();
        Ok(n)
    }
}

//! The lines that are kept to be sent to hosts.

use hand_apps::services::{SNIPPETS, Snippet};

/// See the [module's](self) description.
#[derive(Clone, Debug, Default)]
pub struct Snippets {
    /// Without gaps, and each in the place of the store with its number.
    list: [Option<Snippet>; SNIPPETS],
    trashed: Option<(usize, Snippet)>,
    /// Places of the store that are not up to date.
    changed: u16,
    /// They are written from the last one to the first.
    backwards: bool,
}

impl Snippets {
    #[must_use]
    pub fn get(&self, i: usize) -> Option<Snippet> {
        *self.list.get(i)?
    }

    fn len(&self) -> usize {
        self.list.iter().flatten().count()
    }

    /// One that was stored, behind the last.
    pub fn insert(&mut self, line: &str) {
        let n = self.len();
        if let Some(to) = self.list.get_mut(n) {
            *to = Some(line.into());
        }
    }

    /// Changes line `i`, or adds one. It stays one line: whatever would end it
    /// would also run it.
    pub fn set(&mut self, i: usize, line: &str) -> bool {
        let i = i.min(self.len());
        let Some(to) = self.list.get_mut(i) else { return false };
        let mut plain = Snippet::new();
        line.chars().filter(|c| !c.is_control()).for_each(|c| plain.push(c));
        *to = Some(plain);
        self.changed |= 1 << i;
        true
    }

    pub fn trash(&mut self, i: usize) {
        let Some(line) = self.list.get_mut(i).and_then(Option::take) else { return };
        self.list[i..].rotate_left(1);
        self.trashed = Some((i, line));
        self.changed_from(i);
        self.backwards = false;
    }

    pub fn restore(&mut self) {
        let n = self.len();
        // Without a free place it stays where it is.
        if n < SNIPPETS
            && let Some((i, line)) = self.trashed.take()
        {
            let i = i.min(n);
            self.list[i..].rotate_right(1);
            self.list[i] = Some(line);
            self.changed_from(i);
            self.backwards = true;
        }
    }

    fn changed_from(&mut self, i: usize) {
        self.changed |= (u16::MAX << i) & ((1 << SNIPPETS) - 1);
    }

    #[must_use]
    pub fn is_changed(&self) -> bool {
        self.changed != 0
    }

    /// A place of the store that is not up to date, and what belongs there. A
    /// line that moves is written to its new place before the old one gets
    /// another: if the power goes in between, it is there twice, and none is
    /// missing.
    #[must_use]
    pub fn unsaved(&self) -> Option<(usize, Option<Snippet>)> {
        let i = match self.changed {
            0 => return None,
            c if self.backwards => 15 - c.leading_zeros(),
            c => c.trailing_zeros(),
        };
        let i = i as usize;
        Some((i, self.list[i]))
    }

    pub fn saved(&mut self, i: usize) {
        self.changed &= !(1 << i);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(s: &Snippets) -> std::vec::Vec<std::string::String> {
        (0..).map_while(|i| s.get(i)).map(|l| l.as_str().into()).collect()
    }

    #[test]
    fn they_keep_their_order() {
        let mut s = Snippets::default();
        for l in ["one", "two", "three\nrm -r x"] {
            assert!(s.set(usize::MAX, l));
        }
        assert_eq!(all(&s), ["one", "two", "threerm -r x"]);
        s.trash(1);
        assert_eq!(all(&s), ["one", "threerm -r x"]);
        s.restore();
        s.restore();
        assert_eq!(all(&s), ["one", "two", "threerm -r x"]);
        (3..SNIPPETS).for_each(|i| assert!(s.set(i, "more")));
        assert!(!s.set(SNIPPETS, "too many") && s.set(0, "first"));
        s.trash(0);
        assert!(s.set(SNIPPETS, "last"));
        s.restore();
        assert_eq!((all(&s).len(), s.get(0).unwrap().as_str()), (SNIPPETS, "two"));
        s.trash(99);
    }

    /// The power goes after any number of writes.
    #[test]
    fn none_is_lost_on_the_way_to_the_store() {
        let lines = ["one", "two", "three", "four"];
        let gone = |s: &mut Snippets| s.trash(1);
        let back = |s: &mut Snippets| s.restore();
        for writes in 0..=SNIPPETS {
            let mut s = Snippets::default();
            lines.iter().for_each(|l| s.insert(l));
            let mut store = s.list;
            for (change, kept) in [(gone as fn(&mut Snippets), &["one", "three", "four"][..]), (back, &lines)] {
                change(&mut s);
                let mut cut = (s.clone(), store);
                for _ in 0..writes {
                    let Some((i, line)) = cut.0.unsaved() else { break };
                    cut.1[i] = line;
                    cut.0.saved(i);
                }
                // As it is read after the restart.
                let found = |l: &&str| cut.1.iter().flatten().any(|s| s.as_str() == *l);
                assert!(kept.iter().filter(|l| **l != "two").all(|l| found(l)), "{writes}: {:?}", cut.1);
                while let Some((i, line)) = s.unsaved() {
                    store[i] = line;
                    s.saved(i);
                }
                assert!(kept.iter().all(|l| store.iter().flatten().any(|s| s.as_str() == *l)));
            }
        }
    }
}

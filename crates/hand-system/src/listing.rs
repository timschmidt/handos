//! The list of a folder while it is read from the card.
//!
//! Files, pictures, recordings and tracks each keep the list that is shown.
//! The next one comes together here, in one place for all of them, and is
//! copied over when it is whole. Whoever finds that the place is no longer
//! its own begins to read anew: nobody ever takes half a list for a whole one.

use crate::joined::User;
use hand_ui::Str;

/// Rows that the longest list needs.
pub const SLOTS: usize = crate::folder::ROWS;

/// One file of any of these lists.
#[derive(Clone, Copy)]
pub struct Slot {
    pub(crate) name: Str<64>,
    /// Bytes; of a recording the seconds.
    pub(crate) size: u64,
    /// Its place in the folder.
    pub(crate) index: u32,
    /// What else the list needs of it, mostly when it was made.
    pub(crate) more: [u32; 2],
    /// Which folder it is in, or whether it is one.
    pub(crate) folder: u8,
}

impl Slot {
    pub const NEW: Self = Self { name: Str::new(), size: 0, index: 0, more: [0; 2], folder: 0 };
}

/// See the [module's](self) description.
#[derive(Default)]
pub struct NextList<'m> {
    /// `None` while somebody else needs the memory.
    slots: Option<&'m mut [Slot]>,
    len: usize,
    of: Option<User>,
    /// Whoever the owner looks at does not wait for the others.
    pub(crate) front: Option<User>,
}

impl<'m> NextList<'m> {
    #[must_use]
    pub const fn new() -> Self {
        Self { slots: None, len: 0, of: None, front: None }
    }

    /// No folder is read until it gets these, [`SLOTS`] of them.
    pub fn set_slots(&mut self, slots: &'m mut [Slot]) {
        self.slots = Some(slots);
    }

    /// Gives them up, for somebody who needs the memory more. A list that was
    /// being read begins anew when they are back.
    pub fn take_slots(&mut self) -> Option<&'m mut [Slot]> {
        self.clear();
        self.slots.take()
    }

    pub(crate) fn clear(&mut self) {
        (self.of, self.len) = (None, 0);
    }

    /// Empties the place for a list of `who`. False if it has to wait.
    pub(crate) fn begin(&mut self, who: User) -> bool {
        let may = self.may_begin(who);
        if may {
            (self.of, self.len) = (Some(who), 0);
        }
        may
    }

    pub(crate) fn may_begin(&self, who: User) -> bool {
        self.slots.is_some() && (self.of.is_none_or(|o| o == who) || self.front == Some(who))
    }

    /// Whether the list that `who` has begun is still here.
    pub(crate) fn is_of(&self, who: User) -> bool {
        self.of == Some(who)
    }

    /// `who` needs it no longer. True if it was theirs.
    pub(crate) fn leave(&mut self, who: User) -> bool {
        let own = self.is_of(who);
        if own {
            self.clear();
        }
        own
    }

    /// False if there is no room for another one.
    pub(crate) fn push(&mut self, s: Slot, most: usize) -> bool {
        let to = self.slots.as_deref_mut().and_then(|all| all.get_mut(..most)?.get_mut(self.len));
        let fits = to.is_some();
        if let Some(to) = to {
            *to = s;
            self.len += 1;
        }
        fits
    }

    /// The same, but without room it takes the place of the oldest one, if
    /// that is older.
    pub(crate) fn push_newer<K: Ord>(&mut self, s: Slot, most: usize, age: impl Fn(&Slot) -> K) {
        if !self.push(s, most)
            && let Some(oldest) = self.all().iter_mut().min_by_key(|s| age(s))
            && age(oldest) < age(&s)
        {
            *oldest = s;
        }
    }

    pub(crate) fn all(&mut self) -> &mut [Slot] {
        self.slots.as_deref_mut().and_then(|all| all.get_mut(..self.len)).unwrap_or(&mut [])
    }
}

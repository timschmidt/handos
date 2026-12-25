//! What the store keeps in memory: one [`Slot`] per frame that counts, a hash
//! table to find it by id, and the folded names of all contacts.
//!
//! Slots lie close together in no order. A look at every slot is a plain walk
//! through memory, which is how the calendar and the lists are searched.

use crate::record::Kind;

/// A record, or a further part of a long one.
#[derive(Clone, Copy, Debug)]
pub struct Slot {
    pub(crate) id: u32,
    /// Where in flash: sector (12 bits), offset and length in words (10 each).
    pub(crate) at: At,
    /// 0 is the record itself.
    pub(crate) part: u16,
    pub(crate) kind: u8,
    pub(crate) category: u8,
    /// What lists and searches need, by kind; see `keys` in the store.
    pub(crate) k0: u32,
    pub(crate) k1: u32,
}

pub(crate) const PRIVATE: u8 = 1 << 3;
pub(crate) const DELETED: u8 = 1 << 4;
/// Has further parts.
pub(crate) const MULTI: u8 = 1 << 5;
/// Contact: favourite. Task: done. Event: repeats.
pub(crate) const MARK: u8 = 1 << 6;
pub(crate) const ALARM: u8 = 1 << 7;
/// No key: a private record while locked, or one that could not be read.
pub(crate) const UNKNOWN: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct At(u32);

impl At {
    /// Expected, but not found in flash.
    pub const NONE: At = At(u32::MAX);

    pub fn new(sector: usize, offset: usize, len: usize) -> Self {
        At((sector as u32) << 20 | (offset as u32 / 4) << 10 | len.div_ceil(4) as u32)
    }

    pub fn sector(self) -> usize {
        (self.0 >> 20) as usize
    }

    pub fn offset(self) -> usize {
        (self.0 >> 10 & 0x3ff) as usize * 4
    }

    /// With padding.
    pub fn len(self) -> usize {
        if self == At::NONE { 0 } else { (self.0 & 0x3ff) as usize * 4 }
    }
}

impl Slot {
    pub const EMPTY: Slot = Slot { id: 0, at: At::NONE, part: 0, kind: 0, category: 0, k0: 0, k1: 0 };

    pub(crate) fn is(&self, flag: u8) -> bool {
        self.kind & flag != 0
    }

    pub(crate) fn kind(&self) -> Kind {
        Kind(self.kind & 7)
    }

    /// A record that is there and not a part or a deletion mark.
    pub(crate) fn alive(&self) -> bool {
        self.part == 0 && !self.is(DELETED)
    }
}

/// No room in the memory given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Crowded;

/// Longest folded name of a contact that is kept: all its names together.
pub const MAX_NAME: usize = 120;
/// An entry is the id, the length, and the text.
const ENTRY: usize = 5;
const FREE: u16 = u16::MAX;

pub(crate) struct Index<'m> {
    slots: &'m mut [Slot],
    len: usize,
    /// A power of two; each holds the number of a slot.
    buckets: &'m mut [u16],
    names: &'m mut [u8],
    names_len: usize,
}

impl<'m> Index<'m> {
    pub fn new(slots: &'m mut [Slot], buckets: &'m mut [u16], names: &'m mut [u8]) -> Option<Self> {
        let fits = buckets.len().is_power_of_two() && buckets.len() > slots.len() && slots.len() < usize::from(FREE);
        if !fits {
            return None;
        }
        buckets.fill(FREE);
        Some(Index { slots, len: 0, buckets, names, names_len: 0 })
    }

    pub fn slots(&self) -> &[Slot] {
        &self.slots[..self.len]
    }

    pub fn get(&self, i: usize) -> Option<&Slot> {
        self.slots().get(i)
    }

    pub fn get_mut(&mut self, i: usize) -> Option<&mut Slot> {
        self.slots[..self.len].get_mut(i)
    }

    pub fn room(&self) -> usize {
        self.slots.len() - self.len
    }

    fn home(&self, id: u32, part: u16) -> usize {
        let h = (id ^ u32::from(part) << 16).wrapping_mul(0x9e37_79b1);
        (h ^ h >> 15) as usize & (self.buckets.len() - 1)
    }

    /// The bucket that holds the slot, or the free one where it belongs.
    fn bucket(&self, id: u32, part: u16) -> usize {
        let mask = self.buckets.len() - 1;
        let mut b = self.home(id, part);
        loop {
            match self.slots.get(usize::from(self.buckets[b])) {
                Some(s) if s.id != id || s.part != part => b = (b + 1) & mask,
                _ => return b,
            }
        }
    }

    pub fn find(&self, id: u32, part: u16) -> Option<usize> {
        let n = self.buckets[self.bucket(id, part)];
        (n != FREE).then_some(usize::from(n))
    }

    pub fn head(&self, id: u32) -> Option<&Slot> {
        self.find(id, 0).and_then(|i| self.get(i))
    }

    /// Put a slot in, over the one with the same id and part if there is one,
    /// which is returned.
    pub fn insert(&mut self, slot: Slot) -> Result<Option<Slot>, Crowded> {
        let b = self.bucket(slot.id, slot.part);
        let n = self.buckets[b];
        if n != FREE {
            return Ok(Some(core::mem::replace(&mut self.slots[usize::from(n)], slot)));
        }
        *self.slots.get_mut(self.len).ok_or(Crowded)? = slot;
        self.buckets[b] = self.len as u16;
        self.len += 1;
        Ok(None)
    }

    /// The last slot takes the place of the one removed.
    pub fn remove(&mut self, id: u32, part: u16) -> Option<Slot> {
        let mask = self.buckets.len() - 1;
        let mut hole = self.bucket(id, part);
        let n = usize::from(self.buckets[hole]);
        let gone = *self.get(n)?;
        // Close the gap in the chain, so that searches do not end there.
        let mut b = hole;
        loop {
            b = (b + 1) & mask;
            let Some(s) = self.slots.get(usize::from(self.buckets[b])) else { break };
            let home = self.home(s.id, s.part);
            if b.wrapping_sub(home) & mask >= b.wrapping_sub(hole) & mask {
                self.buckets[hole] = self.buckets[b];
                hole = b;
            }
        }
        self.buckets[hole] = FREE;
        let last = self.len - 1;
        if n != last {
            let s = self.slots[last];
            let b = self.bucket(s.id, s.part);
            self.buckets[b] = n as u16;
            self.slots[n] = s;
        }
        self.len = last;
        Some(gone)
    }

    /// The folded name of a contact, empty if it has none or it is locked.
    pub fn name(&self, slot: &Slot) -> &[u8] {
        let at = slot.k0 as usize;
        if slot.k0 == UNKNOWN || slot.kind() != Kind::CONTACT || slot.is(DELETED) {
            return &[];
        }
        let Some(len) = self.names.get(at + ENTRY - 1) else { return &[] };
        self.names.get(at + ENTRY..at + ENTRY + usize::from(*len)).unwrap_or(&[])
    }

    /// Make sure that `n` more bytes of name fit.
    pub fn names_room(&mut self, n: usize) -> Result<(), Crowded> {
        if self.names_len + ENTRY + n > self.names.len() {
            self.pack_names();
        }
        if self.names_len + ENTRY + n > self.names.len() { Err(Crowded) } else { Ok(()) }
    }

    /// Keep a name; the result belongs into `k0` of the contact's slot.
    pub fn add_name(&mut self, id: u32, name: &[u8]) -> Result<u32, Crowded> {
        let name = &name[..name.len().min(MAX_NAME)];
        self.names_room(name.len())?;
        let at = self.names_len;
        let to = &mut self.names[at..at + ENTRY + name.len()];
        to[..4].copy_from_slice(&id.to_le_bytes());
        to[4] = name.len() as u8;
        to[ENTRY..].copy_from_slice(name);
        self.names_len += to.len();
        Ok(at as u32)
    }

    /// Move the names still in use together.
    fn pack_names(&mut self) {
        let (mut from, mut to) = (0, 0);
        while let Some(&[a, b, c, d, len]) = self.names[..self.names_len].get(from..from + ENTRY) {
            let end = from + ENTRY + usize::from(len);
            let used = self.find(u32::from_le_bytes([a, b, c, d]), 0).filter(|i| {
                let s = &self.slots[*i];
                s.kind() == Kind::CONTACT && !s.is(DELETED) && s.k0 == from as u32
            });
            if let Some(i) = used {
                self.names.copy_within(from..end.min(self.names_len), to);
                self.slots[i].k0 = to as u32;
                to += end - from;
            }
            from = end;
        }
        self.names[to..self.names_len].fill(0);
        self.names_len = to;
    }

    /// Forget everything about private records that is not in the clear in flash.
    pub fn forget_private(&mut self) {
        for i in 0..self.len {
            let s = self.slots[i];
            if s.part != 0 || !s.is(PRIVATE) || s.is(DELETED) {
                continue;
            }
            let n = self.name(&s).len();
            if n > 0 {
                let at = s.k0 as usize + ENTRY;
                self.names[at..at + n].fill(0);
            }
            let s = &mut self.slots[i];
            if s.kind() != Kind::NOTE {
                (s.k0, s.k1) = (UNKNOWN, UNKNOWN);
            }
            s.kind &= !(MARK | ALARM);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Random;
    use std::collections::BTreeMap;

    #[test]
    fn like_a_map() {
        let (mut slots, mut buckets, mut names) = ([Slot::EMPTY; 300], [0; 512], [0; 4000]);
        let mut ix = Index::new(&mut slots, &mut buckets, &mut names).unwrap();
        let mut model = BTreeMap::new();
        let mut x = Random(5);
        for step in 0..60_000 {
            let (id, part) = (x.below(200) as u32 * 0x100, x.below(3) as u16);
            if x.below(5) < 3 {
                let kind = if part == 0 { Kind::CONTACT.0 } else { 0 };
                let mut s = Slot { id, part, kind, k1: step, ..Slot::EMPTY };
                let name = format!("{id} {}", "x".repeat(x.below(40)));
                if part == 0 {
                    let Ok(at) = ix.add_name(id, name.as_bytes()) else { continue };
                    s.k0 = at;
                }
                if ix.insert(s).is_ok() {
                    model.insert((id, part), (step, name));
                } else {
                    assert_eq!(model.len(), 300);
                }
            } else {
                assert_eq!(ix.remove(id, part).map(|s| s.k1), model.remove(&(id, part)).map(|m| m.0));
            }
            assert_eq!(ix.slots().len(), model.len());
            if step % 50 == 0 {
                for ((id, part), (k1, name)) in &model {
                    let s = ix.get(ix.find(*id, *part).unwrap()).unwrap();
                    assert_eq!(s.k1, *k1);
                    assert!(*part != 0 || ix.name(s) == name.as_bytes());
                }
            }
        }
    }
}

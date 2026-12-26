//! What the store keeps in memory: one [`Slot`] of 14 bytes per frame that
//! counts, a hash table to find it by id, and for each contact its folded
//! names and a hash of each phone number.
//!
//! Slots lie close together in no order. A look at every slot is a plain walk
//! through memory, which is how the calendar and the lists are searched.

use crate::phone::Digits;
use crate::record::Kind;

/// A record, or a further part of a long one.
#[derive(Clone, Copy, Debug)]
#[repr(C, packed(2))]
pub struct Slot {
    pub(crate) id: u32,
    /// Where in flash: sector (12 bits), offset and length in words (10 each).
    pub(crate) at: At,
    /// Of a part, its name. Of a record what lists and searches need, by
    /// kind; see `key_of` in the store.
    pub(crate) key: u32,
    pub(crate) kind: u8,
    pub(crate) category: u8,
}

const _: () = assert!(size_of::<Slot>() == 14);

pub(crate) const PRIVATE: u8 = 1 << 3;
pub(crate) const DELETED: u8 = 1 << 4;
/// Has further parts.
pub(crate) const MULTI: u8 = 1 << 5;
/// Contact: favourite. Task: done. Event: repeats.
pub(crate) const MARK: u8 = 1 << 6;
pub(crate) const ALARM: u8 = 1 << 7;
/// A deletion mark never has parts, so this says that the slot is one.
const PART: u8 = DELETED | MULTI;
/// Not a deletion mark but in the trash. `key` is then the time it went there,
/// see [`Slot::since`], and `ALARM` says that it went along with another record.
const TRASHED: u8 = DELETED | MARK;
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
    pub const EMPTY: Slot = Slot { id: 0, at: At::NONE, key: UNKNOWN, kind: 0, category: 0 };

    /// A part of a long record.
    pub(crate) fn of_part(id: u32, name: u16, at: At) -> Slot {
        Slot { id, at, key: u32::from(name), kind: PART, category: 0 }
    }

    pub(crate) fn is(&self, flag: u8) -> bool {
        self.kind & flag != 0 && !self.is_part()
    }

    pub(crate) fn is_part(&self) -> bool {
        self.kind & (PART | MARK) == PART
    }

    /// The name of a part, 0 for the record itself.
    pub(crate) fn part(&self) -> u16 {
        if self.is_part() { self.key as u16 } else { 0 }
    }

    pub(crate) fn kind(&self) -> Kind {
        Kind(self.kind & 7)
    }

    /// A record that is there: no part, no deletion mark, not in the trash.
    pub(crate) fn alive(&self) -> bool {
        self.kind & DELETED == 0
    }

    pub(crate) fn in_trash(&self) -> bool {
        self.kind & TRASHED == TRASHED
    }

    /// Only a mark that the record is deleted.
    pub(crate) fn is_mark(&self) -> bool {
        self.kind & (TRASHED | MULTI) == DELETED
    }

    /// In the trash since `time`, `along` with another record. `open`: a copy
    /// of something public. The last bit of the time says that, as there is no
    /// other left.
    pub(crate) fn trashed(kind: u8, time: u32, along: bool, open: bool) -> (u8, u32) {
        (kind | TRASHED | if along { ALARM } else { 0 }, time & !1 | u32::from(open))
    }

    /// When a record went to the trash, to two seconds; 0 if that is not known.
    pub(crate) fn since(&self) -> u32 {
        self.key & !1
    }

    /// In the trash as a copy of something that was public.
    pub(crate) fn is_open_copy(&self) -> bool {
        self.in_trash() && self.key & 1 != 0
    }
}

/// No room in the memory given: this many bytes are missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Crowded(pub usize);

/// Longest folded name of a contact that is kept: all its names together.
pub const MAX_NAME: usize = 120;
/// Most phone numbers of one contact that are kept. A contact with more is
/// looked at in flash at each search.
const MAX_PHONES: usize = 8;
/// Id, length of the name, number of phone hashes. Name and hashes follow.
const ENTRY: usize = 6;
/// With the number of hashes: there are more in the record.
const MORE: u8 = 0x80;
const FREE: u16 = u16::MAX;

/// Hashes of a contact's phone numbers.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Phones {
    list: [u16; MAX_PHONES],
    len: u8,
    /// Only the record has them all.
    pub more: bool,
}

impl Phones {
    pub fn add(&mut self, number: &Digits) {
        match self.list.get_mut(usize::from(self.len)) {
            _ if number.is_empty() => {}
            Some(to) => {
                *to = number.hash();
                self.len += 1;
            }
            None => self.more = true,
        }
    }
}

pub(crate) struct Index<'m> {
    slots: &'m mut [Slot],
    len: usize,
    /// Each holds the number of a slot.
    buckets: &'m mut [u16],
    names: &'m mut [u8],
    names_len: usize,
    /// Goes up when a slot takes the place of another: whoever walks through
    /// the slots with pauses may then miss one.
    pub moves: u32,
}

impl<'m> Index<'m> {
    pub fn new(slots: &'m mut [Slot], buckets: &'m mut [u16], names: &'m mut [u8]) -> Option<Self> {
        if buckets.len() <= slots.len() || slots.len() >= usize::from(FREE) {
            return None;
        }
        buckets.fill(FREE);
        Some(Index { slots, len: 0, buckets, names, names_len: 0, moves: 0 })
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
        // Scaled instead of masked: the table can have any size.
        ((u64::from(h ^ h >> 15) * self.buckets.len() as u64) >> 32) as usize
    }

    fn after(&self, bucket: usize) -> usize {
        if bucket + 1 < self.buckets.len() { bucket + 1 } else { 0 }
    }

    /// The bucket that holds the slot, or the free one where it belongs.
    fn bucket(&self, id: u32, part: u16) -> usize {
        let mut b = self.home(id, part);
        loop {
            match self.slots.get(usize::from(self.buckets[b])) {
                Some(s) if s.id != id || s.part() != part => b = self.after(b),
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
        let b = self.bucket(slot.id, slot.part());
        let n = self.buckets[b];
        if n != FREE {
            return Ok(Some(core::mem::replace(&mut self.slots[usize::from(n)], slot)));
        }
        *self.slots.get_mut(self.len).ok_or(Crowded(1))? = slot;
        self.buckets[b] = self.len as u16;
        self.len += 1;
        Ok(None)
    }

    /// The last slot takes the place of the one removed.
    pub fn remove(&mut self, id: u32, part: u16) -> Option<Slot> {
        let mut hole = self.bucket(id, part);
        let n = usize::from(self.buckets[hole]);
        let gone = *self.get(n)?;
        // Close the gap in the chain, so that searches do not end there.
        let all = self.buckets.len();
        let way = |from: usize, to: usize| if to >= from { to - from } else { to + all - from };
        let mut moves = hole;
        loop {
            moves = self.after(moves);
            let Some(s) = self.slots.get(usize::from(self.buckets[moves])) else { break };
            let home = self.home(s.id, s.part());
            if way(home, moves) >= way(hole, moves) {
                self.buckets[hole] = self.buckets[moves];
                hole = moves;
            }
        }
        self.buckets[hole] = FREE;
        let last = self.len - 1;
        if n != last {
            self.moves = self.moves.wrapping_add(1);
            let s = self.slots[last];
            let b = self.bucket(s.id, s.part());
            self.buckets[b] = n as u16;
            self.slots[n] = s;
        }
        // The copy may tell the date of a private event, and locking would miss it.
        self.slots[last] = Slot::EMPTY;
        self.len = last;
        Some(gone)
    }

    /// Name and phone hashes of a contact, nothing if it is locked.
    fn entry(&self, slot: &Slot) -> (&[u8], &[u8], bool) {
        let none = (&[][..], &[][..], false);
        if slot.key == UNKNOWN || slot.kind() != Kind::CONTACT || !slot.alive() {
            return none;
        }
        let Some(&[_, _, _, _, len, phones, ref rest @ ..]) = self.names.get(slot.key as usize..) else { return none };
        let Some((name, rest)) = rest.split_at_checked(usize::from(len)) else { return none };
        (name, rest.get(..2 * usize::from(phones & !MORE)).unwrap_or(&[]), phones & MORE != 0)
    }

    /// The folded name of a contact, empty if it has none or it is locked.
    pub fn name(&self, slot: &Slot) -> &[u8] {
        self.entry(slot).0
    }

    /// Whether a contact may have the number with this hash.
    pub fn has_phone(&self, slot: &Slot, hash: u16) -> bool {
        let (_, phones, more) = self.entry(slot);
        more || phones.as_chunks::<2>().0.contains(&hash.to_le_bytes())
    }

    /// Bytes free for names, once they are packed.
    pub fn names_left(&self) -> usize {
        let used = |s: &Slot| {
            let (name, phones, _) = self.entry(s);
            let there = s.kind() == Kind::CONTACT && s.alive() && s.key != UNKNOWN;
            if there { ENTRY + name.len() + phones.len() } else { 0 }
        };
        self.names.len() - self.slots().iter().map(used).sum::<usize>().min(self.names.len())
    }

    /// Make sure that an entry of `n` more bytes fits.
    pub fn names_room(&mut self, n: usize) -> Result<(), Crowded> {
        if self.names_len + n > self.names.len() {
            self.pack_names();
        }
        match (self.names_len + n).saturating_sub(self.names.len()) {
            0 => Ok(()),
            missing => Err(Crowded(missing)),
        }
    }

    /// The size of an entry.
    pub fn entry_len(name: &[u8], phones: &Phones) -> usize {
        ENTRY + name.len().min(MAX_NAME) + 2 * usize::from(phones.len)
    }

    /// Keep a contact's names and phone hashes; the result belongs into `key`
    /// of its slot.
    pub fn add_name(&mut self, id: u32, name: &[u8], phones: &Phones) -> Result<u32, Crowded> {
        let name = &name[..name.len().min(MAX_NAME)];
        self.names_room(Self::entry_len(name, phones))?;
        let at = self.names_len;
        let to = &mut self.names[at..at + Self::entry_len(name, phones)];
        to[..4].copy_from_slice(&id.to_le_bytes());
        to[4] = name.len() as u8;
        to[5] = phones.len | if phones.more { MORE } else { 0 };
        let (text, hashes) = to[ENTRY..].split_at_mut(name.len());
        text.copy_from_slice(name);
        for (to, h) in hashes.as_chunks_mut::<2>().0.iter_mut().zip(phones.list) {
            *to = h.to_le_bytes();
        }
        self.names_len += to.len();
        Ok(at as u32)
    }

    /// Move the names still in use together.
    fn pack_names(&mut self) {
        let (mut from, mut to) = (0, 0);
        while let Some(&[a, b, c, d, len, phones]) = self.names[..self.names_len].get(from..from + ENTRY) {
            let end = from + ENTRY + usize::from(len) + 2 * usize::from(phones & !MORE);
            let used = self.find(u32::from_le_bytes([a, b, c, d]), 0).filter(|i| {
                let s = &self.slots[*i];
                s.kind() == Kind::CONTACT && s.alive() && s.key == from as u32
            });
            if let Some(i) = used {
                self.names.copy_within(from..end.min(self.names_len), to);
                self.slots[i].key = to as u32;
                to += end - from;
            }
            from = end;
        }
        self.names[to..self.names_len].fill(0);
        self.names_len = to;
    }

    /// Forget everything about private records that is not in the clear in flash.
    pub fn forget_private(&mut self) {
        for s in &mut self.slots[..self.len] {
            if !s.alive() || !s.is(PRIVATE) {
                continue;
            }
            if s.kind() != Kind::NOTE {
                s.key = UNKNOWN;
            }
            s.kind &= !(MARK | ALARM);
        }
        // Names that no slot points to go with them: also those of deleted
        // contacts, and of contacts as they were before a change.
        self.pack_names();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Random;
    use std::collections::BTreeMap;

    #[test]
    fn like_a_map() {
        let (mut slots, mut buckets, mut names) = ([Slot::EMPTY; 300], [0; 401], [0; 3400]);
        let mut ix = Index::new(&mut slots, &mut buckets, &mut names).unwrap();
        let mut model = BTreeMap::new();
        let mut x = Random(5);
        let mut full = 0;
        for step in 0..60_000 {
            let (id, part) = (x.below(200) as u32 * 0x100, x.below(3) as u16);
            if x.below(5) < 3 {
                let at = At::new(step % 4000, 0, 4);
                let mut s = Slot::of_part(id, part, at);
                let name = format!("{id} {}", "x".repeat(x.below(40)));
                let number = Digits::new(&format!("555 {step:07}"));
                if part == 0 {
                    let mut phones = Phones::default();
                    phones.add(&number);
                    let before = ix.names_left();
                    let Ok(key) = ix.add_name(id, name.as_bytes(), &phones) else {
                        assert!(before < ENTRY + MAX_NAME);
                        full += 1;
                        continue;
                    };
                    s = Slot { id, at, key, kind: Kind::CONTACT.0, category: 0 };
                }
                if ix.insert(s).is_ok() {
                    model.insert((id, part), (at, name, number.hash()));
                } else {
                    assert_eq!(model.len(), 300);
                }
            } else {
                assert_eq!(ix.remove(id, part).map(|s| s.at), model.remove(&(id, part)).map(|m| m.0));
            }
            assert_eq!(ix.slots().len(), model.len());
            // Dates of private events are in there too.
            assert!(ix.slots[ix.len..].iter().all(|s| { s.key } == UNKNOWN), "a slot left behind");
            if step % 50 == 0 {
                for ((id, part), (at, name, hash)) in &model {
                    let s = ix.get(ix.find(*id, *part).unwrap()).unwrap();
                    assert_eq!({ s.at }, *at);
                    assert!(*part != 0 || (ix.name(s) == name.as_bytes() && ix.has_phone(s, *hash)));
                }
                let used = model.iter().filter(|m| m.0.1 == 0).map(|m| m.1.1.len() + ENTRY + 2).sum::<usize>();
                assert_eq!(ix.names_left(), 3400 - used);
            }
        }
        assert!(full > 100);
    }
}

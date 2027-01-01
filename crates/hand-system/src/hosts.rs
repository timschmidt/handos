//! The hosts of the terminal, and the keys that they have shown.

use hand_apps::services::{Exchange, HostForm};
use hand_ui::Str;

pub const HOSTS: usize = 16;

/// Stands for a jump host that was deleted, and whose place another has by now.
/// Whoever wanted to go by it must not go without it.
const GONE: u8 = 0xfe;

/// Where a host is. The same address behind another jump host is another
/// machine.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Place {
    pub address: Str<64>,
    pub port: u16,
    /// The place in the store of the host that leads there.
    pub via: Option<u8>,
}

impl Place {
    pub(crate) fn of(f: &HostForm) -> Self {
        Self { address: f.address, port: f.port, via: f.via }
    }

    fn is(&self, f: &HostForm) -> bool {
        (self.port, self.via) == (f.port, f.via) && self.address.eq_ignore_ascii_case(&f.address)
    }
}

/// A host as it is kept.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Saved {
    /// Its place in the store, which never changes.
    slot: u8,
    /// Its place in the list, by order.
    order: u16,
    pub form: HostForm,
    /// The key by which it is known again.
    pub known: Option<[u8; 32]>,
    /// How it agreed on the keys of the last connection.
    pub exchange: Option<Exchange>,
}

/// Takes `N` bytes off the front.
fn take<'b>(from: &mut &'b [u8], n: usize) -> Option<&'b [u8]> {
    let (a, b) = from.split_at_checked(n)?;
    *from = b;
    Some(a)
}

fn text<const N: usize>(from: &mut &[u8]) -> Option<Str<N>> {
    let n = usize::from(*take(from, 1)?.first()?);
    core::str::from_utf8(take(from, n)?).ok().map(Into::into)
}

impl Saved {
    /// The longest form of [`Saved::write`].
    pub const MAX: usize = 1 + 2 + 2 + 4 + 33 + 4 + 24 + 64 + 32 + 64 + 4;

    /// Returns how many bytes there are.
    pub fn write(&self, out: &mut [u8; Self::MAX]) -> usize {
        let f = &self.form;
        let mut n = 0;
        let mut put = |b: &[u8]| {
            out[n..n + b.len()].copy_from_slice(b);
            n += b.len();
        };
        // The version of this layout.
        put(&[1]);
        put(&self.order.to_le_bytes());
        put(&f.port.to_le_bytes());
        put(&f.key.unwrap_or(0).to_le_bytes());
        put(&[self.known.is_some().into()]);
        put(&self.known.unwrap_or_default());
        for s in [f.name.as_str(), &f.address, &f.user, &f.command] {
            put(&[s.len() as u8]);
            put(s.as_bytes());
        }
        // Each version reads as much of the rest as it knows, and none misses
        // what an older one did not write.
        let exchange = match self.exchange {
            None => 0,
            Some(Exchange::MlKem) => 1,
            Some(Exchange::Sntrup) => 2,
            Some(Exchange::X25519) => 3,
        };
        put(&[f.old_is_fine.into(), exchange, f.via.map_or(0, |v| v + 1), f.telnet.into()]);
        n
    }

    /// `None` if these bytes are not a host.
    #[must_use]
    pub fn read(slot: u8, mut b: &[u8]) -> Option<Self> {
        let b = &mut b;
        if take(b, 1)? != [1] {
            return None;
        }
        let order = u16::from_le_bytes(take(b, 2)?.try_into().ok()?);
        let port = u16::from_le_bytes(take(b, 2)?.try_into().ok()?);
        let key = Some(u32::from_le_bytes(take(b, 4)?.try_into().ok()?)).filter(|k| *k != 0);
        let is_known = take(b, 1)? == [1];
        let print = take(b, 32)?.try_into().ok()?;
        let known = is_known.then_some(print);
        let (name, address, user, command) = (text(b)?, text(b)?, text(b)?, text(b)?);
        // Without them the owner is asked, which does no harm.
        let old_is_fine = b.first() == Some(&1);
        let exchange = match b.get(1) {
            Some(1) => Some(Exchange::MlKem),
            Some(2) => Some(Exchange::Sntrup),
            Some(3) => Some(Exchange::X25519),
            _ => None,
        };
        let via = b.get(2).and_then(|v| v.checked_sub(1)).map(|v| if usize::from(v) < HOSTS { v } else { GONE });
        let telnet = b.get(3) == Some(&1);
        let form = HostForm { name, address, port, user, key, command, old_is_fine, via, telnet };
        Some(Self { slot, order, form, known, exchange })
    }
}

/// See the [module's](self) description.
#[derive(Clone, Debug, Default)]
pub struct Hosts {
    /// In the order of the list, without gaps.
    list: [Option<Saved>; HOSTS],
    trashed: Option<Saved>,
    /// Places of the store that are not up to date.
    changed: u16,
}

impl Hosts {
    #[must_use]
    pub fn len(&self) -> usize {
        self.list.iter().flatten().count()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[must_use]
    pub fn get(&self, i: usize) -> Option<&Saved> {
        self.list.get(i)?.as_ref()
    }

    /// Puts it where its order says.
    pub fn insert(&mut self, h: Saved) {
        let n = self.len();
        if n < HOSTS {
            let at = self.list.iter().flatten().take_while(|o| o.order <= h.order).count();
            self.list.copy_within(at..n, at + 1);
            self.list[at] = Some(h);
        }
    }

    /// Changes host `i`, or adds one behind the last.
    pub fn set(&mut self, i: usize, form: &HostForm) -> bool {
        let n = self.len();
        if i < n {
            let Some(h) = &mut self.list[i] else { return false };
            let moved = Place::of(&h.form) != Place::of(form);
            h.form = *form;
            // It is another host now, whose key nobody has seen, and nothing
            // was decided about it.
            if moved {
                (h.known, h.exchange, h.form.old_is_fine) = (None, None, false);
            }
            self.changed |= 1 << h.slot;
            return true;
        }
        let used = |s: &u8| self.list.iter().flatten().chain(&self.trashed).any(|h| h.slot == *s);
        let Some(slot) = (0..HOSTS as u8).find(|s| !used(s)).or(self.trashed.map(|t| t.slot)) else { return false };
        // With all places taken, the deleted one is gone for good.
        self.trashed.take_if(|t| t.slot == slot);
        for h in self.list.iter_mut().flatten().filter(|h| h.form.via == Some(slot)) {
            h.form.via = Some(GONE);
            self.changed |= 1 << h.slot;
        }
        // Undo may still bring back one that went by it.
        if let Some(t) = self.trashed.as_mut().filter(|t| t.form.via == Some(slot)) {
            t.form.via = Some(GONE);
        }
        // Behind the deleted one too: with equal numbers a restart would change their places.
        let order =
            self.list.iter().flatten().chain(&self.trashed).map(|h| h.order).max().map_or(0, |o| o.saturating_add(1));
        self.insert(Saved { slot, order, form: *form, known: None, exchange: None });
        self.changed |= 1 << slot;
        true
    }

    pub fn trash(&mut self, i: usize) {
        let Some(h) = self.list.get_mut(i).and_then(Option::take) else { return };
        self.list[i..].rotate_left(1);
        self.changed |= 1 << h.slot;
        self.trashed = Some(h);
    }

    pub fn restore(&mut self) {
        if let Some(h) = self.trashed.take() {
            self.changed |= 1 << h.slot;
            self.insert(h);
        }
    }

    /// What others call host `i`, as their [`HostForm::via`]. It never changes.
    #[must_use]
    pub fn id(&self, i: usize) -> Option<u8> {
        self.get(i).map(|h| h.slot)
    }

    /// Where the host with this id is in the list.
    #[must_use]
    pub fn find(&self, id: u8) -> Option<usize> {
        self.list.iter().flatten().position(|h| h.slot == id)
    }

    /// The key of whoever answers there, under any of the names.
    #[must_use]
    pub fn known(&self, at: &Place) -> Option<[u8; 32]> {
        self.list.iter().flatten().filter(|h| at.is(&h.form)).find_map(|h| h.known)
    }

    /// The host there has proven that it owns this key.
    pub fn learn(&mut self, at: &Place, key: [u8; 32]) {
        for h in self.list.iter_mut().flatten() {
            if at.is(&h.form) && h.known != Some(key) {
                h.known = Some(key);
                self.changed |= 1 << h.slot;
            }
        }
    }

    /// The host there has agreed on keys in this way.
    pub fn used(&mut self, at: &Place, exchange: Exchange) {
        for h in self.list.iter_mut().flatten() {
            if at.is(&h.form) && h.exchange != Some(exchange) {
                h.exchange = Some(exchange);
                self.changed |= 1 << h.slot;
            }
        }
    }

    #[must_use]
    pub fn is_changed(&self) -> bool {
        self.changed != 0
    }

    /// A place of the store that is not up to date, and what belongs there.
    /// First those whose jump host is gone: after a power cut they would go by
    /// the one that takes its place.
    #[must_use]
    pub fn unsaved(&self) -> Option<(u8, Option<&Saved>)> {
        let any = (self.changed != 0).then(|| self.changed.trailing_zeros() as u8)?;
        let waits = |h: &&Saved| self.changed & 1 << h.slot != 0 && h.form.via == Some(GONE);
        let slot = self.list.iter().flatten().find(waits).map_or(any, |h| h.slot);
        Some((slot, self.list.iter().flatten().find(|h| h.slot == slot)))
    }

    pub fn saved(&mut self, slot: u8) {
        self.changed &= !(1 << slot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(name: &str) -> HostForm {
        HostForm {
            name: name.into(),
            address: "a.example.org".into(),
            port: 22,
            user: "me".into(),
            key: Some(7),
            command: "tmux".into(),
            old_is_fine: false,
            via: None,
            telnet: false,
        }
    }

    fn at(address: &str, port: u16) -> Place {
        Place { address: address.into(), port, via: None }
    }

    /// Deleted and brought back it is the same; but nobody else takes its
    /// place for those that went by it.
    #[test]
    fn a_jump_host_is_never_another_one() {
        let mut h = Hosts::default();
        h.set(0, &form("jump"));
        let via = h.id(0);
        h.set(1, &HostForm { address: "b".into(), via, ..form("behind") });
        // Behind it lies another network, where the address is another host.
        h.learn(&at("b", 22), [1; 32]);
        assert_eq!(h.get(1).unwrap().known, None);
        h.learn(&Place { via, ..at("b", 22) }, [2; 32]);
        assert_eq!(h.get(1).unwrap().known, Some([2; 32]));
        h.trash(0);
        assert_eq!(h.find(via.unwrap()), None);
        h.restore();
        assert_eq!(h.find(via.unwrap()), Some(0));
        h.trash(0);
        // With all places but this one taken, the next has to take it.
        for i in 1..HOSTS {
            assert!(h.set(i, &form("other")));
        }
        assert_eq!(h.id(HOSTS - 1), via);
        let now = h.get(0).unwrap().form.via.unwrap();
        assert!(Some(now) != via && h.find(now).is_none());
        // That is also so after a restart.
        let mut b = [0; Saved::MAX];
        let n = h.get(0).unwrap().write(&mut b);
        assert_eq!(Saved::read(1, &b[..n]).unwrap().form.via, Some(now));
    }

    /// Undo brings a host back, but not through whoever took the place of its
    /// jump host meanwhile.
    #[test]
    fn a_host_that_comes_back_does_not_go_by_another_one() {
        let mut h = Hosts::default();
        h.set(0, &form("jump"));
        let via = h.id(0);
        h.set(1, &HostForm { via, ..form("behind") });
        h.trash(0);
        h.trash(0);
        h.set(0, &form("new"));
        assert_eq!(h.id(0), via);
        h.restore();
        // At its old place, in front of the new one.
        let behind = h.get(0).unwrap().form;
        assert_eq!(behind.name.as_str(), "behind");
        assert!(behind.via != via && h.find(behind.via.unwrap()).is_none());
    }

    /// The power can go between two writes: whoever went by the deleted one
    /// has to let go of it before another one is there.
    #[test]
    fn the_new_host_is_written_last() {
        let mut h = Hosts::default();
        h.set(0, &form("jump"));
        let via = h.id(0);
        h.set(1, &HostForm { via, ..form("behind") });
        while let Some((slot, _)) = h.unsaved() {
            h.saved(slot);
        }
        h.trash(0);
        // Nothing is left of the old one after a restart.
        h.trashed = None;
        h.set(1, &form("new"));
        assert_eq!(h.id(1), via);
        let (first, saved) = h.unsaved().unwrap();
        assert!(Some(first) != via && saved.unwrap().form.via != via);
        h.saved(first);
        assert_eq!(h.unsaved().map(|u| u.0), via);
    }

    #[test]
    fn the_order_holds_through_delete_and_undo() {
        let mut h = Hosts::default();
        for i in 0..HOSTS {
            assert!(h.set(i, &form(["a", "b", "c", "d"][i % 4])));
        }
        assert!(!h.set(HOSTS, &form("too many")));
        h.trash(1);
        assert_eq!((h.len(), h.get(1).unwrap().form.name.as_str()), (15, "c"));
        h.restore();
        assert_eq!((h.len(), h.get(1).unwrap().form.name.as_str()), (16, "b"));
        h.trash(0);
        assert!(h.set(15, &form("new")));
        h.restore();
        assert_eq!((h.len(), h.get(15).unwrap().form.name.as_str()), (16, "new"));
    }

    /// Found by cutting the power: the flash holds no more than the numbers, and a restart put two hosts with the same
    /// one the other way round.
    #[test]
    fn a_host_that_comes_back_shares_its_number_with_none() {
        let mut h = Hosts::default();
        (0..3).for_each(|i| assert!(h.set(i, &form("a"))));
        h.trash(2);
        assert!(h.set(2, &form("new")));
        h.restore();
        let orders: Vec<u16> = (0..4).map(|i| h.get(i).unwrap().order).collect();
        assert!(orders.is_sorted_by(|a, b| a < b), "{orders:?}");
    }

    #[test]
    fn a_key_belongs_to_an_address() {
        let mut h = Hosts::default();
        h.set(0, &form("a"));
        h.set(1, &form("b"));
        h.learn(&at("A.example.org", 22), [3; 32]);
        assert_eq!(h.known(&at("a.example.org", 22)), Some([3; 32]));
        assert_eq!(h.known(&at("a.example.org", 2222)), None);
        // It goes with the host, and Undo brings back both.
        h.trash(1);
        h.trash(0);
        assert_eq!(h.known(&at("a.example.org", 22)), None);
        h.restore();
        assert_eq!((h.len(), h.known(&at("a.example.org", 22))), (1, Some([3; 32])));
        h.set(1, &form("b"));
        for i in 0..2 {
            h.set(i, &HostForm { port: 2222, ..form("a") });
            assert_eq!(h.get(i).unwrap().known, None);
        }
    }

    /// What was decided about one host says nothing about another.
    #[test]
    fn a_host_that_moves_is_asked_about_again() {
        let mut h = Hosts::default();
        h.set(0, &form("a"));
        h.used(&at("A.example.org", 22), Exchange::X25519);
        h.set(0, &HostForm { name: "b".into(), old_is_fine: true, ..form("a") });
        let now = |h: &Hosts| h.get(0).map(|h| (h.exchange, h.form.old_is_fine)).unwrap();
        assert_eq!(now(&h), (Some(Exchange::X25519), true));
        h.set(0, &HostForm { address: "b.example.org".into(), old_is_fine: true, ..form("a") });
        assert_eq!(now(&h), (None, false));
        // The flash is spared if it is the same as the last time.
        h.used(&at("b.example.org", 22), Exchange::MlKem);
        h.saved(0);
        h.used(&at("b.example.org", 22), Exchange::MlKem);
        assert!(!h.is_changed());
    }

    /// The bytes that the version before wrote.
    #[test]
    fn a_host_of_the_version_before_is_read() {
        let mut old = vec![1, 9, 0, 0x16, 0, 7, 0, 0, 0, 1];
        old.extend([5; 32]);
        for s in ["attic", "a.example.org", "me", "tmux"] {
            old.push(s.len() as u8);
            old.extend(s.as_bytes());
        }
        let f = HostForm { name: "attic".into(), ..form("") };
        let h = Saved { slot: 3, order: 9, form: f, known: Some([5; 32]), exchange: None };
        assert_eq!(Saved::read(3, &old), Some(h));
        // And that version finds all it knows in what this one writes.
        let mut b = [0; Saved::MAX];
        let n = h.write(&mut b);
        assert_eq!((&b[..n - 4], &b[n - 4..n]), (&old[..], &[0, 0, 0, 0][..]));
    }

    #[test]
    fn a_host_reads_back_and_damage_does_no_harm() {
        let long = |n: usize| "é".repeat(n / 2);
        let f = HostForm {
            name: long(24).as_str().into(),
            address: long(64).as_str().into(),
            port: 65535,
            user: long(32).as_str().into(),
            key: Some(u32::MAX),
            command: long(64).as_str().into(),
            old_is_fine: true,
            via: Some(15),
            telnet: true,
        };
        let full = |exchange| Saved { slot: 3, order: 9, form: f, known: Some([5; 32]), exchange: Some(exchange) };
        let empty = Saved { slot: 3, ..Saved::default() };
        for h in [full(Exchange::MlKem), full(Exchange::Sntrup), full(Exchange::X25519), empty] {
            let mut b = [0; Saved::MAX];
            let n = h.write(&mut b);
            assert_eq!(Saved::read(3, &b[..n]), Some(h));
            let mut seed = 7u32;
            for i in 0..20_000 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let mut bad = b;
                bad[(seed >> 8) as usize % n] = (seed >> 24) as u8;
                _ = Saved::read(3, &bad[..if i % 2 == 0 { n } else { (seed >> 4) as usize % n }]);
            }
        }
    }
}

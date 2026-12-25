//! The hosts of the terminal, and the keys that they have shown.

use hand_apps::services::HostForm;
use hand_ui::Str;

pub const HOSTS: usize = 16;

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
    pub const MAX: usize = 1 + 2 + 2 + 4 + 33 + 4 + 24 + 64 + 32 + 64;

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
        let form = HostForm { name: text(b)?, address: text(b)?, port, user: text(b)?, key, command: text(b)? };
        Some(Self { slot, order, form, known })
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
            // It is another host now, whose key nobody has seen.
            if (h.form.address, h.form.port) != (form.address, form.port) {
                h.known = None;
            }
            h.form = *form;
            self.changed |= 1 << h.slot;
            return true;
        }
        let used = |s: &u8| self.list.iter().flatten().chain(&self.trashed).any(|h| h.slot == *s);
        let Some(slot) = (0..HOSTS as u8).find(|s| !used(s)).or(self.trashed.map(|t| t.slot)) else { return false };
        // With all places taken, the deleted one is gone for good.
        self.trashed.take_if(|t| t.slot == slot);
        let order = self.list.iter().flatten().map(|h| h.order).max().map_or(0, |o| o.saturating_add(1));
        self.insert(Saved { slot, order, form: *form, known: None });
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

    /// The key of whoever answers there, under any of the names.
    #[must_use]
    pub fn known(&self, address: &str, port: u16) -> Option<[u8; 32]> {
        self.at(address, port).find_map(|h| h.known)
    }

    fn at<'a>(&'a self, address: &'a str, port: u16) -> impl Iterator<Item = &'a Saved> {
        let same = move |h: &&Saved| h.form.port == port && h.form.address.eq_ignore_ascii_case(address);
        self.list.iter().flatten().filter(same)
    }

    /// The host there has proven that it owns this key.
    pub fn learn(&mut self, address: &str, port: u16, key: [u8; 32]) {
        for h in self.list.iter_mut().flatten() {
            if h.form.port == port && h.form.address.eq_ignore_ascii_case(address) && h.known != Some(key) {
                h.known = Some(key);
                self.changed |= 1 << h.slot;
            }
        }
    }

    #[must_use]
    pub fn is_changed(&self) -> bool {
        self.changed != 0
    }

    /// A place of the store that is not up to date, and what belongs there.
    #[must_use]
    pub fn unsaved(&self) -> Option<(u8, Option<&Saved>)> {
        let slot = (self.changed != 0).then(|| self.changed.trailing_zeros() as u8)?;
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
        }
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

    #[test]
    fn a_key_belongs_to_an_address() {
        let mut h = Hosts::default();
        h.set(0, &form("a"));
        h.set(1, &form("b"));
        h.learn("A.example.org", 22, [3; 32]);
        assert_eq!(h.known("a.example.org", 22), Some([3; 32]));
        assert_eq!(h.known("a.example.org", 2222), None);
        for i in 0..2 {
            h.set(i, &HostForm { port: 2222, ..form("a") });
            assert_eq!(h.get(i).unwrap().known, None);
        }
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
        };
        for h in [Saved { slot: 3, order: 9, form: f, known: Some([5; 32]) }, Saved { slot: 3, ..Saved::default() }] {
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

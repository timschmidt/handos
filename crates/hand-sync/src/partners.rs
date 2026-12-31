//! The computers that may sync, and how a new one becomes a partner.

use crate::cpace::{Half, POINT, RUN};
use crate::message::COMPUTER;
use crate::noise::{KEY, Key};
use crate::{Name, VERSION_NAME};
use embedded_storage_async::nor_flash::NorFlash;
use hand_pim::record::Kind;
use hand_pim::store::{Class, Env, Error, PARTNERS_ID, Store};
use hand_pim::wire::{In, NoSpace, Out, text};
use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::{Zeroize, Zeroizing};

pub const MOST: usize = 4;
/// Digits of a code.
pub const CODE: usize = 6;
/// Codes that may be tried before the owner has to open the page again.
const TRIES: u8 = 3;

/// One computer.
#[derive(Clone)]
pub struct Partner {
    pub computer: [u8; COMPUTER],
    key: Key,
    pub name: Name,
    /// The number in front of the ids of records made there; never 0, 1 (the
    /// device) or 255.
    pub replica: u8,
    /// It knows everything up to this change of the store.
    pub seen: u32,
    /// The end of the last sync, in seconds since 1970, or 0.
    pub last: u32,
    /// When it was paired, or 0 if the time was not known. Show it wherever the
    /// name is shown: another computer can take a name that looks the same,
    /// with letters of another script, but not the day.
    pub paired: u32,
}

impl Partner {
    pub(crate) fn new(computer: [u8; COMPUTER], key: Key, name: Name) -> Self {
        Partner { computer, key, name, replica: 0, seen: 0, last: 0, paired: 0 }
    }

    pub(crate) fn key(&self) -> &Key {
        &self.key
    }
}

/// All of them. They lie in the record store, as one private record: while
/// the device is locked, nobody can be a partner, and a store that is erased
/// or formatted has none.
#[derive(Clone, Default)]
pub struct Partners(pub(crate) [Option<Partner>; MOST]);

/// Partners from before version 3 of the protocol are not read: their keys come
/// from an exchange that a quantum computer opens. They have to pair again.
const FORM: u8 = 3;
const SIZE: usize = 4 + MOST * (COMPUTER + KEY + 1 + 3 * 4 + 1 + Name::MAX);

impl Partners {
    pub fn iter(&self) -> impl Iterator<Item = &Partner> {
        self.0.iter().flatten()
    }

    /// Fails with [`Error::Locked`] while the store is locked. A record that
    /// cannot be read is no partner.
    pub async fn load<F: NorFlash>(store: &mut Store<'_, F>) -> Result<Self, Error> {
        if store.is_locked() {
            return Err(Error::Locked);
        }
        let mut buf = Zeroizing::new([0; SIZE]);
        match store.read(PARTNERS_ID, &mut *buf).await {
            Ok((_, b)) => Ok(Self::decode(b).unwrap_or_default()),
            Err(e @ Error::Flash(_)) => Err(e),
            Err(_) => Ok(Self::default()),
        }
    }

    pub(crate) async fn save<F: NorFlash>(&self, store: &mut Store<'_, F>, env: &mut impl Env) -> Result<(), Error> {
        let mut buf = Zeroizing::new([0; SIZE]);
        let mut o = Out::new(&mut *buf);
        self.encode(&mut o).map_err(|NoSpace| Error::TooLong)?;
        let class = Class { private: true, ..Class::new(Kind::SYSTEM) };
        let len = o.len();
        store.put(PARTNERS_ID, class, &buf[..len], env).await
    }

    /// Forget a computer: its key opens nothing from now on. Returns whether
    /// there was one.
    pub async fn remove<F: NorFlash>(
        store: &mut Store<'_, F>,
        computer: &[u8; COMPUTER],
        env: &mut impl Env,
    ) -> Result<bool, Error> {
        let mut all = Self::load(store).await?;
        let Some(p) = all.0.iter_mut().find(|p| p.as_ref().is_some_and(|p| p.computer == *computer)) else {
            return Ok(false);
        };
        *p = None;
        all.save(store, env).await?;
        Ok(true)
    }

    /// Take a computer in, in place of an earlier entry for the same one.
    /// `wished` is the number that it had before, or 0. `None` if there are
    /// too many.
    pub(crate) fn add<F>(&mut self, mut new: Partner, wished: u8, store: &Store<'_, F>) -> Option<Partner>
    where
        F: NorFlash,
    {
        let same = |p: &Option<Partner>| p.as_ref().is_some_and(|p| p.computer == new.computer);
        let place = self.0.iter().position(same).or(self.0.iter().position(Option::is_none))?;
        self.0[place] = None;
        // Two of one name could not be told apart when the device asks.
        let taken = |n: &Name| self.iter().any(|p| p.name.is_like(n));
        let numbered = (2..=MOST as u8 + 1).map(|i| new.name.numbered(i)).find(|n| !taken(n));
        if taken(&new.name) {
            new.name = numbered?;
        }
        let free = |n: u8| (2..255).contains(&n) && self.iter().all(|p| p.replica != n);
        let mut used = [false; 256];
        for r in (0..).map_while(|i| store.nth(i)) {
            used[usize::from((r.id >> 24) as u8)] = true;
        }
        let unused = (2..255).find(|n| free(*n) && !used[usize::from(*n)]);
        new.replica = Some(wished).filter(|n| free(*n)).or(unused).or((2..255).find(|n| free(*n)))?;
        self.0[place] = Some(new.clone());
        Some(new)
    }

    fn encode(&self, o: &mut Out) -> Result<(), NoSpace> {
        o.byte(FORM)?;
        for p in self.iter() {
            o.bytes(&p.computer)?;
            o.bytes(&*p.key)?;
            o.byte(p.replica)?;
            o.bytes(&p.seen.to_le_bytes())?;
            o.bytes(&p.last.to_le_bytes())?;
            o.bytes(&p.paired.to_le_bytes())?;
            o.byte(p.name.as_str().len() as u8)?;
            o.bytes(p.name.as_str().as_bytes())?;
        }
        Ok(())
    }

    fn decode(b: &[u8]) -> Option<Self> {
        let mut i = In(b);
        let mut all = Self::default();
        if i.byte()? != FORM {
            return None;
        }
        for to in &mut all.0 {
            if i.is_empty() {
                break;
            }
            let computer = i.bytes(COMPUTER)?.try_into().ok()?;
            let mut key = Key::default();
            key.copy_from_slice(i.bytes(KEY)?);
            let replica = i.byte()?;
            let seen = i.bytes(4)?.try_into().map(u32::from_le_bytes).ok()?;
            let last = i.bytes(4)?.try_into().map(u32::from_le_bytes).ok()?;
            let paired = i.bytes(4)?.try_into().map(u32::from_le_bytes).ok()?;
            let len = i.byte()?;
            let name = Name::new(text(i.bytes(len.into())?));
            *to = Some(Partner { computer, key, name, replica, seen, last, paired });
        }
        Some(all)
    }
}

/// The page on the device that shows a code. As long as it is open, a new
/// computer may try; each try uses the code up, whatever becomes of it, so a
/// code can be guessed at once at most.
pub struct Pairing {
    code: [u8; CODE],
    left: u8,
}

impl Drop for Pairing {
    fn drop(&mut self) {
        self.code.zeroize();
    }
}

impl Pairing {
    pub fn new(random: impl FnMut(&mut [u8])) -> Self {
        let mut p = Pairing { code: [0; CODE], left: TRIES };
        p.renew(random);
        p
    }

    fn renew(&mut self, mut random: impl FnMut(&mut [u8])) {
        let mut b = [0; 8];
        random(&mut b);
        let mut n = u64::from_le_bytes(b);
        for d in &mut self.code {
            *d = b'0' + (n % 10) as u8;
            n /= 10;
        }
        b.zeroize();
    }

    /// The digits to show. Look again after each try: they are others then.
    /// `None` after too many tries; the owner has to open the page anew.
    pub fn code(&self) -> Option<&str> {
        core::str::from_utf8(&self.code).ok().filter(|_| self.left > 0)
    }

    pub(crate) fn take(&mut self, random: impl FnMut(&mut [u8])) -> Option<Zeroizing<[u8; CODE]>> {
        self.left = self.left.checked_sub(1)?;
        let code = Zeroizing::new(self.code);
        self.renew(random);
        Some(code)
    }
}

/// One side's half of the exchange with the code.
pub(crate) fn half(code: &[u8], run: &[u8; RUN], random: &[u8; 64]) -> Half {
    Half::new(code, VERSION_NAME, run, random)
}

/// The key from that exchange. It is for one handshake only, from which comes
/// the one that the partners keep.
pub(crate) fn agree(half: &Half, run: &[u8; RUN], theirs: &[u8; POINT], first: bool) -> Option<Key> {
    let shared = half.finish(run, theirs, first)?;
    let mut key = Key::default();
    Hkdf::<Sha256>::new(None, &*shared).expand(b"HandOS sync 3 code", &mut *key).ok()?;
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_and_read() {
        let p = |n: u8| Partner {
            computer: [n; COMPUTER],
            key: Zeroizing::new([n + 1; KEY]),
            name: Name::new("x".repeat(n.into()).as_str()),
            replica: n,
            seen: 7,
            last: 9,
            paired: 11,
        };
        let all = Partners([Some(p(2)), None, Some(p(200)), Some(p(0))]);
        let mut b = [0; SIZE];
        let mut o = Out::new(&mut b);
        all.encode(&mut o).unwrap();
        let b = o.finish();
        let back = Partners::decode(b).unwrap();
        for (a, b) in all.iter().zip(back.iter()) {
            assert_eq!((a.computer, &a.key, a.name, a.replica), (b.computer, &b.key, b.name, b.replica));
            assert_eq!((b.seen, b.last, b.paired), (7, 9, 11));
        }
        assert_eq!(back.iter().count(), 3);
        // Cut or damaged: some partners or none, never a panic.
        for n in 0..b.len() {
            _ = Partners::decode(&b[..n]);
            let mut d = b.to_vec();
            d[n] ^= 0x55;
            _ = Partners::decode(&d);
        }
    }

    #[test]
    fn a_code_is_good_for_one_try() {
        let mut n = 0u8;
        let mut random = |b: &mut [u8]| {
            n += 1;
            b.fill(n);
        };
        let mut p = Pairing::new(&mut random);
        let mut seen = vec![p.code().unwrap().to_owned()];
        while p.code().is_some() {
            let used = p.take(&mut random).unwrap();
            assert_eq!(used[..], *seen.last().unwrap().as_bytes());
            seen.extend(p.code().map(str::to_owned));
        }
        assert_eq!((seen.len(), p.take(&mut random).is_none()), (TRIES.into(), true));
        assert!(seen.iter().all(|c| c.bytes().all(|b| b.is_ascii_digit())) && seen[0] != seen[1]);
    }
}

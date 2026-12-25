//! Saved Wi-Fi networks, and which of those around to join. Only logic: the
//! radio, the scan and the storage are the caller's.
//!
//! A [`Network`] is one record of [`RECORD`] bytes for `hand-settings`. Its
//! password is sealed by the vault (`Purpose::Wifi`) together with the name
//! and the protection, so a record that somebody changed does not open. The
//! name itself is not sealed: the device must know what to look for before
//! the first unlock.
//!
//! Rules of the choice:
//! - A network saved with protection is never joined under its name without
//!   it, nor with a weaker kind. WEP and the first WPA are not used at all.
//! - Open networks are joined by themselves only if the owner says so: anybody
//!   can use their name.
//! - The present network is kept unless it is weak, or another is much better.
//! - A wrong password is tried twice, then not until it is changed. After
//!   other failures the pauses grow.

use hand_vault::Random;
use hand_vault::keys::{OVERHEAD, Sealer};
use zeroize::Zeroizing;

pub const MAX_SAVED: usize = 16;
pub const MAX_SSID: usize = 32;
/// 63 characters, or 64 hexadecimal digits of the key itself.
pub const MAX_PASSWORD: usize = 64;
const PLAIN: usize = 1 + MAX_PASSWORD;
const SEALED: usize = PLAIN + OVERHEAD;
pub const RECORD: usize = 9 + MAX_SSID + SEALED;
const VERSION: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Empty or longer than 32 bytes.
    Name,
    /// Not 8 to 63 characters; or none for a protected network.
    Password,
    /// All [`MAX_SAVED`] places are taken.
    Full,
    /// Not a record, or one that was changed.
    Damaged,
    Vault(hand_vault::Error),
}

/// A network's name: any bytes, mostly UTF-8.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Ssid {
    len: u8,
    b: [u8; MAX_SSID],
}

impl Ssid {
    pub fn new(name: &[u8]) -> Result<Self, Error> {
        let mut b = [0; MAX_SSID];
        if name.is_empty() {
            return Err(Error::Name);
        }
        b.get_mut(..name.len()).ok_or(Error::Name)?.copy_from_slice(name);
        Ok(Self { len: name.len() as u8, b })
    }

    pub fn bytes(&self) -> &[u8] {
        self.b.get(..self.len.into()).unwrap_or_default()
    }
}

impl core::fmt::Debug for Ssid {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "\"{}\"", self.bytes().escape_ascii())
    }
}

/// The least protection under which a saved network is joined.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Protection {
    None,
    Wpa2,
    Wpa3,
}

/// What an access point offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offers {
    Open,
    /// WEP or the first WPA.
    Broken,
    Wpa2,
    Wpa2Wpa3,
    Wpa3,
    /// With user names; not supported.
    Enterprise,
}

impl Offers {
    fn is_enough(self, least: Protection) -> bool {
        match least {
            Protection::None => self == Offers::Open,
            Protection::Wpa2 => matches!(self, Offers::Wpa2 | Offers::Wpa2Wpa3 | Offers::Wpa3),
            Protection::Wpa3 => matches!(self, Offers::Wpa2Wpa3 | Offers::Wpa3),
        }
    }

    /// For saving a network that is seen now; `None` if it cannot be used.
    /// With a mixed one the radio must be told to use WPA3 only.
    pub fn protection(self) -> Option<Protection> {
        match self {
            Offers::Open => Some(Protection::None),
            Offers::Wpa2 => Some(Protection::Wpa2),
            Offers::Wpa2Wpa3 | Offers::Wpa3 => Some(Protection::Wpa3),
            Offers::Broken | Offers::Enterprise => None,
        }
    }
}

/// One access point of a scan.
#[derive(Clone, Copy, Debug)]
pub struct Seen {
    pub ssid: Ssid,
    pub offers: Offers,
    /// dBm.
    pub signal: i8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Network {
    pub ssid: Ssid,
    protection: Protection,
    /// Join without being asked.
    pub auto: bool,
    /// Does not tell its name; it must be called by it.
    pub hidden: bool,
    /// The owner's order: higher first.
    pub rank: i8,
    /// Day (since 1970) of the last use.
    pub used: u32,
    sealed: [u8; SEALED],
}

impl core::fmt::Debug for Network {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Network")
            .field("ssid", &self.ssid)
            .field("protection", &self.protection)
            .finish_non_exhaustive()
    }
}

/// A password in the open. Wiped when dropped.
pub struct Password(Zeroizing<[u8; PLAIN]>);

impl Password {
    pub fn as_str(&self) -> &str {
        let (len, rest) = self.0.split_first().unwrap_or((&0, &[]));
        rest.get(..usize::from(*len)).and_then(|b| core::str::from_utf8(b).ok()).unwrap_or("")
    }
}

fn is_password(p: &str) -> bool {
    match p.len() {
        8..=63 => p.bytes().all(|b| matches!(b, b' '..=b'~')),
        64 => p.bytes().all(|b| b.is_ascii_hexdigit()),
        _ => false,
    }
}

impl Network {
    /// `password` is `None` for an open network, and only there.
    pub fn new(
        ssid: Ssid,
        protection: Protection,
        password: Option<&str>,
        sealer: &Sealer<'_>,
        random: &mut impl Random,
    ) -> Result<Self, Error> {
        let mut n = Self {
            ssid,
            protection,
            auto: protection != Protection::None,
            hidden: false,
            rank: 0,
            used: 0,
            sealed: [0; SEALED],
        };
        match password {
            None if protection == Protection::None => {}
            Some(p) if protection != Protection::None && is_password(p) => {
                // Always the same length, so that it does not tell the password's.
                let mut plain = Zeroizing::new([0; PLAIN]);
                plain[0] = p.len() as u8;
                plain[1..=p.len()].copy_from_slice(p.as_bytes());
                let context: &[&[u8]] = &[b"wifi", ssid.bytes(), &[protection as u8]];
                sealer.seal(context, &*plain, &mut n.sealed, random).map_err(Error::Vault)?;
            }
            _ => return Err(Error::Password),
        }
        Ok(n)
    }

    pub fn protection(&self) -> Protection {
        self.protection
    }

    /// `None` for an open network.
    pub fn password(&self, sealer: &Sealer<'_>) -> Result<Option<Password>, Error> {
        if self.protection == Protection::None {
            return Ok(None);
        }
        let mut sealed = Zeroizing::new(self.sealed);
        let context: &[&[u8]] = &[b"wifi", self.ssid.bytes(), &[self.protection as u8]];
        let plain = sealer.open(context, &mut *sealed).map_err(Error::Vault)?;
        let mut p = Password(Zeroizing::new([0; PLAIN]));
        p.0.copy_from_slice(plain.get(..PLAIN).ok_or(Error::Damaged)?);
        if is_password(p.as_str()) { Ok(Some(p)) } else { Err(Error::Damaged) }
    }

    pub fn encode(&self) -> [u8; RECORD] {
        let mut b = [0; RECORD];
        let flags = u8::from(self.auto) | u8::from(self.hidden) << 1;
        b[..5].copy_from_slice(&[VERSION, flags, self.protection as u8, self.rank as u8, self.ssid.len]);
        b[5..9].copy_from_slice(&self.used.to_le_bytes());
        b[9..9 + MAX_SSID].copy_from_slice(&self.ssid.b);
        b[9 + MAX_SSID..].copy_from_slice(&self.sealed);
        b
    }

    pub fn decode(record: &[u8]) -> Result<Self, Error> {
        let b: &[u8; RECORD] = record.try_into().map_err(|_| Error::Damaged)?;
        let protection = match b[2] {
            0 => Protection::None,
            1 => Protection::Wpa2,
            2 => Protection::Wpa3,
            _ => return Err(Error::Damaged),
        };
        if b[0] != VERSION || b[1] > 3 {
            return Err(Error::Damaged);
        }
        let name = b[9..9 + MAX_SSID].get(..b[4].into()).ok_or(Error::Damaged)?;
        let mut sealed = [0; SEALED];
        sealed.copy_from_slice(&b[9 + MAX_SSID..]);
        Ok(Self {
            ssid: Ssid::new(name).map_err(|_| Error::Damaged)?,
            protection,
            auto: b[1] & 1 != 0,
            hidden: b[1] & 2 != 0,
            rank: b[3] as i8,
            used: u32::from_le_bytes([b[5], b[6], b[7], b[8]]),
            sealed,
        })
    }
}

/// Why joining failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The network said so, or broke off while keys were agreed.
    WrongPassword,
    /// Anything else: gone, full, no address given.
    Other,
}

#[derive(Clone, Copy)]
struct Place {
    network: Option<Network>,
    failed: u8,
    wrong: u8,
    /// Not before this second.
    pause: u64,
}

/// The network that is joined now.
#[derive(Clone, Copy, Debug)]
pub struct Present {
    /// Its place in [`Saved`].
    pub place: usize,
    pub signal: i8,
    /// Something is under way that a change would break, such as SSH.
    pub busy: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Keep what there is, connected or not.
    Stay,
    /// The place in [`Saved`] and the index in the scan.
    Join { place: usize, seen: usize },
}

/// From here on up a network works well.
const GOOD: i8 = -70;
/// Below this nothing works.
const USELESS: i8 = -88;
/// So much stronger must another one be.
const BETTER: i16 = 12;

/// All saved networks. A place keeps its number, which can be the key under
/// which the caller stores the record.
pub struct Saved([Place; MAX_SAVED]);

impl Default for Saved {
    fn default() -> Self {
        Self::new()
    }
}

impl Saved {
    pub const fn new() -> Self {
        Self([Place { network: None, failed: 0, wrong: 0, pause: 0 }; MAX_SAVED])
    }

    /// Puts a stored record back.
    pub fn restore(&mut self, place: usize, record: &[u8]) -> Result<(), Error> {
        let network = Some(Network::decode(record)?);
        *self.0.get_mut(place).ok_or(Error::Full)? = Place { network, failed: 0, wrong: 0, pause: 0 };
        Ok(())
    }

    pub fn iter(&self) -> impl Iterator<Item = (usize, &Network)> {
        self.0.iter().enumerate().filter_map(|(i, p)| Some((i, p.network.as_ref()?)))
    }

    pub fn get(&self, place: usize) -> Option<&Network> {
        self.0.get(place)?.network.as_ref()
    }

    /// Adds a network, or replaces the one of the same name, and forgets its
    /// failures. Returns the place to store.
    pub fn put(&mut self, n: Network) -> Result<usize, Error> {
        let same = |p: &Place| p.network.is_some_and(|o| o.ssid == n.ssid);
        let place = self.0.iter().position(same).or_else(|| self.0.iter().position(|p| p.network.is_none()));
        let place = place.ok_or(Error::Full)?;
        self.0[place] = Place { network: Some(n), failed: 0, wrong: 0, pause: 0 };
        Ok(place)
    }

    pub fn remove(&mut self, place: usize) {
        if let Some(p) = self.0.get_mut(place) {
            *p = Place { network: None, failed: 0, wrong: 0, pause: 0 };
        }
    }

    /// The names to call out for hidden networks. This tells everybody around
    /// what this device knows, so do it only when [`choose`](Self::choose)
    /// finds nothing.
    pub fn to_call(&self) -> impl Iterator<Item = &Ssid> {
        self.iter().filter(|(_, n)| n.hidden && n.auto).map(|(_, n)| &n.ssid)
    }

    /// What to do after a scan. `now` are seconds of any clock that only runs
    /// forward.
    pub fn choose(&self, seen: &[Seen], present: Option<Present>, now: u64) -> Choice {
        if present.is_some_and(|p| p.busy) {
            return Choice::Stay;
        }
        let mut best: Option<(i8, i8, u32, Choice)> = None;
        for (i, s) in seen.iter().enumerate() {
            let fits = |p: &Place| {
                let n = p.network.as_ref()?;
                (n.ssid == s.ssid && n.auto && s.offers.is_enough(n.protection)).then_some(*n)
            };
            let found = self.0.iter().enumerate().find_map(|(place, p)| Some((place, p, fits(p)?)));
            let Some((place, p, n)) = found else { continue };
            if s.signal < USELESS || p.wrong >= 2 || now < p.pause || present.is_some_and(|p| p.place == place) {
                continue;
            }
            // Beyond "good" more strength changes nothing; then the last used.
            let key = (n.rank, s.signal.min(GOOD), n.used, Choice::Join { place, seen: i });
            if best.is_none_or(|b| (b.0, b.1, b.2) < (key.0, key.1, key.2)) {
                best = Some(key);
            }
        }
        let Some((rank, signal, _, join)) = best else { return Choice::Stay };
        let Some(present) = present else { return join };
        let own = self.get(present.place).map_or(i8::MIN, |n| n.rank);
        let better = i16::from(signal) >= i16::from(present.signal) + BETTER;
        // One that the owner prefers must work well, or it goes to and fro.
        let go = if rank > own { signal >= GOOD } else { present.signal < GOOD && (better && rank == own) };
        // On the edge anything stronger will do.
        let lost = present.signal < USELESS + 6 && better;
        if go || lost { join } else { Choice::Stay }
    }

    /// Joined, with an address. `today` is the day since 1970; the return
    /// value says whether the record changed and should be stored.
    pub fn joined(&mut self, place: usize, today: u32) -> bool {
        let Some(p) = self.0.get_mut(place) else { return false };
        (p.failed, p.wrong, p.pause) = (0, 0, 0);
        p.network.as_mut().is_some_and(|n| core::mem::replace(&mut n.used, today) != today)
    }

    pub fn failed(&mut self, place: usize, why: Failure, now: u64) {
        let Some(p) = self.0.get_mut(place) else { return };
        p.failed = p.failed.saturating_add(1);
        if why == Failure::WrongPassword {
            p.wrong = p.wrong.saturating_add(1);
        }
        // 10, 20, 40 … seconds, at most 10 minutes.
        p.pause = now.saturating_add((10u64 << (p.failed - 1).min(10)).min(600));
    }

    /// Whether the owner has to enter the password again.
    pub fn needs_password(&self, place: usize) -> bool {
        self.0.get(place).is_some_and(|p| p.wrong >= 2)
    }
}

//! What a tunnel is: read from a `.conf` file as `wg-quick` takes it, or put
//! together by hand, and kept as a [record](Conf::write).

use crate::{Ip, Net, noise::public_key};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// So many networks may lie behind the tunnel: "everything but the own network"
/// is a list of some thirty.
pub const NETS: usize = 32;
pub const HOST: usize = 64;
/// A key as text, base64.
pub const KEY_TEXT: usize = 44;
/// The longest record.
pub const RECORD: usize = 1 + 3 * 32 + 5 + 8 + 2 + 2 + 2 + 1 + HOST + 1 + 5 * NETS;
/// What `wg-quick` takes for an ordinary network, and the most that we carry.
pub const MTU: u16 = 1420;
/// Below this IPv4 itself does not work everywhere.
pub const LEAST_MTU: u16 = 576;

/// Why a file is not a tunnel. With the number of a line, from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// This line is not understood.
    Line(u16),
    /// More than one other side.
    Peers(u16),
    /// The address of the other side is one of IPv6.
    Six(u16),
    TooMany(u16),
    /// Nothing in it says that it is a tunnel, or it ends too early.
    NoPrivateKey,
    NoPublicKey,
    /// No address of our own, or only one of IPv6.
    NoAddress,
    NoEndpoint,
    /// Nothing may go through it.
    NoNets,
}

/// All that is known of one tunnel. Wiped when dropped, as it holds keys.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct Conf {
    pub private: [u8; 32],
    /// The other side.
    pub peer: [u8; 32],
    /// The preshared key; all zero if there is none.
    pub shared: [u8; 32],
    #[zeroize(skip)]
    pub address: Net,
    /// Zero where there is none.
    pub dns: [Ip; 2],
    pub mtu: u16,
    host: [u8; HOST],
    host_len: u8,
    pub port: u16,
    /// What lies behind the tunnel. Unused ones are [`NOTHING`].
    #[zeroize(skip)]
    pub allowed: [Net; NETS],
    /// In seconds, or 0.
    pub keepalive: u16,
}

/// A network that has no address in it which anybody could send to.
pub const NOTHING: Net = Net { ip: [0; 4], bits: 32 };

impl core::fmt::Debug for Conf {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Conf").finish_non_exhaustive()
    }
}

impl Default for Conf {
    fn default() -> Self {
        Self {
            private: [0; 32],
            peer: [0; 32],
            shared: [0; 32],
            address: Net::default(),
            dns: [[0; 4]; 2],
            mtu: MTU,
            host: [0; HOST],
            host_len: 0,
            port: 0,
            allowed: [NOTHING; NETS],
            keepalive: 0,
        }
    }
}

fn digit(c: u8) -> Option<u32> {
    Some(u32::from(match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    }))
}

/// A key as everybody writes it: 43 letters and `=`.
#[must_use]
pub fn read_key(text: &str) -> Option<Zeroizing<[u8; 32]>> {
    let text: &[u8; KEY_TEXT] = text.trim().as_bytes().try_into().ok()?;
    let mut key = Zeroizing::new([0; 32]);
    if text[KEY_TEXT - 1] != b'=' {
        return None;
    }
    for (to, from) in key.chunks_mut(3).zip(text.chunks(4)) {
        let mut bits = 0;
        for c in &from[..=to.len()] {
            bits = bits << 6 | digit(*c)?;
        }
        if to.len() == 2 {
            // 18 bits for 16: the last two say nothing, and are zero.
            if bits & 3 != 0 {
                return None;
            }
            bits <<= 6;
        }
        to.copy_from_slice(&bits.to_be_bytes()[1..=to.len()]);
    }
    Some(key)
}

/// The other way. It is ASCII.
#[must_use]
pub fn write_key(key: &[u8; 32]) -> [u8; KEY_TEXT] {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = [b'='; KEY_TEXT];
    for (to, from) in out.chunks_mut(4).zip(key.chunks(3)) {
        let mut b = [0; 4];
        b[1..=from.len()].copy_from_slice(from);
        let bits = u32::from_be_bytes(b);
        for (i, to) in to.iter_mut().take(from.len() + 1).enumerate() {
            *to = DIGITS[(bits >> (18 - 6 * i)) as usize & 63];
        }
    }
    out
}

/// `10.0.0.1`.
#[must_use]
pub fn read_ip(s: &str) -> Option<Ip> {
    s.trim().parse::<core::net::Ipv4Addr>().ok().map(|a| a.octets())
}

/// `10.0.0.0/24`, or an address alone.
#[must_use]
pub fn read_net(s: &str) -> Option<Net> {
    let (ip, bits) = match s.trim().split_once('/') {
        Some((ip, bits)) => (ip, bits.parse().ok().filter(|b| *b <= 32)?),
        None => (s, 32),
    };
    Some(Net { ip: read_ip(ip)?, bits })
}

/// An address or a network of IPv6.
#[must_use]
pub fn is_six(s: &str) -> bool {
    let ip = s.split('/').next().unwrap_or(s);
    ip.trim().parse::<core::net::Ipv6Addr>().is_ok()
}

/// Letters, digits and what else a name can have. No spaces: the name goes into
/// a question for a server.
fn is_host(s: &str) -> bool {
    let part =
        |p: &str| !p.is_empty() && p.len() < 64 && p.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c));
    s.len() <= HOST && s.split('.').all(part)
}

impl Conf {
    /// The name or address of the other side.
    #[must_use]
    pub fn host(&self) -> &str {
        self.host.get(..self.host_len.into()).and_then(|h| core::str::from_utf8(h).ok()).unwrap_or("")
    }

    /// False if it can be no name.
    pub fn set_host(&mut self, host: &str) -> bool {
        let good = is_host(host);
        if good {
            self.host = [0; HOST];
            self.host[..host.len()].copy_from_slice(host.as_bytes());
            self.host_len = host.len() as u8;
        }
        good
    }

    /// The networks behind the tunnel.
    pub fn nets(&self) -> impl Iterator<Item = &Net> {
        self.allowed.iter().filter(|n| **n != NOTHING)
    }

    /// Everything goes through it, by its own account. Some write that as two
    /// halves.
    #[must_use]
    pub fn is_all(&self) -> bool {
        let half = |ip| self.nets().any(|n| n.bits == 1 && n.has(ip));
        self.nets().any(|n| n.bits == 0) || (half([0; 4]) && half([128, 0, 0, 0]))
    }

    /// Whether a packet to there goes through it.
    #[must_use]
    pub fn leads_to(&self, ip: Ip) -> bool {
        self.allowed.iter().any(|n| n.has(ip))
    }

    /// False if there is no room.
    pub fn add_net(&mut self, net: Net) -> bool {
        if net == NOTHING {
            return true;
        }
        let free = self.allowed.iter_mut().find(|n| **n == NOTHING);
        free.map(|f| *f = net).is_some()
    }

    #[must_use]
    pub fn public(&self) -> [u8; 32] {
        public_key(&self.private)
    }

    /// What is missing.
    ///
    /// # Errors
    /// One of those without a line.
    pub fn check(&self) -> Result<(), Error> {
        match () {
            () if self.private == [0; 32] => Err(Error::NoPrivateKey),
            () if self.address.ip == [0; 4] => Err(Error::NoAddress),
            () if self.peer == [0; 32] => Err(Error::NoPublicKey),
            () if self.host_len == 0 || self.port == 0 => Err(Error::NoEndpoint),
            () if self.nets().next().is_none() => Err(Error::NoNets),
            () => Ok(()),
        }
    }

    /// Reads a file. IPv6 in it is left out, as there is none here; what only a
    /// computer can do, such as `PostUp`, too.
    ///
    /// # Errors
    /// The first thing that is wrong with it.
    pub fn read(text: &str) -> Result<Self, Error> {
        #[derive(PartialEq)]
        enum Part {
            None,
            Interface,
            Peer,
        }
        let (mut c, mut part, mut peers) = (Self::default(), Part::None, 0);
        // Some editors put a mark at the beginning.
        for (i, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
            let nr = u16::try_from(i + 1).unwrap_or(u16::MAX);
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if line.eq_ignore_ascii_case("[interface]") {
                part = Part::Interface;
                continue;
            }
            if line.eq_ignore_ascii_case("[peer]") {
                (part, peers) = (Part::Peer, peers + 1);
                if peers > 1 {
                    return Err(Error::Peers(nr));
                }
                continue;
            }
            let (name, value) = line.split_once('=').ok_or(Error::Line(nr))?;
            let (name, value) = (name.trim(), value.trim());
            let is = |n: &str| name.eq_ignore_ascii_case(n);
            let done = match part {
                Part::Interface => c.read_ours(is, value),
                Part::Peer => c.read_theirs(is, value, nr)?,
                Part::None => None,
            };
            done.ok_or(Error::Line(nr))?;
        }
        c.check()?;
        Ok(c)
    }

    fn read_ours(&mut self, is: impl Fn(&str) -> bool, value: &str) -> Option<()> {
        match () {
            () if is("PrivateKey") => self.private = *read_key(value)?,
            () if is("Address") => {
                for a in value.split(',').filter(|a| !is_six(a)) {
                    let a = read_net(a)?;
                    if self.address.ip == [0; 4] {
                        self.address = a;
                    }
                }
            }
            // Names among them are for searching, which nobody does here.
            () if is("DNS") => {
                for ip in value.split(',').filter_map(read_ip) {
                    if let Some(free) = self.dns.iter_mut().find(|d| **d == [0; 4]) {
                        *free = ip;
                    }
                }
            }
            () if is("MTU") => self.mtu = MTU.min(value.parse().ok().filter(|m| *m >= LEAST_MTU)?),
            // We begin, so the number of our port is nobody's business.
            () if ["ListenPort", "FwMark", "Table", "PreUp", "PostUp", "PreDown", "PostDown", "SaveConfig"]
                .into_iter()
                .any(is) => {}
            () => return None,
        }
        Some(())
    }

    fn read_theirs(&mut self, is: impl Fn(&str) -> bool, value: &str, nr: u16) -> Result<Option<()>, Error> {
        let bad = Error::Line(nr);
        match () {
            () if is("PublicKey") => self.peer = *read_key(value).ok_or(bad)?,
            () if is("PresharedKey") => self.shared = *read_key(value).ok_or(bad)?,
            () if is("AllowedIPs") => {
                for n in value.split(',').filter(|n| !n.trim().is_empty() && !is_six(n)) {
                    if !self.add_net(read_net(n).ok_or(bad)?) {
                        return Err(Error::TooMany(nr));
                    }
                }
            }
            () if is("Endpoint") => {
                let (host, port) = value.rsplit_once(':').ok_or(bad)?;
                if host.starts_with('[') {
                    return Err(Error::Six(nr));
                }
                self.port = port.parse().ok().filter(|p| *p != 0).ok_or(bad)?;
                if !self.set_host(host) {
                    return Err(bad);
                }
            }
            () if is("PersistentKeepalive") => {
                self.keepalive = if value.eq_ignore_ascii_case("off") { 0 } else { value.parse().map_err(|_| bad)? };
            }
            () => return Ok(None),
        }
        Ok(Some(()))
    }

    /// Everything as bytes, for a store that seals them. Returns how many.
    pub fn write(&self, out: &mut [u8; RECORD]) -> usize {
        let mut at = 0;
        let mut put = |b: &[u8]| {
            out[at..at + b.len()].copy_from_slice(b);
            at += b.len();
        };
        put(&[1]);
        [&self.private, &self.peer, &self.shared].into_iter().for_each(|k| put(k));
        put(&self.address.ip);
        put(&[self.address.bits]);
        self.dns.iter().for_each(|d| put(d));
        [self.mtu, self.port, self.keepalive].iter().for_each(|n| put(&n.to_le_bytes()));
        put(&[self.host_len]);
        put(self.host().as_bytes());
        put(&[self.nets().count() as u8]);
        for n in self.nets() {
            put(&n.ip);
            put(&[n.bits]);
        }
        at
    }

    /// `None` if it is no such record.
    #[must_use]
    pub fn from_record(mut b: &[u8]) -> Option<Self> {
        fn take<const N: usize>(b: &mut &[u8]) -> Option<[u8; N]> {
            let (a, rest) = b.split_first_chunk()?;
            *b = rest;
            Some(*a)
        }
        let net = |b: &mut &[u8]| {
            let [i, j, k, l, bits] = take(b)?;
            (bits <= 32).then_some(Net { ip: [i, j, k, l], bits })
        };
        let b = &mut b;
        if take(b)? != [1] {
            return None;
        }
        let mut c = Self { private: take(b)?, peer: take(b)?, shared: take(b)?, address: net(b)?, ..Self::default() };
        c.dns = [take(b)?, take(b)?];
        [c.mtu, c.port, c.keepalive] =
            [u16::from_le_bytes(take(b)?), u16::from_le_bytes(take(b)?), u16::from_le_bytes(take(b)?)];
        let [n] = take(b)?;
        let (host, rest) = b.split_at_checked(n.into())?;
        *b = rest;
        let [nets] = take(b)?;
        for _ in 0..nets {
            c.add_net(net(b)?).then_some(())?;
        }
        let good = b.is_empty() && (LEAST_MTU..=MTU).contains(&c.mtu) && c.set_host(core::str::from_utf8(host).ok()?);
        (good && c.check().is_ok()).then_some(c)
    }
}

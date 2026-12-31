//! One tunnel: what was agreed on, what is due, and what goes in and out.
//!
//! Nothing waits here. The caller has the socket and asks: [`Tunnel::poll`] for
//! what is to be sent now, until there is nothing more, and [`Tunnel::due`] for
//! when to ask again. A packet is sent with [`Tunnel::send`] once
//! [`Tunnel::is_ready`]; until then it stays where it is, and
//! [`Tunnel::want`] says that there is one. Times are milliseconds that never
//! go back.
//!
//! **The time in the handshake.** Its receiver takes a handshake only if the
//! time in it is later than any before from the same key, so that nobody can
//! play back an old one. Nothing else is done with that time. A device whose
//! battery was flat may believe that it is 1970, and would be ignored until its
//! clock is set, which may need the tunnel. So the caller gives each new
//! `Tunnel` a [`Stamps`]: a stretch of times that begins behind everything that
//! was ever used, and whose end was written down before the first is used.

use crate::noise::{Begun, COOKIE, HEAD, INITIATION, Key, Pair, RESPONSE, STAMP, TAG, mac};
use crate::session::{REJECT_TIME, REKEY_TIME, Session};
use crate::{Conf, Endpoint, Net, addresses};
use zeroize::Zeroizing;

/// Section 6.1, in ms.
const REKEY_TIMEOUT: u64 = 5_000;
const REKEY_ATTEMPT: u64 = 90_000;
const KEEPALIVE: u64 = 10_000;
/// So that two sides do not always begin at the same time.
const JITTER: u64 = 333;
/// A cookie holds so long, and so does the secret that they are made with.
const COOKIE_TIME: u64 = 120_000;
/// More beginnings than these in a second are too many, and whoever sends them
/// has to show that they are where they say. The other side needs one or two.
const CALM: u32 = 4;
/// Unanswered for so long, the other side is said not to answer.
const SILENT: u64 = 12_000;

/// Room for a packet and all that is put around it.
#[must_use]
pub const fn around(packet: usize) -> usize {
    packet.next_multiple_of(16) + HEAD + TAG
}

/// Before the packet in the buffer of [`Tunnel::send`].
pub const BEFORE: usize = HEAD;
/// The least room that [`Tunnel::poll`] and [`Tunnel::receive`] need for what
/// they say.
pub const ROOM: usize = INITIATION;

/// Fills it with random bytes that are good enough for keys.
pub type Random<'a> = &'a mut dyn FnMut(&mut [u8]);

/// One of these times is used for each handshake, in steps of 16 ms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamps {
    next: u64,
    end: u64,
}

impl Stamps {
    /// The time in seconds, as far as anybody knows, and the end of the last
    /// stretch, or 0. [`Stamps::end`] has to be written down before a tunnel
    /// gets it.
    #[must_use]
    pub fn new(clock: u64, last_end: u64) -> Self {
        /// 38400 handshakes: two days of trying in vain. No longer, since each
        /// start gets another stretch, and the times should not run far ahead of
        /// a clock that is right: another device may take over the keys.
        const STRETCH: u64 = 600;
        let start = clock.max(last_end).min(u64::MAX >> 7);
        Self { next: start << 6, end: (start + STRETCH) << 6 }
    }

    /// In seconds.
    #[must_use]
    pub fn end(&self) -> u64 {
        self.end >> 6
    }

    /// As TAI64N.
    fn take(&mut self) -> Option<[u8; STAMP]> {
        if self.next >= self.end {
            return None;
        }
        let (secs, part) = (self.next >> 6, (self.next & 63) as u32);
        self.next += 1;
        let mut t = [0; STAMP];
        // TAI is ten seconds ahead of 1970, and labels begin with 2^62.
        t[..8].copy_from_slice(&((1 << 62) + 10 + secs).to_be_bytes());
        t[8..].copy_from_slice(&(part * 15_625_000).to_be_bytes());
        Some(t)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Nobody has wanted anything, or not for some minutes.
    Idle,
    /// It is being agreed on, for less than some seconds.
    Trying,
    Up,
    /// The other side does not answer.
    Silent,
}

/// What a datagram was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heard {
    /// Nothing to pass on; [`Tunnel::poll`] may have something now.
    Nothing,
    /// A packet: so many bytes at the beginning of the buffer.
    Packet(usize),
    /// So many bytes of `out` have to be sent back to where it came from.
    Reply(usize),
}

/// An answer that is still to come.
struct Waiting {
    begun: Begun,
    ours: u32,
    /// The first seal of what was sent, for a cookie.
    first: [u8; 16],
}

/// See the [module's](self) description.
pub struct Tunnel {
    pair: Pair,
    endpoint: Option<Endpoint>,
    allowed: [Net; crate::conf::NETS],
    mtu: usize,
    persistent: u64,
    stamps: Stamps,
    /// The latest time that the other side has begun with.
    heard: [u8; STAMP],
    waiting: Option<Waiting>,
    cookie: Option<([u8; 16], u64)>,
    /// What our own cookies are made with, and since when.
    secret: Option<(Zeroizing<Key>, u64)>,
    /// Beginnings in the second that began then.
    load: (u32, u64),
    /// The one before, the present one, and one that the other side has begun
    /// and not used yet.
    sessions: [Option<Session>; 3],
    /// A handshake is wanted since then.
    trying: Option<u64>,
    /// Unanswered since then, over all tries.
    silent: Option<u64>,
    /// When the next beginning may be sent.
    again: u64,
    /// Something has to be said by then, as we have heard something.
    keep: Option<u64>,
    /// Something should be heard by then, as we have said something.
    hope: Option<u64>,
    /// Now, so that the other side can use the new key.
    confirm: bool,
    /// When anything went either way.
    last: u64,
    agreed: Option<u64>,
    bytes: (u64, u64),
}

const BEFORE_THIS: usize = 0;
const PRESENT: usize = 1;
const NEXT: usize = 2;

impl Tunnel {
    /// `None` if the key of the other side is no key.
    #[must_use]
    pub fn new(conf: &Conf, stamps: Stamps) -> Option<Self> {
        Some(Self {
            pair: Pair::new(&conf.private, &conf.peer, &conf.shared)?,
            endpoint: None,
            allowed: conf.allowed,
            mtu: conf.mtu.into(),
            persistent: u64::from(conf.keepalive) * 1000,
            stamps,
            heard: [0; STAMP],
            waiting: None,
            cookie: None,
            secret: None,
            load: (0, 0),
            sessions: [None, None, None],
            trying: None,
            silent: None,
            again: 0,
            keep: None,
            hope: None,
            confirm: false,
            last: 0,
            agreed: None,
            bytes: (0, 0),
        })
    }

    /// Where the other side is, as far as anybody knows: it may move.
    #[must_use]
    pub fn endpoint(&self) -> Option<Endpoint> {
        self.endpoint
    }

    /// Another network, or a new address of the other side. The keys stay good,
    /// so what goes on inside goes on; a handshake shows whether it is there,
    /// and tells it where we are.
    pub fn moved(&mut self, now: u64, endpoint: Endpoint) {
        self.endpoint = Some(endpoint);
        (self.cookie, self.again, self.silent) = (None, now, None);
        self.trying = Some(now);
    }

    /// There is no network. Nothing is due until [`Tunnel::moved`].
    pub fn lost(&mut self) {
        (self.endpoint, self.trying, self.silent, self.waiting) = (None, None, None, None);
        (self.keep, self.hope, self.confirm) = (None, None, false);
    }

    /// Somebody has a packet to send, but the tunnel is not
    /// [ready](Tunnel::is_ready).
    pub fn want(&mut self, now: u64) {
        if self.trying.is_none() && self.endpoint.is_some() {
            self.trying = Some(now);
        }
    }

    fn present(&self, now: u64) -> Option<&Session> {
        self.sessions[PRESENT].as_ref().filter(|s| s.is_good(now))
    }

    #[must_use]
    pub fn is_ready(&self, now: u64) -> bool {
        self.endpoint.is_some() && self.present(now).is_some()
    }

    #[must_use]
    pub fn state(&self, now: u64) -> State {
        match self.silent {
            Some(since) if now.saturating_sub(since) >= SILENT => State::Silent,
            _ if self.is_ready(now) => State::Up,
            _ if self.trying.is_some() => State::Trying,
            _ => State::Idle,
        }
    }

    /// When keys were last agreed on.
    #[must_use]
    pub fn agreed(&self) -> Option<u64> {
        self.agreed
    }

    /// Bytes that came and went, with all that is around them.
    #[must_use]
    pub fn bytes(&self) -> (u64, u64) {
        self.bytes
    }

    /// It was tried for a minute and a half, and is not tried any more before
    /// somebody [wants](Tunnel::want) it again.
    #[must_use]
    pub fn has_given_up(&self) -> bool {
        self.silent.is_some() && self.trying.is_none()
    }

    /// The longest packet that it carries.
    #[must_use]
    pub fn mtu(&self) -> u16 {
        self.mtu as u16
    }

    /// No handshake can be begun with these [`Stamps`] any more.
    #[must_use]
    pub fn is_spent(&self) -> bool {
        self.stamps.next >= self.stamps.end
    }

    #[must_use]
    pub fn allows(&self, ip: crate::Ip) -> bool {
        self.allowed.iter().any(|n| n.has(ip))
    }

    /// Something was sent that has keys around it.
    fn went(&mut self, now: u64, n: usize, data: bool) {
        self.bytes.1 += n as u64;
        (self.keep, self.confirm, self.last) = (None, false, now);
        if data && self.hope.is_none() {
            self.hope = Some(now + KEEPALIVE + REKEY_TIMEOUT);
        }
    }

    /// Something true has come.
    fn came(&mut self, now: u64, from: Endpoint, n: usize) {
        self.bytes.0 += n as u64;
        self.endpoint = Some(from);
        (self.hope, self.silent, self.last) = (None, None, now);
    }

    /// Seals the packet of `len` bytes that lies [`BEFORE`] bytes behind the
    /// beginning of `buf`, which has [room](around) for all of it. The length of
    /// the datagram for [`Tunnel::endpoint`]; `None` if it cannot go: it is too
    /// long, or not for an address behind the tunnel, or there are no keys.
    pub fn send(&mut self, now: u64, buf: &mut [u8], len: usize) -> Option<usize> {
        let (_, to, _) = addresses(buf.get(BEFORE..BEFORE + len)?)?;
        if len > self.mtu || !self.allows(to) || !self.is_ready(now) {
            return None;
        }
        self.put(now, buf, len)
    }

    fn put(&mut self, now: u64, buf: &mut [u8], len: usize) -> Option<usize> {
        let session = self.sessions[PRESENT].as_mut()?;
        let n = session.seal(buf, len, self.mtu)?;
        if session.is_old(now) {
            self.want(now);
        }
        self.went(now, n, len > 0);
        Some(n)
    }

    /// What is to be sent to [`Tunnel::endpoint`] now, if there is anything. Ask
    /// until there is nothing.
    pub fn poll(&mut self, now: u64, out: &mut [u8], random: Random<'_>) -> Option<usize> {
        for s in &mut self.sessions {
            // With what little can still be read behind it.
            s.take_if(|s| now.saturating_sub(s.since) >= REJECT_TIME);
        }
        self.endpoint?;
        if self.hope.is_some_and(|t| now >= t) {
            self.hope = None;
            self.want(now);
        }
        let due = |t: Option<u64>| t.is_some_and(|t| now >= t);
        if self.confirm || due(self.keep) || (self.persistent > 0 && now >= self.last + self.persistent) {
            if self.present(now).is_some() {
                return self.put(now, out, 0);
            }
            (self.keep, self.confirm, self.last) = (None, false, now);
            if self.persistent > 0 {
                self.want(now);
            }
        }
        let since = self.trying?;
        if now.saturating_sub(since) >= REKEY_ATTEMPT {
            // Until somebody wants something again.
            (self.trying, self.waiting) = (None, None);
            // Otherwise the persistent keepalive would want it at once.
            self.last = now;
            return None;
        }
        if now < self.again {
            return None;
        }
        self.begin(now, out, random)
    }

    fn begin(&mut self, now: u64, out: &mut [u8], random: Random<'_>) -> Option<usize> {
        let out: &mut [u8; INITIATION] = out.first_chunk_mut()?;
        let Some(stamp) = self.stamps.take() else {
            self.trying = None;
            return None;
        };
        let (mut ephemeral, mut more) = (Zeroizing::new([0; 32]), [0; 6]);
        random(&mut *ephemeral);
        random(&mut more);
        let [a, b, c, d, e, f] = more;
        let ours = self.free_number(u32::from_le_bytes([a, b, c, d]));
        let begun = self.pair.begin(&ephemeral, ours, &stamp, out)?;
        let cookie = self.cookie.filter(|(_, since)| now.saturating_sub(*since) < COOKIE_TIME);
        let first = self.pair.stamp_macs(out, cookie.as_ref().map(|c| &c.0));
        self.waiting = Some(Waiting { begun, ours, first });
        self.again = now + REKEY_TIMEOUT + u64::from(u16::from_le_bytes([e, f])) % (JITTER + 1);
        self.silent.get_or_insert(now);
        self.last = now;
        self.bytes.1 += INITIATION as u64;
        Some(INITIATION)
    }

    /// A number that no session of ours has.
    fn free_number(&self, mut n: u32) -> u32 {
        while self.sessions.iter().flatten().any(|s| s.ours == n) || self.waiting.as_ref().is_some_and(|w| w.ours == n)
        {
            n = n.wrapping_add(1);
        }
        n
    }

    /// When [`Tunnel::poll`] has something to do, or [`Tunnel::state`] something
    /// else to say, if nothing else happens.
    #[must_use]
    pub fn due(&self, now: u64) -> Option<u64> {
        // So that no key stays longer than it is good for.
        let end = self.sessions.iter().flatten().map(|s| s.since + REJECT_TIME).min();
        if self.endpoint.is_none() {
            return end;
        }
        let handshake = self.trying.map(|since| self.again.min(since + REKEY_ATTEMPT));
        let persistent = (self.persistent > 0).then(|| self.last + self.persistent);
        let confirm = self.confirm.then_some(0);
        let silent = self.silent.map(|s| s + SILENT).filter(|t| *t > now);
        [handshake, persistent, confirm, self.keep, self.hope, silent, end].into_iter().flatten().min()
    }

    /// Takes a datagram from anywhere. `m` is spoilt by it; a packet lies at its
    /// beginning afterwards.
    pub fn receive(&mut self, now: u64, from: Endpoint, m: &mut [u8], out: &mut [u8], random: Random<'_>) -> Heard {
        let n = m.len();
        let Some((kind, _)) = m.split_first_chunk::<4>() else { return Heard::Nothing };
        match (u32::from_le_bytes(*kind), n) {
            (1, INITIATION) => self.asked(now, from, m, out, random).map_or(Heard::Nothing, Heard::Reply),
            (2, RESPONSE) => {
                if self.pair.is_for_us(m) {
                    _ = self.answered(now, from, m);
                }
                Heard::Nothing
            }
            (3, COOKIE) => {
                if let Some(w) = &self.waiting
                    && m[4..8] == w.ours.to_le_bytes()
                    && let Some(m) = m.first_chunk_mut()
                    && let Some(c) = self.pair.take_cookie(m, &w.first)
                {
                    // It goes with the next try, which comes at its time.
                    self.cookie = Some((c, now));
                }
                Heard::Nothing
            }
            (4, _) => self.data(now, from, m).map_or(Heard::Nothing, Heard::Packet),
            _ => Heard::Nothing,
        }
    }

    fn asked(&mut self, now: u64, from: Endpoint, m: &mut [u8], out: &mut [u8], random: Random<'_>) -> Option<usize> {
        if !self.pair.is_for_us(m) {
            return None;
        }
        if now.saturating_sub(self.load.1) >= 1000 {
            self.load = (0, now);
        }
        self.load.0 = self.load.0.saturating_add(1);
        if self.load.0 > CALM {
            let old = |(_, since): &(Zeroizing<Key>, u64)| now.saturating_sub(*since) >= COOKIE_TIME;
            self.secret.take_if(|s| old(s));
            let (secret, _) = self.secret.get_or_insert_with(|| {
                let mut s = Zeroizing::new([0; 32]);
                random(&mut *s);
                (s, now)
            });
            let cookie = mac(&**secret, [&from.ip, &from.port.to_be_bytes()]);
            if !Pair::has_cookie(m, &cookie) {
                let mut nonce = [0; 24];
                random(&mut nonce);
                self.pair.give_cookie(m, &cookie, &nonce, out.first_chunk_mut()?);
                self.bytes.1 += COOKIE as u64;
                return Some(COOKIE);
            }
            // Even so not without end: each costs some hundredths of a second.
            if self.load.0 > 5 * CALM {
                return None;
            }
        }
        let asked = self.pair.asked(m.first_chunk_mut()?)?;
        if asked.stamp <= self.heard {
            return None;
        }
        self.heard = asked.stamp;
        let (mut ephemeral, mut number) = (Zeroizing::new([0; 32]), [0; 4]);
        random(&mut *ephemeral);
        random(&mut number);
        let ours = self.free_number(u32::from_le_bytes(number));
        let out: &mut [u8; RESPONSE] = out.first_chunk_mut()?;
        let keys = self.pair.answer(&asked, &ephemeral, ours, out)?;
        let cookie = self.cookie.filter(|(_, since)| now.saturating_sub(*since) < COOKIE_TIME);
        self.pair.stamp_macs(out, cookie.as_ref().map(|c| &c.0));
        // Not used before the other side has shown that it has the keys: whoever
        // plays back a beginning has not.
        // Nor is its address taken for that of the other side before.
        self.sessions[NEXT] = Some(Session::new(keys, ours, asked.sender, now, false));
        self.bytes.0 += INITIATION as u64;
        self.bytes.1 += RESPONSE as u64;
        Some(RESPONSE)
    }

    fn answered(&mut self, now: u64, from: Endpoint, m: &mut [u8]) -> Option<()> {
        let w = self.waiting.as_ref()?;
        let m: &mut [u8; RESPONSE] = m.first_chunk_mut()?;
        if m[8..12] != w.ours.to_le_bytes() {
            return None;
        }
        let (keys, theirs) = self.pair.answered(&w.begun, m)?;
        let session = Session::new(keys, w.ours, theirs, now, true);
        (self.waiting, self.trying) = (None, None);
        // One that the other side has begun and not used is worth more than the
        // present one: it may be using it already.
        let present = self.sessions[PRESENT].take();
        self.sessions[BEFORE_THIS] = self.sessions[NEXT].take().or(present);
        self.sessions[PRESENT] = Some(session);
        (self.confirm, self.agreed) = (true, Some(now));
        self.came(now, from, RESPONSE);
        Some(())
    }

    fn data(&mut self, now: u64, from: Endpoint, m: &mut [u8]) -> Option<usize> {
        let ours = u32::from_le_bytes(*m.get(4..)?.first_chunk()?);
        let place = self.sessions.iter().position(|s| s.as_ref().is_some_and(|s| s.ours == ours))?;
        let session = self.sessions[place].as_mut()?;
        if !session.open(m, now) {
            return None;
        }
        // It may be too old to send by the time that an answer is ready.
        let aged = place == PRESENT
            && session.begun
            && now.saturating_sub(session.since) >= REJECT_TIME - KEEPALIVE - REKEY_TIMEOUT;
        if place == NEXT {
            self.sessions[BEFORE_THIS] = self.sessions[PRESENT].take();
            self.sessions[PRESENT] = self.sessions[NEXT].take();
            self.agreed = Some(now);
            // Whatever we had begun ourselves is not needed any more.
            (self.trying, self.waiting) = (None, None);
        }
        self.came(now, from, m.len());
        if aged {
            self.want(now);
        }
        let len = m.len() - HEAD - TAG;
        if len == 0 {
            return None;
        }
        self.keep.get_or_insert(now + KEEPALIVE);
        m.copy_within(HEAD.., 0);
        // Whatever the other side may send for, and its own length: the rest is
        // padding.
        let (source, _, len) = addresses(&m[..len])?;
        self.allows(source).then_some(len)
    }
}

const _: () = assert!(REKEY_TIME < REJECT_TIME);

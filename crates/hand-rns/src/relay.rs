//! Carrying traffic for others: what Reticulum calls a transport node.
//!
//! This is an option. A [`Node`] by itself never forwards anything; put a
//! [`Relay`] beside it to make it do so, and give received packets to
//! [`Relay::receive`] instead of [`Node::receive`].
//!
//! Packets to send wait here until the caller asks for them with
//! [`Relay::next`], for one interface at a time and whenever that interface is
//! free. So the caller alone decides about airtime, and a slow radio never
//! holds up a fast network. What waits is ordered by [`Rank`]. [`Share`] keeps
//! announces to a part of the airtime, 2 % in the reference program.
//!
//! What happens when it gets too much:
//!
//! - Announces take no room in the queue. Each destination has one place, a newer
//!   announce replaces the waiting one, near destinations go first, and those that
//!   announce too often go last. When the places are taken, the interface with the most of them
//!   loses one: the oldest that has been sent, else the one whose turn is last. After [`STALE`] ms
//!   one is not repeated any more.
//! - Packets wait at most [`WAIT`] ms: later the sender has repeated them or given up.
//! - When the queue is full, the interface with the most packets waiting loses one of
//!   lowest rank, the newest of those. A busy slow radio does not take the room of the others.
//! - A packet that is waiting already is not queued twice.
//! - When the link table is full, a new link takes the place of the one that has carried
//!   nothing but signs of life for longest, if that is at least [`IDLE`]; otherwise it is
//!   refused. Silent links end after 16 minutes, those that never open after 95 s at most. Whoever keeps
//!   sending on all links that there is room for does hold them; that costs a stamp for each, and airtime.
//! - Ways back for confirmations and searches for a path: expired ones go first, then
//!   the oldest of the interface with the most.

use crate::announce::Announce;
use crate::link::{self, IDLE, SILENCE_MAX, check_proof, opening, signalling};
use crate::node::{Event, INTERFACES, Least, Node};
use crate::packet::{HEADER_VIA, Header, Kind, MAX_HOPS, Packet, PacketBuf, To, context};
use crate::path::{OLD, PathRequest, request_address};
use crate::stamp::link_work;
use crate::{Address, Error, MTU, Random};
use core::cmp::Reverse;

/// Longest time a packet waits for its interface, in ms.
pub const WAIT: u64 = 20_000;
/// Before an announce is repeated: a random time up to this, so that neighbours do not all speak at once.
const JITTER: u64 = 1_000;
/// Before it is repeated a second time, if nobody was heard passing it on.
const AGAIN: u64 = 6_000;
/// How long an answer to a passed-on path request is waited for.
const SEARCH: u64 = 30_000;
/// How long the way back for a confirmation is remembered.
const PROOF: u64 = 120_000;
/// An announce that has not had its turn after this time, an hour, does not get it.
pub const STALE: u64 = 3_600_000;

/// How urgent a packet is. Lower ones wait for higher ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
    /// Announces of others. Keep these within a [`Share`].
    Announce,
    /// Path requests passed on, and answers to them. Somebody is waiting.
    Path,
    Data,
    /// Confirmations and other very short packets that save long ones from being repeated.
    Proof,
}

impl Rank {
    /// The rank of a packet of our own.
    pub fn of(p: &Packet) -> Self {
        match (p.header.kind, p.header.to, p.header.context) {
            (Kind::Announce, _, context::PATH_RESPONSE) => Self::Path,
            (Kind::Announce, _, _) => Self::Announce,
            (Kind::Data, To::Plain, _) => Self::Path,
            (Kind::Proof, _, _) | (_, To::Link, context::KEEP_ALIVE | context::ROUND_TRIP | context::CLOSE) => {
                Self::Proof
            }
            _ => Self::Data,
        }
    }
}

/// What a relay does on one interface.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Port {
    /// Repeat announces of others here. Without it the interface stays quiet, and
    /// who listens there has to ask for paths: "access point" in the manual.
    pub announces: bool,
    /// Pass on questions heard here for paths we do not know: "gateway" in the manual.
    pub search: bool,
    /// Carry on the announces of one destination heard here at most this often, in ms.
    /// 0 sets no limit.
    pub every: u64,
    /// How often a destination may break that limit before it applies.
    pub grace: u8,
}

impl Default for Port {
    fn default() -> Self {
        Self { announces: true, search: false, every: 0, grace: 0 }
    }
}

/// Keeps something to a part of the time.
#[derive(Clone, Copy, Debug)]
pub struct Share {
    percent: u8,
    free: u64,
}

impl Share {
    pub const fn new(percent: u8) -> Self {
        Self { percent, free: 0 }
    }

    pub fn open(&self, now: u64) -> bool {
        now >= self.free
    }

    /// Notes that `airtime` ms were used.
    pub fn used(&mut self, airtime: u64, now: u64) {
        self.free = now.max(self.free).saturating_add(airtime.saturating_mul(100) / u64::from(self.percent.max(1)));
    }
}

/// The newest announce of a destination, to be repeated and to answer questions with.
#[derive(Clone, Copy)]
struct Kept {
    address: Address,
    data: [u8; MTU - HEADER_VIA],
    len: u16,
    flag: bool,
    /// As we send it.
    hops: u8,
    time: u64,
    heard: u64,
    /// Interfaces, one bit each, on which to send it the first time, the second time, and as an answer.
    first: u8,
    second: u8,
    answer: u8,
    /// When the last question came that it answers.
    asked: u64,
    /// Where it came from.
    port: u8,
    /// Not to be sent before, the first time and the second.
    due: u64,
    again: u64,
    /// Announces that came while the one before was still waiting.
    haste: u8,
    /// When one was last accepted for carrying on, and how many came too soon after another.
    carried: Option<u64>,
    early: u8,
}

impl Kept {
    /// What goes first among announces for these interfaces: low before high.
    fn order(&self, ports: u8) -> (bool, u8, u8, u64) {
        (self.first & ports == 0, self.haste, self.hops, self.heard)
    }

    /// Who gives way first: highest goes. After the interface's share, those that are done, oldest first.
    fn value(&self, share: usize) -> (usize, bool, (bool, u8, u8, u64)) {
        let idle = self.first | self.second | self.answer == 0;
        (share, idle, if idle { (true, 0, 0, u64::MAX - self.heard) } else { self.order(u8::MAX) })
    }

    fn ready_at(&self, port: u8) -> Option<u64> {
        if self.first & port != 0 {
            return Some(self.due);
        }
        (self.second & port != 0).then_some(self.again)
    }

    fn packet(&self, relay: &Address, context: u8) -> PacketBuf {
        let mut h = Header::new(Kind::Announce, To::Single, self.address, context);
        (h.flag, h.hops, h.via) = (self.flag, self.hops, Some(*relay));
        // Always fits: the data was cut from a packet with room for two addresses.
        PacketBuf::with(&h, &[&self.data[..self.len.into()]]).unwrap_or(PacketBuf::EMPTY)
    }
}

/// One side of a link that runs through here.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Side {
    port: u8,
    /// Hops its packets have come when they arrive.
    hops: u8,
}

#[derive(Clone, Copy)]
struct Carried {
    id: Address,
    /// Checks the destination's agreement.
    signing: [u8; 32],
    asker: Side,
    far: Side,
    /// The destination has agreed.
    open: bool,
    closed: bool,
    last: u64,
    /// When it last carried something other than signs of life.
    used: u64,
}

/// The way back for the confirmation of a packet.
#[derive(Clone, Copy)]
struct Back {
    hash: Address,
    /// Where the packet came from, and where it went.
    from: u8,
    to: u8,
    at: u64,
}

#[derive(Clone, Copy)]
struct Wanted {
    address: Address,
    ports: u8,
    at: u64,
}

#[derive(Clone, Copy)]
struct Waiting {
    packet: PacketBuf,
    port: u8,
    rank: Rank,
    at: u64,
    /// Order of arrival.
    number: u32,
}

/// Counts for a status display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Packets handed out for sending.
    pub sent: u32,
    /// Thrown away for lack of room.
    pub dropped: u32,
    /// Waited too long.
    pub late: u32,
    /// Refused: bad proofs, too little work.
    pub refused: u32,
}

/// Forwards for others. `KEPT` announces of 552 bytes, `LINKS` links through
/// here of 72, `BACK` ways back for confirmations of 40, and `QUEUE` waiting
/// packets of 520. The last `SEEN` packets are known by marks of 8 bytes.
///
/// [`Handheld`] and [`Station`] are sensible sizes. Paths are in the node: have
/// at least as many there as announces here.
pub struct Relay<const KEPT: usize, const LINKS: usize, const BACK: usize, const QUEUE: usize, const SEEN: usize> {
    id: Address,
    pub ports: [Option<Port>; INTERFACES],
    kept: [Option<Kept>; KEPT],
    links: [Option<Carried>; LINKS],
    back: [Option<Back>; BACK],
    wanted: [Option<Wanted>; 8],
    queue: [Option<Waiting>; QUEUE],
    number: u32,
    seen: [u64; SEEN],
    seen_next: usize,
    counts: Counts,
}

/// For a radio in the pocket that helps its neighbours: 17 kB.
pub type Handheld = Relay<12, 16, 32, 12, 128>;
/// For a radio on a roof with power: 167 kB, best in external memory.
pub type Station = Relay<192, 128, 256, 64, 1024>;

fn bit(port: u8) -> u8 {
    1u8.checked_shl(port.into()).unwrap_or(0)
}

/// How many of these are on each interface.
fn shares(ports: impl Iterator<Item = u8>) -> [usize; INTERFACES] {
    let mut n = [0; INTERFACES];
    ports.for_each(|p| n[usize::from(p) % INTERFACES] += 1);
    n
}

/// The place for something new among `n`, of which `get` tells the interface and the time: a
/// free or expired one, else the oldest of the interface that has the most.
fn oldest(n: usize, get: impl Fn(usize) -> Option<(u8, u64)>, age: u64, now: u64) -> Option<usize> {
    let live = |i| get(i).filter(|(_, at)| now.saturating_sub(*at) < age);
    let shares = shares((0..n).filter_map(live).map(|(port, _)| port));
    let share = |port: u8| Reverse(shares[usize::from(port) % INTERFACES]);
    (0..n).min_by_key(|&i| live(i).map_or((false, Reverse(0), 0), |(port, at)| (true, share(port), at)))
}

fn mark(hash: &[u8; 32]) -> u64 {
    u64::from_le_bytes(core::array::from_fn(|i| hash[i]))
}

impl<const KEPT: usize, const LINKS: usize, const BACK: usize, const QUEUE: usize, const SEEN: usize>
    Relay<KEPT, LINKS, BACK, QUEUE, SEEN>
{
    /// `id` names this relay in every packet it repeats. Take the hash of an
    /// identity made for this purpose alone: with that of the user, everybody
    /// on the network could tell who carries the relay about.
    pub const fn new(id: Address) -> Self {
        Self {
            id,
            ports: [None; INTERFACES],
            kept: [const { None }; KEPT],
            links: [None; LINKS],
            back: [None; BACK],
            wanted: [None; 8],
            queue: [const { None }; QUEUE],
            number: 0,
            seen: [0; SEEN],
            seen_next: 0,
            counts: Counts { sent: 0, dropped: 0, late: 0, refused: 0 },
        }
    }

    pub fn id(&self) -> &Address {
        &self.id
    }

    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// Links that run through here now.
    pub fn links(&self) -> usize {
        self.links.iter().flatten().filter(|l| l.open && !l.closed).count()
    }

    fn port(&self, port: u8) -> Option<&Port> {
        self.ports.get(usize::from(port))?.as_ref()
    }

    fn was_seen(&self, mark: u64) -> bool {
        self.seen.contains(&mark)
    }

    fn see(&mut self, mark: u64) {
        if let Some(s) = self.seen.get_mut(self.seen_next) {
            *s = mark;
            self.seen_next = (self.seen_next + 1) % SEEN;
        }
    }

    fn first_time(&mut self, mark: u64) -> bool {
        let new = !self.was_seen(mark);
        if new {
            self.see(mark);
        }
        new
    }

    /// Takes in one packet, for the node or for others. Answers that the node
    /// has to give are queued like everything else.
    ///
    /// An error means that the packet was no good or that there was no room.
    pub fn receive<'a, const P: usize, const L: usize, const D: usize, const S: usize>(
        &mut self,
        node: &mut Node<P, L, D, S>,
        raw: &'a [u8],
        port: u8,
        now: u64,
        rng: &mut impl Random,
        out: &'a mut [u8; MTU],
    ) -> Result<Event<'a>, Error> {
        let p = Packet::parse(raw)?;
        if self.port(port).is_some() && self.carry(node, &p, port, now)? {
            return Ok(Event::Nothing);
        }
        let (event, reply) = node.receive(raw, port, now, rng, out)?;
        if let Some(reply) = reply {
            self.send(&reply, port, now);
        }
        if let Event::Heard(a, _) = &event {
            // The table may have had no room for the path. Then others must not be sent this way either.
            if node.paths.get(&a.address).is_some_and(|path| path.announced == a.time) {
                self.keep(a, &p, &node.least, port, now, rng);
            }
        }
        Ok(event)
    }

    /// Deals with packets for others. Returns false if it is for the node to look at.
    fn carry<const P: usize, const L: usize, const D: usize, const S: usize>(
        &mut self,
        node: &Node<P, L, D, S>,
        p: &Packet,
        port: u8,
        now: u64,
    ) -> Result<bool, Error> {
        let h = &p.header;
        match (h.kind, h.to) {
            (_, To::Link) => self.on_link(p, port, now),
            (Kind::Announce, _) => {
                // Somebody passes on what we sent: no need to send it again there.
                let time = Announce::read(p)?.time;
                let ours = self.kept.iter_mut().flatten().find(|k| k.address == h.address && k.time == time);
                if let Some(k) = ours.filter(|k| h.hops > k.hops) {
                    k.second &= !bit(port);
                }
                Ok(false)
            }
            (Kind::Data, To::Plain) if h.address == request_address() => self.on_request(node, p, port, now),
            (Kind::Proof, To::Single) => {
                let fits = |b: &&Back| b.hash == h.address && b.to == port && now.saturating_sub(b.at) < PROOF;
                let Some(b) = self.back.iter().flatten().find(fits).copied() else { return Ok(false) };
                if self.first_time(mark(&p.hash())) {
                    self.pass(p, None, b.from, Rank::Proof, now)?;
                }
                Ok(true)
            }
            (Kind::Data | Kind::LinkRequest, To::Single) if !node.is_local(&h.address) => {
                if h.via == Some(self.id) {
                    self.on_single(node, p, port, now)?;
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Queues a packet with one more hop on its counter.
    fn pass(&mut self, p: &Packet, via: Option<Address>, port: u8, rank: Rank, now: u64) -> Result<(), Error> {
        let hops = p.header.hops.saturating_add(1);
        if hops >= MAX_HOPS {
            return Err(Error::Malformed);
        }
        let packet = PacketBuf::with(&Header { hops, via, ..p.header }, &[p.data])?;
        self.queue(packet, port, rank, now)
    }

    fn on_single<const P: usize, const L: usize, const D: usize, const S: usize>(
        &mut self,
        node: &Node<P, L, D, S>,
        p: &Packet,
        port: u8,
        now: u64,
    ) -> Result<(), Error> {
        let path = node.paths.get(&p.header.address).ok_or(Error::Unexpected)?;
        let hash = p.hash();
        // Also ends the trip of a packet that runs in circles.
        if self.was_seen(mark(&hash)) {
            return Ok(());
        }
        let (to, via) = (path.interface, path.next());
        if p.header.kind == Kind::Data {
            self.pass(p, via, to, Rank::Data, now)?;
            let b = Back { hash: p.short_hash(), from: port, to, at: now };
            if let Some(i) = oldest(BACK, |i| self.back[i].map(|b| (b.from, b.at)), PROOF, now) {
                self.back[i] = Some(b);
            }
        } else {
            let (keys, sig) = p.data.split_first_chunk::<64>().ok_or(Error::Malformed)?;
            let half = |at: usize| core::array::from_fn(|i| keys[at + i]);
            if link_work(&p.header.address, &half(0), &half(32)) < path.link_cost {
                self.counts.refused += 1;
                return Err(Error::Stamp);
            }
            let carried = Carried {
                id: link::link_id(p)?,
                signing: path.public.signing_key(),
                asker: Side { port, hops: p.header.hops.saturating_add(1) },
                far: Side { port: to, hops: path.hops },
                open: false,
                closed: false,
                last: now,
                used: now,
            };
            let slot = self.links.iter().position(|l| l.is_none_or(|l| l.is_over(now)));
            let slot = slot.or_else(|| self.links.iter().position(|l| l.is_some_and(|l| l.closed)));
            let longest = self.links.iter().enumerate().filter_map(|(i, l)| Some((l.as_ref()?.used, i))).min();
            let idle = longest.filter(|(used, _)| now.saturating_sub(*used) >= IDLE).map(|(_, i)| i);
            let Some(slot) = slot.or(idle) else {
                self.counts.dropped += 1;
                return Err(Error::Full);
            };
            // Larger packets than ours, agreed on between two fast ends, would not get through here.
            let sig: &[u8] = match sig {
                [a, b, c] if u32::from_be_bytes([0, a & 0x1f, *b, *c]) > MTU as u32 => &signalling(MTU as u16),
                other => other,
            };
            let mut data = [0; 67];
            data[..64].copy_from_slice(keys);
            data.get_mut(64..64 + sig.len()).ok_or(Error::Malformed)?.copy_from_slice(sig);
            self.pass(&Packet { data: &data[..64 + sig.len()], ..*p }, via, to, Rank::Data, now)?;
            self.links[slot] = Some(carried);
        }
        self.see(mark(&hash));
        Ok(())
    }

    fn on_link(&mut self, p: &Packet, port: u8, now: u64) -> Result<bool, Error> {
        let Some(l) = self.links.iter_mut().flatten().find(|l| l.id == p.header.address) else { return Ok(false) };
        let from = Side { port, hops: p.header.hops.saturating_add(1) };
        if (p.header.kind, p.header.context) == (Kind::Proof, context::LINK_PROOF) && !l.open {
            if port != l.far.port || check_proof(&l.id, &l.signing, p.data).is_err() {
                self.counts.refused += 1;
                return Err(Error::Forged);
            }
            // The way may have changed further on since we learned the path.
            (l.open, l.far.hops) = (true, from.hops);
        }
        // On a shared channel the hops tell the direction, and tell an echo from the original.
        let (to, side) = match from {
            _ if !l.open => return Err(Error::Unexpected),
            f if f == l.asker => (l.far.port, 0),
            f if f == l.far => (l.asker.port, 1),
            _ => return Ok(true),
        };
        l.last = now;
        if p.header.context != context::KEEP_ALIVE {
            l.used = now;
        }
        l.closed |= p.header.context == context::CLOSE;
        // Repeats must pass, for they are repeated for a reason. What comes back from the other
        // side is an echo of what we passed on, on a channel where three nodes in a row hear each other.
        if l.asker.port == l.far.port {
            let m = mark(&p.hash()) & !1 | side;
            if self.was_seen(m ^ 1) {
                return Ok(true);
            }
            self.first_time(m);
        }
        // Announces do not go over links. One that says so would wait without end.
        self.pass(p, None, to, Rank::of(p).max(Rank::Data), now)?;
        Ok(true)
    }

    fn on_request<const P: usize, const L: usize, const D: usize, const S: usize>(
        &mut self,
        node: &Node<P, L, D, S>,
        p: &Packet,
        port: u8,
        now: u64,
    ) -> Result<bool, Error> {
        let least = node.least.get(usize::from(port)).ok_or(Error::Unexpected)?;
        let r = PathRequest::parse(p, least.path_request)?;
        if node.is_local(&r.wanted) {
            return Ok(false);
        }
        if !self.first_time(mark(&r.mark())) {
            return Ok(true);
        }
        let path = node.paths.get(&r.wanted).filter(|path| now.saturating_sub(path.heard) < OLD);
        if let Some(path) = path {
            // Whoever leads us there must not be sent back to us.
            if path.next() == Some(r.from) {
                return Ok(true);
            }
            if let Some(k) = self.kept.iter_mut().flatten().find(|k| k.address == r.wanted) {
                (k.answer, k.asked) = (k.answer | bit(port), now);
                return Ok(true);
            }
        }
        if !self.port(port).is_some_and(|c| c.search) {
            return Ok(true);
        }
        let old = self.wanted.iter_mut().flatten().find(|w| w.address == r.wanted);
        if let Some(w) = old.filter(|w| now.saturating_sub(w.at) < SEARCH) {
            // Asked already. The answer will go to both.
            w.ports |= bit(port);
            return Ok(true);
        }
        let new = Wanted { address: r.wanted, ports: bit(port), at: now };
        let first = |w: Wanted| (w.ports.trailing_zeros() as u8, w.at);
        if let Some(i) = oldest(self.wanted.len(), |i| self.wanted[i].map(first), SEARCH, now) {
            self.wanted[i] = Some(new);
        }
        let question = PathRequest { from: self.id, ..r }.build()?;
        for to in (0..INTERFACES as u8).filter(|&to| to != port) {
            if self.port(to).is_some() {
                // Room or not, the other interfaces get theirs.
                let _ = self.queue(question, to, Rank::Path, now);
            }
        }
        Ok(true)
    }

    /// A new announce: repeat it, and answer those who asked for it.
    fn keep(
        &mut self,
        a: &Announce,
        p: &Packet,
        least: &[Least; INTERFACES],
        port: u8,
        now: u64,
        rng: &mut impl Random,
    ) {
        let mut new = Kept {
            address: a.address,
            data: [0; MTU - HEADER_VIA],
            len: p.data.len() as u16,
            flag: p.header.flag,
            hops: a.hops,
            time: a.time,
            heard: now,
            first: 0,
            second: 0,
            answer: 0,
            asked: now,
            port,
            due: now + u64::from(u16::from_le_bytes(rng.bytes())) * JITTER / 65_536,
            again: 0,
            haste: 0,
            carried: None,
            early: 0,
        };
        let Some(room) = new.data.get_mut(..p.data.len()).filter(|_| a.hops < MAX_HOPS) else { return };
        room.copy_from_slice(p.data);
        for w in &mut self.wanted {
            if let Some(found) = w.filter(|w| w.address == a.address) {
                if now.saturating_sub(found.at) < SEARCH {
                    new.answer |= found.ports;
                }
                *w = None;
            }
        }
        self.expire(now);
        let rule = self.port(port).copied().unwrap_or_default();
        let at = self.kept.iter().position(|k| k.is_some_and(|k| k.address == a.address));
        let mut blocked = false;
        if let Some(k) = at.and_then(|i| self.kept[i].as_ref()) {
            if new.answer == 0 {
                new.asked = k.asked;
            }
            (new.first, new.answer) = (k.first, new.answer | k.answer);
            (new.carried, new.early) = (k.carried, k.early);
            if k.first != 0 {
                // Keeps its turn, or who announces all the time would never be heard. But it falls back in rank.
                (new.due, new.haste) = (k.due, k.haste.saturating_add(1));
            }
            if !a.response {
                let soon = |t: u64| now.saturating_sub(t) < rule.every;
                new.early = if soon(k.heard) { k.early.saturating_add(1) } else { 0 };
                blocked = new.early > rule.grace && k.carried.is_some_and(soon);
            }
        }
        // An answer is for those who asked, not for everybody.
        if !a.response && !blocked {
            new.carried = Some(now);
            let work = a.work();
            for (i, (c, least)) in self.ports.iter().zip(least).enumerate() {
                if c.is_some_and(|c| c.announces) && work >= least.announce {
                    new.first |= bit(i as u8);
                }
            }
        }
        self.place(new, at);
    }

    fn place(&mut self, new: Kept, at: Option<usize>) {
        let slot = at.or_else(|| self.kept.iter().position(Option::is_none)).or_else(|| {
            // The new one counts as here already, and may be the one to go.
            let shares = shares(self.kept.iter().flatten().chain([&new]).map(|k| k.port));
            let share = |port: u8| shares[usize::from(port) % INTERFACES];
            let slots = self.kept.iter().enumerate().filter_map(|(i, k)| Some((k.as_ref()?, i)));
            let (value, i) = slots.map(|(k, i)| (k.value(share(k.port)), i)).max()?;
            (value > new.value(share(new.port))).then_some(i)
        });
        match slot {
            Some(i) => self.kept[i] = Some(new),
            None => self.counts.dropped += 1,
        }
    }

    /// Queues a packet of our own, or an answer of the node.
    pub fn send(&mut self, packet: &PacketBuf, port: u8, now: u64) {
        let _ = self.queue(*packet, port, Rank::of(&packet.packet()), now);
    }

    fn queue(&mut self, packet: PacketBuf, port: u8, rank: Rank, now: u64) -> Result<(), Error> {
        if self.port(port).is_none() {
            return Err(Error::Unexpected);
        }
        self.expire(now);
        if self.queue.iter().flatten().any(|w| w.port == port && w.packet.as_bytes() == packet.as_bytes()) {
            return Ok(());
        }
        self.number = self.number.wrapping_add(1);
        let new = Waiting { packet, port, rank, at: now, number: self.number };
        if let Some(free) = self.queue.iter_mut().find(|w| w.is_none()) {
            *free = Some(new);
            return Ok(());
        }
        self.counts.dropped += 1;
        // The new one counts as waiting already, and may be the one to go.
        let count = |port: u8| self.queue.iter().flatten().chain([&new]).filter(|w| w.port == port).count();
        let age = |w: &Waiting| self.number.wrapping_sub(w.number);
        let key = |w: &Waiting| (count(w.port), w.port, Reverse(w.rank), Reverse(age(w)));
        let slots = self.queue.iter().enumerate().filter_map(|(i, w)| Some(i).zip(w.as_ref()));
        let victim = slots.max_by_key(|(_, w)| key(w)).filter(|(_, w)| key(w) > key(&new)).map(|(i, _)| i);
        let i = victim.ok_or(Error::Full)?;
        self.queue[i] = Some(new);
        Ok(())
    }

    fn expire(&mut self, now: u64) {
        for w in &mut self.queue {
            // Our own announces wait for their share of the airtime, however long that takes.
            if w.is_some_and(|w| w.rank > Rank::Announce && now.saturating_sub(w.at) > WAIT) {
                *w = None;
                self.counts.late += 1;
            }
        }
        for k in self.kept.iter_mut().flatten() {
            if now.saturating_sub(k.heard) > STALE {
                (k.first, k.second) = (0, 0);
            }
            if now.saturating_sub(k.asked) > WAIT {
                k.answer = 0;
            }
        }
    }

    /// The next packet to send on an interface, of this rank or higher. Call it
    /// when the interface is free, and pass `Rank::Path` as the least when the
    /// airtime for announces is used up.
    pub fn next(&mut self, port: u8, least: Rank, now: u64) -> Option<(PacketBuf, Rank)> {
        self.expire(now);
        let mine = |w: &Waiting| w.port == port && w.rank >= least;
        let slots = self.queue.iter().enumerate().filter_map(|(i, w)| Some(i).zip(w.filter(mine)));
        // Highest rank, then first come first served.
        let first = slots.max_by_key(|(_, w)| (w.rank, self.number.wrapping_sub(w.number))).map(|(i, w)| (i, w.rank));
        if let Some((i, rank)) = first.filter(|(_, r)| *r > Rank::Path) {
            return self.take(i).map(|p| (p, rank));
        }
        let b = bit(port);
        if least <= Rank::Path {
            if let Some(k) = self.kept.iter_mut().flatten().filter(|k| k.answer & b != 0).min_by_key(|k| k.heard) {
                k.answer &= !b;
                self.counts.sent += 1;
                return Some((k.packet(&self.id, context::PATH_RESPONSE), Rank::Path));
            }
            if let Some((i, rank)) = first {
                return self.take(i).map(|p| (p, rank));
            }
        }
        if least > Rank::Announce {
            return None;
        }
        let ready = |k: &&mut Kept| k.ready_at(b).is_some_and(|t| now >= t);
        let k = self.kept.iter_mut().flatten().filter(ready).min_by_key(|k| k.order(b))?;
        if k.first & b != 0 {
            k.first &= !b;
            k.second |= b;
            k.again = now + AGAIN;
        } else {
            k.second &= !b;
        }
        self.counts.sent += 1;
        Some((k.packet(&self.id, context::NONE), Rank::Announce))
    }

    fn take(&mut self, i: usize) -> Option<PacketBuf> {
        self.counts.sent += 1;
        self.queue[i].take().map(|w| w.packet)
    }

    /// When [`Self::next`] will have something for this interface, so that the
    /// caller can sleep until then or until a packet arrives. It may be in the past.
    pub fn ready_at(&self, port: u8, least: Rank) -> Option<u64> {
        let b = bit(port);
        let queued = self.queue.iter().flatten().filter(|w| w.port == port && w.rank >= least).map(|w| w.at);
        let kept = self.kept.iter().flatten().filter_map(|k| {
            if k.answer & b != 0 && least <= Rank::Path {
                return Some(k.heard);
            }
            k.ready_at(b).filter(|_| least == Rank::Announce)
        });
        queued.chain(kept).min()
    }
}

impl Carried {
    fn is_over(&self, now: u64) -> bool {
        // The packets of the opening may have to wait here themselves.
        let limit = if self.open { SILENCE_MAX } else { opening(self.far.hops) + WAIT + 10_000 };
        now.saturating_sub(self.last) > limit
    }
}

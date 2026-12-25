//! An end device: takes in packets from all interfaces, keeps paths and links,
//! and tells the application what happened. It does not carry traffic for others;
//! see [`crate::relay`] for that.

use crate::announce::Announce;
use crate::identity::{Identity, Ratchet, Receipt};
use crate::link::{self, Due, Link};
use crate::packet::{Header, Kind, NameHash, Packet, PacketBuf, To, address};
use crate::path::{Learned, Path, PathRequest, PathTable, request_address};
use crate::stamp::{LinkKeys, Work};
use crate::{Address, Error, MTU, Random};

/// Ratchet keys to try on incoming packets; each wrong one costs a key agreement.
///
/// Others may use a ratchet for 30 days after they heard it, also for messages
/// that wait at a propagation node. A device that is often away should therefore
/// make a new one only every four days, so that these reach back as far, or announce none.
const RATCHETS: usize = 8;

/// One of our own destinations.
#[derive(Clone, Copy, Debug)]
pub struct Local {
    pub name: NameHash,
    pub address: Address,
    /// Work a link to it must show, or `None` to take no links. Must match its announces.
    pub links: Option<Work>,
}

/// Interfaces are numbered from 0 to 7.
pub const INTERFACES: usize = 8;

/// Least work to accept on one interface. On a small network of one's own these
/// can be far lower than the defaults, if all its members agree: the manual
/// gives 11.2 and 5.0 as an example for a local radio.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Least {
    pub announce: Work,
    pub path_request: Work,
}

impl Default for Least {
    fn default() -> Self {
        Self { announce: Work::ANNOUNCE_LEAST, path_request: Work::PATH_REQUEST }
    }
}

/// What a packet meant for the application.
#[derive(Debug)]
pub enum Event<'a> {
    /// Nothing to do: not for us, seen before, or handled already.
    Nothing,
    /// Somebody is reachable.
    Heard(Announce<'a>, Learned),
    /// Somebody looks for our destination with this number: send an announce
    /// built with `response` set, on the interface the question came from.
    Wanted(usize),
    /// A packet to our destination with this number. Confirm it with
    /// [`crate::identity::prove`].
    Data { destination: usize, data: &'a [u8], hash: [u8; 32] },
    /// A packet to a group, or to everybody in reach. The address says which: open a
    /// group's with [`crate::identity::Group::open`], a plain one is readable as it is.
    Shared(Packet<'a>),
    /// A confirmation: compare with the kept [`Receipt`]s.
    Proof(Packet<'a>),
    /// Somebody opens a link to us. It is ready after [`link::Event::Opened`].
    Asked { link: usize },
    /// Something on a link. Confirm data and channel packets with [`Link::prove`].
    Link { link: usize, event: link::Event<'a>, packet: Packet<'a> },
}

/// `PATHS` known destinations of 168 bytes, `LINKS` links of about 690,
/// `DESTS` own destinations of 32, and the marks of the last `SEEN` packets, 8 bytes each.
pub struct Node<const PATHS: usize, const LINKS: usize, const DESTS: usize, const SEEN: usize> {
    identity: Identity,
    /// Newest first. Empty unless ratchets are announced. Others may use one for 30
    /// days after they heard it, so change it only every four days, or messages
    /// that waited at a propagation node cannot be read.
    pub ratchets: [Option<Ratchet>; RATCHETS],
    pub paths: PathTable<PATHS>,
    links: [Option<Link>; LINKS],
    locals: [Option<Local>; DESTS],
    seen: [u64; SEEN],
    seen_next: usize,
    requests: Address,
    /// For each interface.
    pub least: [Least; INTERFACES],
}

impl<const PATHS: usize, const LINKS: usize, const DESTS: usize, const SEEN: usize> Node<PATHS, LINKS, DESTS, SEEN> {
    pub fn new(identity: Identity) -> Self {
        Self {
            identity,
            ratchets: [const { None }; RATCHETS],
            paths: PathTable::new(),
            links: [const { None }; LINKS],
            locals: [None; DESTS],
            seen: [0; SEEN],
            seen_next: 0,
            requests: request_address(),
            least: [Least::default(); INTERFACES],
        }
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    /// Adds a destination of ours and returns its number.
    pub fn serve(&mut self, name: NameHash, links: Option<Work>) -> Result<usize, Error> {
        let i = self.locals.iter().position(Option::is_none).ok_or(Error::Full)?;
        self.locals[i] = Some(Local { name, address: address(&name, &self.identity.hash()), links });
        Ok(i)
    }

    /// Whether an address is one of our destinations.
    pub fn is_local(&self, address: &Address) -> bool {
        self.locals.iter().flatten().any(|l| l.address == *address)
    }

    pub fn local(&self, i: usize) -> Option<&Local> {
        self.locals.get(i)?.as_ref()
    }

    pub fn link(&mut self, i: usize) -> Option<&mut Link> {
        self.links.get_mut(i)?.as_mut()
    }

    /// Whether this packet is new. Remembers it.
    fn first_time(&mut self, hash: &[u8; 32]) -> bool {
        let mark = u64::from_le_bytes(core::array::from_fn(|i| hash[i]));
        if self.seen.contains(&mark) {
            return false;
        }
        if let Some(s) = self.seen.get_mut(self.seen_next) {
            *s = mark;
            self.seen_next = (self.seen_next + 1) % SEEN;
        }
        true
    }

    /// Encrypts one packet to a known destination.
    pub fn send_to(&self, to: &Address, parts: &[&[u8]], rng: &mut impl Random) -> Result<(PacketBuf, Receipt), Error> {
        let path: &Path = self.paths.get(to).ok_or(Error::Unexpected)?;
        let mut header = Header::new(Kind::Data, To::Single, *to, 0);
        header.via = path.next();
        let mut p = PacketBuf::new(&header);
        p.append(|room| path.public.seal(path.ratchet.as_ref(), rng, parts, room))?;
        Ok((p, Receipt::new(&p, &path.public)))
    }

    /// Opens a link to a known destination. Returns its number and the request to send.
    pub fn open_link(&mut self, to: &Address, keys: LinkKeys, now: u64) -> Result<(usize, PacketBuf), Error> {
        let path = self.paths.get(to).ok_or(Error::Unexpected)?;
        let (link, packet) = Link::ask(path, keys, now)?;
        Ok((self.keep(link)?, packet))
    }

    fn free(&self) -> Option<usize> {
        self.links.iter().position(|l| l.as_ref().is_none_or(|l| l.state() == link::State::Closed))
    }

    fn keep(&mut self, link: Link) -> Result<usize, Error> {
        let i = self.free().ok_or(Error::Full)?;
        self.links[i] = Some(link);
        Ok(i)
    }

    /// Takes in one packet. Returns what it means and, for the protocol's own
    /// exchanges, a packet to send back on the same interface.
    ///
    /// `out` holds decrypted content. An error means that the packet was no
    /// good; nothing has changed then and there is nothing to do.
    pub fn receive<'a>(
        &mut self,
        raw: &'a [u8],
        interface: u8,
        now: u64,
        rng: &mut impl Random,
        out: &'a mut [u8; MTU],
    ) -> Result<(Event<'a>, Option<PacketBuf>), Error> {
        let p = Packet::parse(raw)?;
        let h = &p.header;
        let least = self.least.get(usize::from(interface)).ok_or(Error::Unexpected)?;
        if h.to == To::Link {
            return self.on_link(p, now, rng, out);
        }
        let ours = |l: &Option<Local>| l.is_some_and(|l| l.address == h.address);
        let destination = self.locals.iter().position(ours);
        match (h.kind, h.to) {
            (Kind::Announce, _) => {
                // Our own, repeated by a neighbour.
                if destination.is_some() {
                    return Ok((Event::Nothing, None));
                }
                // The cheap checks first: most of what a busy network sends is old.
                let a = Announce::read(&p)?;
                if !self.paths.is_news(&a.address, a.time) {
                    return Ok((Event::Nothing, None));
                }
                if a.work() < least.announce {
                    return Err(Error::Stamp);
                }
                a.check(&p)?;
                let learned = self.paths.learn(&a, interface, now);
                Ok((Event::Heard(a, learned), None))
            }
            (Kind::Proof, _) => Ok((Event::Proof(p), None)),
            (Kind::Data, To::Plain) if h.address == self.requests => {
                let r = PathRequest::parse(&p, least.path_request)?;
                let wanted = self.locals.iter().position(|l| l.is_some_and(|l| l.address == r.wanted));
                match wanted {
                    Some(i) if self.first_time(&r.mark()) => Ok((Event::Wanted(i), None)),
                    _ => Ok((Event::Nothing, None)),
                }
            }
            // Neither kind is carried on by transport nodes.
            (Kind::Data, To::Group | To::Plain) if h.hops == 0 => {
                Ok((if self.first_time(&p.hash()) { Event::Shared(p) } else { Event::Nothing }, None))
            }
            (Kind::Data, To::Single) => {
                let Some(destination) = destination else { return Ok((Event::Nothing, None)) };
                let hash = p.hash();
                if !self.first_time(&hash) {
                    return Ok((Event::Nothing, None));
                }
                let data = self.identity.open(self.ratchets.iter().flatten(), p.data, out)?;
                Ok((Event::Data { destination, data, hash }, None))
            }
            (Kind::LinkRequest, To::Single) => {
                let least = destination.and_then(|i| self.locals[i]?.links);
                let Some(least) = least else { return Ok((Event::Nothing, None)) };
                // Before the costly part, so that a full table costs little.
                self.free().ok_or(Error::Full)?;
                let id = link::link_id(&p)?;
                if self.links.iter().flatten().any(|l| l.id() == id) {
                    return Ok((Event::Nothing, None));
                }
                let (link, proof) = Link::answer(&p, &self.identity, least, interface, now, rng)?;
                Ok((Event::Asked { link: self.keep(link)? }, Some(proof)))
            }
            _ => Ok((Event::Nothing, None)),
        }
    }

    fn on_link<'a>(
        &mut self,
        packet: Packet<'a>,
        now: u64,
        rng: &mut impl Random,
        out: &'a mut [u8; MTU],
    ) -> Result<(Event<'a>, Option<PacketBuf>), Error> {
        let id = packet.header.address;
        let found =
            self.links.iter_mut().enumerate().find_map(|(i, l)| Some(i).zip(l.as_mut().filter(|l| l.id() == id)));
        let Some((link, l)) = found else { return Ok((Event::Nothing, None)) };
        let event = l.receive(&packet, now, out)?;
        let reply = match event {
            link::Event::Opened if l.asked() => Some(l.greeting(rng)?),
            link::Event::Alive => Some(l.alive_answer()?),
            link::Event::ProofLost => Some(l.resource_proof()?),
            _ => None,
        };
        Ok((Event::Link { link, event, packet }, reply))
    }

    /// What time brings for the links: signs of life to send, and dead links.
    /// Call about once a second, repeatedly until it returns nothing.
    pub fn due(&mut self, now: u64) -> Option<(usize, Due, Option<PacketBuf>)> {
        for (i, l) in self.links.iter_mut().enumerate() {
            let Some(l) = l else { continue };
            match l.due(now) {
                Due::Nothing => {}
                Due::KeepAlive => return Some((i, Due::KeepAlive, l.keep_alive().ok())),
                Due::Dead => return Some((i, Due::Dead, None)),
            }
        }
        None
    }
}

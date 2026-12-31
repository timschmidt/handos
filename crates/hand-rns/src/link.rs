//! An encrypted channel to one destination, over any number of hops.

use crate::crypto::{TokenKey, derive, open, seal, short};
use crate::identity::{Identity, Public, Signing, agree, verify};
use crate::msgpack::{Reader, Writer};
use crate::packet::{HEADER, Header, Kind, Packet, PacketBuf, To, context};
use crate::path::Path;
use crate::stamp::{LinkKeys, Work, link_work};
use crate::{Address, Error, MTU, Random};
use core::cell::Cell;
use x25519_dalek::StaticSecret;

/// Most bytes in one packet on a link with the usual [`MTU`].
pub const MAX_DATA: usize = 431;
/// AES-256-CBC, the only mode in use, in the top three bits.
const MODE: u8 = 0x20;

const KEEP_ALIVE_MIN: u64 = 5_000;
const KEEP_ALIVE_MAX: u64 = 360_000;
/// Packets of ours to recognise when a transport node on the same radio channel
/// repeats them. Both sides use the same key, so an echo looks like the other
/// side's words. More than anybody sends before the echo comes.
const OWN: usize = 24;
/// Time to open a link, for each hop.
const OPEN_PER_HOP: u64 = 6_000;
/// Longest round trip we believe in. The other side tells it, or the number of hops,
/// and with that how long a silent link keeps its place. LoRa at its slowest (SF12,
/// 125 kHz, 4/8) needs 13.1 s of airtime for the question and the answer over one hop, so
/// this is enough for four such hops. Signs of life are as rare as they get from 1.8 s on.
pub const ROUND_TRIP_MAX: u32 = 60_000;
/// Silence after which any link is dead, however slow: 16 minutes.
pub(crate) const SILENCE_MAX: u64 = silence(KEEP_ALIVE_MAX, ROUND_TRIP_MAX);
/// A link may give way to a new one after this time without anything but signs of
/// life. Twelve parts of a resource, asked for at once, take 3.6 minutes on the slowest LoRa.
pub const IDLE: u64 = 300_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// We asked and wait for the destination's proof.
    Asking,
    /// We answered and wait for the first packet of the other side.
    Answered,
    Open,
    Closed,
}

/// What a packet on a link meant.
#[derive(Debug, PartialEq, Eq)]
pub enum Event<'a> {
    /// The link is open. The side that asked now sends [`Link::greeting`].
    Opened,
    /// Decrypted content; the context says of what kind. Answer data and
    /// channel packets with [`Link::prove`].
    Content {
        context: u8,
        data: &'a [u8],
    },
    /// A piece of a resource, still encrypted as part of the whole.
    Part(&'a [u8]),
    /// The other side confirms our packet with this hash.
    Proof([u8; 32]),
    /// The other side has all of our resource: its hash and the proof.
    ResourceProof(&'a [u8]),
    /// The other side told who it is.
    Identified,
    /// Send [`Link::alive_answer`].
    Alive,
    /// Our proof for a resource was lost: send [`Link::resource_proof`].
    ProofLost,
    /// Nothing to do.
    Nothing,
    Closed,
}

/// What time has brought.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Due {
    Nothing,
    /// Send [`Link::keep_alive`].
    KeepAlive,
    /// No sign of life: the link is closed now.
    Dead,
}

pub struct Link {
    id: Address,
    /// Destination the link leads to: theirs if we asked, else ours.
    pub destination: Address,
    state: State,
    asked: bool,
    key: TokenKey,
    secret: Option<StaticSecret>,
    signing: Signing,
    /// Checks the other side's proofs.
    their_signing: [u8; 32],
    /// The other side, once it has told.
    peer: Option<Public>,
    mtu: u16,
    pub interface: u8,
    hops: u8,
    /// Round-trip time in ms.
    rtt: u32,
    since: u64,
    last_in: u64,
    last_out: u64,
    /// When something other than a sign of life came last.
    used: u64,
    /// Never gives way to a new link: set it for a contact, once it is identified.
    /// Links that we opened never do.
    pub keep: bool,
    /// The last resource received, by hash and proof.
    received: Option<[u8; 64]>,
    /// Marks of the packets sent last, and how many there were.
    own: Cell<([u32; OWN], usize)>,
}

const fn silence(interval: u64, rtt: u32) -> u64 {
    2 * interval + 4 * rtt as u64 + 5_000
}

/// How long opening a link over this many hops may take.
pub(crate) fn opening(hops: u8) -> u64 {
    (OPEN_PER_HOP * u64::from(hops.max(1))).min(ROUND_TRIP_MAX.into()) + 5_000
}

impl Drop for Link {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.key);
    }
}

pub(crate) fn signalling(mtu: u16) -> [u8; 3] {
    [MODE, (mtu >> 8) as u8, mtu as u8]
}

/// Largest packet the other side can take, from the three bytes it sent.
fn read_signalling(s: &[u8]) -> Result<u16, Error> {
    match s {
        [] => Ok(MTU as u16),
        [a, b, c] if a & 0xe0 == MODE => {
            let m = u32::from(a & 0x1f) << 16 | u32::from(*b) << 8 | u32::from(*c);
            // Smaller than the standard would break the fixed packets of the protocol.
            if m < MTU as u32 { Err(Error::Unsupported) } else { Ok(MTU as u16) }
        }
        [_, _, _] => Err(Error::Unsupported),
        _ => Err(Error::Malformed),
    }
}

impl Link {
    /// Asks a known destination for a link. The keys come from a
    /// [`crate::stamp::LinkSearch`] for its address and link cost.
    pub fn ask(path: &Path, keys: LinkKeys, now: u64) -> Result<(Self, PacketBuf), Error> {
        let mut header = Header::new(Kind::LinkRequest, To::Single, path.address, 0);
        header.via = path.next();
        let signing_public = keys.signing.public();
        let parts: [&[u8]; 3] = [&keys.exchange_public, &signing_public, &signalling(MTU as u16)];
        let packet = PacketBuf::with(&header, &parts)?;
        let link = Self {
            id: link_id(&packet.packet())?,
            destination: path.address,
            state: State::Asking,
            asked: true,
            key: [0; 64],
            secret: Some(keys.exchange),
            signing: keys.signing,
            their_signing: path.public.signing_key(),
            peer: Some(path.public),
            mtu: MTU as u16,
            interface: path.interface,
            hops: path.hops,
            rtt: 0,
            since: now,
            last_in: now,
            last_out: now,
            used: now,
            keep: false,
            received: None,
            own: Cell::new(([0; OWN], 0)),
        };
        Ok((link, packet))
    }

    /// Accepts a request for one of our destinations and returns the proof to send.
    pub fn answer(
        request: &Packet,
        identity: &Identity,
        least: Work,
        interface: u8,
        now: u64,
        rng: &mut impl Random,
    ) -> Result<(Self, PacketBuf), Error> {
        if request.header.kind != Kind::LinkRequest {
            return Err(Error::Unexpected);
        }
        let (keys, sig) = request.data.split_first_chunk::<64>().ok_or(Error::Malformed)?;
        let mtu = read_signalling(sig)?;
        let their_exchange = core::array::from_fn(|i| keys[i]);
        let their_signing = core::array::from_fn(|i| keys[32 + i]);
        if link_work(&request.header.address, &their_exchange, &their_signing) < least {
            return Err(Error::Stamp);
        }
        let id = link_id(request)?;
        let secret = StaticSecret::from(rng.bytes::<32>());
        let public = x25519_dalek::PublicKey::from(&secret).to_bytes();
        let key = derive(&agree(&secret, &their_exchange)?, &id);

        let sig = signalling(mtu);
        let proof = identity.sign(&proof_text(&id, &public, &identity.public().signing_key(), &sig).0);
        let header = Header::new(Kind::Proof, To::Link, id, context::LINK_PROOF);
        let packet = PacketBuf::with(&header, &[&proof, &public, &sig])?;
        let link = Self {
            id,
            destination: request.header.address,
            state: State::Answered,
            asked: false,
            key,
            secret: None,
            signing: identity.signing(),
            their_signing,
            peer: None,
            mtu,
            interface,
            hops: request.header.hops.saturating_add(1),
            rtt: 0,
            since: now,
            last_in: now,
            last_out: now,
            used: now,
            keep: false,
            received: None,
            own: Cell::new(([0; OWN], 0)),
        };
        Ok((link, packet))
    }

    pub fn id(&self) -> Address {
        self.id
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// Whether this side opened the link.
    pub fn asked(&self) -> bool {
        self.asked
    }

    /// Round-trip time in ms.
    pub fn round_trip(&self) -> u32 {
        self.rtt
    }

    pub fn hops(&self) -> u8 {
        self.hops
    }

    /// Who is at the other end. The side that was asked knows only after [`Event::Identified`].
    pub fn peer(&self) -> Option<&Public> {
        self.peer.as_ref()
    }

    /// Most plain bytes in one packet.
    pub fn max_data(&self) -> usize {
        (self.mtu as usize - HEADER - 1 - crate::crypto::TOKEN_OVERHEAD) / 16 * 16 - 1
    }

    /// Size of a resource part.
    pub fn part_size(&self) -> usize {
        self.mtu as usize - 36
    }

    pub(crate) fn key(&self) -> &TokenKey {
        &self.key
    }

    fn header(&self, kind: Kind, context: u8) -> Header {
        Header::new(kind, To::Link, self.id, context)
    }

    pub(crate) fn plain(&self, kind: Kind, context: u8, parts: &[&[u8]]) -> Result<PacketBuf, Error> {
        let p = self.theirs(kind, context, parts)?;
        // An echo of a resource part does no harm: whoever sends a resource does not wait for its parts.
        if context != context::RESOURCE_PART {
            self.remember(&p);
        }
        Ok(p)
    }

    /// A packet we expect from the other side. Not remembered as ours, or it would be taken for an echo.
    pub(crate) fn theirs(&self, kind: Kind, context: u8, parts: &[&[u8]]) -> Result<PacketBuf, Error> {
        PacketBuf::with(&self.header(kind, context), parts)
    }

    fn remember(&self, p: &PacketBuf) {
        let (mut marks, n) = self.own.get();
        marks[n % OWN] = mark(&p.hash());
        self.own.set((marks, n + 1));
    }

    fn is_own(&self, p: &Packet) -> bool {
        let (marks, n) = self.own.get();
        marks[..n.min(OWN)].contains(&mark(&p.hash()))
    }

    /// An encrypted packet for the other side.
    pub fn seal(&self, context: u8, parts: &[&[u8]], rng: &mut impl Random) -> Result<PacketBuf, Error> {
        if !matches!(self.state, State::Open) {
            return Err(Error::Unexpected);
        }
        self.seal_any(context, parts, rng)
    }

    fn seal_any(&self, context: u8, parts: &[&[u8]], rng: &mut impl Random) -> Result<PacketBuf, Error> {
        let mut p = PacketBuf::new(&self.header(Kind::Data, context));
        p.append(|room| seal(&self.key, rng, parts, room))?;
        self.remember(&p);
        Ok(p)
    }

    /// First packet of the side that asked: the round-trip time. Without it the
    /// other side does not consider the link open.
    pub fn greeting(&self, rng: &mut impl Random) -> Result<PacketBuf, Error> {
        let mut b = [0; 9];
        Writer::new(&mut b).float(f64::from(self.rtt) / 1000.0).finish()?;
        self.seal(context::ROUND_TRIP, &[&b], rng)
    }

    /// Tells the other side who we are. Only the side that asked may.
    pub fn identify(&self, identity: &Identity, rng: &mut impl Random) -> Result<PacketBuf, Error> {
        if !self.asked {
            return Err(Error::Unexpected);
        }
        let public = &identity.public().0;
        let mut text = [0; 80];
        text[..16].copy_from_slice(&self.id);
        text[16..].copy_from_slice(public);
        self.seal(context::IDENTIFY, &[public, &identity.sign(&text)], rng)
    }

    /// Confirms a packet of the other side.
    pub fn prove(&self, p: &Packet) -> Result<PacketBuf, Error> {
        let hash = p.hash();
        self.plain(Kind::Proof, context::NONE, &[&hash, &self.signing.sign(&hash)])
    }

    pub(crate) fn completed(&mut self, hash: &[u8; 32], proof: &[u8; 32]) {
        self.received = Some(core::array::from_fn(|i| if i < 32 { hash[i] } else { proof[i - 32] }));
    }

    /// Confirms the last resource that arrived complete.
    pub fn resource_proof(&self) -> Result<PacketBuf, Error> {
        let both = self.received.as_ref().ok_or(Error::Unexpected)?;
        self.plain(Kind::Proof, context::RESOURCE_PROOF, &[both])
    }

    /// Whoever got the last resource has not kept it yet: no question brings its proof
    /// before [`Self::confirm`].
    pub fn withhold(&mut self) {
        self.received = None;
    }

    /// Now it is kept. `proof` came from [`crate::resource::Incoming::finish`].
    pub fn confirm(&mut self, proof: &Packet) {
        self.received = proof.data.try_into().ok().filter(|_| proof.header.address == self.id);
    }

    pub fn keep_alive(&self) -> Result<PacketBuf, Error> {
        self.plain(Kind::Data, context::KEEP_ALIVE, &[&[0xff]])
    }

    pub fn alive_answer(&self) -> Result<PacketBuf, Error> {
        self.plain(Kind::Data, context::KEEP_ALIVE, &[&[0xfe]])
    }

    /// Closes the link. The packet tells the other side; it is not confirmed.
    pub fn close(&mut self, rng: &mut impl Random) -> Result<PacketBuf, Error> {
        let packet = self.seal_any(context::CLOSE, &[&self.id], rng);
        self.state = State::Closed;
        packet
    }

    /// When it was used last, if it may give way to a new link.
    pub(crate) fn gives_way(&self) -> Option<u64> {
        (!self.asked && !self.keep).then_some(self.used)
    }

    /// The caller tells when it sent something, so that a busy link needs no signs of life.
    pub fn sent(&mut self, now: u64) {
        self.last_out = now;
    }

    /// Takes in a packet addressed to this link. `out` holds the decrypted
    /// content and needs [`MTU`] bytes.
    pub fn receive<'a>(&mut self, p: &Packet<'a>, now: u64, out: &'a mut [u8]) -> Result<Event<'a>, Error> {
        let event = self.take(p, now, out)?;
        if !(matches!(event, Event::Nothing | Event::Alive)) {
            self.used = now;
        }
        Ok(event)
    }

    fn take<'a>(&mut self, p: &Packet<'a>, now: u64, out: &'a mut [u8]) -> Result<Event<'a>, Error> {
        let h = &p.header;
        if h.to != To::Link || h.address != self.id || self.state == State::Closed {
            return Err(Error::Unexpected);
        }
        if self.is_own(p) {
            return Ok(Event::Nothing);
        }
        match (h.kind, h.context) {
            (Kind::Proof, context::LINK_PROOF) => {
                self.finish(p, now)?;
                self.last_in = now;
                return Ok(Event::Opened);
            }
            // Anything else needs the key.
            _ if self.state == State::Asking => return Err(Error::Unexpected),
            (Kind::Proof, context::RESOURCE_PROOF) => {
                self.last_in = now;
                return Ok(Event::ResourceProof(p.data));
            }
            (Kind::Proof, _) => {
                let (hash, signature) = p.data.split_first_chunk::<32>().ok_or(Error::Malformed)?;
                verify(&self.their_signing, hash, signature)?;
                self.last_in = now;
                return Ok(Event::Proof(*hash));
            }
            (Kind::Data, context::KEEP_ALIVE) => {
                self.last_in = now;
                return Ok(if !self.asked && p.data == [0xff] { Event::Alive } else { Event::Nothing });
            }
            (Kind::Data, context::REPEAT) => {
                self.last_in = now;
                let ours = self.resource_proof().is_ok_and(|r| r.hash() == *p.data);
                return Ok(if ours { Event::ProofLost } else { Event::Nothing });
            }
            // Not yet proven genuine, but neither is a keep-alive. During a long
            // transfer there may be nothing else.
            (Kind::Data, context::RESOURCE_PART) => {
                self.last_in = now;
                return Ok(Event::Part(p.data));
            }
            (Kind::Data, _) => {}
            _ => return Err(Error::Unexpected),
        }
        let data = &*open(&self.key, p.data, out)?;
        self.last_in = now;
        match h.context {
            context::ROUND_TRIP if !self.asked => {
                let seconds = Reader(data).next()?.number().ok_or(Error::Malformed)?;
                // Theirs or ours, whichever is longer, within reason. The cast saturates; NaN gives 0.
                let ours = now.saturating_sub(self.since).min(ROUND_TRIP_MAX.into()) as u32;
                if self.state == State::Open {
                    return Ok(Event::Nothing);
                }
                self.rtt = ours.max((seconds * 1000.0) as u32).min(ROUND_TRIP_MAX);
                self.state = State::Open;
                Ok(Event::Opened)
            }
            context::CLOSE if data == self.id => {
                self.state = State::Closed;
                Ok(Event::Closed)
            }
            context::IDENTIFY if !self.asked => {
                let (public, signature) = data.split_first_chunk::<64>().ok_or(Error::Malformed)?;
                let mut text = [0; 80];
                text[..16].copy_from_slice(&self.id);
                text[16..].copy_from_slice(public);
                let public = Public(*public);
                public.verify(&text, signature)?;
                self.peer = Some(public);
                Ok(Event::Identified)
            }
            context::ROUND_TRIP | context::CLOSE | context::IDENTIFY => Err(Error::Unexpected),
            context => Ok(Event::Content { context, data }),
        }
    }

    /// The destination's proof has come: check it and derive the key.
    fn finish(&mut self, p: &Packet, now: u64) -> Result<(), Error> {
        let secret = self.secret.as_ref().ok_or(Error::Unexpected)?;
        let (public, sig) = check_proof(&self.id, &self.their_signing, p.data)?;
        let mtu = read_signalling(sig)?;
        self.key = derive(&agree(secret, public)?, &self.id);
        self.secret = None;
        self.mtu = mtu;
        self.hops = p.header.hops.saturating_add(1);
        self.rtt = now.saturating_sub(self.since).clamp(1, ROUND_TRIP_MAX.into()) as u32;
        self.state = State::Open;
        Ok(())
    }

    /// Time between signs of life: longer on slow links.
    pub fn keep_alive_interval(&self) -> u64 {
        (u64::from(self.rtt) * 1440 / 7).clamp(KEEP_ALIVE_MIN, KEEP_ALIVE_MAX)
    }

    /// Call about once a second.
    pub fn due(&mut self, now: u64) -> Due {
        let quiet = now.saturating_sub(self.last_in);
        let interval = self.keep_alive_interval();
        let limit = match self.state {
            State::Closed => return Due::Nothing,
            State::Asking | State::Answered => opening(self.hops),
            State::Open => silence(interval, self.rtt),
        };
        if quiet >= limit {
            self.state = State::Closed;
            return Due::Dead;
        }
        let alive = self.state == State::Open && self.asked;
        // The other side answers only when its own interval is over, which may be longer
        // than ours. So ask again soon: this also leaves room for losses before the end.
        if alive && quiet >= interval && now.saturating_sub(self.last_out) >= interval / 4 {
            self.last_out = now;
            return Due::KeepAlive;
        }
        Due::Nothing
    }
}

fn mark(hash: &[u8; 32]) -> u32 {
    u32::from_le_bytes([hash[0], hash[1], hash[2], hash[3]])
}

/// Id of the link a request asks for: the packet's hash without the signalling.
pub fn link_id(request: &Packet) -> Result<Address, Error> {
    Ok(short(&request.hash_of(request.data.get(..64).ok_or(Error::Malformed)?)))
}

/// Checks that the destination itself agreed to a link. Returns its temporary key and the signalling.
pub(crate) fn check_proof<'a>(
    id: &Address,
    signing: &[u8; 32],
    data: &'a [u8],
) -> Result<(&'a [u8; 32], &'a [u8]), Error> {
    let (signature, rest) = data.split_first_chunk::<64>().ok_or(Error::Malformed)?;
    let (public, sig) = rest.split_first_chunk::<32>().ok_or(Error::Malformed)?;
    if sig.len() > 3 {
        return Err(Error::Malformed);
    }
    let (text, len) = proof_text(id, public, signing, sig);
    verify(signing, &text[..len], signature)?;
    Ok((public, sig))
}

fn proof_text(id: &Address, exchange: &[u8; 32], signing: &[u8; 32], sig: &[u8]) -> ([u8; 83], usize) {
    let mut t = [0; 83];
    t[..16].copy_from_slice(id);
    t[16..48].copy_from_slice(exchange);
    t[48..80].copy_from_slice(signing);
    let n = sig.len().min(3);
    t[80..80 + n].copy_from_slice(&sig[..n]);
    (t, 80 + n)
}

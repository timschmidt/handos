//! What the connection does with each packet and with time, without the
//! connection itself: see [`super`].

use super::line::{Became, FRIENDS, Heard, Line, OUT, Out, Piece, Rng, Told};
use super::{LONGEST, RAW, Room, Worker};
use crate::ssh::Ring;
use embassy_sync::blocking_mutex::raw::RawMutex;
use hand_meshcore::model::Name;
use hand_rns::announce::{self, Announce, Contents, Stamp};
use hand_rns::frame::Framing;
use hand_rns::identity::{Identity, Public, Receipt, prove};
use hand_rns::link;
use hand_rns::lxmf::{self, Draft, Message, Profile};
use hand_rns::node::{Event, Least, Node};
use hand_rns::packet::{Kind, Packet, PacketBuf, To, context};
use hand_rns::path::PathRequest;
use hand_rns::resource::{Incoming, Offer, Progress, Purpose, Space};
use hand_rns::stamp::{Job, STAMP, Work};
use hand_rns::{Address, MTU, Random};
use hand_ui::Str;
use zeroize::Zeroizing;

/// Pauses before a message is sent again that nobody has confirmed, in ms. The
/// last one counts for all that follow.
const AGAIN: [u64; 5] = [30_000, 120_000, 600_000, 3_600_000, 10_800_000];
/// The same for the question where somebody is.
const ASK: [u64; 5] = [15_000, 60_000, 300_000, 900_000, 3_600_000];
/// Who is heard gets what waits for them, but not more often than this.
const SOON: u64 = 10_000;
/// Seconds after which a message is given up. The screens say so.
pub const TOO_OLD: u32 = 86_400;
/// More work than this for one message would take the device many minutes.
const MOST: Work = Work::whole(24);
/// A message from somebody whose key we do not have waits so long for it.
const HOLD: u64 = 8_000;
/// Between two answers to those who look for us.
const ANSWER: u64 = 2_000;
/// Between two announces that nobody asked for.
const BY_ITSELF: u64 = 300_000;
/// A part of a long message that does not come is asked for again.
const PART: u64 = 5_000;
/// Bytes that are read at most in a second, over some time.
pub const FLOW: u64 = 16_384;
/// Two keys that are no secret: for a node that is nobody's.
const NOBODY: [u8; 64] = [1; 64];
/// The one connection there is.
const SERVER: u8 = 0;
/// Those of whom we know the way. All whom the owner knows have room among them.
const PATHS: usize = 48;
const _: () = assert!(FRIENDS + 8 <= PATHS);
/// Parts of a long message: 464 bytes each.
const PARTS: usize = (RAW + 64).div_ceil(464);

/// What the reckoning may cost: a signature or a key agreement keeps the
/// processor for some hundredths of a second, and others make us do it. In
/// thousandths of one.
struct Purse {
    left: u64,
    at: u64,
}

impl Purse {
    const MOST: u64 = 10_000;
    /// Five a second.
    const EACH_MS: u64 = 5;
    /// What strangers' announces must leave for messages: else a crowd of them
    /// would take each unit as soon as there is one, and a message needs two.
    const FOR_MESSAGES: u64 = 5;

    fn pay(&mut self, n: u64, now: u64) -> bool {
        self.pay_above(0, n, now)
    }

    /// Only if so many are there besides.
    fn pay_above(&mut self, rest: u64, n: u64, now: u64) -> bool {
        self.left = (self.left + now.saturating_sub(self.at) * Self::EACH_MS).min(Self::MOST);
        self.at = now;
        let enough = self.left >= 1000 * (rest + n);
        if enough {
            self.left -= 1000 * n;
        }
        enough
    }
}

/// How far one message of [`Out`] is, by its place there.
#[derive(Clone, Copy)]
struct Going {
    number: u32,
    to: Address,
    tries: usize,
    /// The next try, and the last one.
    next: u64,
    sent: u64,
    /// It has left when so many bytes have.
    mark: Option<u64>,
    /// Any of the last ones may still be confirmed.
    receipts: [Option<Receipt>; 3],
    stamp: Option<(Work, [u8; STAMP])>,
    asks: Asks,
}

/// Questions where somebody is.
#[derive(Clone, Copy, Default)]
struct Asks {
    tries: usize,
    next: u64,
    wanted: bool,
}

/// A message that waits for the key of its sender.
struct Held {
    raw: [u8; RAW],
    /// 0 if there is none.
    len: usize,
    from: Address,
    proof: PacketBuf,
    hops: u8,
    until: u64,
    asked: bool,
}

impl Held {
    fn waits(&self) -> Option<&Self> {
        Some(self).filter(|h| h.len != 0)
    }
}

/// An announce whose signature nobody has checked yet.
struct Unread {
    packet: PacketBuf,
    /// Of somebody whom we wait for, or know.
    dear: bool,
    since: u64,
}

/// What the worker is at.
#[derive(Clone, Copy, PartialEq)]
enum Task {
    Announce,
    Message { number: u32, cost: Work },
    Path { wanted: Address, tag: [u8; 16] },
}

impl Task {
    /// The quick ones first. A search has no memory, so one that begins anew
    /// has lost nothing.
    fn rank(&self) -> u8 {
        match self {
            Self::Announce => 0,
            Self::Message { .. } => 1,
            Self::Path { .. } => 2,
        }
    }
}

/// The place for one long message.
pub struct Slot<'b> {
    free: Option<&'b mut [u8]>,
    incoming: Option<(usize, Incoming<'b, PARTS>, u64)>,
}

impl<'b> Slot<'b> {
    pub fn new(b: &'b mut [u8]) -> Self {
        Self { free: Some(b), incoming: None }
    }

    /// It has had its message. There is room again in a new one.
    pub fn is_spent(&self) -> bool {
        self.free.is_none() && self.incoming.is_none()
    }

    fn drop_link(&mut self, link: usize) {
        if self.incoming.as_ref().is_some_and(|(l, ..)| *l == link) {
            self.incoming = None;
        }
    }
}

pub struct Core {
    node: Node<PATHS, 4, 1, 64>,
    /// The node has an identity of the owner's.
    somebody: bool,
    /// Whole frames on their way out.
    out: Ring<4096>,
    /// Bytes that went in there, and that have left.
    put: u64,
    left: u64,
    going: [Option<Going>; OUT],
    unread: [Option<Unread>; 4],
    held: Held,
    /// Messages that the owner has.
    seen: [u64; 64],
    seen_at: usize,
    purse: Purse,
    /// Bytes that may still be read, and since when.
    flow: (u64, u64),
    task: Option<(Task, Job)>,
    /// Our announce has left when so many bytes have.
    told: Option<u64>,
    announced: Option<u64>,
    /// The time in our last one, which may never go back.
    announced_as: u64,
    answered: Option<u64>,
    /// Somebody asks for us.
    asked_for: bool,
}

fn first8(id: &[u8; 32]) -> u64 {
    u64::from_le_bytes(core::array::from_fn(|i| id[i]))
}

impl Core {
    /// Of nobody. 13 KB, which pass over the stack here and not later.
    pub fn new() -> Self {
        let mut node = Node::new(Identity::from_bytes(&NOBODY));
        // The server has asked for its own measure already.
        node.least[usize::from(SERVER)] = Least { announce: Work::NONE, path_request: Work::NONE };
        Self {
            node,
            somebody: false,
            out: Ring::NEW,
            put: 0,
            left: 0,
            going: [None; OUT],
            unread: [const { None }; 4],
            held: Held {
                raw: [0; RAW],
                len: 0,
                from: [0; 16],
                proof: PacketBuf::EMPTY,
                hops: 0,
                until: 0,
                asked: false,
            },
            seen: [0; 64],
            seen_at: 0,
            purse: Purse { left: Purse::MOST, at: 0 },
            flow: (4 * FLOW, 0),
            task: None,
            told: None,
            announced: None,
            announced_as: 0,
            answered: None,
            asked_for: false,
        }
    }

    /// We are the one with these keys from now on, or nobody. Nothing of
    /// whoever it was before stays here.
    pub fn begin(&mut self, secret: Option<&[u8; 64]>) {
        self.node.restart(Identity::from_bytes(secret.unwrap_or(&NOBODY)));
        self.somebody = secret.is_some();
        if self.somebody {
            // There is room for one.
            _ = self.node.serve(lxmf::name(), Some(Work::LINK));
        }
        self.out.clear();
        self.left = self.put;
        self.going.iter_mut().for_each(|g| *g = None);
        self.unread.iter_mut().for_each(|u| *u = None);
        self.held.len = 0;
        self.held.raw.fill(0);
        self.seen.fill(0);
        (self.task, self.told, self.announced, self.announced_as) = (None, None, None, 0);
        (self.answered, self.asked_for) = (None, false);
    }

    /// Whether we are the one with these keys; `None`: nobody.
    pub fn is(&self, secret: Option<&[u8; 64]>) -> bool {
        match secret {
            Some(s) => self.somebody && *Zeroizing::new(self.node.identity().to_bytes()) == *s,
            None => !self.somebody,
        }
    }

    /// There is a new connection. What was on its way in the old one is lost.
    pub fn opened<M: RawMutex>(&mut self, line: &Line<M>, now: u64) {
        self.out.clear();
        self.left = self.put;
        for g in self.going.iter_mut().flatten() {
            if g.mark.take().is_some() {
                (g.next, g.tries) = (now, g.tries.saturating_sub(1));
            }
            g.asks = Asks::default();
        }
        self.unread = [const { None }; 4];
        let again = self.told.take().is_some();
        let long_ago = self.announced.is_none_or(|t| now.saturating_sub(t) >= BY_ITSELF);
        line.with(|s| s.announce |= again || (long_ago && s.account.as_ref().is_some_and(|a| a.by_itself)));
        // The worker may have been given something else meanwhile.
        self.task = None;
    }

    // -- bytes ----------------------------------------------------------------

    /// Whether more may be read now: a server that sends without end must not
    /// have the whole device.
    pub fn flows(&mut self, now: u64) -> bool {
        let (left, at) = self.flow;
        self.flow = ((left + now.saturating_sub(at) * FLOW / 1000).min(4 * FLOW), now);
        self.flow.0 >= 256
    }

    pub fn came(&mut self, n: usize) {
        self.flow.0 = self.flow.0.saturating_sub(n as u64);
    }

    /// The next bytes to send.
    pub fn first(&self) -> &[u8] {
        self.out.first()
    }

    pub fn wrote<M: RawMutex>(&mut self, line: &Line<M>, n: usize, now: u64) {
        self.out.done(n);
        self.left += n as u64;
        for g in self.going.iter_mut().flatten() {
            if g.mark.is_some_and(|m| m <= self.left) {
                g.mark = None;
                line.tell_became(g.number, Became::Sent);
            }
        }
        if self.told.is_some_and(|m| m <= self.left) {
            self.told = None;
            line.tell_told(line.with(|s| s.unix(now)).map_or(Told::Nothing, Told::At));
        }
    }

    /// False if there is no room: whoever wanted to send it tries again.
    fn send(&mut self, p: &PacketBuf) -> bool {
        let mut b = [0; 2 * MTU + 2];
        let Ok(n) = Framing::Hdlc.write(p.as_bytes(), &mut b) else { return false };
        if n > self.out.room() {
            return false;
        }
        self.out.put(&b[..n]);
        self.put += n as u64;
        true
    }

    // -- what comes -----------------------------------------------------------

    /// Takes in one packet of the server.
    pub fn packet<M: RawMutex>(
        &mut self,
        line: &Line<M>,
        raw: &[u8],
        slot: &mut Slot<'_>,
        room: &mut Room,
        now: u64,
        rng: &mut Rng,
    ) {
        let Ok(p) = Packet::parse(raw) else { return };
        let h = &p.header;
        // First what costs nothing.
        let price = match (h.kind, h.to) {
            (Kind::Announce, _) => return self.put_unread(line, &p, raw, now),
            (Kind::Data | Kind::LinkRequest, To::Single) if self.node.is_local(&h.address) => 2,
            (Kind::Proof, To::Link) if h.context != context::RESOURCE_PROOF => 1,
            (Kind::Data, To::Link) => u64::from(h.context == context::IDENTIFY),
            (Kind::Data, To::Plain) => 0,
            (Kind::Proof, To::Single) if self.going_with(&h.address).is_some() => 1,
            _ => return,
        };
        if price == 0 || self.purse.pay(price, now) {
            self.take(line, raw, slot, room, now, rng);
        }
    }

    /// The message that this proof is for, if it is genuine.
    fn going_with(&self, proof: &Address) -> Option<usize> {
        let fits = |r: &Receipt| r.hash[..16] == proof[..];
        self.going.iter().position(|g| g.as_ref().is_some_and(|g| g.receipts.iter().flatten().any(fits)))
    }

    /// Keeps an announce until there is time for it. If there are too many, the
    /// oldest one of a stranger goes.
    fn put_unread<M: RawMutex>(&mut self, line: &Line<M>, p: &Packet<'_>, raw: &[u8], now: u64) {
        let Ok(a) = Announce::read(p) else { return };
        if a.name != lxmf::name() || self.node.is_local(&a.address) || !self.node.paths.is_news(&a.address, a.time) {
            return;
        }
        let mut packet = PacketBuf::EMPTY;
        if packet.push(raw).is_err() || self.unread.iter().flatten().any(|u| u.packet.as_bytes() == raw) {
            return;
        }
        let dear = line.who(&a.address).is_some() || self.waits_for(&a.address);
        let place = self.unread.iter_mut().min_by_key(|u| u.as_ref().map(|u| (u.dear, u.since)));
        if let Some(place) = place.filter(|u| dear || u.as_ref().is_none_or(|u| !u.dear)) {
            *place = Some(Unread { packet, dear, since: now });
        }
    }

    /// Something here cannot go on without this address.
    fn waits_for(&self, a: &Address) -> bool {
        self.going.iter().flatten().any(|g| g.to == *a) || self.held.waits().is_some_and(|h| h.from == *a)
    }

    fn take<M: RawMutex>(
        &mut self,
        line: &Line<M>,
        raw: &[u8],
        slot: &mut Slot<'_>,
        room: &mut Room,
        now: u64,
        rng: &mut Rng,
    ) {
        let mut plain = [0; MTU];
        let Ok((event, reply)) = self.node.receive(raw, SERVER, now, rng, &mut plain) else { return };
        if let Some(r) = reply {
            self.send(&r);
        }
        match event {
            Event::Nothing | Event::Shared(_) => {}
            Event::Heard(a, _) => self.heard(line, &a, now),
            Event::Wanted(_) => self.asked_for = true,
            Event::Data { data, hash, .. } => {
                let Ok(proof) = prove(self.node.identity(), &hash) else { return };
                let hops = Packet::parse(raw).map_or(0, |p| p.header.hops);
                // As it would come over a link, with our address in front.
                let mut whole = [0; 16 + MTU];
                let Some(ours) = self.node.local(0).map(|l| l.address) else { return };
                whole[..16].copy_from_slice(&ours);
                whole[16..16 + data.len()].copy_from_slice(data);
                self.message(line, &whole[..16 + data.len()], proof, hops, &mut room.scratch, now);
            }
            Event::Proof(p) => {
                let Some(i) = self.going_with(&p.header.address) else { return };
                let Some(g) = &self.going[i] else { return };
                if g.receipts.iter().flatten().any(|r| r.confirmed_by(&p)) {
                    line.tell_became(g.number, Became::Delivered);
                    self.going[i] = None;
                }
            }
            // It may have taken the place of another.
            Event::Asked { link } => slot.drop_link(link),
            Event::Link { link, event, packet } => {
                self.on_link(line, link, event, &packet, slot, room, now, rng);
            }
        }
    }

    fn heard<M: RawMutex>(&mut self, line: &Line<M>, a: &Announce<'_>, now: u64) {
        let profile = Profile::parse(a.app_data);
        let known = line.who(&a.address).is_some_and(|k| k.mine);
        if let Some(p) = self.node.paths.get_mut(&a.address) {
            (p.note, p.keep) = (profile.cost, known);
        }
        for g in self.going.iter_mut().flatten().filter(|g| g.to == a.address) {
            g.asks = Asks::default();
            if g.tries == 0 || now.saturating_sub(g.sent) >= SOON {
                g.next = now;
            }
        }
        let name = profile.name.utf8_chunks().next().map_or("", |c| c.valid());
        let h = Heard { address: a.address, public: a.public, name: Name::new(name).as_str().into(), hops: a.hops };
        line.tell_heard(h, known);
    }

    #[expect(clippy::too_many_arguments, reason = "all of `take`")]
    fn on_link<M: RawMutex>(
        &mut self,
        line: &Line<M>,
        i: usize,
        event: link::Event<'_>,
        packet: &Packet<'_>,
        slot: &mut Slot<'_>,
        room: &mut Room,
        now: u64,
        rng: &mut Rng,
    ) {
        let Some(l) = self.node.link(i) else { return };
        l.sent(now);
        let hops = l.hops();
        let progress = match event {
            link::Event::Content { context: context::NONE, data } => {
                // The signatures of the message and of the proof.
                if !self.purse.pay(2, now) {
                    return;
                }
                let Ok(proof) = l.prove(packet) else { return };
                return self.message(line, data, proof, hops, &mut room.scratch, now);
            }
            link::Event::Content { context: context::RESOURCE_OFFER, data } => {
                let Ok(offer) = Offer::parse(data) else { return };
                let same = |(at, r, _): &(usize, Incoming<'_, PARTS>, u64)| *at == i && *r.hash() == offer.hash;
                if slot.incoming.as_ref().is_some_and(same) {
                    return;
                }
                let fits = offer.purpose == Purpose::Data
                    && offer.segment.count == 1
                    && offer.size as usize <= RAW
                    && offer.transfer as usize <= RAW + 64;
                let accepted = match slot.free.take_if(|_| fits) {
                    Some(b) => Incoming::accept(&offer, l, b),
                    None => {
                        if let Ok(p) = offer.refuse(l, rng) {
                            self.send(&p);
                        }
                        return;
                    }
                };
                let Ok(r) = accepted else { return };
                slot.incoming = Some((i, r, now));
                Progress::Ask
            }
            link::Event::Content { context: context::RESOURCE_MAP, data } => match &mut slot.incoming {
                Some((at, r, _)) if *at == i => r.more_map(data).unwrap_or(Progress::Waiting),
                _ => return,
            },
            link::Event::Content { context: context::RESOURCE_CANCEL, data } => {
                if slot.incoming.as_ref().is_some_and(|(at, r, _)| *at == i && r.hash()[..] == *data) {
                    slot.incoming = None;
                }
                return;
            }
            link::Event::Part(data) => match &mut slot.incoming {
                Some((at, r, since)) if *at == i => {
                    *since = now;
                    r.part(data)
                }
                _ => return,
            },
            link::Event::Closed => return slot.drop_link(i),
            _ => return,
        };
        match progress {
            Progress::Waiting => {}
            Progress::Ask => self.ask_part(slot, now, rng),
            Progress::Complete => {
                let Some((_, r, _)) = slot.incoming.take() else { return };
                let Some(l) = self.node.link(i) else { return };
                let space = Space { work: &mut room.work, out: &mut room.out };
                if let Ok((data, proof)) = r.finish(l, space) {
                    // The proof cannot be forged for others, so it costs no signature.
                    if self.purse.pay(1, now) {
                        self.message(line, data, proof, hops, &mut room.scratch, now);
                    }
                }
            }
        }
    }

    fn ask_part(&mut self, slot: &mut Slot<'_>, now: u64, rng: &mut Rng) {
        let Some((i, r, since)) = &mut slot.incoming else { return };
        *since = now;
        let ask = self.node.link(*i).and_then(|l| r.request(l, rng).ok());
        match ask {
            Some(p) => _ = self.send(&p),
            None => slot.incoming = None,
        }
    }

    // -- messages for us ------------------------------------------------------

    /// The key of somebody, if we have it.
    fn key<M: RawMutex>(&self, line: &Line<M>, a: &Address) -> Option<Public> {
        line.who(a).and_then(|k| k.public).or_else(|| self.node.paths.get(a).map(|p| p.public))
    }

    /// Hands a message to the owner and then confirms it, or has it wait for
    /// the key of its sender. Whatever is not taken is not confirmed either.
    fn message<M: RawMutex>(
        &mut self,
        line: &Line<M>,
        raw: &[u8],
        proof: PacketBuf,
        hops: u8,
        scratch: &mut [u8],
        now: u64,
    ) {
        let Ok(m) = Message::parse(raw) else { return };
        if !self.node.is_local(&m.to) || self.node.is_local(&m.from) || m.title.len() + m.content.len() > LONGEST {
            return;
        }
        let id = first8(&m.id);
        if self.seen.contains(&id) {
            // Our confirmation was lost.
            self.send(&proof);
            return;
        }
        let (allowed, full) = line.with(|s| {
            // Everybody else makes room.
            let full = s.known.iter().all(|k| k.is_some_and(|k| k.mine));
            (s.account.as_ref().is_some_and(|a| a.strangers), full)
        });
        if !line.who(&m.from).is_some_and(|k| k.mine) && (!allowed || full) {
            return;
        }
        if self.key(line, &m.from).is_some() {
            return self.hand_over(line, raw, &proof, hops, scratch);
        }
        // If another one waits, or this one already, the sender sends it again.
        if self.held.len != 0 || raw.len() > RAW {
            return;
        }
        let h = &mut self.held;
        h.raw[..raw.len()].copy_from_slice(raw);
        (h.len, h.from, h.proof, h.hops) = (raw.len(), m.from, proof, hops);
        (h.until, h.asked) = (now + HOLD, false);
    }

    fn hand_over<M: RawMutex>(&mut self, line: &Line<M>, raw: &[u8], proof: &PacketBuf, hops: u8, scratch: &mut [u8]) {
        let Ok(m) = Message::parse(raw) else { return };
        let public = self.key(line, &m.from);
        // Somebody has changed it, or was never the one that it names.
        if public.is_some_and(|k| m.check(&k, scratch).is_err()) {
            return;
        }
        // The cast saturates.
        let time = m.time as u32;
        let head = Piece { from: m.from, public, time, hops, proven: public.is_some(), part: 0, text: Str::new() };
        if line.tell_message(&head, m.title, m.content) {
            self.seen[self.seen_at] = first8(&m.id);
            self.seen_at = (self.seen_at + 1) % self.seen.len();
            self.send(proof);
        }
    }

    // -- time -----------------------------------------------------------------

    /// How long there is nothing to do, if nothing comes.
    pub fn pause(&self, now: u64) -> u64 {
        if self.unread.iter().any(Option::is_some) || self.held.len != 0 || self.flow.0 < 256 {
            return 200;
        }
        // Links want to be looked after, and there may be one at any time.
        let next = self.going.iter().flatten().map(|g| g.next.min(g.asks.next).saturating_sub(now));
        next.min().unwrap_or(1000).clamp(200, 1000)
    }

    /// Whatever time brings.
    #[expect(clippy::too_many_arguments, reason = "all of `run`")]
    pub fn step<M: RawMutex, W: Worker>(
        &mut self,
        line: &Line<M>,
        worker: &W,
        effort: Work,
        slot: &mut Slot<'_>,
        room: &mut Room,
        now: u64,
        rng: &mut Rng,
    ) {
        if line.with(|s| core::mem::take(&mut s.known_changed)) {
            self.node.paths.keep_only(|a| line.who(a).is_some_and(|k| k.mine));
        }
        self.read_one(line, slot, room, now, rng);
        while let Some((i, _, packet)) = self.node.due(now) {
            match packet {
                Some(p) => {
                    self.send(&p);
                    if let Some(l) = self.node.link(i) {
                        l.sent(now);
                    }
                }
                None => slot.drop_link(i),
            }
        }
        if slot.incoming.as_ref().is_some_and(|(_, _, since)| now.saturating_sub(*since) >= PART) {
            self.ask_part(slot, now, rng);
        }
        self.release(line, room, now);
        for i in 0..OUT {
            self.go(line, i, now, rng);
        }
        self.announce(line, now, rng);
        self.employ(line, worker, effort, now, rng);
    }

    /// Checks one of the announces that wait, those we need first and then the
    /// newest.
    fn read_one<M: RawMutex>(&mut self, line: &Line<M>, slot: &mut Slot<'_>, room: &mut Room, now: u64, rng: &mut Rng) {
        let some = self.unread.iter_mut().filter(|u| u.is_some());
        let best = some.max_by_key(|u| u.as_ref().map(|u| (u.dear, u.since)));
        let rest =
            if best.as_ref().is_some_and(|b| b.as_ref().is_some_and(|u| u.dear)) { 0 } else { Purse::FOR_MESSAGES };
        if let Some(best) = best
            && self.purse.pay_above(rest, 1, now)
            && let Some(u) = best.take()
        {
            self.take(line, u.packet.as_bytes(), slot, room, now, rng);
        }
    }

    /// Messages whose sender is known by now, or stays unknown.
    fn release<M: RawMutex>(&mut self, line: &Line<M>, room: &mut Room, now: u64) {
        let len = self.held.len;
        if len == 0 || (now < self.held.until && self.key(line, &self.held.from).is_none()) {
            return;
        }
        self.held.len = 0;
        // Out of the way of what `hand_over` changes.
        let Room { out, scratch, .. } = room;
        out[..len].copy_from_slice(&self.held.raw[..len]);
        let (proof, hops) = (self.held.proof, self.held.hops);
        self.hand_over(line, &out[..len], &proof, hops, scratch);
    }

    /// Brings one message of the owner on its way, as far as it goes now.
    fn go<M: RawMutex>(&mut self, line: &Line<M>, i: usize, now: u64, rng: &mut Rng) {
        let out = line.with(|s| s.out[i].map(|o| (o, s.unix(now))));
        let Some((o, unix)) = out.filter(|(o, _)| matches!(o.became, Became::Waiting | Became::Sent)) else {
            self.going[i] = None;
            return;
        };
        let new = Going {
            number: o.number,
            to: o.to,
            tries: 0,
            next: now,
            sent: 0,
            mark: None,
            receipts: [None; 3],
            stamp: None,
            asks: Asks::default(),
        };
        let mut g = self.going[i].filter(|g| g.number == o.number).unwrap_or(new);
        g.asks.wanted = false;
        let path = self.node.paths.get(&o.to).map(|p| (p.note, p.heard));
        let old = unix.is_some_and(|u| u > o.time.saturating_add(TOO_OLD));
        if old || path.is_some_and(|(cost, _)| cost > MOST) {
            line.tell_became(o.number, Became::Failed);
            self.going[i] = None;
            return;
        }
        // Without an answer to several, the way there may be another by now.
        let lost = g.tries >= 2 && path.is_some_and(|(_, heard)| heard < g.sent);
        g.asks.wanted = (path.is_none() || lost) && now >= g.asks.next;
        if let Some((cost, _)) = path
            && now >= g.next
            && g.mark.is_none()
            && (cost == Work::NONE || g.stamp.is_some_and(|(c, _)| c >= cost))
        {
            self.write(&o, &mut g, now, rng);
        }
        self.going[i] = Some(g);
    }

    fn write(&mut self, o: &Out, g: &mut Going, now: u64, rng: &mut Rng) {
        // Address, time and text only: the id is the same each time.
        let draft = Draft { to: o.to, time: o.time.into(), title: b"", content: o.text.as_bytes(), fields: &[] };
        let mut b = [0; MTU];
        let Ok((mut n, _)) = draft.write(self.node.identity(), &mut b) else { return };
        if let Some((_, stamp)) = &g.stamp {
            let Ok(more) = lxmf::add_stamp(&mut b, n, stamp) else { return };
            n = more;
        }
        let Ok((packet, receipt)) = self.node.send_to(&o.to, &[&b[16..n]], rng) else { return };
        if self.send(&packet) {
            g.receipts.rotate_right(1);
            g.receipts[0] = Some(receipt);
            (g.mark, g.sent, g.next) = (Some(self.put), now, now + AGAIN[g.tries.min(AGAIN.len() - 1)]);
            g.tries += 1;
        }
    }

    /// Our own announce: when the owner wants it, and for those who ask.
    fn announce<M: RawMutex>(&mut self, line: &Line<M>, now: u64, rng: &mut Rng) {
        let all = line.with(|s| {
            let a = s.account.as_ref()?;
            Some((s.announce, a.stamp, a.name, s.unix(now)?))
        });
        let Some((wanted, Some(bytes), name, unix)) = all else { return };
        let answers = self.asked_for && self.answered.is_none_or(|t| now.saturating_sub(t) >= ANSWER);
        if !wanted && !answers {
            return;
        }
        let mut b = [0; 48];
        let Ok(n) = (Profile { name: name.as_bytes(), cost: Work::NONE }).write(&mut b) else { return };
        let stamp = Some(Stamp { bytes, link_cost: Work::LINK });
        let contents = Contents { name: lxmf::name(), ratchet: None, app_data: &b[..n], stamp };
        // Others keep the newer one, so its time never goes back.
        let time = u64::from(unix).max(self.announced_as + 1);
        let Ok(p) = contents.build(self.node.identity(), time, !wanted, rng) else { return };
        if !self.send(&p) {
            return;
        }
        self.announced_as = time;
        if wanted {
            line.with(|s| s.announce = false);
            (self.told, self.announced) = (Some(self.put), Some(now));
        } else {
            (self.asked_for, self.answered) = (false, Some(now));
        }
    }

    /// Gives the worker what is wanted most.
    fn employ<M: RawMutex, W: Worker>(&mut self, line: &Line<M>, worker: &W, effort: Work, now: u64, rng: &mut Rng) {
        let before = self.task.take();
        let needed = |t: &Task| match t {
            // Whoever gets a message asks whose it is, and that answer needs
            // the same work.
            Task::Announce => line.with(|s| {
                let wanted = s.announce || self.asked_for || s.out.iter().any(Option::is_some);
                wanted && s.account.as_ref().is_some_and(|a| a.stamp.is_none())
            }),
            Task::Message { number, .. } => self.going.iter().flatten().any(|g| g.number == *number),
            Task::Path { wanted, .. } => self.waits_for(wanted),
        };
        let before = before.filter(|(t, _)| needed(t));
        let mut best = needed(&Task::Announce).then_some(Task::Announce);
        self.task = before;
        for g in self.going.iter().flatten() {
            let cost = self.node.paths.get(&g.to).map_or(Work::NONE, |p| p.note);
            if cost != Work::NONE && g.stamp.is_none_or(|(c, _)| c < cost) {
                best = Some(Task::Message { number: g.number, cost });
            }
        }
        let ask = self.going.iter().flatten().find(|g| g.asks.wanted).map(|g| g.to);
        let ask = ask.or_else(|| self.held.waits().filter(|h| !h.asked).map(|h| h.from));
        if let Some(wanted) = ask {
            best = Some(Task::Path { wanted, tag: rng.bytes() });
        }
        let Some(best) = best.filter(|b| self.task.as_ref().is_none_or(|(t, _)| b.rank() > t.rank())) else { return };
        let job = match &best {
            Task::Announce => announce::stamp_search(self.node.identity(), &lxmf::name(), effort, rng).job(),
            Task::Message { number, cost } => {
                let Some(id) = self.id_of(line, *number) else { return };
                lxmf::stamp_search(&id, *cost, rng).job()
            }
            Task::Path { wanted, tag } => {
                // Whether an answer comes or not: not again before its time.
                for g in self.going.iter_mut().flatten().filter(|g| g.to == *wanted) {
                    g.asks.next = now + ASK[g.asks.tries.min(ASK.len() - 1)];
                    g.asks.tries += 1;
                }
                self.held.asked |= self.held.from == *wanted;
                PathRequest::stamp_search(wanted, tag, Work::PATH_REQUEST, rng).job()
            }
        };
        worker.begin(job);
        self.task = Some((best, job));
    }

    fn id_of<M: RawMutex>(&self, line: &Line<M>, number: u32) -> Option<lxmf::Id> {
        let o = line.with(|s| s.out.iter().flatten().find(|o| o.number == number).copied())?;
        let draft = Draft { to: o.to, time: o.time.into(), title: b"", content: o.text.as_bytes(), fields: &[] };
        Some(draft.write(self.node.identity(), &mut [0; MTU]).ok()?.1)
    }

    /// The worker has something. It may be for a task that nobody has any more.
    pub fn found<M: RawMutex>(&mut self, line: &Line<M>, stamp: [u8; STAMP]) {
        let Some((task, _)) = self.task.take_if(|(_, job)| job.accepts(&stamp)) else { return };
        match task {
            Task::Announce => line.tell_made(stamp),
            Task::Message { number, cost } => {
                for g in self.going.iter_mut().flatten().filter(|g| g.number == number) {
                    g.stamp = Some((cost, stamp));
                }
            }
            Task::Path { wanted, tag } => {
                let from = core::array::from_fn(|i| tag[i] ^ stamp[i % STAMP]);
                if let Ok(p) = (PathRequest { wanted, from, tag, stamp }).build() {
                    self.send(&p);
                }
            }
        }
    }
}

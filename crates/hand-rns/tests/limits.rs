//! What strangers can fill. Every table has a limit, its entries an age, and
//! there is a rule who gives way when it is full.

mod common;
use common::*;
use hand_rns::announce::{Announce, Contents, Stamp};
use hand_rns::channel::Channel;
use hand_rns::identity::Identity;
use hand_rns::link::{self, Due, Link, State, link_id};
use hand_rns::node::{Event, INTERFACES, Least, Node};
use hand_rns::packet::{Header, Kind, Packet, PacketBuf, To, address, context, name_hash};
use hand_rns::path::{Learned, Path, PathRequest, PathTable};
use hand_rns::relay::{Port, Rank, Relay};
use hand_rns::resource::{Incoming, Offer, Outgoing, Purpose, buffer_len};
use hand_rns::stamp::{LinkKeys, Work};
use hand_rns::{Address, Error, MTU, Random, post};

const MINUTE: u64 = 60_000;
const DAY: u64 = 24 * 60 * MINUTE;
/// The longest that a silent link may last: two of the longest intervals between
/// signs of life, four round trips of a minute, and a little.
const SILENCE: u64 = 2 * 6 * MINUTE + 4 * MINUTE + 5_000;

type Us = Node<8, 3, 1, 16>;

fn us(dice: &mut Dice) -> Us {
    let mut n = Us::new(Identity::generate(dice));
    n.least = [Least { announce: Work::NONE, path_request: Work::NONE }; INTERFACES];
    n.serve(name_hash("x"), Some(Work::NONE)).unwrap();
    n
}

fn announce(i: &Identity, time: u64, dice: &mut Dice) -> PacketBuf {
    let stamp = Some(Stamp { bytes: [0; 14], link_cost: Work::NONE });
    let c = Contents { name: name_hash("x"), ratchet: None, app_data: &[], stamp };
    c.build(i, time, false, dice).unwrap()
}

/// The way to somebody, as heard from that far away.
fn way(i: &Identity, hops: u8, via: Option<Address>, dice: &mut Dice) -> Path {
    let p = announce(i, 1, dice);
    let mut t = PathTable::<1>::new();
    t.learn(&Announce::parse(&p.packet()).unwrap(), 0, 0);
    let mut path = *t.iter().next().unwrap();
    (path.hops, path.via) = (hops, via);
    path
}

fn keys(dice: &mut Dice) -> LinkKeys {
    LinkKeys::from_bytes(dice.bytes(), dice.bytes())
}

/// A stranger asks us for a link. Returns the stranger's end and the number of ours.
fn ask(n: &mut Us, now: u64, dice: &mut Dice) -> Result<(Link, usize), Error> {
    let path = way(&n.identity().clone(), 1, None, dice);
    let (mut l, q) = Link::ask(&path, keys(dice), now).unwrap();
    let mut out = [0; MTU];
    let (e, proof) = n.receive(q.as_bytes(), 0, now, dice, &mut out)?;
    let Event::Asked { link } = e else { panic!("{e:?}") };
    let mut out = [0; MTU];
    l.receive(&proof.unwrap().packet(), now, &mut out).unwrap();
    Ok((l, link))
}

fn open(n: &mut Us, now: u64, dice: &mut Dice) -> Result<(Link, usize), Error> {
    let (l, i) = ask(n, now, dice)?;
    hear(n, &l.greeting(dice).unwrap(), now, dice);
    assert_eq!(n.link(i).unwrap().state(), State::Open);
    Ok((l, i))
}

fn hear(n: &mut Us, p: &PacketBuf, now: u64, dice: &mut Dice) {
    let mut out = [0; MTU];
    n.receive(p.as_bytes(), 0, now, dice, &mut out).unwrap();
}

/// Airtime of a LoRa packet at the slowest setting in common use, SF12 at 125 kHz with 4/8, by
/// the formula in Semtech's data sheets. A frame holds 255 bytes.
fn slowest_lora(bytes: u64) -> u64 {
    let frame = |n: u64| {
        let symbols = 8 + (8 * n - 4 * 12 + 28 + 16).div_ceil(4 * (12 - 2)) * 8;
        (symbols * 4 + 49) * 32_768 / 4_000
    };
    (0..bytes.div_ceil(255)).map(|i| frame((bytes - 255 * i).min(255))).sum()
}

/// Whoever opens a link tells the round trip, and that sets how long we wait.
#[test]
fn a_claimed_round_trip() {
    let mut dice = Dice(1);
    for claim in [1e3, 4.3e6, 1e300, f64::INFINITY, f64::NAN, -1.0, f64::NEG_INFINITY] {
        let mut n = us(&mut dice);
        let (l, i) = ask(&mut n, 0, &mut dice).unwrap();
        let mut b = [0xcb; 9];
        b[1..].copy_from_slice(&claim.to_be_bytes());
        hear(&mut n, &l.seal(context::ROUND_TRIP, &[&b], &mut dice).unwrap(), 0, &mut dice);
        let ours = n.link(i).unwrap();
        assert_eq!(ours.state(), State::Open);
        assert_eq!(ours.due(SILENCE), Due::Dead, "claimed {claim} s: round trip {} ms", ours.round_trip());
    }
    // Real ones are believed. The question and the answer over three slow hops:
    let honest = 3 * (slowest_lora(35 + 67) + slowest_lora(19 + 99));
    assert!((36_000..45_000).contains(&honest), "{honest}");
    let mut n = us(&mut dice);
    let (l, i) = ask(&mut n, 0, &mut dice).unwrap();
    let mut b = [0xcb; 9];
    b[1..].copy_from_slice(&(honest as f64 / 1000.0).to_be_bytes());
    hear(&mut n, &l.seal(context::ROUND_TRIP, &[&b], &mut dice).unwrap(), 0, &mut dice);
    assert!(u64::from(n.link(i).unwrap().round_trip()).abs_diff(honest) <= 1);
}

/// Messages on such a link are given up in time as well.
#[test]
fn unconfirmed_messages_end() {
    let mut dice = Dice(2);
    let mut n = us(&mut dice);
    let (l, i) = ask(&mut n, 0, &mut dice).unwrap();
    let claim = [&[0xcb][..], &1e300f64.to_be_bytes()].concat();
    hear(&mut n, &l.seal(context::ROUND_TRIP, &[&claim], &mut dice).unwrap(), 0, &mut dice);
    let ours = n.link(i).unwrap();
    let mut c = Channel::<2, 2>::new();
    c.send(ours, 1, &[b"x"], 0, &mut dice).unwrap();
    let ended = (0..60).any(|m| c.repeat(ours, m * MINUTE).is_err());
    assert!(ended, "still waiting after an hour");
}

/// The time to finish opening depends on the distance, which the asking side tells too.
#[test]
fn a_claimed_distance() {
    let mut dice = Dice(3);
    let mut n = us(&mut dice);
    let path = way(&n.identity().clone(), 1, None, &mut dice);
    let q = Link::ask(&path, keys(&mut dice), 0).unwrap().1;
    let far = PacketBuf::with(&Header { hops: 127, ..q.packet().header }, &[q.packet().data]).unwrap();
    hear(&mut n, &far, 0, &mut dice);
    assert!(n.due(MINUTE + 5_000).is_some_and(|d| d.1 == Due::Dead));
}

/// All places are held by strangers who send signs of life and nothing else.
#[test]
fn idle_strangers_give_way() {
    let mut dice = Dice(4);
    let mut n = us(&mut dice);
    let strangers: Vec<_> = (0..3).map(|_| open(&mut n, 0, &mut dice).unwrap()).collect();
    let word = |n: &mut Us, i: usize, now: u64, dice: &mut Dice| {
        let (l, _): &(Link, usize) = &strangers[i];
        hear(n, &l.seal(context::NONE, &[b"word"], dice).unwrap(), now, dice);
    };
    for t in (1..60).map(|t| t * 5_000) {
        for (l, _) in &strangers {
            hear(&mut n, &l.keep_alive().unwrap(), t, &mut dice);
        }
        assert!(n.due(t).is_none());
    }
    // One is in use, one was a while ago, one never.
    word(&mut n, 0, 298_000, &mut dice);
    word(&mut n, 1, 100_000, &mut dice);
    assert_eq!(open(&mut n, 299_000, &mut dice).err(), Some(Error::Full), "all were in use within five minutes");
    let (_, place) = open(&mut n, 301_000, &mut dice).expect("the idle one gives way");
    assert_eq!(place, strangers[2].1);
    let (_, place) = open(&mut n, 401_000, &mut dice).expect("the next one");
    assert_eq!(place, strangers[1].1);
    assert_eq!(open(&mut n, 402_000, &mut dice).err(), Some(Error::Full));

    // We ourselves get a place at once, and strangers do not take it back.
    let other = Identity::generate(&mut dice);
    hear(&mut n, &announce(&other, 1, &mut dice), 402_000, &mut dice);
    let to = address(&name_hash("x"), &other.hash());
    let (ours, _) = n.open_link(&to, keys(&mut dice), 402_000).expect("our own link");
    assert_eq!(ours, strangers[0].1, "the longest without use");
    n.open_link(&to, keys(&mut dice), 402_000).unwrap();
    n.open_link(&to, keys(&mut dice), 402_000).unwrap();
    assert_eq!(n.open_link(&to, keys(&mut dice), 402_000).err(), Some(Error::Full));
    assert_eq!(open(&mut n, 2 * DAY, &mut dice).err(), Some(Error::Full));
}

/// A contact's link is marked, and stays however long it is idle.
#[test]
fn contacts_keep_their_links() {
    let mut dice = Dice(17);
    let mut n = us(&mut dice);
    let all: Vec<_> = (0..3).map(|_| open(&mut n, 0, &mut dice).unwrap().1).collect();
    all.iter().for_each(|&i| n.link(i).unwrap().keep = true);
    assert_eq!(open(&mut n, 900_000, &mut dice).err(), Some(Error::Full));
    n.link(all[1]).unwrap().keep = false;
    assert_eq!(open(&mut n, 900_000, &mut dice).unwrap().1, all[1]);
}

/// Garbage must not make us forget what we have seen, or old packets count again.
#[test]
fn garbage_and_an_old_packet() {
    let mut dice = Dice(5);
    let mut n = us(&mut dice);
    let to = n.local(0).unwrap().address;
    let mut sealed = PacketBuf::new(&Header::new(Kind::Data, To::Single, to, 0));
    let public = *n.identity().public();
    sealed.append(|room| public.seal(None, &mut dice, &[b"pay"], room)).unwrap();
    let mut got = |raw: &[u8], dice: &mut Dice| {
        let mut out = [0; MTU];
        matches!(n.receive(raw, 0, 0, dice, &mut out), Ok((Event::Data { .. }, _)))
    };
    assert!(got(sealed.as_bytes(), &mut dice));
    for i in 0..100 {
        let kind = if i % 2 == 0 { (To::Single, to) } else { (To::Plain, [i; 16]) };
        let h = Header::new(Kind::Data, kind.0, kind.1, 0);
        assert!(!got(PacketBuf::with(&h, &[&dice.vec(100)]).unwrap().as_bytes(), &mut dice));
    }
    assert!(!got(sealed.as_bytes(), &mut dice), "the same packet twice");
}

#[test]
fn old_paths_go_first() {
    let mut dice = Dice(6);
    let mut t = PathTable::<4>::new();
    let mut learn = |t: &mut PathTable<4>, port: u8, now: u64| {
        let i = Identity::generate(&mut dice);
        let p = announce(&i, 1, &mut dice);
        let a = Announce::parse(&p.packet()).unwrap();
        assert_eq!(t.learn(&a, port, now), Learned::New);
        a.address
    };
    let (old, kept) = (learn(&mut t, 1, 0), learn(&mut t, 0, 0));
    t.get_mut(&kept).unwrap().keep = true;
    let near = [learn(&mut t, 0, 7 * DAY), learn(&mut t, 0, 7 * DAY)];
    learn(&mut t, 0, 8 * DAY);
    assert!(t.get(&old).is_none(), "a week old, though the only one of its interface");
    assert!(t.get(&kept).is_some() && near.iter().all(|a| t.get(a).is_some()));
}

const PORT: Port = Port { announces: true, search: true, every: 0, grace: 0 };
const RELAY: Address = [9; 16];

/// A relay between two interfaces, and somebody who is known on the second.
struct Middle<const L: usize, const B: usize> {
    dice: Dice,
    node: Node<16, 1, 1, 16>,
    relay: Relay<4, L, B, 4, 64>,
    there: Identity,
}

impl<const L: usize, const B: usize> Middle<L, B> {
    fn new(seed: u64) -> Self {
        let mut dice = Dice(seed);
        let mut node = Node::new(Identity::generate(&mut dice));
        node.least = [Least { announce: Work::NONE, path_request: Work::NONE }; INTERFACES];
        let mut relay = Relay::new(RELAY);
        (relay.ports[0], relay.ports[1], relay.ports[2]) = (Some(PORT), Some(PORT), Some(PORT));
        let there = Identity::generate(&mut dice);
        let mut m = Self { dice, node, relay, there };
        let p = announce(&m.there.clone(), 1, &mut m.dice);
        m.take(p.as_bytes(), 1, 0).unwrap();
        m
    }

    fn take(&mut self, raw: &[u8], port: u8, now: u64) -> Result<(), Error> {
        let mut out = [0; MTU];
        self.relay.receive(&mut self.node, raw, port, now, &mut self.dice, &mut out).map(|_| ())
    }

    /// All that waits, except announces.
    fn drain(&mut self, now: u64) -> Vec<(u8, PacketBuf)> {
        let mut all = vec![];
        for port in 0..3 {
            all.extend(std::iter::from_fn(|| self.relay.next(port, Rank::Path, now)).map(|(p, _)| (port, p)));
        }
        all
    }

    fn data(&mut self, port: u8, now: u64) -> PacketBuf {
        let to = address(&name_hash("x"), &self.there.hash());
        let mut h = Header::new(Kind::Data, To::Single, to, 0);
        h.via = Some(RELAY);
        let p = PacketBuf::with(&h, &[&self.dice.vec(100)]).unwrap();
        self.take(p.as_bytes(), port, now).unwrap();
        self.drain(now);
        p
    }

    /// Asks for a link through here.
    fn ask(&mut self, now: u64) -> Result<(Link, PacketBuf), Error> {
        let path = way(&self.there.clone(), 2, Some(RELAY), &mut self.dice);
        let (l, q) = Link::ask(&path, keys(&mut self.dice), now).unwrap();
        self.take(q.as_bytes(), 0, now)?;
        Ok((l, self.drain(now)[0].1))
    }

    fn open(&mut self, now: u64) -> Result<(Link, Link), Error> {
        let (mut l, q) = self.ask(now)?;
        let (far, proof) = Link::answer(&q.packet(), &self.there, Work::NONE, 0, now, &mut self.dice).unwrap();
        self.take(proof.as_bytes(), 1, now).unwrap();
        let back = self.drain(now)[0].1;
        let mut out = [0; MTU];
        assert_eq!(l.receive(&back.packet(), now, &mut out), Ok(link::Event::Opened));
        Ok((l, far))
    }
}

/// Many packets from a fast network must not take the ways back of a few from the radio.
#[test]
fn ways_back() {
    let mut m = Middle::<1, 4>::new(7);
    let first = m.data(2, 0);
    (0..50).for_each(|_| _ = m.data(0, 1_000));
    let proof = Header::new(Kind::Proof, To::Single, first.packet().short_hash(), 0);
    m.take(PacketBuf::with(&proof, &[&[1; 64]]).unwrap().as_bytes(), 1, 2_000).unwrap();
    let back: Vec<_> = m.drain(2_000).iter().map(|(port, _)| *port).collect();
    assert_eq!(back, [2]);
}

/// The same for questions passed on: the answer still goes to the radio.
#[test]
fn questions() {
    let mut m = Middle::<1, 4>::new(8);
    let question = |wanted: Address, dice: &mut Dice| {
        let r = PathRequest { wanted, from: dice.bytes(), tag: dice.bytes(), stamp: [0; 14] };
        r.build().unwrap()
    };
    let lost = Identity::generate(&mut m.dice);
    let q = question(address(&name_hash("x"), &lost.hash()), &mut m.dice);
    m.take(q.as_bytes(), 2, 0).unwrap();
    for _ in 0..50 {
        let q = question(m.dice.bytes(), &mut m.dice);
        m.take(q.as_bytes(), 0, 1_000).unwrap();
    }
    m.drain(1_000);
    let p = announce(&lost, 5, &mut m.dice);
    m.take(p.as_bytes(), 1, 2_000).unwrap();
    let answers = m.drain(2_000);
    assert!(answers.iter().any(|(port, p)| *port == 2 && p.packet().header.kind == Kind::Announce));
}

/// Links that run through here and carry only signs of life give way; those in use do not.
#[test]
fn idle_links_through_here_give_way() {
    let mut m = Middle::<2, 4>::new(9);
    let idle = m.open(0).unwrap().0;
    let used = m.open(0).unwrap().0;
    for t in (1..60).map(|t| t * 5_000) {
        m.take(idle.keep_alive().unwrap().as_bytes(), 0, t).unwrap();
        m.take(used.seal(context::NONE, &[b"word"], &mut Dice(t)).unwrap().as_bytes(), 0, t).unwrap();
        assert_eq!(m.drain(t).len(), 2);
    }
    assert_eq!(m.open(299_000).err(), Some(Error::Full));
    m.open(301_000).expect("the idle one gives way");
    assert_eq!(m.open(302_000).err(), Some(Error::Full));
    m.take(used.keep_alive().unwrap().as_bytes(), 0, 302_000).unwrap();
    assert_eq!(m.drain(302_000).len(), 1, "still runs");
}

/// A destination that claims to be far away cannot hold a place for long before it agrees.
#[test]
fn links_never_opened_through_here() {
    let mut m = Middle::<1, 4>::new(10);
    let to = address(&name_hash("x"), &m.there.hash());
    m.node.paths.get_mut(&to).unwrap().hops = 127;
    m.ask(0).unwrap();
    assert_eq!(m.ask(MINUTE).err(), Some(Error::Full));
    m.ask(2 * MINUTE).expect("the place is free again");
}

/// Packets that call themselves announces on a link must not wait for ever.
#[test]
fn false_announces_on_a_link() {
    let mut m = Middle::<1, 4>::new(11);
    let l = m.open(0).unwrap().0;
    for i in 0..4 {
        let h = Header::new(Kind::Announce, To::Link, l.id(), 0);
        let _ = m.take(PacketBuf::with(&h, &[&[i; 200]]).unwrap().as_bytes(), 0, 1_000);
    }
    let later: Vec<_> = std::iter::from_fn(|| m.relay.next(1, Rank::Announce, DAY)).collect();
    let false_ones = later.iter().filter(|(p, _)| p.packet().header.to == To::Link).count();
    assert_eq!(false_ones, 0);
}

/// Announces wait for an interface that nobody serves, because its radio is off.
#[test]
fn announces_do_not_wait_for_ever() {
    let mut m = Middle::<1, 4>::new(12);
    for _ in 0..3 {
        let p = announce(&Identity::generate(&mut m.dice), 1, &mut m.dice);
        m.take(p.as_bytes(), 1, 0).unwrap();
    }
    let late = Identity::generate(&mut m.dice);
    let p = announce(&late, 1, &mut m.dice);
    m.take(p.as_bytes(), 1, 3 * 60 * MINUTE).unwrap();
    let sent: Vec<_> = std::iter::from_fn(|| m.relay.next(2, Rank::Announce, 3 * 60 * MINUTE + 2_000)).collect();
    let sent: Vec<_> = sent.iter().map(|(p, _)| p.packet().header.address).collect();
    assert_eq!(sent, [address(&name_hash("x"), &late.hash())], "the new one, and not those of three hours ago");
}

/// A busy network does not push out what we can tell about the few on the radio.
#[test]
fn announces_of_the_few_stay() {
    let mut m = Middle::<1, 4>::new(13);
    for i in 0..30 {
        let p = announce(&Identity::generate(&mut m.dice), 1, &mut m.dice);
        m.take(p.as_bytes(), 0, 10_000 * (1 + i)).unwrap();
        for port in 0..3 {
            while m.relay.next(port, Rank::Announce, 10_000 * (1 + i) + 9_000).is_some() {}
        }
    }
    let wanted = address(&name_hash("x"), &m.there.hash());
    let q = PathRequest { wanted, from: [1; 16], tag: [2; 16], stamp: [0; 14] }.build().unwrap();
    m.take(q.as_bytes(), 0, 400_000).unwrap();
    let (answer, _) = m.relay.next(0, Rank::Path, 400_000).expect("an answer");
    assert_eq!(answer.packet().header.address, wanted);
}

fn pair(dice: &mut Dice) -> (Link, Link) {
    let i = Identity::generate(dice);
    let path = way(&i, 1, None, dice);
    let (mut a, q) = Link::ask(&path, keys(dice), 0).unwrap();
    let (mut b, proof) = Link::answer(&q.packet(), &i, Work::NONE, 0, 0, dice).unwrap();
    let mut out = [0; MTU];
    a.receive(&proof.packet(), 10, &mut out).unwrap();
    let p = a.greeting(dice).unwrap();
    assert_eq!(b.receive(&p.packet(), 10, &mut out), Ok(link::Event::Opened));
    (a, b)
}

fn content<'a>(l: &mut Link, p: &'a PacketBuf, out: &'a mut [u8; MTU]) -> &'a [u8] {
    match l.receive(&p.packet(), 0, out).unwrap() {
        link::Event::Content { data, .. } | link::Event::Part(data) => data,
        e => panic!("{e:?}"),
    }
}

/// The sender lets us ask seven times for every single part, to hold our buffer.
#[test]
fn a_resource_that_never_ends() {
    let mut dice = Dice(14);
    let (mut a, mut b) = pair(&mut dice);
    let data = dice.vec(60_000);
    let (mut buf, mut room) = (vec![0; buffer_len(data.len())], vec![0; buffer_len(data.len())]);
    let mut o = Outgoing::new(&a, &[&data], Purpose::Data, &mut buf, &mut dice).unwrap();
    let (p, mut out) = (o.offer(&a, &mut dice).unwrap(), [0; MTU]);
    let offer = Offer::parse(content(&mut b, &p, &mut out)).unwrap();
    let mut i = Incoming::<141>::accept(&offer, &b, &mut room).unwrap();
    let mut asked = 0;
    let end = loop {
        let q = match i.request(&b, &mut dice) {
            Ok(q) => q,
            Err(e) => break e,
        };
        asked += 1;
        assert!(asked < 400, "asked {asked} times, {:?} has come", i.progress());
        if asked % 7 != 0 {
            continue;
        }
        let mut out = [0; MTU];
        let q = content(&mut a, &q, &mut out).to_vec();
        let mut wanted = o.wanted(&q).unwrap();
        let mut packets = vec![];
        while let Ok(Some(p)) = o.answer(&a, &mut wanted, &mut dice) {
            packets.push(p);
        }
        // The first of the parts, and the map if there is one.
        for p in
            packets.iter().enumerate().filter(|(i, p)| *i == 0 || p.packet().header.context == context::RESOURCE_MAP)
        {
            let mut out = [0; MTU];
            let is_map = p.1.packet().header.context == context::RESOURCE_MAP;
            let c = content(&mut b, p.1, &mut out);
            let _ = if is_map { i.more_map(c) } else { Ok(i.part(c)) };
        }
    };
    assert_eq!(end, Error::NoAnswer);
}

/// The receiver asks for the same parts for ever, to use up our airtime.
#[test]
fn a_receiver_that_never_has_enough() {
    let mut dice = Dice(15);
    let (mut a, mut b) = pair(&mut dice);
    let data = dice.vec(3_000);
    let (mut buf, mut room) = (vec![0; buffer_len(data.len())], vec![0; buffer_len(data.len())]);
    let mut o = Outgoing::new(&a, &[&data], Purpose::Data, &mut buf, &mut dice).unwrap();
    let (p, mut out) = (o.offer(&a, &mut dice).unwrap(), [0; MTU]);
    let offer = Offer::parse(content(&mut b, &p, &mut out)).unwrap();
    let mut i = Incoming::<7>::accept(&offer, &b, &mut room).unwrap();
    let q = i.request(&b, &mut dice).unwrap();
    let mut out = [0; MTU];
    let q = content(&mut a, &q, &mut out).to_vec();
    let mut sent = 0;
    let end = loop {
        let mut wanted = o.wanted(&q).unwrap();
        match o.answer(&a, &mut wanted, &mut dice) {
            Ok(Some(_)) => sent += 1,
            Ok(None) => panic!(),
            Err(e) => break e,
        }
        assert!(sent < 1_000, "{sent} packets for {} parts", o.parts());
    };
    assert_eq!(end, Error::NoAnswer);
    assert!(sent >= 4 * o.parts(), "enough for a bad line: {sent}");
}

/// A propagation node says that billions of messages wait.
#[test]
fn a_boastful_propagation_node() {
    let list = [&[0xdd, 0xff, 0xff, 0xff, 0xff][..], &[0xc4, 32], &[1; 32]].concat();
    let held = post::Held::parse(&list).unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held.ids().count(), 1);
}

#[test]
fn helpers_are_right() {
    // The example in Semtech's calculator: SF12, 125 kHz, 4/8, header and checksum, 255 bytes: about 14.1 s.
    let t = slowest_lora(255);
    assert!((13_000..15_000).contains(&t), "{t}");
    let mut dice = Dice(16);
    let mut n = us(&mut dice);
    let (l, i) = open(&mut n, 0, &mut dice).unwrap();
    assert_eq!(n.link(i).unwrap().id(), l.id());
    let q = Link::ask(&way(&Identity::generate(&mut dice), 1, None, &mut dice), keys(&mut dice), 0).unwrap().1;
    assert!(link_id(&Packet::parse(q.as_bytes()).unwrap()).is_ok());
}

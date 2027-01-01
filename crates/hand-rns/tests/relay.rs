//! Relays in a simulated network: channels of different speed, losses, loops.
//! Time is simulated, so hours pass in moments.

mod common;
use common::*;
use hand_rns::announce::{Announce, Contents};
use hand_rns::identity::{Identity, Receipt, prove};
use hand_rns::link::{self, State as LinkState, link_id};
use hand_rns::node::{Event, INTERFACES, Least, Node};
use hand_rns::packet::{Header, Kind, Packet, PacketBuf, To, address, context, name_hash};
use hand_rns::path::PathRequest;
use hand_rns::relay::{Handheld, Port, Rank, Relay, Share, Station, WAIT};
use hand_rns::stamp::{LinkKeys, Work};
use hand_rns::{Address, Error, MTU, Random};
use std::collections::{HashMap, VecDeque};

const FREE: Least = Least { announce: Work::NONE, path_request: Work::NONE };

/// A radio channel or a cable. Whoever is on it hears everybody else, one at a time.
struct Medium {
    bits_per_second: u64,
    /// One packet in this many does not reach a given listener. 0: all do.
    loss: usize,
    members: Vec<(usize, u8)>,
    under_way: Option<(u64, usize, Vec<u8>)>,
    /// Airtime used in ms: for announces, and in all.
    used: (u64, u64),
}

impl Medium {
    fn airtime(&self, bytes: usize) -> u64 {
        1 + bytes as u64 * 8_000 / self.bits_per_second
    }
}

struct Member {
    node: Node<64, 4, 1, 64>,
    relay: Option<Relay<48, 8, 32, 12, 256>>,
    out: [VecDeque<PacketBuf>; INTERFACES],
    /// Part of the airtime for announces, for each interface.
    share: [Share; INTERFACES],
    identity: Identity,
    receipts: Vec<Receipt>,
    /// What the application saw.
    data: Vec<Vec<u8>>,
    proofs: usize,
    opened: usize,
    link: usize,
    link_data: Vec<Vec<u8>>,
    link_proofs: Vec<[u8; 32]>,
}

struct Net {
    now: u64,
    dice: Dice,
    media: Vec<Medium>,
    all: Vec<Member>,
    /// Transmissions of each announce, by address and time.
    announced: HashMap<(Address, u64), usize>,
    clock: u64,
}

impl Net {
    fn new(seed: u64) -> Self {
        Self { now: 1, dice: Dice(seed), media: vec![], all: vec![], announced: HashMap::new(), clock: 1000 }
    }

    fn add(&mut self, relay: bool) -> usize {
        let identity = Identity::generate(&mut self.dice);
        let mut node = Node::new(identity.clone());
        node.least = [FREE; INTERFACES];
        node.serve(name_hash("test.node"), Some(Work::NONE)).unwrap();
        self.all.push(Member {
            node,
            relay: relay.then(|| Relay::new(self.dice.bytes())),
            out: Default::default(),
            share: [Share::new(2); INTERFACES],
            identity,
            receipts: vec![],
            data: vec![],
            proofs: 0,
            opened: 0,
            link: 0,
            link_data: vec![],
            link_proofs: vec![],
        });
        self.all.len() - 1
    }

    fn medium(&mut self, bits_per_second: u64, loss: usize, members: &[(usize, u8)]) -> usize {
        for &(n, port) in members {
            if let Some(r) = &mut self.all[n].relay {
                r.ports[usize::from(port)] = Some(Port::default());
            }
        }
        let members = members.to_vec();
        self.media.push(Medium { bits_per_second, loss, members, under_way: None, used: (0, 0) });
        self.media.len() - 1
    }

    fn address(&self, n: usize) -> Address {
        self.all[n].node.local(0).unwrap().address
    }

    fn send(&mut self, n: usize, port: u8, p: &PacketBuf) {
        let s = &mut self.all[n];
        match &mut s.relay {
            Some(r) => r.send(p, port, self.now),
            None => s.out[usize::from(port)].push_back(*p),
        }
    }

    fn announce(&mut self, n: usize, response: bool) {
        self.clock += 1;
        let c = Contents { name: name_hash("test.node"), ratchet: None, app_data: b"", stamp: None };
        let p = c.build(&self.all[n].identity, self.clock, response, &mut self.dice).unwrap();
        for port in 0..INTERFACES as u8 {
            if self.media.iter().any(|m| m.members.contains(&(n, port))) {
                self.send(n, port, &p);
            }
        }
    }

    fn data(&mut self, from: usize, to: usize, data: &[u8]) {
        let to = self.address(to);
        let s = &mut self.all[from];
        let (p, r) = s.node.send_to(&to, &[data], &mut self.dice).unwrap();
        s.receipts.push(r);
        let port = s.node.paths.get(&to).unwrap().interface;
        self.send(from, port, &p);
    }

    fn open(&mut self, from: usize, to: usize) {
        let to = self.address(to);
        let keys = LinkKeys::from_bytes(self.dice.bytes(), self.dice.bytes());
        let s = &mut self.all[from];
        let (i, p) = s.node.open_link(&to, keys, self.now).unwrap();
        s.link = i;
        let port = s.node.paths.get(&to).unwrap().interface;
        self.send(from, port, &p);
    }

    fn say(&mut self, n: usize, data: &[u8]) -> [u8; 32] {
        let s = &mut self.all[n];
        let l = s.node.link(s.link).unwrap();
        let (p, port) = (l.seal(context::NONE, &[data], &mut self.dice).unwrap(), l.interface);
        self.send(n, port, &p);
        p.hash()
    }

    fn deliver(&mut self, n: usize, port: u8, raw: &[u8]) {
        let (mut out, now) = ([0; MTU], self.now);
        let s = &mut self.all[n];
        let (event, reply) = match &mut s.relay {
            Some(r) => (r.receive(&mut s.node, raw, port, now, &mut self.dice, &mut out), None),
            None => match s.node.receive(raw, port, now, &mut self.dice, &mut out) {
                Ok((e, r)) => (Ok(e), r),
                Err(e) => (Err(e), None),
            },
        };
        let mut answers: Vec<_> = reply.into_iter().collect();
        let mut wanted = false;
        match event {
            Ok(Event::Data { data, hash, .. }) => {
                s.data.push(data.to_vec());
                answers.push(prove(&s.identity, &hash).unwrap());
            }
            Ok(Event::Proof(p)) => {
                let before = s.receipts.len();
                s.receipts.retain(|r| !r.confirmed_by(&p));
                s.proofs += before - s.receipts.len();
            }
            Ok(Event::Wanted(_)) => wanted = true,
            Ok(Event::Asked { link }) => s.link = link,
            Ok(Event::Link { link, event, packet }) => match event {
                link::Event::Opened => s.opened += 1,
                link::Event::Content { data, .. } => {
                    s.link_data.push(data.to_vec());
                    answers.push(s.node.link(link).unwrap().prove(&packet).unwrap());
                }
                link::Event::Proof(h) => s.link_proofs.push(h),
                _ => {}
            },
            _ => {}
        }
        answers.iter().for_each(|p| self.send(n, port, p));
        if wanted {
            self.announce(n, true);
        }
    }

    /// Lets this much time pass.
    fn run(&mut self, ms: u64) {
        let end = self.now + ms;
        while self.now < end {
            self.now += 5;
            for m in 0..self.media.len() {
                if self.media[m].under_way.as_ref().is_some_and(|(t, ..)| *t <= self.now) {
                    let (_, from, raw) = self.media[m].under_way.take().unwrap();
                    for (n, port) in self.media[m].members.clone() {
                        let lost = self.media[m].loss > 0 && self.dice.below(self.media[m].loss) == 0;
                        if n != from && !lost {
                            self.deliver(n, port, &raw);
                        }
                    }
                }
                if self.media[m].under_way.is_none() {
                    self.transmit(m);
                }
            }
            if self.now.is_multiple_of(1_000) || self.now % 1_000 < 5 {
                for n in 0..self.all.len() {
                    while let Some((i, _, p)) = self.all[n].node.due(self.now) {
                        let port = self.all[n].node.link(i).unwrap().interface;
                        p.iter().for_each(|p| self.send(n, port, p));
                    }
                }
            }
        }
    }

    fn transmit(&mut self, m: usize) {
        let first = self.dice.below(self.media[m].members.len());
        for k in 0..self.media[m].members.len() {
            let (n, port) = self.media[m].members[(first + k) % self.media[m].members.len()];
            let (s, now) = (&mut self.all[n], self.now);
            let share = &mut s.share[usize::from(port)];
            let least = if share.open(now) { Rank::Announce } else { Rank::Path };
            let next = match &mut s.relay {
                Some(r) => {
                    let ready = r.ready_at(port, least);
                    let next = r.next(port, least, now);
                    assert_eq!(next.is_some(), ready.is_some_and(|t| t <= now), "ready_at tells what next does");
                    next
                }
                None => s.out[usize::from(port)].pop_front().map(|p| (p, Rank::of(&p.packet()))),
            };
            let Some((p, rank)) = next else { continue };
            let time = self.media[m].airtime(p.as_bytes().len());
            let used = &mut self.media[m].used;
            used.1 += time;
            if rank == Rank::Announce {
                share.used(time, now);
                used.0 += time;
            }
            if let Ok(a) = Announce::read(&p.packet()) {
                *self.announced.entry((a.address, a.time)).or_default() += 1;
            }
            self.media[m].under_way = Some((now + time, n, p.as_bytes().to_vec()));
            return;
        }
    }
}

const LORA: u64 = 5_000;
const WIFI: u64 = 10_000_000;

/// Six relays in a ring with a short cut, two slow channels among them, two end devices, losses everywhere.
fn ring(seed: u64, loss: usize) -> (Net, usize, usize) {
    let mut n = Net::new(seed);
    let r: Vec<_> = (0..6).map(|_| n.add(true)).collect();
    let (a, b) = (n.add(false), n.add(false));
    n.medium(WIFI, loss, &[(r[0], 0), (r[1], 0)]);
    n.medium(LORA, loss, &[(r[1], 1), (r[2], 0), (r[3], 0)]);
    n.medium(WIFI, loss, &[(r[3], 1), (r[4], 0)]);
    n.medium(LORA, loss, &[(r[4], 1), (r[5], 0)]);
    n.medium(WIFI, loss, &[(r[5], 1), (r[0], 1)]);
    n.medium(WIFI, loss, &[(r[0], 2), (r[3], 2)]);
    n.medium(LORA, loss, &[(a, 0), (r[1], 2)]);
    n.medium(WIFI, loss, &[(b, 0), (r[4], 2)]);
    // These channels are slow for their many announces, and the test is not about the share.
    n.all.iter_mut().for_each(|s| s.share = [Share::new(20); INTERFACES]);
    (n, a, b)
}

#[test]
fn loops_and_losses() {
    for seed in 1..=3 {
        let (mut n, a, b) = ring(seed, 8);
        let everybody: Vec<_> = (0..8).collect();
        // Announces get lost, so there are a few rounds, as in life.
        for _ in 0..4 {
            everybody.iter().for_each(|&i| n.announce(i, false));
            n.run(120_000);
        }
        for &i in &everybody {
            for &j in everybody.iter().filter(|&&j| j != i) {
                let path = n.all[i].node.paths.get(&n.address(j));
                assert!(path.is_some_and(|p| p.hops <= 8), "seed {seed}: {i} does not know {j}");
            }
        }
        // Each relay repeats on at most three interfaces, at most twice, however many loops there are.
        let most = n.announced.values().max().unwrap();
        assert!(*most <= 2 + 6 * 3 * 2, "seed {seed}: one announce was sent {most} times");

        // Single packets, repeated by the sender until confirmed.
        for (from, to) in [(a, b), (b, a)] {
            for i in 0..10u8 {
                let (before, mut tries) = (n.all[from].proofs, 0);
                while n.all[from].proofs == before {
                    tries += 1;
                    assert!(tries < 25, "seed {seed}: no way from {from} to {to}");
                    n.data(from, to, &[i]);
                    n.run(4_000);
                }
                assert!(n.all[to].data.contains(&vec![i]));
            }
        }

        // A link, and data both ways.
        while n.all[a].opened == 0 || n.all[b].opened == 0 {
            n.open(a, b);
            // Until it is open or given up.
            n.run(60_000);
            assert!(n.now < 3_000_000, "seed {seed}: no link");
        }
        for (from, to) in [(a, b), (b, a)] {
            for i in 0..10u8 {
                let mut tries = 0;
                loop {
                    tries += 1;
                    assert!(tries < 25, "seed {seed}: nothing gets through the link");
                    let hash = n.say(from, &[i; 100]);
                    n.run(4_000);
                    if n.all[from].link_proofs.contains(&hash) {
                        break;
                    }
                }
                assert!(n.all[to].link_data.contains(&vec![i; 100]));
            }
        }
        assert!(n.all.iter().filter_map(|s| s.relay.as_ref()).any(|r| r.links() > 0));

        // Nothing goes round for ever.
        n.run(60_000);
        for s in &n.all[..6] {
            let r = s.relay.as_ref().unwrap();
            assert!((0..3).all(|p| r.ready_at(p, Rank::Path).is_none()));
        }
    }
}

#[test]
fn a_broken_way_is_replaced() {
    let (mut n, a, b) = ring(77, 0);
    n.announce(b, false);
    n.run(60_000);
    n.data(a, b, b"one");
    n.run(5_000);
    assert_eq!(n.all[a].proofs, 1);
    // The short cut falls out. The next announce finds the way round.
    n.media[5].members.clear();
    n.media[5].members.push((0, 2));
    let before = n.all[a].node.paths.get(&n.address(b)).unwrap().hops;
    n.announce(b, false);
    n.run(60_000);
    n.data(a, b, b"two");
    n.run(5_000);
    assert_eq!((n.all[a].proofs, n.all[b].data.len()), (2, 2), "{before} hops before");
}

/// A large fast network behind one relay, and a slow radio with a few neighbours in front.
#[test]
fn a_slow_radio_is_not_flooded() {
    let mut n = Net::new(5);
    let relay = n.add(true);
    let (pocket, server) = (n.add(false), n.add(false));
    let radio = n.medium(1_200, 0, &[(pocket, 0), (relay, 0)]);
    n.medium(WIFI, 0, &[(server, 0), (relay, 1)]);
    let crowd: Vec<_> = (0..100).map(|_| Identity::generate(&mut n.dice)).collect();
    n.announce(pocket, false);
    n.announce(server, false);
    n.run(30_000);
    // The far side has a single interface and a small table. It marks its contacts, as an application would.
    let contact = n.address(pocket);
    n.all[server].node.paths.get_mut(&contact).unwrap().keep = true;
    let start = (n.now, n.media[radio].used);
    let mut waits = vec![];
    let mut far = 0;
    for round in 0..40u64 {
        // 100 destinations from 5 hops away, every 30 seconds.
        for (i, who) in crowd.iter().enumerate() {
            let c = Contents { name: name_hash("crowd"), ratchet: None, app_data: &[7; 40], stamp: None };
            let p = c.build(who, 10_000 + round, false, &mut n.dice).unwrap();
            let mut raw = p.as_bytes().to_vec();
            raw[1] = 4;
            n.deliver(relay, 1, &raw);
            far += 1;
            if i % 20 == 19 {
                n.run(1_000);
            }
        }
        if round % 10 == 5 {
            // The neighbour is still known, and is reached without waiting for all that.
            let sent = n.now;
            let before = n.all[server].proofs;
            n.data(server, pocket, &[round as u8; 50]);
            while n.all[server].proofs == before {
                n.run(100);
                assert!(n.now - sent < 10_000, "no confirmation");
            }
            waits.push(n.now - sent);
        }
        n.run(25_000);
    }
    let (time, used) = (n.now - start.0, n.media[radio].used.0 - start.1.0);
    assert_eq!(far, 4_000);
    // 2 %, and at most one announce more.
    assert!(used * 50 <= time + 50 * 3_000, "announces took {used} of {time} ms");
    assert!(used * 60 >= time, "but the share is used: {used} of {time} ms");
    assert!(waits.iter().all(|w| *w < 6_000), "{waits:?}");
}

/// Announces from near by go first, and hurried ones last.
#[test]
fn order_of_announces() {
    let mut dice = Dice(8);
    let mut node = Node::<8, 1, 1, 8>::new(Identity::generate(&mut dice));
    node.least = [FREE; INTERFACES];
    let mut r = Relay::<4, 1, 1, 1, 8>::new([9; 16]);
    r.ports[0] = Some(Port::default());
    let mut out = [0; MTU];
    let mut heard = |r: &mut Relay<4, 1, 1, 1, 8>, who: u8, time: u64, hops: u8, now: u64| {
        let i = Identity::from_bytes(&[who; 64]);
        let c = Contents { name: name_hash("x"), ratchet: None, app_data: &[who], stamp: None };
        let mut p = c.build(&i, time, false, &mut dice).unwrap().as_bytes().to_vec();
        p[1] = hops;
        r.receive(&mut node, &p, 0, now, &mut dice, &mut out).unwrap();
    };
    let order = |r: &mut Relay<4, 1, 1, 1, 8>, now: u64| {
        let all = std::iter::from_fn(|| r.next(0, Rank::Announce, now));
        all.map(|(p, _)| (Announce::parse(&p.packet()).unwrap().app_data[0], p.packet().header.hops))
            .collect::<Vec<_>>()
    };
    for (who, hops) in [(1, 7), (2, 3), (3, 0), (4, 5)] {
        heard(&mut r, who, 100, hops, 10);
    }
    assert_eq!(order(&mut r, 2_000), [(3, 1), (2, 4), (4, 6), (1, 8)]);
    // The second time, unless somebody passed it on.
    let mut echo = Contents { name: name_hash("x"), ratchet: None, app_data: &[3], stamp: None }
        .build(&Identity::from_bytes(&[3; 64]), 100, false, &mut Dice(1))
        .unwrap()
        .as_bytes()
        .to_vec();
    echo[1] = 2;
    let (mut n2, mut out2) = (Node::<1, 1, 1, 1>::new(Identity::from_bytes(&[1; 64])), [0; MTU]);
    let _ = r.receive(&mut n2, &echo, 0, 3_000, &mut Dice(2), &mut out2);
    assert_eq!(order(&mut r, 7_000), []);
    assert_eq!(order(&mut r, 8_001), [(2, 4), (4, 6), (1, 8)]);
    assert_eq!(order(&mut r, 50_000), []);
    // 3 is near but announces again and again before its turn. The full table loses the farthest.
    for t in 0..5 {
        heard(&mut r, 3, 200 + t, 0, 60_000 + t);
    }
    heard(&mut r, 1, 200, 7, 60_010);
    heard(&mut r, 2, 200, 3, 60_010);
    heard(&mut r, 4, 200, 5, 60_010);
    heard(&mut r, 5, 200, 6, 60_010);
    assert_eq!(order(&mut r, 62_000), [(2, 4), (4, 6), (5, 7), (1, 8)]);
}

#[test]
fn rate_of_announces() {
    let mut dice = Dice(8);
    let mut node = Node::<8, 1, 1, 8>::new(Identity::generate(&mut dice));
    node.least = [FREE; INTERFACES];
    let mut r = Relay::<4, 1, 1, 1, 8>::new([9; 16]);
    r.ports[0] = Some(Port { every: 3_600_000, grace: 2, ..Port::default() });
    r.ports[1] = Some(Port::default());
    r.ports[2] = Some(Port { announces: false, ..Port::default() });
    let mut sent = vec![];
    for minute in 0..200u64 {
        let c = Contents { name: name_hash("x"), ratchet: None, app_data: &[], stamp: None };
        let p = c.build(&Identity::from_bytes(&[3; 64]), 100 + minute, false, &mut dice).unwrap();
        let (now, mut out) = (minute * 60_000, [0; MTU]);
        r.receive(&mut node, p.as_bytes(), 0, now, &mut dice, &mut out).unwrap();
        if let Some((p, _)) = r.next(1, Rank::Announce, now + 2_000) {
            sent.push((minute, Announce::parse(&p.packet()).unwrap().time));
        }
        assert!(r.next(2, Rank::Announce, now + 2_000).is_none(), "this interface is to be quiet");
    }
    let minutes: Vec<_> = sent.iter().map(|(m, _)| *m).collect();
    // Three at once, then one an hour, counted from the last that was carried on.
    assert_eq!(minutes, [0, 1, 2, 62, 122, 182]);
    assert!(sent.iter().all(|(m, t)| *t == 100 + m));
}

/// A question for a path reaches those who know, and the answer only those who asked.
#[test]
fn questions_are_passed_on() {
    let mut n = Net::new(3);
    let (r1, r2) = (n.add(true), n.add(true));
    let (a, b, c) = (n.add(false), n.add(false), n.add(false));
    n.medium(LORA, 0, &[(a, 0), (r1, 0)]);
    n.medium(WIFI, 0, &[(r1, 1), (r2, 0)]);
    n.medium(WIFI, 0, &[(r2, 1), (b, 0)]);
    n.medium(WIFI, 0, &[(r1, 2), (c, 0)]);
    for (r, port) in [(r1, 0), (r2, 0)] {
        n.all[r].relay.as_mut().unwrap().ports[port].as_mut().unwrap().search = true;
    }
    let to = n.address(b);
    let ask = |n: &mut Net| {
        let p = PathRequest { wanted: to, from: n.dice.bytes(), tag: n.dice.bytes(), stamp: [0; 14] }.build().unwrap();
        n.send(a, 0, &p);
        n.run(3_000);
        p
    };
    // b has never announced itself. The question goes all the way.
    let p = ask(&mut n);
    assert_eq!(n.all[a].node.paths.get(&to).map(|p| p.hops), Some(3));
    assert!(n.all[c].node.paths.get(&to).is_none(), "nobody asked there");
    n.data(a, b, b"found");
    n.run(3_000);
    assert_eq!(n.all[a].proofs, 1);
    // Next time the first relay knows. The same question once more has no effect.
    let used = n.media[2].used.1;
    n.all[a].node.paths.forget(&to);
    n.send(a, 0, &p);
    n.run(3_000);
    assert!(n.all[a].node.paths.get(&to).is_none());
    ask(&mut n);
    assert_eq!(n.all[a].node.paths.get(&to).map(|p| p.hops), Some(3));
    assert_eq!(n.media[2].used.1, used);
    // The relay that leads there is not told that the way is through us.
    let id = *n.all[r2].relay.as_ref().unwrap().id();
    let p = PathRequest { wanted: to, from: id, tag: [5; 16], stamp: [0; 14] }.build().unwrap();
    n.deliver(r1, 1, p.as_bytes());
    assert!(n.all[r1].relay.as_ref().unwrap().ready_at(1, Rank::Path).is_none());
}

/// Everybody on one radio channel, in a row of which each hears only the next.
/// Whoever sends hears the repetition of its own words, which look like the other side's.
#[test]
fn echoes_on_one_channel() {
    for relays in 1..=4 {
        let mut n = Net::new(40 + relays as u64);
        let a = n.add(false);
        let r: Vec<_> = (0..relays).map(|_| n.add(true)).collect();
        let b = n.add(false);
        let row: Vec<_> = [a].into_iter().chain(r).chain([b]).collect();
        // One medium for each pair of neighbours, all of them fed by the same interface.
        for w in row.windows(2) {
            n.medium(LORA, 0, &[(w[0], 0), (w[1], 0)]);
        }
        let mut on_air = 0;
        let mut air = |n: &mut Net, ms: u64| {
            let end = n.now + ms;
            while n.now < end {
                n.now += 20;
                for k in 0..row.len() {
                    let (s, now) = (&mut n.all[row[k]], n.now);
                    let next = match &mut s.relay {
                        Some(r) => r.next(0, Rank::Announce, now).map(|p| p.0),
                        None => s.out[0].pop_front(),
                    };
                    let Some(p) = next else { continue };
                    on_air += 1;
                    for near in [k.checked_sub(1), Some(k + 1).filter(|k| *k < row.len())].into_iter().flatten() {
                        n.deliver(row[near], 0, p.as_bytes());
                    }
                }
            }
            std::mem::take(&mut on_air)
        };
        n.announce(b, false);
        air(&mut n, 20_000);
        n.open(a, b);
        assert_eq!(air(&mut n, 2_000), 3 * (relays + 1), "request, proof and round-trip time");
        assert_eq!((n.all[a].opened, n.all[b].opened), (1, 1));
        n.say(a, b"from a");
        assert_eq!(air(&mut n, 1_000), 2 * (relays + 1), "with {relays} relays");
        n.say(b, b"from b");
        assert_eq!(air(&mut n, 1_000), 2 * (relays + 1));
        assert_eq!(n.all[a].link_data, [b"from b"]);
        assert_eq!(n.all[b].link_data, [b"from a"]);
        // An echo is no sign of life.
        let (link, now) = (n.all[a].link, n.now);
        let p = n.all[a].node.link(link).unwrap().keep_alive().unwrap();
        let mut out = [0; MTU];
        n.all[a].node.receive(p.as_bytes(), 0, now + 9_000, &mut Dice(1), &mut out).unwrap();
        assert_eq!(n.all[a].node.link(link).unwrap().due(now + 60_000), link::Due::Dead);
    }
}

/// Two relays that each believe the other leads there, as can happen after losses.
#[test]
fn a_packet_in_circles() {
    let mut n = Net::new(9);
    let (r1, r2) = (n.add(true), n.add(true));
    let far = Identity::generate(&mut n.dice);
    n.medium(WIFI, 0, &[(r1, 0), (r2, 0)]);
    let ids = [r1, r2].map(|r| *n.all[r].relay.as_ref().unwrap().id());
    let name = name_hash("x");
    let c = Contents { name, ratchet: None, app_data: &[], stamp: None };
    let p = c.build(&far, 5, false, &mut n.dice).unwrap();
    for (r, other) in [(r1, ids[1]), (r2, ids[0])] {
        let mut h = p.packet().header;
        (h.via, h.hops) = (Some(other), 1);
        n.deliver(r, 0, PacketBuf::with(&h, &[p.packet().data]).unwrap().as_bytes());
    }
    n.run(20_000);
    let before = n.media[0].used.1;
    let mut h = Header::new(Kind::Data, To::Single, address(&name, &far.hash()), 0);
    h.via = Some(ids[0]);
    let lost = PacketBuf::with(&h, &[&[1; 100]]).unwrap();
    n.deliver(r1, 0, lost.as_bytes());
    n.run(5_000);
    let one = n.media[0].airtime(lost.as_bytes().len());
    assert_eq!(n.media[0].used.1 - before, 2 * one, "there and back, and no further");
}

fn packet(address: u8, context: u8, len: usize) -> PacketBuf {
    PacketBuf::with(&Header::new(Kind::Data, To::Single, [address; 16], context), &[&vec![address; len]]).unwrap()
}

#[test]
fn what_is_dropped() {
    let mut r = Relay::<1, 1, 1, 4, 8>::new([9; 16]);
    (r.ports[0], r.ports[1]) = (Some(Port::default()), Some(Port::default()));
    let first = |r: &mut Relay<1, 1, 1, 4, 8>, port: u8, now: u64| {
        r.next(port, Rank::Announce, now).map(|(p, _)| p.packet().header.address[0])
    };
    for i in 1..=6 {
        r.send(&packet(i, 0, 400), 0, 0);
    }
    r.send(&packet(1, 0, 400), 0, 0);
    // The slow interface is full with four, and a repeated packet was not queued twice. The other gets room.
    r.send(&packet(7, 0, 10), 1, 0);
    let proof = PacketBuf::with(&Header::new(Kind::Proof, To::Single, [8; 16], 0), &[&[0; 64]]).unwrap();
    r.send(&proof, 0, 0);
    assert_eq!(r.counts().dropped, 4);
    assert_eq!(first(&mut r, 1, 0), Some(7));
    assert_eq!([0; 4].map(|_| first(&mut r, 0, 0)), [Some(8), Some(1), Some(2), None]);
    // What waited too long is of no use.
    r.send(&packet(1, 0, 400), 0, 0);
    assert_eq!(r.ready_at(0, Rank::Data), Some(0));
    assert_eq!(first(&mut r, 0, WAIT + 1), None);
    assert_eq!(r.counts().late, 1);
    // An interface that does not exist takes nothing.
    r.send(&packet(1, 0, 400), 5, 0);
    r.send(&packet(1, 0, 400), 200, 0);
    assert!(r.next(200, Rank::Announce, 0).is_none());
}

/// Links are only carried if the destination agrees, and only with the work it asks for.
#[test]
fn refused_links() {
    let mut dice = Dice(4);
    let theirs = Identity::generate(&mut dice);
    let mut node = Node::<2, 1, 1, 8>::new(Identity::generate(&mut dice));
    node.least = [FREE; INTERFACES];
    let mut r = Relay::<2, 1, 4, 4, 16>::new([9; 16]);
    (r.ports[0], r.ports[1]) = (Some(Port::default()), Some(Port::default()));
    let mut out = [0; MTU];
    let stamp = hand_rns::announce::Stamp { bytes: [0; 14], link_cost: Work::whole(6) };
    let name = name_hash("x");
    let c = Contents { name, ratchet: None, app_data: &[], stamp: Some(stamp) };
    let p = c.build(&theirs, 5, false, &mut dice).unwrap();
    r.receive(&mut node, p.as_bytes(), 1, 0, &mut dice, &mut out).unwrap();
    let to = address(&name, &theirs.hash());

    let mut path = *node.paths.get(&to).unwrap();
    (path.hops, path.via) = (2, Some([9; 16]));
    let mut asked = 0;
    let (mut link, request) = loop {
        let (l, q) = link::Link::ask(&path, LinkKeys::from_bytes(dice.bytes(), dice.bytes()), 0).unwrap();
        let mut out = [0; MTU];
        match r.receive(&mut node, q.as_bytes(), 0, 0, &mut dice, &mut out) {
            Err(e) => assert_eq!(e, Error::Stamp),
            Ok(_) => break (l, q),
        }
        asked += 1;
    };
    assert!(asked > 0 && r.counts().refused == asked);
    let (passed, _) = r.next(1, Rank::Data, 0).unwrap();
    assert_eq!((passed.packet().header.hops, passed.packet().header.via), (1, None));
    assert_eq!(link_id(&passed.packet()), link_id(&request.packet()));

    // Somebody else answers in the destination's place.
    let mallory = Identity::generate(&mut dice);
    let (_, forged) = link::Link::answer(&passed.packet(), &mallory, Work::NONE, 0, 0, &mut dice).unwrap();
    let mut out = [0; MTU];
    assert!(matches!(r.receive(&mut node, forged.as_bytes(), 1, 0, &mut dice, &mut out), Err(Error::Forged)));
    let early = PacketBuf::with(&Header::new(Kind::Data, To::Link, link.id(), 0), &[&[0; 64]]).unwrap();
    let mut out = [0; MTU];
    assert!(r.receive(&mut node, early.as_bytes(), 0, 0, &mut dice, &mut out).is_err());
    assert!(r.links() == 0 && r.next(0, Rank::Data, 0).is_none());
    let (_, proof) = link::Link::answer(&passed.packet(), &theirs, Work::whole(6), 0, 0, &mut dice).unwrap();
    let mut out = [0; MTU];
    r.receive(&mut node, proof.as_bytes(), 1, 0, &mut dice, &mut out).unwrap();
    let (back, _) = r.next(0, Rank::Data, 0).unwrap();
    let mut out = [0; MTU];
    assert_eq!(link.receive(&back.packet(), 5, &mut out), Ok(link::Event::Opened));
    assert_eq!((r.links(), link.state()), (1, LinkState::Open));

    // The table has room for one. It is not given up while in use, but after five idle minutes.
    let mut ask = |r: &mut Relay<2, 1, 4, 4, 16>, dice: &mut Dice, now: u64| {
        loop {
            let q = link::Link::ask(&path, LinkKeys::from_bytes(dice.bytes(), dice.bytes()), 0).unwrap().1;
            let mut out = [0; MTU];
            match r.receive(&mut node, q.as_bytes(), 0, now, dice, &mut out) {
                Err(Error::Stamp) => {}
                Err(e) => return Err(e),
                Ok(_) => return Ok(()),
            }
        }
    };
    assert_eq!(ask(&mut r, &mut dice, 299_000), Err(Error::Full));
    assert_eq!(ask(&mut r, &mut dice, 301_000), Ok(()));
}

/// Damaged and random packets must not bring a relay down.
#[test]
fn damage() {
    let mut dice = Dice(21);
    let sound: Vec<Vec<u8>> = include_str!("vectors.txt")
        .lines()
        .filter(|l| !l.starts_with(['#', 'i', 'b']))
        .map(|l| unhex(l.split(' ').nth(1).unwrap()))
        .collect();
    let mut node = Node::<4, 1, 1, 8>::new(Identity::generate(&mut dice));
    node.least = [FREE; INTERFACES];
    let mut r = Relay::<2, 2, 2, 3, 8>::new([9; 16]);
    r.ports = [Some(Port { search: true, every: 5, ..Port::default() }); INTERFACES];
    for now in 0..60_000 {
        let mut b = sound[dice.below(sound.len())].clone();
        if dice.below(2) == 0 && b[0] & 0x43 != 1 {
            // As if it were sent by way of this relay.
            b[0] |= 0x50;
            b.splice(2..2, [9; 16]);
        }
        for _ in 0..dice.below(3) {
            let i = dice.below(b.len());
            b[i] = dice.next() as u8;
        }
        if dice.below(4) == 0 {
            b.truncate(1 + dice.below(b.len()));
        }
        b.truncate(MTU + 20);
        let mut out = [0; MTU];
        let _ = r.receive(&mut node, &b, dice.next() as u8, now, &mut dice, &mut out);
        if let Some((p, _)) = r.next(dice.next() as u8 % 9, Rank::Announce, now) {
            assert!(Packet::parse(p.as_bytes()).is_ok());
        }
    }
    assert!(r.counts().sent > 50, "{:?}", r.counts());
}

/// Sizes promised in the documentation.
#[test]
fn sizes() {
    let (small, large) = (size_of::<Handheld>(), size_of::<Station>());
    println!("handheld {small}, station {large}");
    assert!(small <= 17_000 && large <= 168_000);
    let none = size_of::<Relay<0, 0, 0, 0, 0>>();
    let each = [
        size_of::<Relay<1, 0, 0, 0, 0>>(),
        size_of::<Relay<0, 1, 0, 0, 0>>(),
        size_of::<Relay<0, 0, 1, 0, 0>>(),
        size_of::<Relay<0, 0, 0, 1, 0>>(),
    ];
    // In 32 bits without the gaps that a PC leaves beside numbers of 64.
    let wanted = if cfg!(target_pointer_width = "64") { [552, 72, 40, 520] } else { [544, 72, 32, 516] };
    assert_eq!(each.map(|s| s - none), wanted);
}

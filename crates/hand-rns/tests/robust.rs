//! Without the reference program: formulas against a second version, damaged
//! input, and two sides talking over a bad line.

mod common;
use common::*;
use hand_rns::announce::{Announce, Contents, MAX_APP_DATA, Stamp};
use hand_rns::channel::{Channel, MAX_MESSAGE, Piece};
use hand_rns::crypto::{open, seal, token_len};
use hand_rns::frame::{Decoder, Framing};
use hand_rns::identity::{Identity, Public};
use hand_rns::link::{Due, Event, Link, State};
use hand_rns::msgpack::Reader;
use hand_rns::node::{INTERFACES, Least, Node};
use hand_rns::packet::{Header, Kind, Packet, PacketBuf, To, context, name_hash};
use hand_rns::path::{Learned, PathRequest, PathTable};
use hand_rns::request::{Request, Response};
use hand_rns::resource::{Incoming, Offer, Outgoing, Progress, Purpose, Space, buffer_len};
use hand_rns::stamp::{Job, LinkSearch, Search, Sha256, Software, Work, check};
use hand_rns::{Error, MTU, Random, bunzip, lxmf, post};

#[test]
fn work_is_a_logarithm() {
    let mut dice = Dice(3);
    for i in 0..20_000 {
        let mut h: [u8; 32] = dice.bytes();
        h[..i % 20].fill(0);
        let zeros = h.iter().take_while(|b| **b == 0).count();
        let head = u64::from_be_bytes(core::array::from_fn(|i| h[zeros + i])) as f64;
        let want = (zeros as f64 * 8.0 + 64.0 - head.log2()) * 256.0;
        let got = Work::of(&h).0;
        // Equal, unless the exact value is so close to a step that f64 cannot tell.
        assert!(got == want.floor() as u16 || (want - want.round()).abs() < 1e-9, "{h:02x?} {got} {want}");
    }
    let mut h = [0; 32];
    h[1] = 0x80;
    assert_eq!(Work::of(&h), Work::whole(9), "a power of two has no remainder");
    assert_eq!(Work::of(&[0xff; 32]).0, 0);
    assert_eq!(Work::of(&[0; 32]), Work(u16::MAX));
}

#[test]
fn stamps() {
    let mut dice = Dice(4);
    let least = Work(8 * 256 + 77);
    let s = Search::<14>::new(&[b"about", b"this"], least, &mut dice).run();
    assert_eq!(check(&[b"aboutthis"], &s, least), Ok(()));
    assert_eq!(check(&[b"about"], &s, Work::whole(20)), Err(Error::Stamp));
}

/// The search builds its own blocks. It must find what trying one by one finds, wherever the stamp falls.
#[test]
fn searches_against_the_slow_way() {
    fn compare<const N: usize>(dice: &mut Dice) {
        for len in 0..=96 {
            let about = dice.vec(len);
            let least = Work(4 * 256 + dice.below(600) as u16);
            let job = Job::<N>::new(&[&about[..len / 3], &about[len / 3..]], least, dice);
            // Put away and brought back half way.
            let mut search = Search::from(job);
            let mut found = search.step(7);
            if found.is_none() {
                let written = search.job().to_bytes();
                assert_eq!(Job::<N>::from_bytes(&written), Ok(search.job()));
                found = Some(Search::from(Job::<N>::from_bytes(&written).unwrap()).run());
            }
            let found = found.unwrap();
            assert!(job.accepts(&found));
            let mut slow: [u8; N] = core::array::from_fn(|i| job.to_bytes()[100 + i]);
            while check(&[&about], &slow, least).is_err() {
                let next = u64::from_be_bytes(*slow.last_chunk().unwrap()).wrapping_add(1);
                *slow.last_chunk_mut().unwrap() = next.to_be_bytes();
            }
            assert_eq!(found, slow, "{len} bytes and {N}");
            assert_ne!(job.elsewhere(dice), job);
        }
    }
    let mut dice = Dice(40);
    compare::<8>(&mut dice);
    compare::<14>(&mut dice);
    compare::<16>(&mut dice);
    compare::<32>(&mut dice);
    let job = Job::<14>::new(&[&[0; 32]], Work::PATH_REQUEST, &mut dice);
    assert_eq!(Job::<16>::from_bytes(&job.to_bytes()), Err(Error::Malformed));

    /// Stands in for a hash unit.
    struct Unit(u32);
    impl Sha256 for Unit {
        fn compress(&mut self, state: &mut [u32; 8], block: &[u8; 64]) {
            self.0 += 1;
            Software.compress(state, block);
        }
    }
    // One block for announces, path requests and messages, two for what goes to a propagation node.
    let mut unit = Unit(0);
    for (about, blocks) in [(90, 1), (32, 1)] {
        let mut s = Search::<14>::new(&[&vec![1; about]], Work::whole(60), &mut dice);
        assert_eq!((s.job().blocks(), s.step_with(&mut unit, 100)), (blocks, None));
    }
    assert_eq!((Job::<{ lxmf::STAMP }>::new(&[&[0; 32]], Work::NONE, &mut dice).blocks(), unit.0), (1, 200));
    assert_eq!(Job::<{ hand_rns::post::STAMP }>::new(&[&[0; 32]], Work::NONE, &mut dice).blocks(), 2);
}

#[test]
fn packets_of_all_kinds() {
    for bits in 0..64u8 {
        let kind = [Kind::Data, Kind::Announce, Kind::LinkRequest, Kind::Proof][usize::from(bits & 3)];
        let to = [To::Single, To::Group, To::Plain, To::Link][usize::from(bits >> 2 & 3)];
        let via = (bits & 16 != 0).then_some([7; 16]);
        let h = Header { kind, to, flag: bits & 32 != 0, hops: bits, via, address: [9; 16], context: bits };
        let p = PacketBuf::with(&h, &[b"da", b"ta"]).unwrap();
        assert_eq!(p.packet().header, h);
        assert_eq!(p.packet().data, b"data");
        // The route changes on the way, the hash does not.
        let direct = p.route(None).unwrap();
        assert_eq!(direct.hash(), p.hash());
        assert_eq!(direct.route(via).unwrap().as_bytes()[2..], p.as_bytes()[2..]);
    }
    assert!(PacketBuf::with(&Header::new(Kind::Data, To::Plain, [0; 16], 0), &[&[0; 482]]).is_err());
    assert_eq!(Packet::parse(&[0x80; 30]).unwrap_err(), Error::Unsupported);
}

#[test]
fn tokens() {
    let (mut dice, mut buf, mut out) = (Dice(5), [0; 200], [0; 200]);
    let key = dice.bytes();
    for n in 0..100 {
        let data = dice.vec(n);
        let len = seal(&key, &mut dice, &[&data[..n / 3], &data[n / 3..]], &mut buf).unwrap();
        assert_eq!(len, token_len(n));
        assert_eq!(open(&key, &buf[..len], &mut out).unwrap(), data);
        let i = dice.below(len);
        buf[i] ^= 1 << dice.below(8);
        assert_eq!(open(&key, &buf[..len], &mut out), Err(Error::Forged));
    }
}

#[test]
fn framing() {
    let mut dice = Dice(6);
    for f in [Framing::Hdlc, Framing::Kiss] {
        let mut d = Decoder::new(f);
        for _ in 0..2_000 {
            let n = 1 + dice.below(MTU);
            // Mostly bytes that need escapes.
            let p: Vec<u8> = (0..n).map(|_| [0x7e, 0x7d, 0xc0, 0xdb, 0x5e, 0xdd, 0, 1][dice.below(8)]).collect();
            let mut line = f.encode(&p).collect::<Vec<_>>();
            let damaged = dice.below(4) == 0;
            if damaged {
                let i = dice.below(line.len());
                line[i] ^= 1 << dice.below(8);
            }
            for b in line {
                if let Some(got) = d.push(b) {
                    assert!(got.len() <= MTU + 1);
                    assert!(damaged || got == p);
                }
            }
            // After any damage the next whole frame comes through.
            let last = f.encode(b"sound").filter_map(|b| d.push(b).map(<[u8]>::to_vec)).last();
            assert_eq!(last.unwrap(), b"sound");
        }
    }
}

fn announce(i: &Identity, time: u64, app_data: &[u8], dice: &mut Dice) -> PacketBuf {
    let stamp = Some(Stamp { bytes: [1; 14], link_cost: Work::whole(2) });
    let c = Contents { name: name_hash("a.b"), ratchet: Some([9; 32]), app_data, stamp };
    c.build(i, time, false, dice).unwrap()
}

#[test]
fn path_table() {
    let mut dice = Dice(8);
    let who: Vec<_> = (0..4).map(|_| Identity::generate(&mut dice)).collect();
    let mut t = PathTable::<3>::new();
    let mut learn = |t: &mut PathTable<3>, i: usize, time, now, hops: u8| {
        let mut raw = announce(&who[i], time, b"", &mut dice).as_bytes().to_vec();
        raw[1] = hops;
        let a = Announce::parse(&Packet::parse(&raw).unwrap()).unwrap();
        (t.learn(&a, 0, now), a.address)
    };
    let (_, first) = learn(&mut t, 0, 10, 1, 3);
    t.get_mut(&first).unwrap().keep = true;
    assert_eq!(learn(&mut t, 0, 10, 2, 0).0, Learned::Stale);
    assert_eq!(learn(&mut t, 0, 9, 2, 0).0, Learned::Stale);
    assert_eq!(t.get(&first).unwrap().hops, 4);
    assert_eq!(learn(&mut t, 0, 11, 2, 7).0, Learned::Updated);
    assert!(t.get(&first).unwrap().keep);
    let (_, second) = learn(&mut t, 1, 1, 3, 0);
    learn(&mut t, 2, 1, 4, 0);
    // Full: the one heard longest ago goes, but not the one to keep.
    assert_eq!(learn(&mut t, 3, 1, 5, 0).0, Learned::New);
    assert!(t.get(&first).is_some() && t.get(&second).is_none());
    let long = [0; MAX_APP_DATA];
    assert_eq!(announce(&who[0], 1, &long, &mut Dice(1)).as_bytes().len(), MTU - 16);
}

fn open_pair(dice: &mut Dice) -> (Link, Link) {
    let i = Identity::generate(dice);
    let raw = announce(&i, 1, b"", dice);
    let a = Announce::parse(&raw.packet()).unwrap();
    let mut t = PathTable::<1>::new();
    t.learn(&a, 0, 0);
    let keys = LinkSearch::new(&a.address, Work::whole(2), dice).run();
    let (mut asking, p) = Link::ask(t.get(&a.address).unwrap(), keys, 0).unwrap();
    let (mut asked, p) = Link::answer(&p.packet(), &i, Work::whole(2), 0, 5, dice).unwrap();
    let mut out = [0; MTU];
    assert_eq!(asking.receive(&p.packet(), 10, &mut out), Ok(Event::Opened));
    let p = asking.greeting(dice).unwrap();
    assert_eq!(asked.receive(&p.packet(), 15, &mut out), Ok(Event::Opened));
    (asking, asked)
}

#[test]
fn link_life() {
    let mut dice = Dice(9);
    let (mut a, mut b) = open_pair(&mut dice);
    assert_eq!((a.round_trip(), b.round_trip()), (10, 10));
    assert_eq!((a.max_data(), a.part_size()), (431, 464));
    let mut out = [0; MTU];
    assert_eq!(a.due(4_000), Due::Nothing);
    assert_eq!(a.due(5_010), Due::KeepAlive);
    assert_eq!(a.due(5_011), Due::Nothing);
    // No answer yet: again after a quarter of the interval, as the other side may count slower.
    assert_eq!((a.due(6_259), a.due(6_260)), (Due::Nothing, Due::KeepAlive));
    let p = a.keep_alive().unwrap();
    assert_eq!(b.receive(&p.packet(), 6_270, &mut out), Ok(Event::Alive));
    a.receive(&b.alive_answer().unwrap().packet(), 6_280, &mut out).unwrap();
    assert_eq!((a.due(11_279), a.due(11_280)), (Due::Nothing, Due::KeepAlive));
    assert_eq!(b.due(16_000), Due::Nothing);
    // A link is alive while anything arrives, also resource parts and requests for a lost proof.
    let mut h = Header::new(Kind::Data, To::Link, a.id(), context::RESOURCE_PART);
    let part = PacketBuf::with(&h, &[b"part"]).unwrap();
    assert_eq!(b.receive(&part.packet(), 20_000, &mut out), Ok(Event::Part(b"part")));
    assert_eq!(b.due(30_000), Due::Nothing);
    h.context = context::REPEAT;
    let lost = PacketBuf::with(&h, &[&[0; 32]]).unwrap();
    assert_eq!(b.receive(&lost.packet(), 34_000, &mut out), Ok(Event::Nothing));
    assert_eq!(b.due(45_000), Due::Nothing);
    assert_eq!(b.due(50_000), Due::Dead);
    let bye = a.close(&mut dice).unwrap();
    assert_eq!(a.state(), State::Closed);
    assert!(a.seal(0, &[b"x"], &mut dice).is_err());
    assert_eq!(b.receive(&bye.packet(), 0, &mut out), Err(Error::Unexpected));
}

/// Packets under way: one in so many is lost, as many come twice, and they change places.
struct Line(Vec<Vec<u8>>, usize);

impl Line {
    fn put(&mut self, p: &PacketBuf, dice: &mut Dice) {
        let copies = [0, 2].get(dice.below(self.1)).copied().unwrap_or(1);
        for _ in 0..copies {
            let at = self.0.len() - dice.below(4).min(self.0.len());
            self.0.insert(at, p.as_bytes().to_vec());
        }
    }

    fn take(&mut self) -> Option<Vec<u8>> {
        if self.0.is_empty() { None } else { Some(self.0.remove(0)) }
    }
}

#[test]
fn resources_over_a_bad_line() {
    let mut dice = Dice(10);
    for n in [0, 1, 459, 460, 461, 5_000, 34_000, 34_300, 70_000] {
        let (mut a, mut b) = open_pair(&mut dice);
        let data = dice.vec(n);
        let (mut out_buf, mut in_buf) = (vec![0; buffer_len(n)], vec![0; buffer_len(n)]);
        let (left, right) = data.split_at(n / 2);
        let mut o = Outgoing::new(&a, &[left, right], Purpose::Response([5; 16]), &mut out_buf, &mut dice).unwrap();
        let (mut to_b, mut to_a) = (Line(vec![], 8), Line(vec![], 8));
        let mut in_buf = Some(&mut in_buf[..]);
        let mut incoming: Option<Incoming<160>> = None;
        let mut received = None;
        let (mut x, mut y) = ([0; MTU], [0; MTU]);
        let mut rounds = 0;
        'transfer: loop {
            rounds += 1;
            assert!(rounds < 2_000);
            // Nothing under way: what the timers do.
            match (&mut incoming, &received) {
                (None, None) => to_b.put(&o.offer(&a, &mut dice).unwrap(), &mut dice),
                (Some(i), _) => to_a.put(&i.request(&b, &mut dice).unwrap(), &mut dice),
                (None, Some(_)) => to_b.put(&o.ask_proof(&a).unwrap(), &mut dice),
            }
            while !(to_a.0.is_empty() && to_b.0.is_empty()) {
                if let Some(raw) = to_b.take() {
                    let progress = match b.receive(&Packet::parse(&raw).unwrap(), 20, &mut x).unwrap() {
                        Event::Content { context: context::RESOURCE_OFFER, data } => {
                            let offer = Offer::parse(data).unwrap();
                            assert_eq!(offer.purpose, Purpose::Response([5; 16]));
                            if let Some(buf) = in_buf.take() {
                                incoming = Some(Incoming::accept(&offer, &b, buf).unwrap());
                                Progress::Ask
                            } else {
                                Progress::Waiting
                            }
                        }
                        Event::Content { context: context::RESOURCE_MAP, data } => {
                            incoming.as_mut().map_or(Progress::Waiting, |i| i.more_map(data).unwrap())
                        }
                        Event::Part(p) => incoming.as_mut().map_or(Progress::Waiting, |i| i.part(p)),
                        Event::ProofLost => {
                            to_a.put(&b.resource_proof().unwrap(), &mut dice);
                            Progress::Waiting
                        }
                        e => panic!("{e:?}"),
                    };
                    match progress {
                        Progress::Waiting => {}
                        Progress::Ask => {
                            to_a.put(&incoming.as_mut().unwrap().request(&b, &mut dice).unwrap(), &mut dice)
                        }
                        Progress::Complete => {
                            let i = incoming.take().unwrap();
                            let (got, proof) = i.finish(&mut b, Space::default()).unwrap();
                            received = Some(got.to_vec());
                            to_a.put(&proof, &mut dice);
                        }
                    }
                }
                if let Some(raw) = to_a.take() {
                    match a.receive(&Packet::parse(&raw).unwrap(), 20, &mut y).unwrap() {
                        Event::Content { context: context::RESOURCE_REQUEST, data } => {
                            let mut w = o.wanted(data).unwrap();
                            while let Some(p) = o.answer(&a, &mut w, &mut dice).unwrap() {
                                to_b.put(&p, &mut dice);
                            }
                        }
                        Event::ResourceProof(p) if o.proven(p) => break 'transfer,
                        e => panic!("{e:?}"),
                    }
                }
            }
        }
        assert_eq!(received.unwrap(), data);
    }
}

/// The proof got lost and is asked for: the second must count, and not be taken for an echo of ours.
#[test]
fn a_lost_proof_comes_again() {
    let mut dice = Dice(12);
    let (mut a, mut b) = open_pair(&mut dice);
    let data = dice.vec(300);
    let (mut out, mut buf) = (vec![0; buffer_len(300)], vec![0; buffer_len(300)]);
    let mut o = Outgoing::new(&a, &[&data], Purpose::Data, &mut out, &mut dice).unwrap();
    let (mut x, mut y, mut z) = ([0; MTU], [0; MTU], [0; MTU]);

    let p = o.offer(&a, &mut dice).unwrap();
    let Event::Content { data: offer, .. } = b.receive(&p.packet(), 1, &mut x).unwrap() else { panic!() };
    let mut i: Incoming<1> = Incoming::accept(&Offer::parse(offer).unwrap(), &b, &mut buf).unwrap();
    let ask = i.request(&b, &mut dice).unwrap();
    let Event::Content { data: wanted, .. } = a.receive(&ask.packet(), 2, &mut y).unwrap() else { panic!() };
    let mut wanted = o.wanted(wanted).unwrap();
    let part = o.answer(&a, &mut wanted, &mut dice).unwrap().unwrap();
    let Event::Part(part) = b.receive(&part.packet(), 3, &mut x).unwrap() else { panic!() };
    assert!(matches!(i.part(part), Progress::Complete));
    let (mut work, mut whole) = (vec![0; 300], vec![0; 300]);
    let (got, _lost) = i.finish(&mut b, Space { work: &mut work, out: &mut whole }).unwrap();
    assert_eq!(got, data);

    for now in 4..8 {
        let ask = o.ask_proof(&a).unwrap();
        assert_eq!(b.receive(&ask.packet(), now, &mut x), Ok(Event::ProofLost));
        let proof = b.resource_proof().unwrap();
        let Ok(Event::ResourceProof(p)) = a.receive(&proof.packet(), now, &mut z) else { panic!("not heard") };
        assert!(o.proven(p));
    }
}

#[test]
fn channel_over_a_bad_line() {
    let mut dice = Dice(11);
    let (mut a, mut b) = open_pair(&mut dice);
    let (mut out, mut into) = (Channel::<4, 1>::new(), Channel::<1, 3>::new());
    let (mut to_b, mut to_a) = (Line(vec![], 20), Line(vec![], 20));
    let messages: Vec<_> = (0..300).map(|i| dice.vec(i % (MAX_MESSAGE + 1))).collect();
    let (mut next, mut got) = (0, vec![]);
    let (mut now, mut x) = (0, [0; MTU]);
    while got.len() < messages.len() {
        now += 1;
        if next < messages.len() && out.ready() {
            to_b.put(&out.send(&a, 1, &[&messages[next]], now, &mut dice).unwrap(), &mut dice);
            next += 1;
        }
        if let Some(p) = out.repeat(&a, now).unwrap() {
            to_b.put(p, &mut dice);
        }
        if let Some(raw) = to_b.take() {
            let p = Packet::parse(&raw).unwrap();
            let Event::Content { data, .. } = b.receive(&p, 0, &mut x).unwrap() else { panic!() };
            // Without room the packet stays unconfirmed and comes again.
            if let Ok(m) = into.receive(data) {
                got.extend(m.map(|m| m.data.to_vec()));
                to_a.put(&b.prove(&p).unwrap(), &mut dice);
                let mut early = [0; MAX_MESSAGE];
                while let Some(m) = into.next_early(&mut early) {
                    got.push(m.data.to_vec());
                }
            }
        }
        if let Some(raw) = to_a.take() {
            let Event::Proof(h) = a.receive(&Packet::parse(&raw).unwrap(), 0, &mut x).unwrap() else { panic!() };
            out.proven(&h);
        }
    }
    assert_eq!(got, messages);
}

/// Damaged and random input must give errors, never a panic.
#[test]
fn damage() {
    let mut dice = Dice(12);
    let sound: Vec<Vec<u8>> = include_str!("vectors.txt")
        .lines()
        .filter(|l| !l.starts_with(['#', 'i', 'b']))
        .map(|l| unhex(l.split(' ').nth(1).unwrap()))
        .collect();
    let mut node = Node::<2, 1, 2, 4>::new(Identity::from_bytes(&core::array::from_fn(|i| 0x11 * (1 + i as u8 / 32))));
    node.serve(name_hash("handtest.peer"), Some(Work::NONE)).unwrap();
    node.least = [Least { announce: Work::NONE, path_request: Work::NONE }; INTERFACES];
    let (mut link, _) = open_pair(&mut dice);
    let mut out = [0; MTU];
    for _ in 0..30_000 {
        let mut b = sound[dice.below(sound.len())].clone();
        for _ in 0..dice.below(4) {
            let i = dice.below(b.len());
            b[i] = dice.next() as u8;
        }
        b.truncate(dice.below(b.len()) * 4 + 1);
        let _ = node.receive(&b, 0, 0, &mut dice, &mut out);
        if let Ok(p) = Packet::parse(&b) {
            let _ = (Announce::parse(&p), PathRequest::parse(&p, Work::NONE));
        }
    }
    // Content after decryption comes from the other side, which may be hostile as well.
    let plain: Vec<Vec<u8>> = vec![
        b"\x93\xcb\x41\xda\xcb\x73\xc5\xf9\x5b\x63\xc4\x10abcdefghijklmnop\xa1a".to_vec(),
        b"\x92\xc4\x10abcdefghijklmnop\x82\xa1a\x01\xa1b\x93\x01\x02\x03".to_vec(),
        [
            &b"\x8b\xa1t\xcd\x04\x40\xa1d\xcd\x04\x00\xa1n\x03\xa1h\xc4\x20"[..],
            &[1; 32],
            b"\xa1r\xc4\x04abcd\xa1o\xc4\x20",
            &[1; 32],
            b"\xa1i\x01\xa1l\x01\xa1q\xc0\xa1f\x01\xa1m\xc4\x0cabcdefghijkl",
        ]
        .concat(),
        [&[1; 96][..], b"\x94\xcb\x41\xda\xcb\x73\xc5\xf9\x5b\x63\xc4\x01T\xc4\x02hi\x81\x01\xc4\x01x"].concat(),
        [&[0; 7][..], &[1; 60]].concat(),
        // From a propagation node: its announce, and a list of two.
        unhex(vectors("post_announce")[0][0]),
        [&b"\x92\xc4\x20"[..], &[1; 32], b"\xc4\x20", &[2; 32]].concat(),
    ];
    for round in 0..200_000 {
        let mut b = plain[round % plain.len()].clone();
        for _ in 0..dice.below(5) {
            let i = dice.below(b.len());
            b[i] = dice.next() as u8;
        }
        b.truncate(1 + dice.below(2 * b.len()));
        let _ = (Request::parse(&b), Response::parse(&b), lxmf::Message::parse(&b), lxmf::Profile::parse(&b));
        let _ = (Reader(&b).skip(), Piece::parse(&b), post::Office::parse(&b), post::Refusal::parse(&b));
        let _ = (post::Held::parse(&b).map(|h| h.ids().count()), post::parcels(&b).map(Iterator::count));
        let _ = Channel::<1, 1>::new().receive(&b);
        let mut buf = [0; 2_000];
        if let Ok(mut i) = Offer::parse(&b).and_then(|o| Incoming::<8>::accept(&o, &link, &mut buf)) {
            let _ = (i.request(&link, &mut dice), i.part(&b), i.more_map(&[&[1; 32][..], &b].concat()));
        }
    }
    let _ = link.close(&mut dice);
    let packed: Vec<_> = vectors("bz2").iter().map(|v| unhex(v[2])).collect();
    let (mut work, mut out) = (vec![0; 4_000], vec![0; 4_000]);
    for _ in 0..30_000 {
        let mut b = packed[dice.below(packed.len())].clone();
        for _ in 0..1 + dice.below(3) {
            let i = dice.below(b.len());
            b[i] ^= 1 << dice.below(8);
        }
        let _ = bunzip::unpack(&b, &mut work, &mut out);
    }
    let _ = Public([0xff; 64]).verify(b"", &[0; 64]);
}

/// Sizes promised in the documentation.
#[test]
fn sizes() {
    use std::mem::size_of;
    let node = size_of::<Node<64, 4, 4, 64>>();
    println!(
        "path {}, link {}, node of 64 paths and 4 links {node}",
        size_of::<Option<hand_rns::path::Path>>(),
        size_of::<Link>()
    );
    println!("channel 4/4 {}, incoming of 141 parts {}", size_of::<Channel<4, 4>>(), size_of::<Incoming<141>>());
    println!("outgoing {}, decoder {}", size_of::<Outgoing>(), size_of::<Decoder>());
    assert!(size_of::<Option<hand_rns::path::Path>>() <= 224);
    assert!(size_of::<Link>() <= 900);
}

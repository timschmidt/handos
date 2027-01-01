//! What comes over the air: MeshCore and Reticulum with LXMF. A case feeds many damaged packets to a node that has
//! keys, a channel and a friend, for one packet alone would find little there.
use crate::Target;
use crate::damage::Dice as Chance;
use crate::samples::unhex;
use hand_meshcore::model::{Kind as Role, Signal};
use hand_meshcore::server::Server;
use hand_meshcore::{Channel, Contact, Reach, Request, Status, uri};
use hand_rns::announce::{Announce, Contents, Stamp};
use hand_rns::channel::{Channel as Stream, Piece};
use hand_rns::frame::{Decoder, Framing};
use hand_rns::identity::Identity;
use hand_rns::link::Link;
use hand_rns::msgpack::Reader;
use hand_rns::node::{INTERFACES, Least, Node};
use hand_rns::packet::{Packet, name_hash};
use hand_rns::path::{PathRequest, PathTable};
use hand_rns::relay::{Port, Rank, Relay};
use hand_rns::request::{Request as Ask, Response};
use hand_rns::resource::{Incoming, Offer, Outgoing, Purpose, buffer_len};
use hand_rns::stamp::{LinkSearch, Work};
use hand_rns::{MTU, bunzip, lxmf, post};

#[path = "../../hand-meshcore/tests/air/mod.rs"]
mod air;
#[path = "../../hand-rns/tests/common/mod.rs"]
mod rns;

use std::sync::LazyLock;

use air::{Air, Mine, Station, now};
use rns::Dice;

const RNS: &str = include_str!("../../hand-rns/tests/vectors.txt");

pub fn targets() -> Vec<Target> {
    vec![
        Target { name: "meshcore-air", samples: talk, most: 300, words: &[], run: meshcore },
        Target { name: "meshcore-room", samples: visits, most: 300, words: &[], run: room },
        Target {
            name: "meshcore-text",
            samples: cards,
            most: 1 << 10,
            words: &[
                b"meshcore://",
                b"#",
                b"public",
                b"9cd8fcf22a47333b591d96a2b848b73f",
                b"channel/add?",
                b"contact/add?",
                b"&name=",
                b"&secret=",
                b"&public_key=",
                b"&type=",
                b"%",
                b"%ff",
                b"%00",
            ],
            run: card,
        },
        Target { name: "rns-packets", samples: packets, most: MTU + 20, words: &[], run: packet },
        Target {
            name: "rns-contents",
            samples: contents,
            most: 2 << 10,
            words: &[
                b"\xc4",
                b"\xc5\xff\xff",
                b"\xdc\xff\xff",
                b"\xdf\xff\xff\xff\xff",
                b"\xc6\xff\xff\xff\xff",
                b"\x92",
                b"\x81",
                b"\xcb\x7f\xf0\0\0\0\0\0\0",
            ],
            run: content,
        },
        Target {
            name: "rns-bunzip",
            samples: packed,
            most: 8 << 10,
            words: &[b"BZh9", b"BZh1", b"1AY&SY", b"\x17\x72\x45\x38\x50\x90"],
            run: unpack,
        },
    ]
}

// -- MeshCore

fn person(name: &str, seed: u8) -> Mine {
    let mut m = Mine::new(name, seed);
    m.node.add_channel(Channel::new("Hike", &[5; 16])).expect("room for a channel");
    m
}

/// Everything that two friends send each other.
fn talk() -> Vec<Vec<u8>> {
    let (mut air, mut ann, mut bob) = (Air::new(2, &[(0, 1)]), person("Ann", 11), person("Bob", 12));
    ann.node.advertise(now(air.ms), Reach::Everyone, None).expect("room for a packet");
    air.run(&mut [&mut ann, &mut bob], 5000);
    bob.node.advertise(now(air.ms), Reach::Everyone, None).expect("room for a packet");
    air.run(&mut [&mut ann, &mut bob], 5000);
    let to = ann.id("Bob");
    for i in 0..2 {
        _ = ann.node.send_text(now(air.ms), to, "text along the path");
        _ = ann.node.send_to_channel(now(air.ms), hand_meshcore::ChannelId(0), "text");
        air.run(&mut [&mut ann, &mut bob], 20_000);
        _ = (ann.node.trace(now(air.ms), to), ann.node.discover(now(air.ms)));
        _ = ann.node.request(now(air.ms), to, if i == 0 { Request::Status } else { Request::Telemetry });
        air.run(&mut [&mut ann, &mut bob], 20_000);
    }
    assert!(bob.has("text") && ann.has("delivered"), "{:?} {:?}", ann.log, bob.log);
    let real: Vec<_> = air.record.into_iter().map(|(_, raw)| raw).collect();
    assert!(real.len() >= 10, "{} packets", real.len());
    real
}

fn meshcore(data: &[u8]) {
    static TALK: LazyLock<Vec<Vec<u8>>> = LazyLock::new(talk);
    // A node of its own for each case, or a case would not be the same every time.
    let mut bob = person("Bob", 12);
    let signal = Signal { rssi_dbm: -100, snr_quarter_db: 0 };
    let mut ms = 200_000;
    let mut chance = Chance::new(data.len() as u64);
    let mut hear = |raw: &[u8], bob: &mut Mine| {
        ms += 7 + chance.below(3000) as u64;
        bob.hear(ms, raw, signal);
        if let Some(raw) = bob.step(ms, false) {
            assert!(raw.len() <= hand_meshcore::MAX_PACKET);
            bob.sent(ms, air::airtime_us(raw.len()));
        }
        bob.log.clear();
    };
    // An advert, so that it knows somebody; then the case, in between, and twice.
    hear(&TALK[0], &mut bob);
    hear(data, &mut bob);
    TALK.iter().skip(2).step_by(3).for_each(|r| hear(r, &mut bob));
    hear(data, &mut bob);
}

/// A person, and a room that they know by its advert.
fn visitor() -> (Mine, Server, Vec<u8>) {
    let mut room = Server::new(air::identity(21), "Hut", Role::Room, "chief", "guest");
    room.advertise(200_000, now(200_000).unix);
    let mut b = [0; hand_meshcore::MAX_PACKET];
    let n = (0..100).find_map(|i| room.outgoing(200_000 + i * 100, &mut b)).expect("it says that it is there");
    (person("Ann", 11), room, b[..n].to_vec())
}

/// What a person sends to a room: the login, a question, a post and a trace.
fn visits() -> Vec<Vec<u8>> {
    let (mut ann, mut room, hello) = visitor();
    let signal = Signal { rssi_dbm: -90, snr_quarter_db: 20 };
    let (mut all, mut b) = (Vec::new(), [0; hand_meshcore::MAX_PACKET]);
    ann.hear(201_000, &hello, signal);
    let to = ann.id("Hut");
    for (i, ms) in (210_000..).step_by(10_000).take(5).enumerate() {
        _ = match i {
            0 => ann.node.log_in(now(ms), to, "guest").is_ok(),
            1 => ann.node.request(now(ms), to, Request::Status).is_ok(),
            2 => ann.node.send_text(now(ms), to, "text for the room").is_ok(),
            3 => ann.node.trace(now(ms), to).is_ok(),
            _ => ann.node.discover(now(ms)).is_ok(),
        };
        for ms in (ms..ms + 8_000).step_by(100) {
            if let Some(raw) = ann.step(ms, false) {
                room.receive(ms, now(ms).unix, &raw, 20);
                ann.sent(ms, air::airtime_us(raw.len()));
                all.push(raw);
            }
            room.tick(ms, now(ms).unix);
            if let Some(n) = room.outgoing(ms, &mut b) {
                ann.hear(ms, &b[..n], signal);
            }
        }
    }
    assert!(all.len() > 4 && room.posts().count() > 0, "{} packets", all.len());
    all
}

/// The room of the simulator takes what comes, too: another device may send it anything.
fn room(data: &[u8]) {
    static VISITS: LazyLock<Vec<Vec<u8>>> = LazyLock::new(visits);
    let (_, mut room, _) = visitor();
    let mut b = [0; hand_meshcore::MAX_PACKET];
    for (i, raw) in [data, &VISITS[0], data, &VISITS[2], data].into_iter().enumerate() {
        let ms = 210_000 + i as u64 * 10_000;
        room.receive(ms, now(ms).unix, raw, 20);
        for ms in (ms..ms + 3_000).step_by(300) {
            room.tick(ms, now(ms).unix);
            _ = room.outgoing(ms, &mut b);
        }
    }
}

fn cards() -> Vec<Vec<u8>> {
    let (mut a, mut b) = (String::new(), String::new());
    Channel::new("Hike & more", &[5; 16]).write_uri(&mut a).expect("a string takes all");
    Contact::new(air::identity(3).public(), "Bo % é", hand_meshcore::model::Kind::Repeater)
        .write_uri(&mut b)
        .expect("a string takes all");
    let record = Contact::new(air::identity(3).public(), "Bob", hand_meshcore::model::Kind::Person).to_bytes();
    vec![a.into(), b.into(), record.into(), vec![1; 60]]
}

fn card(data: &[u8]) {
    let text = String::from_utf8_lossy(data);
    let mut out = String::new();
    if let Some(c) = Channel::from_uri(&text) {
        c.write_uri(&mut out).expect("a string takes all");
        assert!(Channel::from_uri(&out).is_some(), "{out}");
    }
    out.clear();
    if let Some(c) = Contact::from_uri(&text) {
        c.write_uri(&mut out).expect("a string takes all");
        assert!(Contact::from_uri(&out).is_some(), "{out}");
    }
    if let Some(c) = data.first_chunk().and_then(Contact::from_bytes) {
        _ = c.card();
        assert!(Contact::from_bytes(&c.to_bytes()).is_some_and(|b| b.path == c.path));
    }
    // What somebody types, and with a name that they gave.
    for name in ["", "Hike"] {
        if let Some(c) = hand_system::talk::channel_key(text.trim(), name) {
            out.clear();
            c.write_uri(&mut out).expect("a string takes all");
            assert!(Channel::from_uri(&out).is_some_and(|b| b.key() == c.key()), "{out}");
        }
    }
    _ = (Status::parse(data), uri::region_key(&text));
}

// -- Reticulum

/// Lines of the recorded packets; `i` and `b` begin those that are none.
fn packets() -> Vec<Vec<u8>> {
    let lines = RNS.lines().filter(|l| !l.starts_with(['#', 'i', 'b']));
    lines.map(|l| unhex(l.split(' ').nth(1).unwrap_or(""))).filter(|b| b.len() > 18).collect()
}

fn packet(data: &[u8]) {
    let mut dice = Dice(1 + data.len() as u64);
    let mut out = [0; MTU];
    let mut node = Node::<4, 1, 2, 8>::new(Identity::from_bytes(&core::array::from_fn(|i| 0x11 * (1 + i as u8 / 32))));
    node.serve(name_hash("handtest.peer"), Some(Work::NONE)).expect("room for a service");
    node.least = [Least { announce: Work::NONE, path_request: Work::NONE }; INTERFACES];
    let mut relay = Relay::<2, 2, 2, 3, 8>::new([9; 16]);
    relay.ports = [Some(Port { search: true, every: 5, ..Port::default() }); INTERFACES];
    // Also as if it came by way of this relay.
    let mut by = data.to_vec();
    if by.len() > 2 && by[0] & 0x43 != 1 {
        by[0] |= 0x50;
        by.splice(2..2, [9; 16]);
    }
    let sound = packets();
    let mut time = 1000;
    for raw in [data, &by, &sound[0], &sound[2], data] {
        _ = node.receive(raw, 0, time, &mut dice, &mut out);
        time += 700;
        _ = relay.receive(&mut node, raw, 1, time, &mut dice, &mut out);
        for i in 0..3 {
            if let Some((p, _)) = relay.next(i, Rank::Announce, time) {
                assert!(Packet::parse(p.as_bytes()).is_ok());
            }
        }
        if let Ok(p) = Packet::parse(raw) {
            _ = (Announce::parse(&p), PathRequest::parse(&p, Work::NONE));
        }
    }
    for framing in [Framing::Hdlc, Framing::Kiss] {
        let mut d = Decoder::new(framing);
        data.iter().for_each(|b| _ = d.push(*b).map(<[u8]>::len));
        // What is framed comes back.
        if data.len() <= MTU && !data.is_empty() {
            let mut d = Decoder::new(framing);
            assert!(framing.encode(data).any(|b| d.push(b).is_some_and(|p| p == data)));
        }
    }
}

/// What comes out of the encryption is the other side's, who may be hostile as well.
fn contents() -> Vec<Vec<u8>> {
    let offer = [
        &b"\x8b\xa1t\xcd\x04\x40\xa1d\xcd\x04\x00\xa1n\x03\xa1h\xc4\x20"[..],
        &[1; 32],
        b"\xa1r\xc4\x04abcd\xa1o\xc4\x20",
        &[1; 32],
        b"\xa1i\x01\xa1l\x01\xa1q\xc0\xa1f\x01\xa1m\xc4\x0cabcdefghijkl",
    ];
    let packed = RNS.lines().find(|l| l.starts_with("post_announce ")).and_then(|l| l.split(' ').nth(1)).unwrap_or("");
    vec![
        b"\x93\xcb\x41\xda\xcb\x73\xc5\xf9\x5b\x63\xc4\x10abcdefghijklmnop\xa1a".to_vec(),
        b"\x92\xc4\x10abcdefghijklmnop\x82\xa1a\x01\xa1b\x93\x01\x02\x03".to_vec(),
        offer.concat(),
        [&[1; 96][..], b"\x94\xcb\x41\xda\xcb\x73\xc5\xf9\x5b\x63\xc4\x01T\xc4\x02hi\x81\x01\xc4\x01x"].concat(),
        [&lxmf::png_field(30)[..], &[7; 30]].concat(),
        b"\x82\x05\x91\xa1x\x06\x92\xa3png\xc4\x03abc".to_vec(),
        [&[0; 7][..], &[1; 60]].concat(),
        [&[0xff; 5][..], &[1; 60]].concat(),
        unhex(packed),
        [&b"\x92\xc4\x20"[..], &[1; 32], b"\xc4\x20", &[2; 32]].concat(),
    ]
}

/// The two ends of a link, as after their greeting.
fn link() -> Link {
    let mut dice = Dice(9);
    let i = Identity::generate(&mut dice);
    let stamp = Some(Stamp { bytes: [1; 14], link_cost: Work::whole(2) });
    let c = Contents { name: name_hash("handtest.peer"), ratchet: Some([9; 32]), app_data: b"", stamp };
    let raw = c.build(&i, 1, false, &mut dice).expect("an announce");
    let a = Announce::parse(&raw.packet()).expect("our own announce");
    let mut t = PathTable::<1>::new();
    t.learn(&a, 0, 0);
    let keys = LinkSearch::new(&a.address, Work::whole(2), &mut dice).run();
    Link::ask(t.get(&a.address).expect("a path"), keys, 0).expect("a link").0
}

/// Bytes of what we send.
const LONG: usize = 4500;

fn content(data: &[u8]) {
    _ = (Ask::parse(data).is_ok(), Response::parse(data).is_ok(), lxmf::Message::parse(data).is_ok());
    _ = (
        lxmf::Profile::parse(data),
        Reader(data).skip().is_ok(),
        Piece::parse(data).is_ok(),
        post::Office::parse(data).is_ok(),
    );
    _ = (
        post::Refusal::parse(data).is_ok(),
        post::Held::parse(data).map(|h| h.ids().count()),
        post::parcels(data).map(Iterator::count),
    );
    if let Some(p) = lxmf::picture(data) {
        // A piece of what came, and never nothing.
        assert!(!p.is_empty() && data.as_ptr_range().contains(&p.as_ptr()) && p.len() < data.len());
    }
    _ = Stream::<1, 1>::new().receive(data).is_ok();
    let mut dice = Dice(3);
    let (mut buf, mut sent) = ([0; 2000], vec![0; buffer_len(LONG)]);
    thread_local!(static LINK: Link = link());
    LINK.with(|link| {
        if let Ok(mut i) = Offer::parse(data).and_then(|o| Incoming::<8>::accept(&o, link, &mut buf)) {
            _ = (i.request(link, &mut dice).is_ok(), i.part(data), i.more_map(&[&[1; 32][..], data].concat()).is_ok());
        }
        // Whoever gets something long from us asks for its parts, with any words they like.
        let Ok(mut o) = Outgoing::new(link, &[&[7; LONG]], Purpose::Data, &mut sent, &mut dice) else { return };
        let hash = *o.hash();
        let (flag, rest) = data.split_first().unwrap_or((&0, &[]));
        let last = if *flag == 0xff { rest.split_at_checked(4).unwrap_or((rest, &[])) } else { (&[][..], rest) };
        let asked = [&[*flag], last.0, &hash, last.1].concat();
        for request in [data, &asked, &asked] {
            let Ok(mut w) = o.wanted(request) else { continue };
            let mut n = 0;
            while let Ok(Some(p)) = o.answer(link, &mut w, &mut dice) {
                n += 1;
                assert!(p.as_bytes().len() <= MTU && n <= request.len());
            }
        }
        let (reached, all) = o.progress();
        assert!(reached <= all && !o.proven(data));
    });
}

fn packed() -> Vec<Vec<u8>> {
    let lines = RNS.lines().filter(|l| l.starts_with("bz2 "));
    lines.filter_map(|l| l.split(' ').nth(3)).map(unhex).collect()
}

fn unpack(data: &[u8]) {
    for room in [4000, 100] {
        let (mut work, mut out) = (vec![0; room], vec![0; room]);
        if let Ok(n) = bunzip::unpack(data, &mut work, &mut out) {
            assert!(n <= room);
        }
    }
}

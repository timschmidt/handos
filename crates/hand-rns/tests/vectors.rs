//! Packets recorded from the reference program, read and written by this crate.

mod common;
use common::*;
use hand_rns::announce::Announce;
use hand_rns::channel::{Channel, Message};
use hand_rns::crypto::sha256;
use hand_rns::identity::{Identity, Public, Receipt, prove};
use hand_rns::link::{Event, Link};
use hand_rns::msgpack::Reader;
use hand_rns::packet::{Packet, address, context, name_hash};
use hand_rns::path::{Learned, PathRequest, PathTable, request_address};
use hand_rns::request::{Request, path_hash};
use hand_rns::resource::{Incoming, Offer, Progress, Purpose, Space};
use hand_rns::stamp::{LinkKeys, LinkSearch, Work, identity_work, link_work};
use hand_rns::{Error, MTU, bunzip, lxmf, post, stamp};

/// The private keys on our side of the recording.
fn ours() -> Identity {
    Identity::from_bytes(&core::array::from_fn(|i| if i < 32 { 0x11 } else { 0x22 }))
}

#[test]
fn identity_and_address() {
    let i = Identity::from_bytes(&core::array::from_fn(|i| i as u8 + 1));
    assert_eq!(i.public().0[..], vector("their_public"));
    assert_eq!(address(&name_hash("handtest.one.two"), &i.hash())[..], vector("their_address"));
    assert_eq!(Identity::from_bytes(&i.to_bytes()).hash(), i.hash());
}

#[test]
fn work_of_identities() {
    for v in vectors("identity_work") {
        let public = Public(unhex(v[0]).try_into().unwrap());
        assert_eq!(identity_work(&public), Work(v[1].parse().unwrap()));
    }
}

#[test]
fn announces() {
    let mut table = PathTable::<2>::new();
    for (name, ratchet) in [("announce_plain", false), ("announce_ratchet", true)] {
        let raw = vector(name);
        let a = Announce::parse(&Packet::parse(&raw).unwrap()).unwrap();
        assert_eq!(a.address[..], vector("their_address"));
        assert_eq!((a.app_data, a.ratchet.is_some(), a.hops), (&b"hello"[..], ratchet, 1));
        assert_eq!(a.stamp.unwrap().link_cost, Work(9 * 256 + 128));
        assert!(a.work() >= Work::whole(1), "{:?}", a.work());
        assert_eq!(table.learn(&a, 0, 0), if ratchet { Learned::Updated } else { Learned::New });
        assert_eq!(table.learn(&a, 0, 0), Learned::Stale);
        // Any changed bit spoils it, except the hop count.
        for i in (0..raw.len()).filter(|i| *i != 1) {
            let mut bad = raw.clone();
            bad[i] ^= 1;
            let r = Packet::parse(&bad).and_then(|p| Announce::parse(&p).map(|_| ()));
            // The context byte is not signed: it only marks answers to path requests.
            assert_eq!(r.is_ok(), i == 18, "byte {i}");
        }
    }
}

#[test]
fn path_request() {
    let raw = vector("path_request");
    let p = Packet::parse(&raw).unwrap();
    assert_eq!(p.header.address, request_address());
    let r = PathRequest::parse(&p, Work::whole(1)).unwrap();
    assert_eq!(PathRequest::parse(&p, Work::whole(30)).unwrap_err(), Error::Stamp);
    assert_eq!(r.build().unwrap().as_bytes(), raw);
}

#[test]
fn single_packets() {
    let mut out = [0; MTU];
    let raw = vector("single");
    let p = Packet::parse(&raw).unwrap();
    assert_eq!(p.header.address, address(&name_hash("handtest.peer"), &ours().hash()));
    assert_eq!(ours().open([], p.data, &mut out).unwrap(), b"to the fixed identity");

    let sent = vector("ours_single");
    let mut buf = hand_rns::packet::PacketBuf::EMPTY;
    buf.push(&sent).unwrap();
    let theirs = Public(vector("their_public").try_into().unwrap());
    let proof = vector("their_proof");
    let proof = Packet::parse(&proof).unwrap();
    assert!(Receipt::new(&buf, &theirs).confirmed_by(&proof));
    assert!(!Receipt::new(&buf, ours().public()).confirmed_by(&proof));
    // The same proof made by us, since their keys are known here.
    let them = Identity::from_bytes(&core::array::from_fn(|i| i as u8 + 1));
    assert_eq!(prove(&them, &buf.hash()).unwrap().packet().data, proof.data);
}

/// They open a link to us; our answers must equal those the reference accepted.
#[test]
fn link_opened_by_them() {
    let request = vector("link_request");
    let request = Packet::parse(&request).unwrap();
    let (mut link, proof) = Link::answer(&request, &ours(), Work::NONE, 0, 0, &mut Fixed(0x33)).unwrap();
    assert_eq!(proof.as_bytes(), vector("link_proof"));

    let take = |link: &mut Link, name: &str| {
        let raw = vector(name).leak();
        let mut out = Box::new([0; MTU]);
        let p = Packet::parse(raw).unwrap();
        let e = link.receive(&p, 40, out.as_mut()).unwrap();
        // Shortened to what the tests below compare.
        let content = match e {
            Event::Content { context, data } => (context, data.to_vec()),
            Event::Part(data) => (context::RESOURCE_PART, data.to_vec()),
            Event::Opened => (context::ROUND_TRIP, vec![]),
            Event::Identified => (context::IDENTIFY, vec![]),
            Event::Closed => (context::CLOSE, vec![]),
            e => panic!("{e:?}"),
        };
        (content, p)
    };
    assert_eq!(take(&mut link, "link_rtt").0.0, context::ROUND_TRIP);
    let (content, p) = take(&mut link, "link_data");
    assert_eq!(content, (context::NONE, b"over the link".to_vec()));
    assert_eq!(link.prove(&p).unwrap().as_bytes(), vector("link_data_proof"));
    take(&mut link, "link_identify");
    assert_eq!(link.peer().unwrap().0[..], vector("their_public"));

    let ((_, data), _) = take(&mut link, "link_req");
    let r = Request::parse(&data).unwrap();
    assert_eq!((r.path, r.text()), (path_hash("/path"), Some(&b"question"[..])));

    let ((_, data), _) = take(&mut link, "link_channel");
    let mut channel = Channel::<1, 1>::new();
    assert_eq!(channel.receive(&data), Ok(Some(Message { kind: 0x0101, data: b"message" })));
    assert_eq!(channel.receive(&data), Ok(None), "a repeated message");

    let text: String = (0..100).map(|i| format!("line {i} of a text that packs well, ")).collect();
    let ((_, data), _) = take(&mut link, "resource_offer");
    let offer = Offer::parse(&data).unwrap();
    assert_eq!((offer.purpose, offer.size as usize, offer.compressed), (Purpose::Data, text.len(), true));
    let mut buf = vec![0; offer.transfer as usize];
    let mut i = Incoming::<4>::accept(&offer, &link, &mut buf).unwrap();
    i.request(&link, &mut Fixed(0)).unwrap();
    let ((_, part), _) = take(&mut link, "resource_part");
    assert_eq!(i.part(&part[1..]), Progress::Waiting);
    assert_eq!(i.part(&part), Progress::Complete);
    let (mut work, mut out) = (vec![0; text.len()], vec![0; text.len()]);
    let (data, proof) = i.finish(&mut link, Space { work: &mut work, out: &mut out }).unwrap();
    assert_eq!(data, text.as_bytes());
    assert_eq!(proof.as_bytes(), vector("resource_proof"));

    assert_eq!(take(&mut link, "link_close").0.0, context::CLOSE);
}

/// We open a link to them with fixed keys.
#[test]
fn link_opened_by_us() {
    let raw = vector("announce_ratchet");
    let a = Announce::parse(&Packet::parse(&raw).unwrap()).unwrap();
    let mut table = PathTable::<1>::new();
    table.learn(&a, 0, 0);
    let keys = LinkKeys::from_bytes([0x66; 32], [0x55; 32]);
    let (mut link, request) = Link::ask(table.get(&a.address).unwrap(), keys, 0).unwrap();
    assert_eq!(request.as_bytes(), vector("ask_request"));
    let mut out = [0; MTU];
    let proof = vector("ask_proof");
    for i in 19..proof.len() {
        let mut bad = proof.clone();
        bad[i] ^= 1;
        assert!(link.receive(&Packet::parse(&bad).unwrap(), 10, &mut out).is_err());
    }
    assert_eq!(link.receive(&Packet::parse(&proof).unwrap(), 10, &mut out), Ok(Event::Opened));
    let data = vector("ask_data");
    let e = link.receive(&Packet::parse(&data).unwrap(), 10, &mut out);
    assert_eq!(e, Ok(Event::Content { context: 0, data: b"answer on the link" }));
}

/// Counting up the secret number must keep it and the public key together.
#[test]
fn link_keys_with_work() {
    let mut dice = Dice(7);
    for _ in 0..8 {
        let to = hand_rns::Random::bytes(&mut dice);
        let keys = LinkSearch::new(&to, Work(8 * 256 + 99), &mut dice).run();
        let mut table = PathTable::<1>::new();
        let raw = vector("announce_plain");
        table.learn(&Announce::parse(&Packet::parse(&raw).unwrap()).unwrap(), 0, 0);
        let mut path = *table.iter().next().unwrap();
        path.address = to;
        path.public = *ours().public();
        let (mut link, request) = Link::ask(&path, keys, 0).unwrap();
        let p = request.packet();
        let (x, e) = (p.data[..32].try_into().unwrap(), p.data[32..64].try_into().unwrap());
        assert!(link_work(&to, &x, &e) >= Work(8 * 256 + 99));
        // Both sides reach the same key only if secret and public number belong together.
        let (answered, proof) = Link::answer(&p, &ours(), Work::whole(8), 0, 0, &mut dice).unwrap();
        let mut out = [0; MTU];
        assert_eq!(link.receive(&proof.packet(), 1, &mut out), Ok(Event::Opened));
        let mut answered = answered;
        let hello = link.greeting(&mut dice).unwrap();
        assert_eq!(answered.receive(&hello.packet(), 2, &mut out), Ok(Event::Opened));
        // And the same for the signing key.
        let proof = link.prove(&hello.packet()).unwrap();
        assert_eq!(answered.receive(&proof.packet(), 2, &mut out), Ok(Event::Proof(hello.hash())));
    }
}

#[test]
fn lxmf_message() {
    let raw = vector("lxmf_announce");
    let a = Announce::parse(&Packet::parse(&raw).unwrap()).unwrap();
    assert_eq!((a.name, a.address), (lxmf::name(), lxmf::delivery_address(&a.public)));
    assert_eq!(lxmf::Profile::parse(a.app_data), lxmf::Profile { name: b"Throwaway", cost: Work::whole(5) });

    let raw = vector("lxmf_packet");
    let p = Packet::parse(&raw).unwrap();
    let mut out = [0; MTU];
    let plain = ours().open([], p.data, &mut out).unwrap();
    let m = lxmf::Message::parse_opportunistic(p.header.address, plain).unwrap();
    assert_eq!(m.id[..], vector("lxmf_id"));
    assert_eq!((m.title, m.content, m.fields), (&b"the title"[..], &b"the content"[..], &b"\x81\x01\xc4\x05field"[..]));
    assert!(m.work >= Work::whole(6));
    let mut scratch = [0; MTU];
    m.check(&a.public, &mut scratch).unwrap();
    assert_eq!(m.check(ours().public(), &mut scratch), Err(Error::Forged));

    // The same message written by us, since their keys are known here, is the same but for the stamp.
    let them = Identity::from_bytes(&core::array::from_fn(|i| i as u8 + 1));
    let draft = lxmf::Draft { to: m.to, time: m.time, title: m.title, content: m.content, fields: m.fields };
    let mut buf = [0; MTU];
    let (n, id) = draft.write(&them, &mut buf).unwrap();
    assert_eq!(id, m.id);
    assert_eq!(buf[16..96], plain[..80]);
    assert_eq!(buf[97..n], plain[81..81 + n - 97]);
}

#[test]
fn bzip2() {
    let mut out = vec![0; 300_000];
    let mut work = vec![0; 100_000];
    for v in vectors("bz2") {
        let (packed, len): (_, usize) = (unhex(v[2]), v[1].parse().unwrap());
        assert_eq!(bunzip::unpack(&packed, &mut work, &mut out), Ok(len));
        assert_eq!(sha256(&[&out[..len]])[..], unhex(v[0]));
        if len > 0 {
            assert_eq!(bunzip::unpack(&packed, &mut work, &mut out[..len - 1]), Err(Error::Full));
        }
    }
}

/// The announce of a propagation node, and a message a client left with one for us.
#[test]
fn propagation_node() {
    let raw = vector("post_announce");
    let want = post::Office { open: true, limit: 256, cost: Work::whole(13), name: b"Post" };
    assert_eq!(post::Office::parse(&raw), Ok(want));

    let raw = vector("post_parcel");
    // A list of the time and a list with one byte string.
    let mut r = Reader(&raw);
    assert_eq!(r.array(), Ok(2));
    r.skip().unwrap();
    let both = post::parcels(r.skip().unwrap()).unwrap().next().unwrap();
    let (parcel, stamp) = both.split_last_chunk::<{ post::STAMP }>().unwrap();
    assert_eq!(stamp::check(&[&post::id(parcel)], stamp, Work::whole(13)), Ok(()));
    let mut out = vec![0; parcel.len()];
    let to = lxmf::delivery_address(ours().public());
    let text = post::open(parcel, &ours(), [], &mut out).unwrap();
    let message = lxmf::Message::parse_opportunistic(to, text).unwrap();
    assert_eq!((message.title, message.content), (&b"T"[..], &b"hello"[..]));
    let sender = Public(vector("id_post_sender").try_into().unwrap());
    assert_eq!(message.check(&sender, &mut [0; 400]), Ok(()));

    // Written by us it has the same form.
    let (mut b, mut buf) = ([0; 400], [0; 600]);
    let draft = lxmf::Draft { to, time: 1.0, title: b"T", content: b"hello", fields: &[] };
    let (n, _) = draft.write(&ours(), &mut b).unwrap();
    let packed = post::Parcel::pack(&b[..n], ours().public(), None, 2.0, &mut buf, &mut Dice(1)).unwrap();
    let id = *packed.id();
    let sent = packed.stamp(&[7; post::STAMP]);
    assert_eq!(sent.len(), raw.len());
    assert!(sent.len() <= post::parcel_len(n));
    assert_eq!((sent[0], sent[1], sent[10], sent[11]), (raw[0], raw[1], raw[10], raw[11]));
    let both = post::parcels(&sent[10..]).unwrap().next().unwrap();
    assert_eq!((post::id(&both[..both.len() - 32]), &both[both.len() - 32..]), (id, &[7; 32][..]));
    // And a long one needs a longer length.
    let long = [9; 5_000];
    let mut buf = [0; 6_000];
    let packed = post::Parcel::pack(&long, ours().public(), None, 2.0, &mut buf, &mut Dice(1)).unwrap();
    let sent = packed.stamp(&[7; 32]);
    assert_eq!(post::parcels(&sent[10..]).unwrap().next().unwrap().len(), sent.len() - 14);
    assert!(sent.len() <= post::parcel_len(long.len()));
}

#[test]
fn asking_a_propagation_node() {
    let mut b = [0; 431];
    let n = post::list(1.0, &mut b).unwrap();
    assert_eq!(Request::parse(&b[..n]).unwrap().data, [0x92, 0xc0, 0xc0]);
    let n = post::fetch(1.0, &[[1; 32]], &[], 5, &mut b).unwrap();
    assert_eq!(Request::parse(&b[..n]).unwrap().data, [&[0x93, 0x91, 0xc4, 32][..], &[1; 32], &[0x90, 5]].concat());
    let n = post::fetch(1.0, &[], &[[2; 32]], 5, &mut b).unwrap();
    assert_eq!(Request::parse(&b[..n]).unwrap().data, [&[0x92, 0xc0, 0x91, 0xc4, 32][..], &[2; 32]].concat());
    assert_eq!(post::Held::parse(&[0xcc, 0xf0]).err(), Some(post::Refusal::WhoAreYou));
    assert_eq!(post::Refusal::parse(&[0x91, 0xcc, 0xf5]), Ok(post::Refusal::Stamp));
    assert!(post::Held::parse(&[0x90]).unwrap().is_empty());
}

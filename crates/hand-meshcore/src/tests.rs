//! Comparison with `tests/vectors.txt`, which the original code printed (`tests/original`, `original vectors`).

use std::boxed::Box;
use std::format;
use std::string::String;
use std::vec::Vec;

use crate::advert::{About, MAX_DATA};
use crate::crypto::{Identity, PublicKey, open, region_code, seal};
use crate::model::{Kind, Name, Position};
use crate::text::padded;
use crate::uri::region_key;
use crate::wire::{MAX_PACKET, Packet};

fn bytes(hex: &str) -> Vec<u8> {
    if hex == "-" {
        return Vec::new();
    }
    hex.as_bytes().chunks(2).map(|p| u8::from_str_radix(core::str::from_utf8(p).unwrap(), 16).unwrap()).collect()
}

fn array<const N: usize>(hex: &str) -> [u8; N] {
    bytes(hex).try_into().unwrap()
}

/// All lines of one kind, split into fields.
fn cases(kind: &str) -> Vec<Vec<&'static str>> {
    let lines = include_str!("../tests/vectors.txt").lines().map(|l| l.split(' ').collect::<Vec<_>>());
    let found: Vec<_> = lines.filter(|f| f[0] == kind).map(|f| f[1..].to_vec()).collect();
    assert!(!found.is_empty());
    found
}

fn identities() -> Vec<Identity> {
    cases("key").iter().map(|c| Identity::from_seed(&array(c[0])).unwrap()).collect()
}

#[test]
fn keys_and_shared_secrets() {
    let ids = identities();
    for (case, id) in cases("key").iter().zip(&ids) {
        assert_eq!(id.to_bytes(), array::<64>(case[1]));
        assert_eq!(id.public().0, array::<32>(case[2]));
        assert_eq!(Identity::from_bytes(&id.to_bytes()).unwrap().public(), id.public());
    }
    for c in cases("shared") {
        let (a, b) = (&ids[c[0].parse::<usize>().unwrap()], &ids[c[1].parse::<usize>().unwrap()]);
        assert_eq!(a.shared(&b.public()), Some(array(c[2])));
        assert_eq!(b.shared(&a.public()), Some(array(c[2])));
    }
    // Keys that would give everyone the same secret: the neutral point and one of order four.
    let mut one = [0; 32];
    one[0] = 1;
    assert_eq!(ids[0].shared(&PublicKey(one)), None);
    assert_eq!(ids[0].shared(&PublicKey([0; 32])), None);
}

#[test]
fn signatures() {
    let ids = identities();
    for c in cases("sign") {
        let id = &ids[c[0].parse::<usize>().unwrap()];
        let (message, signature) = (bytes(c[1]), array::<64>(c[2]));
        assert_eq!(id.sign(&message), signature);
        assert!(id.public().verify(&message, &signature));
        let mut bad = signature;
        bad[5] ^= 1;
        assert!(!id.public().verify(&message, &bad));
    }
}

#[test]
fn encryption() {
    for c in cases("seal") {
        let (secret, plain, sealed, padded) = (array(c[0]), bytes(c[1]), bytes(c[2]), bytes(c[3]));
        let mut out = [0xAA; 200];
        let len = seal(&secret, &plain, &mut out).unwrap();
        assert_eq!(out[..len], sealed);
        let mut back = [0; 200];
        assert_eq!(open(&secret, &sealed, &mut back).unwrap(), padded);
        for at in 0..sealed.len() {
            let mut bad = sealed.clone();
            bad[at] ^= 0x10;
            assert!(open(&secret, &bad, &mut back).is_none() || at >= 2, "a changed check value never fits");
        }
        assert!(open(&secret, &sealed[..len - 1], &mut back).is_none());
        assert!(open(&secret, &sealed[..2], &mut back).is_none());
    }
}

#[test]
fn adverts() {
    for c in cases("advert") {
        let position = Position::new(c[3].parse().unwrap(), c[4].parse().unwrap());
        let data = bytes(c[5]);
        let about = About::parse(&data).unwrap();
        let kind = [Kind::Person, Kind::Repeater, Kind::Room, Kind::Sensor][c[0].parse::<usize>().unwrap() - 1];
        assert_eq!((about.kind, about.position), (kind, position));
        assert_eq!(about.name.as_str().as_bytes(), bytes(c[6]));
        if kind == Kind::Person {
            let mut out = [0; MAX_DATA];
            let len = About::write(core::str::from_utf8(&bytes(c[1])).unwrap(), position, &mut out);
            assert_eq!(out[..len], data);
        }
    }
    for c in cases("parseadvert") {
        let about = About::parse(&bytes(c[0]));
        assert_eq!(about.is_some(), c[1] == "1", "{}", c[0]);
        let Some(about) = about else { continue };
        let number = match about.kind {
            Kind::Person => 1,
            Kind::Repeater => 2,
            Kind::Room => 3,
            Kind::Sensor => 4,
            Kind::Unknown => c[2].parse().unwrap(),
        };
        assert_eq!(number, c[2].parse().unwrap());
        // Same position, except that we drop those that are not on the globe.
        let position = (c[3] == "1").then(|| Position::new(c[4].parse().unwrap(), c[5].parse().unwrap())).flatten();
        assert_eq!(about.position, position);
        // Same name, except that we stop at the first damage and replace control characters.
        assert_eq!(about.name, Name::from_bytes(&bytes(c[6])));
    }
}

#[test]
fn packets() {
    let mut accepted = 0;
    for c in cases("packet") {
        let raw = bytes(c[0]);
        let packet = Packet::parse(&raw);
        assert_eq!(packet.is_some(), c[1] == "1", "{}", c[0]);
        let Some(packet) = packet else { continue };
        accepted += 1;
        assert_eq!(packet.kind, c[2].parse::<u8>().unwrap());
        assert_eq!(packet.path.code(), c[3].parse::<u8>().unwrap());
        assert_eq!(packet.payload(), bytes(c[4]));
        assert_eq!(packet.hash(), array::<8>(c[5]), "{}", c[0]);
        let mut out = [0; MAX_PACKET];
        assert_eq!(packet.write(&mut out), raw.len());
        assert_eq!(packet.raw_len(), raw.len());
        assert_eq!(out[..raw.len()], raw);
    }
    assert!(accepted > 50);
}

#[test]
fn region_codes() {
    for c in cases("scope") {
        let key = region_key(&String::from_utf8(bytes(c[0])).unwrap());
        assert_eq!(key, array::<16>(c[1]));
        assert_eq!(region_code(&key, 5, &bytes(c[2])), c[3].parse::<u16>().unwrap());
    }
}

#[test]
fn texts() {
    for c in cases("text") {
        let data = bytes(c[0]);
        let ours = padded(&data).is_some();
        // The original accepts two kinds of false UTF-8 that Rust's text type cannot hold: overlong forms and
        // halves of surrogate pairs.
        let false_utf8 = [&[0xED, 0xA0, 0x80][..], &[0xE0, 0x80, 0x80]].contains(&&data[..]);
        assert_eq!(ours, c[1] == "1" && !false_utf8, "{}", c[0]);
    }
}

#[test]
fn links() {
    use crate::{Channel, Contact};
    let public =
        Channel::from_uri("meshcore://channel/add?name=Public&secret=8b3387e9c5cdea6ac9e5edbaa115cd72").unwrap();
    assert_eq!(public.key(), Channel::PUBLIC_KEY);
    let names = ["Kaffee & Kuchen", "100 %", "Grüße 🏔", "a+b", "name=x&secret=y"];
    for name in names {
        for channel in [Channel::new(name, &[7; 16]), Channel::with_long_key(name, &[9; 32])] {
            let mut uri = String::new();
            channel.write_uri(&mut uri).unwrap();
            let back = Channel::from_uri(&uri).unwrap();
            assert_eq!((back.name, back.key()), (channel.name, channel.key()), "{uri}");
        }
        let contact = Contact::new(PublicKey([0x5A; 32]), name, Kind::Room);
        let mut uri = String::new();
        contact.write_uri(&mut uri).unwrap();
        let back = Contact::from_uri(&uri).unwrap();
        assert_eq!((back.name, back.key, back.kind), (contact.name, contact.key, contact.kind));
        // Damage at every place: no panic, whatever comes out.
        for at in 0..uri.len() {
            for with in ["", "%", "&", "é"] {
                if uri.is_char_boundary(at) && uri.is_char_boundary(at + 1) {
                    let bad = format!("{}{with}{}", &uri[..at], &uri[at + 1..]);
                    let _ = (Contact::from_uri(&bad), Channel::from_uri(&bad));
                }
            }
        }
    }
}

/// Nothing of the old identity, its friends and its messages lies in the memory after a restart, and nothing of a
/// contact after it was removed.
#[test]
fn a_restart_leaves_nothing_behind() {
    use crate::node::{Channel, Config, Contact, Node, Now, Timing};
    type Mine = Node<fn(&mut [u8]), 4, 2, 4, 2>;
    let timing = Timing { empty_us: 50_000, full_us: 700_000 };
    let config = Config { silent: false, ..Config::new("Ann", timing) };
    let person = |seed: u8| Identity::from_seed(&[seed; 32]).unwrap();
    let (old, friend, gone) = (person(2), person(3), person(4));
    let mut node: Box<Mine> = Box::new(Node::new(old.clone(), config, |b| b.fill(9)));
    let now = Now { ms: 1000, unix: 1_800_000_000 };
    let to = node.add_contact(Contact::new(friend.public(), "A friend of old", Kind::Person)).unwrap();
    let left = node.add_contact(Contact::new(gone.public(), "Left long ago!!", Kind::Person)).unwrap();
    node.add_channel(Channel::new("Ridge", &[0x5a; 16])).unwrap();
    for text in ["The gate code is 2491", "Under the third stone"] {
        node.send_text(now, to, text).unwrap();
    }
    node.request(now, to, crate::Request::Status).unwrap();

    let secret = old.to_bytes();
    let shared = old.shared(&friend.public()).unwrap();
    let marks: [&[u8]; 8] = [
        &secret[..16],
        &secret[32..48],
        &old.public().0[..16],
        &friend.public().0[..16],
        &gone.public().0[..16],
        &shared[..16],
        &[0x5a; 16],
        b"The gate code is",
    ];
    let holds = |node: &Mine, what: &[u8]| {
        let at = core::ptr::from_ref(node).cast::<u8>();
        // Byte by byte and volatile, since some of these belong to no field.
        let all: Vec<u8> = (0..size_of::<Mine>()).map(|i| unsafe { at.add(i).read_volatile() }).collect();
        all.windows(what.len()).any(|w| w == what)
    };
    for (i, m) in marks.iter().enumerate() {
        assert!(holds(&node, m), "mark {i} should be there before");
    }
    node.remove_contact(left);
    for m in [&gone.public().0[..16], b"Left long ago!!"] {
        assert!(!holds(&node, m), "something of a removed contact is still there");
    }
    node.restart(person(5));
    for (i, m) in marks.iter().enumerate() {
        assert!(!holds(&node, m), "mark {i} is still there");
    }
}

/// Posts of a room that come again, and posts from before the first login, which are as old as they are.
#[test]
fn old_posts() {
    use crate::Event;
    use crate::model::{Freshness, Signal};
    use crate::node::{Config, Contact, ContactId, Node, Now, Timing};
    let person = |seed: u8| Identity::from_seed(&[seed; 32]).unwrap();
    let (me, room) = (person(2), person(3));
    let config = Config::new("Ann", Timing { empty_us: 50_000, full_us: 700_000 });
    let fresh = || Node::<fn(&mut [u8]), 4, 2, 4, 2>::new(me.clone(), config, |b| b.fill(9));
    let post = |time: u32, kind: u8, text: &str| {
        let mut packet =
            Packet::new(crate::wire::kind::TEXT, &[&[me.public().short(), room.public().short()]]).unwrap();
        let author: &[u8] = if kind == 2 { &[1, 2, 3, 4] } else { &[] };
        let plain = [&time.to_le_bytes(), &[kind << 2][..], author, text.as_bytes()].concat();
        packet.seal(&room.shared(&me.public()).unwrap(), &plain).unwrap();
        let mut raw = [0; MAX_PACKET];
        let len = packet.write(&mut raw);
        raw[..len].to_vec()
    };
    let unix = 1_800_000_000;
    let now = Now { ms: 1000, unix };
    let mut node = fresh();
    let id = node.add_contact(Contact::new(room.public(), "Club", Kind::Room)).unwrap();
    let hear = |node: &mut Node<_, 4, 2, 4, 2>, raw: &[u8]| {
        let signal = Signal { rssi_dbm: -90, snr_quarter_db: 8 };
        match node.receive(now, raw, signal) {
            Some(Event::Post { freshness, .. } | Event::Text { freshness, .. }) => freshness,
            other => panic!("{other:?}"),
        }
    };
    let month = 30 * 86_400;
    let posts = [post(unix - month, 2, "First"), post(unix - 60, 2, "Second")];
    for raw in &posts {
        assert_eq!(hear(&mut node, raw), Freshness::New);
    }
    // A text of the room itself must not hide posts from the next login.
    assert_eq!(hear(&mut node, &post(unix, 0, "Closed today")), Freshness::New);
    assert_eq!(node.contact(ContactId(id.0)).unwrap().synced, unix - 60);
    let stored = node.contact(id).unwrap().to_bytes();
    let mut node = fresh();
    node.add_contact(Contact::from_bytes(&stored).unwrap()).unwrap();
    for raw in &posts {
        assert_eq!(hear(&mut node, raw), Freshness::Old);
    }
    assert_eq!(hear(&mut node, &post(unix - 30, 2, "Third")), Freshness::New);
}

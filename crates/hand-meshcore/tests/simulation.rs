//! Our nodes among themselves, with a small repeater written for this test. How they get along with the original is in
//! `interop.rs`.
mod air;

use air::*;
use hand_meshcore::model::{Kind, Position, Signal};
use hand_meshcore::*;
use std::collections::HashSet;

/// Repeats what the description of the protocol says a repeater repeats, on the bare bytes.
struct Repeater {
    hash: u8,
    seen: HashSet<Vec<u8>>,
    queue: Vec<(u64, Vec<u8>)>,
    dice: Dice,
    /// Changed from outside to test a path that no longer works.
    dead: bool,
}

impl Repeater {
    fn new(hash: u8) -> Self {
        Self { hash, seen: HashSet::new(), queue: vec![], dice: Dice(hash as u64), dead: false }
    }
}

impl Station for Repeater {
    fn step(&mut self, ms: u64, busy: bool) -> Option<Vec<u8>> {
        let at = self.queue.iter().position(|(due, _)| *due <= ms)?;
        if busy {
            self.queue[at].0 = ms + 120 + self.dice.next() % 240;
            return None;
        }
        Some(self.queue.remove(at).1)
    }
    fn hear(&mut self, ms: u64, raw: &[u8], _: Signal) {
        let (header, hops) = (raw[0], (raw[1] & 63) as usize);
        let mut raw = raw.to_vec();
        let mut id = raw[2 + hops..].to_vec();
        id.push(header >> 2);
        if self.dead || self.seen.contains(&id) {
            return;
        }
        match header & 3 {
            1 => {
                raw.insert(2 + hops, self.hash);
                raw[1] += 1;
            }
            2 if hops > 0 && raw[2] == self.hash => {
                raw.remove(2);
                raw[1] -= 1;
            }
            _ => return,
        }
        self.seen.insert(id);
        self.queue.push((ms + self.dice.next() % 300, raw));
    }
    fn sent(&mut self, _: u64, _: u32) {}
}

macro_rules! run {
    ($air:expr, $ms:expr, $($station:expr),*) => { $air.run(&mut [$(&mut $station),*], $ms) };
}

/// Ann - 0xA1 - 0xB2 - Bob, and Cleo next to Bob.
fn network() -> (Air, Mine, Repeater, Repeater, Mine, Mine) {
    let air = Air::new(5, &[(0, 1), (1, 2), (2, 3), (2, 4), (3, 4)]);
    (air, Mine::new("Ann", 11), Repeater::new(0xA1), Repeater::new(0xB2), Mine::new("Bob", 12), Mine::new("Cleo", 15))
}

#[test]
fn messages_find_their_way_and_then_keep_to_it() {
    let (mut air, mut ann, mut r1, mut r2, mut bob, mut cleo) = network();
    let place = Position::new(47_620_500, -122_349_300);
    ann.node.advertise(now(air.ms), Reach::Everyone, None).unwrap();
    run!(air, 5000, ann, r1, r2, bob, cleo);
    bob.node.advertise(now(air.ms), Reach::Everyone, place).unwrap();
    run!(air, 5000, ann, r1, r2, bob, cleo);
    assert!(ann.has("advert Bob Person 2") && bob.has("advert Ann Person 2"), "{:?}", ann.log);
    let b = ann.id("Bob");
    assert_eq!(ann.node.contact(b).unwrap().position, place);
    assert!(ann.node.contact(b).unwrap().path.is_none());

    let text = "Hello Bob — 你好";
    ann.node.send_text(now(air.ms), b, text).unwrap();
    run!(air, 10_000, ann, r1, r2, bob, cleo);
    assert!(bob.log.iter().any(|l| l.ends_with(text) && l.contains("flood")), "{:?}", bob.log);
    assert!(ann.has("relayed 0 [a1]") && ann.has("delivered 0"), "{:?}", ann.log);
    // Both know the way now, seen from their own side.
    let way =
        |m: &Mine, n| m.node.contact(m.id(n)).unwrap().path.unwrap().repeaters().map(|h| h[0]).collect::<Vec<_>>();
    assert_eq!((way(&ann, "Bob"), way(&bob, "Ann")), (vec![0xA1, 0xB2], vec![0xB2, 0xA1]));

    let before = air.transmissions;
    let id = bob.node.send_text(now(air.ms), bob.id("Ann"), "Along the path").unwrap();
    run!(air, 10_000, ann, r1, r2, bob, cleo);
    assert!(ann.has("text 0 direct Along the path"), "{:?}", ann.log);
    assert!(bob.has(&format!("relayed {} [b2]", id.0)) && bob.has(&format!("delivered {}", id.0)), "{:?}", bob.log);
    assert_eq!(air.transmissions - before, 6, "message and acknowledgement over three hops, nothing more");
}

#[test]
fn broken_path_is_replaced() {
    let (mut air, mut ann, mut r1, mut r2, mut bob, mut cleo) = network();
    for m in [&mut ann, &mut bob] {
        m.node.advertise(now(air.ms), Reach::Everyone, None).unwrap();
        air.ms += 5000;
    }
    run!(air, 10_000, ann, r1, r2, bob, cleo);
    ann.node.send_text(now(air.ms), ann.id("Bob"), "one").unwrap();
    run!(air, 10_000, ann, r1, r2, bob, cleo);
    assert!(ann.has("delivered 0"), "{:?}", ann.log);
    // The second repeater disappears, and Cleo's place is taken by another one.
    r2.dead = true;
    let mut r3 = Repeater::new(0xC3);
    (air.links[1][4], air.links[4][1]) = (Some(20), Some(20));
    let start = air.transmissions;
    ann.node.send_text(now(air.ms), ann.id("Bob"), "two").unwrap();
    run!(air, 60_000, ann, r1, r2, bob, r3);
    assert!(ann.has("delivered 1"), "{:?}", ann.log);
    assert_eq!(bob.count("text"), 2, "{:?}", bob.log);
    assert!(air.transmissions - start < 25);
    let way = ann.node.contact(ann.id("Bob")).unwrap().path.unwrap();
    assert_eq!(way.repeaters().map(|h| h[0]).collect::<Vec<_>>(), [0xA1, 0xC3]);
}

/// With 15 % of all receptions lost besides the collisions, a text may fail, but what is shown is never doubled and
/// never wrong, and "delivered" is always true.
///
/// What can be expected: over three hops there and three back, one try gets through with 0.85^6 = 38 %, and one of four
/// tries with 85 %, before collisions.
#[test]
fn losses_and_collisions() {
    let clean = crowd(0);
    let lossy = crowd(150);
    println!("delivered: {clean} % without losses, {lossy} % with");
    assert!(clean >= 95 && lossy >= 70, "{clean} {lossy}");
}

fn crowd(loss_permille: u64) -> usize {
    let (mut air, mut ann, mut r1, mut r2, mut bob, mut cleo) = network();
    for m in [&mut ann, &mut bob, &mut cleo] {
        for (name, seed) in [("Ann", 11), ("Bob", 12), ("Cleo", 15)] {
            // Nobody becomes their own contact.
            m.node.add_contact(Contact::new(identity(seed).public(), name, Kind::Person));
        }
        assert_eq!(m.node.contacts().count(), 2);
    }
    air.loss_permille = loss_permille;
    let mut sent = vec![];
    for i in 0..60 {
        // All three at the same moment.
        for (m, to) in [(&mut ann, "Bob"), (&mut bob, "Cleo"), (&mut cleo, "Ann")] {
            let text = format!("{to} {i}");
            if let Ok(id) = m.node.send_text(now(air.ms), m.id(to), &text) {
                sent.push((to, text, m.node.config().name.as_str().to_string(), id));
            }
        }
        run!(air, 25_000, ann, r1, r2, bob, cleo);
    }
    run!(air, 120_000, ann, r1, r2, bob, cleo);
    let (mut delivered, mut ends) = (0, 0);
    for (to, text, from, id) in &sent {
        let find =
            |name: &str| [&ann, &bob, &cleo].into_iter().find(|m| m.node.config().name.as_str() == name).unwrap();
        let shown = find(to).log.iter().filter(|l| l.starts_with("text") && l.ends_with(&format!(" {text}"))).count();
        let ok = find(from).log.iter().any(|l| *l == format!("delivered {}", id.0));
        let failed = find(from).log.iter().any(|l| *l == format!("failed {}", id.0));
        assert!(shown <= 1, "{text} shown {shown} times");
        assert!(!ok || shown == 1, "{text} delivered but not shown");
        assert!(ok != failed, "{text}: exactly one end");
        delivered += ok as usize;
        ends += 1;
    }
    println!("{delivered} of {ends} delivered, {} transmissions, {} collisions", air.transmissions, air.collisions);
    assert!(air.collisions > 20 && ends > 150);
    delivered * 100 / ends
}

#[test]
fn channels() {
    let (mut air, mut ann, mut r1, mut r2, mut bob, mut cleo) = network();
    let key = [5; 16];
    let c = ann.node.add_channel(Channel::new("Hike", &key)).unwrap();
    bob.node.add_channel(Channel::new("Public", &Channel::PUBLIC_KEY)).unwrap();
    bob.node.add_channel(Channel::new("Hike", &key)).unwrap();
    cleo.node.add_channel(Channel::new("Hike", &[6; 16])).unwrap();
    let limit = ann.node.channel_text_limit();
    assert_eq!(limit, 160 - 5);
    let long = "x".repeat(limit);
    for text in ["At the lake: come over", &long] {
        ann.node.send_to_channel(now(air.ms), c, text).unwrap();
        run!(air, 40_000, ann, r1, r2, bob, cleo);
        assert!(bob.has(&format!("channel 1 Ann: {text}")), "{:?}", bob.log);
    }
    assert_eq!(ann.node.send_to_channel(now(air.ms), c, &"x".repeat(limit + 1)), Err(SendError::TooLong));
    assert_eq!(ann.log, ["relayed 0 [a1]", "relayed 1 [a1]"], "and no failure");
    assert_eq!(cleo.log, [""; 0], "another key");
    ann.node.send_channel_data(now(air.ms), c, 0x1234, &[9; 165]).unwrap();
    assert_eq!(ann.node.send_channel_data(now(air.ms), c, 0x1234, &[9; 166]), Err(SendError::TooLong));
    run!(air, 10_000, ann, r1, r2, bob, cleo);
    assert!(bob.has("data 1 4660 [09, 09"), "{:?}", bob.log);
}

#[test]
fn silent_node_sends_nothing() {
    let (mut air, mut ann, mut r1, mut r2, mut bob, mut cleo) = network();
    bob.node.set_config(Config { silent: true, ..*bob.node.config() });
    assert!(Config::new("x", bob.node.config().timing).silent, "the default");
    ann.node.advertise(now(air.ms), Reach::Everyone, None).unwrap();
    run!(air, 5000, ann, r1, r2, bob, cleo);
    // Ann got Bob's card in another way.
    let b = ann.node.add_contact(Contact::new(identity(12).public(), "Bob", Kind::Person)).unwrap();
    ann.node.send_text(now(air.ms), b, "Are you there?").unwrap();
    let a = bob.id("Ann");
    for result in [
        bob.node.advertise(now(air.ms), Reach::Neighbours, None),
        bob.node.send_text(now(air.ms), a, "x").map(|_| ()),
        bob.node.log_in(now(air.ms), a, "x"),
        bob.node.discover(now(air.ms)),
    ] {
        assert_eq!(result, Err(SendError::Silent));
    }
    run!(air, 60_000, ann, r1, r2, bob, cleo);
    assert_eq!(bob.count("text"), 1, "three tries, shown once: {:?}", bob.log);
    assert!(ann.has("failed 0"));
    assert!(air.record.iter().all(|(from, _)| *from != 3));
}

#[test]
fn contacts_survive_storage_and_damage() {
    let (mut air, mut ann, mut r1, mut r2, mut bob, mut cleo) = network();
    bob.node.advertise(now(air.ms), Reach::Everyone, Position::new(-33_000_000, 151_000_000)).unwrap();
    bob.node.add_contact(Contact::new(identity(11).public(), "Ann", Kind::Person));
    run!(air, 5000, ann, r1, r2, bob, cleo);
    ann.node.send_text(now(air.ms), ann.id("Bob"), "x").unwrap();
    run!(air, 15_000, ann, r1, r2, bob, cleo);
    let changed = ann.node.take_changed().unwrap();
    assert!(ann.node.take_changed().is_none());
    ann.node.set_favourite(changed, true);
    let contact = ann.node.contact(changed).unwrap();
    let record = contact.to_bytes();
    let back = Contact::from_bytes(&record).unwrap();
    assert_eq!(back.to_bytes(), record);
    assert_eq!((back.path, back.position, back.favourite), (contact.path, contact.position, true));
    assert!(back.path.is_some());
    let mut dice = Dice(1);
    for _ in 0..20_000 {
        let mut bad = record;
        for _ in 0..1 + dice.next() % 6 {
            bad[(dice.next() % CONTACT_RECORD as u64) as usize] = dice.next() as u8;
        }
        if let Some(c) = Contact::from_bytes(&bad) {
            let _ = c.card();
            assert_eq!(Contact::from_bytes(&c.to_bytes()).unwrap().path, c.path);
        }
    }
}

#[test]
fn full_tables_keep_what_matters() {
    let mut ann = Mine::new("Ann", 11);
    for i in 0..40u8 {
        let mut contact = Contact::new(PublicKey([i + 1; 32]), "old", Kind::Repeater);
        contact.heard = i as u32;
        (contact.favourite, contact.lasting) = (i % 4 == 0, false);
        assert!(ann.node.add_contact(contact).is_some());
    }
    let kept: Vec<_> = ann.node.contacts().map(|(_, c)| c.heard).collect();
    assert_eq!(kept.len(), 16);
    assert_eq!(kept.iter().filter(|h| *h % 4 == 0).count(), 10, "all favourites: {kept:?}");
    ann.node.set_config(Config { replace_contacts: false, ..*ann.node.config() });
    assert!(ann.node.add_contact(Contact::new(PublicKey([99; 32]), "new", Kind::Person)).is_none());
}

/// Bytes from the air can be anything. Damaged copies of real packets, in every order, must never cause a panic, and a
/// damaged advert must never change a contact.
#[test]
fn random_damage() {
    let (mut air, mut ann, mut r1, mut r2, mut bob, mut cleo) = network();
    let key = [5; 16];
    for m in [&mut ann, &mut bob] {
        m.node.add_channel(Channel::new("Hike", &key)).unwrap();
        m.node.advertise(now(air.ms), Reach::Everyone, None).unwrap();
        air.ms += 3000;
    }
    run!(air, 5000, ann, r1, r2, bob, cleo);
    ann.node.send_text(now(air.ms), ann.id("Bob"), "text").unwrap();
    ann.node.send_to_channel(now(air.ms), ChannelId(0), "text").unwrap();
    run!(air, 20_000, ann, r1, r2, bob, cleo);
    ann.node.send_text(now(air.ms), ann.id("Bob"), "text along the path").unwrap();
    ann.node.trace(now(air.ms), ann.id("Bob")).unwrap();
    ann.node.discover(now(air.ms)).unwrap();
    ann.node.request(now(air.ms), ann.id("Bob"), Request::Status).unwrap();
    run!(air, 20_000, ann, r1, r2, bob, cleo);
    let real: Vec<_> = air.record.iter().map(|(_, raw)| raw.clone()).collect();
    let mut kinds: Vec<_> = real.iter().map(|r| r[0] >> 2).collect();
    kinds.sort();
    kinds.dedup();
    assert!(kinds.len() >= 7, "{kinds:?}");

    let mut dice = Dice(3);
    let signal = Signal { rssi_dbm: -100, snr_quarter_db: 0 };
    let names = |m: &Mine| m.node.contacts().map(|(_, c)| c.name).collect::<Vec<_>>();
    let before = names(&bob);
    let mut ms = air.ms;
    for _ in 0..200_000 {
        let mut raw = real[dice.next() as usize % real.len()].clone();
        for _ in 0..1 + dice.next() % 4 {
            match dice.next() % 4 {
                0 => raw.truncate(dice.next() as usize % (raw.len() + 1)),
                1 if raw.len() < 250 => raw.push(dice.next() as u8),
                _ if !raw.is_empty() => {
                    let at = dice.next() as usize % raw.len();
                    raw[at] = dice.next() as u8;
                }
                _ => {}
            }
        }
        ms += 7;
        for m in [&mut ann, &mut bob] {
            m.hear(ms, &raw, signal);
            if let Some(raw) = m.step(ms, false) {
                m.sent(ms, airtime_us(raw.len()));
            }
            m.log.clear();
        }
    }
    assert_eq!(names(&bob), before);
}

/// What Ann is told and sends in a short exchange with Bob: everything that a fresh node does.
fn exchange(mut ann: Mine) -> (Vec<String>, Vec<(usize, Vec<u8>)>) {
    ann.log.clear();
    let mut air = Air::new(2, &[(0, 1)]);
    let mut bob = Mine::new("Bob", 12);
    for n in [&mut ann.node, &mut bob.node] {
        n.add_channel(Channel::new("Public", &Channel::PUBLIC_KEY)).unwrap();
    }
    ann.node.advertise(now(air.ms), Reach::Everyone, None).unwrap();
    run!(air, 5000, ann, bob);
    bob.node.advertise(now(air.ms), Reach::Everyone, None).unwrap();
    run!(air, 5000, ann, bob);
    let (to_bob, to_ann) = (ann.id("Bob"), bob.id("Ann"));
    ann.node.send_text(now(air.ms), to_bob, "Hello Bob").unwrap();
    bob.node.send_text(now(air.ms), to_ann, "Hello Ann").unwrap();
    run!(air, 30_000, ann, bob);
    ann.node.send_to_channel(now(air.ms), ChannelId(0), "Anybody there?").unwrap();
    run!(air, 40_000, ann, bob);
    assert!(ann.has("text 0") && ann.has("delivered") && bob.has("text 0") && bob.has("channel 0"), "{:?}", ann.log);
    let contact = ann.node.contact(to_bob).unwrap();
    ann.log.push(format!("{:?} {contact:?}", ann.node.config()));
    (ann.log.clone(), air.record)
}

#[test]
fn a_restarted_node_is_a_fresh_one() {
    // It has been somebody else, with friends, a channel of its own and things that still wait.
    let mut air = Air::new(3, &[(0, 1), (0, 2)]);
    let (mut ann, mut cleo, mut dan) = (Mine::new("Ann", 15), Mine::new("Cleo", 16), Mine::new("Dan", 17));
    cleo.node.advertise(now(air.ms), Reach::Everyone, None).unwrap();
    run!(air, 5000, ann, cleo, dan);
    dan.node.advertise(now(air.ms), Reach::Everyone, None).unwrap();
    ann.node.add_channel(Channel::new("Ridge", &[7; 16])).unwrap();
    run!(air, 5000, ann, cleo, dan);
    ann.node.send_text(now(air.ms), ann.id("Cleo"), "On my way").unwrap();
    run!(air, 20_000, ann, cleo, dan);
    ann.node.send_text(now(air.ms), ann.id("Dan"), "Never sent").unwrap();
    ann.node.request(now(air.ms), ann.id("Cleo"), Request::Status).unwrap();

    ann.node.restart(identity(11));
    assert_eq!((ann.node.contacts().count(), ann.node.channels().count()), (0, 0));
    assert_eq!((ann.node.wake_at(), ann.node.take_changed()), (None, None));
    assert_eq!(ann.node.identity().public(), identity(11).public());
    // The generator stays, and has been used: a fresh node gets it as it is now.
    let fresh = Mine::with("Ann", 11, ann.random.0.get());
    assert_eq!(exchange(ann), exchange(fresh));
}

#[test]
fn nobody_reads_for_the_old_identity() {
    // Once as it is, to see that the message would arrive.
    for restarts in [false, true] {
        let mut air = Air::new(2, &[(0, 1)]);
        let (mut ann, mut bob) = (Mine::new("Ann", 11), Mine::new("Bob", 12));
        ann.node.advertise(now(air.ms), Reach::Everyone, None).unwrap();
        run!(air, 5000, ann, bob);
        bob.node.advertise(now(air.ms), Reach::Everyone, None).unwrap();
        run!(air, 5000, ann, bob);
        let known = ann.node.contact(ann.id("Bob")).unwrap().clone();
        if restarts {
            ann.node.restart(identity(15));
            // Even if Bob is known again.
            ann.node.add_contact(known).unwrap();
        }
        bob.node.send_text(now(air.ms), bob.id("Ann"), "For the old one").unwrap();
        run!(air, 120_000, ann, bob);
        assert_eq!((ann.has("text"), bob.has("delivered")), (!restarts, !restarts), "{:?}", ann.log);
        assert_eq!(bob.has("failed"), restarts);
    }
}

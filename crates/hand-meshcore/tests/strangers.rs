//! What somebody can do who only has a radio: write to us, record packets, change those parts of them that nothing
//! protects, and send them again later.
mod air;

use air::*;
use hand_meshcore::model::{Freshness, Kind, Signal};
use hand_meshcore::*;

const SIGNAL: Signal = Signal { rssi_dbm: -100, snr_quarter_db: 0 };
const DAY: u32 = 86_400;
/// Devices without a clock of their own start here.
const UNSET: u32 = 1_715_770_351;

/// The next packet a node sends within some seconds.
fn next(node: &mut Ours, ms: &mut u64) -> Option<Vec<u8>> {
    let mut out = [0; MAX_PACKET];
    (0..100).find_map(|_| {
        *ms += 100;
        let len = node.outgoing(now(*ms), &mut out)?;
        node.sent(now(*ms), 0);
        Some(out[..len].to_vec())
    })
}

/// A flood packet as it looks after so many repeaters.
fn repeated(raw: &[u8], size: usize, hops: usize) -> Vec<u8> {
    assert_eq!((raw[0] & 3, raw[1] & 63), (1, 0), "a flood that nobody has repeated yet");
    let way = (0..size * hops).map(|i| i as u8 + 1);
    [raw[0], ((size - 1) << 6 | hops) as u8].into_iter().chain(way).chain(raw[2..].iter().copied()).collect()
}

/// Everything that goes along a path, for every size of hash and every length that a packet can carry.
#[test]
fn paths_of_every_length() {
    let mut refused = 0;
    for (size, longest) in [(2, 32), (1, 63), (3, 21)] {
        for (hops, kind) in (0..=longest).rev().flat_map(|h| [(h, Kind::Repeater), (h, Kind::Person)]) {
            let case = format!("{hops} hops of {size} to a {kind:?}");
            let (mut ann, mut eve) = (Mine::new("Ann", 11).node, Mine::new("Eve", 12).node);
            let mut contact = Contact::new(identity(12).public(), "Eve", kind);
            contact.lasting = false;
            let to = ann.add_contact(contact).unwrap();
            eve.add_contact(Contact::new(identity(11).public(), "Ann", Kind::Person)).unwrap();
            let mut ms = 1000;

            // The answer tells Ann the way that her packet has taken.
            ann.send_text(now(ms), to, "Who are you?").unwrap();
            let raw = next(&mut ann, &mut ms).unwrap();
            assert!(eve.receive(now(ms), &repeated(&raw, size, hops), SIGNAL).is_some());
            let answer = next(&mut eve, &mut ms).unwrap();
            let event = ann.receive(now(ms), &repeated(&answer, size, hops), SIGNAL);
            assert!(matches!(event, Some(Event::Delivered { .. })), "{case}");
            let path = ann.contact(to).unwrap().path.unwrap();
            assert_eq!((path.hash_size(), path.hops() as usize), (size, hops));
            // She tells Eve in turn.
            let raw = next(&mut ann, &mut ms).unwrap();
            assert_eq!(raw[2..2 + size * hops], *path.repeaters().collect::<Vec<_>>().concat());

            let stored = ann.contact(to).unwrap().to_bytes();
            assert_eq!(Contact::from_bytes(&stored).unwrap().path, Some(path), "{case}");

            // The longest text, there and acknowledged.
            ann.send_text(now(ms), to, &"x".repeat(MAX_TEXT)).unwrap();
            let raw = next(&mut ann, &mut ms).unwrap();
            // What is left when every repeater has taken itself out.
            let arrived = [&raw[..1], &[0], &raw[2 + size * hops..]].concat();
            assert!(matches!(eve.receive(now(ms), &arrived, SIGNAL), Some(Event::Text { .. })), "{case}");
            ann.tick(now(ms + 1_000_000));

            // There, and back the same way. A person does not take part, a repeater turns it round.
            let short = size.min(2);
            let mut way: Vec<_> = path.repeaters().map(|h| h[..short].to_vec()).collect();
            let back: Vec<_> = way.iter().rev().cloned().collect();
            if kind == Kind::Person {
                way.extend(back.into_iter().skip(1));
            } else {
                way.push(identity(12).public().0[..short].to_vec());
                way.extend(back);
            }
            let result = ann.trace(now(ms), to);
            if way.is_empty() || way.len() > 63 {
                // Each step adds a byte to the path, and a path has at most 63 entries.
                assert_eq!(result, Err(if way.is_empty() { SendError::Unknown } else { SendError::TooLong }), "{case}");
                refused += 1;
                continue;
            }
            assert_eq!(result, Ok(()), "{case}");
            let raw = loop {
                let raw = next(&mut ann, &mut ms).expect("the trace is sent");
                if raw[0] == 9 << 2 | 2 {
                    break raw;
                }
            };
            assert_eq!((raw[1], raw[10] as usize, &raw[11..]), (0, short - 1, &way.concat()[..]), "{case}");
            let snr: Vec<_> = (0..way.len()).map(|i| i as u8 + 100).collect();
            let back = [&raw[..1], &[way.len() as u8], &snr, &raw[2..]].concat();
            let Some(Event::Trace { snr: s, hashes, size, .. }) = ann.receive(now(ms), &back, SIGNAL) else {
                panic!("no answer: {case}")
            };
            assert_eq!((s, hashes, size as usize), (&snr[..], &way.concat()[..], short), "{case}");
        }
    }
    assert!(refused > 60);
}

/// A text from one node to another, as it goes over the air. Nobody waits for the acknowledgement.
fn write(from: &mut Ours, to: ContactId, now: Now, text: &str) -> Vec<u8> {
    from.send_text(now, to, text).unwrap();
    let mut out = [0; MAX_PACKET];
    let len = from.outgoing(now, &mut out).unwrap();
    from.sent(now, 0);
    let config = *from.config();
    from.set_config(Config { silent: true, ..config });
    while from.tick(now).is_some() {}
    from.set_config(config);
    out[..len].to_vec()
}

fn read(node: &mut Ours, now: Now, raw: &[u8]) -> Option<(String, Freshness)> {
    match node.receive(now, raw, SIGNAL) {
        Some(Event::Text { text, freshness, .. }) => Some((text.into(), freshness)),
        _ => None,
    }
}

/// Ann and Bob, who know each other.
fn friends() -> (Ours, Ours, ContactId) {
    let (mut ann, mut bob) = (Mine::new("Ann", 11).node, Mine::new("Bob", 12).node);
    ann.add_contact(Contact::new(identity(12).public(), "Bob", Kind::Person)).unwrap();
    let to_ann = bob.add_contact(Contact::new(identity(11).public(), "Ann", Kind::Person)).unwrap();
    (ann, bob, to_ann)
}

/// Switched off and on again: what is left is what had to be stored.
fn restarted(mut ann: Ours) -> Ours {
    let mut new = Mine::new("Ann", 11).node;
    while let Some(id) = ann.take_changed() {
        new.add_contact(Contact::from_bytes(&ann.contact(id).unwrap().to_bytes()).unwrap()).unwrap();
    }
    new
}

#[test]
fn a_recorded_message_is_not_new() {
    for restart in [true, false] {
        let (mut ann, mut bob, to_ann) = friends();
        let mut at = now(1000);
        let mut say = |ann: &mut Ours, text: &str| {
            at.unix += 60;
            at.ms += 60_000;
            let raw = write(&mut bob, to_ann, at, text);
            (read(ann, at, &raw), at, raw)
        };
        let mut recorded = vec![];
        for text in ["Come to the lake", "Not today"] {
            let (shown, _, raw) = say(&mut ann, text);
            assert_eq!(shown, Some((text.into(), Freshness::New)));
            recorded.push((text, raw));
        }
        if restart {
            ann = restarted(ann);
        } else {
            // More than the node remembers packets and texts for.
            for i in 0..200 {
                assert_eq!(say(&mut ann, &format!("{i}")).0.unwrap().1, Freshness::New);
            }
        }
        for (text, raw) in recorded {
            let (_, at, _) = say(&mut Mine::new("Nobody", 13).node, "");
            // It is shown, since it can also be a real one that was delayed.
            assert_eq!(read(&mut ann, at, &raw), Some((text.into(), Freshness::Old)), "restart: {restart}");
        }
        assert_eq!(say(&mut ann, "Now").0.unwrap().1, Freshness::New);
    }
}

/// Whatever clock a sender has, each message is shown, and once the clock is right all is well again.
#[test]
fn senders_with_a_wrong_clock() {
    use Freshness::*;
    let (mut ann, mut bob, to_ann) = friends();
    let mut ms = 0;
    let mut recorded = vec![];
    let mut say = |ann: &mut Ours, ours: u32, theirs: u32| {
        // The time that Bob's node sends never goes back while it runs.
        bob.restart(identity(12));
        bob.add_contact(Contact::new(identity(11).public(), "Ann", Kind::Person)).unwrap();
        ms += 1000;
        let text = format!("at {ms}");
        let raw = write(&mut bob, to_ann, Now { ms, unix: theirs }, &text);
        recorded.push(raw.clone());
        let (shown, freshness) = read(ann, Now { ms, unix: ours }, &raw).expect("never lost");
        assert_eq!(shown, text);
        freshness
    };
    let mut seen = vec![];
    for (ours, theirs, expected) in [
        // Not set yet: nothing to compare the first one with but our clock.
        (UNIX, UNSET, Old),
        (UNIX + 10, UNSET + 10, New),
        (UNIX + 20, UNIX + 20, New),
        // Restarted, and set again.
        (UNIX + 30, UNSET, Old),
        (UNIX + 40, UNSET + 10, Old),
        (UNIX + 50, UNIX + 50, New),
        // Some hours ahead, as with a wrong time zone, and right again.
        (UNIX + 60, UNIX + 60 + 5 * 3600, New),
        (UNIX + 70, UNIX + 70, Old),
        (UNIX + 6 * 3600, UNIX + 6 * 3600, New),
        // Ten years ahead. The first one with the right time could be any old one.
        (UNIX + 7 * 3600, UNIX + 3650 * DAY, Ahead),
        (UNIX + 7 * 3600 + 10, UNIX + 3650 * DAY + 10, Ahead),
        (UNIX + 7 * 3600 + 20, UNIX + 7 * 3600 + 20, Old),
        (UNIX + 7 * 3600 + 30, UNIX + 7 * 3600 + 30, New),
        // Now ours is not set, and then Bob's is wrong too.
        (0, UNIX + 7 * 3600 + 40, New),
        (0, UNIX + 3650 * DAY, New),
        (UNIX + 8 * 3600, UNIX + 8 * 3600, Old),
        (UNIX + 8 * 3600 + 10, UNIX + 8 * 3600 + 10, New),
    ] {
        seen.push((say(&mut ann, ours, theirs), expected));
    }
    assert!(seen.iter().all(|(is, should)| is == should), "{seen:?}");
    // And none of them gets through as a new one later.
    let mut ann = restarted(ann);
    let at = Now { ms: 1_000_000, unix: UNIX + 9 * 3600 };
    for raw in &recorded {
        assert_ne!(read(&mut ann, at, raw).unwrap().1, New);
    }
}

/// Adding somebody again, for example from a scanned code, does not open the door for old recordings.
#[test]
fn adding_again_keeps_the_last_time() {
    let (mut ann, mut bob, to_ann) = friends();
    let raw = write(&mut bob, to_ann, now(1000), "Yes");
    assert_eq!(read(&mut ann, now(1000), &raw).unwrap().1, Freshness::New);
    ann.add_contact(Contact::new(identity(12).public(), "Bob", Kind::Person)).unwrap();
    let mut ann = restarted(ann);
    assert_eq!(read(&mut ann, now(9000), &raw).unwrap().1, Freshness::Old);
}

fn stranger(seed: u32) -> Identity {
    let mut seeds = (0..=255).map(|i| {
        let mut bytes = [i; 32];
        bytes[..4].copy_from_slice(&seed.to_le_bytes());
        bytes
    });
    seeds.find_map(|s| Identity::from_seed(&s)).unwrap()
}

fn introduction(me: Identity, now: Now) -> Vec<u8> {
    let mut node: Ours = Node::new(me, config("Stranger"), Shared::new(1));
    node.advertise(now, Reach::Neighbours, None).unwrap();
    let mut out = [0; MAX_PACKET];
    let len = node.outgoing(now, &mut out).unwrap();
    out[..len].to_vec()
}

/// What was written by the one with this key is not kept any more.
fn read_and_deleted(ann: &mut Ours, key: &PublicKey) {
    let id = ann.find(key).unwrap();
    assert!(ann.contact(id).unwrap().written);
    ann.set_written(id, false);
}

/// Somebody who shows up and writes one message.
fn visit(ann: &mut Ours, seed: u32, ms: u64) -> (PublicKey, bool, Option<String>) {
    let me = stranger(seed);
    let key = me.public();
    let mut stranger: Ours = Node::new(me, config("Stranger"), Shared::new(seed as u64 + 1));
    let to_ann = stranger.add_contact(Contact::new(ann.identity().public(), "Ann", Kind::Person)).unwrap();
    stranger.advertise(now(ms), Reach::Neighbours, None).unwrap();
    let mut ms = ms;
    let advert = next(&mut stranger, &mut ms).unwrap();
    let new = matches!(ann.receive(now(ms), &advert, SIGNAL), Some(Event::Advert { contact: Some(_), new: true, .. }));
    let raw = write(&mut stranger, to_ann, now(ms + 1000), "Buy now");
    (key, new, read(ann, now(ms + 1000), &raw).map(|t| t.0))
}

#[test]
fn strangers_give_way_and_friends_stay() {
    // The table has 16 places.
    let mut ann = Mine::new("Ann", 11).node;
    let mut ms = 1000;
    // Two who came by themselves, of whom one gets an answer, and one whose code was scanned.
    let (answered, ..) = visit(&mut ann, 1, ms);
    let (ignored, ..) = visit(&mut ann, 2, ms);
    let scanned = Contact::new(identity(12).public(), "Bob", Kind::Person);
    ann.add_contact(scanned).unwrap();
    read_and_deleted(&mut ann, &ignored);
    let id = ann.find(&answered).unwrap();
    assert!(!ann.contact(id).unwrap().lasting, "writing to us alone is not enough");
    ann.send_text(now(ms), id, "Hello").unwrap();
    assert!(ann.contact(id).unwrap().card().lasting);
    let mut keys = vec![];
    for i in 0..80 {
        ms += 60_000;
        if i == 40 {
            // The same after a restart.
            ann = restarted(ann);
        }
        let (key, new, text) = visit(&mut ann, 100 + i, ms);
        assert!(new && text.as_deref() == Some("Buy now"), "stranger {i} finds a place");
        read_and_deleted(&mut ann, &key);
        keys.push(key);
    }
    assert!(ann.find(&answered).is_some() && ann.find(&identity(12).public()).is_some());
    assert!(ann.find(&ignored).is_none());
    let left: Vec<_> = keys.iter().map(|k| ann.find(k).is_some()).collect();
    assert_eq!(left, [vec![false; 66], vec![true; 14]].concat(), "the oldest go first");

    // With friends only there is no place left, and none of them is lost.
    for (id, _) in ann.contacts().map(|(id, c)| (id, c.key)).collect::<Vec<_>>() {
        ann.set_lasting(id, true);
    }
    assert_eq!(visit(&mut ann, 7, ms), (visit(&mut Mine::new("x", 99).node, 7, ms).0, false, None));
    assert_eq!(ann.contacts().count(), 16);
}

/// Adverts with new names cost nothing, so they must not cost anybody a message.
#[test]
fn whoever_has_written_does_not_give_way_to_adverts() {
    let mut ann = Mine::new("Ann", 11).node;
    let writers: Vec<_> = (0..15).map(|i| visit(&mut ann, i, 1000).0).collect();
    let hear = |ann: &mut Ours, seed| {
        let raw = introduction(stranger(seed), now(9000));
        match ann.receive(now(9000), &raw, SIGNAL) {
            Some(Event::Advert { contact, .. }) => contact.is_some(),
            _ => panic!("it is heard all the same"),
        }
    };
    for i in 100..200 {
        assert!(hear(&mut ann, i), "there is a place for the next one");
    }
    assert!(writers.iter().all(|k| ann.find(k).is_some()));
    // With all places taken it is the advert that is dropped.
    let last = visit(&mut ann, 15, 9000).0;
    assert!(!hear(&mut ann, 201) && ann.contacts().all(|(_, c)| c.written));
    // The owner's own wish comes first, and then the oldest goes.
    ann.add_contact(Contact::new(identity(12).public(), "Bob", Kind::Person)).unwrap();
    ann.import(now(9000), &introduction(stranger(202), now(9000))).unwrap();
    let left: Vec<_> = writers.iter().map(|k| ann.find(k).is_some()).collect();
    assert_eq!(left, [vec![false; 2], vec![true; 13]].concat());
    assert!(ann.find(&last).is_some());
}

/// While our clock is not set, all are heard at the same time by it.
#[test]
fn the_oldest_go_first_without_a_clock() {
    let mut ann = Mine::new("Ann", 11).node;
    for i in 0..30 {
        let raw = introduction(stranger(i), now(1000));
        assert!(ann.receive(Now { ms: 1000, unix: 0 }, &raw, SIGNAL).is_some());
    }
    let left: Vec<_> = (0..30).filter(|i| ann.find(&stranger(*i).public()).is_some()).collect();
    assert_eq!(left, (14..30).collect::<Vec<_>>());
}

#[test]
fn whoever_is_imported_stays() {
    let mut ann = Mine::new("Ann", 11).node;
    let (heard, unheard) = (introduction(stranger(1), now(1000)), introduction(stranger(2), now(1000)));
    ann.receive(now(1000), &heard, SIGNAL).unwrap();
    for (raw, seed) in [(&heard, 1), (&unheard, 2)] {
        let id = ann.import(now(1000), raw).unwrap();
        let contact = ann.contact(id).unwrap();
        assert!(contact.lasting && contact.key == stranger(seed).public());
    }
    let mut damaged = introduction(stranger(3), now(1000));
    damaged[60] ^= 1;
    assert_eq!(ann.import(now(1000), &damaged), None);
}

#[test]
fn a_removed_contact_is_gone() {
    let (mut ann, mut bob, to_ann) = friends();
    let b = ann.find(&identity(12).public()).unwrap();
    ann.request(now(1000), b, Request::Status).unwrap();
    ann.send_text(now(1000), b, "Not sent any more").unwrap();
    let mut other = Contact::new(identity(13).public(), "Cleo", Kind::Person);
    other.lasting = false;
    let c = ann.add_contact(other).unwrap();
    ann.send_text(now(1000), c, "This one is").unwrap();
    ann.remove_contact(b);
    assert!(ann.contact(b).is_none() && ann.find(&identity(12).public()).is_none());
    let mut ms = 1000;
    let raw = next(&mut ann, &mut ms).expect("Cleo's message");
    assert_eq!(raw[2], identity(13).public().0[0]);
    assert_eq!(next(&mut ann, &mut ms), None, "nothing goes out to him");
    assert_eq!(ann.send_text(now(ms), b, "x"), Err(SendError::Unknown));
    ann.remove_contact(b);
    ann.remove_contact(ContactId(9999));
    // He is a stranger again, and cannot write before he has introduced himself.
    let raw = write(&mut bob, to_ann, now(ms), "Hello?");
    assert_eq!(read(&mut ann, now(ms), &raw), None);
    // His place is free, for somebody new.
    let new = ann.add_contact(Contact::new(identity(15).public(), "Dan", Kind::Person));
    assert_eq!(new, Some(b));
}

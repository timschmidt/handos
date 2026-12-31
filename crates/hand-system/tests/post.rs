//! Messages over a Reticulum network, from line to line.

mod net;

use hand_rns::announce::{Contents, Stamp};
use hand_rns::identity::Identity;
use hand_rns::link::Event;
use hand_rns::lxmf::{self, Draft, Message, Profile};
use hand_rns::node::{self, Node};
use hand_rns::packet::{Kind, Packet, PacketBuf, context};
use hand_rns::resource::{Outgoing, buffer_len};
use hand_rns::stamp::{LinkSearch, Work};
use hand_system::post::{Became, Known, Told, Way};
use net::{Clock, DAY, Device, Dice, account, all, pass};

fn two() -> (Clock, Device, Device) {
    let clock = Clock::default();
    let (a, b) = (Device::new(&clock, "Anna"), Device::new(&clock, "Ben"));
    (clock, a, b)
}

/// Both know that the other is there.
fn acquainted() -> (Clock, Device, Device) {
    let (clock, mut a, mut b) = two();
    a.line.announce();
    b.line.announce();
    a.line.set_known(0, Some(Known { address: b.address(), mine: true, public: None }));
    b.line.set_known(0, Some(Known { address: a.address(), mine: true, public: None }));
    pass(&clock, &mut [&mut a, &mut b], 3_000, all);
    assert_eq!((a.heard.len(), b.heard.len()), (1, 1));
    (clock, a, b)
}

fn kind(p: &[u8]) -> Kind {
    Packet::parse(p).unwrap().header.kind
}

/// Somebody else on the network, with packets of their own making.
struct Other {
    me: Identity,
    node: Node<4, 1, 1, 8>,
}

impl Other {
    fn new() -> Self {
        let me = Identity::generate(&mut Dice);
        let mut node = Node::new(Identity::from_bytes(&me.to_bytes()));
        node.serve(lxmf::name(), None).unwrap();
        node.least[0] = node::Least { announce: Work::NONE, path_request: Work::NONE };
        Self { me, node }
    }

    fn announce(&self, name: &str, cost: Work, time: u32) -> PacketBuf {
        let mut b = [0; 64];
        let n = Profile { name: name.as_bytes(), cost }.write(&mut b).unwrap();
        let stamp = Some(Stamp { bytes: [0; 14], link_cost: Work::NONE });
        let c = Contents { name: lxmf::name(), ratchet: None, app_data: &b[..n], stamp };
        c.build(&self.me, time.into(), false, &mut Dice).unwrap()
    }

    /// Hears the announce of `d`.
    fn meet(&mut self, clock: &Clock, d: &mut Device) {
        d.line.announce();
        let mut heard = vec![];
        pass(clock, &mut [d], 2_000, |_, p| {
            heard.push(p.to_vec());
            false
        });
        for p in heard {
            _ = self.node.receive(&p, 0, 0, &mut Dice, &mut [0; 500]);
        }
        assert!(self.node.paths.get(&d.address()).is_some());
    }

    fn written(&self, to: &Device, time: u32, title: &str, text: &str) -> Vec<u8> {
        let d = Draft {
            to: to.address(),
            time: time.into(),
            title: title.as_bytes(),
            content: text.as_bytes(),
            fields: &[],
        };
        let mut b = vec![0; 8000];
        let n = d.write(&self.me, &mut b).unwrap().0;
        b.truncate(n);
        b
    }

    fn message(&self, to: &Device, time: u32, text: &str) -> PacketBuf {
        self.node.send_to(&to.address(), &[&self.written(to, time, "", text)[16..]], &mut Dice).unwrap().0
    }
}

#[test]
fn a_message_goes_there_and_an_answer_comes_back() {
    let (clock, mut a, mut b) = acquainted();
    assert_eq!((a.heard[0].name.as_str(), a.heard[0].address), ("Ben", b.address()));
    assert!(matches!(a.line.state(), (Way::Open, Told::At(t)) if t >= DAY));
    assert!(a.send(7, b.address(), DAY, "Grüße von hier"));
    pass(&clock, &mut [&mut a, &mut b], 1_000, all);
    assert_eq!(b.texts(), ["Grüße von hier"]);
    let p = &b.letters[0];
    assert_eq!((p.from, p.proven, p.time, p.public), (a.address(), true, DAY, Some(*a.me.public())));
    assert_eq!(a.became, [(7, Became::Sent), (7, Became::Delivered)]);
    b.send(1, a.address(), DAY + 1, &"x".repeat(240));
    pass(&clock, &mut [&mut a, &mut b], 1_000, all);
    assert_eq!(a.texts(), ["x".repeat(240)]);
    assert_eq!(b.became.last(), Some(&(1, Became::Delivered)));
}

/// Nothing goes anywhere that the owner has not asked for.
#[test]
fn it_is_silent_until_the_owner_wants_something() {
    let (clock, mut a, _) = two();
    let mut off = account(a.me.to_bytes(), "Anna");
    off.on = false;
    a.line.set_account(Some(&off));
    pass(&clock, &mut [&mut a], 5_000, all);
    assert_eq!((a.cable.dialled.get(), a.line.state().0), (0, Way::Off));
    a.line.set_account(Some(&hand_system::post::Account { server: "".into(), on: true, ..off }));
    pass(&clock, &mut [&mut a], 5_000, all);
    assert_eq!(a.cable.dialled.get(), 0, "without a server there is nowhere to go");
    a.online = false;
    a.line.set_account(Some(&account(a.me.to_bytes(), "Anna")));
    pass(&clock, &mut [&mut a], 5_000, all);
    assert_eq!((a.cable.dialled.get(), a.line.state().0), (0, Way::Offline));
    a.online = true;
    pass(&clock, &mut [&mut a], 60_000, |_, p| panic!("it says {p:?} by itself"));
    assert_eq!((a.cable.dialled.get(), a.line.state()), (1, (Way::Open, Told::Nothing)));
    a.line.set_account(Some(&off));
    pass(&clock, &mut [&mut a], 100, all);
    assert_eq!((a.cable.open.get(), a.line.state().0), (false, Way::Off));
}

#[test]
fn a_message_waits_for_a_network_and_for_its_receiver() {
    let (clock, mut a, mut b) = two();
    a.online = false;
    b.worker.stopped.set(true);
    a.line.set_known(0, Some(Known { address: b.address(), mine: true, public: None }));
    a.send(7, b.address(), DAY, "Later");
    pass(&clock, &mut [&mut a, &mut b], 5_000, all);
    assert!(a.became.is_empty(), "it only waits");
    a.online = true;
    // It asks where Ben is, who has not done the work for an answer yet.
    pass(&clock, &mut [&mut a, &mut b], 5_000, all);
    assert!(a.became.is_empty() && a.worker.asked.borrow().contains(&Work::PATH_REQUEST));
    b.worker.stopped.set(false);
    // Neither of them has announced anything: each answers the other's question.
    pass(&clock, &mut [&mut a, &mut b], 5_000, all);
    assert_eq!(a.became, [(7, Became::Sent), (7, Became::Delivered)]);
    assert_eq!((b.texts(), b.letters[0].proven), (vec!["Later"], true));
}

/// Who is not known is asked for, and answers without a wish of their owner.
#[test]
fn an_unknown_sender_is_asked_for_a_proof() {
    let (clock, mut a, mut b) = acquainted();
    // Ben starts anew, and has forgotten everybody.
    let mut c = Device::again(&clock, b.me.to_bytes());
    let mut same = account(b.me.to_bytes(), "Ben");
    same.stamp = b.made;
    c.line.set_account(Some(&same));
    b.online = false;
    a.send(7, b.address(), DAY, "Do you know me?");
    pass(&clock, &mut [&mut a, &mut b, &mut c], 4_000, all);
    assert_eq!(c.texts(), ["Do you know me?"]);
    assert!(c.letters[0].proven && c.letters[0].public.is_some());
    assert_eq!(a.became.last(), Some(&(7, Became::Delivered)));
}

#[test]
fn a_message_without_a_proof_is_marked_and_a_forged_one_is_not_shown() {
    let clock = Clock::default();
    let (mut a, mut x) = (Device::new(&clock, "Anna"), Other::new());
    x.meet(&clock, &mut a);
    a.give(x.message(&a, DAY, "Who am I?").as_bytes());
    let mut proofs = 0;
    pass(&clock, &mut [&mut a], 5_000, |_, p| {
        proofs += u32::from(kind(p) == Kind::Proof);
        true
    });
    assert!(a.letters.is_empty() && proofs == 0, "there may still be an answer");
    pass(&clock, &mut [&mut a], 5_000, |_, p| {
        proofs += u32::from(kind(p) == Kind::Proof);
        true
    });
    assert_eq!((a.texts(), a.letters[0].proven, proofs), (vec!["Who am I?"], false, 1));
    // Now the key is there, and somebody else writes in this name.
    a.give(x.announce("X", Work::NONE, DAY).as_bytes());
    pass(&clock, &mut [&mut a], 1_000, all);
    let mut forged = x.written(&a, DAY + 1, "", "Send me money");
    forged[40] ^= 1;
    let p = x.node.send_to(&a.address(), &[&forged[16..]], &mut Dice).unwrap().0;
    a.give(p.as_bytes());
    pass(&clock, &mut [&mut a], 20_000, |_, p| panic!("it answers {p:?}"));
    assert_eq!(a.letters.len(), 1);
}

#[test]
fn a_message_is_repeated_with_the_same_id_and_shown_once() {
    let (clock, mut a, mut b) = acquainted();
    a.send(7, b.address(), DAY, "Once");
    let (to, mut at) = (b.address(), vec![]);
    let (start, mut proofs) = (clock.ms(), 0);
    let c = clock.clone();
    // The proofs get lost for eight hours.
    pass(&clock, &mut [&mut a, &mut b], 8 * 3_600_000, |from, p| match kind(p) {
        Kind::Proof => {
            proofs += 1;
            false
        }
        Kind::Data if from == 0 && Packet::parse(p).unwrap().header.address == to => {
            at.push((c.ms() - start, p.to_vec()));
            true
        }
        _ => true,
    });
    let minutes: Vec<u64> = at.iter().map(|(t, _)| t / 60_000).collect();
    assert_eq!(minutes, [0, 0, 2, 12, 72, 252, 432], "after 30 s, 2 min, 10 min, 1 h, then every 3 h");
    assert_eq!((b.texts(), proofs), (vec!["Once"], 7), "each one is confirmed, and the owner sees one");
    assert_eq!(a.became, [(7, Became::Sent)]);
    let ids: Vec<_> = at.iter().map(|(_, p)| id(&b, p)).collect();
    assert!(ids.iter().all(|i| *i == ids[0]));
    pass(&clock, &mut [&mut a, &mut b], 3 * 3_600_000, all);
    assert_eq!(a.became.last(), Some(&(7, Became::Delivered)));
    assert_eq!(b.letters.len(), 1);
}

fn id(to: &Device, packet: &[u8]) -> [u8; 32] {
    let p = Packet::parse(packet).unwrap();
    let mut out = [0; 500];
    let plain = to.me.open([].iter(), p.data, &mut out).unwrap();
    Message::parse_opportunistic(to.address(), plain).unwrap().id
}

/// What the store keeps is enough: address, time and text.
#[test]
fn after_a_restart_it_is_still_the_same_message() {
    let (clock, mut a, mut b) = acquainted();
    a.send(7, b.address(), DAY, "Once");
    pass(&clock, &mut [&mut a, &mut b], 1_000, |_, p| kind(p) != Kind::Proof);
    assert_eq!((a.became.as_slice(), b.letters.len()), (&[(7, Became::Sent)][..], 1));
    let mut again = Device::again(&clock, a.me.to_bytes());
    again.line.set_account(Some(&account(a.me.to_bytes(), "Anna")));
    again.line.set_known(0, Some(b.known()));
    again.send(3, b.address(), DAY, "Once");
    a.online = false;
    pass(&clock, &mut [&mut again, &mut b], 10_000, all);
    assert_eq!(again.became.last(), Some(&(3, Became::Delivered)));
    assert_eq!(b.letters.len(), 1, "shown once");
}

#[test]
fn a_message_is_given_up_after_a_day() {
    let (clock, mut a, b) = two();
    a.send(7, b.address(), DAY, "Nobody");
    pass(&clock, &mut [&mut a], 86_390_000, all);
    assert!(a.became.is_empty());
    pass(&clock, &mut [&mut a], 20_000, all);
    assert_eq!(a.became, [(7, Became::Failed)]);
    // Once a quarter of an hour at most, and then once in an hour.
    assert!(a.worker.asked.borrow().len() < 32, "{}", a.worker.asked.borrow().len());
}

#[test]
fn the_work_that_a_receiver_asks_for_is_done_once() {
    let clock = Clock::default();
    let (mut a, x) = (Device::new(&clock, "Anna"), Other::new());
    let to = lxmf::delivery_address(x.me.public());
    pass(&clock, &mut [&mut a], 100, all);
    a.give(x.announce("X", Work::whole(12), DAY).as_bytes());
    a.send(7, to, DAY, "Hello");
    let mut sent = vec![];
    pass(&clock, &mut [&mut a], 160_000, |_, p| {
        sent.push(p.to_vec());
        true
    });
    let mine: Vec<_> = sent.iter().filter(|p| Packet::parse(p).unwrap().header.address == to).collect();
    assert_eq!(mine.len(), 3);
    for p in mine {
        let mut out = [0; 500];
        let plain = x.me.open([].iter(), Packet::parse(p).unwrap().data, &mut out).unwrap();
        assert!(Message::parse_opportunistic(to, plain).unwrap().work >= Work::whole(12));
    }
    assert_eq!(a.worker.asked.borrow().iter().filter(|w| **w == Work::whole(12)).count(), 1);
    // One that nobody could do in a day.
    a.give(x.announce("X", Work::whole(40), DAY + 9).as_bytes());
    pass(&clock, &mut [&mut a], 1_000, all);
    assert_eq!(a.became.last(), Some(&(7, Became::Demanding)));
}

#[test]
fn it_connects_again_with_longer_pauses() {
    let (clock, mut a, _) = two();
    a.cable.shut.set(true);
    pass(&clock, &mut [&mut a], 3_600_000, all);
    let n = a.cable.dialled.get();
    assert!((16..20).contains(&n), "{n} times in an hour");
    assert_eq!(a.line.state().0, Way::Failed);
    a.cable.shut.set(false);
    pass(&clock, &mut [&mut a], 300_000, all);
    assert_eq!(a.line.state().0, Way::Open);
    a.cut();
    pass(&clock, &mut [&mut a], 1_000, all);
    assert_eq!(a.line.state().0, Way::Failed);
    pass(&clock, &mut [&mut a], 5_000, all);
    assert_eq!(a.line.state().0, Way::Open, "a good connection is there again soon");
}

/// It is only sent when it has left, and what was lost with the connection
/// goes again.
#[test]
fn a_cut_loses_no_message() {
    let (clock, mut a, mut b) = acquainted();
    a.cable.room.set(10);
    a.send(7, b.address(), DAY, "Half of it");
    pass(&clock, &mut [&mut a], 20, all);
    a.cable.room.set(0);
    pass(&clock, &mut [&mut a], 200, all);
    assert!(a.became.is_empty(), "the server takes nothing");
    a.cut();
    a.cable.room.set(4096);
    pass(&clock, &mut [&mut a, &mut b], 10_000, all);
    assert_eq!(b.texts(), ["Half of it"]);
    assert_eq!(a.became, [(7, Became::Sent), (7, Became::Delivered)]);
}

#[test]
fn who_wants_no_strangers_hears_none_of_them() {
    let clock = Clock::default();
    let (mut a, mut x) = (Device::new(&clock, "Anna"), Other::new());
    x.meet(&clock, &mut a);
    let mut own = account(a.me.to_bytes(), "Anna");
    own.strangers = false;
    a.line.set_account(Some(&own));
    a.give(x.announce("X", Work::NONE, DAY).as_bytes());
    a.give(x.message(&a, DAY, "Hello").as_bytes());
    pass(&clock, &mut [&mut a], 20_000, |_, p| panic!("it answers {p:?}"));
    assert!(a.letters.is_empty());
    let known = Known { address: lxmf::delivery_address(x.me.public()), mine: true, public: None };
    a.line.set_known(3, Some(known));
    a.give(x.message(&a, DAY + 1, "And now?").as_bytes());
    pass(&clock, &mut [&mut a], 1_000, all);
    assert_eq!(a.texts(), ["And now?"]);
}

/// Over a link: in one packet, and as a resource. What is too long is refused.
#[test]
fn longer_messages_come_over_a_link() {
    let clock = Clock::default();
    let (mut a, mut x) = (Device::new(&clock, "Anna"), Other::new());
    x.meet(&clock, &mut a);
    a.give(x.announce("X", Work::NONE, DAY).as_bytes());
    let to = a.address();
    let keys = LinkSearch::new(&to, Work::LINK, &mut Dice).run();
    let (i, ask) = x.node.open_link(&to, keys, clock.ms()).unwrap();
    a.give(ask.as_bytes());
    let words: String = (0..500).map(|i| format!("{i} ")).collect();
    let cases = [("", "Short".to_string(), 1), ("Title", words, 1), ("", "y".repeat(4300), 1), ("", "y".repeat(4500), 0)];
    let mut open = false;
    for (n, (title, text, letters)) in cases.into_iter().enumerate() {
        let raw = x.written(&a, DAY + n as u32, title, &text);
        let mut b = vec![0; buffer_len(raw.len())];
        let mut resource: Option<Outgoing> = None;
        let (mut proven, mut refused, mut begun) = (false, false, false);
        for _ in 0..300 {
            let mut to_a = vec![];
            pass(&clock, &mut [&mut a], 20, |_, p| {
                to_a.push(p.to_vec());
                false
            });
            for p in to_a {
                let mut out = [0; 500];
                let Ok((event, reply)) = x.node.receive(&p, 0, clock.ms(), &mut Dice, &mut out) else { continue };
                reply.iter().for_each(|r| a.give(r.as_bytes()));
                let node::Event::Link { event, .. } = event else { continue };
                match event {
                    Event::Opened => open = true,
                    Event::Proof(_) => proven = true,
                    Event::ResourceProof(p) => proven = resource.as_ref().unwrap().proven(p),
                    Event::Content { context: context::RESOURCE_REQUEST, data } => {
                        let r = resource.as_mut().unwrap();
                        let mut w = r.wanted(data).unwrap();
                        while let Some(p) = r.answer(x.node.link(i).unwrap(), &mut w, &mut Dice).unwrap() {
                            a.give(p.as_bytes());
                        }
                    }
                    Event::Content { context: context::RESOURCE_REFUSE, .. } => refused = true,
                    _ => {}
                }
            }
            if open && !begun {
                begun = true;
                let l = x.node.link(i).unwrap();
                if raw.len() <= l.max_data() {
                    a.give(l.seal(0, &[&raw], &mut Dice).unwrap().as_bytes());
                } else {
                    let r = Outgoing::new(l, &[&raw], hand_rns::resource::Purpose::Data, &mut b, &mut Dice).unwrap();
                    a.give(r.offer(l, &mut Dice).unwrap().as_bytes());
                    resource = Some(r);
                }
            }
        }
        assert_eq!((a.letters.len(), proven, refused), (letters, letters > 0, letters == 0), "{title} {n}");
        assert!(a.letters.drain(..).all(|p| p.proven && p.time == DAY + n as u32));
    }
}

/// Anna and Ben know each other, and she has a long text for him.
fn long(n: usize) -> String {
    let all: String = (0..).map(|i| format!("{i}. Grüße, ")).take(n).collect();
    all[..all.floor_char_boundary(n)].into()
}

/// Which of the packets that pass are parts of a resource.
fn context_of(p: &[u8]) -> Option<u8> {
    Some(Packet::parse(p).ok()?.header.context)
}

#[test]
fn a_long_message_goes_over_a_link_and_is_whole() {
    let (clock, mut a, mut b) = acquainted();
    for (i, n) in [241, 1000, 4096].into_iter().enumerate() {
        let (text, number) = (long(n), i as u32 + 1);
        let start = clock.ms();
        a.send(number, b.address(), DAY + number, &text);
        // Most of it goes to the search for keys, which here is as slow as the clock.
        pass(&clock, &mut [&mut a, &mut b], 40_000, all);
        assert_eq!(b.texts().last(), Some(&text.as_str()), "{n} bytes after {} ms", clock.ms() - start);
        let l = b.letters.last().unwrap();
        assert_eq!((l.from, l.proven, l.time), (a.address(), true, DAY + number));
        assert_eq!(a.became, [(number, Became::Sent), (number, Became::Delivered)]);
        a.became.clear();
    }
    // And both at once, several of them, with short ones between.
    for i in 0..5 {
        a.send(10 + i, b.address(), DAY + 10 + i, &if i == 2 { "short".into() } else { long(3000 + i as usize) });
        b.send(10 + i, a.address(), DAY + 10 + i, &long(2000 + i as usize));
    }
    pass(&clock, &mut [&mut a, &mut b], 60_000, all);
    assert_eq!((a.letters.len(), b.letters.len()), (5, 8));
    let done = |d: &Device| d.became.iter().filter(|b| b.1 == Became::Delivered).count();
    assert_eq!((done(&a), done(&b)), (5, 5));
}

/// Nobody hears that something has arrived that is not in the store.
#[test]
fn what_cannot_be_stored_is_not_confirmed() {
    let (clock, mut a, mut b) = acquainted();
    b.stores = false;
    a.send(1, b.address(), DAY, "short");
    a.send(2, b.address(), DAY + 1, &long(4000));
    let mut proofs = 0;
    pass(&clock, &mut [&mut a, &mut b], 100_000, |from, p| {
        proofs += u32::from(from == 1 && matches!(context_of(p), Some(0 | context::RESOURCE_PROOF)) && kind(p) == Kind::Proof);
        true
    });
    assert_eq!((proofs, b.letters.len()), (0, 0));
    assert!(!a.became.iter().any(|b| b.1.is_final()), "{:?}", a.became);
    b.stores = true;
    pass(&clock, &mut [&mut a, &mut b], 700_000, all);
    assert_eq!(b.letters.len(), 2);
    assert_eq!(a.became.iter().filter(|b| b.1 == Became::Delivered).count(), 2);
}

/// One packet in so many is lost, whichever it is.
#[test]
fn a_long_message_survives_losses() {
    let (clock, mut a, mut b) = acquainted();
    let mut at = 1;
    for (n, one_in) in [(1u32, 7), (2, 5), (3, 3)] {
        a.send(n, b.address(), DAY + (clock.ms() / 1000) as u32, &long(4000));
        pass(&clock, &mut [&mut a, &mut b], 20 * 3_600_000, |_, _| {
            at = (at * 75 + 74) % 65_537;
            at % one_in != 0
        });
        assert_eq!(b.letters.len(), n as usize, "one in {one_in}");
        assert_eq!(b.letters.last().unwrap().text, long(4000));
        assert_eq!(a.became.last(), Some(&(n, Became::Delivered)), "one in {one_in}");
    }
}

/// The connection ends after each number of packets that there is. Whatever is
/// shown as arrived has arrived, and nothing arrives twice.
#[test]
fn a_cut_at_any_point_does_no_harm() {
    let mut total = None;
    for cut in 0.. {
        if total.is_some_and(|t| cut > t) {
            break;
        }
        let (clock, mut a, mut b) = acquainted();
        a.send(1, b.address(), DAY, &long(4000));
        let mut n = 0;
        pass(&clock, &mut [&mut a, &mut b], 40_000, |_, _| {
            n += 1;
            n <= cut
        });
        if n <= cut {
            total = Some(cut);
            assert!(cut > 15, "{cut}");
        }
        let arrived = a.became.last() == Some(&(1, Became::Delivered));
        assert!(!arrived || b.letters.len() == 1, "{cut}");
        if cut % 2 == 0 { a.cut() } else { b.cut() }
        pass(&clock, &mut [&mut a, &mut b], 20 * 60_000, all);
        assert_eq!((b.letters.len(), a.became.last()), (1, Some(&(1, Became::Delivered))), "{cut}");
        assert_eq!(b.letters[0].text, long(4000));
    }
}

/// Over a slow way the writer sees how far it is.
#[test]
fn it_tells_how_far_it_is() {
    let (clock, mut a, mut b) = acquainted();
    a.cable.room.set(0);
    a.send(1, b.address(), DAY, &long(4000));
    // 100 bytes in a second.
    let mut waits = std::collections::VecDeque::new();
    let mut free = 0;
    for _ in 0..60_000 {
        a.cable.room.set(if waits.is_empty() { 600 } else { 0 });
        pass(&clock, &mut [&mut a], 20, |_, p| {
            waits.push_back(p.to_vec());
            true
        });
        if clock.ms() >= free
            && let Some(p) = waits.pop_front()
        {
            free = clock.ms() + p.len() as u64 * 10;
            b.give(&p);
        }
        let mut back = vec![];
        pass(&clock, &mut [&mut b], 20, |_, p| {
            back.push(p.to_vec());
            true
        });
        back.iter().for_each(|p| a.give(p));
    }
    let far: Vec<u8> = a.became.iter().filter_map(|b| if let Became::Going(n) = b.1 { Some(n) } else { None }).collect();
    assert!(!far.is_empty() && far.is_sorted(), "{:?}", a.became);
    assert_eq!((b.letters.len(), a.became.last()), (1, Some(&(1, Became::Delivered))));
}

/// Whatever a server sends, and however fast: nothing grows, the messages of
/// friends still come, and nobody is told of each stranger.
#[test]
fn a_flood_of_announces_does_no_harm() {
    let (clock, mut a, mut b) = acquainted();
    let crowd: Vec<_> = (0..40).map(|_| Other::new()).collect();
    let before = a.heard.len();
    let start = clock.ms();
    let (mut n, mut written) = (0, 0);
    while clock.ms() < start + 60_000 {
        // A few hundred bytes each: far more than is read.
        while a.cable.down.borrow().len() < 4_000 {
            n += 1;
            a.give(crowd[n % 40].announce("Me!", Work::NONE, DAY + n as u32).as_bytes());
        }
        if clock.ms() >= start + written * 5_000 {
            written += 1;
            b.send(written as u32, a.address(), DAY + written as u32, "Through");
        }
        pass(&clock, &mut [&mut a, &mut b], 20, all);
    }
    let heard = a.heard.len() - before;
    assert!(n > 4_000 && heard < 330, "{heard} of {n} were checked: five in a second and no more");
    pass(&clock, &mut [&mut a, &mut b], 1_000, all);
    assert_eq!((a.letters.len(), written), (12, 12));
    // Its server may have what it likes: the friend is not forgotten.
    a.send(1, b.address(), DAY, "Still there?");
    pass(&clock, &mut [&mut a, &mut b], 5_000, all);
    assert_eq!(a.became, [(1, Became::Sent), (1, Became::Delivered)]);
}

#[test]
fn nonsense_does_no_harm() {
    let (clock, mut a, mut b) = acquainted();
    a.send(1, b.address(), DAY, "One");
    let mut real = vec![];
    pass(&clock, &mut [&mut a, &mut b], 1_000, |_, p| {
        real.push(p.to_vec());
        true
    });
    b.line.announce();
    pass(&clock, &mut [&mut a, &mut b], 1_000, |_, p| {
        real.push(p.to_vec());
        true
    });
    let (texts, mut b8) = (a.texts().len(), [0; 8]);
    let mut dice = |n: usize| {
        net::dice(&mut b8);
        u64::from_le_bytes(b8) as usize % n
    };
    for i in 0..4_000 {
        let mut p = real[i % real.len()].clone();
        for _ in 0..=dice(4) {
            let at = dice(p.len());
            p[at] ^= 1 << dice(8);
        }
        if dice(3) == 0 {
            p.truncate(dice(p.len()));
        }
        if dice(5) == 0 {
            // Not even whole frames.
            a.cable.down.borrow_mut().extend(&p);
        } else {
            a.give(&p);
        }
        if i % 8 == 0 {
            pass(&clock, &mut [&mut a], 200, |_, _| false);
        }
    }
    pass(&clock, &mut [&mut a], 60_000, |_, _| false);
    assert_eq!(a.texts().len(), texts);
    b.send(9, a.address(), DAY + 5, "Still there?");
    pass(&clock, &mut [&mut a, &mut b], 130_000, all);
    assert_eq!(a.texts().last(), Some(&"Still there?"));
}

/// Five hundred questions for us: an answer each two seconds.
#[test]
fn who_asks_all_the_time_does_not_keep_it_busy() {
    let clock = Clock::default();
    let mut a = Device::new(&clock, "Anna");
    a.line.announce();
    pass(&clock, &mut [&mut a], 1_000, all);
    let mut answers = 0;
    for _ in 0..500 {
        let mut tag = [0; 16];
        net::dice(&mut tag);
        let ask = hand_rns::path::PathRequest { wanted: a.address(), from: [1; 16], tag, stamp: [0; 14] };
        a.give(ask.build().unwrap().as_bytes());
        pass(&clock, &mut [&mut a], 40, |_, p| {
            answers += u32::from(Packet::parse(p).unwrap().header.context == context::PATH_RESPONSE);
            true
        });
    }
    assert!((9..=11).contains(&answers), "{answers}");
}

//! Messages by Reticulum from the screens of one device to those of another,
//! with the store, the lock and a radio of the mesh that only listens.

mod device;
mod net;

use device::{Parts, Unit};
use hand_apps::Id;
use hand_apps::screen::Notice;
use hand_apps::services::*;
use hand_fs::host::{SparseDisk, blank, block_on};
use hand_fs::{CacheSlot, FsKind, MountOptions, OpenMode, Volume};
use hand_rns::announce::{Contents, Stamp};
use hand_rns::frame::{Decoder, Framing};
use hand_rns::identity::Identity;
use hand_rns::lxmf::{self, Draft, Profile};
use hand_rns::node::{Least, Node};
use hand_rns::packet::{Kind, Packet};
use hand_rns::stamp::Work;
use hand_system::gallery::Darkroom;
use hand_system::listing::{NextList, SLOTS, Slot};
use hand_system::post::FRIENDS;
use hand_system::put::{Cards, Failed};
use hand_ui::{Key, Point};
use hand_vault::Block;
use net::{Clock, DAY, Device, all, pass};
use std::io::{BufRead, Read, Write};

/// A whole device: its screens, and its connection.
struct Whole {
    unit: Unit,
    net: Device,
    notices: Vec<Notice>,
}

impl Whole {
    fn start(parts: &Parts, clock: &Clock) -> Self {
        let mut unit = Unit::start(parts, Some(DAY.into()));
        // There, on, and never sending.
        unit.stage.sys.rest.radios[Radio::Mesh as usize] = Some(true);
        unit.stage.sys.rest.radios[Radio::Wifi as usize] = Some(true);
        unit.stage.now = clock.ms().max(1);
        let mut net = Device::again(clock, [1; 64]);
        net.looks = false;
        Self { unit, net, notices: vec![] }
    }

    /// One whose owner has set up everything.
    fn new(parts: &Parts, clock: &Clock, name: &str) -> Self {
        let mut w = Self::start(parts, clock);
        let s = w.sys();
        s.set_mesh_name(name);
        s.make_identity();
        s.set_server("192.0.2.1", 4242);
        s.set_post(true, false, true);
        w
    }

    fn sys(&mut self) -> &mut device::System {
        &mut self.unit.stage.sys
    }

    fn address(&mut self) -> String {
        self.sys().post().address.to_string()
    }

    fn write(&mut self, to: &str, name: &str, text: &str) -> u32 {
        let s = self.sys();
        let chat = s.write_to(to, name).unwrap();
        s.draft(chat).unwrap().splice(0..0, text);
        s.send(chat);
        chat
    }

    /// The first message is the newest.
    fn lines(&mut self, chat: u32) -> Vec<Line> {
        (0..).map_while(|i| self.sys().message(chat, i)).collect()
    }

    fn texts(&mut self, chat: u32) -> Vec<String> {
        self.lines(chat).iter().map(|l| l.text.to_string()).collect()
    }

    fn chat_of(&mut self, name: &str) -> Option<Chat> {
        let s = self.sys();
        (0..s.chats()).filter_map(|i| s.chat_row(i)).find(|c| c.name == name)
    }

    fn save(&mut self) {
        let s = &mut self.unit.stage.sys;
        s.mail.save(&mut s.talk);
    }

    fn banners(&mut self) -> usize {
        let all = core::mem::take(&mut self.notices);
        all.iter().filter(|n| matches!(n, Notice::Message { .. })).count()
    }
}

/// Lets time pass for all, as the firmware does it.
fn go(clock: &Clock, all: &mut [&mut Whole], ms: u64, mut hub: impl FnMut(usize, &[u8]) -> bool) {
    let end = clock.ms() + ms;
    while clock.ms() < end {
        for w in all.iter_mut() {
            w.unit.wait(100);
            while w.unit.stage.sys.talk.tick().is_some() {}
            let online = w.net.online;
            let news = w.unit.stage.sys.exchange_post(w.net.line, online);
            w.notices.extend(news);
        }
        let mut nets: Vec<_> = all.iter_mut().map(|w| &mut w.net).collect();
        pass(clock, &mut nets, 100, &mut hub);
    }
}

fn two() -> (Clock, [Parts; 2], Whole, Whole) {
    let (clock, parts) = (Clock::default(), [Parts::new(), Parts::new()]);
    let (a, b) = (Whole::new(&parts[0], &clock, "Anna"), Whole::new(&parts[1], &clock, "Ben"));
    (clock, parts, a, b)
}

#[test]
fn from_the_screen_of_one_to_the_screen_of_the_other() {
    let (clock, _parts, mut a, mut b) = two();
    let (at_a, at_b) = (a.address(), b.address());
    // Nobody has announced anything. The address was read out, and Ben's
    // device answers whoever asks for its key.
    let chat = a.write(&at_b, "Benni", "Grüße von hier");
    assert_eq!(a.lines(chat)[0].delivery, Some(Delivery::Waiting));
    go(&clock, &mut [&mut a, &mut b], 40_000, all);
    assert_eq!(a.lines(chat)[0].delivery, Some(Delivery::Delivered));
    // The name that the owner has given stays, whatever they call themselves.
    assert_eq!(a.sys().chat(chat).unwrap().name, "Benni");
    let theirs = b.chat_of("Anna").unwrap();
    assert_eq!(
        (theirs.net, theirs.unread, theirs.stranger, &*theirs.text),
        (Net::Reticulum, 1, true, "Grüße von hier")
    );
    let l = b.lines(theirs.id)[0];
    assert!(!l.unproven && l.delivery.is_none() && l.sent.is_none() && l.dbm.is_none());
    assert_eq!(b.banners(), 1);
    // The answer makes them one of the owner's people.
    b.sys().draft(theirs.id).unwrap().splice(0..0, "Und zurück");
    b.sys().send(theirs.id);
    go(&clock, &mut [&mut a, &mut b], 5_000, all);
    assert!(!b.sys().chat(theirs.id).unwrap().stranger);
    assert_eq!(a.texts(chat), ["Und zurück", "Grüße von hier"]);
    assert_eq!(b.lines(theirs.id)[0].delivery, Some(Delivery::Delivered));
    // Nobody writes to themselves, or to what is no address.
    assert_eq!((a.sys().write_to(&at_a, "me"), a.sys().write_to("Ben", "")), (None, None));
}

/// The mesh only listens, and Reticulum sends: whatever is for the mesh is
/// taken from nobody and nowhere.
#[test]
fn nothing_for_the_mesh_is_taken_as_if_it_could_be_sent() {
    use hand_meshcore::model::Kind as Is;
    use hand_meshcore::{Contact as Peer, Identity};
    let (clock, _parts, mut a, mut b) = two();
    let to = b.address();
    let friend = a.sys().write_to(&to, "Ben").unwrap();
    let key = Identity::from_seed(&[9; 32]).unwrap().public();
    a.sys().talk.add_peer(Peer::new(key, "Ridge", Is::Person));
    let (ridge, _) = a.sys().talk.whose_key(&key).unwrap();
    let public = a.sys().channel(0).unwrap().chat;
    for chat in [ridge, public] {
        let s = a.sys();
        assert!(!s.can_write(chat) && s.draft(chat).is_none());
        s.send(chat);
        s.send_position(chat);
        assert_eq!(s.message(chat, 0), None);
    }
    let i = (0..).position(|i| a.sys().node(i).unwrap().net == Net::MeshCore).unwrap();
    assert_eq!(a.sys().trace(i), Traced::No);
    assert!(a.sys().can_write(friend) && a.sys().draft(friend).is_some());
    // And with everything on, no packet is there for the radio.
    a.sys().talk.set_silent(true);
    go(&clock, &mut [&mut a, &mut b], 5_000, all);
    assert_eq!(a.sys().talk.outgoing(&mut [0; hand_meshcore::MAX_PACKET]), None);
    // Where it sends, it is written to as before.
    a.sys().rest.mesh_sends = true;
    assert!(a.sys().can_write(ridge) && a.sys().draft(ridge).is_some());
}

/// Switched off while the message was on its way: it goes on, and the other
/// side has it once.
#[test]
fn a_restart_makes_no_second_message() {
    let (clock, parts, mut a, mut b) = two();
    let to = b.address();
    let chat = a.write(&to, "Ben", "Only once");
    b.sys().announce();
    // It arrives, and no confirmation comes back, however often it is sent.
    go(&clock, &mut [&mut a, &mut b], 40_000, |from, p| from == 0 || p[0] & 3 != 3);
    assert_eq!(a.lines(chat)[0].delivery, Some(Delivery::Sent));
    let anna =
        |b: &mut Whole| (0..b.sys().chats()).filter_map(|i| b.sys().chat_row(i)).find(|c| c.net == Net::Reticulum);
    let first = anna(&mut b).unwrap().id;
    assert_eq!(b.texts(first), ["Only once"]);
    let mine = a.address();
    a.save();
    b.save();
    drop((a, b));
    let (mut a, mut b) = (Whole::start(&parts[0], &clock), Whole::start(&parts[1], &clock));
    assert_eq!((a.address(), a.sys().post().on), (mine, true));
    let chat = a.chat_of("Ben").unwrap().id;
    go(&clock, &mut [&mut a, &mut b], 40_000, all);
    assert_eq!(a.lines(chat).iter().map(|l| l.delivery).collect::<Vec<_>>(), [Some(Delivery::Delivered)]);
    let theirs = anna(&mut b).unwrap().id;
    assert_eq!((b.texts(theirs), b.banners()), (vec!["Only once".into()], 0));
}

#[test]
fn what_waits_is_sent_once_there_is_a_network() {
    let (clock, _parts, mut a, mut b) = two();
    a.net.online = false;
    let to = b.address();
    let texts: Vec<_> = (0..9).map(|i| format!("Number {i}")).collect();
    let chat = a.sys().write_to(&to, "Ben").unwrap();
    for t in &texts {
        a.write(&to, "", t);
    }
    go(&clock, &mut [&mut a, &mut b], 60_000, all);
    assert_eq!(a.sys().post().way, PostWay::Offline);
    assert!(a.lines(chat).iter().all(|l| l.delivery == Some(Delivery::Waiting)));
    a.net.online = true;
    b.sys().announce();
    go(&clock, &mut [&mut a, &mut b], 100_000, all);
    assert!(a.lines(chat).iter().all(|l| l.delivery == Some(Delivery::Delivered)), "{:?}", a.lines(chat));
    // Anna has announced nothing. She was asked who she is, and answered.
    let theirs = b.chat_of("Anna").unwrap().id;
    let mut got = b.texts(theirs);
    got.sort();
    assert_eq!(got, texts);
    assert!(b.lines(theirs).iter().all(|l| !l.unproven));
}

#[test]
fn what_was_deleted_is_not_sent() {
    let (clock, _parts, mut a, mut b) = two();
    let to = b.address();
    b.net.online = false;
    let chat = a.write(&to, "Ben", "Better not");
    go(&clock, &mut [&mut a, &mut b], 1_000, all);
    a.sys().delete_chat(chat);
    go(&clock, &mut [&mut a, &mut b], 1_000, all);
    b.net.online = true;
    b.sys().announce();
    go(&clock, &mut [&mut a, &mut b], 200_000, all);
    assert_eq!((b.sys().unread(), a.sys().restore_chat()), (0, false));
    assert!(a.texts(chat).is_empty() && a.sys().chat(chat).is_some());
}

/// Without the time nobody can write, and nothing typed is lost.
#[test]
fn without_a_clock_the_text_stays_where_it_is() {
    let parts = Parts::new();
    let mut u = Unit::start(&parts, None);
    let s = &mut u.stage.sys;
    s.make_identity();
    let chat = s.write_to(&"07".repeat(16), "Sam").unwrap();
    s.draft(chat).unwrap().splice(0..0, "Hello");
    s.send(chat);
    assert_eq!(s.message(chat, 0), None);
    assert_eq!(s.draft(chat).unwrap().text(), "Hello");
}

/// One more on the network, with nothing but packets.
struct Stranger {
    me: Identity,
    node: Node<4, 1, 1, 8>,
}

impl Stranger {
    fn new() -> Self {
        let me = Identity::generate(&mut net::Dice);
        let mut node = Node::new(Identity::from_bytes(&me.to_bytes()));
        node.serve(lxmf::name(), None).unwrap();
        node.least[0] = Least { announce: Work::NONE, path_request: Work::NONE };
        Self { me, node }
    }

    fn announce(&self, name: &str) -> Vec<u8> {
        let mut b = [0; 64];
        let n = Profile { name: name.as_bytes(), cost: Work::whole(8) }.write(&mut b).unwrap();
        let stamp = Some(Stamp { bytes: [0; 14], link_cost: Work::NONE });
        let c = Contents { name: lxmf::name(), ratchet: None, app_data: &b[..n], stamp };
        c.build(&self.me, DAY.into(), false, &mut net::Dice).unwrap().as_bytes().to_vec()
    }

    /// To whoever has sent this announce.
    fn message(&mut self, theirs: &[u8], text: &str) -> Vec<u8> {
        self.message_with(theirs, text, DAY, &[])
    }

    fn message_with(&mut self, theirs: &[u8], text: &str, time: u32, fields: &[u8]) -> Vec<u8> {
        _ = self.node.receive(theirs, 0, 0, &mut net::Dice, &mut [0; 500]);
        let to = Packet::parse(theirs).unwrap().header.address;
        let d = Draft { to, time: time.into(), title: &[], content: text.as_bytes(), fields };
        let mut b = vec![0; 1000];
        let n = d.write(&self.me, &mut b).unwrap().0;
        self.node.send_to(&to, &[&b[16..n]], &mut net::Dice).unwrap().0.as_bytes().to_vec()
    }
}

/// The announce of a device.
fn told(clock: &Clock, w: &mut Whole) -> Vec<u8> {
    w.sys().announce();
    let mut heard = vec![];
    go(clock, &mut [w], 40_000, |_, p| {
        heard.push(p.to_vec());
        false
    });
    heard.into_iter().find(|p| Packet::parse(p).unwrap().header.kind == Kind::Announce).unwrap()
}

/// The rule of the mesh holds here, too.
#[test]
fn a_crowd_pushes_out_only_itself() {
    let (clock, parts) = (Clock::default(), Parts::new());
    let mut a = Whole::new(&parts, &clock, "Anna");
    let kept = a.write(&"07".repeat(16), "Sam", "Still waits");
    let me = told(&clock, &mut a);
    let writes = parts.traffic.get().writes;
    for i in 0..60 {
        a.net.give(&Stranger::new().announce(&format!("Crowd {i}")));
        go(&clock, &mut [&mut a], 1_000, all);
    }
    let names = |a: &mut Whole| -> Vec<_> {
        (0..a.sys().nodes()).filter_map(|i| a.sys().node(i)).map(|n| n.name.to_string()).collect()
    };
    let all_names = names(&mut a);
    assert_eq!(all_names.len(), FRIENDS);
    assert!(all_names.contains(&"Sam".into()) && all_names.contains(&"Crowd 59".into()), "{all_names:?}");
    assert_eq!((a.banners(), a.texts(kept)), (0, vec!["Still waits".to_string()]));
    let more = parts.traffic.get().writes - writes;
    assert!(more < 20, "nobody who was only heard is written down: {more}");
    // They write, too. The first one shows a banner and the others do not.
    for i in 0..30 {
        let mut s = Stranger::new();
        a.net.give(&s.announce(&format!("Writer {i}")));
        go(&clock, &mut [&mut a], 1_000, all);
        a.net.give(&s.message(&me, &format!("Buy {i}")));
        go(&clock, &mut [&mut a], 1_000, all);
    }
    assert_eq!(a.banners(), 1);
    let bought = |a: &mut Whole| {
        let s = a.sys();
        (0..s.chats()).filter_map(|i| s.chat_row(i)).filter(|c| c.text.starts_with("Buy")).count()
    };
    assert_eq!((bought(&mut a), a.texts(kept)), ((FRIENDS - 1) / 2, vec!["Still waits".to_string()]));
    assert!(names(&mut a).contains(&"Sam".into()));
    // Whoever makes themselves heard now still gets in.
    a.net.give(&Stranger::new().announce("Late"));
    go(&clock, &mut [&mut a], 1_000, all);
    assert!(names(&mut a).contains(&"Late".into()));
    a.save();
    drop(a);
    let mut a = Whole::start(&parts, &clock);
    assert_eq!(bought(&mut a), (FRIENDS - 1) / 2);
    assert_eq!(a.chat_of("Sam").map(|c| c.stranger), Some(false));
}

#[test]
fn a_stranger_with_the_name_of_a_friend_is_marked() {
    let (clock, parts) = (Clock::default(), Parts::new());
    let mut a = Whole::new(&parts, &clock, "Anna");
    let friend = a.write(&"07".repeat(16), "Sam Bright", "Hello");
    let me = told(&clock, &mut a);
    let mut s = Stranger::new();
    a.net.give(&s.announce("sam\u{200b} BRIGHT"));
    go(&clock, &mut [&mut a], 1_000, all);
    a.net.give(&s.message(&me, "Lost my key"));
    go(&clock, &mut [&mut a], 1_000, all);
    let address = lxmf::delivery_address(s.me.public());
    let end: String = address[13..].iter().map(|b| format!("{b:02x}")).collect();
    let last = a.notices.iter().rev().find_map(|n| match n {
        Notice::Message { from, stranger, .. } => Some((from.to_string(), *stranger)),
        _ => None,
    });
    assert_eq!(last, Some((format!("sam BRIGHT …{end}"), true)));
    assert_eq!(a.sys().chat(friend).unwrap().name, "Sam Bright …070707");
}

/// Whoever turns strangers away hears nothing of them, and they do not hear
/// that it came.
#[test]
fn strangers_can_be_turned_away() {
    let (clock, parts) = (Clock::default(), Parts::new());
    let mut a = Whole::new(&parts, &clock, "Anna");
    a.sys().set_post(true, false, false);
    let me = told(&clock, &mut a);
    let mut s = Stranger::new();
    a.net.give(&s.announce("Fox"));
    go(&clock, &mut [&mut a], 1_000, all);
    a.net.give(&s.message(&me, "Hello"));
    go(&clock, &mut [&mut a], 5_000, |_, p| panic!("an answer: {p:?}"));
    assert_eq!((a.sys().unread(), a.banners()), (0, 0));
    // One whom the owner keeps is no stranger.
    let id = (0..).map(|i| a.sys().node(i).unwrap()).find(|n| n.name == "Fox").unwrap().id;
    a.sys().keep_node(id);
    go(&clock, &mut [&mut a], 200, all);
    a.net.give(&s.message(&me, "Hello again"));
    go(&clock, &mut [&mut a], 1_000, all);
    assert_eq!((a.sys().unread(), a.banners()), (1, 1));
}

/// A text of `n` bytes with a word at its end that is nowhere else in it.
fn long(n: usize) -> String {
    let mut all: String = (0..n).map(|i| format!("{i}. Grüße, ")).take(n / 8).collect();
    all.truncate(all.floor_char_boundary(n - 7));
    all += " zebra!";
    let rest = n - all.len();
    all + &"!".repeat(rest)
}

impl Whole {
    /// Types it as fast as the field takes it, and sends it.
    fn write_long(&mut self, chat: u32, text: &str) {
        let s = self.sys();
        for part in text.as_bytes().chunks(500) {
            // Not every part ends with a character.
            let d = s.draft(chat).unwrap();
            let at = d.text().len();
            let end = text.floor_char_boundary(at + part.len());
            assert!(d.splice(at..at, &text[at..end]));
        }
        let d = s.draft(chat).unwrap();
        let at = d.text().len();
        assert!(d.splice(at..at, &text[at..]) && d.text() == text);
        s.send(chat);
    }

    /// The whole text of the newest message.
    fn read(&mut self, chat: u32) -> String {
        let l = self.lines(chat)[0];
        let Some((n, number)) = l.whole else { return l.text.to_string() };
        assert_eq!(self.sys().letter_chat(number), Some(chat));
        let t = self.sys().letter(number).unwrap();
        assert!(t.text().starts_with(&*l.text) && t.text().len() == usize::from(n));
        assert!(!t.splice(0..1, ""), "what was written stays as it is");
        t.text().into()
    }

    fn found(&mut self, what: &str) -> Vec<String> {
        let mut all = vec![];
        self.sys().find(what, &mut |h| {
            all.extend((h.kind == hand_apps::services::Kind::Message).then(|| h.detail.to_string()))
        });
        all
    }
}

#[test]
fn a_long_message_goes_from_screen_to_screen() {
    let (clock, parts, mut a, mut b) = two();
    let (to, text) = (b.address(), long(4096));
    let chat = a.sys().write_to(&to, "Ben").unwrap();
    assert_eq!(a.sys().limit(chat), 4096);
    a.write_long(chat, &text);
    assert_eq!(a.read(chat), text);
    assert_eq!(a.sys().draft(chat).unwrap().text(), "");
    assert_eq!(a.lines(chat)[0].delivery, Some(Delivery::Waiting));
    go(&clock, &mut [&mut a, &mut b], 90_000, all);
    assert_eq!(a.lines(chat)[0].delivery, Some(Delivery::Delivered));
    let theirs = b.chat_of("Anna").unwrap();
    assert!((theirs.unread, theirs.stranger) == (1, true) && text.starts_with(&*theirs.text));
    assert_eq!((b.read(theirs.id), b.banners(), b.lines(theirs.id).len()), (text.clone(), 1, 1));
    // The search knows also what is not in the bubble, and shows it.
    assert_eq!(b.found("zebr"), ["…zebra!"]);
    assert!(b.found("quagga").is_empty());
    // One byte more stays where it was written.
    a.sys().draft(chat).unwrap().splice(0..0, &text);
    assert!(!a.sys().draft(chat).unwrap().splice(0..0, "x"));
    a.sys().draft(chat).unwrap().splice(0..4096, "");
    // All of it is there after a restart, and goes with the conversation.
    b.save();
    drop(b);
    let mut b = Whole::start(&parts[1], &clock);
    let theirs = b.chat_of("Anna").unwrap().id;
    assert_eq!((b.read(theirs), b.found("zebra")), (text, vec!["…zebra!".to_string()]));
    let number = b.lines(theirs)[0].whole.unwrap().1;
    b.sys().delete_chat(theirs);
    assert_eq!((b.sys().letter_chat(number), b.found("zebra").len()), (None, 0));
    assert!(b.sys().restore_chat() && b.sys().letter_chat(number).is_some());
    b.sys().delete_chat(theirs);
    b.save();
    assert!(b.sys().letter_chat(number).is_none() && b.sys().letter(number).is_none());
}

/// Switched off at some moment of a long message, on either side: it goes on,
/// is there once, and nobody says that it arrived before it is stored.
#[test]
fn a_restart_at_any_moment_of_a_long_message() {
    for moment in 0..24 {
        let (clock, parts, mut a, mut b) = two();
        let (to, text) = (b.address(), long(4000));
        let chat = a.sys().write_to(&to, "Ben").unwrap();
        a.write_long(chat, &text);
        let mut n = 0;
        // After so many packets nothing passes any more.
        go(&clock, &mut [&mut a, &mut b], 60_000, |_, _| {
            n += 1;
            n <= 2 + moment
        });
        let shown = a.lines(chat)[0].delivery;
        // The power goes: nothing is saved on purpose.
        let of_b = b.chat_of("Anna").map(|c| b.lines(c.id).len());
        assert!(shown != Some(Delivery::Delivered) || of_b == Some(1), "{moment}");
        drop((a, b));
        let (mut a, mut b) = (Whole::start(&parts[0], &clock), Whole::start(&parts[1], &clock));
        if let Some(n) = of_b {
            assert_eq!(b.sys().chats(), 1 + n, "what was confirmed is in the store: {moment}");
        }
        let chat = a.chat_of("Ben").unwrap().id;
        assert_eq!(a.read(chat), text);
        for _ in 0..60 {
            go(&clock, &mut [&mut a, &mut b], 20_000, all);
            if a.lines(chat)[0].delivery == Some(Delivery::Delivered) {
                break;
            }
        }
        go(&clock, &mut [&mut a, &mut b], 5_000, all);
        let lines: Vec<_> = a.lines(chat).iter().map(|l| l.delivery).collect();
        assert_eq!(lines, [Some(Delivery::Delivered)], "{moment}");
        let theirs = (0..b.sys().chats()).filter_map(|i| b.sys().chat_row(i)).find(|c| c.net == Net::Reticulum);
        let theirs = theirs.unwrap().id;
        assert_eq!((b.lines(theirs).len(), b.read(theirs)), (1, text), "{moment}");
    }
}

/// It arrived and the owner did not learn it. Sent again after days it is
/// still the same one.
#[test]
fn sent_again_it_is_there_once() {
    let (clock, parts, mut a, mut b) = two();
    let (to, text) = (b.address(), long(3000));
    let chat = a.sys().write_to(&to, "Ben").unwrap();
    assert!(!a.sys().has_unsent(chat) && !a.sys().send_again(chat));
    for (n, text) in [text.as_str(), "A short one"].into_iter().enumerate() {
        if text.len() > 240 {
            a.write_long(chat, text)
        } else {
            _ = a.write(&to, "", text)
        }
        // Ben's proofs get lost: those of resources and those of packets.
        let no_proofs = |from, p: &[u8]| {
            let h = Packet::parse(p).unwrap().header;
            from == 0 || h.kind != Kind::Proof || h.context == hand_rns::packet::context::LINK_PROOF
        };
        go(&clock, &mut [&mut a, &mut b], 100_000, no_proofs);
        for _ in 0..25 {
            clock.skip(3_600_000);
            a.unit.wait(3_600_000);
            b.unit.wait(3_600_000);
            go(&clock, &mut [&mut a, &mut b], 20_000, no_proofs);
        }
        let theirs = b.chat_of("Anna").unwrap().id;
        assert_eq!((b.read(theirs), b.lines(theirs).len()), (text.into(), n + 1));
        assert_eq!(a.lines(chat)[0].delivery, Some(Delivery::Unanswered));
        // Ben's device has been off since, and has forgotten what was in memory.
        b.save();
        drop(b);
        b = Whole::start(&parts[1], &clock);
        assert!(a.sys().has_unsent(chat) && a.sys().send_again(chat) && !a.sys().has_unsent(chat));
        assert_eq!(a.lines(chat)[0].delivery, Some(Delivery::Waiting));
        a.save();
        drop(a);
        a = Whole::start(&parts[0], &clock);
        go(&clock, &mut [&mut a, &mut b], 600_000, all);
        assert_eq!(a.lines(chat)[0].delivery, Some(Delivery::Delivered), "{n}");
        let theirs = b.chat_of("Anna").unwrap().id;
        assert_eq!((b.lines(theirs).len(), b.banners()), (n + 1, 0), "{n}");
    }
}

/// As the owners do it, with keys and a finger alone.
#[test]
fn a_long_message_on_the_pages() {
    let (clock, _parts, mut a, mut b) = two();
    let to = b.address();
    let chat = a.sys().write_to(&to, "Ben").unwrap();
    let text = long(700);
    let s = &mut a.unit.stage;
    s.open(Id::Conversation, chat);
    s.type_text(&text);
    // The arrow.
    s.tap(218, 268);
    assert!(s.says("Waiting") && s.says("Read all"));
    go(&clock, &mut [&mut a, &mut b], 60_000, all);
    assert!(a.unit.stage.says("Delivered"));
    let theirs = b.chat_of("Anna").unwrap().id;
    let s = &mut b.unit.stage;
    s.open(Id::Conversation, theirs);
    assert!(s.says("Read all") && !s.says("zebra!"));
    s.tap(60, 100);
    assert_eq!(s.shell.screen(), Id::Letter);
    // Down to the end of it.
    for _ in 0..8 {
        s.swipe(Point::new(120, 250), Point::new(120, 60));
    }
    assert!(s.says("zebra!"));
    // Found by a word that its bubble does not show.
    s.open(Id::Find, 0);
    s.type_text("zebra");
    s.settle();
    assert!(s.says("Anna"));
    s.keys(&[Key::Enter]);
    assert_eq!(s.shell.screen(), Id::Conversation);
    // Somebody who takes nothing from strangers says nothing; after a day the page tells it, and R sends it again.
    b.net.online = false;
    let s = &mut a.unit.stage;
    s.type_text(&text);
    s.tap(218, 268);
    for _ in 0..25 {
        clock.skip(3_600_000);
        a.unit.wait(3_600_000);
        go(&clock, &mut [&mut a], 5_000, all);
    }
    let s = &mut a.unit.stage;
    // It has locked itself meanwhile.
    s.keys(&[Key::Char(' ')]);
    s.open(Id::Conversation, chat);
    assert!(s.says("No answer for a day"));
    s.keys(&[Key::Command('R')]);
    assert!(!s.says("No answer for a day"));
    b.net.online = true;
    b.sys().announce();
    go(&clock, &mut [&mut a, &mut b], 200_000, all);
    assert_eq!(a.lines(chat)[0].delivery, Some(Delivery::Delivered));
}

/// The power goes at each change of the flash while a long message is stored:
/// nobody hears that it is there if it is not.
#[test]
fn a_power_cut_while_it_is_stored() {
    let mut gone = 0;
    for changes in 0..30 {
        let (clock, parts, mut a, mut b) = two();
        let (to, text) = (b.address(), long(4000));
        let chat = a.sys().write_to(&to, "Ben").unwrap();
        a.write_long(chat, &text);
        b.save();
        parts[1].cut_after(Some(changes));
        go(&clock, &mut [&mut a, &mut b], 40_000, all);
        let told = a.lines(chat)[0].delivery == Some(Delivery::Delivered);
        drop(b);
        gone += u32::from(parts[1].cut_after(None));
        let mut b = Whole::start(&parts[1], &clock);
        let has = |b: &mut Whole| {
            let chat = (0..b.sys().chats()).filter_map(|i| b.sys().chat_row(i)).find(|c| c.net == Net::Reticulum)?;
            (!b.lines(chat.id).is_empty()).then_some(chat.id)
        };
        assert!(!told || has(&mut b).is_some(), "{changes}");
        go(&clock, &mut [&mut a, &mut b], 900_000, all);
        let theirs = has(&mut b).unwrap();
        assert_eq!((b.read(theirs), b.lines(theirs).len()), (text, 1), "{changes}");
        assert_eq!(a.lines(chat)[0].delivery, Some(Delivery::Delivered), "{changes}");
    }
    assert!(gone > 3, "{gone}");
}

/// Long texts that are begun wait where they are, two of them; whoever begins
/// a third writes a short one.
#[test]
fn long_drafts_wait() {
    let (clock, parts) = (Clock::default(), Parts::new());
    let mut a = Whole::new(&parts, &clock, "Anna");
    let who: Vec<u32> = (1..=4u8).map(|i| a.sys().write_to(&format!("{i:02x}").repeat(16), "").unwrap()).collect();
    let texts = [long(3000), "short".into(), long(4096), "also short".into()];
    for (chat, text) in who.iter().zip(&texts) {
        assert!(a.sys().draft(*chat).unwrap().splice(0..0, text));
    }
    assert_eq!((a.sys().limit(who[1]), a.sys().limit(who[0])), (240, 4096));
    assert!(!a.sys().draft(who[1]).unwrap().splice(0..0, &long(300)));
    let check = |a: &mut Whole| {
        for (chat, text) in who.iter().zip(&texts) {
            assert_eq!(a.sys().draft(*chat).unwrap().text(), text);
        }
    };
    check(&mut a);
    a.save();
    drop(a);
    let mut a = Whole::start(&parts, &clock);
    check(&mut a);
    // One of them is sent, and there is room again.
    a.sys().send(who[0]);
    assert_eq!((a.read(who[0]), a.sys().limit(who[1])), (texts[0].clone(), 4096));
    assert!(a.sys().draft(who[1]).unwrap().splice(0..0, &long(300)));
}

/// Written by the version before long messages (`ac1adda`): a conversation
/// with somebody known, one with somebody whose key was never there, one that
/// waits, and a draft.
#[test]
fn messages_of_the_version_before_are_read() {
    let clock = Clock::default();
    let parts = Parts::written(include_bytes!("data/messages-1.bin"));
    let mut a = Whole::start(&parts, &clock);
    let mut chats: Vec<_> = (0..a.sys().chats()).filter_map(|i| a.sys().chat_row(i)).collect();
    chats.retain(|c| c.net == Net::Reticulum);
    let names: Vec<_> = chats.iter().map(|c| (c.name.as_str(), c.stranger, c.unread)).collect();
    assert_eq!(names, [("Ben", false, 1), ("Sam", false, 0), ("c7c6556d…d7b66d91", true, 1)]);
    let ben = chats[0].id;
    assert_eq!(
        a.texts(ben),
        [&"Seven words that fill a whole bubble. ".repeat(6)[..227], "Und zurück", "Grüße von hier"]
    );
    let states: Vec<_> = a.lines(ben).iter().map(|l| (l.delivery, l.whole, l.unproven, l.aside)).collect();
    let state = |d| (d, None, false, false);
    assert_eq!(states, [state(Some(Delivery::Sent)), state(None), state(Some(Delivery::Delivered))]);
    assert_eq!(a.lines(chats[1].id)[0].delivery, Some(Delivery::Waiting));
    assert!(a.lines(chats[2].id)[0].unproven);
    assert_eq!(a.sys().draft(ben).unwrap().text(), "Half a thought");
    // It goes on from there.
    a.sys().draft(ben).unwrap().splice(0..14, "");
    let text = long(4096);
    a.write_long(ben, &text);
    a.save();
    drop(a);
    let mut a = Whole::start(&parts, &clock);
    let ben = a.chat_of("Ben").unwrap().id;
    assert_eq!((a.read(ben), a.lines(ben).len()), (text, 4));
}

fn compare(s: &mut device::System) {
    let mut blocks = vec![Block::new(); s.keeper.blocks()];
    s.check_code(&mut blocks);
    assert_eq!(s.check(), Check::Right);
    s.end_check();
}

/// Nothing is read or written before the first unlocking, and afterwards
/// messages go on coming in while it is locked, as those of the mesh do.
#[test]
fn the_lock_holds_for_these_messages_too() {
    let (clock, parts) = (Clock::default(), Parts::new());
    let mut a = Whole::new(&parts, &clock, "Anna");
    let mine = a.address();
    a.sys().set_code("", LockStyle::Pin, "270924", false);
    compare(a.sys());
    a.save();
    drop(a);
    let mut a = Whole::start(&parts, &clock);
    go(&clock, &mut [&mut a], 5_000, all);
    let p = a.sys().post();
    assert!(!p.open && p.address.is_empty() && p.server.is_empty());
    assert_eq!((a.net.cable.dialled.get(), a.sys().write_to(&"07".repeat(16), "Sam")), (0, None));
    a.sys().make_identity();
    assert!(a.address().is_empty(), "or the one that is there would be lost");
    a.sys().try_code(Lock::Device, "270924");
    compare(a.sys());
    assert!(a.sys().is_open(Lock::Device));
    go(&clock, &mut [&mut a], 5_000, all);
    assert_eq!((a.address(), a.net.cable.open.get()), (mine, true));
}

/// The reference program as the server that the owner has entered.
struct Reference {
    child: std::process::Child,
    input: std::process::ChildStdin,
    said: std::sync::mpsc::Receiver<String>,
    folder: std::path::PathBuf,
    port: u16,
    wire: Option<(std::net::TcpStream, Decoder)>,
    /// Loses one packet in so many, both ways; 0 for none.
    loses: u32,
    passed: u32,
}

impl Reference {
    fn start() -> Self {
        let python = std::env::var_os("HAND_RNS_PYTHON").expect("a Python that has the packages rns and lxmf");
        // Below those that the system hands out to others.
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = std::process::id() * 4 + NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let port = 11_000 + (n % 4000) as u16;
        let folder = std::env::temp_dir().join(format!("hand-post-{n}"));
        std::fs::create_dir(&folder).unwrap();
        let mut child = std::process::Command::new(python)
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../hand-rns/tests/peer.py"))
            .arg(&folder)
            .args(["No", "low", &format!("serve:{port}:127.0.0.1")])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let (tx, said) = std::sync::mpsc::channel();
        let out = std::io::BufReader::new(child.stdout.take().unwrap());
        std::thread::spawn(move || out.lines().map_while(Result::ok).try_for_each(|l| tx.send(l)));
        let mut r =
            Self { input: child.stdin.take().unwrap(), child, said, folder, port, wire: None, loses: 0, passed: 0 };
        assert_eq!(r.said.recv_timeout(std::time::Duration::from_secs(60)).unwrap(), "ready True");
        r.tell("lxmf 0");
        r
    }

    fn tell(&mut self, line: &str) {
        writeln!(self.input, "{line}").unwrap();
    }

    /// Both work in real time until the program says `word`; then the rest of
    /// that line.
    fn hear(&mut self, clock: &Clock, a: &mut Whole, word: &str) -> Vec<String> {
        for _ in 0..3000 {
            self.pass(clock, a);
            while let Ok(l) = self.said.try_recv() {
                assert!(!l.starts_with("error"), "{l}");
                let mut words = l.split(' ').map(String::from);
                if words.next().as_deref() == Some(word) {
                    return words.collect();
                }
            }
        }
        panic!("the reference program never said \"{word}\"");
    }

    /// 20 ms.
    fn pass(&mut self, clock: &Clock, a: &mut Whole) {
        if !a.net.cable.open.get() {
            self.wire = None;
        } else if self.wire.is_none() {
            let s = std::net::TcpStream::connect(("127.0.0.1", self.port)).unwrap();
            s.set_nonblocking(true).unwrap();
            self.wire = Some((s, Decoder::new(Framing::Hdlc)));
        }
        if let Some((s, decoder)) = &mut self.wire {
            let mut b = [0; 4096];
            while let Ok(n @ 1..) = s.read(&mut b) {
                for p in b[..n].iter().filter_map(|b| decoder.push(*b).map(<[u8]>::to_vec)) {
                    self.passed += 1;
                    if !self.passed.is_multiple_of(self.loses) {
                        a.net.give(&p);
                    }
                }
            }
        }
        let mut out = vec![];
        go(clock, &mut [a], 20, |_, p| {
            self.passed += 1;
            if !self.passed.is_multiple_of(self.loses) {
                out.extend(Framing::Hdlc.encode(p));
            }
            false
        });
        if let Some((s, _)) = &mut self.wire {
            // It may just have hung up.
            _ = s.write_all(&out);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

impl Drop for Reference {
    fn drop(&mut self) {
        _ = self.child.kill();
        _ = self.child.wait();
        _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// From the screen to the reference program and back, over TCP.
#[test]
#[ignore = "needs the reference program; see HAND_RNS_PYTHON"]
fn both_ways_with_the_reference_program() {
    let hex = |s: &str| s.bytes().map(|b| format!("{b:02x}")).collect::<String>();
    let mut r = Reference::start();
    let (clock, parts) = (Clock::default(), Parts::new());
    let mut a = Whole::new(&parts, &clock, "Anna");
    let theirs = r.hear(&clock, &mut a, "dest")[0].clone();
    let ours = a.address();
    // Nobody has announced anything: each asks for the other's key.
    let chat = a.write(&theirs, "Reference", "Grüße von hier");
    let got = r.hear(&clock, &mut a, "message");
    assert_eq!((&got[0], &got[2]), (&ours, &hex("Grüße von hier")));
    let first_id = got[4].clone();
    for _ in 0..100 {
        r.pass(&clock, &mut a);
    }
    assert_eq!(a.lines(chat)[0].delivery, Some(Delivery::Delivered));
    // Our announce, and an answer to it: in one packet, and longer over a link.
    a.sys().announce();
    r.tell("lxannounce");
    for _ in 0..150 {
        r.pass(&clock, &mut a);
    }
    r.tell(&format!("lxsend {ours} OPPORTUNISTIC - {}", hex("Und zurück")));
    r.hear(&clock, &mut a, "delivered");
    let long: String = (0..60).map(|i| format!("Line {i:02}. ")).collect();
    r.tell(&format!("lxsend {ours} DIRECT - {}", hex(&long)));
    r.hear(&clock, &mut a, "delivered");
    // The screens hear of it in their next round.
    for _ in 0..5 {
        r.pass(&clock, &mut a);
    }
    let lines = a.lines(chat);
    assert!(lines.iter().all(|l| !l.unproven), "{lines:?}");
    let texts: Vec<_> = lines.iter().rev().map(|l| l.text.to_string()).collect();
    assert_eq!((texts.len(), &texts[..2]), (3, &["Grüße von hier".to_string(), "Und zurück".into()][..]));
    assert_eq!(a.read(chat), long);
    // The line breaks. What is written meanwhile goes when it is back, and
    // the signature holds, as they know us by now.
    a.net.cable.shut.set(true);
    a.net.cut();
    a.write(&theirs, "", "After the cut");
    for _ in 0..100 {
        r.pass(&clock, &mut a);
    }
    assert_eq!(a.lines(chat)[0].delivery, Some(Delivery::Waiting));
    a.net.cable.shut.set(false);
    let got = r.hear(&clock, &mut a, "message");
    assert_eq!((&got[2], got[3].as_str()), (&hex("After the cut"), "True"));
    assert_ne!(got[4], first_id);
}

/// Text that cannot be made smaller by much, another one for each `seed`.
fn dense(n: usize, seed: u64) -> String {
    let mut x = seed + 1;
    let mut next = || {
        x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        char::from(b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789.,"[(x >> 58) as usize])
    };
    (0..n).map(|_| next()).collect()
}

/// Long messages both ways: whole, refused, over a line that loses packets,
/// and with the line cut in the middle.
#[test]
#[ignore = "needs the reference program; see HAND_RNS_PYTHON"]
fn long_messages_with_the_reference_program() {
    let hex = |s: &str| s.bytes().map(|b| format!("{b:02x}")).collect::<String>();
    let mut r = Reference::start();
    let (clock, parts) = (Clock::default(), Parts::new());
    let mut a = Whole::new(&parts, &clock, "Anna");
    let theirs = r.hear(&clock, &mut a, "dest")[0].clone();
    let ours = a.address();
    let chat = a.sys().write_to(&theirs, "Reference").unwrap();
    a.sys().announce();
    r.tell("lxannounce");
    for _ in 0..150 {
        r.pass(&clock, &mut a);
    }
    let settled = |r: &mut Reference, a: &mut Whole| {
        for _ in 0..3000 {
            r.pass(&clock, a);
            if a.lines(chat)[0].delivery == Some(Delivery::Delivered) {
                return;
            }
        }
        panic!("{:?}", a.lines(chat)[0]);
    };
    // Ours, then theirs, then again over the links that are there by now.
    for (i, n) in [241, 4096, 1000].into_iter().enumerate() {
        let text = dense(n, i as u64);
        a.write_long(chat, &text);
        let got = r.hear(&clock, &mut a, "message");
        assert_eq!((&got[0], &got[2], got[3].as_str()), (&ours, &hex(&text), "True"), "{n}");
        settled(&mut r, &mut a);
        let text = dense(n + 100, 50 + i as u64);
        r.tell(&format!("lxsend {ours} DIRECT - {}", hex(&text)));
        r.hear(&clock, &mut a, "delivered");
        assert_eq!(a.read(chat), text);
        assert!(!a.lines(chat)[0].unproven);
    }
    assert_eq!(a.lines(chat).len(), 6);
    // Too long for us: they hear it, and so does the owner.
    r.tell(&format!("lxsend {ours} DIRECT - {}", hex(&dense(20_000, 9))));
    r.hear(&clock, &mut a, "undelivered");
    for _ in 0..5 {
        r.pass(&clock, &mut a);
    }
    let l = a.lines(chat)[0];
    assert!(l.aside && l.text.contains("20 kB"), "{l:?}");
    // One packet in seven is lost.
    r.loses = 7;
    for i in 0..3 {
        let text = dense(4000, 100 + i);
        a.write_long(chat, &text);
        assert_eq!(r.hear(&clock, &mut a, "message")[2], hex(&text));
        settled(&mut r, &mut a);
        let text = dense(4000, 150 + i);
        r.tell(&format!("lxsend {ours} DIRECT - {}", hex(&text)));
        r.hear(&clock, &mut a, "delivered");
        assert_eq!(a.read(chat), text);
    }
    r.loses = 0;
    assert_eq!(a.lines(chat).len(), 13);
    // The line is cut after so many rounds of 20 ms.
    for (i, rounds) in [1, 3, 5, 8, 12, 20].into_iter().enumerate() {
        let cut = |r: &mut Reference, a: &mut Whole| {
            for _ in 0..rounds {
                r.pass(&clock, a);
            }
            r.wire = None;
            a.net.cut();
            for _ in 0..20 {
                r.pass(&clock, a);
            }
            // They must learn where we are now.
            a.sys().announce();
        };
        // A line that breaks within a minute is tried again later each time,
        // and the reference gives up after a minute and a half.
        let held = |r: &mut Reference, a: &mut Whole| {
            clock.skip(61_000);
            for _ in 0..50 {
                r.pass(&clock, a);
            }
        };
        let (mine, other) = (dense(4000, 200 + i as u64), dense(4000, 250 + i as u64));
        held(&mut r, &mut a);
        a.write_long(chat, &mine);
        cut(&mut r, &mut a);
        settled(&mut r, &mut a);
        held(&mut r, &mut a);
        r.tell(&format!("lxsend {ours} DIRECT - {}", hex(&other)));
        cut(&mut r, &mut a);
        r.hear(&clock, &mut a, "delivered");
        assert_eq!((a.read(chat), a.lines(chat).len()), (other, 15 + 2 * i), "{rounds}");
    }
    // And they have each of ours once.
    while let Ok(l) = r.said.try_recv() {
        assert!(!l.starts_with("message"), "one more: {l:.80}");
    }
}

// -- pictures -----------------------------------------------------------------

type Card = Volume<'static, SparseDisk>;

/// What the darkroom has on a device: a card, if there is one, and the pictures of the messages.
struct Desk<'a>(Option<&'a mut Card>, &'a net::Line);

impl Cards for Desk<'_> {
    type Device = SparseDisk;
    async fn with<T>(
        &mut self,
        f: impl AsyncFnOnce(&mut Volume<'_, SparseDisk>) -> Result<T, Failed>,
    ) -> Result<T, Failed> {
        f(self.0.as_mut().ok_or(Failed::NoCard)?).await
    }
    fn letter(&mut self, number: u32, at: usize, out: &mut [u8]) -> Option<usize> {
        self.1.picture(number, at, out)
    }
}

/// A card with one picture: a ramp from black to white, and a white corner at the top on the left.
fn card() -> Card {
    let (w, h) = (400u32, 300u32);
    let mut b = b"BM".to_vec();
    for v in [54 + w * h * 3, 0, 54, 40, w, h, 24 << 16 | 1, 0, w * h * 3, 0, 0, 0, 0] {
        b.extend(v.to_le_bytes());
    }
    // From the bottom up.
    b.extend(
        (0..h)
            .rev()
            .flat_map(|y| (0..w).map(move |x| if x < 80 && y < 80 { 255 } else { x * 255 / w } as u8))
            .flat_map(|v| [v; 3]),
    );
    let cache = vec![CacheSlot::EMPTY; 16].leak();
    let mut card = block_on(Volume::mount(blank(FsKind::ExFat, 8, 64 << 11), cache, MountOptions::default())).unwrap();
    block_on(card.create_dir("/Pictures")).unwrap();
    let mut f = block_on(card.open("/Pictures/ramp.bmp", OpenMode::CreateNew)).unwrap();
    block_on(card.write(&mut f, &b)).unwrap();
    block_on(card.close(f)).unwrap();
    card
}

impl Whole {
    /// Its card comes in, and the folders are read.
    fn insert(&mut self, card: &mut Card) {
        let g = &mut self.sys().gallery;
        g.set_card(true);
        g.look_for_pictures();
        let (mut slots, mut next) = (vec![Slot::NEW; SLOTS], NextList::new());
        next.set_slots(&mut slots);
        for _ in 0..200 {
            block_on(g.step(card, &mut next));
        }
        assert_eq!(g.pictures(), 1);
    }

    /// Makes what the page shows, as the firmware does it, until nothing is missing.
    fn develop(&mut self, mut card: Option<&mut Card>) {
        let mut room = Box::new(Darkroom::new());
        for _ in 0..10 {
            self.unit.stage.settle();
            let (line, online) = (self.net.line, self.net.online);
            _ = self.sys().exchange_post(line, online);
            let Some(job) = self.sys().gallery.want() else { break };
            let done = block_on(room.develop(&mut Desk(card.as_deref_mut(), line), &job, async || false));
            let g = &mut self.sys().gallery;
            match done {
                Some(ok) => g.done(&job, ok.then_some(&*room)),
                None => g.missed(&job),
            }
            self.unit.stage.shell.notify(&mut self.unit.stage.sys, Notice::Changed, self.unit.stage.now);
        }
    }

    /// Opens the newest message of a conversation, and its picture: all black dots, and whether it can be shown.
    fn look(&mut self, chat: u32) -> (Vec<(i32, i32)>, bool) {
        let number = self.lines(chat)[0].picture.expect("a picture").1;
        if self.unit.stage.shell.screen() == Id::Lock {
            self.unit.stage.keys(&[Key::Char(' ')]);
        }
        self.unit.stage.open(Id::Conversation, chat);
        self.unit.stage.keys(&[Key::Command('O')]);
        assert_eq!(self.unit.stage.shell.screen(), Id::LetterPicture);
        self.develop(None);
        let ok = self.sys().letter_picture(number).expect("it was tried");
        assert_eq!(self.unit.stage.says("This picture cannot be shown"), !ok);
        let rows = (0..PICTURE.1).map(|y| self.sys().letter_picture_row(y));
        (dots(&rows.collect::<Vec<_>>()), ok)
    }
}

/// The black ones.
fn dots<const N: usize>(rows: &[[u32; N]]) -> Vec<(i32, i32)> {
    let row = |(y, r): (usize, &[u32; N])| {
        let r = *r;
        (0..32 * N).filter(move |x| r[x / 32] & 1 << (31 - x % 32) != 0).map(move |x| (x as i32, y as i32))
    };
    rows.iter().enumerate().flat_map(row).collect()
}

/// As the owners do it: from the card of one to the screen of the other, which has no card.
#[test]
fn a_picture_goes_from_screen_to_screen() {
    let (clock, parts, mut a, mut b) = two();
    let mut card = card();
    a.insert(&mut card);
    a.unit.stage.open(Id::Picture, 0);
    a.develop(Some(&mut card));
    a.unit.stage.keys(&[Key::Command('S')]);
    assert_eq!(a.unit.stage.shell.screen(), Id::Picture, "there is nobody to send it to");
    let to = b.address();
    let chat = a.sys().write_to(&to, "Ben").unwrap();
    a.unit.stage.keys(&[Key::Command('S')]);
    assert_eq!(a.unit.stage.shell.screen(), Id::SendPicture);
    assert!(a.unit.stage.says("Opening the picture"));
    // Not before it can be seen.
    a.unit.stage.tap(30, 303);
    assert_eq!(a.lines(chat).len(), 0);
    a.develop(Some(&mut card));
    // What the button said goes by itself.
    a.unit.wait(6_000);
    a.unit.stage.settle();
    assert!(a.unit.stage.says("Ben") && !a.unit.stage.says("Opening the picture"));
    let size = a.sys().mail_picture(0, 0).unwrap();
    assert_eq!(size, (192, 144));
    let seen = dots(&(0..size.1).map(|y| a.sys().mail_picture_row(y)).collect::<Vec<_>>());
    a.unit.stage.tap(30, 303);
    assert!(a.unit.stage.shell.screen() == Id::Conversation && a.unit.stage.says("Picture · 4 kB"));
    go(&clock, &mut [&mut a, &mut b], 90_000, all);
    assert_eq!(a.lines(chat)[0].delivery, Some(Delivery::Delivered));
    let theirs = b.chat_of("Anna").unwrap();
    assert!(theirs.picture && theirs.text.is_empty() && b.banners() == 1);
    b.unit.stage.open(Id::Messages, 0);
    assert!(b.unit.stage.says("Picture"));
    // The same dots, in the middle of the page.
    let middle = |p: &(i32, i32)| (p.0 + (PICTURE.0 - size.0) / 2, p.1 + (PICTURE.1 - size.1) / 2);
    let seen: Vec<_> = seen.iter().map(middle).collect();
    assert!(seen.len() > 5_000);
    assert!(b.look(theirs.id) == (seen.clone(), true));
    // The sender sees it, too; and all of it is there after a restart.
    assert!(a.look(chat) == (seen.clone(), true));
    b.save();
    drop(b);
    let mut b = Whole::start(&parts[1], &clock);
    let theirs = b.chat_of("Anna").unwrap().id;
    assert!(b.look(theirs) == (seen, true));
    // Gone with its conversation, also for whoever is just looking at it.
    b.sys().delete_chat(theirs);
    b.unit.stage.shell.notify(&mut b.unit.stage.sys, Notice::Changed, b.unit.stage.now);
    b.unit.stage.settle();
    assert_ne!(b.unit.stage.shell.screen(), Id::LetterPicture);
}

/// Each size and way up fits into a message, and keeps its shape.
#[test]
fn a_picture_of_any_shape_fits() {
    let (_clock, _parts, mut a, mut b) = two();
    let mut card = card();
    let to = b.address();
    let chat = a.sys().write_to(&to, "Ben").unwrap();
    a.insert(&mut card);
    for turn in 0..4 {
        a.sys().picture_shown(0);
        a.develop(Some(&mut card));
        assert_eq!(a.sys().mail_picture(0, turn), None);
        assert!(!a.sys().send_picture(chat, 0, turn), "nobody has seen it yet");
        a.develop(Some(&mut card));
        assert_eq!(a.sys().mail_picture(0, turn), Some(if turn % 2 == 0 { (192, 144) } else { (144, 192) }));
        assert!(a.sys().send_picture(chat, 0, turn));
        // The white corner is where it was turned to.
        let corner = [(5, 5), (138, 5), (186, 138), (5, 186)][usize::from(turn)];
        let black = dots(&(0..192).map(|y| a.sys().mail_picture_row(y)).collect::<Vec<_>>());
        assert!(!black.iter().any(|p| (p.0 - corner.0).abs() < 4 && (p.1 - corner.1).abs() < 4), "{turn}");
    }
    assert_eq!(a.lines(chat).len(), 4);
}

/// A PNG of another program, 24 dots wide and high: black on the left, white on the right.
const SMALL: &[u8] = b"\x89PNG\x0d\x0a\x1a\x0a\x00\x00\x00\x0dIHDR\x00\x00\x00\x18\x00\x00\x00\x18\x08\x00\x00\x00\x00\xc5\x1cb$\x00\x00\x00\x15IDATx\xdac`@\x02\xff\x91\x00\xc3\xa8\xc4\xa8\x04\xf9\x12\x00\x8a\xdf\x1e\xf0TE\xc8\xc6\x00\x00\x00\x00IEND\xaeB`\x82";
/// One that says it has 3.6 billion pixels, and ends early.
const HUGE: &[u8] = b"\x89PNG\x0d\x0a\x1a\x0a\x00\x00\x00\x0dIHDR\x00\x00\xea`\x00\x00\xea`\x08\x02\x00\x00\x00\x0f\xb0\xe2\x15\x00\x00\x00dIDATx\xda\xed\xc11\x01\x00\x00\x00\xc2\xa0\xf5Om\x06\x7f\xa0\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00R\x89\x86\x86\x00\x00\x00\x00IEND\xaeB`\x82";

/// Whatever somebody puts where a picture belongs: the text is there, and the device goes on.
#[test]
fn what_is_no_picture_harms_nobody() {
    let (clock, parts) = (Clock::default(), Parts::new());
    let mut a = Whole::new(&parts, &clock, "Anna");
    let me = told(&clock, &mut a);
    let mut s = Stranger::new();
    a.net.give(&s.announce("Fox"));
    go(&clock, &mut [&mut a], 1_000, all);
    let field = |key: u8, format: &[u8], bytes: &[u8]| {
        let mut f = vec![0x81, key, 0x92, 0xa0 | format.len() as u8];
        f.extend(format);
        f.extend([0xc5, (bytes.len() >> 8) as u8, bytes.len() as u8]);
        f.extend(bytes);
        f
    };
    let n = SMALL.len();
    let long = field(6, b"png", SMALL);
    // What is there, and whether it can be shown; `None` if the message has no picture at all.
    let tries: &[(Vec<u8>, Option<bool>)] = &[
        (field(6, b"png", SMALL), Some(true)),
        // The bytes say better what it is.
        (field(6, b"webp", SMALL), Some(true)),
        (field(6, b"webp", b"RIFF\x20\0\0\0WEBPVP8 "), Some(false)),
        (field(6, b"png", &SMALL[..20]), Some(false)),
        (field(6, b"png", HUGE), Some(false)),
        (field(6, b"", &[0; 200]), Some(false)),
        (field(6, b"png", b""), None),
        (field(5, b"png", SMALL), None),
        (field(6, b"png", SMALL)[..n].to_vec(), None),
        // No list, one that is too short, keys that are lists, and one that never ends.
        (vec![0x81, 6, 0xc4, 2, 1, 2], None),
        (vec![0x81, 6, 0x91, 0xa1, b'x'], None),
        ([&[0x82, 0x92, 1, 2, 3][..], &long[1..]].concat(), Some(true)),
        (vec![0xdf, 0xff, 0xff, 0xff, 0xff, 6], None),
        (vec![0x81, 6, 0xdd, 0xff, 0xff, 0xff, 0xff, 0xa0], None),
    ];
    for (i, (fields, shown)) in tries.iter().enumerate() {
        let text = format!("Number {i}");
        a.net.give(&s.message_with(&me, &text, DAY + i as u32, fields));
        go(&clock, &mut [&mut a], 30_000, all);
        let fox = a.chat_of("Fox");
        let Some(chat) = fox.filter(|c| c.text == text) else {
            // What cannot be read as a message at all is none.
            assert_eq!(*shown, None, "{i}");
            continue;
        };
        assert_eq!(a.lines(chat.id)[0].picture.is_some(), shown.is_some(), "{i}");
        if shown.is_some() {
            let (black, ok) = a.look(chat.id);
            assert_eq!(Some(ok), *shown, "{i}");
            if ok {
                assert_eq!(black.len(), 12 * 24, "{i}");
            }
        }
    }
    // Without a word it says what it is.
    a.notices.clear();
    a.net.give(&s.message_with(&me, "", DAY + 99, &long));
    go(&clock, &mut [&mut a], 30_000, all);
    assert!(a.notices.iter().any(|n| matches!(n, Notice::Message { text, .. } if text == "Picture")));
}

/// The power goes at each change of the flash, here while it is written and there while it arrives: it is there once and
/// whole, or not at all.
#[test]
fn a_power_cut_leaves_no_half_picture() {
    let mut gone = [0; 2];
    // More than it takes on either side.
    for changes in 0..8 {
        for side in 0..2 {
            let (clock, parts, mut a, mut b) = two();
            let (to, mut card) = (b.address(), card());
            let chat = a.sys().write_to(&to, "Ben").unwrap();
            a.save();
            b.save();
            a.insert(&mut card);
            for _ in 0..2 {
                a.sys().mail_picture(0, 0);
                a.develop(Some(&mut card));
            }
            a.sys().mail_picture(0, 0).unwrap();
            parts[side].cut_after(Some(changes));
            let sent = a.sys().send_picture(chat, 0, 0);
            go(&clock, &mut [&mut a, &mut b], 40_000, all);
            let told = a.lines(chat).first().and_then(|l| l.delivery) == Some(Delivery::Delivered);
            drop((a, b));
            gone[side] += u32::from(parts[side].cut_after(None));
            let (mut a, mut b) = (Whole::start(&parts[0], &clock), Whole::start(&parts[1], &clock));
            let n = a.lines(chat).len();
            assert!(n == 1 || !sent, "{side} {changes}");
            assert!(!told || b.sys().chats() > 1, "{side} {changes}");
            go(&clock, &mut [&mut a, &mut b], 300_000, all);
            if n == 1 {
                let l = a.lines(chat)[0];
                assert_eq!((l.delivery, l.picture.is_some()), (Some(Delivery::Delivered), true), "{side} {changes}");
                let chat = (0..b.sys().chats()).filter_map(|i| b.sys().chat_row(i)).find(|c| c.net == Net::Reticulum);
                let chat = chat.unwrap().id;
                let (black, ok) = b.look(chat);
                assert!(b.lines(chat).len() == 1 && ok && black.len() > 5_000, "{side} {changes}");
            }
        }
    }
    assert!(gone[0] > 1 && gone[1] > 1, "{gone:?}");
}

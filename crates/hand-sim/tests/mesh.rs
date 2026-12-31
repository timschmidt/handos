//! Strangers, old messages that come again, and clocks that are wrong. Packets
//! are made by nodes of the tests; no radio is involved.

use hand_apps::Id;
use hand_apps::services::*;
use hand_meshcore::model::{Kind, Signal};
use hand_meshcore::{Channel, ChannelId, Config, Contact, ContactId, Identity, MAX_PACKET, Now, PublicKey, Reach};
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::neighbours::TIMING;
use hand_system::talk::PEERS;
use hand_ui::Key;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

/// By our clock at the start: December 2026.
const START: u32 = 1_798_000_000;
const SIGNAL: Signal = Signal { rssi_dbm: -90, snr_quarter_db: 20 };

fn boot(disk: &Disk) -> Sim<Real> {
    let mut s = Sim::new(start(disk.clone(), Vec::new()).unwrap());
    s.set_clock(i64::from(START));
    s.started();
    s.wait(100);
    s
}

/// Other numbers each time, which is all that is needed here.
fn dice(out: &mut [u8]) {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    for b in out.chunks_mut(4) {
        let n = NEXT.fetch_add(1, SeqCst).wrapping_mul(0x9e37_79b1);
        b.copy_from_slice(&n.to_le_bytes()[..b.len()]);
    }
}

struct Peer {
    node: hand_meshcore::Node<fn(&mut [u8]), 4, 2, 8, 4>,
    ms: u64,
}

impl Peer {
    fn new(seed: u16) -> Self {
        let mut bytes = [77; 32];
        bytes[..2].copy_from_slice(&seed.to_le_bytes());
        // One key in 128 is not allowed.
        let me = (0..).find_map(|n| {
            bytes[2] = n;
            Identity::from_seed(&bytes)
        });
        let config = Config { silent: false, ..Config::new(&format!("P{seed}"), TIMING) };
        let mut node = hand_meshcore::Node::new(me.unwrap(), config, dice as fn(&mut [u8]));
        node.add_channel(Channel::new("Public", &Channel::PUBLIC_KEY));
        Self { node, ms: 0 }
    }

    fn named(seed: u16, name: &str) -> Self {
        let mut p = Self::new(seed);
        p.node.set_config(Config { silent: false, ..Config::new(name, TIMING) });
        p
    }

    /// The next packet, as it leaves at this time by the peer's clock.
    fn packet(&mut self, f: impl FnOnce(&mut Self, Now), unix: u32) -> Vec<u8> {
        let mut buf = [0; MAX_PACKET];
        // Nobody confirms anything: what came before is tried again and given
        // up first.
        for _ in 0..6000 {
            self.ms += 100;
            let now = Now { ms: self.ms, unix };
            if self.node.outgoing(now, &mut buf).is_some() {
                self.node.sent(now, 1000);
            }
            while self.node.tick(now).is_some() {}
        }
        f(self, Now { ms: self.ms, unix });
        for _ in 0..1000 {
            self.ms += 100;
            let now = Now { ms: self.ms, unix };
            if let Some(n) = self.node.outgoing(now, &mut buf) {
                self.node.sent(now, 1000);
                return buf[..n].to_vec();
            }
            while self.node.tick(now).is_some() {}
        }
        panic!("nothing was sent");
    }

    fn advert(&mut self, unix: u32) -> Vec<u8> {
        self.packet(|p, now| p.node.advertise(now, Reach::Everyone, None).unwrap(), unix)
    }

    fn knows(&mut self, us: PublicKey) {
        self.node.add_contact(Contact::new(us, "Us", Kind::Person));
    }

    fn text(&mut self, text: &str, unix: u32) -> Vec<u8> {
        self.packet(|p, now| _ = p.node.send_text(now, ContactId(0), text).unwrap(), unix)
    }

    fn post(&mut self, text: &str, unix: u32) -> Vec<u8> {
        self.packet(|p, now| _ = p.node.send_to_channel(now, ChannelId(0), text).unwrap(), unix)
    }
}

/// With `HAND_SIM_PICTURES=folder` the screen is kept there.
fn picture(s: &mut Sim<Real>, name: &str) {
    if let Some(folder) = std::env::var_os("HAND_SIM_PICTURES") {
        let path = std::path::Path::new(&folder).join(format!("{name}.png"));
        hand_sim::save_png(s.stage.frame(), 1, &path).unwrap();
    }
}

fn hear(s: &mut Sim<Real>, raw: &[u8]) {
    if let Some(n) = s.stage.sys.talk.receive(raw, SIGNAL) {
        let now = s.stage.now;
        s.stage.shell.notify(&mut s.stage.sys, n, now);
    }
}

fn node(s: &Sim<Real>, name: &str) -> Option<Node> {
    (0..).map_while(|i| s.stage.sys.node(i)).find(|n| n.name == name)
}

fn lines(s: &Sim<Real>, chat: u32) -> Vec<Line> {
    (0..).map_while(|i| s.stage.sys.message(chat, i)).collect()
}

fn public(s: &Sim<Real>) -> u32 {
    (0..).map_while(|i| s.stage.sys.channel(i)).find(|c| c.name == "Public").unwrap().chat
}

/// A peer who is known to us and knows us.
fn met(s: &mut Sim<Real>, seed: u16) -> (Peer, u32) {
    let mut p = Peer::new(seed);
    hear(s, &p.advert(START - 100));
    p.knows(s.stage.sys.talk.key().unwrap());
    let id = node(s, &format!("P{seed}")).unwrap().chat.unwrap();
    (p, id)
}

#[test]
fn strangers_give_way_and_none_comes_back_from_the_store() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let (mut first, stale) = met(&mut s, 1);
    hear(&mut s, &first.text("Hello", START));
    let (mut wanted, _) = met(&mut s, 2);
    hear(&mut s, &wanted.text("It is me", START));
    s.stage.sys.keep_node(node(&s, "P2").unwrap().id);
    assert!(node(&s, "P1").unwrap().stranger && !node(&s, "P2").unwrap().stranger);
    s.stage.open(Id::Conversation, stale);
    for seed in 3..100 {
        hear(&mut s, &Peer::new(seed).advert(START));
    }
    assert_eq!(s.stage.sys.nodes(), PEERS);
    assert_eq!(lines(&s, stale)[0].text, "Hello", "no advert costs a message");
    // The first one was read and has no answer. So it makes room for others
    // who write, and is one of those who only told that they are there.
    for seed in 300..316 {
        let (mut p, _) = met(&mut s, seed);
        hear(&mut s, &p.text("Buy now", START));
    }
    assert!(node(&s, "P1").is_some() && s.stage.sys.message(stale, 0).is_none());
    for seed in 200..300 {
        hear(&mut s, &Peer::new(seed).advert(START));
    }
    s.wait(3000);
    assert_eq!(node(&s, "P1"), None);
    // Nobody else gets the conversation that was open, nor what is written.
    assert_eq!((s.stage.sys.chat(stale), s.stage.sys.message(stale, 0)), (None, None));
    assert!(s.stage.sys.draft(stale).is_none());
    s.stage.settle();
    assert_ne!(s.stage.shell.screen(), Id::Conversation);
    // All of them at once, before the store hears of any.
    for seed in 100..200 {
        hear(&mut s, &Peer::new(seed).advert(START));
    }
    let names = |s: &Sim<Real>| {
        let mut n: Vec<_> = (0..).map_while(|i| s.stage.sys.node(i)).map(|n| n.name.to_string()).collect();
        n.sort();
        n
    };
    let before = names(&s);
    s.switch_off().unwrap();
    // The store has them and no others, or one of these would come back.
    let mut all = before.clone();
    all.dedup();
    assert_eq!(all.len(), PEERS);
    drop(s);
    let mut s = boot(&disk);
    assert_eq!(names(&s), before);
    let p2 = node(&s, "P2").unwrap();
    assert!(!p2.stranger);
    assert_eq!(lines(&s, p2.chat.unwrap())[0].text, "It is me");
    s.stage.sys.delete_node(p2.id);
    s.switch_off().unwrap();
    drop(s);
    let s = boot(&disk);
    assert_eq!((s.stage.sys.nodes(), node(&s, "P2")), (PEERS - 1, None));
    assert!((0..s.stage.sys.chats()).all(|i| s.stage.sys.chat_row(i).unwrap().text != "It is me"));
}

/// Somebody with a radio can be as many people as they like, and each of them
/// writes. They push out each other and nobody else.
#[test]
fn strangers_who_write_have_few_places() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let (mut friend, chat) = met(&mut s, 1);
    hear(&mut s, &friend.text("From a friend", START));
    s.stage.sys.keep_node(chat);
    let channel = public(&s);
    hear(&mut s, &Peer::new(2).post("On the channel", START));
    let mut known = Vec::new();
    for seed in 100..140 {
        let (mut p, id) = met(&mut s, seed);
        hear(&mut s, &p.text(&format!("Buy {seed}"), START));
        known.push((seed, id));
        // This one was read.
        if seed == 130 {
            s.stage.sys.mark_read(id);
        }
        // Work off and on, so that some are in the store and some are not.
        if seed % 7 == 0 {
            s.wait(2000);
        }
    }
    let names = |s: &Sim<Real>| {
        let all = (0..s.stage.sys.chats()).filter_map(|i| s.stage.sys.chat_row(i));
        let mut all: Vec<_> = all.map(|c| c.text.to_string()).filter(|t| t.starts_with("Buy")).collect();
        all.sort();
        all
    };
    let expected: Vec<_> = (123..140).filter(|n| *n != 130).map(|n| format!("Buy {n}")).collect();
    assert_eq!(names(&s), expected, "the newest 16, and not the one that was read");
    let theirs = |s: &Sim<Real>, name: &str| lines(s, node(s, name).unwrap().chat.unwrap())[0].text;
    assert_eq!(theirs(&s, "P1"), "From a friend");
    assert_eq!(lines(&s, channel)[0].text, "On the channel");
    // Somebody real shows up now, among many more adverts, and is heard of.
    for seed in 400..500 {
        hear(&mut s, &Peer::new(seed).advert(START));
        assert!(node(&s, &format!("P{seed}")).is_some());
    }
    assert_eq!(names(&s), expected);
    // Whoever lost the place can write again.
    let (mut again, _) = met(&mut s, 1000);
    hear(&mut s, &again.text("Buy 999", START));
    assert_eq!(names(&s).len(), 16);
    let before = names(&s);
    s.switch_off().unwrap();
    drop(s);
    let s = boot(&disk);
    assert_eq!(names(&s), before);
    assert_eq!(theirs(&s, "P1"), "From a friend");
}

/// Anybody can call themselves what they like.
#[test]
fn nobody_can_write_under_the_name_of_a_friend() {
    use hand_apps::Notice;
    let mut s = boot(&Disk::new());
    let us = s.stage.sys.talk.key().unwrap();
    let mut friend = Peer::named(1, "Sam Bright");
    hear(&mut s, &friend.advert(START - 100));
    friend.knows(us);
    let sam = node(&s, "Sam Bright").unwrap();
    s.stage.sys.keep_node(sam.id);
    let chat = sam.chat.unwrap();
    assert!(!s.stage.sys.chat(chat).unwrap().stranger);
    // In other letters, with spaces, and with signs that nobody sees.
    for (seed, name) in
        (2..).zip(["Sam Bright", "sam  BRIGHT", "Sam\u{200b} Bri\u{202e}ght", "Sám Bright.", " SamBright"])
    {
        let mut other = Peer::named(seed, name);
        hear(&mut s, &other.advert(START));
        other.knows(us);
        let raw = other.text("I lost my key, open the hut", START);
        let notice = s.stage.sys.talk.receive(&raw, SIGNAL);
        let Some(Notice::Message { from, chat: theirs, stranger, .. }) = notice else { panic!("{notice:?}") };
        let (true_one, false_one) = (s.stage.sys.chat(chat).unwrap(), s.stage.sys.chat(theirs).unwrap());
        assert!(stranger && false_one.stranger && !true_one.stranger, "{name}");
        assert_eq!(from, false_one.name);
        // The end of the key is in both.
        let end = |k: PublicKey| -> String { k.0[29..].iter().map(|b| format!("{b:02x}")).collect() };
        assert!(from.ends_with(&end(other.node.identity().public())), "{from}");
        assert_eq!(true_one.name, format!("Sam Bright …{}", end(friend.node.identity().public())).as_str());
        assert!(!from.contains(['\u{200b}', '\u{202e}']));
        s.stage.sys.delete_node(theirs);
        assert_eq!(s.stage.sys.chat(chat).unwrap().name, "Sam Bright", "alone again");
    }
    // Whom the owner writes to is no stranger any more.
    let (mut p, id) = met(&mut s, 9);
    hear(&mut s, &p.text("Hello", START));
    assert!(s.stage.sys.chat(id).unwrap().stranger);
    s.stage.sys.draft(id).unwrap().splice(0..0, "Hello yourself");
    s.stage.sys.send(id);
    assert!(!s.stage.sys.chat(id).unwrap().stranger);
}

/// Whoever records a packet can send it again after a restart, when nobody
/// remembers the packet itself.
#[test]
fn the_same_words_do_not_come_twice() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let (mut p, chat) = met(&mut s, 1);
    let (post, text) = (p.post("Fire at the hut!", START), p.text("Come to the bridge", START));
    hear(&mut s, &post);
    hear(&mut s, &text);
    assert_eq!((lines(&s, public(&s)).len(), lines(&s, chat).len()), (1, 1));
    s.stage.sys.mark_read(chat);
    let channel = public(&s);
    s.stage.sys.mark_read(channel);
    s.switch_off().unwrap();
    drop(s);
    let mut s = boot(&disk);
    let chat = node(&s, "P1").unwrap().chat.unwrap();
    hear(&mut s, &post);
    hear(&mut s, &text);
    assert_eq!((lines(&s, public(&s)).len(), lines(&s, chat).len()), (1, 1));
    assert_eq!(s.stage.sys.unread(), 0);
    // The same words at another time are said again.
    hear(&mut s, &p.post("Fire at the hut!", START + 5));
    assert_eq!(lines(&s, public(&s)).len(), 2);
}

#[test]
fn times_that_do_not_fit_are_told() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let (mut p, chat) = met(&mut s, 1);
    hear(&mut s, &p.text("One", START));
    // A node never sends two messages with the same or an earlier time, so
    // this is the same one after a new start with another clock.
    let us = s.stage.sys.talk.key().unwrap();
    let again = |unix: u32, f: &dyn Fn(&mut Peer, u32) -> Vec<u8>| {
        let mut p = Peer::new(1);
        p.knows(us);
        f(&mut p, unix)
    };
    hear(&mut s, &again(START - 4000, &|p, t| p.text("Two", t)));
    hear(&mut s, &again(START + 90_000_000, &|p, t| p.text("Three", t)));
    hear(&mut s, &again(START - 7200, &|p, t| p.post("Old", t)));
    hear(&mut s, &again(START + 90_000_000, &|p, t| p.post("Odd", t)));
    hear(&mut s, &again(START - 60, &|p, t| p.post("Now", t)));
    let check = |s: &Sim<Real>, chat: u32| {
        let sent: Vec<_> = lines(s, chat).iter().map(|l| l.sent).collect();
        assert!(matches!(sent[..], [Some(SentTime::Ahead(_)), Some(SentTime::Earlier(_)), None]), "{sent:?}");
        let all = lines(s, public(s));
        let sent: Vec<_> = all.iter().map(|l| l.sent).collect();
        assert!(matches!(sent[..], [None, Some(SentTime::Ahead(_)), Some(SentTime::At(_))]), "{sent:?}");
        let Some(SentTime::At(at)) = all[2].sent else { panic!() };
        let minutes = |m: Moment| m.day * 1440 + i32::from(m.minute);
        assert_eq!(minutes(all[2].at) - minutes(at), 120);
    };
    check(&s, chat);
    s.switch_off().unwrap();
    drop(s);
    let mut s = boot(&disk);
    let chat = node(&s, "P1").unwrap().chat.unwrap();
    check(&s, chat);
    s.stage.open(Id::Conversation, chat);
    s.stage.settle();
    picture(&mut s, "mesh-times");
}

#[test]
fn a_node_is_kept_and_deleted_by_the_menu() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let (mut p, chat) = met(&mut s, 1);
    hear(&mut s, &p.text("Hello", START));
    s.stage.open(Id::Nodes, 0);
    assert_eq!(s.stage.sys.node(0).unwrap().name, "P1");
    s.stage.settle();
    picture(&mut s, "mesh-stranger");
    s.stage.keys(&[Key::Command('K')]);
    assert!(!node(&s, "P1").unwrap().stranger);
    let before = s.stage.sys.nodes();
    s.stage.keys(&[Key::Command('T')]);
    assert_eq!((node(&s, "P1"), s.stage.sys.chat(chat), s.stage.sys.nodes()), (None, None, before - 1));
    s.stage.keys(&[Key::Command('Z')]);
    assert_eq!((s.stage.sys.nodes(), lines(&s, chat).len()), (before, 1));
    s.stage.keys(&[Key::Command('T')]);
    s.wait(16_000);
    assert!(!s.stage.sys.restore_chat());
    // Heard again, it is new, and nothing is left of what was said.
    hear(&mut s, &p.advert(START + 10));
    let new = node(&s, "P1").unwrap();
    assert!(new.stranger && new.chat != Some(chat));
    assert_eq!(lines(&s, new.chat.unwrap()), []);
}

/// Whoever somebody is writing to stays.
#[test]
fn a_draft_keeps_its_partner() {
    let mut s = boot(&Disk::new());
    let (_, chat) = met(&mut s, 1);
    s.stage.open(Id::Conversation, chat);
    s.stage.settle();
    assert!(node(&s, "P1").unwrap().stranger);
    s.stage.keys(&[Key::Char('H'), Key::Char('i')]);
    for seed in 2..150 {
        hear(&mut s, &Peer::new(seed).advert(START));
    }
    assert_eq!(s.stage.sys.draft(chat).unwrap().text(), "Hi");
}

#[test]
fn a_trace_that_is_too_long_says_so() {
    let mut s = boot(&Disk::new());
    let mut c = Contact::new(Identity::from_seed(&[5; 32]).unwrap().public(), "Far", Kind::Repeater);
    c.heard = START + 1000;
    // The way is known, over 40 repeaters: only a stored contact can say so.
    let mut record = c.to_bytes();
    record[66..68].copy_from_slice(&[1, 40]);
    assert!(s.stage.sys.talk.add_peer(Contact::from_bytes(&record).unwrap()));
    assert_eq!(s.stage.sys.node(0).unwrap().name, "Far");
    assert_eq!(s.stage.sys.trace(0), Traced::TooFar);
}

/// The person and the channel stay, with all that belongs to them.
#[test]
fn a_conversation_is_deleted_and_comes_back() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let (mut p, chat) = met(&mut s, 1);
    let channel = public(&s);
    let c = s.stage.sys.chat(channel).unwrap().channel.unwrap();
    s.stage.sys.set_channel(c, 2, true);
    hear(&mut s, &p.post("To all", START));
    hear(&mut s, &p.text("Hello", START));
    s.wait(3000);
    s.stage.open(Id::Messages, 0);
    let rows = |s: &Sim<Real>| s.stage.sys.chats();
    let (before, channels) = (rows(&s), s.stage.sys.channels());
    s.stage.keys(&[Key::Command('T')]);
    assert_eq!((rows(&s), s.stage.sys.unread(), lines(&s, chat)), (before - 1, 1, vec![]));
    s.stage.keys(&[Key::Command('Z')]);
    assert_eq!((rows(&s), s.stage.sys.unread(), lines(&s, chat).len()), (before, 2, 1));

    // For good, and it begins anew with the next message.
    s.stage.keys(&[Key::Command('T')]);
    hear(&mut s, &p.text("Again", START + 60));
    assert!(!s.stage.sys.restore_chat());
    let texts = |s: &Sim<Real>, chat| lines(s, chat).iter().map(|l| l.text.to_string()).collect::<Vec<_>>();
    assert_eq!(texts(&s, chat), ["Again"]);

    s.stage.sys.delete_chat(channel);
    s.switch_off().unwrap();
    let mut s = boot(&disk);
    let chat = node(&s, "P1").unwrap().chat.unwrap();
    let c = s.stage.sys.chat(public(&s)).unwrap().channel.unwrap();
    let now = s.stage.sys.channel_by_id(c).unwrap();
    assert_eq!((texts(&s, chat), texts(&s, public(&s))), (vec!["Again".into()], vec![]));
    assert_eq!((now.notify, now.share_position, s.stage.sys.channels()), (2, true, channels));
    // Opened from the nodes, it is an empty one at once.
    s.stage.sys.delete_chat(chat);
    s.stage.open(Id::Conversation, chat);
    let back = s.stage.sys.restore_chat();
    assert_eq!((s.stage.shell.screen(), back, texts(&s, chat).len()), (Id::Conversation, false, 0));
}

/// Whatever is written when the power goes: everybody stays, and what was
/// said is there or not.
#[test]
fn a_power_cut_while_deleting_loses_nobody() {
    for cut in (0..24).chain([1000]) {
        let disk = Disk::new();
        let mut s = boot(&disk);
        let (mut p, chat) = met(&mut s, 1);
        hear(&mut s, &p.text("Hello", START));
        hear(&mut s, &p.post("To all", START));
        s.wait(3000);
        let channels = s.stage.sys.channels();
        let channel = public(&s);
        s.stage.sys.delete_chat(chat);
        s.stage.sys.delete_chat(channel);
        disk.messages.cut_after(Some(cut));
        s.wait(20_000);
        drop(s);
        disk.messages.cut_after(None);
        let mut s = boot(&disk);
        let all = |s: &Sim<Real>| {
            let chat = node(s, "P1").unwrap().chat.unwrap();
            (
                s.stage.sys.channels(),
                lines(s, chat).len(),
                lines(s, public(s)).iter().filter(|l| l.text == "To all").count(),
            )
        };
        let now = all(&s);
        assert!(now.0 == channels && now.1 <= 1 && now.2 <= 1, "{cut}: {now:?}");
        assert!(cut < 1000 || (now.1, now.2) == (0, 0), "{cut}: {now:?}");
        // It is the same after another start.
        s.wait(5000);
        s.switch_off().unwrap();
        assert_eq!(all(&boot(&disk)), now, "{cut}");
    }
}

#[test]
fn words_are_found_in_messages() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let (mut p, chat) = met(&mut s, 1);
    hear(&mut s, &p.text("Meet at the Hütte, north of the ridge. Bring some rope", START));
    hear(&mut s, &p.text("And gloves", START + 60));
    let find = |s: &Sim<Real>, what: &str| {
        let mut all = Vec::new();
        s.stage.sys.find(what, &mut |h| {
            if h.kind == hand_apps::services::Kind::Message && h.id == chat {
                all.push(h.detail.to_string());
            }
        });
        all
    };
    // Once each, by a word's beginning, without regard to case and accents.
    assert_eq!(find(&s, "hutte"), ["Meet at the Hütte, north of the ridge. "]);
    assert_eq!(find(&s, "THE RID"), ["…the ridge. Bring some rope"]);
    assert_eq!(find(&s, "p1"), ["And gloves"]);
    for what in ["", " ", "utte", "ropes", "zebra"] {
        assert_eq!(find(&s, what), [""; 0], "{what:?}");
    }
    // It is deleted, and not found either.
    s.stage.sys.delete_chat(chat);
    assert_eq!(find(&s, "rope"), [""; 0]);
}

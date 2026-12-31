//! Messages by Reticulum from the screens of one device to those of another,
//! with the store, the lock and a radio of the mesh that only listens.

mod device;
mod net;

use device::{Parts, Unit};
use hand_apps::screen::Notice;
use hand_apps::services::*;
use hand_rns::announce::{Contents, Stamp};
use hand_rns::frame::{Decoder, Framing};
use hand_rns::identity::Identity;
use hand_rns::lxmf::{self, Draft, Profile};
use hand_rns::node::{Least, Node};
use hand_rns::packet::{Kind, Packet};
use hand_rns::stamp::Work;
use hand_system::post::FRIENDS;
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
        _ = self.node.receive(theirs, 0, 0, &mut net::Dice, &mut [0; 500]);
        let to = Packet::parse(theirs).unwrap().header.address;
        let d = Draft { to, time: DAY.into(), title: &[], content: text.as_bytes(), fields: &[] };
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
}

impl Reference {
    fn start() -> Self {
        let python = std::env::var_os("HAND_RNS_PYTHON").expect("a Python that has the packages rns and lxmf");
        // Below those that the system hands out to others.
        let port = 11_000 + (std::process::id() % 1000) as u16;
        let folder = std::env::temp_dir().join(format!("hand-post-{}", std::process::id()));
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
        let mut r = Self { input: child.stdin.take().unwrap(), child, said, folder, port, wire: None };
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
                    a.net.give(&p);
                }
            }
        }
        let mut out = vec![];
        go(clock, &mut [a], 20, |_, p| {
            out.extend(Framing::Hdlc.encode(p));
            false
        });
        if let Some((s, _)) = &mut self.wire {
            s.write_all(&out).unwrap();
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
    assert_eq!(texts[..2], ["Grüße von hier", "Und zurück"]);
    assert_eq!(texts[2..].concat().split_whitespace().collect::<String>(), long.split_whitespace().collect::<String>());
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

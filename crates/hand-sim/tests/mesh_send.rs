//! Devices that send on the mesh: two of them, a repeater between them, and a
//! room. Nothing is transmitted: packets go from one to the other in memory,
//! and some of them get lost, damaged, doubled or late.

use hand_apps::Id;
use hand_apps::services::*;
use hand_meshcore::model::{Kind, Signal};
use hand_meshcore::server::Server;
use hand_meshcore::{Identity, MAX_PACKET};
use hand_sim::machine::{Disk, Sim, Unit, audio_model, start_unit};
use hand_sim::neighbours::Weather;
use hand_ui::Key;

/// By our clock at the start: December 2026.
const START: i64 = 1_798_000_000;
const SIGNAL: Signal = Signal { rssi_dbm: -90, snr_quarter_db: 20 };
/// Of the repeater and of the room, in the list of who is there.
const RIDGE: usize = 8;
const HUT: usize = 9;

fn identity(seed: u8) -> Identity {
    Identity::from_seed(&[seed; 32]).unwrap()
}

fn boot(disk: &Disk, unix: i64) -> Sim<Unit> {
    let ready = |b: &mut hand_system::Bare| {
        audio_model(b);
        b.mesh_sends = true;
    };
    let mut s = Sim::at(start_unit(disk.clone(), Vec::new(), ready).unwrap(), unix);
    s.helpers.is_alone = true;
    s.started();
    s.wait(100);
    s
}

/// The answers of somebody who wants to use the radio in the USA.
fn allow(s: &mut Sim<Unit>, name: &str) {
    s.stage.sys.set_pref(Pref::Region, 1);
    s.stage.sys.set_pref(Pref::MeshPreset, 1);
    s.stage.sys.set_mesh_name(name);
    s.stage.sys.set_radio(Radio::Mesh, true);
}

/// Everybody who is there, and the air between them: the devices and the room
/// hear only the repeater.
struct World {
    devices: Vec<Option<Sim<Unit>>>,
    disks: Vec<Disk>,
    ridge: Server,
    hut: Server,
    ms: u64,
    /// From whom, until when, and what.
    air: Vec<(usize, u64, Vec<u8>)>,
    later: Vec<(u64, usize, Vec<u8>)>,
    weather: Weather,
    dice: u32,
    /// What the devices have sent.
    sent: Vec<u32>,
}

const STEP: u64 = 50;

impl World {
    fn new(names: &[&str]) -> Self {
        let disks: Vec<_> = names.iter().map(|_| Disk::new()).collect();
        let mut devices: Vec<_> = disks.iter().map(|d| Some(boot(d, START))).collect();
        for (d, name) in devices.iter_mut().flatten().zip(names) {
            allow(d, name);
        }
        let mut w = Self {
            sent: vec![0; names.len()],
            devices,
            disks,
            ridge: Server::new(identity(3), "Ridge", Kind::Repeater, "chief", "guest"),
            hut: Server::new(identity(5), "Hut", Kind::Room, "chief", "guest"),
            ms: 0,
            air: Vec::new(),
            later: Vec::new(),
            weather: Weather::default(),
            dice: 1,
        };
        // One after the other, as they would be.
        w.ridge.advertise(0, START as u32);
        w.run(4000);
        w.hut.advertise(w.ms, START as u32);
        w.run(8000);
        for i in 0..w.devices.len() {
            assert!(w.at(i).stage.sys.introduce());
            w.run(8000);
        }
        w
    }

    fn at(&mut self, i: usize) -> &mut Sim<Unit> {
        self.devices[i].as_mut().unwrap()
    }

    fn unix(&self) -> i64 {
        START + (self.ms / 1000) as i64
    }

    fn chance(&mut self, of_thousand: u32) -> bool {
        self.dice = self.dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.dice >> 16) % 1000 < of_thousand
    }

    fn hear(&mut self, who: usize, raw: &[u8]) {
        let (ms, unix) = (self.ms, self.unix() as u32);
        match who {
            RIDGE => self.ridge.receive(ms, unix, raw, 20),
            HUT => self.hut.receive(ms, unix, raw, 20),
            i => {
                let Some(d) = &mut self.devices[i] else { return };
                if let Some(n) = d.stage.sys.talk.receive(raw, SIGNAL) {
                    let now = d.stage.now;
                    d.stage.shell.notify(&mut d.stage.sys, n, now);
                }
            }
        }
    }

    fn land(&mut self, from: usize, raw: &[u8]) {
        if let Some(d) = self.devices.get_mut(from).and_then(Option::as_mut) {
            d.stage.sys.talk.sent(raw.len() as u32 * 2000);
        }
        let all: Vec<_> = (0..self.devices.len()).chain([HUT]).collect();
        let to = if from == RIDGE { all } else { vec![RIDGE] };
        for to in to {
            let w = self.weather;
            if self.chance(w.lost) {
                continue;
            }
            let mut raw = raw.to_vec();
            if self.chance(w.damaged) {
                let at = self.dice as usize % raw.len();
                raw[at] ^= 1 << (self.dice >> 8 & 7);
            }
            if self.chance(w.doubled) {
                self.later.push((self.ms + 4000, to, raw.clone()));
            }
            if self.chance(w.late) {
                self.later.push((self.ms + 2500, to, raw));
            } else {
                self.hear(to, &raw);
            }
        }
    }

    fn run(&mut self, ms: u64) {
        for _ in 0..ms.div_ceil(STEP) {
            self.ms += STEP;
            let (now, unix) = (self.ms, self.unix());
            while let Some(i) = self.air.iter().position(|p| p.1 <= now) {
                let (from, _, raw) = self.air.swap_remove(i);
                self.land(from, &raw);
            }
            while let Some(i) = self.later.iter().position(|p| p.0 <= now) {
                let (_, to, raw) = self.later.swap_remove(i);
                self.hear(to, &raw);
            }
            self.hut.tick(now, unix as u32);
            let mut buf = [0; MAX_PACKET];
            for i in 0..self.devices.len() {
                let Some(d) = &mut self.devices[i] else { continue };
                d.wait(STEP);
                let s = &mut d.stage;
                let zone = hand_pim::zone::Zone::Floating;
                s.sys.talk.set_time(unix, zone, s.now);
                while let Some(n) = s.sys.talk.tick() {
                    s.shell.notify(&mut s.sys, n, s.now);
                }
                // One at a time, as at a place where everybody hears all.
                // Of the one that is on its way the node hears first.
                if self.air.iter().any(|p| p.0 == i) {
                    continue;
                }
                if let Some(n) = s.sys.talk.outgoing(&mut buf) {
                    if self.air.is_empty() {
                        self.sent[i] += 1;
                        self.air.push((i, now + n as u64 * 2, buf[..n].to_vec()));
                    } else {
                        s.sys.talk.busy();
                    }
                }
            }
            for (who, server) in [(RIDGE, &mut self.ridge), (HUT, &mut self.hut)] {
                if self.air.is_empty()
                    && let Some(n) = server.outgoing(now, &mut buf)
                {
                    self.air.push((who, now + n as u64 * 2, buf[..n].to_vec()));
                }
            }
        }
    }

    /// The battery is taken out, or it is switched off in good order, and then
    /// it starts again.
    fn restart(&mut self, i: usize, order: bool) {
        let mut d = self.devices[i].take().unwrap();
        // The firmware remembers this one.
        let on = d.stage.sys.radio(Radio::Mesh).on == Some(true);
        if order {
            d.switch_off().unwrap();
        }
        drop(d);
        self.air.retain(|p| p.0 != i);
        let mut d = boot(&self.disks[i], self.unix());
        d.stage.sys.set_radio(Radio::Mesh, on);
        self.devices[i] = Some(d);
        self.run(STEP);
    }

    fn write(&mut self, i: usize, chat: u32, text: &str) {
        let d = self.at(i);
        d.stage.sys.draft(chat).unwrap().splice(0..0, text);
        d.stage.sys.send(chat);
    }
}

fn node(s: &Sim<Unit>, name: &str) -> Node {
    (0..).map_while(|i| s.stage.sys.node(i)).find(|n| n.name == name).unwrap_or_else(|| panic!("no {name}"))
}

fn chat(s: &Sim<Unit>, name: &str) -> u32 {
    node(s, name).chat.unwrap()
}

/// The newest last.
fn lines(s: &Sim<Unit>, chat: u32) -> Vec<Line> {
    let mut all: Vec<_> = (0..).map_while(|i| s.stage.sys.message(chat, i)).collect();
    all.reverse();
    all
}

fn texts(s: &Sim<Unit>, chat: u32) -> Vec<String> {
    lines(s, chat).iter().map(|l| l.text.to_string()).collect()
}

fn state(s: &Sim<Unit>, chat: u32) -> Option<Delivery> {
    lines(s, chat).last().unwrap().delivery
}

fn channel(s: &Sim<Unit>, name: &str) -> Option<Channel> {
    (0..).map_while(|i| s.stage.sys.channel(i)).find(|c| c.name == name)
}

/// With `HAND_SIM_PICTURES=folder` the screen is kept there.
fn picture(s: &mut Sim<Unit>, name: &str) {
    s.stage.settle();
    if let Some(folder) = std::env::var_os("HAND_SIM_PICTURES") {
        let path = std::path::Path::new(&folder).join(format!("{name}.png"));
        hand_sim::save_png(s.stage.frame(), 1, &path).unwrap();
    }
}

/// Lets the simulator's own neighbours do the radio's work.
fn with_neighbours() -> Sim<Unit> {
    let mut s = boot(&Disk::new(), START);
    s.helpers.is_alone = false;
    s
}

/// Nothing leaves the device before the owner has said where it is, also when
/// the radio is on and somebody writes.
#[test]
fn nothing_is_sent_before_a_region_is_chosen() {
    let mut s = with_neighbours();
    s.stage.sys.set_mesh_name("Robin");
    s.stage.sys.set_radio(Radio::Mesh, true);
    s.wait(20_000);
    // It hears the others all the same.
    let sam = chat(&s, "Sam Bright");
    s.stage.sys.draft(sam).unwrap().splice(0..0, "Are you there?");
    s.stage.sys.send(sam);
    s.wait(20_000);
    assert_eq!((s.helpers.air.sent, state(&s, sam)), (0, Some(Delivery::Waiting)));
    assert!(s.stage.sys.air().is_none());

    s.stage.open(Id::MeshRadio, 0);
    picture(&mut s, "mesh-no-region");
    // The list, its third line from the top, and yes.
    s.stage.keys(&[Key::Enter]);
    s.stage.settle();
    s.stage.keys(&[Key::Down, Key::Enter]);
    s.stage.settle();
    picture(&mut s, "mesh-region-ask");
    assert_eq!(s.stage.sys.pref(Pref::MeshPreset), 0, "not before it is confirmed");
    s.wait(1000);
    // Cancel has the focus.
    s.stage.keys(&[Key::Right, Key::Enter]);
    s.stage.settle();
    assert_eq!((s.stage.sys.pref(Pref::Region), s.stage.sys.pref(Pref::MeshPreset)), (1, 1));
    picture(&mut s, "mesh-region");
    let air = s.stage.sys.air().unwrap();
    assert_eq!((air.khz, air.dbm, air.share), (910_525, -4, 1000));
    // What was written before goes now.
    s.wait(60_000);
    assert!(s.helpers.air.sent > 0);
    let all = lines(&s, sam);
    assert_eq!((all[0].text.as_str(), all[0].delivery), ("Are you there?", Some(Delivery::Delivered)));
    assert!(all.len() > 1, "Sam has answered");

    // Receive only: the same as before.
    s.stage.sys.set_pref(Pref::Region, 3);
    s.wait(1000);
    let sent = s.helpers.air.sent;
    s.stage.sys.introduce();
    s.wait(60_000);
    assert_eq!(s.helpers.air.sent, sent);
    s.stage.open(Id::MeshRadio, 0);
    picture(&mut s, "mesh-receive-only");
}

/// Somebody who writes without a pause in Europe: the law gives 6 minutes of each
/// hour in that band. What is too much waits, and nothing is lost.
#[test]
fn no_hour_has_more_than_the_law_allows() {
    let mut s = with_neighbours();
    s.stage.sys.set_pref(Pref::Region, 0);
    s.stage.sys.set_pref(Pref::MeshPreset, 1);
    s.stage.sys.set_radio(Radio::Mesh, true);
    s.wait(20_000);
    assert_eq!(s.stage.sys.air().unwrap().share, 100);
    let public = channel(&s, "Public").unwrap().chat;
    let long = "Again and again ".repeat(8);
    let mut written = 0;
    // Three hours, of which each one would do without the law.
    for _ in 0..3 * 180 {
        for _ in 0..3 {
            // No more than what it can hold.
            if lines(&s, public).iter().filter(|l| l.delivery == Some(Delivery::Waiting)).count() < 8 {
                written += 1;
                s.stage.sys.draft(public).unwrap().splice(0..0, &format!("{written} {long}"));
                s.stage.sys.send(public);
            }
        }
        s.wait(20_000);
    }
    let (most, sent) = (s.helpers.air.most, s.helpers.air.sent);
    assert!(most <= 360_000_000, "{most}");
    assert!(most > 355_000_000, "it has tried: {most}");
    assert!(sent > 500, "{sent}");
}

#[test]
fn a_channel_goes_from_one_device_to_the_other_by_its_link() {
    let mut w = World::new(&["Robin", "Alex"]);
    // Made on one, by its keys.
    let s = w.at(0);
    s.stage.open(Id::Nodes, 2);
    picture(s, "mesh-channels");
    s.stage.open(Id::ChannelAdd, 0);
    s.stage.type_text("Climbers");
    picture(s, "mesh-new-channel");
    s.stage.keys(&[Key::Enter]);
    s.stage.settle();
    assert_eq!(s.stage.shell.screen(), Id::Channel);
    let made = channel(s, "Climbers").unwrap();
    assert!(!made.public && made.key_bits == 128);
    let link = s.stage.sys.invitation(made.id);
    s.stage.open(Id::MeshLink, made.id);
    picture(s, "mesh-invite");
    // Joined on the other, with the text of the code.
    let t = w.at(1);
    t.stage.open(Id::ChannelAdd, 1);
    t.stage.type_text(&link);
    picture(t, "mesh-join");
    t.stage.keys(&[Key::Enter]);
    t.stage.settle();
    let theirs = channel(t, "Climbers").unwrap();
    assert_eq!(t.stage.shell.screen(), Id::Channel);
    // Once more gives no second one.
    assert_eq!(t.stage.sys.add_by_text(&link, "Another"), Added::Channel(theirs.id));

    w.write(0, made.chat, "Who comes along?");
    w.run(8000);
    w.write(1, theirs.chat, "I do");
    w.run(8000);
    let all = lines(w.at(1), theirs.chat);
    assert_eq!((all[0].text.as_str(), all[0].author.as_str()), ("Who comes along?", "Robin"));
    assert_eq!(texts(w.at(0), made.chat), ["Who comes along?", "I do"]);
    // The repeater passed it on, and is known by its name.
    assert_eq!(state(w.at(1), theirs.chat), Some(Delivery::Relayed("Ridge".into())));

    // It is there after the battery was out, with its messages.
    w.run(3000);
    w.restart(1, false);
    let theirs = channel(w.at(1), "Climbers").unwrap();
    assert_eq!(texts(w.at(1), theirs.chat), ["Who comes along?", "I do"]);
    // Left: nothing comes any more, also not after a start.
    w.at(1).stage.sys.leave(theirs.id);
    w.run(3000);
    w.restart(1, true);
    w.write(0, made.chat, "Still there?");
    w.run(8000);
    assert!(channel(w.at(1), "Climbers").is_none());
}

/// Whoever joins types or scans something, and that can be anything.
#[test]
fn what_is_no_key_is_refused() {
    let mut s = boot(&Disk::new(), START);
    allow(&mut s, "Robin");
    let key = "00112233445566778899aabbccddeeff";
    let before = s.stage.sys.channels();
    for bad in [
        "",
        " ",
        "#",
        "# a",
        "#a b",
        "##a",
        "hello",
        "0011",
        &key[1..],
        "meshcore://",
        "meshcore://channel/add?name=A&secret=00",
        "meshcore://channel/add?secret=00112233445566778899aabbccddeeff",
        "https://example.org/",
    ] {
        assert_eq!(s.stage.sys.add_by_text(bad, ""), Added::Bad, "{bad:?}");
    }
    assert_eq!(s.stage.sys.add_by_text(key, ""), Added::Bad, "a key has no name of its own");
    assert_eq!(s.stage.sys.channels(), before);
    // The name of an open one is its key, and every device gets the same.
    let Added::Channel(id) = s.stage.sys.add_by_text("#test", "") else { panic!() };
    let link = s.stage.sys.invitation(id);
    assert!(link.contains("9cd8fcf22a47333b591d96a2b848b73f"), "as in MeshCore's own document: {link}");
    assert_eq!(s.stage.sys.channel_by_id(id).unwrap().name, "#test");
    assert!(matches!(s.stage.sys.add_by_text(key, "Short"), Added::Channel(_)));
    assert!(matches!(s.stage.sys.add_by_text(&key.repeat(2), "Long"), Added::Channel(_)));
    assert_eq!(channel(&s, "Long").unwrap().key_bits, 256);
    let Added::Channel(public) = s.stage.sys.add_by_text("Public", "") else { panic!() };
    assert!(s.stage.sys.channel_by_id(public).unwrap().public);
    // Until there is no place.
    let mut n = 0;
    let last = loop {
        n += 1;
        match s.stage.sys.add_by_text(&format!("#more{n}"), "") {
            Added::Channel(_) => {}
            other => break other,
        }
    };
    assert_eq!((last, s.stage.sys.channels()), (Added::Full, 8));
    assert_eq!(s.stage.sys.make_channel("One more"), None);
    // Somebody's own code brings them in, to stay.
    let other = boot(&Disk::new(), START).stage.sys.my_link();
    let Added::Node(id) = s.stage.sys.add_by_text(&other, "") else { panic!("{other}") };
    assert!(!(0..).map_while(|i| s.stage.sys.node(i)).find(|n| n.id == id).unwrap().stranger);
    let own = s.stage.sys.my_link();
    assert_eq!(s.stage.sys.add_by_text(&own, ""), Added::Bad, "nobody writes to themselves");
}

#[test]
fn a_room_lets_in_whoever_knows_the_word() {
    let mut w = World::new(&["Robin", "Alex"]);
    w.hut.post(w.unix() as u32 - 50, &identity(40).public(), "The key is under the stone");
    let id = node(w.at(0), "Hut").id;
    let s = w.at(0);
    s.stage.open(Id::MeshNode, id);
    picture(s, "mesh-room-door");
    s.stage.type_text("wrong");
    s.stage.keys(&[Key::Enter]);
    assert_eq!(s.stage.sys.way(id).unwrap().login, Login::Asking);
    // A room says nothing to a wrong word. It is asked three times.
    w.run(60_000);
    assert_eq!(w.at(0).stage.sys.way(id).unwrap().login, Login::NoAnswer);
    picture(w.at(0), "mesh-room-silent");
    w.at(0).stage.type_text("guest");
    w.at(0).stage.keys(&[Key::Enter]);
    w.run(8000);
    assert_eq!(w.at(0).stage.sys.way(id).unwrap().login, Login::In);
    picture(w.at(0), "mesh-room-in");
    w.run(15_000);
    // What was written before, by somebody whom nobody knows.
    let here = chat(w.at(0), "Hut");
    let all = lines(w.at(0), here);
    let author: String = identity(40).public().0[..2].iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!((all[0].text.as_str(), all[0].author.as_str()), ("The key is under the stone", author.as_str()));

    let there = node(w.at(1), "Hut").id;
    assert!(w.at(1).stage.sys.log_in(there, "guest"));
    w.run(20_000);
    w.write(0, here, "I have put it back");
    w.run(30_000);
    assert_eq!(state(w.at(0), here), Some(Delivery::Delivered));
    let theirs = chat(w.at(1), "Hut");
    let all = lines(w.at(1), theirs);
    assert_eq!(all.len(), 2);
    assert_eq!((all[1].text.as_str(), all[1].author.as_str()), ("I have put it back", "Robin"));
    w.at(0).stage.open(Id::Conversation, here);
    picture(w.at(0), "mesh-room-talk");

    // After a start nobody is let in, and no post comes twice.
    w.run(3000);
    w.restart(1, false);
    let there = node(w.at(1), "Hut").id;
    assert_eq!(w.at(1).stage.sys.way(there).unwrap().login, Login::No);
    assert!(w.at(1).stage.sys.log_in(there, "chief"));
    w.run(20_000);
    assert_eq!(w.at(1).stage.sys.way(there).unwrap().login, Login::Admin);
    let theirs = chat(w.at(1), "Hut");
    assert_eq!(texts(w.at(1), theirs), ["The key is under the stone", "I have put it back"]);
}

#[test]
fn a_way_is_found_measured_and_forgotten() {
    let mut w = World::new(&["Robin", "Alex"]);
    let (alex, ridge) = (node(w.at(0), "Alex").id, node(w.at(0), "Ridge").id);
    assert_eq!(w.at(0).stage.sys.way(alex).unwrap().hops, None);
    w.at(0).stage.open(Id::MeshNode, alex);
    picture(w.at(0), "mesh-way-unknown");
    // A companion of ours answers no questions, so a message finds the way.
    assert!(w.at(0).stage.sys.find_way(alex));
    assert!(!w.at(0).stage.sys.find_way(alex), "one at a time");
    w.run(70_000);
    assert_eq!(w.at(0).stage.sys.way(alex).unwrap().search, Quest::NoAnswer);
    let to = chat(w.at(0), "Alex");
    w.write(0, to, "Hello");
    w.run(15_000);
    let way = w.at(0).stage.sys.way(alex).unwrap();
    assert_eq!((way.hops, way.via.as_str()), (Some(1), "Ridge"));
    let i = (0..).find(|i| w.at(0).stage.sys.node(*i).unwrap().id == alex).unwrap();
    assert_eq!(w.at(0).stage.sys.trace(i), Traced::Sent);
    assert_eq!(w.at(0).stage.sys.way(alex).unwrap().trace, Quest::Runs);
    w.run(8000);
    let s = w.at(0);
    assert_eq!(s.stage.sys.way(alex).unwrap().trace, Quest::Done);
    assert_eq!(s.stage.sys.trace_step(alex, 0), Some(("Ridge".into(), 20)));
    assert_eq!(s.stage.sys.trace_step(alex, 1), Some((Default::default(), 20)));
    assert_eq!(s.stage.sys.trace_step(alex, 2), None);
    picture(s, "mesh-way");
    s.stage.keys(&[Key::Command('W')]);
    assert_eq!(s.stage.sys.way(alex).unwrap().hops, None);

    // A repeater tells how it is, once somebody is let in.
    let s = w.at(0);
    s.stage.open(Id::MeshNode, ridge);
    s.stage.type_text("chief");
    s.stage.keys(&[Key::Enter]);
    w.run(8000);
    assert_eq!(w.at(0).stage.sys.way(ridge).unwrap().login, Login::Admin);
    assert!(w.at(0).stage.sys.ask_status(ridge));
    w.run(8000);
    let status = w.at(0).stage.sys.way(ridge).unwrap().status.unwrap();
    assert_eq!(status.millivolts, 4012);
    assert!(status.received > 5 && status.sent > 5);
    picture(w.at(0), "mesh-repeater");

    // It is gone. A trace along it ends all the same.
    w.weather.lost = 1000;
    let i = (0..).find(|i| w.at(0).stage.sys.node(*i).unwrap().id == ridge).unwrap();
    assert_eq!(w.at(0).stage.sys.trace(i), Traced::Sent);
    w.run(70_000);
    assert_eq!(w.at(0).stage.sys.way(ridge).unwrap().trace, Quest::NoAnswer);
}

/// The way was good once. Then the repeater has lost it: the last try goes to
/// everybody and finds a new one.
#[test]
fn a_message_waits_for_the_radio_and_for_the_other_one() {
    let mut w = World::new(&["Robin", "Alex"]);
    let (to, back) = (chat(w.at(0), "Alex"), chat(w.at(1), "Robin"));
    w.at(0).stage.sys.set_radio(Radio::Mesh, false);
    w.run(1000);
    let sent = w.sent[0];
    w.write(0, to, "One");
    w.run(1000);
    w.write(0, to, "Two");
    w.run(20_000);
    assert_eq!(w.sent[0], sent, "the radio is off");
    let states = |s: &Sim<Unit>| lines(s, to).iter().map(|l| l.delivery.unwrap()).collect::<Vec<_>>();
    assert_eq!(states(w.at(0)), [Delivery::Waiting, Delivery::Waiting]);
    w.at(0).stage.open(Id::Conversation, to);
    picture(w.at(0), "mesh-waiting");
    // The battery is out, and they wait still.
    w.restart(0, false);
    let to = chat(w.at(0), "Alex");
    assert_eq!(texts(w.at(0), to), ["One", "Two"]);
    w.at(0).stage.sys.set_radio(Radio::Mesh, true);
    w.run(40_000);
    assert!(lines(w.at(0), to).iter().all(|l| l.delivery == Some(Delivery::Delivered)));
    assert_eq!(texts(w.at(1), back), ["One", "Two"], "in this order, once each");

    // Nobody is there: it fails, and goes again when the owner says so.
    w.weather.lost = 1000;
    w.write(0, to, "Three");
    w.run(120_000);
    assert_eq!(state(w.at(0), to), Some(Delivery::Failed));
    w.run(3000);
    w.weather.lost = 0;
    let s = w.at(0);
    s.stage.open(Id::Conversation, to);
    picture(s, "mesh-failed");
    assert!(s.stage.sys.send_again(to));
    w.run(30_000);
    assert_eq!(state(w.at(0), to), Some(Delivery::Delivered));
    assert_eq!(texts(w.at(1), back), ["One", "Two", "Three"]);

    // It had arrived, only nobody heard so. Sent again, it is the same one.
    w.at(1).stage.sys.set_radio(Radio::Mesh, false);
    w.write(0, to, "Four");
    w.run(150_000);
    assert_eq!(state(w.at(0), to), Some(Delivery::Failed));
    w.at(1).stage.sys.set_radio(Radio::Mesh, true);
    w.run(1000);
    assert!(w.at(0).stage.sys.send_again(to));
    w.run(30_000);
    assert_eq!(state(w.at(0), to), Some(Delivery::Delivered));
    assert_eq!(texts(w.at(1), back), ["One", "Two", "Three", "Four"]);
}

/// A day later nobody wants to read that the soup is ready.
#[test]
fn what_waits_for_more_than_a_day_is_not_sent() {
    let mut w = World::new(&["Robin", "Alex"]);
    let to = chat(w.at(0), "Alex");
    w.at(0).stage.sys.set_radio(Radio::Mesh, false);
    w.write(0, to, "The soup is ready");
    w.run(3000);
    w.ms += 25 * 3_600_000;
    w.restart(0, true);
    let to = chat(w.at(0), "Alex");
    w.at(0).stage.sys.set_radio(Radio::Mesh, true);
    w.run(20_000);
    assert_eq!(state(w.at(0), to), Some(Delivery::Failed));
    let back = chat(w.at(1), "Robin");
    assert_eq!(texts(w.at(1), back), [""; 0]);
}

/// A third of everything goes wrong in one way or another. What one side calls
/// delivered is there, and nothing is there twice.
#[test]
fn bad_weather_loses_time_but_no_message_silently() {
    let mut w = World::new(&["Robin", "Alex"]);
    w.weather = Weather { lost: 120, damaged: 60, doubled: 100, late: 100 };
    let chats = [chat(w.at(0), "Alex"), chat(w.at(1), "Robin")];
    for n in 0..12 {
        for (i, chat) in chats.into_iter().enumerate() {
            w.write(i, chat, &format!("{i}-{n}"));
        }
        w.run(20_000);
        // One of them starts again in the middle of it all.
        if n == 6 {
            w.restart(1, true);
            assert_eq!(chat(w.at(1), "Robin"), chats[1]);
        }
    }
    w.run(120_000);
    let mut delivered = 0;
    for i in 0..2 {
        let there = texts(w.at(1 - i), chats[1 - i]);
        for l in lines(w.at(i), chats[i]).iter().filter(|l| l.delivery.is_some()) {
            let n = there.iter().filter(|t| **t == *l.text).count();
            let state = l.delivery.unwrap();
            assert!(n <= 1, "{} came {n} times", l.text);
            assert!(matches!(state, Delivery::Delivered | Delivery::Failed), "{}: {state:?}", l.text);
            assert!(state == Delivery::Failed || n == 1, "{} is not there", l.text);
            delivered += usize::from(state == Delivery::Delivered);
        }
    }
    // Keys and delays are new each time. In 100 runs 18 to 24 arrived; if each was sent only once, about 11 would.
    assert!(delivered >= 14, "{delivered} of 24");
}

/// Whenever the power goes: a message that waits is there or not, and a new
/// channel is whole or not there.
#[test]
fn a_power_cut_leaves_no_half_channel_and_no_half_message() {
    for cut in (0..20).chain([1000]) {
        let disk = Disk::new();
        let mut s = boot(&disk, START);
        allow(&mut s, "Robin");
        s.stage.sys.set_radio(Radio::Mesh, false);
        s.wait(3000);
        disk.messages.cut_after(Some(cut));
        let id = s.stage.sys.make_channel("Climbers").unwrap();
        let link = s.stage.sys.invitation(id);
        let chat = s.stage.sys.channel_by_id(id).unwrap().chat;
        s.stage.sys.draft(chat).unwrap().splice(0..0, "First");
        s.stage.sys.send(chat);
        s.wait(5000);
        drop(s);
        disk.messages.cut_after(None);
        let s = boot(&disk, START + 10);
        let there = channel(&s, "Climbers");
        assert!(channel(&s, "Public").is_some(), "{cut}");
        if let Some(c) = there {
            assert_eq!(s.stage.sys.invitation(c.id), link, "{cut}: the same key");
            assert!(texts(&s, c.chat).iter().all(|t| t == "First"), "{cut}");
            assert!(texts(&s, c.chat).len() <= 1, "{cut}");
        }
        assert!(cut < 1000 || there.is_some_and(|c| texts(&s, c.chat) == ["First"]), "{cut}");
    }
}

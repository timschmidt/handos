//! Our node in one network with nodes made of the original code: two repeaters, a room server and two companions.
//!
//! Needs the program that `tests/original/build.sh` makes, and is therefore left out of normal test runs:
//! `MESHCORE_ORIGINAL=<folder>/original cargo test -p hand-meshcore --test interop -- --ignored`
mod air;

use std::cell::RefCell;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::rc::Rc;

use air::*;
use hand_meshcore::model::{Kind, Position, Signal};
use hand_meshcore::*;

/// The program with all original nodes in it.
struct Original {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    time: u64,
    /// For each node: packets it wants to send, and what it reported.
    wishes: Vec<Vec<Vec<u8>>>,
    logs: Vec<Vec<String>>,
    busy: Vec<bool>,
}

impl Drop for Original {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Original {
    fn start() -> Rc<RefCell<Self>> {
        let program = std::env::var("MESHCORE_ORIGINAL").expect("MESHCORE_ORIGINAL names the program");
        let mut child =
            Command::new(program).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("program starts");
        let (input, output) = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()));
        Rc::new(RefCell::new(Self { child, input, output, time: 0, wishes: vec![], logs: vec![], busy: vec![] }))
    }

    fn say(&mut self, line: &str) -> Option<String> {
        writeln!(self.input, "{line}").unwrap();
        self.input.flush().unwrap();
        let mut key = None;
        loop {
            let mut answer = String::new();
            assert!(self.output.read_line(&mut answer).unwrap() > 0, "the original stopped after: {line}");
            let answer = answer.trim_end();
            if answer == "." {
                return key;
            }
            let (what, rest) = answer.split_once(' ').unwrap();
            if what == "key" {
                key = Some(rest.to_string());
                continue;
            }
            let (node, rest) = rest.split_once(' ').unwrap();
            let node: usize = node.parse().unwrap();
            match what {
                "tx" => self.wishes[node].push(unhex(rest)),
                _ => self.logs[node].push(rest.to_string()),
            }
        }
    }
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect()
}

struct Theirs {
    all: Rc<RefCell<Original>>,
    at: usize,
    key: PublicKey,
}

impl Theirs {
    fn new(all: &Rc<RefCell<Original>>, role: &str, name: &str, seed: u8) -> Self {
        let mut o = all.borrow_mut();
        let at = o.logs.len();
        o.logs.push(vec![]);
        o.wishes.push(vec![]);
        o.busy.push(false);
        let key = o.say(&format!("node {role} {seed:064x} {name}")).unwrap();
        let key = PublicKey(unhex(&key).try_into().unwrap());
        // Our own way from a seed to a key gives the same.
        assert_eq!(key, identity(seed).public());
        drop(o);
        Self { all: all.clone(), at, key }
    }
    fn tell(&self, command: &str) {
        self.all.borrow_mut().say(&format!("do {} {command}", self.at));
    }
    fn log(&self) -> Vec<String> {
        self.all.borrow().logs[self.at].clone()
    }
    fn has(&self, what: &str) -> bool {
        self.log().iter().any(|l| l.contains(what))
    }
}

impl Station for Theirs {
    fn step(&mut self, ms: u64, busy: bool) -> Option<Vec<u8>> {
        let mut o = self.all.borrow_mut();
        if o.busy[self.at] != busy {
            o.busy[self.at] = busy;
            o.say(&format!("busy {} {}", self.at, busy as u8));
        }
        if o.time < ms {
            // One call moves all of them.
            o.time = ms;
            o.say(&format!("time {ms}"));
        }
        let wishes = &mut o.wishes[self.at];
        (!wishes.is_empty()).then(|| wishes.remove(0))
    }
    fn hear(&mut self, _: u64, raw: &[u8], signal: Signal) {
        let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        self.all.borrow_mut().say(&format!("rx {} {} {hex}", self.at, signal.snr_quarter_db));
    }
    fn sent(&mut self, _: u64, _: u32) {
        self.all.borrow_mut().say(&format!("sent {}", self.at));
    }
}

/// Ann (ours) - Ridge - Lake - Bob (original); Cleo (ours) next to Bob, Dan (original) and the room next to Ann.
struct World {
    air: Air,
    ann: Mine,
    ridge: Theirs,
    lake: Theirs,
    bob: Theirs,
    cleo: Mine,
    room: Theirs,
    dan: Theirs,
}

impl World {
    fn new() -> Self {
        let o = Original::start();
        let links = [(0, 1), (1, 2), (2, 3), (2, 4), (3, 4), (0, 5), (1, 5), (0, 6), (1, 6), (5, 6)];
        let mut w = Self {
            air: Air::new(7, &links),
            ann: Mine::new("Ann", 11),
            ridge: Theirs::new(&o, "repeater", "Ridge Repeater", 13),
            lake: Theirs::new(&o, "repeater", "Lake", 16),
            bob: Theirs::new(&o, "companion", "Bob", 12),
            cleo: Mine::new("Cleo", 15),
            room: Theirs::new(&o, "room", "Club", 14),
            dan: Theirs::new(&o, "companion", "Dan", 17),
        };
        w.run(1000);
        w
    }

    fn run(&mut self, ms: u64) {
        let Self { air, ann, ridge, lake, bob, cleo, room, dan } = self;
        air.run(&mut [ann, ridge, lake, bob, cleo, room, dan], ms);
    }

    fn now(&self) -> Now {
        now(self.air.ms)
    }

    /// Everybody says hello, one after the other.
    fn hello(&mut self) {
        for i in 0..7 {
            let now = self.now();
            match i {
                0 => self.ann.node.advertise(now, Reach::Everyone, Position::new(47_620_500, -122_349_300)).unwrap(),
                1 => self.ridge.tell("advert"),
                2 => self.lake.tell("advert"),
                3 => self.bob.tell("advert flood 47.5 -122.25"),
                4 => self.cleo.node.advertise(now, Reach::Everyone, None).unwrap(),
                5 => self.room.tell("advert"),
                _ => self.dan.tell("advert flood"),
            }
            self.run(15_000);
        }
    }
}

#[test]
#[ignore = "needs the original, see tests/original/build.sh"]
fn adverts_and_messages_both_ways() {
    let mut w = World::new();
    w.hello();
    for line in
        ["advert Ridge Repeater Repeater 0", "advert Lake Repeater 1", "advert Bob Person 2", "advert Club Room"]
    {
        assert!(w.ann.has(line), "{line}: {:?}", w.ann.log);
    }
    let (ann, cleo) = (w.ann.node.identity().public(), w.cleo.node.identity().public());
    let short = |k: &PublicKey| k.0[..4].iter().map(|b| format!("{b:02x}")).collect::<String>();
    let (ann, cleo) = (short(&ann), short(&cleo));
    assert!(w.bob.has(&format!("advert {ann} 1 2 Ann")) && w.dan.has("Cleo"), "{:?}", w.bob.log());
    let b = w.ann.id("Bob");
    assert_eq!(w.ann.node.contact(b).unwrap().position, Position::new(47_500_000, -122_250_000));

    // To the original: first to everybody, then along the path it answered with.
    let now = w.now();
    let long = "é".repeat(80);
    w.ann.node.send_text(now, b, "Hello Bob — 你好").unwrap();
    w.run(20_000);
    let now = w.now();
    w.ann.node.send_text(now, b, &long).unwrap();
    w.run(20_000);
    assert!(w.bob.has(&format!("text {ann} flood")) && w.bob.has("Hello Bob — 你好"), "{:?}", w.bob.log());
    assert!(w.bob.log().iter().any(|l| l.starts_with(&format!("text {ann} direct")) && l.ends_with(&long)));
    for line in ["relayed 0 [3a]", "delivered 0", "relayed 1 [3a]", "delivered 1"] {
        assert!(w.ann.has(line), "{line}: {:?}", w.ann.log);
    }

    // From the original, which decides by itself whether it knows the path.
    w.bob.tell(&format!("text {ann} 0 0 Along the path"));
    w.run(20_000);
    assert!(w.ann.has(&format!("text {} direct Along the path", b.0)), "{:?}", w.ann.log);
    assert!(w.bob.has(&format!("delivered {ann}")) && !w.bob.has("timeout"), "{:?}", w.bob.log());
    // And when it has forgotten it: found again.
    w.bob.tell(&format!("forget {ann}"));
    w.bob.tell(&format!("text {ann} 0 0 To everybody"));
    w.run(20_000);
    assert!(w.ann.has(&format!("text {} flood To everybody", b.0)));
    assert_eq!(w.bob.log().iter().filter(|l| l.starts_with("delivered")).count(), 2);
    // A text sent again with a high count of tries is acknowledged again, but shown once.
    for attempt in [0, 1, 5] {
        w.bob.tell(&format!("text {ann} {attempt} 1800009999 Again"));
        w.run(20_000);
    }
    assert_eq!(w.ann.log.iter().filter(|l| l.ends_with(" Again")).count(), 1);
    assert_eq!(w.bob.log().iter().filter(|l| l.starts_with("delivered")).count(), 5, "{:?}", w.bob.log());
    // Neighbours without a repeater.
    w.bob.tell(&format!("text {cleo} 0 0 Next to you"));
    w.run(20_000);
    assert!(w.cleo.has("text") && w.bob.has(&format!("delivered {cleo}")), "{:?}", w.cleo.log);
}

#[test]
#[ignore = "needs the original, see tests/original/build.sh"]
fn channels_and_regions() {
    let mut w = World::new();
    // "izOH6cXN6mrJ5e26oRXNcg==" is the public key as the original writes it.
    for t in [&w.bob, &w.dan] {
        t.tell("channel Public izOH6cXN6mrJ5e26oRXNcg==");
        t.tell("channel Long AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA=");
    }
    let long: [u8; 32] = std::array::from_fn(|i| i as u8 + 1);
    let public = w.ann.node.add_channel(Channel::new("Public", &Channel::PUBLIC_KEY)).unwrap();
    let secret = w.ann.node.add_channel(Channel::with_long_key("Long", &long)).unwrap();
    for (channel, text) in [(public, "Hello all: from Ann"), (secret, "And here")] {
        let now = w.now();
        w.ann.node.send_to_channel(now, channel, text).unwrap();
        w.run(20_000);
        assert!(w.bob.has(&format!("Ann: {text}")) && w.dan.has(&format!("Ann: {text}")), "{:?}", w.bob.log());
    }
    w.bob.tell("say 0 Hi: Ann");
    w.run(20_000);
    w.dan.tell("say 1 Hi here");
    w.run(20_000);
    assert!(w.ann.has("channel 0 Bob: Hi: Ann") && w.ann.has("channel 1 Dan: Hi here"), "{:?}", w.ann.log);
    w.bob.tell("data 1 513 00ff10");
    w.run(20_000);
    assert!(w.ann.has("data 1 513 [00, ff, 10]"), "{:?}", w.ann.log);
    let now = w.now();
    w.ann.node.send_channel_data(now, public, 77, &[1, 2, 3]).unwrap();
    w.run(20_000);
    assert!(w.bob.has(" 77 010203"), "{:?}", w.bob.log());

    // Both repeaters learn the region; without it, they are told to pass nothing on.
    for r in [&w.ridge, &w.lake] {
        r.tell("region put #seattle");
        r.tell("region allowf #seattle");
        r.tell("region denyf *");
    }
    let now = w.now();
    w.ann.node.send_to_channel(now, public, "nowhere").unwrap();
    w.run(20_000);
    assert!(w.dan.has("nowhere") && !w.bob.has("nowhere"), "{:?}", w.ridge.log());
    let region = Some(hand_meshcore::uri::region_key("#seattle"));
    w.ann.node.set_config(Config { region, ..*w.ann.node.config() });
    let now = w.now();
    w.ann.node.send_to_channel(now, public, "to the region").unwrap();
    w.run(20_000);
    assert!(w.bob.has("to the region"), "{:?}", w.ridge.log());
    w.bob.tell("scope #seattle");
    w.bob.tell("say 0 back in the region");
    w.run(20_000);
    assert!(w.ann.has("channel 0 Bob: back in the region"), "{:?}", w.ann.log);
}

#[test]
#[ignore = "needs the original, see tests/original/build.sh"]
fn room_server() {
    let mut w = World::new();
    w.hello();
    w.room.tell("set guest.password hello");
    let club = w.ann.id("Club");
    let now = w.now();
    w.ann.node.log_in(now, club, "wrong").unwrap();
    w.run(20_000);
    assert!(w.ann.has("no answer") && !w.ann.has("login"), "{:?}", w.ann.log);
    let now = w.now();
    w.ann.node.log_in(now, club, "hello").unwrap();
    w.run(20_000);
    let club_there = w.cleo.id("Club");
    let now = w.now();
    w.cleo.node.log_in(now, club_there, "hello").unwrap();
    w.run(20_000);
    assert!(w.ann.has("login") && w.cleo.has("login"), "{:?} {:?}", w.ann.log, w.cleo.log);

    let now = w.now();
    let id = w.ann.node.send_text(now, club, "First post").unwrap();
    w.run(60_000);
    assert!(w.ann.has(&format!("delivered {}", id.0)), "{:?}", w.ann.log);
    assert!(w.cleo.has("post 43aa First post"), "{:?}", w.cleo.log);
    let synced = w.cleo.node.contact(club_there).unwrap().synced;
    assert!(synced > UNIX);
    // The room got our acknowledgement: nothing comes twice, not even much later.
    w.run(120_000);
    assert_eq!(w.cleo.count("post"), 1, "{:?}", w.cleo.log);
    let now = w.now();
    w.cleo.node.send_text(now, club_there, "Second post").unwrap();
    w.run(60_000);
    assert!(w.ann.has("post ") && w.ann.log.last().unwrap().ends_with("Second post"), "{:?}", w.ann.log);
}

#[test]
#[ignore = "needs the original, see tests/original/build.sh"]
fn repeater_services() {
    let mut w = World::new();
    w.hello();
    w.lake.tell("password secret");
    let lake = w.ann.id("Lake");
    let now = w.now();
    w.ann.node.log_in(now, lake, "secret").unwrap();
    w.run(20_000);
    assert!(w.ann.has(&format!("login {} true", lake.0)), "{:?}", w.ann.log);
    for request in [Request::Status, Request::Telemetry] {
        let now = w.now();
        w.ann.node.request(now, lake, request).unwrap();
        w.run(20_000);
    }
    // The simulated board has 4012 mV, sent as hundredths of a volt in the measurements.
    assert!(w.ann.has("answer Status 4012 mV"), "{:?}", w.ann.log);
    assert!(w.ann.has("answer Telemetry [01, 74, 01, 91"), "{:?}", w.ann.log);
    let now = w.now();
    w.ann.node.command(now, lake, "get name").unwrap();
    w.run(20_000);
    assert!(w.ann.has("reply > Lake"), "{:?}", w.ann.log);

    // The way to Lake and back goes over Ridge twice.
    let now = w.now();
    w.ann.node.trace(now, lake).unwrap();
    w.run(20_000);
    let trace = w.ann.log.iter().find(|l| l.starts_with("trace")).expect("trace came back");
    // Ann to Ridge, Ridge to Lake, Lake to Ridge, as the table of links has it.
    let links = w.air.links.clone();
    let snr = |a: usize, b: usize| links[a][b].unwrap();
    let ridge = w.ridge.key.0[0];
    let expected = format!(
        "trace [{}, {}, {}] [{ridge:02x}, {:02x}, {ridge:02x}] 1",
        snr(0, 1),
        snr(1, 2),
        snr(2, 1),
        w.lake.key.0[0]
    );
    assert_eq!(*trace, expected);

    let now = w.now();
    w.ann.node.discover(now).unwrap();
    w.run(20_000);
    assert_eq!(w.ann.count("nearby"), 1, "{:?}", w.ann.log);
    assert!(w.ann.has(&format!("nearby {ridge:02x} {}", snr(0, 1))));

    let bob = w.ann.id("Bob");
    let now = w.now();
    w.ann.node.find_path(now, bob).unwrap();
    w.run(20_000);
    let l = w.lake.key.0[0];
    assert!(w.ann.has(&format!("path [[{ridge:02x}], [{l:02x}]] [[{l:02x}], [{ridge:02x}]]")), "{:?}", w.ann.log);
}

/// Repeaters that add more than one byte for themselves: messages, their acknowledgements and traces.
#[test]
#[ignore = "needs the original, see tests/original/build.sh"]
fn longer_hashes() {
    for size in [2, 3] {
        let mut w = World::new();
        for m in [&mut w.ann, &mut w.cleo] {
            m.node.set_config(Config { path_hash_size: size, ..*m.node.config() });
        }
        w.hello();
        let (bob, lake) = (w.ann.id("Bob"), w.ann.id("Lake"));
        for text in ["To everybody", "Along the path"] {
            let now = w.now();
            let id = w.ann.node.send_text(now, bob, text).unwrap();
            w.run(20_000);
            assert!(w.ann.has(&format!("delivered {}", id.0)) && w.bob.has(text), "{size}: {:?}", w.ann.log);
        }
        let size = size as usize;
        let (r, l) = (w.ridge.key.0, w.lake.key.0);
        let path = w.ann.node.contact(bob).unwrap().path.unwrap();
        assert_eq!(path.repeaters().collect::<Vec<_>>(), [&r[..size], &l[..size]]);
        // The way to Lake becomes known with an answer to a login.
        w.lake.tell("password secret");
        let now = w.now();
        w.ann.node.log_in(now, lake, "secret").unwrap();
        w.run(20_000);
        for (to, hashes) in [(bob, [r, l, r]), (lake, [r, l, r])] {
            w.ann.log.clear();
            let now = w.now();
            w.ann.node.trace(now, to).unwrap();
            w.run(20_000);
            // Also with three bytes in the path a trace has two.
            let hashes = hashes.iter().flat_map(|k| &k[..2]).collect::<Vec<_>>();
            let end = format!("{hashes:02x?} 2");
            assert!(w.ann.log.iter().any(|l| l.starts_with("trace") && l.ends_with(&end)), "{end}: {:?}", w.ann.log);
        }
    }
}

/// The original's times pass as new, and a text that comes again after our restart is acknowledged but marked.
#[test]
#[ignore = "needs the original, see tests/original/build.sh"]
fn old_messages() {
    let mut w = World::new();
    w.hello();
    let ann: String = w.ann.node.identity().public().0[..4].iter().map(|b| format!("{b:02x}")).collect();
    for i in 0..3 {
        w.bob.tell(&format!("text {ann} 0 0 Number {i}"));
        w.run(20_000);
    }
    let time = w.now().unix;
    w.bob.tell(&format!("text {ann} 0 {time} Once"));
    w.run(20_000);
    assert_eq!((w.ann.count("text"), w.ann.count("old")), (4, 0), "{:?}", w.ann.log);
    let mut new = Mine::with("Ann", 11, 5);
    while let Some(id) = w.ann.node.take_changed() {
        let record = w.ann.node.contact(id).unwrap().to_bytes();
        new.node.add_contact(Contact::from_bytes(&record).unwrap()).unwrap();
    }
    w.ann = new;
    let before = w.bob.log().iter().filter(|l| l.starts_with("delivered")).count();
    w.bob.tell(&format!("text {ann} 1 {time} Once"));
    w.run(20_000);
    w.bob.tell(&format!("text {ann} 0 0 Twice"));
    w.run(20_000);
    assert!(w.ann.log[0].starts_with("old Old text") && w.ann.log[0].ends_with("Once"), "{:?}", w.ann.log);
    assert!(w.ann.log[1].starts_with("text") && w.ann.log[1].ends_with("Twice"), "{:?}", w.ann.log);
    assert_eq!(w.bob.log().iter().filter(|l| l.starts_with("delivered")).count(), before + 2);
}

/// Many messages between ours and theirs, in the same places, with losses. Neither may do clearly worse.
#[test]
#[ignore = "needs the original, see tests/original/build.sh"]
fn crowded_and_lossy() {
    let mut w = World::new();
    w.hello();
    w.air.loss_permille = 50;
    let short: String = w.ann.node.identity().public().0[..4].iter().map(|b| format!("{b:02x}")).collect();
    let (b, count) = (w.ann.id("Bob"), 60);
    let mut ids = vec![];
    for i in 0..count {
        let now = w.now();
        ids.push(w.ann.node.send_text(now, b, &format!("to Bob {i}")).unwrap());
        w.bob.tell(&format!("text {short} 0 0 to Ann {i}"));
        w.run(30_000);
    }
    w.run(60_000);
    let ours = ids.iter().filter(|id| w.ann.log.contains(&format!("delivered {}", id.0))).count();
    let theirs = w.bob.log().iter().filter(|l| l.starts_with("delivered")).count();
    println!("ours {ours}, theirs without repetition {theirs}, of {count}; {} collisions", w.air.collisions);
    for (i, id) in ids.iter().enumerate() {
        let shown = w.bob.log().iter().filter(|l| l.ends_with(&format!(" to Bob {i}"))).count();
        assert!(shown > 0 || !w.ann.log.contains(&format!("delivered {}", id.0)), "delivered but not shown: {i}");
        assert!(w.ann.log.iter().filter(|l| l.ends_with(&format!(" to Ann {i}"))).count() <= 1, "shown twice: {i}");
    }
    assert!(ours * 100 >= count * 90, "{ours}");
    assert_eq!(w.ann.node.contact(b).unwrap().kind, Kind::Person);
}

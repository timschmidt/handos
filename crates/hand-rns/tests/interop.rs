//! Against the reference program, on localhost.
//!
//! Ignored by default because it needs a Python with the packages `rns` and `lxmf`:
//!
//! ```sh
//! HAND_RNS_PYTHON=/path/to/venv/bin/python cargo test --release -p hand-rns --test interop -- --ignored
//! ```
//!
//! With `HAND_RNS_COSTS=default` they use the full default proof of work.
//! `HAND_RNS_MINUTES` sets the length of the long run, 10 if not given.

use hand_rns::announce::{Contents, Stamp, stamp_search};
use hand_rns::channel::{Channel, MAX_MESSAGE, Piece, STREAM};
use hand_rns::frame::{Decoder, Framing};
use hand_rns::identity::{Group, Identity, Public, Ratchet, Receipt, prove};
use hand_rns::link;
use hand_rns::msgpack::{Reader, Writer};
use hand_rns::node::{Event, INTERFACES, Least, Node};
use hand_rns::packet::{NameHash, PacketBuf, context, name_hash};
use hand_rns::path::{Learned, PathRequest};
use hand_rns::relay::{Port, Rank, Relay, Share};
use hand_rns::request::{Request, Response, path_hash};
use hand_rns::resource::{Incoming, Offer, Outgoing, Progress, Purpose, Space, buffer_len};
use hand_rns::stamp::{LinkSearch, Search, Work};
use hand_rns::{Address, Error, MTU, Random, lxmf, post};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct System(std::fs::File);
impl Random for System {
    fn fill(&mut self, out: &mut [u8]) {
        self.0.read_exact(out).unwrap();
    }
}

fn system() -> System {
    System(std::fs::File::open("/dev/urandom").unwrap())
}

fn hex(b: &[u8]) -> String {
    if b.is_empty() { "-".into() } else { b.iter().map(|b| format!("{b:02x}")).collect() }
}

fn unhex(s: &str) -> Vec<u8> {
    if s == "-" {
        return vec![];
    }
    (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect()
}

fn low_costs() -> bool {
    std::env::var("HAND_RNS_COSTS").as_deref() != Ok("default")
}

fn work(low: u8, default: Work) -> Work {
    if low_costs() { Work::whole(low) } else { default }
}

fn least() -> Least {
    Least { announce: work(8, Work::ANNOUNCE_LEAST), path_request: work(6, Work::PATH_REQUEST) }
}

/// The reference program in its own process.
struct Peer {
    folder: std::path::PathBuf,
    child: Child,
    input: ChildStdin,
    output: Receiver<String>,
    seen: VecDeque<String>,
}

impl Peer {
    fn start(transport: bool, interfaces: &[String]) -> Self {
        Self::start_as(if transport { "Yes" } else { "No" }, interfaces)
    }

    /// "Post" is a propagation node, which takes no commands.
    fn start_as(role: &str, interfaces: &[String]) -> Self {
        let python = std::env::var_os("HAND_RNS_PYTHON").expect(
            "HAND_RNS_PYTHON is not set. This test needs the path of a Python that has the packages rns and lxmf",
        );
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let name = format!("hand-rns-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir(&folder).unwrap();
        let mut child = Command::new(python)
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/peer.py"))
            .arg(&folder)
            .arg(role)
            .arg(if low_costs() { "low" } else { "default" })
            .args(interfaces)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap_or_else(|e| panic!("HAND_RNS_PYTHON does not name a program that starts: {e}"));
        let (tx, output) = channel();
        let out = BufReader::new(child.stdout.take().unwrap());
        std::thread::spawn(move || out.lines().map_while(Result::ok).try_for_each(|l| tx.send(l)));
        Self { folder, input: child.stdin.take().unwrap(), child, output, seen: VecDeque::new() }
    }

    fn tell(&mut self, line: &str) {
        writeln!(self.input, "{line}").unwrap();
    }

    /// The words after `word`, if such a line has come.
    fn take(&mut self, word: &str) -> Option<Vec<String>> {
        loop {
            match self.output.try_recv() {
                Ok(l) => {
                    assert!(!l.starts_with("error") && !l.starts_with("unknown"), "{l}");
                    self.seen.push_back(l);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) if self.seen.is_empty() => {
                    panic!("the reference program ended. Does HAND_RNS_PYTHON have the packages rns and lxmf?")
                }
                Err(_) => break,
            }
        }
        let i = self.seen.iter().position(|l| l.split(' ').next() == Some(word))?;
        Some(self.seen.remove(i)?.split(' ').skip(1).map(String::from).collect())
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        // With the helpers it started to search for a stamp: they would go on without it.
        let group = format!("-{}", self.child.id());
        let _ = Command::new("kill").args(["-KILL", "--", &group]).status();
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// A port for the reference program, which takes it only seconds later. The
/// system hands out those from 32768 up to whoever asks, also to other tests
/// in the meantime, and with a port that is taken the program ends without a
/// word. So these are lower, and no two in one run are the same.
fn free_port() -> u16 {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    loop {
        let n = std::process::id() * 64 + NEXT.fetch_add(1, Ordering::Relaxed);
        let port = 12_000 + (n % 20_000) as u16;
        if UdpSocket::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

enum Wire {
    Udp(UdpSocket, u16),
    Stream(TcpStream, Framing, Box<Decoder>, VecDeque<Vec<u8>>),
}

impl Wire {
    fn udp() -> (Self, String) {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        s.set_nonblocking(true).unwrap();
        let theirs = free_port();
        let argument = format!("udp:{theirs}:{}", s.local_addr().unwrap().port());
        (Self::Udp(s, theirs), argument)
    }

    fn tcp(l: &TcpListener, f: Framing) -> Self {
        let s = l.accept().unwrap().0;
        s.set_nonblocking(true).unwrap();
        s.set_nodelay(true).unwrap();
        Self::Stream(s, f, Box::new(Decoder::new(f)), VecDeque::new())
    }

    fn send(&mut self, p: &[u8]) {
        match self {
            Self::Udp(s, port) => _ = s.send_to(p, ("127.0.0.1", *port)).unwrap(),
            Self::Stream(s, f, ..) => s.write_all(&f.encode(p).collect::<Vec<_>>()).unwrap(),
        }
    }

    fn receive(&mut self) -> Option<Vec<u8>> {
        let mut b = [0; 4096];
        match self {
            Self::Udp(s, _) => s.recv(&mut b).ok().map(|n| b[..n].to_vec()),
            Self::Stream(s, _, d, q) => {
                if let Ok(n) = s.read(&mut b) {
                    b[..n].iter().for_each(|&b| q.extend(d.push(b).map(<[u8]>::to_vec)));
                }
                q.pop_front()
            }
        }
    }
}

/// Something that happened, with owned data.
#[derive(Debug, PartialEq)]
enum Got {
    Heard(Address, Vec<u8>, Learned, u8),
    Data(Vec<u8>),
    Proved,
    Opened,
    Closed,
    Identified(Address),
    LinkData(Vec<u8>),
    Request(Address, Address, Vec<u8>),
    Response(Vec<u8>),
    Resource(Vec<u8>),
    ResourceSent,
    /// They gave up sending us a resource.
    Cancelled,
    /// They do not want ours.
    Refused,
    Message(u16, Vec<u8>),
}

struct Mine {
    node: Node<8, 2, 2, 32>,
    rng: System,
    wire: Wire,
    start: Instant,
    name: NameHash,
    stamp: Option<Stamp>,
    app_data: Vec<u8>,
    receipt: Option<Receipt>,
    link: usize,
    link_receipt: Option<[u8; 32]>,
    channel: Channel<4, 4>,
    outgoing: Option<Outgoing<'static>>,
    /// Whether the receiver has asked for parts, and when that was.
    asked_for: (bool, Instant),
    incoming: Option<Box<Incoming<'static, 2_400>>>,
    /// Segments of a long resource so far.
    segments: Vec<u8>,
    last_ask: Instant,
    got: VecDeque<Got>,
    /// Loses one packet in this many, both ways, on links only.
    loss: Option<u8>,
    /// Kinds of context received, to show which paths were taken.
    contexts: Vec<u8>,
    /// Turns down whatever is offered.
    refuse: bool,
    group: Option<Group>,
    /// Every packet is this long under way, each way.
    delay: Duration,
    under_way: VecDeque<(Instant, bool, Vec<u8>)>,
}

impl Mine {
    fn new(wire: Wire, name: &str) -> Self {
        let mut rng = system();
        let mut node = Node::new(Identity::generate(&mut rng));
        node.least = [least(); INTERFACES];
        let name = name_hash(name);
        let cost = work(5, Work::LINK);
        node.serve(name, Some(cost)).unwrap();
        let bytes = stamp_search(node.identity(), &name, work(9, Work::ANNOUNCE), &mut rng).run();
        Self {
            node,
            rng,
            wire,
            start: Instant::now(),
            name,
            stamp: Some(Stamp { bytes, link_cost: cost }),
            app_data: b"mine".to_vec(),
            receipt: None,
            link: 0,
            link_receipt: None,
            channel: Channel::new(),
            outgoing: None,
            asked_for: (false, Instant::now()),
            incoming: None,
            segments: vec![],
            last_ask: Instant::now(),
            got: VecDeque::new(),
            loss: None,
            contexts: vec![],
            refuse: false,
            group: None,
            delay: Duration::ZERO,
            under_way: VecDeque::new(),
        }
    }

    /// For messages of failed tests.
    fn state(&self) -> String {
        let last = &self.contexts[self.contexts.len().saturating_sub(20)..];
        let kinds: Vec<_> = self.got.iter().map(|g| format!("{g:.40?}")).collect();
        format!("got {kinds:?}, incoming {:?}, last {last:02x?}", self.incoming.as_ref().map(|i| i.progress()))
    }

    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    fn address(&self) -> Address {
        self.node.local(0).unwrap().address
    }

    fn lost(&mut self) -> bool {
        self.loss.is_some_and(|n| self.rng.bytes::<1>()[0] % n == 0)
    }

    fn send(&mut self, p: &PacketBuf) {
        let link = p.packet().header.to == hand_rns::packet::To::Link;
        if link && self.lost() {
            return;
        }
        if self.delay.is_zero() {
            return self.wire.send(p.as_bytes());
        }
        self.under_way.push_back((Instant::now() + self.delay, true, p.as_bytes().to_vec()));
    }

    fn announce(&mut self, response: bool) {
        let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let ratchet = self.node.ratchets[0].as_ref().map(Ratchet::public);
        let c = Contents { name: self.name, ratchet, app_data: &self.app_data, stamp: self.stamp };
        let p = c.build(self.node.identity(), time, response, &mut self.rng).unwrap();
        self.send(&p);
    }

    fn ask_path(&mut self, wanted: Address) {
        let tag = self.rng.bytes();
        let cost = work(7, Work::PATH_REQUEST);
        let stamp = PathRequest::stamp_search(&wanted, &tag, cost, &mut self.rng).run();
        let p = PathRequest { wanted, from: self.rng.bytes(), tag, stamp }.build().unwrap();
        self.send(&p);
    }

    fn send_to(&mut self, to: &Address, data: &[u8]) {
        let (p, r) = self.node.send_to(to, &[data], &mut self.rng).unwrap();
        self.receipt = Some(r);
        self.send(&p);
    }

    fn open(&mut self, to: &Address) {
        let cost = self.node.paths.get(to).unwrap().link_cost;
        let keys = LinkSearch::new(to, cost, &mut self.rng).run();
        let now = self.now();
        let (i, p) = self.node.open_link(to, keys, now).unwrap();
        self.link = i;
        self.fresh();
        self.send(&p);
    }

    fn fresh(&mut self) {
        self.channel = Channel::new();
        (self.outgoing, self.incoming) = (None, None);
    }

    fn on_link(&mut self, context: u8, data: &[u8]) -> PacketBuf {
        let p = self.node.link(self.link).unwrap().seal(context, &[data], &mut self.rng).unwrap();
        self.send(&p);
        p
    }

    fn request(&mut self, path: &str, data: &[u8]) {
        let mut b = [0; 431];
        let r = Request { time: 1.0, path: path_hash(path), data };
        let n = r.write(&mut b).unwrap();
        self.on_link(context::REQUEST, &b[..n]);
    }

    fn offer(&mut self, data: &[u8], purpose: Purpose) {
        let buf = vec![0; buffer_len(data.len())].leak();
        let l = self.node.link(self.link).unwrap();
        let o = Outgoing::new(l, &[data], purpose, buf, &mut self.rng).unwrap();
        let p = o.offer(l, &mut self.rng).unwrap();
        self.outgoing = Some(o);
        self.asked_for = (false, Instant::now());
        self.send(&p);
    }

    fn say(&mut self, data: &[u8], kind: u16) {
        let now = self.now();
        let l = self.node.link(self.link).unwrap();
        let p = self.channel.send(l, kind, &[data], now, &mut self.rng).unwrap();
        self.send(&p);
    }

    /// Deals with whatever has arrived and is due.
    fn turn(&mut self) {
        while let Some(raw) = self.wire.receive() {
            if raw[0] & 0x0c == 0x0c && self.lost() {
                continue;
            }
            if self.delay.is_zero() {
                self.take(&raw);
            } else {
                self.under_way.push_back((Instant::now() + self.delay, false, raw));
            }
        }
        while let Some((_, out, raw)) = self.under_way.pop_front_if(|w| w.0 <= Instant::now()) {
            if out { self.wire.send(&raw) } else { self.take(&raw) }
        }
        let now = self.now();
        while let Some((i, due, p)) = self.node.due(now) {
            p.iter().for_each(|p| self.send(p));
            assert!(
                i != self.link || due != link::Due::Dead,
                "dead, last {:02x?}",
                &self.contexts[self.contexts.len() - 20..]
            );
        }
        if let Some(l) = self.node.link(self.link).filter(|l| l.state() == link::State::Open) {
            if let Some(p) = self.channel.repeat(l, now).unwrap().copied() {
                self.send(&p);
            }
            if self.last_ask.elapsed() > Duration::from_millis(700) {
                self.last_ask = Instant::now();
                self.ask_parts();
            }
            if self.outgoing.is_some() && self.asked_for.1.elapsed() > Duration::from_secs(2) {
                self.asked_for.1 = Instant::now();
                let (o, l) = (self.outgoing.as_ref().unwrap(), self.node.link(self.link).unwrap());
                let p = if self.asked_for.0 { o.ask_proof(l) } else { o.offer(l, &mut self.rng) };
                self.send(&p.unwrap());
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }

    fn ask_parts(&mut self) {
        let l = self.node.link(self.link).unwrap();
        if let Some(i) = &mut self.incoming {
            let p = i.request(l, &mut self.rng).unwrap();
            self.last_ask = Instant::now();
            self.send(&p);
        }
    }

    fn take(&mut self, raw: &[u8]) {
        let (mut out, now) = ([0; MTU], self.now());
        let (event, reply) = match self.node.receive(raw, 0, now, &mut self.rng, &mut out) {
            Ok(r) => r,
            // Such as path requests for others with a stamp made for another cost.
            Err(e) => return eprintln!("refused: {e:?} {}", hex(raw)),
        };
        match event {
            Event::Nothing => {}
            Event::Shared(p) => {
                let mut out = [0; MTU];
                if let Some(d) = self.group.as_ref().and_then(|g| g.open(&p, &mut out).ok()) {
                    self.got.push_back(Got::Data(d.to_vec()));
                }
            }
            Event::Heard(a, l) => self.got.push_back(Got::Heard(a.address, a.app_data.to_vec(), l, a.hops)),
            Event::Wanted(_) => self.announce(true),
            Event::Data { data, hash, .. } => {
                self.got.push_back(Got::Data(data.to_vec()));
                let p = prove(self.node.identity(), &hash).unwrap();
                self.send(&p);
            }
            Event::Proof(p) => {
                if self.receipt.is_some_and(|r| r.confirmed_by(&p)) {
                    self.got.push_back(Got::Proved);
                }
            }
            Event::Asked { link } => {
                self.link = link;
                self.fresh();
            }
            Event::Link { link, event, packet } => {
                // LXMF opens a link of its own for its answers; only the newest one matters here.
                if link != self.link {
                    if let Some(p) = reply {
                        self.send(&p);
                    }
                    return;
                }
                let l = self.node.link(link).unwrap();
                self.contexts.push(packet.header.context);
                match event {
                    link::Event::Opened => self.got.push_back(Got::Opened),
                    link::Event::Closed => self.got.push_back(Got::Closed),
                    link::Event::Identified => {
                        let who = l.peer().unwrap().hash();
                        self.got.push_back(Got::Identified(who));
                    }
                    link::Event::Proof(h) => {
                        self.channel.proven(&h);
                        if self.link_receipt == Some(h) {
                            self.got.push_back(Got::Proved);
                        }
                    }
                    link::Event::ResourceProof(p) => {
                        if self.outgoing.as_ref().is_some_and(|o| o.proven(p)) {
                            self.outgoing = None;
                            self.got.push_back(Got::ResourceSent);
                        }
                    }
                    link::Event::Part(data) => {
                        let progress = self.incoming.as_mut().map(|i| i.part(data));
                        self.progress(progress);
                    }
                    link::Event::Content { context, data } => {
                        let p = l.prove(&packet).unwrap();
                        let id = packet.short_hash();
                        self.content(context, data, &p, id);
                    }
                    link::Event::ProofLost => self.contexts.push(context::REPEAT),
                    link::Event::Alive | link::Event::Nothing => {}
                }
            }
        }
        if let Some(p) = reply {
            self.send(&p);
        }
    }

    fn content(&mut self, context: u8, data: &[u8], proof: &PacketBuf, id: Address) {
        match context {
            context::NONE => {
                self.got.push_back(Got::LinkData(data.to_vec()));
                self.send(proof);
            }
            context::REQUEST => {
                let r = Request::parse(data).unwrap();
                self.got.push_back(Got::Request(id, r.path, r.data.to_vec()));
            }
            context::RESPONSE => self.got.push_back(Got::Response(Response::parse(data).unwrap().data.to_vec())),
            context::CHANNEL => {
                let Ok(m) = self.channel.receive(data) else { return };
                self.got.extend(m.map(|m| Got::Message(m.kind, m.data.to_vec())));
                self.send(proof);
                let mut b = [0; MAX_MESSAGE];
                while let Some(m) = self.channel.next_early(&mut b) {
                    self.got.push_back(Got::Message(m.kind, m.data.to_vec()));
                }
            }
            context::RESOURCE_OFFER => {
                let o = Offer::parse(data).unwrap();
                if self.incoming.as_ref().is_some_and(|i| *i.hash() == o.hash) {
                    return;
                }
                let buf = vec![0; o.transfer as usize].leak();
                let l = self.node.link(self.link).unwrap();
                if self.refuse {
                    let p = o.refuse(l, &mut self.rng).unwrap();
                    return self.send(&p);
                }
                self.incoming = Some(Box::new(Incoming::accept(&o, l, buf).unwrap()));
                self.ask_parts();
            }
            context::RESOURCE_MAP => {
                let progress = self.incoming.as_mut().map(|i| i.more_map(data).unwrap());
                self.progress(progress);
            }
            context::RESOURCE_REQUEST => {
                let Some(o) = &mut self.outgoing else { return };
                let l = self.node.link(self.link).unwrap();
                let mut wanted = match o.wanted(data) {
                    // Asked again for the segment before, whose parts had arrived meanwhile.
                    Err(Error::Unexpected) => return,
                    w => w.unwrap(),
                };
                self.asked_for = (true, Instant::now());
                let mut packets = vec![];
                while let Some(p) = o.answer(l, &mut wanted, &mut self.rng).unwrap() {
                    packets.push(p);
                }
                packets.iter().for_each(|p| self.send(p));
            }
            context::RESOURCE_CANCEL => {
                self.incoming = None;
                self.got.push_back(Got::Cancelled);
            }
            context::RESOURCE_REFUSE => {
                // Also comes as the answer when we cancel.
                if self.outgoing.take_if(|o| o.hash() == data).is_some() {
                    self.got.push_back(Got::Refused);
                }
            }
            _ => panic!("context {context:02x}"),
        }
    }

    fn progress(&mut self, p: Option<Progress>) {
        match p {
            Some(Progress::Ask) => self.ask_parts(),
            Some(Progress::Complete) => {
                let i = self.incoming.take().unwrap();
                let (purpose, segment) = (i.purpose, i.segment);
                let (mut work, mut out) = (vec![0; 1_100_000], vec![0; 1_100_000]);
                let l = self.node.link(self.link).unwrap();
                let (data, proof) = i.finish(l, Space { work: &mut work, out: &mut out }).unwrap();
                self.segments.extend_from_slice(data);
                if segment.number < segment.count {
                    return self.send(&proof);
                }
                let data = &std::mem::take(&mut self.segments)[..];
                self.got.push_back(match purpose {
                    Purpose::Data => Got::Resource(data.to_vec()),
                    Purpose::Request(id) => {
                        let r = Request::parse(data).unwrap();
                        assert_eq!(id, hand_rns::request::id_of_large(data));
                        Got::Request(id, r.path, r.data.to_vec())
                    }
                    Purpose::Response(id) => {
                        let r = Response::parse(data).unwrap();
                        assert_eq!(id, r.id);
                        Got::Response(r.data.to_vec())
                    }
                });
                self.send(&proof);
            }
            _ => {}
        }
    }
}

/// The default work can take the reference minutes.
fn patience() -> Duration {
    Duration::from_secs(if low_costs() { 50 } else { 900 })
}

/// Runs until the reference has said `word`.
#[track_caller]
fn hear(p: &mut Peer, m: &mut [&mut Mine], word: &str) -> Vec<String> {
    let t = Instant::now();
    loop {
        if let Some(w) = p.take(word) {
            return w;
        }
        m.iter_mut().for_each(|m| m.turn());
        assert!(
            t.elapsed() < patience(),
            "no {word}; heard {:?}, {:?}",
            p.seen,
            m.iter().map(|m| m.state()).collect::<Vec<_>>()
        );
    }
}

/// Runs until something of the wanted kind has happened on our side.
#[track_caller]
fn wait<T>(m: &mut [&mut Mine], which: usize, mut want: impl FnMut(&Got) -> Option<T>) -> T {
    let t = Instant::now();
    loop {
        if let Some((i, v)) = m[which].got.iter().enumerate().find_map(|(i, g)| Some((i, want(g)?))) {
            m[which].got.remove(i);
            return v;
        }
        m.iter_mut().for_each(|m| m.turn());
        assert!(t.elapsed() < patience(), "not happened; {}", m[which].state());
    }
}

/// Waits for an event of one node and takes something out of it.
macro_rules! wait {
    ($m:expr, $p:pat $(if $c:expr)? => $v:expr) => {
        wait(&mut [&mut $m], 0, |g| match g {
            $p $(if $c)? => Some($v),
            _ => None,
        })
    };
    ($m:expr, $p:pat $(if $c:expr)?) => {
        wait!($m, $p $(if $c)? => ())
    };
}

/// One of ours and the reference over UDP, which know of each other.
fn pair(options: &str) -> (Peer, Mine, Address) {
    let (wire, argument) = Wire::udp();
    let mut p = Peer::start(false, &[argument]);
    let mut m = Mine::new(wire, "handtest.mine");
    hear(&mut p, &mut [&mut m], "ready");
    p.tell(&format!("dest handtest.reference {options}"));
    let theirs: Address = unhex(&hear(&mut p, &mut [&mut m], "dest")[0]).try_into().unwrap();
    m.announce(false);
    // The stamp of the full default work takes the reference a while.
    p.tell(&format!("announce {} {}", hex(&theirs), hex(b"app data")));
    let (data, hops) = wait!(m, Got::Heard(a, d, Learned::New, h) if *a == theirs => (d.clone(), *h));
    assert_eq!((&data[..], hops), (&b"app data"[..], 1));
    let ours = hex(&m.address());
    known(&mut p, &mut m, &ours);
    (p, m, theirs)
}

/// What the reference knows about a destination, once it has looked at the announce.
fn known(p: &mut Peer, m: &mut Mine, address: &str) -> Vec<String> {
    let t = Instant::now();
    loop {
        p.tell(&format!("known {address}"));
        let known = hear(p, &mut [m], "known");
        if known[0] != "128" {
            return known;
        }
        assert!(t.elapsed() < patience(), "announce not accepted");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn noise(n: usize) -> Vec<u8> {
    let mut b = vec![0; n];
    system().fill(&mut b);
    b
}

fn bin(data: &[u8]) -> Vec<u8> {
    let mut b = vec![0; data.len() + 8];
    let n = Writer::new(&mut b).bin(data).finish().unwrap();
    b.truncate(n);
    b
}

#[test]
#[ignore = "needs a Python with rns and lxmf, given in HAND_RNS_PYTHON"]
fn announces_and_paths() {
    let (mut p, mut m, theirs) = pair("-");
    let ours = hex(&m.address());
    let known = known(&mut p, &mut m, &ours);
    assert_eq!(known[..2], ["1".to_string(), hex(b"mine")]);
    assert!(known[2].parse::<f64>().unwrap() >= if low_costs() { 9.0 } else { 25.0 });

    // The reference asks for a path to a destination it has not heard of.
    m.node = Node::new(Identity::generate(&mut m.rng));
    m.node.least = [least(); INTERFACES];
    m.node.serve(m.name, None).unwrap();
    let bytes = stamp_search(m.node.identity(), &m.name, work(9, Work::ANNOUNCE), &mut m.rng).run();
    m.stamp = Some(Stamp { bytes, link_cost: Work::NONE });
    p.tell(&format!("path {}", hex(&m.address())));
    assert_eq!(hear(&mut p, &mut [&mut m], "path"), ["True"]);

    // And we ask for one: the new node knows nothing.
    m.ask_path(theirs);
    wait!(m, Got::Heard(a, _, Learned::New, 1) if *a == theirs);
}

#[test]
#[ignore = "needs a Python with rns and lxmf, given in HAND_RNS_PYTHON"]
fn single_packets() {
    for options in ["-", "r"] {
        let (mut p, mut m, theirs) = pair(options);
        assert_eq!(m.node.paths.get(&theirs).unwrap().ratchet.is_some(), options == "r");
        for n in [0, 1, 15, 16, 383] {
            let data = noise(n);
            m.send_to(&theirs, &data);
            assert_eq!(hear(&mut p, &mut [&mut m], "data"), [hex(&data)]);
            wait!(m, Got::Proved);
        }
        if options == "r" {
            // An older ratchet still works after a new one.
            let (a, b) = (Ratchet::generate(&mut m.rng), Ratchet::generate(&mut m.rng));
            m.node.ratchets[0] = Some(a.clone());
            // Announces of the same second are not news.
            std::thread::sleep(Duration::from_millis(1100));
            m.announce(false);
            std::thread::sleep(Duration::from_millis(300));
            m.node.ratchets[0] = Some(b);
            m.node.ratchets[1] = Some(a);
        }
        for n in [1, 200, 383] {
            let data = noise(n);
            p.tell(&format!("send {} handtest.mine {}", hex(&m.address()), hex(&data)));
            wait!(m, Got::Data(d) if *d == data);
            assert_eq!(hear(&mut p, &mut [&mut m], "proof"), ["True"]);
        }
    }
}

/// Everything that can be done on an open link, whoever opened it.
fn use_link(p: &mut Peer, m: &mut Mine) {
    for n in [1, 431] {
        let data = noise(n);
        let sent = m.on_link(context::NONE, &data);
        m.link_receipt = Some(sent.hash());
        assert_eq!(hear(p, &mut [m], "ldata"), [hex(&data)]);
        // The side that opened a link confirms plain data only if its application says so.
        if m.node.link(m.link).unwrap().asked() {
            wait!(*m, Got::Proved);
        }
        // The reference waits only a fraction of a second for proof on so quick a
        // link. On a busy PC that can be too short, so it gets three chances.
        let proved = (0..3).any(|_| {
            p.tell(&format!("ldata {}", hex(&data)));
            wait!(*m, Got::LinkData(d) if *d == data);
            hear(p, &mut [m], "proof") == ["True"]
        });
        assert!(proved);
    }
    for n in [30, 463, 5_000, 60_000] {
        let data = noise(n);
        m.offer(&data, Purpose::Data);
        assert!(hear(p, &mut [m], "resource") == [hex(&data)]);
        wait!(*m, Got::ResourceSent);
        p.tell(&format!("resource {}", hex(&data)));
        wait!(*m, Got::Resource(d) if *d == data);
        assert_eq!(hear(p, &mut [m], "sent"), ["True"]);
    }
    // Compressed by the reference: long runs, and text.
    let text: Vec<u8> = (0..3000).flat_map(|i| format!("line {i} of some text\n").into_bytes()).collect();
    for data in [vec![7; 20_000], text] {
        p.tell(&format!("resource {}", hex(&data)));
        wait!(*m, Got::Resource(d) if *d == data);
        assert_eq!(hear(p, &mut [m], "sent"), ["True"]);
    }
    for i in 0..10u8 {
        let data = noise(1 + 47 * usize::from(i));
        p.tell(&format!("chan {}", hex(&data)));
        wait!(*m, Got::Message(0x0101, d) if *d == data);
        m.say(&data, 0x0101);
        assert_eq!(hear(p, &mut [m], "chan"), [hex(&data)]);
    }
    p.tell(&format!("stream {}", hex(b"to you")));
    let piece = wait!(*m, Got::Message(STREAM, d) => d.clone());
    let piece = Piece::parse(&piece).unwrap();
    assert_eq!((piece.stream, piece.end, piece.data), (2, false, &b"to you"[..]));
    m.say(&[&Piece { stream: 1, end: false, compressed: false, data: &[] }.head()[..], b"to me"].concat(), STREAM);
    assert_eq!(hear(p, &mut [m], "stream"), [hex(b"to me")]);
}

#[test]
#[ignore = "needs a Python with rns and lxmf, given in HAND_RNS_PYTHON"]
fn link_we_open() {
    let (mut p, mut m, theirs) = pair("-");
    m.open(&theirs);
    wait!(m, Got::Opened);
    hear(&mut p, &mut [&mut m], "up");
    use_link(&mut p, &mut m);

    m.request("/who", &[]);
    m.request("/echo", &bin(b"hello"));
    assert_eq!(wait!(m, Got::Response(d) => d.clone()), bin(b"hello"));
    let identity = m.node.identity().clone();
    let id = m.node.link(m.link).unwrap().identify(&identity, &mut m.rng).unwrap();
    m.send(&id);
    assert_eq!(hear(&mut p, &mut [&mut m], "identified"), [hex(&identity.hash())]);
    m.request("/who", &[]);
    assert_eq!(wait!(m, Got::Response(d) => d.clone()), bin(&identity.hash()));
    // Answers as resources, one of them compressed.
    m.request("/zeros", &[0xcd, 0x10, 0x00]);
    assert_eq!(wait!(m, Got::Response(d) => d.clone()), bin(&[0; 4096]));
    m.request("/random", &[0xcd, 0x10, 0x00]);
    assert_eq!(wait!(m, Got::Response(d) => d.len()), 4099);
    // A large question.
    let (mut b, data) = (vec![0; 3000], bin(&noise(2000)));
    let n = Request { time: 2.0, path: path_hash("/echo"), data: &data }.write(&mut b).unwrap();
    m.offer(&b[..n], Purpose::Request(hand_rns::request::id_of_large(&b[..n])));
    assert_eq!(wait!(m, Got::Response(d) => d.clone()), data);

    // Quiet for longer than the reference tolerates without signs of life.
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(22) {
        m.turn();
    }
    assert!(m.contexts.contains(&context::KEEP_ALIVE));
    let data = m.on_link(context::NONE, b"still here");
    m.link_receipt = Some(data.hash());
    wait!(m, Got::Proved);

    let bye = m.node.link(m.link).unwrap().close(&mut m.rng).unwrap();
    m.send(&bye);
    hear(&mut p, &mut [&mut m], "closed");
}

#[test]
#[ignore = "needs a Python with rns and lxmf, given in HAND_RNS_PYTHON"]
fn link_they_open() {
    let (mut p, mut m, _) = pair("-");
    p.tell(&format!("link {} handtest.mine", hex(&m.address())));
    wait!(m, Got::Opened);
    hear(&mut p, &mut [&mut m], "up");
    use_link(&mut p, &mut m);

    p.tell("identify");
    let who = hear(&mut p, &mut [&mut m], "identity");
    assert_eq!([wait!(m, Got::Identified(a) => hex(a))][..], who[..]);

    p.tell(&format!("request /test {}", hex(b"question")));
    let (id, path, data) = wait!(m, Got::Request(i, p, d) => (*i, *p, d.clone()));
    assert_eq!((path, data), (path_hash("/test"), bin(b"question")));
    let mut b = vec![0; 5000];
    let n = Response { id, data: &bin(b"answer") }.write(&mut b).unwrap();
    m.on_link(context::RESPONSE, &b[..n]);
    assert_eq!(hear(&mut p, &mut [&mut m], "response"), [hex(b"answer")]);

    // Question and answer both too large for a packet.
    let question = noise(1500);
    p.tell(&format!("request /test {}", hex(&question)));
    let (id, data) = wait!(m, Got::Request(i, _, d) => (*i, d.clone()));
    assert_eq!(data, bin(&question));
    let answer = noise(4000);
    let n = Response { id, data: &bin(&answer) }.write(&mut b).unwrap();
    m.offer(&b[..n], Purpose::Response(id));
    assert_eq!(hear(&mut p, &mut [&mut m], "response"), [hex(&answer)]);

    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(22) {
        m.turn();
    }
    assert!(m.contexts.contains(&context::KEEP_ALIVE));
    p.tell("close");
    wait!(m, Got::Closed);
}

/// Every tenth packet is lost, in both directions.
#[test]
#[ignore = "needs a Python with rns and lxmf, given in HAND_RNS_PYTHON"]
fn losses() {
    let (mut p, mut m, theirs) = pair("-");
    m.open(&theirs);
    wait!(m, Got::Opened);
    hear(&mut p, &mut [&mut m], "up");
    m.loss = Some(10);
    for n in [50_000, 3_000, 3_000, 3_000, 3_000, 3_000] {
        let data = noise(n);
        // The reference gives up after a few losses in a row, and says so. Then one starts again.
        let mut starts = 0;
        loop {
            starts += 1;
            p.tell(&format!("resource {}", hex(&data)));
            if hear(&mut p, &mut [&mut m], "sent") == ["True"] {
                break;
            }
            assert!(starts < 4);
            m.incoming = None;
        }
        // It arrived whole, perhaps also in a try whose proof got lost.
        wait!(m, Got::Resource(d) if *d == data);
        m.got.clear();
        let data = noise(3_000);
        m.offer(&data, Purpose::Data);
        assert!(hear(&mut p, &mut [&mut m], "resource") == [hex(&data)]);
        wait!(m, Got::ResourceSent);
    }
    let words: Vec<_> = (0..12).map(|_| noise(20)).collect();
    p.tell(&format!("chan {}", words.iter().map(|w| hex(w)).collect::<Vec<_>>().join(" ")));
    for w in &words {
        assert_eq!(wait!(m, Got::Message(_, d) => d.clone()), *w);
    }
    for w in &words {
        while !m.channel.ready() {
            m.turn();
        }
        m.say(w, 0x0101);
    }
    for w in &words {
        assert_eq!(hear(&mut p, &mut [&mut m], "chan"), [hex(w)]);
    }
}

/// Sends an LXMF message on the open link, as packet or resource.
fn deliver(m: &mut Mine, draft: &lxmf::Draft, cost: Work, opportunistic: bool) -> lxmf::Id {
    let mut b = vec![0; draft.content.len() + 400];
    let identity = m.node.identity().clone();
    let (mut n, id) = draft.write(&identity, &mut b).unwrap();
    if cost > Work::NONE {
        n = lxmf::add_stamp(&mut b, n, &lxmf::stamp_search(&id, cost, &mut m.rng).run()).unwrap();
    }
    if opportunistic {
        m.send_to(&draft.to, &b[16..n]);
        wait!(*m, Got::Proved);
    } else if n <= link::MAX_DATA {
        let p = m.on_link(context::NONE, &b[..n]);
        m.link_receipt = Some(p.hash());
        wait!(*m, Got::Proved);
    } else {
        m.offer(&b[..n], Purpose::Data);
        wait!(*m, Got::ResourceSent);
    }
    id
}

#[test]
#[ignore = "needs a Python with rns and lxmf, given in HAND_RNS_PYTHON"]
fn messages() {
    for cost in [0, 7] {
        let (wire, argument) = Wire::udp();
        let mut p = Peer::start(false, &[argument]);
        let mut m = Mine::new(wire, "lxmf.delivery");
        let ours = m.address();
        assert_eq!(ours, lxmf::delivery_address(m.node.identity().public()));
        let mut b = [0; 64];
        let n = lxmf::Profile { name: b"Hand", cost: Work::whole(cost) }.write(&mut b).unwrap();
        m.app_data = b[..n].to_vec();
        hear(&mut p, &mut [&mut m], "ready");
        p.tell(&format!("lxmf {cost}"));
        let theirs: Address = unhex(&hear(&mut p, &mut [&mut m], "dest")[0]).try_into().unwrap();
        p.tell("lxannounce");
        let data = wait!(m, Got::Heard(a, d, _, _) if *a == theirs => d.clone());
        let profile = lxmf::Profile::parse(&data);
        assert_eq!(profile, lxmf::Profile { name: b"Reference", cost: Work::whole(cost) });
        let public = m.node.paths.get(&theirs).unwrap().public;
        m.announce(false);
        known(&mut p, &mut m, &hex(&ours));
        // Its message layer learns of the announce, and of the work we ask for, a moment later.
        std::thread::sleep(Duration::from_millis(500));

        // From us: one packet, over a link, and a long one.
        let long = noise(3000);
        m.open(&theirs);
        wait!(m, Got::Opened);
        for (content, opportunistic) in [(&b"short"[..], true), (b"direct", false), (&long, false)] {
            let d = lxmf::Draft { to: theirs, time: 1.8e9, title: b"Title", content, fields: &[] };
            let id = deliver(&mut m, &d, profile.cost, opportunistic);
            let heard = hear(&mut p, &mut [&mut m], "message");
            assert_eq!(heard, [hex(&ours), hex(b"Title"), hex(content), "True".into(), hex(&id)]);
        }

        // To us.
        let check = |raw: &lxmf::Message, content: &[u8]| {
            let mut scratch = vec![0; content.len() + 500];
            raw.check(&public, &mut scratch).unwrap();
            assert_eq!((raw.title, raw.content, raw.from), (&b"T"[..], content, theirs));
            assert!(raw.work >= Work::whole(cost), "{:?} for {cost}, {}", raw.work, hex(raw.content));
            hex(&raw.id)
        };
        p.tell(&format!("lxsend {} OPPORTUNISTIC {} {}", hex(&ours), hex(b"T"), hex(b"one packet")));
        let raw = wait!(m, Got::Data(d) => d.clone());
        let id = check(&lxmf::Message::parse_opportunistic(ours, &raw).unwrap(), b"one packet");
        assert_eq!(hear(&mut p, &mut [&mut m], "delivered"), [id]);
        p.tell(&format!("lxsend {} DIRECT {} {}", hex(&ours), hex(b"T"), hex(b"on a link")));
        let raw = wait!(m, Got::LinkData(d) => d.clone());
        let id = check(&lxmf::Message::parse(&raw).unwrap(), b"on a link");
        assert_eq!(hear(&mut p, &mut [&mut m], "delivered"), [id]);
        let long = b"many words ".repeat(300);
        p.tell(&format!("lxsend {} DIRECT {} {}", hex(&ours), hex(b"T"), hex(&long)));
        let raw = wait!(m, Got::Resource(d) => d.clone());
        let id = check(&lxmf::Message::parse(&raw).unwrap(), &long);
        assert_eq!(hear(&mut p, &mut [&mut m], "delivered"), [id]);
    }
}

/// Two of ours on different interfaces of the reference, which carries traffic between them.
#[test]
#[ignore = "needs a Python with rns and lxmf, given in HAND_RNS_PYTHON"]
fn through_a_transport_node() {
    for kiss in [false, true] {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let (udp, argument) = Wire::udp();
        let tcp = format!("tcp:{}:{}", l.local_addr().unwrap().port(), if kiss { "Yes" } else { "No" });
        let mut p = Peer::start(true, &[argument, tcp]);
        let mut b = Mine::new(Wire::tcp(&l, if kiss { Framing::Kiss } else { Framing::Hdlc }), "handtest.b");
        let mut a = Mine::new(udp, "handtest.a");
        hear(&mut p, &mut [&mut a, &mut b], "ready");
        a.announce(false);
        b.announce(false);
        let (to_a, to_b) = (a.address(), b.address());
        let both = &mut [&mut a, &mut b][..];
        wait(both, 0, |g| matches!(g, Got::Heard(x, _, Learned::New, 2) if *x == to_b).then_some(()));
        wait(both, 1, |g| matches!(g, Got::Heard(x, _, Learned::New, 2) if *x == to_a).then_some(()));
        assert!(both[0].node.paths.get(&to_b).unwrap().next().is_some());

        both[0].send_to(&to_b, b"over there");
        wait(both, 1, |g| matches!(g, Got::Data(d) if d == b"over there").then_some(()));
        wait(both, 0, |g| (*g == Got::Proved).then_some(()));

        both[0].open(&to_b);
        wait(both, 0, |g| (*g == Got::Opened).then_some(()));
        wait(both, 1, |g| (*g == Got::Opened).then_some(()));
        for (from, to) in [(0, 1), (1, 0)] {
            let data = noise(40_000);
            both[from].offer(&data, Purpose::Data);
            wait(both, to, |g| matches!(g, Got::Resource(d) if *d == data).then_some(()));
            wait(both, from, |g| (*g == Got::ResourceSent).then_some(()));
            both[from].say(b"message", 1);
            wait(both, to, |g| matches!(g, Got::Message(1, d) if d == b"message").then_some(()));
        }

        // Forgotten and asked for again: the transport node answers for b.
        both[0].node.paths.forget(&to_b);
        both[0].ask_path(to_b);
        wait(both, 0, |g| matches!(g, Got::Heard(x, _, Learned::New, 2) if *x == to_b).then_some(()));
    }
}

/// MessagePack from the reference's library, as far as the messages above do not cover it.
#[test]
#[ignore = "needs a Python with rns and lxmf, given in HAND_RNS_PYTHON"]
fn values() {
    let (mut p, mut m, theirs) = pair("-");
    m.open(&theirs);
    wait!(m, Got::Opened);
    let mut b = [0; 200];
    let mut w = Writer::new(&mut b);
    w.array(7).nil().uint(127).uint(128).uint(65536).float(-1.5).str("text").map(1).str("key").bin(&[1; 40]);
    let n = w.finish().unwrap();
    m.request("/echo", &b[..n]);
    let back = wait!(m, Got::Response(d) => d.clone());
    assert_eq!(back, &b[..n]);
    assert_eq!(Reader(&back).skip().unwrap(), &b[..n]);
    drop(p.take("up"));
}

/// Our relay with its interfaces, each no faster than given in bits per second.
struct Middle {
    node: Node<16, 1, 1, 32>,
    relay: Relay<8, 4, 16, 16, 64>,
    rng: System,
    wires: Vec<(Wire, u64, Instant, Share)>,
    start: Instant,
    /// Packets sent, by interface.
    sent: Vec<u32>,
    /// Loses one packet in this many.
    loss: Option<u8>,
}

impl Middle {
    fn new(wires: Vec<(Wire, u64)>) -> Self {
        let mut rng = system();
        let mut node = Node::new(Identity::generate(&mut rng));
        node.least = [least(); INTERFACES];
        let mut relay = Relay::new(Identity::generate(&mut rng).hash());
        relay.ports[..wires.len()].fill(Some(Port { search: true, ..Port::default() }));
        let sent = vec![0; wires.len()];
        let wires = wires.into_iter().map(|(w, bps)| (w, bps, Instant::now(), Share::new(2))).collect();
        Self { node, relay, rng, wires, start: Instant::now(), sent, loss: None }
    }

    fn turn(&mut self) {
        let now = self.start.elapsed().as_millis() as u64;
        for i in 0..self.wires.len() {
            while let Some(raw) = self.wires[i].0.receive() {
                let mut out = [0; MTU];
                if let Err(e) = self.relay.receive(&mut self.node, &raw, i as u8, now, &mut self.rng, &mut out) {
                    eprintln!("relay: {e:?} {}", hex(&raw[..raw.len().min(20)]));
                }
            }
            let (wire, bps, free, share) = &mut self.wires[i];
            while *free <= Instant::now() {
                let least = if share.open(now) { Rank::Announce } else { Rank::Path };
                let Some((p, rank)) = self.relay.next(i as u8, least, now) else { break };
                let time = p.as_bytes().len() as u64 * 8_000 / *bps;
                *free = Instant::now() + Duration::from_millis(time);
                self.sent[i] += 1;
                if rank == Rank::Announce {
                    share.used(time, now);
                }
                if self.loss.is_none_or(|n| self.rng.bytes::<1>()[0] % n != 0) {
                    wire.send(p.as_bytes());
                }
            }
        }
    }
}

/// Runs the relay until a peer has said `word`.
#[track_caller]
fn relayed(m: &mut Middle, p: &mut Peer, word: &str) -> Vec<String> {
    let t = Instant::now();
    loop {
        if let Some(w) = p.take(word) {
            return w;
        }
        m.turn();
        std::thread::sleep(Duration::from_millis(1));
        assert!(t.elapsed() < patience() * 3, "no {word}; heard {:?}, {:?}", p.seen, m.relay.counts());
    }
}

/// Two reference programs that reach each other only through our relay:
/// one on a slow line, one on a fast one that offers packets larger than ours.
#[test]
#[ignore = "needs a Python with rns and lxmf, given in HAND_RNS_PYTHON"]
fn as_transport_node() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let (udp, argument) = Wire::udp();
    let mut a = Peer::start(false, std::slice::from_ref(&argument));
    let mut b = Peer::start(false, &[format!("tcp:{}:No", l.local_addr().unwrap().port())]);
    let mut m = Middle::new(vec![(udp, 20_000), (Wire::tcp(&l, Framing::Hdlc), 10_000_000)]);
    relayed(&mut m, &mut a, "ready");
    relayed(&mut m, &mut b, "ready");
    b.tell("dest handtest.b -");
    let to_b = relayed(&mut m, &mut b, "dest")[0].clone();

    // Nobody has announced anything: a asks, we pass the question on, b answers.
    find_path(&mut m, &mut a, &to_b);
    a.tell(&format!("known {to_b}"));
    assert_eq!(relayed(&mut m, &mut a, "known")[0], "2");
    // Somebody new asks. Now we know the answer, and b hears nothing of it.
    drop(a);
    let mut a = Peer::start(false, &[argument]);
    relayed(&mut m, &mut a, "ready");
    let before = m.sent[1];
    find_path(&mut m, &mut a, &to_b);
    assert_eq!(m.sent[1], before);
    a.tell("dest handtest.a -");
    let to_a = relayed(&mut m, &mut a, "dest")[0].clone();

    // An announce, repeated by us.
    a.tell(&format!("announce {to_a} {}", hex(b"from a")));
    let t = Instant::now();
    loop {
        b.tell(&format!("known {to_a}"));
        if relayed(&mut m, &mut b, "known")[..2] == ["2".to_string(), hex(b"from a")] {
            break;
        }
        assert!(t.elapsed() < patience(), "the announce did not get through");
        std::thread::sleep(Duration::from_millis(50));
    }

    // Packets and their confirmations, both ways.
    for i in 0..5 {
        let data = hex(&noise(1 + 90 * i));
        a.tell(&format!("send {to_b} handtest.b {data}"));
        assert_eq!(relayed(&mut m, &mut b, "data"), std::slice::from_ref(&data));
        assert_eq!(relayed(&mut m, &mut a, "proof"), ["True"]);
        b.tell(&format!("send {to_a} handtest.a {data}"));
        assert_eq!(relayed(&mut m, &mut a, "data"), [data]);
        assert_eq!(relayed(&mut m, &mut b, "proof"), ["True"]);
    }

    // Links from either side, with everything that runs over them.
    for from_a in [true, false] {
        let (x, y) = if from_a { (&mut a, &mut b) } else { (&mut b, &mut a) };
        x.tell(&if from_a { format!("link {to_b} handtest.b") } else { format!("link {to_a} handtest.a") });
        relayed(&mut m, x, "up");
        relayed(&mut m, y, "up");
        assert_eq!(m.relay.links(), 1);
        for (from, to) in [(true, 9_000), (false, 9_000)] {
            let (x, y) = if from { (&mut *x, &mut *y) } else { (&mut *y, &mut *x) };
            let data = hex(&noise(to));
            x.tell(&format!("resource {data}"));
            assert!(relayed(&mut m, y, "resource") == [data]);
            assert_eq!(relayed(&mut m, x, "sent"), ["True"]);
            let words: Vec<_> = (0..8).map(|_| hex(&noise(60))).collect();
            x.tell(&format!("chan {}", words.join(" ")));
            for w in &words {
                assert_eq!(relayed(&mut m, y, "chan"), std::slice::from_ref(w));
            }
        }
        x.tell("identify");
        relayed(&mut m, y, "identified");
        x.tell(&format!("request /echo {}", hex(&[5; 700])));
        assert_eq!(relayed(&mut m, x, "response"), [hex(&[5; 700])]);
        x.tell("close");
        relayed(&mut m, y, "closed");
        relayed(&mut m, x, "closed");
        assert_eq!(m.relay.links(), 0);
    }
    let c = m.relay.counts();
    assert_eq!((c.dropped, c.late, c.refused), (0, 0, 0));
}

/// Lets a peer ask for a path until it has one. At full cost the answer needs
/// a stamp first, which may take longer than one question waits.
#[track_caller]
fn find_path(m: &mut Middle, p: &mut Peer, to: &str) {
    for _ in 0..if low_costs() { 1 } else { 100 } {
        p.tell(&format!("path {to}"));
        if relayed(m, p, "path") == ["True"] {
            return;
        }
    }
    panic!("no path");
}

/// Our relay and one of the reference in a row, with losses on ours.
#[test]
#[ignore = "needs a Python with rns and lxmf, given in HAND_RNS_PYTHON"]
fn as_one_transport_node_of_two() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let (x, y) = (free_port(), free_port());
    let (udp, argument) = Wire::udp();
    let mut a = Peer::start(false, &[argument]);
    let tcp = format!("tcp:{}:No", l.local_addr().unwrap().port());
    let mut t = Peer::start(true, &[tcp, format!("udp:{x}:{y}:mode=gateway")]);
    let mut b = Peer::start(false, &[format!("udp:{y}:{x}")]);
    let mut m = Middle::new(vec![(udp, 50_000), (Wire::tcp(&l, Framing::Hdlc), 10_000_000)]);
    for p in [&mut a, &mut t, &mut b] {
        relayed(&mut m, p, "ready");
    }
    a.tell("dest handtest.a -");
    let to_a = relayed(&mut m, &mut a, "dest")[0].clone();
    // b asks its transport node, that asks us, we ask a.
    find_path(&mut m, &mut b, &to_a);
    b.tell(&format!("known {to_a}"));
    assert_eq!(relayed(&mut m, &mut b, "known")[0], "3");
    b.tell(&format!("send {to_a} handtest.a 1234"));
    assert_eq!(relayed(&mut m, &mut a, "data"), ["1234"]);
    assert_eq!(relayed(&mut m, &mut b, "proof"), ["True"]);
    b.tell(&format!("link {to_a} handtest.a"));
    relayed(&mut m, &mut b, "up");
    relayed(&mut m, &mut a, "up");
    m.loss = Some(20);
    for from_a in [true, false, true, false] {
        let (from, to) = if from_a { (&mut a, &mut b) } else { (&mut b, &mut a) };
        let data = hex(&noise(20_000));
        // The reference may give up after several losses in a row.
        let sent = (0..4).any(|_| {
            from.tell(&format!("resource {data}"));
            relayed(&mut m, from, "sent") == ["True"]
        });
        assert!(sent && relayed(&mut m, to, "resource") == [data]);
        to.seen.retain(|l| !l.starts_with("resource"));
    }
}

/// Leaves a message for an identity with the node on the open link.
fn leave(m: &mut Mine, to: &Public, draft: &lxmf::Draft, cost: Work) {
    let mut b = vec![0; draft.content.len() + 400];
    let (n, _) = draft.write(&m.node.identity().clone(), &mut b).unwrap();
    let mut buf = vec![0; post::parcel_len(n)];
    let parcel = post::Parcel::pack(&b[..n], to, None, 1.8e9, &mut buf, &mut m.rng).unwrap();
    let stamp = Search::from(parcel.job(cost, &mut m.rng)).run();
    let sent = parcel.stamp(&stamp);
    if sent.len() <= link::MAX_DATA {
        let p = m.on_link(context::NONE, sent);
        m.link_receipt = Some(p.hash());
    } else {
        m.offer(sent, Purpose::Data);
    }
}

/// Which messages wait for us.
fn waiting(m: &mut Mine) -> Result<Vec<post::Id>, post::Refusal> {
    let mut b = [0; link::MAX_DATA];
    let n = post::list(1.0, &mut b).unwrap();
    m.on_link(context::REQUEST, &b[..n]);
    let answer = wait!(*m, Got::Response(d) => d.clone());
    post::Held::parse(&answer).map(|h| h.ids().collect())
}

fn collect(m: &mut Mine, want: &[post::Id], have: &[post::Id], limit: u32) -> Vec<Vec<u8>> {
    let mut b = [0; link::MAX_DATA];
    let n = post::fetch(1.0, want, have, limit, &mut b).unwrap();
    m.on_link(context::REQUEST, &b[..n]);
    let answer = wait!(*m, Got::Response(d) => d.clone());
    post::parcels(&answer).unwrap().map(<[u8]>::to_vec).collect()
}

/// Messages for people who are not there: ours for the reference's client, and its for us.
#[test]
#[ignore = "needs a Python with rns and lxmf, given in HAND_RNS_PYTHON"]
fn propagation() {
    let (wire, argument) = Wire::udp();
    let (x, y) = (free_port(), free_port());
    let mut client = Peer::start(false, &[format!("udp:{y}:{x}")]);
    let mut m = Mine::new(wire, "lxmf.delivery");
    let ours = m.address();
    let mut b = [0; 64];
    let n = lxmf::Profile { name: b"Hand", cost: Work::NONE }.write(&mut b).unwrap();
    m.app_data = b[..n].to_vec();
    // We announce a ratchet, so the client may use it.
    m.node.ratchets[0] = Some(Ratchet::generate(&mut m.rng));
    hear(&mut client, &mut [&mut m], "ready");
    client.tell("lxmf 0");
    let theirs: Address = unhex(&hear(&mut client, &mut [&mut m], "dest")[0]).try_into().unwrap();
    // It announces itself once everybody is listening.
    let mut office = Peer::start_as("Post", &[argument, format!("udp:{x}:{y}")]);
    hear(&mut office, &mut [&mut m], "ready");
    let node = loop {
        let (a, data) = wait!(m, Got::Heard(a, d, ..) => (*a, d.clone()));
        if m.node.paths.get(&a).unwrap().name == post::name() {
            break (a, data);
        }
    };
    let about = post::Office::parse(&node.1).unwrap();
    let cost = work(13, Work(22 * 256 + 128));
    assert_eq!(about, post::Office { open: true, limit: 256, cost, name: b"Post office" });
    m.announce(false);
    known(&mut client, &mut m, &hex(&ours));
    known(&mut client, &mut m, &hex(&node.0));
    client.tell("lxannounce");
    wait!(m, Got::Heard(a, ..) if *a == theirs);
    std::thread::sleep(Duration::from_millis(500));

    // Ours, a short and a long one. The client fetches them later.
    let to = m.node.paths.get(&theirs).unwrap().public;
    m.open(&node.0);
    wait!(m, Got::Opened);
    let long = noise(3_000);
    let draft = |content| lxmf::Draft { to: theirs, time: 1.8e9, title: b"For later", content, fields: &[] };
    leave(&mut m, &to, &draft(b"short"), cost);
    wait!(m, Got::Proved);
    leave(&mut m, &to, &draft(&long), cost);
    wait!(m, Got::ResourceSent);
    client.tell(&format!("lxnode {}", hex(&node.0)));
    client.tell("lxsync");
    let mut heard: Vec<_> = (0..2).map(|_| hear(&mut client, &mut [&mut m], "message")).collect();
    heard.sort_by_key(|h| h[2].len());
    for (h, content) in heard.iter().zip([&b"short"[..], &long]) {
        assert_eq!(h[..4], [hex(&ours), hex(b"For later"), hex(content), "True".into()]);
    }

    // The client's for us.
    let texts = [b"while you were away ".repeat(3), b"and more ".repeat(300)];
    for t in &texts {
        client.tell(&format!("lxsend {} PROPAGATED {} {}", hex(&ours), hex(b"T"), hex(t)));
        hear(&mut client, &mut [&mut m], "delivered");
    }
    m.open(&node.0);
    wait!(m, Got::Opened);
    assert_eq!(waiting(&mut m), Err(post::Refusal::WhoAreYou));
    let identity = m.node.identity().clone();
    let id = m.node.link(m.link).unwrap().identify(&identity, &mut m.rng).unwrap();
    m.send(&id);
    let ids = waiting(&mut m).unwrap();
    assert_eq!(ids.len(), 2);
    // The long one does not fit into one unit and stays for now.
    let mut found = collect(&mut m, &ids, &[], 1);
    assert_eq!(found.len(), 1);
    let first = post::id(&found[0]);
    assert!(ids.contains(&first));
    let rest: Vec<_> = ids.iter().copied().filter(|i| *i != first).collect();
    found.extend(collect(&mut m, &rest, &[first], 10));
    assert_eq!(waiting(&mut m).unwrap(), rest);
    let public = m.node.paths.get(&theirs).unwrap().public;
    for (parcel, text) in found.iter().zip(&texts) {
        let mut out = vec![0; parcel.len()];
        let without = post::open(parcel, &identity, [], &mut out).is_ok();
        println!("opens without the ratchet: {without}");
        let raw = post::open(parcel, &identity, m.node.ratchets.iter().flatten(), &mut out).unwrap();
        let message = lxmf::Message::parse_opportunistic(ours, raw).unwrap();
        message.check(&public, &mut vec![0; parcel.len() + 100]).unwrap();
        assert_eq!((message.content, message.from), (&text[..], theirs));
    }
    assert!(collect(&mut m, &[], &rest, 0).is_empty());
    assert!(waiting(&mut m).unwrap().is_empty());

    // Too little work.
    leave(&mut m, &to, &draft(b"cheap"), Work::whole(1));
    let answer = wait!(m, Got::LinkData(d) => d.clone());
    assert_eq!(post::Refusal::parse(&answer), Ok(post::Refusal::Stamp));
    wait!(m, Got::Closed);
}

/// Saying no to a resource, and stopping one half way, from both sides.
#[test]
#[ignore = "needs a Python with rns and lxmf, given in HAND_RNS_PYTHON"]
fn unwanted_resources() {
    let (mut p, mut m, theirs) = pair("-");
    m.open(&theirs);
    wait!(m, Got::Opened);
    hear(&mut p, &mut [&mut m], "up");
    let data = noise(100_000);

    m.refuse = true;
    p.tell(&format!("offer {}", hex(&data)));
    assert_eq!(hear(&mut p, &mut [&mut m], "sent"), ["False"]);
    m.refuse = false;

    for how in ["APP", "NONE"] {
        p.tell(&format!("strategy {how}"));
        std::thread::sleep(Duration::from_millis(300));
        m.contexts.clear();
        let t = Instant::now();
        m.offer(&data, Purpose::Data);
        while t.elapsed() < Duration::from_secs(4) {
            m.turn();
        }
        // Told no by the application, or not even listened to.
        assert_eq!(m.got.contains(&Got::Refused), how == "APP");
        m.outgoing = None;
        m.got.clear();
    }
    p.tell("strategy ALL");
    std::thread::sleep(Duration::from_millis(300));

    // We stop.
    m.offer(&data, Purpose::Data);
    while !m.asked_for.0 {
        m.turn();
    }
    let l = m.node.link(m.link).unwrap();
    let stop = m.outgoing.take().unwrap().cancel(l, &mut m.rng).unwrap();
    m.send(&stop);
    assert_eq!(hear(&mut p, &mut [&mut m], "resource"), ["failed"]);

    // They stop.
    p.tell(&format!("offer {}", hex(&data)));
    while m.incoming.as_ref().is_none_or(|i| i.progress().0 == 0) {
        m.turn();
    }
    p.tell("cancel");
    wait!(m, Got::Cancelled);

    // The link is none the worse for it.
    m.offer(&data, Purpose::Data);
    assert!(hear(&mut p, &mut [&mut m], "resource") == [hex(&data)]);
    wait!(m, Got::ResourceSent);
}

/// Byte streams to their end, with pieces the reference has compressed.
#[test]
#[ignore = "needs a Python with rns and lxmf, given in HAND_RNS_PYTHON"]
fn streams() {
    let (mut p, mut m, theirs) = pair("-");
    m.open(&theirs);
    wait!(m, Got::Opened);
    hear(&mut p, &mut [&mut m], "up");
    let text = b"the same words over and over ".repeat(100);
    p.tell(&format!("writer 7 {}", hex(&text)));
    let (mut all, mut packed) = (vec![], 0);
    loop {
        let raw = wait!(m, Got::Message(STREAM, d) => d.clone());
        let piece = Piece::parse(&raw).unwrap();
        assert_eq!(piece.stream, 7);
        if piece.compressed {
            packed += 1;
            let (mut work, mut out) = (vec![0; 70_000], vec![0; 70_000]);
            let n = hand_rns::bunzip::unpack(piece.data, &mut work, &mut out).unwrap();
            all.extend_from_slice(&out[..n]);
        } else {
            all.extend_from_slice(piece.data);
        }
        if piece.end {
            break;
        }
    }
    assert_eq!(all, text);
    assert!(packed > 0);

    p.tell("reader 9");
    std::thread::sleep(Duration::from_millis(300));
    for (data, end) in [(&b"first, "[..], false), (b"second", false), (b"", true)] {
        let head = Piece { stream: 9, end, compressed: false, data }.head();
        while !m.channel.ready() {
            m.turn();
        }
        m.say(&[&head[..], data].concat(), STREAM);
    }
    assert_eq!(hear(&mut p, &mut [&mut m], "all"), [hex(b"first, second")]);
}

/// More than fits into one resource of the reference.
#[test]
#[ignore = "needs a Python with rns and lxmf, given in HAND_RNS_PYTHON"]
fn segments() {
    let (mut p, mut m, theirs) = pair("-");
    m.open(&theirs);
    wait!(m, Got::Opened);
    hear(&mut p, &mut [&mut m], "up");
    p.tell("big 2500000");
    let data = wait!(m, Got::Resource(d) => d.clone());
    assert!(data == (0..2_500_000u64).map(|i| ((i * i) >> 7) as u8).collect::<Vec<_>>());
    assert_eq!(hear(&mut p, &mut [&mut m], "sent"), ["3"]);

    // Ours can be much smaller, so that a small device can send a long file.
    let data = noise(70_000);
    let (mut first, count) = (None, data.len().div_ceil(20_000) as u32);
    for (i, d) in data.chunks(20_000).enumerate() {
        let buf = vec![0; buffer_len(d.len())].leak();
        let l = m.node.link(m.link).unwrap();
        let o = Outgoing::new(l, &[d], Purpose::Data, buf, &mut m.rng).unwrap();
        let o = o.segment(1 + i as u32, count, first.as_ref(), data.len() as u32);
        first = first.or(Some(*o.hash()));
        let p = o.offer(l, &mut m.rng).unwrap();
        m.outgoing = Some(o);
        m.asked_for = (false, Instant::now());
        m.send(&p);
        wait!(m, Got::ResourceSent);
    }
    assert!(hear(&mut p, &mut [&mut m], "resource") == [hex(&data)]);
}

#[test]
#[ignore = "needs a Python with rns and lxmf, given in HAND_RNS_PYTHON"]
fn groups() {
    let (mut p, mut m, _) = pair("-");
    p.tell("group handtest.group");
    let words = hear(&mut p, &mut [&mut m], "group");
    let address = unhex(&words[0]).try_into().unwrap();
    m.group = Some(Group::new(address, unhex(&words[1]).try_into().unwrap()));
    for n in [0, 1, 300] {
        let data = noise(n);
        p.tell(&format!("gsend {} {}", words[0], hex(&data)));
        wait!(m, Got::Data(d) if *d == data);
        let packet = m.group.as_ref().unwrap().seal(&[&data], &mut m.rng).unwrap();
        m.send(&packet);
        assert_eq!(hear(&mut p, &mut [&mut m], "gdata"), [hex(&data)]);
    }
}

/// The reference's serial interface on a pseudo terminal, whose other end comes to us as it is.
#[test]
#[ignore = "needs a Python with rns and lxmf, given in HAND_RNS_PYTHON"]
fn serial_line() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut p = Peer::start(false, &[format!("serial:{}:115200", l.local_addr().unwrap().port())]);
    let mut m = Mine::new(Wire::tcp(&l, Framing::Hdlc), "handtest.mine");
    hear(&mut p, &mut [&mut m], "ready");
    p.tell("dest handtest.reference -");
    let theirs: Address = unhex(&hear(&mut p, &mut [&mut m], "dest")[0]).try_into().unwrap();
    m.announce(false);
    // Full of bytes that have to be escaped.
    let awkward = [0x7e, 0x7d, 0x5e, 0x5d].repeat(20);
    p.tell(&format!("announce {} {}", hex(&theirs), hex(&awkward)));
    wait!(m, Got::Heard(a, d, ..) if *a == theirs && *d == awkward);
    let ours = hex(&m.address());
    known(&mut p, &mut m, &ours);
    m.open(&theirs);
    wait!(m, Got::Opened);
    hear(&mut p, &mut [&mut m], "up");
    use_link(&mut p, &mut m);
}

/// The sides measure the round trip at different moments. The reference answers a sign of life only
/// when its own interval is over, so ours, sent after a shorter one, may stay without an answer.
#[test]
#[ignore = "needs a Python with rns and lxmf, given in HAND_RNS_PYTHON"]
fn unequal_signs_of_life() {
    let (mut p, mut m, theirs) = pair("-");
    m.delay = Duration::from_millis(20);
    m.open(&theirs);
    // The answer is on its way to us: what we send from now on takes longer.
    while m.under_way.iter().all(|w| w.1) {
        m.turn();
    }
    m.delay = Duration::from_millis(60);
    wait!(m, Got::Opened);
    hear(&mut p, &mut [&mut m], "up");
    m.delay = Duration::from_millis(20);
    let ours = m.node.link(m.link).unwrap().keep_alive_interval();
    let (t, mut times) = (Instant::now(), vec![0]);
    while t.elapsed() < Duration::from_secs(75) {
        m.contexts.clear();
        m.turn();
        if m.contexts.contains(&context::KEEP_ALIVE) {
            times.push(t.elapsed().as_millis() as u64);
        }
    }
    let longest = times.windows(2).map(|w| w[1] - w[0]).max().unwrap();
    println!("our interval {ours}, heard at {times:?}, longest silence {longest}");
    // The case is there at all, and there is time for a loss before the link counts as dead.
    assert!(longest > ours * 5 / 4 && longest < ours * 9 / 4);
}

/// On slow links signs of life come less often. Both sides have to agree on how often.
#[test]
#[ignore = "needs a Python with rns and lxmf, given in HAND_RNS_PYTHON"]
fn signs_of_life() {
    for (delay, we_open) in [(20, true), (20, false), (50, true), (50, false)] {
        let (mut p, mut m, theirs) = pair("-");
        m.delay = Duration::from_millis(delay);
        if we_open {
            m.open(&theirs);
        } else {
            p.tell(&format!("link {} handtest.mine", hex(&m.address())));
        }
        wait!(m, Got::Opened);
        hear(&mut p, &mut [&mut m], "up");
        let l = m.node.link(m.link).unwrap();
        let (interval, rtt) = (l.keep_alive_interval(), l.round_trip());
        // As sent by whoever opened the link, seen by the packets that arrive here.
        let mut times = vec![];
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(interval * 3 + 3_000) {
            m.contexts.clear();
            m.turn();
            if m.contexts.contains(&context::KEEP_ALIVE) {
                times.push(t.elapsed().as_millis() as u64);
            }
        }
        println!("delay {delay}, we open {we_open}: rtt {rtt}, interval {interval}, heard at {times:?}");
        assert!(times.len() >= 2);
        // The link still works, on both sides.
        let data = noise(20);
        m.on_link(context::NONE, &data);
        assert_eq!(hear(&mut p, &mut [&mut m], "ldata"), [hex(&data)]);
        assert_eq!(m.node.link(m.link).unwrap().state(), link::State::Open);
        if !we_open {
            let gap = (times[times.len() - 1] - times[0]) / (times.len() as u64 - 1);
            assert!(gap.abs_diff(interval) * 5 < interval, "they send every {gap} ms, we expect {interval}");
        }
    }
}

/// Hours of quiet cannot be had in a moment, but many of the short intervals of
/// a fast link can: with 10 minutes there are 120 signs of life and a few hundred
/// transfers, on a link that must not break once.
#[test]
#[ignore = "needs a Python with rns and lxmf, given in HAND_RNS_PYTHON; takes 10 minutes"]
fn long_run() {
    let minutes = std::env::var("HAND_RNS_MINUTES").map_or(10, |m| m.parse().expect("a number of minutes"));
    let (mut p, mut m, theirs) = pair("r");
    m.open(&theirs);
    wait!(m, Got::Opened);
    hear(&mut p, &mut [&mut m], "up");
    let (t, mut rounds, mut announces) = (Instant::now(), 0u32, 0u32);
    while t.elapsed() < Duration::from_secs(60 * minutes) {
        rounds += 1;
        let data = noise(1 + rounds as usize * 37 % 3_000);
        m.offer(&data, Purpose::Data);
        assert!(hear(&mut p, &mut [&mut m], "resource") == [hex(&data)]);
        wait!(m, Got::ResourceSent);
        p.tell(&format!("resource {}", hex(&data)));
        wait!(m, Got::Resource(d) if *d == data);
        assert_eq!(hear(&mut p, &mut [&mut m], "sent"), ["True"]);
        for _ in 0..200 {
            let data = noise(30);
            while !m.channel.ready() {
                m.turn();
            }
            m.say(&data, 0x0101);
            assert_eq!(hear(&mut p, &mut [&mut m], "chan"), [hex(&data)]);
            p.tell(&format!("chan {}", hex(&data)));
            wait!(m, Got::Message(_, d) if *d == data);
        }
        p.tell(&format!("announce {} {}", hex(&theirs), hex(&rounds.to_be_bytes())));
        m.announce(false);
        let data = noise(100);
        m.send_to(&theirs, &data);
        assert_eq!(hear(&mut p, &mut [&mut m], "data"), [hex(&data)]);
        // Quiet for a while, a different one each time.
        let pause = Instant::now();
        while pause.elapsed() < Duration::from_millis(u64::from(rounds) * 1_700 % 12_000) {
            m.turn();
        }
        announces += m.got.iter().filter(|g| matches!(g, Got::Heard(..))).count() as u32;
        m.got.clear();
        m.contexts.clear();
    }
    println!("{rounds} rounds, {} channel messages each way, {announces} announces", rounds * 200);
}

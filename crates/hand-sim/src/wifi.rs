//! A pretended Wi-Fi with a pretended internet behind it, for tests of what the
//! firmware does with its network stacks: the code of `hand_system::tunnel` runs
//! here as it does there, down to the single frames.
//!
//! Two networks can be joined. Behind both there is a server for a tunnel, and
//! behind that one computer, [`INSIDE`], that nothing else leads to. Its ports
//! are ports of this PC. Each frame that leaves the device is counted by what
//! it is.

use crate::flash::Flash;
use crate::machine::{Outside, Real, random};
use embassy_futures::join::{join_array, join4, join5};
use embassy_futures::select::{Either, select};
use embassy_futures::{join::join, yield_now};
use embassy_net::driver::{Capabilities, Driver, HardwareAddress, LinkState, RxToken, TxToken};
use embassy_net::tcp::TcpSocket;
use embassy_net::udp::{PacketMetadata, UdpSocket};
use embassy_net::{Config, ConfigV4, Ipv4Address, Ipv4Cidr, Runner, Stack, StackResources, StaticConfigV4};
use embassy_sync::blocking_mutex::raw::NoopRawMutex as Raw;
use embassy_time::{Duration, Instant, Timer};
use embedded_io_async::Write as _;
use hand_apps::services::SESSIONS;
use hand_net::wifi::{Offers, Seen, Ssid};
use hand_ssh::{Random, RandomError, Time};
use hand_system::nets::{Do, FOUND, News, Report, Trouble};
use hand_system::online::Online;
use hand_system::sockets::{self, PATIENCE, serve};
use hand_system::tunnel::{self, Pipe, Port, Room, Ways};
use hand_system::vpn::line::Line;
use hand_system::wire::Wire;
use hand_system::{far, nets, ssh};
use hand_wg::tunnel::{BEFORE, ROOM, Stamps};
use hand_wg::{Conf, Endpoint, Heard, Ip, Net, Tunnel, addresses, public_key};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Waker};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::runtime::{Builder, Runtime};

/// The networks around, and our address in each.
pub const NETWORKS: [(&str, Ip); 2] = [("Harbour", [192, 0, 2, 77]), ("Station", [198, 51, 100, 5])];
/// The tunnel's server, as everybody finds it.
pub const SERVER: (&str, Endpoint) = ("vpn.example.org", Endpoint { ip: [203, 0, 113, 9], port: 51820 });
/// The computer behind it; and where it asks for names.
pub const INSIDE: Ip = [10, 9, 0, 1];
/// Ours in the tunnel.
pub const OURS: Ip = [10, 9, 0, 2];
/// Any other name leads there. Nobody answers.
const ELSEWHERE: Ip = [203, 0, 113, 80];

/// Frames on their way in one direction.
#[derive(Default)]
struct Lane {
    frames: VecDeque<Vec<u8>>,
    waits: Option<Waker>,
}

type Shared = Rc<RefCell<Lane>>;

fn put(lane: &Shared, frame: Vec<u8>) {
    let mut l = lane.borrow_mut();
    l.frames.push_back(frame);
    l.waits.take().into_iter().for_each(Waker::wake);
}

async fn next(lane: &Shared) -> Vec<u8> {
    std::future::poll_fn(|cx| {
        let mut l = lane.borrow_mut();
        l.waits = Some(cx.waker().clone());
        l.frames.pop_front().map_or(std::task::Poll::Pending, std::task::Poll::Ready)
    })
    .await
}

/// One end of a line: the radio of the device, or the computer inside.
struct Card {
    comes: Shared,
    goes: Shared,
    link: Rc<Cell<bool>>,
    ethernet: bool,
}

struct Came(Vec<u8>);

impl RxToken for Came {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(mut self, f: F) -> R {
        f(&mut self.0)
    }
}

struct Goes<'a>(&'a Card);

impl TxToken for Goes<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut frame = vec![0; len];
        let r = f(&mut frame);
        put(&self.0.goes, frame);
        r
    }
}

impl Driver for Card {
    type RxToken<'a> = Came;
    type TxToken<'a> = Goes<'a>;

    fn receive(&mut self, cx: &mut Context<'_>) -> Option<(Came, Goes<'_>)> {
        let frame = {
            let mut l = self.comes.borrow_mut();
            l.waits = Some(cx.waker().clone());
            l.frames.pop_front()?
        };
        Some((Came(frame), Goes(self)))
    }
    fn transmit(&mut self, _: &mut Context<'_>) -> Option<Goes<'_>> {
        Some(Goes(self))
    }
    fn link_state(&mut self, cx: &mut Context<'_>) -> LinkState {
        // Somebody looks again soon.
        cx.waker().wake_by_ref();
        if self.link.get() { LinkState::Up } else { LinkState::Down }
    }
    fn capabilities(&self) -> Capabilities {
        let mut c = Capabilities::default();
        c.max_transmission_unit = if self.ethernet { 1514 } else { 1420 };
        c
    }
    fn hardware_address(&self) -> HardwareAddress {
        if self.ethernet { HardwareAddress::Ethernet([2, 0, 0, 0, 0, 1]) } else { HardwareAddress::Ip }
    }
}

/// What has left the device since [`Wifi::forget`], in frames.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Left {
    /// For an address in the network itself, and to get one.
    pub arp: usize,
    pub dhcp: usize,
    /// Names that were asked for beside the tunnel.
    pub names: Vec<String>,
    /// Datagrams to the tunnel's server.
    pub tunnel: usize,
    /// All else, by its destination.
    pub others: HashMap<Ip, usize>,
    /// Names that were asked for inside.
    pub inside: Vec<String>,
}

struct World {
    /// The network that the device is in.
    at: Cell<usize>,
    /// The tunnel's server answers.
    up: Cell<bool>,
    seen: RefCell<Left>,
    server: Server,
    /// To the device, and to the computer inside.
    down: Shared,
    inner: Shared,
}

fn sum(data: &[u8]) -> u16 {
    let mut s: u32 = data.chunks(2).map(|c| u32::from(c[0]) << 8 | c.get(1).map_or(0, |b| u32::from(*b))).sum();
    while s > 0xffff {
        s = (s >> 16) + (s & 0xffff);
    }
    !(s as u16)
}

/// A datagram for the device, without a sum of its own.
fn datagram(from: Endpoint, to: Endpoint, text: &[u8]) -> Vec<u8> {
    let mut f = vec![2, 0, 0, 0, 0, 1, 2, 0, 0, 0, 0, 9, 8, 0];
    let mut ip = vec![0x45, 0];
    ip.extend((28 + text.len() as u16).to_be_bytes());
    ip.extend([0, 0, 0, 0, 64, 17, 0, 0]);
    ip.extend(from.ip);
    ip.extend(to.ip);
    let s = sum(&ip);
    ip[10..12].copy_from_slice(&s.to_be_bytes());
    f.extend(ip);
    f.extend(from.port.to_be_bytes());
    f.extend(to.port.to_be_bytes());
    f.extend((8 + text.len() as u16).to_be_bytes());
    f.extend([0, 0]);
    f.extend(text);
    f
}

/// The name in a question.
fn asked(q: &[u8]) -> String {
    let (mut at, mut name) = (12, String::new());
    while let Some(n @ 1..) = q.get(at).map(|n| usize::from(*n)) {
        name.push_str(if name.is_empty() { "" } else { "." });
        name.push_str(&String::from_utf8_lossy(&q[at + 1..at + 1 + n]));
        at += n + 1;
    }
    name
}

fn answer(q: &[u8], ip: Ip) -> Vec<u8> {
    let mut a = q.to_vec();
    (a[2], a[3], a[7]) = (0x81, 0x80, 1);
    a.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
    a.extend(ip);
    a
}

impl World {
    /// What is in the net that the device has joined.
    fn hear(&self, f: &[u8]) {
        let ours = NETWORKS[self.at.get()].1;
        let router = [ours[0], ours[1], ours[2], 1];
        if f[12..14] == [8, 6] {
            self.seen.borrow_mut().arp += 1;
            let wanted: Ip = f[38..42].try_into().unwrap();
            if f[21] == 1 && wanted != ours {
                let mut a = f.to_vec();
                a[..6].copy_from_slice(&f[6..12]);
                a[6..12].copy_from_slice(&[2, 0, 0, 0, 0, 9]);
                a[21] = 2;
                a[22..28].copy_from_slice(&[2, 0, 0, 0, 0, 9]);
                a[28..32].copy_from_slice(&wanted);
                a[32..42].copy_from_slice(&f[22..32]);
                put(&self.down, a);
            }
            return;
        }
        let packet = f.get(14..).filter(|_| f[12..14] == [8, 0]).unwrap_or(&[]);
        let Some((from, to, len)) = addresses(packet) else {
            *self.seen.borrow_mut().others.entry([0; 4]).or_default() += 1;
            return;
        };
        let udp = (packet[9] == 17).then(|| &packet[20..len]);
        let ports = udp.map(|u| (u16::from_be_bytes([u[0], u[1]]), u16::from_be_bytes([u[2], u[3]])));
        let text = udp.map_or(&[][..], |u| &u[8..]);
        match ports {
            Some((68, 67)) => {
                self.seen.borrow_mut().dhcp += 1;
                self.lend(text, ours, router);
            }
            Some((port, 53)) => {
                let name = asked(text);
                let ip = if name == SERVER.0 { SERVER.1.ip } else { ELSEWHERE };
                self.seen.borrow_mut().names.push(name);
                let to = Endpoint { ip: from, port };
                put(&self.down, datagram(Endpoint { ip: router, port: 53 }, to, &answer(text, ip)));
            }
            Some((port, _)) if to == SERVER.1.ip => {
                self.seen.borrow_mut().tunnel += 1;
                if self.up.get() {
                    self.serve(Endpoint { ip: from, port }, &mut text.to_vec());
                }
            }
            _ => *self.seen.borrow_mut().others.entry(to).or_default() += 1,
        }
    }

    /// Gives the device its address.
    fn lend(&self, asked: &[u8], ours: Ip, router: Ip) {
        let mut a = asked[..240].to_vec();
        a[0] = 2;
        a[16..20].copy_from_slice(&ours);
        a[20..24].copy_from_slice(&router);
        // The kind of the question is the first option that begins with 53, 1.
        let wants = asked[240..].windows(3).find(|w| w[..2] == [53, 1]).map_or(0, |w| w[2]);
        a.extend([53, 1, if wants == 1 { 2 } else { 5 }, 54, 4]);
        a.extend(router);
        a.extend([51, 4, 0, 0, 14, 16, 1, 4, 255, 255, 255, 0, 3, 4]);
        a.extend(router);
        a.extend([6, 4]);
        a.extend(router);
        a.push(255);
        put(&self.down, datagram(Endpoint { ip: router, port: 67 }, Endpoint { ip: [255; 4], port: 68 }, &a));
    }

    fn serve(&self, from: Endpoint, m: &mut [u8]) {
        let mut out = [0; ROOM];
        let now = Instant::now().as_millis();
        let heard = self.server.borrow_mut().receive(now, from, m, &mut out, &mut |b| random(b));
        match heard {
            Heard::Nothing => {}
            Heard::Reply(n) => put(&self.down, datagram(SERVER.1, from, &out[..n])),
            Heard::Packet(n) => put(&self.inner, m[..n].to_vec()),
        }
    }

    /// The server's own handshakes, and what the computer inside sends.
    async fn drive(&self, inner: &Shared) {
        loop {
            let now = Instant::now().as_millis();
            let mut out = [0; ROOM];
            while let Some(n) = self.server.borrow_mut().poll(now, &mut out, &mut |b| random(b)) {
                self.leave(&out[..n]);
            }
            let packet = match select(next(inner), Timer::after_millis(20)).await {
                Either::First(p) => p,
                Either::Second(()) => continue,
            };
            let mut buf = vec![0; hand_wg::tunnel::around(packet.len())];
            buf[BEFORE..BEFORE + packet.len()].copy_from_slice(&packet);
            let sent = self.server.borrow_mut().send(now, &mut buf, packet.len());
            if let Some(n) = sent {
                self.leave(&buf[..n]);
            }
        }
    }

    /// From the server to where it last heard the device.
    fn leave(&self, m: &[u8]) {
        let Some(to) = self.server.borrow().endpoint().filter(|_| self.up.get()) else { return };
        // In another network by now: it gets lost.
        if to.ip == NETWORKS[self.at.get()].1 {
            put(&self.down, datagram(SERVER.1, to, m));
        }
    }
}

#[derive(Clone, Copy)]
struct Dice;

impl Random for Dice {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), RandomError> {
        random(buf);
        Ok(())
    }
}

struct Now;

impl Time for Now {
    fn now(&self) -> u64 {
        Instant::now().as_millis()
    }
    async fn sleep(&self, ms: u64) {
        Timer::after_millis(ms).await;
    }
}

fn stay<T>(t: T) -> &'static T {
    Box::leak(Box::new(t))
}

fn plug<D: Driver>(card: D, ipv4: ConfigV4) -> (Stack<'static>, Runner<'static, D>) {
    let mut config = Config::default();
    config.ipv4 = ipv4;
    let mut seed = [0; 8];
    random(&mut seed);
    embassy_net::new(card, config, Box::leak(Box::new(StackResources::<8>::new())), u64::from_le_bytes(seed))
}

/// See the [module's](self) description.
pub struct Wifi {
    pub ways: Ways<'static, Raw>,
    nets: &'static nets::Line<Raw>,
    ssh: [&'static ssh::Line<Raw>; SESSIONS],
    files: &'static far::Line,
    world: Rc<World>,
    link: Rc<Cell<bool>>,
    runtime: Runtime,
    task: Pin<Box<dyn Future<Output = ()>>>,
}

/// The tunnel's server. It outlives a restart of the device.
pub type Server = Rc<RefCell<Tunnel>>;

/// `peer` is the device's key, as the server knows it.
///
/// # Panics
/// If these are no keys.
#[must_use]
pub fn server(private: [u8; 32], peer: [u8; 32], shared: [u8; 32]) -> Server {
    let mut conf = Conf::default();
    (conf.private, conf.peer, conf.shared, conf.port) = (private, peer, shared, 1);
    conf.address = Net { ip: INSIDE, bits: 24 };
    // It has no name for us, and waits.
    assert!(conf.set_host("nobody") && conf.add_net(Net { ip: OURS, bits: 32 }));
    Rc::new(RefCell::new(Tunnel::new(&conf, Stamps::new(1, 0)).expect("a server")))
}

/// The file for the tunnel, as the server's owner would hand it out. `more` are
/// lines about the server.
#[must_use]
pub fn conf_file(private: &str, server: &str, nets: &str, more: &str) -> String {
    format!(
        "[Interface]\nPrivateKey = {private}\nAddress = {}/24\nDNS = {}\n\n[Peer]\nPublicKey = {server}\n\
         Endpoint = {}:{}\nAllowedIPs = {nets}\n{more}",
        Ipv4Address::from(OURS),
        Ipv4Address::from(INSIDE),
        SERVER.0,
        SERVER.1.port
    )
}

impl Wifi {
    /// `port` is that of this PC behind port 22 of [`INSIDE`].
    ///
    /// # Errors
    /// If the PC gives no network to this program.
    pub fn new(server: Server, port: u16) -> std::io::Result<Self> {
        let runtime = Builder::new_current_thread().enable_all().build()?;
        let (up, down) = (Shared::default(), Shared::default());
        let (into, out) = (Shared::default(), Shared::default());
        let link = Rc::<Cell<bool>>::default();
        let world = Rc::new(World {
            at: Cell::new(0),
            up: Cell::new(true),
            seen: RefCell::default(),
            server,
            down: down.clone(),
            inner: into.clone(),
        });

        // The device, as `net.rs` of the firmware has it.
        let (line, pipe): (&Line<Raw>, &_) = (stay(Line::new()), stay(Pipe::new()));
        let radio = Card { comes: down, goes: up.clone(), link: link.clone(), ethernet: true };
        let radio = Port::Radio(radio, line);
        let (near, mut wifi) = plug(radio, ConfigV4::Dhcp(Default::default()));
        let (far, mut tunnelled) = plug(Port::<Raw, Card>::Tunnel(pipe), ConfigV4::None);
        let (online, open): (&Online<Raw>, &Online<Raw>) = (stay(Online::new()), stay(Online::new()));
        let ways = Ways { near, far, line, open };
        let nets: &nets::Line<Raw> = stay(nets::Line::new());
        let ssh: [&ssh::Line<Raw>; SESSIONS] = [(); SESSIONS].map(|()| &*stay(ssh::Line::default()));
        let files: &far::Line = stay(far::Line::new());
        let device = async move {
            let mut room = Box::new(Room::new());
            let one = |line| async move {
                let (wire, mut buffers) = (Box::new(Wire::<Raw>::new()), Box::new(ssh::Buffers::NEW));
                let (mut sockets, mut dial, mut dice) = (Box::<sockets::Buffers>::default(), wire.far(), [Dice; 2]);
                let words = &hand_apps::strings::EN;
                let terminal = ssh::run(line, files, &mut dial, &Now, ssh::both(&mut dice), &mut buffers, words);
                join(serve(&wire, ways, &mut sockets, PATIENCE), terminal).await;
            };
            join4(
                join(wifi.run(), tunnelled.run()),
                online.follow(near, async |_| {}),
                tunnel::run(ways, online, pipe, &mut room, random),
                join_array(ssh.map(one)),
            )
            .await;
        };

        // The computer inside.
        let card = Card { comes: into, goes: out.clone(), link: Rc::new(Cell::new(true)), ethernet: false };
        let address = Ipv4Cidr::new(INSIDE.into(), 24);
        let still = StaticConfigV4 { address, gateway: None, dns_servers: Default::default() };
        let (host, mut hosts) = plug(card, ConfigV4::Static(still));
        let w = world.clone();
        let outside = async move {
            let hear = async {
                loop {
                    let frame = next(&up).await;
                    w.hear(&frame);
                    yield_now().await;
                }
            };
            let bridges = join(bridge(host, port), bridge(host, port));
            join5(hosts.run(), hear, w.drive(&out), bridges, names(host, &w)).await;
        };

        let at = (world.clone(), link.clone());
        let task = Box::pin(async move {
            join(join(device, outside), radio_task(nets, online, &at.0, &at.1)).await;
        });
        Ok(Self { ways, nets, ssh, files, world, link, runtime, task })
    }

    /// The tunnel's server is reached, or not.
    pub fn answers(&self, up: bool) {
        self.world.up.set(up);
    }

    /// Out of reach of the network, until another one is joined.
    pub fn walk_away(&self) {
        self.link.set(false);
        _ = self.nets.reports.try_send(Report { id: 0, news: News::Lost });
    }

    /// What has left the device since the last call.
    pub fn take_seen(&self) -> Left {
        self.world.seen.take()
    }

    /// The key of a private one, both as text.
    #[must_use]
    pub fn public(private: &[u8; 32]) -> String {
        String::from_utf8_lossy(&hand_wg::conf::write_key(&public_key(private))).into_owned()
    }

    /// Does the work of a task of the device beside the others for so long.
    pub fn beside<T>(&mut self, ms: u64, work: impl Future<Output = T>) -> Option<T> {
        let task = &mut self.task;
        let limit = std::time::Duration::from_millis(ms);
        self.runtime.block_on(async {
            let both = select(work, task);
            match tokio::time::timeout(limit, both).await {
                Ok(Either::First(t)) => Some(t),
                _ => None,
            }
        })
    }

    /// As the interface of the firmware does after each event. `ms`: how long
    /// the tasks may work. True if there is something new to see.
    pub fn carry(&mut self, sys: &mut Real<impl Outside>) -> bool {
        let mut news = false;
        sys.console.set_files(self.files);
        for i in 0..2 {
            // Somebody always looks at the list.
            news |= sys.exchange_nets(self.nets, true);
            news |= sys.exchange_vpn(self.ways.line);
            news |= sys.exchange(&self.ssh, self.ways.open.is_up(), true);
            if i == 0 {
                self.beside(1, std::future::pending::<()>());
            }
        }
        news
    }

    /// The networks that the device knows, and the tunnel, are kept there.
    ///
    /// # Errors
    /// Those of the flash.
    pub fn open(&self, sys: &mut Real<impl Outside>, flash: Flash) -> Result<(), String> {
        sys.open_networks(flash).map_err(|e| format!("{e:?}"))
    }
}

/// The radio: it finds both networks, and joins whichever is wanted.
async fn radio_task(line: &nets::Line<Raw>, online: &Online<Raw>, world: &World, link: &Cell<bool>) {
    loop {
        let order = line.orders.receive().await;
        let news = match order.what {
            Do::Look => {
                let mut list = [None; FOUND];
                for (to, (name, _)) in list.iter_mut().zip(NETWORKS) {
                    let ssid = Ssid::new(name.as_bytes()).expect("a name");
                    *to = Some(Seen { ssid, offers: Offers::Open, signal: -50 });
                }
                News::Seen(list)
            }
            Do::Join(w) => {
                link.set(false);
                online.until(false).await;
                world.down.borrow_mut().frames.clear();
                let i = NETWORKS.iter().position(|n| n.0.as_bytes() == w.ssid.bytes());
                match i {
                    Some(i) => {
                        world.at.set(i);
                        link.set(true);
                        match select(online.until(true), Timer::after(Duration::from_secs(10))).await {
                            Either::First(()) => News::Joined,
                            Either::Second(()) => News::Failed(Trouble::NoAddress),
                        }
                    }
                    None => News::Failed(Trouble::Gone),
                }
            }
            Do::Leave | Do::Off => {
                link.set(false);
                online.until(false).await;
                News::Done
            }
        };
        line.reports.send(Report { id: order.id, news }).await;
    }
}

/// Port 22 of the computer inside is a port of the PC.
async fn bridge(host: Stack<'static>, port: u16) {
    let (mut rx, mut tx) = (vec![0; 4096], vec![0; 4096]);
    loop {
        let mut socket = TcpSocket::new(host, &mut rx, &mut tx);
        if socket.accept(22).await.is_err() {
            continue;
        }
        if let Ok(pc) = tokio::net::TcpStream::connect(("127.0.0.1", port)).await {
            let (mut from_pc, mut to_pc) = pc.into_split();
            let (mut from, mut to) = socket.split();
            let up = async {
                let mut buf = [0; 2048];
                while let Ok(n @ 1..) = from.read(&mut buf).await {
                    if to_pc.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
            };
            let down = async {
                let mut buf = [0; 2048];
                while let Ok(n @ 1..) = from_pc.read(&mut buf).await {
                    if to.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
                _ = to.flush().await;
            };
            select(up, down).await;
        }
        socket.close();
        _ = select(socket.flush(), Timer::after_millis(200)).await;
        socket.abort();
        _ = select(socket.flush(), Timer::after_millis(200)).await;
    }
}

/// The computer inside knows all names, and is all of them.
async fn names(host: Stack<'static>, world: &World) {
    let (mut rx, mut tx, mut a, mut b) = ([0; 1024], [0; 1024], [PacketMetadata::EMPTY; 4], [PacketMetadata::EMPTY; 4]);
    let mut socket = UdpSocket::new(host, &mut a, &mut rx, &mut b, &mut tx);
    socket.bind(53).expect("a port");
    let mut q = [0; 512];
    loop {
        let Ok((n, from)) = socket.recv_from(&mut q).await else { continue };
        world.seen.borrow_mut().inside.push(asked(&q[..n]));
        _ = socket.send_to(&answer(&q[..n], INSIDE), from.endpoint).await;
    }
}

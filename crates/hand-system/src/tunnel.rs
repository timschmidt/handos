//! The tunnel on the network stack of the firmware: a second stack, whose
//! packets go into the datagrams of `hand-wg`, and those to a socket of the
//! first one.
//!
//! ```text
//! terminal, maps, time ... -> Ways -> the tunnel's stack -> Pipe -> run
//!                               |                                    |
//!                               +----------> the Wi-Fi's stack <-----+
//!                                                   |
//!                                                 Gate -> the radio
//! ```
//!
//! Whoever wants a connection asks [`Ways`] which stack leads there. That alone
//! would trust everybody to ask; so the driver under the Wi-Fi's stack is a
//! gate, [`Port::radio`], through which nothing gets that the
//! [`Rule`](hand_wg::guard::Rule) of the [`Line`] does not let pass.
//!
//! Two stacks, since an address may mean one computer in the tunnel and another
//! one beside it. And what is open in the tunnel stays open while the Wi-Fi goes
//! and another one comes.

use crate::online::Online;
use crate::vpn::line::{Line, Side, Way, Wish, asked};
use core::cell::{Cell, RefCell};
use core::future::poll_fn;
use core::net::{IpAddr, Ipv4Addr, SocketAddr};
use core::task::{Context, Poll};
use embassy_futures::select::{Either, Either3, select, select3};
use embassy_futures::yield_now;
use embassy_net::driver::{Capabilities, Driver, HardwareAddress, LinkState, RxToken, TxToken};
use embassy_net::tcp::client::{TcpClient, TcpClientState, TcpConnection};
use embassy_net::udp::{PacketMetadata, UdpSocket};
use embassy_net::{ConfigV4, IpAddress, Ipv4Cidr, Stack, StaticConfigV4, dns::DnsQueryType};
use embassy_sync::blocking_mutex::{Mutex, raw::NoopRawMutex, raw::RawMutex};
use embassy_sync::waitqueue::WakerRegistration;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use embedded_nal_async::{AddrType, Dns, TcpConnect};
use hand_net::sntp;
use hand_wg::conf::MTU;
use hand_wg::tunnel::{BEFORE, ROOM, State, around};
use hand_wg::{Conf, Endpoint, Heard, Ip, Tunnel, clamp};

/// The longest packet inside. A tunnel with a smaller one says so to both ends
/// of each connection: [`clamp`].
const PACKET: usize = MTU as usize;
/// The longest datagram outside, and a little.
const DATAGRAM: usize = around(PACKET);
/// The longest frame that the stack makes for the radio.
const FRAME: usize = 1514;
type Shared<T> = Mutex<NoopRawMutex, RefCell<T>>;

/// A packet on its way between the stacks. It is encrypted, or decrypted, where
/// it lies. Both sides are tasks of one thread and take turns, so room for a
/// second one would seldom be used.
struct Slot {
    bytes: [u8; DATAGRAM],
    /// 0: nothing waits here.
    len: usize,
    /// Of whoever waits for a packet, and of whoever waits for room.
    wakers: [WakerRegistration; 2],
}

/// What a waker of a [`Slot`] waits for.
#[derive(Clone, Copy, PartialEq)]
enum For {
    Packet,
    Room,
}

impl Slot {
    const NEW: Self = Self { bytes: [0; DATAGRAM], len: 0, wakers: [const { WakerRegistration::new() }; 2] };

    /// Afterwards a packet of so many bytes waits here, or none.
    fn set(&mut self, len: usize) {
        self.len = len;
        self.wakers[usize::from(len == 0)].wake();
    }

    fn has(&self, what: For) -> bool {
        (self.len == 0) == (what == For::Room)
    }

    fn poll(&mut self, what: For, cx: &Context<'_>) -> Poll<()> {
        if self.has(what) {
            return Poll::Ready(());
        }
        self.wakers[what as usize].register(cx.waker());
        Poll::Pending
    }
}

/// Between the tunnel's stack and [`run`]. 3 KB, for PSRAM.
pub struct Pipe {
    /// From the stack: a packet stands behind the first [`BEFORE`] bytes.
    out: Shared<Slot>,
    /// To the stack, from the first byte on.
    into: Shared<Slot>,
    link: Shared<(bool, WakerRegistration)>,
}

impl Default for Pipe {
    fn default() -> Self {
        Self::new()
    }
}

fn with<T, R>(shared: &Shared<T>, f: impl FnOnce(&mut T) -> R) -> R {
    shared.lock(|s| f(&mut s.borrow_mut()))
}

impl Pipe {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            out: Mutex::new(RefCell::new(Slot::NEW)),
            into: Mutex::new(RefCell::new(Slot::NEW)),
            link: Mutex::new(RefCell::new((false, WakerRegistration::new()))),
        }
    }

    fn set_link(&self, up: bool) {
        with(&self.link, |l| {
            l.0 = up;
            l.1.wake();
        });
        if !up {
            [&self.out, &self.into].iter().for_each(|s| with(s, |s| s.set(0)));
        }
    }
}

async fn until(slot: &Shared<Slot>, what: For) {
    poll_fn(|cx| with(slot, |s| s.poll(what, cx))).await;
}

/// The driver under each of the two stacks. One type for both, since the code of
/// a stack is made anew for each type of driver.
pub enum Port<'a, M: RawMutex, D> {
    /// Under the Wi-Fi's: see the [module's](self) description.
    Radio(D, &'a Line<M>),
    Tunnel(&'a Pipe),
}

/// For one frame that has come.
pub enum Came<'a, R> {
    Radio(R),
    Tunnel(&'a Pipe),
}

/// For one frame that goes out.
pub enum Goes<'a, M: RawMutex, T> {
    Radio(T, &'a Line<M>),
    Tunnel(&'a Pipe),
}

impl<R: RxToken> RxToken for Came<'_, R> {
    fn consume<T, F: FnOnce(&mut [u8]) -> T>(self, f: F) -> T {
        match self {
            Came::Radio(t) => t.consume(f),
            Came::Tunnel(p) => with(&p.into, |s| {
                let len = s.len;
                s.set(0);
                f(&mut s.bytes[..len])
            }),
        }
    }
}

impl<M: RawMutex, D: TxToken> TxToken for Goes<'_, M, D> {
    fn consume<T, F: FnOnce(&mut [u8]) -> T>(self, len: usize, f: F) -> T {
        match self {
            Goes::Radio(t, line) if line.is_free() => t.consume(len, f),
            Goes::Radio(t, line) => looked_at(t, line, len, f),
            Goes::Tunnel(p) => with(&p.out, |s| {
                s.set(len);
                f(&mut s.bytes[BEFORE..BEFORE + len])
            }),
        }
    }
}

/// The frame is made here before anybody has looked at it, not in the radio's own
/// memory. Apart, so that the stack holds 1.5 KB more only that long.
#[inline(never)]
fn looked_at<M: RawMutex, T, F: FnOnce(&mut [u8]) -> T>(to: impl TxToken, line: &Line<M>, len: usize, f: F) -> T {
    let mut frame = [0; FRAME];
    let frame = &mut frame[..len];
    let done = f(frame);
    // Otherwise the token is dropped, and nobody hears of it.
    if line.lets(frame) {
        to.consume(len, |to| to.copy_from_slice(frame));
    }
    done
}

impl<M: RawMutex, D: Driver> Driver for Port<'_, M, D> {
    type RxToken<'t>
        = Came<'t, D::RxToken<'t>>
    where
        Self: 't;
    type TxToken<'t>
        = Goes<'t, M, D::TxToken<'t>>
    where
        Self: 't;

    fn receive(&mut self, cx: &mut Context<'_>) -> Option<(Self::RxToken<'_>, Self::TxToken<'_>)> {
        match self {
            Port::Radio(d, line) => {
                let (rx, tx) = d.receive(cx)?;
                Some((Came::Radio(rx), Goes::Radio(tx, line)))
            }
            // An answer to it has to find room as well.
            Port::Tunnel(p) => {
                let room = with(&p.out, |s| s.poll(For::Room, cx).is_ready());
                let packet = with(&p.into, |s| s.poll(For::Packet, cx).is_ready());
                (room && packet).then_some((Came::Tunnel(p), Goes::Tunnel(p)))
            }
        }
    }

    fn transmit(&mut self, cx: &mut Context<'_>) -> Option<Self::TxToken<'_>> {
        match self {
            Port::Radio(d, line) => Some(Goes::Radio(d.transmit(cx)?, line)),
            Port::Tunnel(p) => {
                let room = with(&p.out, |s| s.poll(For::Room, cx).is_ready());
                room.then_some(Goes::Tunnel(p))
            }
        }
    }

    fn link_state(&mut self, cx: &mut Context<'_>) -> LinkState {
        match self {
            Port::Radio(d, ..) => d.link_state(cx),
            Port::Tunnel(p) => with(&p.link, |l| {
                l.1.register(cx.waker());
                if l.0 { LinkState::Up } else { LinkState::Down }
            }),
        }
    }

    fn capabilities(&self) -> Capabilities {
        match self {
            Port::Radio(d, ..) => {
                let mut c = d.capabilities();
                c.max_transmission_unit = c.max_transmission_unit.min(FRAME);
                c
            }
            Port::Tunnel(_) => {
                let mut c = Capabilities::default();
                c.max_transmission_unit = PACKET;
                c
            }
        }
    }

    fn hardware_address(&self) -> HardwareAddress {
        match self {
            Port::Radio(d, ..) => d.hardware_address(),
            Port::Tunnel(_) => HardwareAddress::Ip,
        }
    }
}

/// Both stacks, and which of them leads where.
pub struct Ways<'a, M: RawMutex> {
    /// The Wi-Fi's. Only for what must not go through the tunnel.
    pub near: Stack<'a>,
    /// The tunnel's. It has an address while there is a tunnel.
    pub far: Stack<'a>,
    pub line: &'a Line<M>,
    /// Something can be reached now: there is a Wi-Fi, and the tunnel works if
    /// nothing may go around it. [`run`] says so.
    pub open: &'a Online<M>,
}

impl<M: RawMutex> Clone for Ways<'_, M> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<M: RawMutex> Copy for Ways<'_, M> {}

fn four(a: IpAddress) -> Option<Ipv4Addr> {
    match a {
        IpAddress::Ipv4(a) => Some(a),
        #[allow(unreachable_patterns, reason = "the stack of the firmware knows IPv6")]
        _ => None,
    }
}

fn ip(a: Ipv4Addr) -> Ip {
    a.octets()
}

impl<'a, M: RawMutex> Ways<'a, M> {
    #[must_use]
    pub fn stack(&self, side: Side) -> Stack<'a> {
        match side {
            Side::Near => self.near,
            Side::Far => self.far,
        }
    }

    fn set_open(&self, open: bool) {
        if self.open.is_up() != open {
            self.open.set(open);
            // The screens may have looked just before.
            self.line.nudge();
        }
    }

    /// The stack that leads there, if one does.
    #[must_use]
    pub fn to(&self, a: Ipv4Addr) -> Option<Stack<'a>> {
        self.line.side(ip(a)).map(|s| self.stack(s))
    }

    /// The address of a name, or what stands there as an address. It is asked
    /// for where the owner wants it to be.
    pub async fn find(&self, name: &str) -> Option<Ipv4Addr> {
        if let Ok(a) = name.parse() {
            return Some(a);
        }
        let stack = self.stack(self.line.names()?);
        let found = stack.dns_query(name, DnsQueryType::A).await.ok()?;
        found.first().copied().and_then(four)
    }
}

/// Why there is no connection, or no name.
#[derive(Clone, Copy, Debug)]
pub enum Fault {
    /// Nothing leads there.
    NoWay,
    Net(embassy_net::tcp::Error),
}

impl core::fmt::Display for Fault {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl core::error::Error for Fault {}

impl embedded_io_async::Error for Fault {
    fn kind(&self) -> embedded_io_async::ErrorKind {
        match self {
            Self::NoWay => embedded_io_async::ErrorKind::NotConnected,
            Self::Net(e) => embedded_io_async::Error::kind(e),
        }
    }
}

impl<M: RawMutex> Dns for Ways<'_, M> {
    type Error = Fault;

    async fn get_host_by_name(&self, host: &str, _: AddrType) -> Result<IpAddr, Fault> {
        self.find(host).await.map(IpAddr::V4).ok_or(Fault::NoWay)
    }

    async fn get_host_by_address(&self, _: IpAddr, _: &mut [u8]) -> Result<usize, Fault> {
        Err(Fault::NoWay)
    }
}

/// Connections by either stack, which share their memory: `N` at a time in all.
pub struct Client<'a, M: RawMutex, const N: usize, const TX: usize, const RX: usize> {
    line: &'a Line<M>,
    near: TcpClient<'a, N, TX, RX>,
    far: TcpClient<'a, N, TX, RX>,
}

impl<'a, M: RawMutex, const N: usize, const TX: usize, const RX: usize> Client<'a, M, N, TX, RX> {
    #[must_use]
    pub fn new(ways: Ways<'a, M>, state: &'a TcpClientState<N, TX, RX>) -> Self {
        Self { line: ways.line, near: TcpClient::new(ways.near, state), far: TcpClient::new(ways.far, state) }
    }
}

impl<M: RawMutex, const N: usize, const TX: usize, const RX: usize> TcpConnect for Client<'_, M, N, TX, RX> {
    type Error = Fault;
    type Connection<'c>
        = Wrapped<'c, N, TX, RX>
    where
        Self: 'c;

    async fn connect<'c>(&'c self, to: SocketAddr) -> Result<Self::Connection<'c>, Fault> {
        let IpAddr::V4(a) = to.ip() else { return Err(Fault::NoWay) };
        let client = match self.line.side(ip(a)).ok_or(Fault::NoWay)? {
            Side::Near => &self.near,
            Side::Far => &self.far,
        };
        client.connect(to).await.map(Wrapped).map_err(Fault::Net)
    }
}

/// One connection of a [`Client`].
pub struct Wrapped<'c, const N: usize, const TX: usize, const RX: usize>(TcpConnection<'c, N, TX, RX>);

impl<const N: usize, const TX: usize, const RX: usize> embedded_io_async::ErrorType for Wrapped<'_, N, TX, RX> {
    type Error = Fault;
}

impl<const N: usize, const TX: usize, const RX: usize> embedded_io_async::Read for Wrapped<'_, N, TX, RX> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Fault> {
        self.0.read(buf).await.map_err(Fault::Net)
    }
}

impl<const N: usize, const TX: usize, const RX: usize> embedded_io_async::Write for Wrapped<'_, N, TX, RX> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, Fault> {
        self.0.write(buf).await.map_err(Fault::Net)
    }

    async fn flush(&mut self) -> Result<(), Fault> {
        self.0.flush().await.map_err(Fault::Net)
    }
}

/// A socket for one server, as `sntp` wants it.
struct Server<'a>(UdpSocket<'a>, embassy_net::IpEndpoint);

impl embedded_nal_async::ConnectedUdp for Server<'_> {
    type Error = embedded_io_async::ErrorKind;

    async fn send(&mut self, data: &[u8]) -> Result<(), Self::Error> {
        self.0.send_to(data, self.1).await.map_err(|_| embedded_io_async::ErrorKind::Other)
    }

    async fn receive_into(&mut self, buffer: &mut [u8]) -> Result<usize, Self::Error> {
        loop {
            // A longer one is not from a clock, and strangers do not count.
            if let Ok((n, from)) = self.0.recv_from(buffer).await
                && from.endpoint == self.1
            {
                return Ok(n);
            }
        }
    }
}

/// Asks one server for the time.
///
/// # Errors
/// Those of `sntp`; `Socket` also if nothing leads there.
pub async fn ask_time<M: RawMutex>(
    ways: Ways<'_, M>,
    server: &str,
    random: &mut impl hand_vault::Random,
) -> Result<sntp::Time, sntp::Error> {
    let address = with_timeout(Duration::from_secs(5), ways.find(server)).await.map_err(|_| sntp::Error::Timeout)?;
    let (address, stack) = address.and_then(|a| Some((a, ways.to(a)?))).ok_or(sntp::Error::Socket)?;
    let (mut rx_meta, mut tx_meta) = ([PacketMetadata::EMPTY; 2], [PacketMetadata::EMPTY; 1]);
    let (mut rx, mut tx) = ([0; 160], [0; 64]);
    let mut socket = UdpSocket::new(stack, &mut rx_meta, &mut rx, &mut tx_meta, &mut tx);
    socket.bind(0).map_err(|_| sntp::Error::Socket)?;
    sntp::ask(&mut Server(socket, (address, sntp::PORT).into()), random).await
}

/// Datagrams that may wait in the Wi-Fi's stack: what a server sends in one go
/// before it hears of us, and what we send.
const COMING: usize = 4;
const GOING: usize = 1;

/// What [`run`] works in, 9 KB. For PSRAM.
pub struct Room {
    tunnel: Option<(Tunnel, Conf)>,
    came: [u8; COMING * DATAGRAM],
    came_from: [PacketMetadata; COMING],
    goes: [u8; GOING * DATAGRAM],
    goes_to: [PacketMetadata; GOING],
}

impl Default for Room {
    fn default() -> Self {
        Self::new()
    }
}

impl Room {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            tunnel: None,
            came: [0; _],
            came_from: [PacketMetadata::EMPTY; _],
            goes: [0; _],
            goes_to: [PacketMetadata::EMPTY; _],
        }
    }
}

/// So long the servers of the Wi-Fi may think about the other side's name.
const NAME: Duration = Duration::from_secs(10);
/// Before the next try, when it was not found or nobody answered. Twice as long
/// each time.
const PAUSE: (u64, u64) = (15, 240);
/// So long a datagram may wait for the Wi-Fi.
const PATIENCE: Duration = Duration::from_millis(500);
/// Datagrams in one go before everybody else has their turn.
const TURNS: usize = 4;

fn now() -> u64 {
    Instant::now().as_millis()
}

/// Holds the tunnel that the owner wants, for ever. `online`: there is a Wi-Fi
/// with an address. `random` is good enough for keys.
pub async fn run<M: RawMutex>(
    ways: Ways<'_, M>,
    online: &Online<M>,
    pipe: &Pipe,
    room: &mut Room,
    random: fn(&mut [u8]),
) -> ! {
    let line = ways.line;
    loop {
        let (number, wish) = line.take();
        // Whatever was open in the last one belongs to nobody.
        pipe.set_link(false);
        ways.far.set_config_v4(ConfigV4::None);
        room.tunnel = begin(wish);
        line.tell(number, |t| (t.way, t.agreed, t.bytes) = (Way::Off, None, (0, 0)));
        let work = async {
            if let Some((_, conf)) = &room.tunnel {
                ways.far.set_config_v4(ConfigV4::Static(address(conf)));
                pipe.set_link(true);
                hold(&ways, online, pipe, room, random, number).await;
            }
            // Whether there is a network is then the Wi-Fi's business alone,
            // unless nothing may leave at all.
            loop {
                let up = online.is_up();
                ways.set_open(up && !line.is_shut());
                online.until(!up).await;
            }
        };
        select(line.changed(number), work).await;
        line.set_tunnel(number, None);
    }
}

/// Apart, as a wish is large and a task keeps what it has while it waits.
#[inline(never)]
fn begin(wish: Option<Wish>) -> Option<(Tunnel, Conf)> {
    match wish {
        Some(Wish::On { conf, stamps, .. }) => Tunnel::new(&conf, stamps).map(|t| (t, conf)),
        _ => None,
    }
}

fn address(conf: &Conf) -> StaticConfigV4 {
    let mut dns_servers = heapless::Vec::new();
    for d in asked(conf) {
        _ = dns_servers.push(Ipv4Addr::from(d));
    }
    // There is no Ethernet in there, so no gateway is asked for its address; but
    // the stack wants one for whatever is not in its own network.
    let ip = Ipv4Addr::from(conf.address.ip);
    StaticConfigV4 { address: Ipv4Cidr::new(ip, conf.address.bits), gateway: Some(ip), dns_servers }
}

/// Ends only if there is no tunnel.
async fn hold<M: RawMutex>(
    ways: &Ways<'_, M>,
    online: &Online<M>,
    pipe: &Pipe,
    room: &mut Room,
    random: fn(&mut [u8]),
    number: u32,
) {
    let Room { tunnel, came, came_from, goes, goes_to } = room;
    let Some((tunnel, conf)) = tunnel else { return };
    let line = ways.line;
    let tell = |way| {
        line.tell(number, |t| t.way = way);
        ways.set_open(online.is_up() && !line.is_shut());
    };
    let mut pause = PAUSE.0;
    loop {
        if !online.is_up() {
            tunnel.lost();
            line.set_tunnel(number, None);
            tell(Way::Offline);
            online.until(true).await;
            pause = PAUSE.0;
        }
        tell(Way::Trying);
        let found = with_timeout(NAME, ways.near.dns_query(conf.host(), DnsQueryType::A)).await;
        let there = found.ok().and_then(Result::ok).and_then(|f| f.first().copied().and_then(four));
        let ended = match there {
            Some(a) => {
                // Where we were before is no business of the next network.
                let mut socket = UdpSocket::new(ways.near, &mut *came_from, &mut *came, &mut *goes_to, &mut *goes);
                if socket.bind(0).is_ok() {
                    tunnel.moved(now(), Endpoint { ip: ip(a), port: conf.port });
                    let talk = talk(&socket, pipe, random, line, number, tunnel, &tell);
                    matches!(select(online.until(false), talk).await, Either::First(()))
                } else {
                    false
                }
            }
            None => {
                tell(Way::NoName);
                !online.is_up()
            }
        };
        if ended {
            continue;
        }
        if tunnel.agreed().is_some_and(|t| now().saturating_sub(t) < 1000 * PAUSE.1) {
            pause = PAUSE.0;
        }
        // Nobody is there. Whoever wants something shortens the pause, but not
        // to nothing.
        let wanted = async {
            Timer::after_secs(PAUSE.0.min(pause)).await;
            // What waits there has waited for too long.
            with(&pipe.out, |s| s.set(0));
            until(&pipe.out, For::Packet).await;
        };
        select(online.until(false), select(Timer::after_secs(pause), wanted)).await;
        pause = (2 * pause).min(PAUSE.1);
    }
}

/// Until the other side is given up.
async fn talk<M: RawMutex>(
    socket: &UdpSocket<'_>,
    pipe: &Pipe,
    random: fn(&mut [u8]),
    line: &Line<M>,
    number: u32,
    tunnel: &mut Tunnel,
    tell: &impl Fn(Way),
) {
    let from = socket.endpoint().port;
    let was = Cell::new(None);
    // It may have moved. The gate has to know before anything goes there.
    let aim = |to: Endpoint| {
        if was.replace(Some(to)) != Some(to) {
            line.set_tunnel(number, Some((to, from)));
        }
        (Ipv4Addr::from(to.ip), to.port)
    };
    // What does not get away in time is lost, as on any other way.
    let send = async |to: Endpoint, m: &[u8]| {
        _ = with_timeout(PATIENCE, socket.send_to(m, aim(to))).await;
    };
    let mut random = |b: &mut [u8]| random(b);
    let mut told = Way::Trying;
    loop {
        let mut out = [0; ROOM];
        while let Some(n) = tunnel.poll(now(), &mut out, &mut random) {
            let Some(to) = tunnel.endpoint() else { break };
            send(to, &out[..n]).await;
        }
        let at = now();
        let ready = tunnel.is_ready(at);
        let way = match tunnel.state(at) {
            State::Silent => Way::Silent,
            State::Up => Way::Up,
            // It has worked in this network, and nobody has wanted it since.
            State::Idle | State::Trying if told == Way::Up => Way::Up,
            State::Idle | State::Trying => Way::Trying,
        };
        line.tell(number, |t| (t.agreed, t.bytes, t.spent) = (tunnel.agreed(), tunnel.bytes(), tunnel.is_spent()));
        if way != told {
            told = way;
            tell(way);
        }
        if tunnel.has_given_up() {
            return;
        }
        let due = tunnel.due(at).map_or(Instant::MAX, Instant::from_millis);
        let packet = async {
            // One that has to wait is known already.
            if !ready && tunnel.state(at) != State::Idle {
                core::future::pending::<()>().await;
            }
            until(&pipe.out, For::Packet).await;
        };
        // A datagram waits in the socket until the stack has room for what is in
        // it; not without keys, when only a handshake helps.
        let datagram = async {
            if ready {
                until(&pipe.into, For::Room).await;
            }
            socket.wait_recv_ready().await;
        };
        match select3(datagram, packet, Timer::at(due)).await {
            Either3::First(()) => {
                for _ in 0..TURNS {
                    if ready && !with(&pipe.into, |s| s.has(For::Room)) {
                        break;
                    }
                    let mut heard = |cx: &mut Context<'_>| {
                        with(&pipe.into, |s| {
                            let free = s.has(For::Room);
                            // Enough for a handshake; anything longer is lost.
                            let mut small = [0; ROOM];
                            let m = if free { &mut s.bytes[..] } else { &mut small };
                            let Poll::Ready(next) = socket.poll_recv_from(m, cx) else { return None };
                            // One that is longer than ours can be is not for us.
                            let Ok((n, meta)) = next else { return Some(None) };
                            let Some(a) = four(meta.endpoint.addr) else { return Some(None) };
                            let from = Endpoint { ip: ip(a), port: meta.endpoint.port };
                            match tunnel.receive(now(), from, &mut m[..n], &mut out, &mut random) {
                                Heard::Reply(n) => return Some(Some((from, n))),
                                Heard::Packet(n) if free => {
                                    clamp(&mut m[..n], tunnel.mtu());
                                    s.set(n);
                                }
                                Heard::Nothing | Heard::Packet(_) => {}
                            }
                            Some(None)
                        })
                    };
                    match poll_fn(|cx| Poll::Ready(heard(cx))).await {
                        Some(Some((to, n))) => send(to, &out[..n]).await,
                        Some(None) => {}
                        None => break,
                    }
                }
            }
            Either3::Second(()) if ready => {
                _ = with_timeout(PATIENCE, socket.wait_send_ready()).await;
                poll_fn(|cx| {
                    with(&pipe.out, |s| {
                        let n = s.len;
                        clamp(&mut s.bytes[BEFORE..BEFORE + n], tunnel.mtu());
                        if let Some(n) = tunnel.send(now(), &mut s.bytes, n)
                            && let Some(to) = tunnel.endpoint()
                        {
                            _ = socket.poll_send_to(&s.bytes[..n], aim(to), cx);
                        }
                        s.set(0);
                    });
                    Poll::Ready(())
                })
                .await;
            }
            Either3::Second(()) => tunnel.want(now()),
            Either3::Third(()) => {}
        }
        yield_now().await;
    }
}

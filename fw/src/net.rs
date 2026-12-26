//! Radio, network, network time, SSH, and what the interface and Rune apps
//! fetch.
//!
//! The radio is off, and nothing is sent, until somebody asks. It joins only
//! the network that the owner has named: in the settings (`hand_system::nets`
//! keeps those, and decides) or on the console, which forgets name and
//! password with the next start.
use crate::{card, dice, live, memory, parts};
use core::sync::atomic::{AtomicBool, Ordering};
use embassy_executor::Spawner;
use embassy_futures::select::{Either, Either3, select, select3};
use embassy_net::{
    Ipv4Address, Stack, StackResources,
    dns::DnsSocket,
    tcp::TcpSocket,
    tcp::client::{TcpClient, TcpClientState},
    udp::{PacketMetadata, UdpSocket},
};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel, once_lock::OnceLock};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_hal::{
    peripherals::{BT, WIFI},
    rng::{Rng, Trng},
};
use esp_radio::{
    ble::controller::BleConnector,
    wifi::{
        AuthenticationMethod, AuthenticationMethodConfig, Config as WifiConfig, ConnectionError, ControllerConfig,
        DisconnectReason, Interface, PowerSaveMode, WifiController,
        scan::{ScanConfig, ScanTypeConfig},
        sta::StationConfig,
    },
};
use hand_net::http::{self, Buffers};
#[cfg(feature = "tls")]
use hand_net::tls::{Clock, Crypto, Entropy, Tls};
use hand_net::{
    sntp,
    wifi::{Offers, Seen, Ssid},
};
use hand_ssh::{Client, Config, Memory};
use hand_system::{
    fetch,
    nets::{self, Do, News, Order, Report, Trouble, Wanted},
};
use static_cell::StaticCell;

/// The name of a network is at most 32 bytes long, a password 64.
pub struct Network {
    pub name: heapless::String<32>,
    pub password: heapless::String<64>,
}

pub enum Ask {
    /// Join this network, and again whenever it is lost.
    Join(Network),
    /// Leave it, and forget it.
    Leave,
    /// Look for networks so many times.
    Scan(u32),
    /// Start the Bluetooth controller. It stays silent: nobody advertises.
    Bluetooth,
    /// Speak SSH with this host as far as its key.
    Ssh(Ipv4Address),
    Off,
}
pub static ASK: Channel<CriticalSectionRawMutex, Ask, 2> = Channel::new();

/// Address, names, one connection for what is fetched, SSH, and the time.
/// 4 KB, in PSRAM: it is not asked for much, and internal memory is short.
const SOCKETS: usize = 5;

/// Between the interface and [`fetch::run`]. 73 KB, in PSRAM.
pub type Line = fetch::Line<CriticalSectionRawMutex>;
pub static LINE: OnceLock<&'static Line> = OnceLock::new();

/// Between the settings and this radio, in PSRAM too.
pub type Nets = nets::Line<CriticalSectionRawMutex>;
pub static NETS: OnceLock<&'static Nets> = OnceLock::new();

/// The radio runs, for whatever.
static RADIO: AtomicBool = AtomicBool::new(false);

#[cfg(feature = "doze")]
pub fn has_radio() -> bool {
    RADIO.load(Ordering::Relaxed)
}

/// Switches the radio off and waits until it is, but not for ever.
pub async fn hush() {
    let done = async {
        while let (true, Some(line)) = (RADIO.load(Ordering::Relaxed), NETS.try_get()) {
            // Nobody reads the answers any more, and there must be room.
            line.reports.clear();
            _ = line.orders.try_send(Order { id: 0, what: Do::Off });
            Timer::after_millis(100).await;
        }
    };
    if with_timeout(Duration::from_secs(5), done).await.is_err() {
        println!("hand_error the radio does not end");
    }
}

static ONLINE: AtomicBool = AtomicBool::new(false);

/// The owner's network is there, and has given us an address.
pub fn is_online() -> bool {
    ONLINE.load(Ordering::Relaxed)
}

/// After a network was not found, or was lost.
const AGAIN: Duration = Duration::from_secs(20);

/// What to do next: from the console, or from the settings.
enum Next {
    Ask(Ask),
    Order(Order),
}

async fn next() -> Next {
    let Some(line) = NETS.try_get() else { return Next::Ask(ASK.receive().await) };
    match select(ASK.receive(), line.orders.receive()).await {
        Either::First(a) => Next::Ask(a),
        Either::Second(o) => Next::Order(o),
    }
}

async fn tell(id: u8, news: News) {
    let Some(line) = NETS.try_get() else { return };
    line.reports.send(Report { id, news }).await;
    crate::input::send(crate::input::What::Services).await;
}

/// Who wanted the network that we are in.
#[derive(Clone, Copy, PartialEq)]
enum Joined {
    No,
    Console,
    Settings,
}

pub async fn run(spawner: Spawner, mut wifi: WIFI<'static>, bt: BT<'static>) {
    spawner.spawn(memory::far(memory::far_away(card::desk())).unwrap());
    #[cfg(not(feature = "release"))]
    spawner.spawn(memory::far(memory::far_away(crate::put::serve())).unwrap());
    let mut stack = None;
    loop {
        // Nothing runs, and nothing costs current, until somebody asks.
        let first = next().await;
        if let Next::Order(Order { id, what: Do::Off | Do::Leave }) = first {
            tell(id, News::Done).await;
            continue;
        }
        let start = Instant::now();
        // Fewer buffers that are always there: 6 KB less.
        let config = ControllerConfig::default().with_static_rx_buf_num(6);
        let mut radio = match WifiController::new(wifi.reborrow(), config) {
            Ok(r) => r,
            Err(e) => {
                println!("hand_radio {e:?}");
                if let Next::Order(o) = first {
                    tell(o.id, News::Failed(Trouble::Other)).await;
                }
                continue;
            }
        };
        RADIO.store(true, Ordering::Relaxed);
        // In a network it sleeps between the beacons, of which there are some
        // ten a second. Reckoned, the device then takes 66 mA instead of 151.
        // What the network sends us may come some beacons later.
        if let Err(e) = radio.set_power_saving(PowerSaveMode::Minimum) {
            println!("hand_radio does not save power: {e:?}");
        }
        println!("hand_radio wifi started_ms={}", start.elapsed().as_millis());
        let stack = *stack.get_or_insert_with(|| {
            let seed = u64::from(Rng::new().random()) << 32 | u64::from(Rng::new().random());
            let config = embassy_net::Config::dhcpv4(Default::default());
            let (stack, runner) =
                embassy_net::new(Interface::station(), config, memory::place(StackResources::<SOCKETS>::new), seed);
            spawner.spawn(carry(runner).unwrap());
            spawner.spawn(memory::far(memory::far_away(watch(stack))).unwrap());
            spawner.spawn(memory::far(memory::far_away(keep_time(stack))).unwrap());
            stack
        });
        let mut bluetooth = None;
        let mut joined = Joined::No;
        let mut again = Instant::MAX;
        let mut todo = Some(first);
        loop {
            let Some(now) = todo.take() else {
                let lost = async {
                    if joined != Joined::No && again == Instant::MAX {
                        _ = radio.wait_for_disconnect_async().await;
                    } else {
                        core::future::pending::<()>().await;
                    }
                };
                match select3(next(), lost, Timer::at(again)).await {
                    Either3::First(n) => todo = Some(n),
                    Either3::Second(()) => {
                        println!("hand_net lost");
                        if joined == Joined::Settings {
                            joined = Joined::No;
                            tell(0, News::Lost).await;
                        } else {
                            again = Instant::now() + AGAIN;
                        }
                    }
                    Either3::Third(()) => again = connect(&mut radio).await,
                }
                continue;
            };
            let ask = match now {
                Next::Ask(a) => a,
                Next::Order(Order { id, what: Do::Off }) => {
                    joined = Joined::No;
                    tell(id, News::Done).await;
                    break;
                }
                Next::Order(Order { id, what }) => {
                    let looks = matches!(what, Do::Look);
                    if !looks {
                        (joined, again) = (Joined::No, Instant::MAX);
                    }
                    let work = async {
                        match what {
                            Do::Look => look(&mut radio).await,
                            Do::Join(w) => join(&mut radio, stack, &w).await,
                            Do::Leave | Do::Off => {
                                leave(&mut radio, stack).await;
                                News::Done
                            }
                        }
                    };
                    // The next order makes this one pointless.
                    let another = async {
                        match NETS.try_get() {
                            Some(l) => l.orders.ready_to_receive().await,
                            None => core::future::pending().await,
                        }
                    };
                    let done = match select(another, work).await {
                        Either::First(()) => None,
                        Either::Second(news) => Some(news),
                    };
                    match done {
                        None if looks => {}
                        None => leave(&mut radio, stack).await,
                        Some(news) => {
                            if matches!(news, News::Joined) {
                                joined = Joined::Settings;
                                fetch_things(spawner, stack);
                            }
                            tell(id, news).await;
                        }
                    }
                    continue;
                }
            };
            match ask {
                Ask::Join(_) if joined == Joined::Settings => println!("hand_error the settings have joined a network"),
                Ask::Join(n) => {
                    if joined != Joined::No {
                        _ = radio.disconnect_async().await;
                    }
                    let known = choose(&mut radio, n.name.as_bytes(), &n.password);
                    joined = if known { Joined::Console } else { Joined::No };
                    again = if known { connect(&mut radio).await } else { Instant::MAX };
                    if known {
                        fetch_things(spawner, stack);
                    }
                }
                Ask::Leave if joined == Joined::Settings => println!("hand_error switch it off in the settings"),
                Ask::Leave => {
                    if core::mem::replace(&mut joined, Joined::No) != Joined::No {
                        leave(&mut radio, stack).await;
                    }
                    again = Instant::MAX;
                }
                Ask::Scan(n) => scan(&mut radio, n).await,
                Ask::Bluetooth if bluetooth.is_none() => {
                    let start = Instant::now();
                    // SAFETY: only one connector exists at a time: `bluetooth`
                    // is empty here, and it is dropped before the next round.
                    let device = unsafe { bt.clone_unchecked() };
                    match BleConnector::new(device, Default::default()) {
                        Ok(b) => {
                            bluetooth = Some(b);
                            println!("hand_radio bluetooth started_ms={}", start.elapsed().as_millis());
                        }
                        Err(e) => println!("hand_radio bluetooth {e:?}"),
                    }
                }
                Ask::Bluetooth => {}
                Ask::Ssh(host) => ssh(stack, host).await,
                Ask::Off => break,
            }
            println!("hand_done");
        }
        drop(bluetooth);
        drop(radio);
        RADIO.store(false, Ordering::Relaxed);
        println!("hand_radio off");
        println!("hand_done");
        if joined == Joined::Settings {
            // Switched off from the console, but the settings want it.
            tell(0, News::Lost).await;
        }
    }
}

#[embassy_executor::task]
async fn carry(mut runner: embassy_net::Runner<'static, Interface>) {
    runner.run().await
}

/// Tells the radio which network the owner wants.
fn choose(radio: &mut WifiController<'_>, name: &[u8], password: &str) -> bool {
    let (Ok(name), Ok(secret)) = (name.try_into(), password.try_into()) else {
        println!("hand_net this cannot be a network");
        return false;
    };
    // The least that is accepted. The driver cannot do WPA3.
    let how = if password.is_empty() {
        AuthenticationMethodConfig::Open
    } else {
        AuthenticationMethodConfig::Wpa2Personal(secret)
    };
    let config = StationConfig::default().with_ssid(name).with_authentication(how);
    let done = radio.set_config(&WifiConfig::Station(config));
    if let Err(e) = &done {
        println!("hand_net {e:?}");
    }
    done.is_ok()
}

/// Listens on each channel for a little longer than the pause between two
/// beacons. Nothing is sent, unlike in an active scan.
const LISTEN: esp_hal::time::Duration = esp_hal::time::Duration::from_millis(120);

async fn look(radio: &mut WifiController<'_>) -> News {
    let start = Instant::now();
    let how = ScanConfig::default().with_scan_type(ScanTypeConfig::Passive(LISTEN)).with_max(2 * nets::FOUND);
    let found = match radio.scan_async(&how).await {
        Ok(f) => f,
        Err(e) => {
            println!("hand_scan {e:?}");
            return News::Failed(Trouble::Other);
        }
    };
    println!("hand_scan networks={} ms={}", found.len(), start.elapsed().as_millis());
    let mut list = [None; nets::FOUND];
    // The strongest come first, and those without a name are of no use.
    let named = found.iter().filter_map(|n| {
        let offers = n.auth_method.map_or(Offers::Broken, offers);
        Some(Seen { ssid: Ssid::new(n.ssid.as_bytes()).ok()?, offers, signal: n.signal_strength })
    });
    list.iter_mut().zip(named).for_each(|(to, s)| *to = Some(s));
    News::Seen(list)
}

fn offers(m: AuthenticationMethod) -> Offers {
    use AuthenticationMethod as M;
    match m {
        M::None => Offers::Open,
        M::Wpa2Personal | M::WpaWpa2Personal => Offers::Wpa2,
        M::Wpa2Wpa3Personal | M::Wpa3ExtPskMixed => Offers::Wpa2Wpa3,
        // OWE is the part of WPA3 for networks without a password.
        M::Wpa3Personal | M::Wpa3ExtPsk | M::Owe => Offers::Wpa3,
        M::Wep | M::Wpa | M::WapiPersonal => Offers::Broken,
        _ => Offers::Enterprise,
    }
}

/// Leaves whatever there is. The next network must not begin with the address
/// of this one.
async fn leave(radio: &mut WifiController<'_>, stack: Stack<'static>) {
    const LIMIT: Duration = Duration::from_secs(3);
    _ = with_timeout(LIMIT, radio.disconnect_async()).await;
    _ = radio.set_config(&WifiConfig::Station(StationConfig::default()));
    _ = with_timeout(LIMIT, stack.wait_config_down()).await;
}

/// Joins what the owner has chosen in the settings, once.
async fn join(radio: &mut WifiController<'_>, stack: Stack<'static>, w: &Wanted) -> News {
    leave(radio, stack).await;
    if !choose(radio, w.ssid.bytes(), w.password.as_ref().map_or("", |p| p.as_str())) {
        return News::Failed(Trouble::Other);
    }
    let start = Instant::now();
    let done = with_timeout(Duration::from_secs(20), radio.connect_async()).await;
    let why = match done {
        Ok(Ok(_)) => None,
        // Only the reason: the rest names the network.
        Ok(Err(ConnectionError::Failed(info))) => {
            println!("hand_net refused {:?}", info.reason);
            Some(trouble(info.reason))
        }
        _ => Some(Trouble::Other),
    };
    println!("hand_net joined={} ms={}", why.is_none(), start.elapsed().as_millis());
    if let Some(why) = why {
        leave(radio, stack).await;
        return News::Failed(why);
    }
    if with_timeout(Duration::from_secs(15), stack.wait_config_up()).await.is_err() {
        println!("hand_net no address");
        leave(radio, stack).await;
        return News::Failed(Trouble::NoAddress);
    }
    News::Joined
}

fn trouble(r: DisconnectReason) -> Trouble {
    use DisconnectReason as R;
    match r {
        // With a wrong password the keys do not fit, and one side goes silent.
        R::FourWayHandshakeTimeout | R::HandshakeTimeout | R::MicFailure | R::AuthenticationFailed => Trouble::Password,
        R::NoAccessPointFound
        | R::NoAccessPointFoundWithCompatibleSecurity
        | R::NoAccessPointFoundInAuthmodeThreshold
        | R::NoAccessPointFoundInRssiThreshold
        | R::BeaconTimeout => Trouble::Gone,
        _ => Trouble::Other,
    }
}

/// Tries once. Returns when to try again.
async fn connect(radio: &mut WifiController<'_>) -> Instant {
    let start = Instant::now();
    let done = radio.connect_async().await;
    // The error names the network, so it is not printed.
    println!("hand_net joined={} ms={}", done.is_ok(), start.elapsed().as_millis());
    if done.is_ok() { Instant::MAX } else { Instant::now() + AGAIN }
}

/// Knows whether there is an address, and tells the interface.
async fn watch(stack: Stack<'static>) {
    loop {
        stack.wait_config_up().await;
        ONLINE.store(true, Ordering::Relaxed);
        println!("hand_net online");
        crate::input::send(crate::input::What::Services).await;
        stack.wait_config_down().await;
        ONLINE.store(false, Ordering::Relaxed);
        println!("hand_net offline");
        crate::input::send(crate::input::What::Services).await;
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

struct Marks;

impl hand_vault::Random for Marks {
    fn fill(&mut self, out: &mut [u8]) -> Result<(), hand_vault::NoRandom> {
        if !parts::has(parts::DICE) {
            return Err(hand_vault::NoRandom);
        }
        dice::fill(out);
        Ok(())
    }
}

/// Asks one server of the list for the time.
async fn ask_time(stack: Stack<'static>, server: &str) -> Result<sntp::Time, sntp::Error> {
    let names = stack.dns_query(server, embassy_net::dns::DnsQueryType::A);
    let names = with_timeout(Duration::from_secs(5), names).await.map_err(|_| sntp::Error::Timeout)?;
    let address = names.ok().and_then(|n| n.first().copied()).ok_or(sntp::Error::Socket)?;
    let (mut rx_meta, mut tx_meta) = ([PacketMetadata::EMPTY; 2], [PacketMetadata::EMPTY; 1]);
    let (mut rx, mut tx) = ([0; 160], [0; 64]);
    let mut socket = UdpSocket::new(stack, &mut rx_meta, &mut rx, &mut tx_meta, &mut tx);
    socket.bind(0).map_err(|_| sntp::Error::Socket)?;
    sntp::ask(&mut Server(socket, (address, sntp::PORT).into()), &mut Marks).await
}

/// Keeps the clock right while there is a network, unless the owner sets it.
/// `sntp` says how often a server may be asked.
async fn keep_time(stack: Stack<'static>) {
    let (mut failed, mut from) = (0u32, 0);
    let mut due = Instant::MIN;
    loop {
        stack.wait_config_up().await;
        if !live::wants_network_time() {
            live::NET_CLOCK.wait().await;
            continue;
        }
        if due > Instant::now() {
            select(live::NET_CLOCK.wait(), Timer::at(due)).await;
            continue;
        }
        let mut times = heapless::Vec::<sntp::Time, 3>::new();
        let mut last = None;
        // Three, so that one that is wrong is outvoted; others each time.
        for i in 0..3 {
            match ask_time(stack, sntp::DEFAULT[(from + i) % sntp::DEFAULT.len()]).await {
                Ok(t) => _ = times.push(t),
                Err(e) => last = Some(e),
            }
        }
        from += 1;
        let refused = last == Some(sntp::Error::Refused);
        let last = match sntp::agree(&times) {
            Ok(t) => {
                let taken = live::set_network_time(&t);
                println!("hand_time network answers={} doubt_ms={} taken={taken}", times.len(), t.doubt_us / 1000);
                refused.then_some(sntp::Error::Refused)
            }
            Err(e) => {
                println!("hand_time network answers={} {e:?} {last:?}", times.len());
                last.or(Some(e))
            }
        };
        failed = if last.is_none() { 0 } else { failed.saturating_add(1) };
        due = Instant::now() + Duration::from_secs(sntp::wait(last, failed, Rng::new().random()).into());
    }
}

/// For keys of https. Numbers that somebody could guess would be worse than
/// no encryption, because nobody would notice.
#[cfg(feature = "tls")]
struct Secrets;

#[cfg(feature = "tls")]
impl Entropy for Secrets {
    fn fill(&self, out: &mut [u8]) -> Result<(), hand_vault::NoRandom> {
        if !parts::has(parts::DICE) {
            return Err(hand_vault::NoRandom);
        }
        dice::fill(out);
        Ok(())
    }
}

/// Without a clock no certificate can be checked, and https is refused.
#[cfg(feature = "tls")]
struct Today;

#[cfg(feature = "tls")]
impl Clock for Today {
    fn unix(&self) -> Option<u64> {
        live::unix().and_then(|s| s.try_into().ok())
    }
}

#[cfg(feature = "tls")]
static CRYPTO: Crypto = Crypto::new(&Secrets);
#[cfg(feature = "tls")]
static TODAY: Today = Today;

/// What a connection with https may need of the heap in internal memory.
/// Without it the whole device would stop.
const TLS_HEAP: usize = 28 * 1024;

/// Opens connections only while there is memory for them.
struct Careful(TcpClient<'static, 1, 2048, 8192>);

/// So that "too little memory" does not look like a fault of the network.
#[derive(Debug)]
enum Fault {
    Memory,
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
            Self::Memory => embedded_io_async::ErrorKind::OutOfMemory,
            Self::Net(e) => e.kind(),
        }
    }
}

struct Connection<'a>(embassy_net::tcp::client::TcpConnection<'a, 1, 2048, 8192>);

impl embedded_io_async::ErrorType for Connection<'_> {
    type Error = Fault;
}

impl embedded_io_async::Read for Connection<'_> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Fault> {
        self.0.read(buf).await.map_err(Fault::Net)
    }
}

impl embedded_io_async::Write for Connection<'_> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, Fault> {
        self.0.write(buf).await.map_err(Fault::Net)
    }

    async fn flush(&mut self) -> Result<(), Fault> {
        self.0.flush().await.map_err(Fault::Net)
    }
}

impl embedded_nal_async::TcpConnect for Careful {
    type Error = Fault;
    type Connection<'a> = Connection<'a>;

    async fn connect<'a>(&'a self, to: core::net::SocketAddr) -> Result<Connection<'a>, Fault> {
        // A tone or a sentence ends for it; music and alarms do not.
        let enough = crate::sound::make_room(TLS_HEAP).await;
        println!("hand_net connects, heap free={}", esp_alloc::HEAP.free());
        if !enough {
            println!("hand_error too little memory for a connection");
            return Err(Fault::Memory);
        }
        self.0.connect(to).await.map(Connection).map_err(Fault::Net)
    }
}

/// Starts the task that fetches, once. Everything large goes to PSRAM.
fn fetch_things(spawner: Spawner, stack: Stack<'static>) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    let Some(line) = LINE.try_get().filter(|_| !STARTED.swap(true, Ordering::Relaxed)) else { return };
    #[cfg(feature = "tls")]
    let tls = match Tls::new(&CRYPTO, &TODAY, &[]) {
        Ok(t) => memory::place(|| t),
        Err(e) => return println!("hand_error https {e:?}"),
    };
    let state = memory::place(TcpClientState::<1, 2048, 8192>::new);
    let tcp = memory::place(|| Careful(TcpClient::new(stack, state)));
    let dns = memory::place(|| DnsSocket::new(stack));
    let buffers = memory::place(Buffers::new);
    #[cfg(feature = "tls")]
    let client = memory::place(|| http::Client::new(tcp, dns, tls, buffers));
    #[cfg(not(feature = "tls"))]
    let client = memory::place(|| http::Client::plain(tcp, dns, buffers));
    let work = async {
        fetch::run(line, client, || memory::lend()?.maps()).await;
    };
    println!("hand_net fetching takes {} bytes", size_of_val(&work));
    spawner.spawn(memory::far(memory::far_away(work)).unwrap());
}

/// Counts networks. Their names say where we are, so they are not printed.
async fn scan(radio: &mut WifiController<'_>, times: u32) {
    for _ in 0..times {
        let start = Instant::now();
        match radio.scan_async(&ScanConfig::default()).await {
            Ok(found) => {
                let best = found.iter().map(|n| n.signal_strength).max();
                println!("hand_scan networks={} best_dbm={best:?} ms={}", found.len(), start.elapsed().as_millis());
            }
            Err(e) => println!("hand_scan {e:?}"),
        }
        println!("hand_heap used={} free={}", esp_alloc::HEAP.used(), esp_alloc::HEAP.free());
    }
}

struct Now;

impl hand_ssh::Time for Now {
    fn now(&self) -> u64 {
        Instant::now().as_millis()
    }
    async fn sleep(&self, ms: u64) {
        Timer::after_millis(ms).await;
    }
}

/// The generator gives true random numbers only while the radio runs.
struct Dice;

impl hand_ssh::Random for Dice {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), hand_ssh::RandomError> {
        Trng::try_new().map_err(|_| hand_ssh::random_failed())?.read(buf);
        Ok(())
    }
}

async fn ssh(stack: Stack<'static>, host: Ipv4Address) {
    static BUFFERS: StaticCell<&'static mut [[u8; 8192]; 5]> = StaticCell::new();
    if !stack.is_link_up() {
        println!("hand_ssh no network");
        return;
    }
    // Once per start is enough for a proof.
    let Some(all) = BUFFERS.try_init_with(|| memory::psram().write([[0; 8192]; 5])) else { return };
    let [rx, tx, input, output, window] = &mut **all;
    let mut socket = TcpSocket::new(stack, rx, tx);
    socket.set_timeout(Some(Duration::from_secs(10)));
    if let Err(e) = socket.connect((host, 22)).await {
        println!("hand_ssh {e:?}");
        return;
    }
    let mut dice = Dice;
    let memory = Memory { input, output, window };
    match Client::new(socket.split(), Now, &mut dice, memory, Config::new("host", 22, "nobody")) {
        Ok(mut client) => match select(client.next(), Timer::after_secs(20)).await {
            Either::First(e) => println!("hand_ssh {e:?}"),
            Either::Second(()) => println!("hand_ssh silent"),
        },
        Err(e) => println!("hand_ssh {e:?}"),
    }
}

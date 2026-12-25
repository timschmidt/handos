//! Radio, network, SSH, and what the interface and Rune apps fetch.
//!
//! The radio is off, and nothing is sent, until somebody asks. It joins only
//! the network that the owner has named, and forgets name and password with
//! the next start.
use crate::{card, memory};
#[cfg(feature = "tls")]
use crate::{dice, live, parts};
use core::sync::atomic::{AtomicBool, Ordering};
use embassy_executor::Spawner;
use embassy_futures::select::{Either, Either3, select, select3};
use embassy_net::{
    Ipv4Address, Stack, StackResources,
    dns::DnsSocket,
    tcp::TcpSocket,
    tcp::client::{TcpClient, TcpClientState},
};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel, once_lock::OnceLock};
use embassy_time::{Duration, Instant, Timer};
use esp_hal::{
    peripherals::{BT, WIFI},
    rng::{Rng, Trng},
};
use esp_radio::{
    ble::controller::BleConnector,
    wifi::{
        AuthenticationMethodConfig, Config as WifiConfig, ControllerConfig, Interface, WifiController,
        scan::ScanConfig, sta::StationConfig,
    },
};
use hand_net::http::{self, Buffers};
#[cfg(feature = "tls")]
use hand_net::tls::{Clock, Crypto, Entropy, Tls};
use hand_ssh::{Client, Config, Memory};
use hand_system::fetch;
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

static SOCKETS: StaticCell<StackResources<4>> = StaticCell::new();

/// Between the interface and [`fetch::run`]. 73 KB, in PSRAM.
pub type Line = fetch::Line<CriticalSectionRawMutex>;
pub static LINE: OnceLock<&'static Line> = OnceLock::new();

static ONLINE: AtomicBool = AtomicBool::new(false);

/// The owner's network is there, and has given us an address.
pub fn is_online() -> bool {
    ONLINE.load(Ordering::Relaxed)
}

/// After a network was not found, or was lost.
const AGAIN: Duration = Duration::from_secs(20);

pub async fn run(spawner: Spawner, mut wifi: WIFI<'static>, bt: BT<'static>) {
    spawner.spawn(memory::far(memory::far_away(card::desk())).unwrap());
    let mut stack = None;
    loop {
        // Nothing runs, and nothing costs current, until somebody asks.
        let first = ASK.receive().await;
        let start = Instant::now();
        // Fewer buffers that are always there: 6 KB less.
        let config = ControllerConfig::default().with_static_rx_buf_num(6);
        let mut radio = match WifiController::new(wifi.reborrow(), config) {
            Ok(r) => r,
            Err(e) => {
                println!("hand_radio {e:?}");
                continue;
            }
        };
        println!("hand_radio wifi started_ms={}", start.elapsed().as_millis());
        let stack = *stack.get_or_insert_with(|| {
            let seed = u64::from(Rng::new().random()) << 32 | u64::from(Rng::new().random());
            let config = embassy_net::Config::dhcpv4(Default::default());
            let (stack, runner) =
                embassy_net::new(Interface::station(), config, SOCKETS.init(StackResources::new()), seed);
            spawner.spawn(carry(runner).unwrap());
            spawner.spawn(watch(stack).unwrap());
            stack
        });
        let mut bluetooth = None;
        let mut joined = false;
        let mut again = Instant::MAX;
        let mut ask = Some(first);
        loop {
            let Some(now) = ask.take() else {
                let lost = async {
                    if joined && again == Instant::MAX {
                        _ = radio.wait_for_disconnect_async().await;
                    } else {
                        core::future::pending::<()>().await;
                    }
                };
                match select3(ASK.receive(), lost, Timer::at(again)).await {
                    Either3::First(a) => ask = Some(a),
                    Either3::Second(()) => {
                        println!("hand_net lost");
                        again = Instant::now() + AGAIN;
                    }
                    Either3::Third(()) => again = connect(&mut radio).await,
                }
                continue;
            };
            match now {
                Ask::Join(n) => {
                    if joined {
                        _ = radio.disconnect_async().await;
                    }
                    joined = choose(&mut radio, &n);
                    again = if joined { connect(&mut radio).await } else { Instant::MAX };
                    if joined {
                        fetch_things(spawner, stack);
                    }
                }
                Ask::Leave => {
                    if core::mem::take(&mut joined) {
                        _ = radio.disconnect_async().await;
                        _ = radio.set_config(&WifiConfig::Station(StationConfig::default()));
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
        println!("hand_radio off");
        println!("hand_done");
    }
}

#[embassy_executor::task]
async fn carry(mut runner: embassy_net::Runner<'static, Interface>) {
    runner.run().await
}

/// Tells the radio which network the owner wants.
fn choose(radio: &mut WifiController<'_>, n: &Network) -> bool {
    let (Ok(name), Ok(password)) = (n.name.as_str().try_into(), n.password.as_str().try_into()) else {
        println!("hand_net this cannot be a network");
        return false;
    };
    let how = if n.password.is_empty() {
        AuthenticationMethodConfig::Open
    } else {
        AuthenticationMethodConfig::Wpa2Personal(password)
    };
    let config = StationConfig::default().with_ssid(name).with_authentication(how);
    let done = radio.set_config(&WifiConfig::Station(config));
    if let Err(e) = &done {
        println!("hand_net {e:?}");
    }
    done.is_ok()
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
#[embassy_executor::task]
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

impl embedded_nal_async::TcpConnect for Careful {
    type Error = embassy_net::tcp::Error;
    type Connection<'a> = embassy_net::tcp::client::TcpConnection<'a, 1, 2048, 8192>;

    async fn connect<'a>(&'a self, to: core::net::SocketAddr) -> Result<Self::Connection<'a>, Self::Error> {
        let free = esp_alloc::HEAP.free();
        println!("hand_net connects, heap free={free}");
        if free < TLS_HEAP {
            println!("hand_error too little memory for a connection");
            return Err(embassy_net::tcp::Error::ConnectionReset);
        }
        self.0.connect(to).await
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

//! Radio, network and SSH. So far a proof that they fit together: it only
//! looks for networks, since it knows no name and no password.
use crate::memory;
use embassy_executor::Spawner;
use embassy_futures::select::{Either, select};
use embassy_net::{Ipv4Address, Stack, StackResources, tcp::TcpSocket};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
use embassy_time::{Duration, Instant, Timer};
use esp_hal::{
    peripherals::{BT, WIFI},
    rng::{Rng, Trng},
};
use esp_println::println;
use esp_radio::{
    ble::controller::BleConnector,
    wifi::{ControllerConfig, Interface, WifiController, scan::ScanConfig},
};
use hand_ssh::{Client, Config, Memory};
use static_cell::StaticCell;

pub enum Ask {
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

#[embassy_executor::task]
pub async fn run(spawner: Spawner, mut wifi: WIFI<'static>, bt: BT<'static>) {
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
            stack
        });
        let mut bluetooth = None;
        let mut ask = Some(first);
        while let Some(now) = ask {
            match now {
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
            ask = Some(ASK.receive().await);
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

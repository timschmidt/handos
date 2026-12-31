//! The two network stacks, and the tunnel between them: `hand_system::tunnel`
//! with this device's radio and memory. All of it runs in the network's thread.
use crate::{dice, memory, net};
use embassy_executor::Spawner;
use embassy_net::{ConfigV4, Runner, Stack, StackResources};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex as Cs, once_lock::OnceLock};
use esp_radio::wifi::Interface;
use hand_system::{
    online::Online,
    tunnel::{self, Pipe, Room},
    vpn::line::{self, Way, Wish},
};

/// Between the interface and the tunnel, in PSRAM. Without an interface that
/// says what the owner wants there is no tunnel.
pub type Line = line::Line<Cs>;
pub static LINE: OnceLock<&'static Line> = OnceLock::new();

pub type Ways = tunnel::Ways<'static, Cs>;
type Port = tunnel::Port<'static, Cs, Interface>;

/// Something can be reached: whoever wants to connect waits here.
pub static OPEN: Online<Cs> = Online::new();

/// Names, one connection for what is fetched, one for the terminal,
/// one for messages and the time; in the first stack also the tunnel's own, and
/// the address is asked for only there.
const SOCKETS: usize = 7;

/// Makes both stacks, once. The one of the Wi-Fi waits for an address.
pub fn begin(spawner: Spawner, seed: u64) -> Ways {
    let line = *LINE.get_or_init(|| {
        let line = memory::place(Line::new);
        line.wish(Wish::Off);
        line
    });
    let pipe: &Pipe = memory::place(Pipe::new);
    let radio = Port::Radio(Interface::station(), line);
    let sockets = memory::place(StackResources::<SOCKETS>::new);
    let near = plug(spawner, radio, ConfigV4::Dhcp(Default::default()), sockets, seed);
    let sockets = memory::place(StackResources::<{ SOCKETS - 2 }>::new);
    let far = plug(spawner, Port::Tunnel(pipe), ConfigV4::None, sockets, !seed);
    let ways = Ways { near, far, line, open: &OPEN };
    let room = memory::place(Room::new);
    let work = async move {
        tunnel::run(ways, &net::ONLINE, pipe, room, dice::fill).await;
    };
    spawner.spawn(memory::far(memory::far_away(work)).unwrap());
    ways
}

fn plug<const N: usize>(
    spawner: Spawner,
    port: Port,
    ipv4: ConfigV4,
    resources: &'static mut StackResources<N>,
    seed: u64,
) -> Stack<'static> {
    let mut config = embassy_net::Config::default();
    config.ipv4 = ipv4;
    let (stack, runner) = embassy_net::new(port, config, resources, seed);
    spawner.spawn(carry(runner).unwrap());
    stack
}

#[embassy_executor::task(pool_size = 2)]
async fn carry(mut runner: Runner<'static, Port>) {
    runner.run().await
}

/// How it is, without where it leads.
pub fn report() {
    let Some(line) = LINE.try_get() else { return };
    let t = line.told();
    let way = match t.way {
        Way::Off => "off",
        Way::Offline => "offline",
        Way::NoName => "no_name",
        Way::Trying => "trying",
        Way::Up => "up",
        Way::Silent => "silent",
    };
    let (shut, open, (came, went), held) = (line.is_shut(), OPEN.is_up(), t.bytes, t.held);
    println!("hand_vpn way={way} shut={shut} open={open} came={came} went={went} held={held}");
}

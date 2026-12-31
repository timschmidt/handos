//! The way of SSH through the firmware's network stack: the wire between the
//! two threads, and a socket. At the other end of the cable is a computer that
//! says back what it hears.

mod cable;

use cable::{Tasks, cable, until};
use embassy_futures::{join::join, select::select, yield_now};
use embassy_net::driver::Driver;
use embassy_net::tcp::TcpSocket;
use embassy_net::{Config, ConfigV4, Ipv4Address, Ipv4Cidr, Runner, Stack, StackResources, StaticConfigV4};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex as Cs, signal::Signal};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use embedded_io_async::{Read, Write};
use hand_rns::stamp::{Job, STAMP, Search, Work};
use hand_system::online::Online;
use hand_system::post::{self, Account, Way, Worker};
use hand_system::sockets::{Buffers, serve};
use hand_system::ssh::Dial;
use hand_system::tunnel::{self, Pipe, Port, Room, Ways};
use hand_system::vpn::line::{Line, Wish};
use hand_system::wire::Wire;
use std::cell::{Cell, RefCell};

/// A third of it must be more than a second: the stack that answers here does
/// not do so more often to a question whether it is still there.
const PATIENCE: Duration = Duration::from_millis(3300);

fn address(last: u8) -> ConfigV4 {
    let address = Ipv4Cidr::new(Ipv4Address::new(192, 0, 2, last), 24);
    ConfigV4::Static(StaticConfigV4 { address, gateway: None, dns_servers: Default::default() })
}

fn plug<D: Driver>(card: D, ipv4: ConfigV4) -> (Stack<'static>, Runner<'static, D>) {
    let mut config = Config::default();
    config.ipv4 = ipv4;
    embassy_net::new(card, config, new(StackResources::<4>::new()), 1)
}

fn new<T>(t: T) -> &'static mut T {
    Box::leak(Box::new(t))
}

/// Answers on port 22, one connection after the other, and notes what it hears.
/// Two of these do as a server does: one listens while the other still talks.
async fn answer(stack: Stack<'static>, heard: &RefCell<Vec<Vec<u8>>>) {
    let (mut rx, mut tx) = ([0; 3000], [0; 3000]);
    loop {
        let mut socket = TcpSocket::new(stack, &mut rx, &mut tx);
        socket.accept(22).await.unwrap();
        let i = heard.borrow().len();
        heard.borrow_mut().push(Vec::new());
        let mut buf = [0; 700];
        while let Ok(n @ 1..) = socket.read(&mut buf).await {
            heard.borrow_mut()[i].extend_from_slice(&buf[..n]);
            if socket.write_all(&buf[..n]).await.is_err() {
                break;
            }
        }
        socket.close();
        _ = with_timeout(Duration::from_millis(200), socket.flush()).await;
        socket.abort();
    }
}

/// Runs `test` as the thread of SSH. It gets the wire's end, our stack, and
/// what cuts the cable.
#[track_caller]
fn run(
    test: impl AsyncFnOnce(
        &mut dyn FnMut() -> hand_system::wire::Far<'static, Cs>,
        Stack<'static>,
        &Cell<bool>,
        &RefCell<Vec<Vec<u8>>>,
    ),
) {
    let (near, far) = cable();
    let cut = near.cut.clone();
    let (line, pipe): (&Line<Cs>, &_) = (new(Line::new()), new(Pipe::new()));
    let (stack, mut runner) = plug(Port::Radio(near, line), address(1));
    // There is no tunnel, but everything is made as if there might be one.
    let (inside, mut idle) = plug(Port::<Cs, cable::Card>::Tunnel(pipe), ConfigV4::None);
    let (there, mut its) = plug(far, address(2));
    let (online, open): (&Online<Cs>, &Online<Cs>) = (new(Online::new()), new(Online::new()));
    let (wire, buffers): (&Wire<Cs>, _) = (new(Wire::default()), new(Buffers::default()));
    let ways = Ways { near: stack, far: inside, line, open };
    line.wish(Wish::Off);
    let (heard, done) = (RefCell::new(Vec::new()), Cell::new(false));
    let mut tasks = Tasks::default();
    tasks.add(async { runner.run().await });
    tasks.add(async { its.run().await });
    tasks.add(online.follow(stack, async |_| {}));
    tasks.add(answer(there, &heard));
    tasks.add(answer(there, &heard));
    tasks.add(async { idle.run().await });
    tasks.add(tunnel::run(ways, online, pipe, new(Room::new()), |_| {}));
    tasks.add(serve(wire, ways, buffers, PATIENCE));
    tasks.add(async {
        open.until(true).await;
        test(&mut || wire.far(), stack, &cut, &heard).await;
        done.set(true);
        core::future::pending::<()>().await
    });
    until(&mut tasks, "end of the test", || done.get().then_some(()));
}

const THERE: &str = "192.0.2.2";

/// Says `text` and wants it back.
async fn echo(from: &mut impl Read, to: &mut impl Write, text: &[u8]) {
    to.write_all(text).await.unwrap();
    let mut back = vec![0; text.len()];
    from.read_exact(&mut back).await.unwrap();
    assert_eq!(back, text);
}

#[test]
fn everything_arrives_once_and_in_order() {
    run(async |far, _, _, heard| {
        let mut far = far();
        // Of the first some is left on its way when it is closed: the second
        // must not find it.
        let text: Vec<u8> = (0..300_000u32).map(|i| (i ^ (i >> 7)) as u8).collect();
        for _ in 0..2 {
            let (mut from, mut to) = far.dial(THERE, 22).await.unwrap();
            let mut back = vec![0; text.len()];
            join(async { to.write_all(&text).await.unwrap() }, async { from.read_exact(&mut back).await.unwrap() })
                .await;
            assert!(back == text);
            to.write_all(b"and nobody waits for the answer to this").await.unwrap();
            far.close();
        }
        Timer::after_millis(100).await;
        let heard = heard.borrow();
        assert_eq!(heard.len(), 2);
        assert!(heard.iter().all(|h| h.starts_with(&text) && h.ends_with(b"to this")), "the last words were lost");
    });
}

#[test]
fn who_cannot_be_reached_is_told() {
    run(async |far, stack, _, _| {
        let mut far = far();
        assert!(far.dial(THERE, 23).await.is_none(), "nobody listens there");
        assert!(far.dial("", 22).await.is_none());
        stack.set_config_v4(ConfigV4::None);
        Timer::after_millis(20).await;
        assert!(far.dial(THERE, 22).await.is_none(), "there is no network");
        stack.set_config_v4(address(1));
        Timer::after_millis(20).await;
        let (mut from, mut to) = far.dial(THERE, 22).await.unwrap();
        echo(&mut from, &mut to, b"now").await;
    });
}

/// The owner opens one host, changes their mind and opens another one.
#[test]
fn a_call_that_was_given_up_is_not_answered() {
    run(async |far, _, _, heard| {
        let mut far = far();
        for _ in 0..3 {
            // Nobody has this address, so this would take its time.
            assert!(with_timeout(Duration::from_millis(30), far.dial("192.0.2.9", 22)).await.is_err());
            let (mut from, mut to) = far.dial(THERE, 22).await.unwrap();
            echo(&mut from, &mut to, b"here").await;
            far.close();
        }
        Timer::after_millis(50).await;
        assert_eq!(*heard.borrow(), [b"here"; 3]);
    });
}

/// Comparing the key of a host takes longer than a network may be silent.
#[test]
fn silence_alone_ends_nothing() {
    run(async |far, _, _, _| {
        let mut far = far();
        let (mut from, mut to) = far.dial(THERE, 22).await.unwrap();
        echo(&mut from, &mut to, b"a").await;
        Timer::after(PATIENCE * 3 / 2).await;
        echo(&mut from, &mut to, b"b").await;
    });
}

/// Out of reach of the Wi-Fi: nobody waits for the patience to end.
#[test]
fn a_network_that_goes_ends_it() {
    run(async |far, stack, _, _| {
        let mut far = far();
        let (mut from, mut to) = far.dial(THERE, 22).await.unwrap();
        echo(&mut from, &mut to, b"before").await;
        stack.set_config_v4(ConfigV4::None);
        let read = with_timeout(PATIENCE / 10, from.read(&mut [0; 9])).await;
        assert_eq!(read, Ok(Ok(0)));
        assert!(to.write(b"more").await.is_err());
        far.close();
        assert!(far.dial(THERE, 22).await.is_none());
        stack.set_config_v4(address(1));
        Timer::after_millis(20).await;
        let (mut from, mut to) = far.dial(THERE, 22).await.unwrap();
        echo(&mut from, &mut to, b"again").await;
    });
}

/// A cable is pulled somewhere behind the network that we are in.
#[test]
fn a_dead_line_is_noticed() {
    run(async |far, _, cut, _| {
        let mut far = far();
        let (mut from, mut to) = far.dial(THERE, 22).await.unwrap();
        echo(&mut from, &mut to, b"before").await;
        cut.set(true);
        to.write_all(b"into the void").await.unwrap();
        let read = with_timeout(PATIENCE * 2, from.read(&mut [0; 9])).await;
        assert_eq!(read, Ok(Ok(0)));
        assert!(to.write(b"more").await.is_err());
    });
}

/// Finds stamps at once.
#[derive(Default)]
struct Quick(Signal<Cs, Job>);

impl Worker for Quick {
    fn begin(&self, job: Job) {
        self.0.signal(job);
    }
    async fn found(&self) -> [u8; STAMP] {
        let mut search = Search::from(self.0.wait().await);
        std::iter::repeat_with(|| search.step(10_000)).flatten().next().unwrap()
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

/// The connection to a Reticulum server shares its thread with SSH, where a
/// login reckons for long without giving way. Here even the network waits for
/// it, which on the device has a thread of its own.
#[test]
fn a_login_that_reckons_does_not_end_the_connection_for_messages() {
    run(async |far, _, _, heard| {
        let mut far = far();
        let line: post::Line<Cs> = post::Line::new();
        line.set_world(true, 1_790_000_000, 0);
        line.set_account(Some(&Account {
            server: THERE.into(),
            port: 22,
            secret: [7; 64],
            name: "Anna".into(),
            stamp: None,
            on: true,
            by_itself: false,
            strangers: true,
        }));
        let (worker, mut buffers) = (Quick::default(), Box::new(post::Buffers::new()));
        let dice = |out: &mut [u8]| out.fill(5);
        let login = async {
            // Twice as long as it takes to give a silent connection up.
            for i in 0..40 {
                std::thread::sleep(std::time::Duration::from_millis(150));
                yield_now().await;
                if i == 20 {
                    line.announce();
                }
            }
            Timer::after_millis(200).await;
        };
        let effort = Work::whole(8);
        _ = select(post::run(&line, &mut far, &Now, dice, &worker, effort, &mut buffers), login).await;
        assert_eq!(line.state().0, Way::Open);
        let heard = heard.borrow();
        assert_eq!(heard.len(), 1, "one connection all the time");
        assert!(heard[0].len() > 100, "and the announce went out meanwhile");
    });
}

//! The connection to a Reticulum network, in the thread of the terminal's
//! connections: it reckons as they do, and the two take turns at each packet.
//! Its socket stays with the network's thread. Nothing is printed here that
//! says where the owner goes, who they are there or whom they write to.
use crate::{dice, memory, net, stamp};
use core::cell::Cell;
use core::future::poll_fn;
use core::pin::pin;
use core::sync::atomic::{AtomicU32, Ordering};
use embassy_net::Stack;
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex as Cs, once_lock::OnceLock, signal::Signal};
use embassy_time::{Instant, Timer};
use hand_rns::stamp::{Job, STAMP, Work};
use hand_system::{
    post::{self, Buffers, Told, Way, Worker},
    sockets::{self, Sockets},
    wire,
};

/// Between the interface and the connection. 9 KB, in PSRAM.
pub type Line = post::Line<Cs>;
pub static LINE: OnceLock<&'static Line> = OnceLock::new();

/// Between the connection and its socket. 6 KB, in PSRAM.
static WIRE: OnceLock<&'static wire::Wire<Cs>> = OnceLock::new();
static BUFFERS: Signal<Cs, &'static mut Buffers> = Signal::new();

/// The longest that it has reckoned without giving way to the terminal, in ms.
static LONGEST: AtomicU32 = AtomicU32::new(0);

/// Makes what is needed, on the large stack of the start.
pub fn prepare() {
    _ = LINE.init(memory::place(Line::new));
    _ = WIRE.init(memory::place(wire::Wire::new));
    BUFFERS.signal(memory::place(|| Buffers::NEW));
}

/// For a task of the thread `ssh`. It sleeps until the owner wants a connection.
pub async fn run() {
    let buffers = BUFFERS.wait().await;
    let (Some(line), Some(wire)) = (LINE.try_get(), WIRE.try_get()) else { return };
    let (mut far, worker) = (wire.far(), Stamps(Cell::new(None)));
    let mut work = pin!(post::run(line, &mut far, &Now, dice::fill, &worker, Work::ANNOUNCE, buffers));
    poll_fn(|cx| {
        let start = Instant::now();
        let done = work.as_mut().poll(cx);
        LONGEST.fetch_max(start.elapsed().as_millis() as u32, Ordering::Relaxed);
        done
    })
    .await;
}

/// The part with the socket, for a task of the network's thread.
pub async fn carry(stack: Stack<'static>) {
    let Some(wire) = WIRE.try_get() else { return };
    let buffers = memory::place(sockets::Buffers::new);
    wire::carry(wire, &mut Sockets::new(stack, &net::ONLINE, buffers)).await;
}

pub fn report() {
    let Some(line) = LINE.try_get() else { return };
    let (way, told) = line.state();
    let way = match way {
        Way::Off => "off",
        Way::Offline => "offline",
        Way::Connecting => "connecting",
        Way::Failed => "failed",
        Way::Open => "open",
    };
    let told = match told {
        Told::Nothing => "no",
        Told::Soon => "soon",
        Told::At(_) => "yes",
    };
    println!("hand_post way={way} announced={told} longest_ms={}", LONGEST.swap(0, Ordering::Relaxed));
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

/// The thread `stamps`, and when it got its job.
struct Stamps(Cell<Option<Instant>>);

impl Worker for Stamps {
    fn begin(&self, job: Job) {
        println!("hand_post work bits={}", job.least().0 >> 8);
        self.0.set(Some(Instant::now()));
        stamp::begin(job);
    }

    async fn found(&self) -> [u8; STAMP] {
        loop {
            match stamp::OUTCOME.wait().await {
                stamp::Outcome::Found(s) => {
                    if let Some(since) = self.0.take() {
                        println!("hand_post work done ms={}", since.elapsed().as_millis());
                    }
                    return s;
                }
                // Somebody at the console has put it away.
                stamp::Outcome::Paused(job) => stamp::begin(job),
            }
        }
    }
}

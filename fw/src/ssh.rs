//! The terminal's connections, in a thread of their own.
//!
//! A login reckons for a good part of a second, and has less to say than
//! everybody else: only Rune's thread is its equal, and the two take turns of
//! 10 ms. The socket stays with the network's thread, see
//! `hand_system::wire`. Nothing is printed here that says where the owner goes
//! or who they are there.
use crate::tunnel::Ways;
use crate::{dice, memory, net, parts, post};
use core::future::poll_fn;
use core::pin::pin;
use core::sync::atomic::{AtomicU32, Ordering};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex as Cs, once_lock::OnceLock, signal::Signal};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_hal::system::Cpu;
use esp_rtos::{embassy::Executor, thread};
use hand_apps::{services::Link, strings::EN};
use hand_system::{
    far,
    remote::Wish,
    sockets,
    ssh::{self, Buffers, Dial},
    wire::{self, Far, Half},
};
use static_cell::StaticCell;

/// Between the interface and the connection. 13 KB, in PSRAM.
pub type Line = ssh::Line<Cs>;
pub static LINE: OnceLock<&'static Line> = OnceLock::new();

/// Files on their way between the card and a host. 6 KB, in PSRAM.
pub static FILES: OnceLock<&'static far::Line> = OnceLock::new();

/// Between the connection and its socket. 6 KB, in PSRAM.
type Wire = wire::Wire<Cs>;
static WIRE: OnceLock<&'static Wire> = OnceLock::new();

/// What the thread works in: too large to be made on its stack.
static BUFFERS: Signal<Cs, &'static mut Buffers> = Signal::new();

/// The longest that the thread has reckoned without giving way to what else
/// runs in it, in ms. Everybody else interrupts it at any time.
static LONGEST: AtomicU32 = AtomicU32::new(0);

/// Makes what is needed, on the large stack of the start.
pub fn prepare() {
    _ = LINE.init(memory::place(Line::new));
    _ = FILES.init(memory::place(far::Line::new));
    _ = WIRE.init(memory::place(Wire::new));
    BUFFERS.signal(memory::place(|| Buffers::NEW));
}

/// Starts the thread. It sleeps until somebody opens a host.
pub fn start() {
    static TASKS: StaticCell<Executor> = StaticCell::new();
    // The checker sees 40 KB, for ML-KEM. The first long message took 8 KB more
    // on the unit than it had seen then: interrupts, and calls through tables.
    // SAFETY: the bytes of a stack need not be initialised.
    let stack = unsafe { memory::psram::<thread::Stack<{ 56 * 1024 }>>().assume_init_mut() };
    memory::paint("ssh", stack);
    thread::ThreadSpawner::from_static(stack)
        .with_name("ssh")
        .with_priority(0)
        .with_pinned_to(Cpu::ProCpu)
        .spawn(move || {
            TASKS.init(Executor::new()).run(|s| {
                s.spawn(memory::far(memory::far_away(run())).unwrap());
                s.spawn(memory::far(memory::far_away(post::run())).unwrap());
                s.spawn(memory::wiper("ssh", &memory::LOCKED[3]).unwrap());
            })
        })
        .detach();
}

async fn run() {
    let buffers = BUFFERS.wait().await;
    let (Some(line), Some(files), Some(wire)) = (LINE.try_get(), FILES.try_get(), WIRE.try_get()) else { return };
    let (mut dial, mut dice) = (Told { far: wire.far(), since: Instant::MIN }, Dice);
    let mut work = pin!(ssh::run(line, files, &mut dial, &Now, &mut dice, buffers, &EN));
    poll_fn(|cx| {
        let start = Instant::now();
        let done = work.as_mut().poll(cx);
        LONGEST.fetch_max(start.elapsed().as_millis() as u32, Ordering::Relaxed);
        done
    })
    .await;
}

/// The part with the socket, for a task of the network's thread.
pub async fn carry(ways: Ways) {
    let Some(wire) = WIRE.try_get() else { return };
    let buffers = memory::place(sockets::Buffers::new);
    sockets::serve(wire, ways, buffers, sockets::PATIENCE).await;
}

/// Before the device goes off or starts anew: ends what is open, so that the
/// server hears of it and nothing of it stays in the memory.
pub async fn end() {
    let Some(line) = LINE.try_get() else { return };
    line.wish(Wish::Close);
    let ended = async {
        while line.is_busy() {
            Timer::after_millis(5).await;
        }
    };
    if with_timeout(Duration::from_secs(1), ended).await.is_err() {
        println!("hand_error ssh does not end");
    }
}

/// How the connection goes, without what the host has said.
pub fn tell(link: &Link) {
    static LAST: AtomicU32 = AtomicU32::new(0);
    let (nr, name) = match link {
        Link::Closed(_) => (0, "closed"),
        Link::Connecting => (1, "connecting"),
        Link::NewKey { .. } => (2, "new_key"),
        Link::ChangedKey { .. } => (3, "changed_key"),
        Link::Password { .. } => (4, "password"),
        Link::Question { .. } => (5, "question"),
        Link::Open => (6, "open"),
        Link::OldExchange => (7, "old_exchange"),
    };
    if LAST.swap(nr, Ordering::Relaxed) != nr {
        println!("hand_ssh {name}");
    }
}

pub fn report() {
    let busy = LINE.try_get().is_some_and(|l| l.is_busy());
    println!("hand_ssh busy={busy} online={} longest_ms={}", net::is_online(), LONGEST.load(Ordering::Relaxed));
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

struct Dice;

impl hand_ssh::Random for Dice {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), hand_ssh::RandomError> {
        if !parts::has(parts::DICE) {
            return Err(hand_ssh::random_failed());
        }
        dice::fill(buf);
        Ok(())
    }
}

/// Says on the console how long things take.
struct Told {
    far: Far<'static, Cs>,
    since: Instant,
}

impl Dial for Told {
    type Reader<'a> = Half<'a, Cs>;
    type Writer<'a> = Half<'a, Cs>;

    async fn dial(&mut self, address: &str, port: u16) -> Option<(Half<'_, Cs>, Half<'_, Cs>)> {
        self.since = Instant::now();
        LONGEST.store(0, Ordering::Relaxed);
        let way = self.far.dial(address, port).await;
        println!("hand_ssh connected={} ms={}", way.is_some(), self.since.elapsed().as_millis());
        way
    }

    fn close(&mut self) {
        self.far.close();
        let (ms, longest) = (self.since.elapsed().as_millis(), LONGEST.load(Ordering::Relaxed));
        println!("hand_ssh ended ms={ms} longest_ms={longest}");
    }
}

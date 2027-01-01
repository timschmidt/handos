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
use embassy_futures::{
    join::{join, join_array},
    select::select_array,
};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex as Cs, once_lock::OnceLock, signal::Signal};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_hal::system::Cpu;
use esp_rtos::{embassy::Executor, thread};
use hand_apps::{
    services::{Link, SESSIONS},
    strings::EN,
};
use hand_system::{
    far,
    remote::Wish,
    sockets,
    ssh::{self, Buffers, Dial},
    wire::{self, Far, Half},
};
use static_cell::StaticCell;

/// Between the interface and the connections, 10 KB for each, in PSRAM.
pub type Line = ssh::Line<Cs>;
pub type Lines = [&'static Line; SESSIONS];
pub static LINES: OnceLock<Lines> = OnceLock::new();

/// Files on their way between the card and a host. 6 KB, in PSRAM.
pub static FILES: OnceLock<&'static far::Line> = OnceLock::new();

/// Between each connection and its socket. 6 KB each, in PSRAM.
type Wire = wire::Wire<Cs>;
static WIRES: OnceLock<[&'static Wire; SESSIONS]> = OnceLock::new();

/// What the thread works in: too large to be made on its stack.
static BUFFERS: Signal<Cs, [&'static mut Buffers; SESSIONS]> = Signal::new();

/// The longest that the thread has reckoned without giving way to what else
/// runs in it, in ms. Everybody else interrupts it at any time.
static LONGEST: AtomicU32 = AtomicU32::new(0);

/// Makes what is needed, on the large stack of the start.
pub fn prepare() {
    _ = LINES.init(core::array::from_fn(|_| &*memory::place(Line::new)));
    _ = FILES.init(memory::place(far::Line::new));
    _ = WIRES.init(core::array::from_fn(|_| &*memory::place(Wire::new)));
    BUFFERS.signal(core::array::from_fn(|_| memory::place(|| Buffers::NEW)));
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

/// All of them in one task: they take turns on the one stack, and each place
/// for a task takes internal memory.
async fn run() {
    let [first, second] = BUFFERS.wait().await;
    let (Some(lines), Some(files), Some(wires)) = (LINES.try_get(), FILES.try_get(), WIRES.try_get()) else { return };
    let one = async |k: usize, buffers: &mut Buffers| {
        let (mut dial, mut dice) = (Told { far: wires[k].far(), since: Instant::MIN }, [Dice; 2]);
        ssh::run(lines[k], files, &mut dial, &Now, ssh::both(&mut dice), buffers, &EN).await;
    };
    let mut work = pin!(join(one(0, first), one(1, second)));
    poll_fn(|cx| {
        let start = Instant::now();
        let done = work.as_mut().poll(cx);
        LONGEST.fetch_max(start.elapsed().as_millis() as u32, Ordering::Relaxed);
        done
    })
    .await;
}

/// The part with the sockets, for a task of the network's thread.
pub async fn carry(ways: Ways) {
    let Some(wires) = WIRES.try_get() else { return };
    let one = async |wire: &'static Wire| {
        let buffers = memory::place(sockets::Buffers::new);
        sockets::serve(wire, ways, buffers, sockets::PATIENCE).await;
    };
    join_array(wires.map(one)).await;
}

/// Waits for news of any of them.
pub async fn news(lines: &Lines) {
    select_array(lines.map(|l| l.news())).await;
}

/// Before the device goes off or starts anew: ends what is open, so that the
/// server hears of it and nothing of it stays in the memory.
pub async fn end() {
    let Some(lines) = LINES.try_get() else { return };
    lines.iter().for_each(|l| l.wish(Wish::Close));
    let ended = async {
        while lines.iter().any(|l| l.is_busy()) {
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
    let busy = LINES.try_get().map_or(0, |all| all.iter().filter(|l| l.is_busy()).count());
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

#[derive(Clone, Copy)]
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

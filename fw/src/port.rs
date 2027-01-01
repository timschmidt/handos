//! The USB port: who has it, the console or a computer that syncs.
//!
//! [`run`] on core 0 is the only one that reads from it and, during a session,
//! the only one that writes: [`hand_system::port`]. It is woken by the chip,
//! and looks for nothing by itself. What the console is told to do it does in a
//! task of its own, in [`crate::console`]. What anybody prints comes to
//! [`print`], which is silent while a computer has the port, so that no text
//! gets between the frames and nobody waits for it.
//!
//! [`serve`] on core 1 is the session, in the thread of the interface, as it
//! uses the same store. Each piece of it ends soon: the interface has its turn
//! between any two requests, and a finger on its way goes first.
//!
//! In a release the port is off the bus, except while the owner has the page
//! about computers open: see [`crate::cable`].
use crate::{dog, memory, parts, system::Place, ui};
use core::{
    cell::Cell,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};
use embassy_executor::Spawner;
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs},
    channel::Channel,
    once_lock::OnceLock,
    signal::Signal,
};
use embassy_time::Instant;
#[cfg(not(feature = "release"))]
use embassy_time::{Duration, Timer};
use esp_hal::{
    Async,
    peripherals::USB_DEVICE,
    usb::usb_serial_jtag::{UsbSerialJtagRx, UsbSerialJtagTx},
};
use hand_apps::{Id, Shell};
use hand_system::{
    port::{Outside, Port},
    sealing,
    sync::{Error, Memory, Reason, Session, Shared},
};

/// In PSRAM, like all that [`run`] has. While the flash is erased nobody can
/// reach it, but nobody runs either, and the hardware has the computer wait.
static PORT: OnceLock<&'static Port> = OnceLock::new();

/// A command for the console. More of them wait in the computer.
pub static LINES: Channel<Cs, Line, 1> = Channel::new();

/// The session, made with the services.
pub static SESSION: Signal<Cs, Session<'static, Place>> = Signal::new();
/// What the interface and the session have in common, if there is one.
pub static SHARED: OnceLock<&'static Shared<'static, Place>> = OnceLock::new();

/// Between a session and [`seal`].
static SEALER: Signal<Cs, &'static sealing::Desk> = Signal::new();

/// The console has the port, and anybody may print.
static TEXT: AtomicBool = AtomicBool::new(true);
/// Lines that nobody saw.
static UNSAID: AtomicU32 = AtomicU32::new(0);
/// The owner looks at the page about computers, or one is there.
static WANTED: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "release")]
static WANTS: Signal<Cs, ()> = Signal::new();

/// One command.
pub struct Line(heapless::String<{ hand_system::port::LINE }>);

impl Line {
    pub fn text(&self) -> &str {
        &self.0
    }
}

/// What the sessions have come to.
#[derive(Clone, Copy, Debug)]
struct Ends {
    good: u32,
    /// Locked, refused by the owner, or a wrong code.
    turned_away: u32,
    /// The line was cut, or the other end broke the rules or was too slow.
    broken: u32,
    /// The store.
    store: u32,
    /// The longest piece that the interface had to wait for.
    piece_us: u32,
}
static ENDS: Mutex<Cs, Cell<Ends>> =
    Mutex::new(Cell::new(Ends { good: 0, turned_away: 0, broken: 0, store: 0, piece_us: 0 }));

fn change(f: impl FnOnce(&mut Ends)) {
    ENDS.lock(|e| {
        let mut all = e.get();
        f(&mut all);
        e.set(all);
    });
}

/// All that this firmware prints: see [`crate::say`].
#[cfg(not(feature = "release"))]
pub fn print(line: core::fmt::Arguments<'_>) {
    // Together: a line that has begun is over before the port changes hands.
    critical_section::with(|_| {
        if TEXT.load(Ordering::Relaxed) {
            esp_println::println!("{line}");
        } else {
            UNSAID.fetch_add(1, Ordering::Relaxed);
        }
    });
}

/// Nobody hears anything while the device is off the bus.
#[cfg(any(feature = "doze-trial", feature = "card-reader"))]
pub fn hush(on: bool) {
    critical_section::with(|_| TEXT.store(!on, Ordering::Relaxed));
}

/// A computer has the port, for a session.
#[cfg(any(feature = "doze", feature = "card-reader"))]
pub fn is_busy() -> bool {
    PORT.try_get().is_some_and(|p| p.is_busy())
}

/// For the last words before a restart.
pub fn give_back() {
    TEXT.store(true, Ordering::Relaxed);
}

/// For the bench: how the sessions went, since the start.
pub fn report() {
    let (c, e) = (PORT.try_get().map(|p| p.counts()).unwrap_or_default(), ENDS.lock(Cell::get));
    println!("hand_sync {c:?} {e:?} unsaid={}", UNSAID.load(Ordering::Relaxed));
}

/// Whether the port should be open now. A build for the bench has it open
/// always; a release only while the owner wants to see a computer.
pub fn wants_open() -> bool {
    cfg!(not(feature = "release")) || WANTED.load(Ordering::Relaxed)
}

/// The interface says what the owner looks at.
pub fn listen(shell: &Shell, open: bool) {
    let page = matches!(shell.screen(), Id::Computers | Id::Pair);
    // A lock ends a session by itself, unless it only brings files.
    let wanted = open && page || PORT.try_get().is_some_and(|p| p.is_busy());
    if WANTED.swap(wanted, Ordering::Relaxed) != wanted {
        #[cfg(feature = "release")]
        WANTS.signal(());
    }
}

/// The next computer is for the bench, not for the sync.
#[cfg(not(feature = "release"))]
pub async fn other(most: Duration) -> Option<hand_system::port::Line<'static>> {
    PORT.try_get()?.other(most).await
}

/// Until the console has the port again.
#[cfg(not(feature = "release"))]
pub async fn quiet() {
    while !TEXT.load(Ordering::Relaxed) {
        Timer::after_millis(50).await;
    }
}

struct Usb;

impl Outside for Usb {
    async fn command(&mut self, line: &str) {
        // A release has no console.
        if cfg!(not(feature = "release"))
            && let Ok(line) = line.try_into()
        {
            LINES.send(Line(line)).await;
        }
    }

    fn speak(&mut self, on: bool) {
        critical_section::with(|_| TEXT.store(on, Ordering::Relaxed));
        if on {
            report();
        }
    }

    fn serves(&self) -> bool {
        parts::has(parts::SYNC) && SHARED.is_set() && wants_open()
    }

    /// A computer marks each millisecond on the line.
    fn is_connected(&mut self) -> bool {
        let usb = USB_DEVICE::regs();
        let there = usb.int_raw().read().sof().bit_is_set();
        usb.int_clr().write(|w| w.sof().clear_bit_by_one());
        there
    }
}

/// The port's owner, on core 0. Before the services are made: see [`sessions`].
pub fn run(rx: UsbSerialJtagRx<'static, Async>, tx: UsbSerialJtagTx<'static, Async>) -> memory::Far {
    let port: &'static Port = memory::place(Port::new);
    _ = PORT.init(port);
    memory::far_away(async move { port.keep(rx, tx, &mut Usb).await })
}

/// Opens and closes the port of a release.
#[cfg(feature = "release")]
#[embassy_executor::task]
pub async fn doorkeeper() {
    loop {
        WANTS.wait().await;
        // Afterwards it sees to this itself.
        #[cfg(feature = "card-reader")]
        if crate::reader::is_on() {
            continue;
        }
        if wants_open() { crate::cable::listen() } else { crate::cable::close() }
    }
}

/// The sessions, on core 1, once there are services and if this start has the
/// sync. Its memory is taken only then: until the stores are open, some of what
/// was given out may be taken back.
#[embassy_executor::task]
pub async fn sessions(spawner: Spawner) {
    let mut session = SESSION.wait().await;
    session.files = Some(crate::put::desk());
    let sealer: &'static sealing::Desk = memory::place(sealing::Desk::new);
    session.sealer = Some(sealer);
    SEALER.signal(sealer);
    spawner.spawn(memory::far(memory::far_away(serve(session))).unwrap());
}

/// The step at the beginning of a session that takes more stack than there is
/// here. On the network's thread, which runs whether the radio is on or not.
pub async fn seal() {
    let sealer = SEALER.wait().await;
    // As after a lock, and by the same task: a secret was there.
    sealer.keep(|| memory::LOCKED[0].signal(())).await
}

/// Only what this has on the stack is in internal memory.
async fn serve(mut session: Session<'static, Place>) {
    _ = SHARED.init(session.shared());
    let memory = memory::place(|| Memory::NEW);
    let Some(port) = PORT.try_get().copied() else { return };
    loop {
        let line = port.computer(ui::is_moving).await;
        let end = in_pieces(session.serve(line, memory)).await;
        change(|e| match end {
            Ok(_) => e.good += 1,
            Err(Error::Ended(Reason::Locked | Reason::Refused | Reason::NoAnswer | Reason::WrongCode)) => {
                e.turned_away += 1
            }
            Err(Error::Full { .. } | Error::Ended(Reason::Store | Reason::Full | Reason::Busy)) => e.store += 1,
            Err(_) => e.broken += 1,
        });
    }
}

/// Measures each piece of work, and has the dog watch it.
async fn in_pieces<T>(work: impl Future<Output = T>) -> T {
    let mut work = core::pin::pin!(work);
    core::future::poll_fn(|cx| {
        let start = Instant::now();
        let done = dog::beside_interface(|| work.as_mut().poll(cx));
        let us = start.elapsed().as_micros() as u32;
        change(|e| e.piece_us = e.piece_us.max(us));
        done
    })
    .await
}

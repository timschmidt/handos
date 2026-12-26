//! The one owner of the port to a computer, which the console and the sync
//! share: `hand_sync::port` says how they are told apart.
//!
//! [`Port::keep`] is a task that has the port's two halves for ever. It passes
//! the console's lines on, and during a session the bytes to and from the
//! [`Line`] that [`Port::computer`] gives to the session. That one runs in the
//! thread of the interface, and this task had better run elsewhere: the console
//! works then also while the interface does not.
//!
//! The session ends, and the port goes back to the console,
//!
//! - when the session itself is done, or something was locked: the computer
//!   hears `End` after the last answer;
//! - when the computer says `End`, or its program begins anew;
//! - when the cable is pulled: [`Outside::is_connected`];
//! - when nobody at the other end takes what is sent, for [`SLOW`].
//!
//! It never waits for the interface to get the port back. Only the next session
//! has to wait until the last one has let go of its line.
//!
//! No byte is lost while the flash is erased or the interface is busy: what
//! does not fit into the [`Port`] stays in the hardware, which has the
//! computer wait.

use core::cell::Cell;
use core::future::Future;
use core::sync::atomic::{AtomicBool, Ordering};
use embassy_futures::select::{Either, Either3, select, select3};
use embassy_futures::yield_now;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex as Cs;
use embassy_sync::pipe::Pipe;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use embedded_io_async::{ErrorKind, ErrorType, Read, Write};
use hand_sync::port::{Gate, Heard, LEN, Word, word};

pub use hand_sync::port::LINE;

/// So long may the other end take nothing of what is sent.
pub const SLOW: Duration = Duration::from_secs(10);
/// A word is not worth waiting for that long.
const SHORT: Duration = Duration::from_secs(1);
/// How long a new session waits for the last one to let go.
const LETS_GO: Duration = Duration::from_secs(5);
/// How often to look for the cable. It is gone if it was not there twice.
const LOOK: Duration = Duration::from_millis(500);
/// The longest that a finger on its way holds up the next request.
const POLITE: Duration = Duration::from_millis(300);
/// What the hardware has at once.
const PACKET: usize = 64;
/// Each way.
const ROOM: usize = 1024;

/// What the owner of the port wants to know, and whom it serves.
pub trait Outside {
    /// A line for the console.
    fn command(&mut self, line: &str) -> impl Future<Output = ()>;
    /// Whether anybody may print to the port. Not from the return of `false` on
    /// until `true`: also nothing that was begun before.
    fn speak(&mut self, on: bool);
    /// Whether there is a session that waits for computers.
    fn serves(&self) -> bool;
    /// Whether there was a computer at the other end since the last call.
    fn is_connected(&mut self) -> bool;
}

/// What happened since the start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub sessions: u32,
    /// There was no session for a computer, or the last one was still there.
    pub refused: u32,
    /// Sessions that ended because the cable was pulled, because nobody took
    /// what was sent, or because the computer's program began anew.
    pub pulled: u32,
    pub stuck: u32,
    pub anew: u32,
    pub bytes_in: u32,
    pub bytes_out: u32,
    /// The longest that a packet waited for the session to take it, and one
    /// of ours for the computer.
    pub wait_in_ms: u32,
    pub wait_out_ms: u32,
}

/// May lie in PSRAM: what comes while that cannot be reached waits in the
/// hardware.
pub struct Port {
    into: Pipe<Cs, ROOM>,
    out: Pipe<Cs, ROOM>,
    /// There is a computer for the session.
    call: Signal<Cs, ()>,
    /// Somebody else waits for the next computer, and there it is.
    other: Mutex<Cs, Cell<bool>>,
    other_call: Signal<Cs, ()>,
    /// The line of the present session leads nowhere any more.
    cut: AtomicBool,
    cut_now: Signal<Cs, ()>,
    /// Somebody has the line, or is about to take it. Goes together with `done`.
    busy: Mutex<Cs, Cell<bool>>,
    done: Signal<Cs, ()>,
    counts: Mutex<Cs, Cell<Counts>>,
}

enum End {
    /// By the session.
    Done,
    Stuck,
    Pulled,
    Heard(Heard),
}

fn now() -> u64 {
    Instant::now().as_millis()
}

impl Default for Port {
    fn default() -> Self {
        Self::new()
    }
}

impl Port {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            into: Pipe::new(),
            out: Pipe::new(),
            call: Signal::new(),
            other: Mutex::new(Cell::new(false)),
            other_call: Signal::new(),
            cut: AtomicBool::new(true),
            cut_now: Signal::new(),
            busy: Mutex::new(Cell::new(false)),
            done: Signal::new(),
            counts: Mutex::new(Cell::new(Counts {
                sessions: 0,
                refused: 0,
                pulled: 0,
                stuck: 0,
                anew: 0,
                bytes_in: 0,
                bytes_out: 0,
                wait_in_ms: 0,
                wait_out_ms: 0,
            })),
        }
    }

    pub fn counts(&self) -> Counts {
        self.counts.lock(Cell::get)
    }

    fn count(&self, f: impl FnOnce(&mut Counts)) {
        self.counts.lock(|c| {
            let mut all = c.get();
            f(&mut all);
            c.set(all);
        });
    }

    /// The line to the next computer, for
    /// [`Session::serve`](crate::sync::Session::serve). One at a time: drop it
    /// before the next call. While `moves` says that the owner moves something,
    /// each request waits a little, as the store may erase flash for it.
    pub async fn computer(&self, moves: fn() -> bool) -> Line<'_> {
        self.call.wait().await;
        Line { port: self, moves }
    }

    /// The line to the next computer, if one comes in time: for something else
    /// than the sync, which does not get this one.
    pub async fn other(&self, most: Duration) -> Option<Line<'_>> {
        self.other.lock(|o| o.set(true));
        let came = with_timeout(most, self.other_call.wait()).await.is_ok();
        if !came {
            if self.other.lock(|o| o.replace(false)) {
                return None;
            }
            // Just now.
            self.other_call.wait().await;
        }
        Some(Line { port: self, moves: || false })
    }

    /// Whether a computer is there, or the session has not noticed yet that it
    /// is not.
    pub fn is_busy(&self) -> bool {
        self.busy.lock(Cell::get)
    }

    /// Serves the port for ever.
    pub async fn keep(&self, mut rx: impl Read, mut tx: impl Write, outside: &mut impl Outside) -> ! {
        let mut gate = Gate::new();
        let mut packet = Packet { bytes: [0; PACKET], at: 0, len: 0 };
        let mut number = [0; 8];
        let mut speaks = true;
        loop {
            if packet.is_empty() {
                let read = packet.fill(&mut rx);
                let in_time = match gate.due() {
                    None => {
                        read.await;
                        true
                    }
                    Some(due) => match select(read, Timer::at(Instant::from_millis(due))).await {
                        Either::First(()) => true,
                        Either::Second(()) => false,
                    },
                };
                if !in_time {
                    if gate.tick(now()) {
                        say(&mut tx, Word::End, number).await;
                    }
                    if gate.is_text() && !speaks {
                        speaks = true;
                        outside.speak(true);
                    }
                }
                continue;
            }
            let mut heard = packet.hear(&mut gate);
            while let Heard::Begins(_) = heard {
                // This byte is the session's first one.
                packet.at -= 1;
                match self.session(&mut gate, &mut packet, &mut rx, &mut tx, outside).await {
                    // It may be the next one that begins.
                    End::Heard(h) => heard = h,
                    end => {
                        gate.close(now());
                        if matches!(end, End::Done) {
                            say(&mut tx, Word::End, number).await;
                        }
                        heard = Heard::Nothing;
                    }
                }
            }
            match heard {
                Heard::Nothing | Heard::Begins(_) => {}
                Heard::Line => outside.command(gate.line()).await,
                Heard::Ends => say(&mut tx, Word::End, number).await,
                Heard::Asks(n) => {
                    number = n;
                    speaks = false;
                    outside.speak(false);
                    if (outside.serves() || self.other.lock(Cell::get)) && self.is_free().await {
                        say(&mut tx, Word::Ready, number).await;
                    } else {
                        self.count(|c| c.refused += 1);
                        say(&mut tx, Word::No, number).await;
                        gate.refuse(now());
                    }
                }
            }
        }
    }

    /// Whether the last session has let go of its line, perhaps in a moment.
    async fn is_free(&self) -> bool {
        // It may have said so long ago, or for one before.
        while self.is_busy() {
            if with_timeout(LETS_GO, self.done.wait()).await.is_err() {
                return false;
            }
        }
        true
    }

    async fn session(
        &self,
        gate: &mut Gate,
        packet: &mut Packet,
        rx: &mut impl Read,
        tx: &mut impl Write,
        outside: &mut impl Outside,
    ) -> End {
        self.into.clear();
        self.out.clear();
        self.cut_now.reset();
        self.done.reset();
        self.cut.store(false, Ordering::Release);
        self.busy.lock(|b| b.set(true));
        self.count(|c| c.sessions += 1);
        let other = self.other.lock(|o| o.replace(false));
        if other {
            self.other_call.signal(())
        } else {
            self.call.signal(())
        }

        let end = match select3(self.inbound(gate, packet, rx), self.outbound(tx), pulled(outside)).await {
            Either3::First(h) => End::Heard(h),
            Either3::Second(true) => End::Done,
            Either3::Second(false) => End::Stuck,
            Either3::Third(()) => End::Pulled,
        };
        self.cut.store(true, Ordering::Release);
        self.cut_now.signal(());
        self.count(|c| match end {
            End::Stuck => c.stuck += 1,
            End::Pulled => c.pulled += 1,
            End::Heard(Heard::Asks(_)) => c.anew += 1,
            End::Heard(_) | End::Done => {}
        });
        end
    }

    /// From the computer to the session, until something else is heard.
    async fn inbound(&self, gate: &mut Gate, packet: &mut Packet, rx: &mut impl Read) -> Heard {
        loop {
            let from = packet.at;
            let mut heard = Heard::Nothing;
            while heard == Heard::Nothing && !packet.is_empty() {
                heard = packet.hear(gate);
            }
            // The word itself is not for the session, as far as it lies here.
            let to = if heard == Heard::Nothing { packet.at } else { packet.at.saturating_sub(LEN).max(from) };
            let bytes = &packet.bytes[from..to];
            let start = Instant::now();
            if heard != Heard::Nothing {
                // The last thing that the computer has said still counts.
                _ = self.into.try_write(bytes);
                return heard;
            }
            self.into.write_all(bytes).await;
            self.count(|c| {
                c.bytes_in = c.bytes_in.wrapping_add(bytes.len() as u32);
                c.wait_in_ms = c.wait_in_ms.max(start.elapsed().as_millis() as u32);
            });
            packet.fill(rx).await;
        }
    }

    /// From the session to the computer. True when the session is done and
    /// all is sent, false when it takes too long.
    async fn outbound(&self, tx: &mut impl Write) -> bool {
        let mut bytes = [0; PACKET];
        let mut done = false;
        loop {
            let mut n = 0;
            if !done {
                match select(self.out.read(&mut bytes), self.done.wait()).await {
                    Either::First(some) => n = some,
                    Either::Second(()) => done = true,
                }
            }
            if done {
                n = self.out.try_read(&mut bytes).unwrap_or(0);
                if n == 0 {
                    return true;
                }
            }
            let start = Instant::now();
            let sent = with_timeout(SLOW, async {
                tx.write_all(&bytes[..n]).await.map_err(drop)?;
                // A packet goes by itself only when it is full.
                if self.out.is_empty() { tx.flush().await.map_err(drop) } else { Ok(()) }
            });
            if !matches!(sent.await, Ok(Ok(()))) {
                return false;
            }
            self.count(|c| {
                c.bytes_out = c.bytes_out.wrapping_add(n as u32);
                c.wait_out_ms = c.wait_out_ms.max(start.elapsed().as_millis() as u32);
            });
        }
    }
}

async fn say(tx: &mut impl Write, what: Word, number: [u8; 8]) {
    // Whoever does not listen has gone.
    _ = with_timeout(SHORT, async {
        tx.write_all(&word(what, &number)).await.map_err(drop)?;
        // The console's next line is one of its own.
        tx.write_all(b"\n").await.map_err(drop)?;
        tx.flush().await.map_err(drop)
    })
    .await;
}

async fn pulled(outside: &mut impl Outside) {
    let mut missed = 0;
    outside.is_connected();
    while missed < 2 {
        Timer::after(LOOK).await;
        missed = if outside.is_connected() { 0 } else { missed + 1 };
    }
}

struct Packet {
    bytes: [u8; PACKET],
    at: usize,
    len: usize,
}

impl Packet {
    fn is_empty(&self) -> bool {
        self.at == self.len
    }

    /// Only when it is empty. It stays so if this is dropped.
    async fn fill(&mut self, rx: &mut impl Read) {
        loop {
            match rx.read(&mut self.bytes).await {
                Ok(n) if n > 0 => return (self.at, self.len) = (0, n.min(PACKET)),
                // The hardware of the device never says this.
                _ => Timer::after(LOOK).await,
            }
        }
    }

    fn hear(&mut self, gate: &mut Gate) -> Heard {
        let b = self.bytes[self.at];
        self.at += 1;
        gate.hear(b, now())
    }
}

/// The session's end of the port. All of it fails once the session is over for
/// the other end; nothing here waits for ever.
pub struct Line<'a> {
    port: &'a Port,
    moves: fn() -> bool,
}

impl Drop for Line<'_> {
    fn drop(&mut self) {
        // Together, so that no later session takes this for its own end.
        self.port.busy.lock(|b| {
            b.set(false);
            self.port.done.signal(());
        });
    }
}

impl ErrorType for Line<'_> {
    type Error = ErrorKind;
}

impl Read for Line<'_> {
    async fn read(&mut self, to: &mut [u8]) -> Result<usize, ErrorKind> {
        if to.is_empty() {
            return Ok(0);
        }
        // The interface has its turn between any two requests.
        yield_now().await;
        let start = Instant::now();
        while (self.moves)() && start.elapsed() < POLITE {
            Timer::after_millis(20).await;
        }
        let port = self.port;
        // What came before the end still counts.
        if let Ok(n) = port.into.try_read(to) {
            return Ok(n);
        }
        if port.cut.load(Ordering::Acquire) {
            return Err(ErrorKind::ConnectionReset);
        }
        match select(port.into.read(to), port.cut_now.wait()).await {
            Either::First(n) => Ok(n),
            Either::Second(()) => port.into.try_read(to).map_err(|_| ErrorKind::ConnectionReset),
        }
    }
}

impl Write for Line<'_> {
    async fn write(&mut self, bytes: &[u8]) -> Result<usize, ErrorKind> {
        yield_now().await;
        if self.port.cut.load(Ordering::Acquire) {
            return Err(ErrorKind::ConnectionReset);
        }
        match select(self.port.out.write(bytes), self.port.cut_now.wait()).await {
            Either::First(n) => Ok(n),
            Either::Second(()) => Err(ErrorKind::ConnectionReset),
        }
    }

    /// The other task sends what is there as soon as it can.
    async fn flush(&mut self) -> Result<(), ErrorKind> {
        Ok(())
    }
}

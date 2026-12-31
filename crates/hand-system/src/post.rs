//! Messages over a Reticulum network, on `hand-rns`.
//!
//! One connection over TCP to the server that the owner has named, as a client
//! and an end device: nothing is carried for others. The screens and the
//! connection live in different tasks with a [`Line`] between them, as with
//! [`crate::ssh`]; a task with a large stack runs [`run`].
//!
//! Nobody at the other end is trusted, neither the server nor who writes
//! through it. So everything here has a fixed size, whatever costs a key
//! agreement or a signature is paid from one [`Purse`], and what comes faster
//! than a certain [flow](hub::FLOW) stays with the server.
//!
//! A short message is one packet; a [long](long) one goes over a link. The same
//! message keeps its id however often it is sent, so its receiver sees it once.
//! And whoever sends us one hears that it has arrived when it is in the store,
//! not before.

mod hub;
mod line;
mod long;

pub use line::{Account, Became, Errand, FRIENDS, Heard, Known, Letter, Line, OUT, SHORT, Told, TooLarge, Way};

use crate::ssh::Dial;
use core::future::pending;
use embassy_futures::select::{Either, Either4, select, select4};
use embassy_futures::yield_now;
use embassy_sync::blocking_mutex::raw::RawMutex;
use embedded_io_async::{Read, Write};
use hand_rns::frame::{Decoder, Framing};
use hand_rns::stamp::{Job, STAMP, Work};
use hand_ssh::Time;
use hub::{Core, Slot};
use line::Rng;
use long::Outbox;
use zeroize::Zeroizing;

/// The longest text of a message that we send, in bytes: two pages of a book.
///
/// Three things set it. Memory: unpacking and checking one takes about nine
/// times its size. Room: a megabyte of store holds the last two hundred of
/// them, or some thousands of short ones. And time: over Wi-Fi it is there
/// within a second, but by a LoRa link of 1 kbit/s, which may lie anywhere on
/// the way and some day here, its ten parts take three quarters of a minute.
pub const LONGEST: usize = 4096;
/// The same with addresses, signature, work, and some further fields. Whoever
/// offers something larger hears that it is refused.
const RAW: usize = LONGEST + 404;
/// The longest text that comes, with its title. Whatever is not refused at once
/// must fit, so it may be a little longer than ours.
pub const LARGEST: usize = RAW;
/// Before the second try to connect, in ms, and at most: each pause is twice
/// the one before.
const PAUSE: (u64, u64) = (5_000, 300_000);
/// A connection that has held for so long was a good one.
const GOOD: u64 = 60_000;

/// Fills it with random bytes that are good enough for keys.
pub type Dice = fn(&mut [u8]);

/// Does the work that others ask for, on a thread of its own: it may take
/// minutes.
#[allow(async_fn_in_trait)] // it stays in one task
pub trait Worker {
    /// Leaves the job before, whatever has become of it.
    fn begin(&self, job: Job);
    /// Waits for the end of a job; if there is none, for ever. It may be
    /// dropped before.
    async fn found(&self) -> [u8; STAMP];
}

/// What a connection works in, 63 KB. For PSRAM.
pub struct Buffers {
    /// Who we are, whom we know, and what is under way. It outlives a connection.
    core: Core,
    transfer: [u8; RAW + 64],
    /// Of the long message that is on its way out.
    outgoing: [u8; RAW + 64],
    room: Room,
}

/// To unpack and check a message.
struct Room {
    work: [u32; RAW],
    out: [u8; RAW],
    scratch: [u8; RAW + 64],
}

impl Buffers {
    /// Needs twice as much stack, and reckons for some hundredths of a second.
    #[must_use]
    pub fn new() -> Self {
        let room = Room { work: [0; RAW], out: [0; RAW], scratch: [0; RAW + 64] };
        Self { core: Core::new(), transfer: [0; RAW + 64], outgoing: [0; RAW + 64], room }
    }
}

impl Default for Buffers {
    fn default() -> Self {
        Self::new()
    }
}

/// Holds the connection whenever the owner wants it and there is a network. It
/// never ends; run it in a task of its own. `effort` is the work for our own
/// announces: [`Work::ANNOUNCE`], unless a test has no time.
pub async fn run<M: RawMutex, D: Dial, T: Time, W: Worker>(
    line: &Line<M>,
    dial: &mut D,
    time: &T,
    dice: Dice,
    worker: &W,
    effort: Work,
    buffers: &mut Buffers,
) -> ! {
    let mut pause = PAUSE.0;
    loop {
        let (way, number) = line.with(|s| {
            let on = s.account.as_ref().is_some_and(|a| a.on);
            let way = if s.goes() {
                Way::Connecting
            } else if on && !s.online {
                Way::Offline
            } else {
                Way::Off
            };
            (way, s.number)
        });
        let secret = line.with(|s| s.account.as_ref().map(|a| Zeroizing::new(a.secret)));
        if !buffers.core.is(secret.as_deref()) {
            buffers.core.begin(secret.as_deref());
        }
        drop(secret);
        line.tell_way(way);
        if way != Way::Connecting {
            pause = PAUSE.0;
            line.poke.wait().await;
            continue;
        }
        let Some((server, port)) = line.with(|s| s.account.as_ref().map(|a| (a.server, a.port))) else { continue };
        let since = time.now();
        let left = match select(dial.dial(&server, port), changed(line, number)).await {
            Either::First(Some((from, to))) => {
                line.tell_way(Way::Open);
                connected(line, number, from, to, time, dice, worker, effort, buffers).await
            }
            Either::First(None) => false,
            Either::Second(()) => true,
        };
        dial.close();
        if left {
            pause = PAUSE.0;
            continue;
        }
        if time.now().saturating_sub(since) > GOOD {
            pause = PAUSE.0;
        }
        line.tell_way(Way::Failed);
        select(time.sleep(pause), changed(line, number)).await;
        pause = (2 * pause).min(PAUSE.1);
    }
}

/// Whether the connection with this number is still wanted.
fn wanted<M: RawMutex>(line: &Line<M>, number: u32) -> bool {
    line.with(|s| s.number == number && s.goes())
}

async fn changed<M: RawMutex>(line: &Line<M>, number: u32) {
    while wanted(line, number) {
        line.poke.wait().await;
    }
}

/// True if the owner has left it, false if it has ended by itself.
#[expect(clippy::too_many_arguments, reason = "all of `run`")]
async fn connected<M: RawMutex, T: Time, W: Worker>(
    line: &Line<M>,
    number: u32,
    mut from: impl Read,
    mut to: impl Write,
    time: &T,
    dice: Dice,
    worker: &W,
    effort: Work,
    buffers: &mut Buffers,
) -> bool {
    let Buffers { core, transfer, outgoing, room } = buffers;
    let mut outbox = Outbox::new(outgoing);
    let (mut rng, mut decoder) = (Rng(dice), Decoder::new(Framing::Hdlc));
    let (mut read, mut at, mut len) = ([0; 256], 0, 0);
    core.opened(line, time.now());
    // Once around for each long message: what has come of it is only free
    // again after its end.
    loop {
        let mut slot = Slot::new(transfer);
        while !slot.is_spent() {
            if at < len {
                let whole = decoder.push(read[at]);
                at += 1;
                if let Some(raw) = whole {
                    core.packet(line, raw, &mut slot, &mut outbox, room, time.now(), &mut rng);
                    // A terminal may wait beside us.
                    yield_now().await;
                }
                continue;
            }
            if !wanted(line, number) {
                return true;
            }
            let now = time.now();
            core.step(line, worker, effort, &mut slot, &mut outbox, room, now, &mut rng);
            let pause = core.pause(now);
            let may_read = core.flows(now);
            let more = async {
                if !may_read {
                    pending::<()>().await;
                }
                from.read(&mut read).await
            };
            let out = async {
                let first = core.first();
                if first.is_empty() {
                    pending::<()>().await;
                }
                to.write(first).await
            };
            let wake = select(time.sleep(pause), line.poke.wait());
            match select4(more, out, worker.found(), wake).await {
                Either4::First(Ok(n @ 1..)) => {
                    core.came(n);
                    (at, len) = (0, n);
                }
                Either4::Second(Ok(n @ 1..)) => core.wrote(line, n, time.now()),
                Either4::First(_) | Either4::Second(_) => return false,
                Either4::Third(stamp) => core.found(line, stamp),
                Either4::Fourth(_) => {}
            }
        }
    }
}

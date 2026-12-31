//! One port for the console and the sync, with a cable that breaks in every
//! way.

mod device;

use device::{Parts, Session, Traffic, Unit};
use embassy_futures::join::join;
use embedded_io_async::{ErrorKind, ErrorType, Read, Write};
use hand_apps::Id;
use hand_apps::services::{self, Computers as _, Notes as _};
use hand_fs::host::{SparseDisk, blank};
use hand_fs::{CacheSlot, FsKind, MountOptions, OpenMode};
use hand_pim::record::{Kind, Note};
use hand_pim::store::{Class, room_for_copy};
use hand_sync::port::{LEN, Word, number, word};
use hand_sync::{
    Changes, Client, Count, Done, Error, Files, Key as Secret, Memory, Name, New, Offer, PIECE, RANDOM, Record, Way,
    pair,
};
use hand_system::incoming;
use hand_system::port::{Outside, Port};
use hand_system::put::{Cards, Failed};
use hand_system::sealing;
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::pin::{Pin, pin};
use std::rc::Rc;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

const NOW: i64 = 20_811 * 86_400 + 641 * 60;

/// The cable and the chip's hardware, which has room for one packet each way.
struct Usb {
    ways: [VecDeque<u8>; 2],
    /// The computer takes what is sent.
    reads: bool,
    plugged: bool,
    /// Every so many bytes to the device one is damaged.
    damage: Option<u32>,
    sent: u32,
    /// All that the computer got.
    heard: Vec<u8>,
}

#[derive(Clone)]
struct Wire(Rc<RefCell<Usb>>);

impl Wire {
    fn new() -> Self {
        let ways = Default::default();
        Self(Rc::new(RefCell::new(Usb { ways, reads: true, plugged: true, damage: None, sent: 0, heard: Vec::new() })))
    }

    fn device(&self) -> (End, End) {
        (End(self.clone(), 1), End(self.clone(), 1))
    }

    /// By the computer, at once.
    fn send(&self, bytes: &[u8]) {
        self.0.borrow_mut().ways[0].extend(bytes);
    }

    fn heard(&self) -> Vec<u8> {
        let u = &mut *self.0.borrow_mut();
        let more: Vec<u8> = u.ways[1].drain(..).collect();
        u.heard.extend(more);
        std::mem::take(&mut u.heard)
    }
}

/// The computer's end, 0, or the device's.
struct End(Wire, usize);

impl ErrorType for End {
    type Error = ErrorKind;
}

impl Read for End {
    async fn read(&mut self, to: &mut [u8]) -> Result<usize, ErrorKind> {
        std::future::poll_fn(|_| {
            let u = &mut *self.0.0.borrow_mut();
            let n = u.ways[self.1 ^ 1].len().min(to.len());
            if n == 0 || !u.plugged || (self.1 == 0 && !u.reads) {
                return Poll::Pending;
            }
            let from = u.ways[self.1 ^ 1].drain(..n);
            to.iter_mut().zip(from).for_each(|(t, b)| *t = b);
            if self.1 == 0 {
                u.heard.extend(&to[..n]);
            }
            Poll::Ready(Ok(n))
        })
        .await
    }
}

impl Write for End {
    async fn write(&mut self, bytes: &[u8]) -> Result<usize, ErrorKind> {
        std::future::poll_fn(|_| {
            let u = &mut *self.0.0.borrow_mut();
            let n = bytes.len().min(64 - u.ways[self.1].len().min(64));
            if n == 0 || !u.plugged {
                return Poll::Pending;
            }
            for b in &bytes[..n] {
                u.sent += u32::from(self.1 == 0);
                let bad = self.1 == 0 && u.damage.is_some_and(|d| u.sent.is_multiple_of(d));
                u.ways[self.1].push_back(b ^ if bad { 0x11 } else { 0 });
            }
            Poll::Ready(Ok(n))
        })
        .await
    }

    /// Nothing is left in the hardware.
    async fn flush(&mut self) -> Result<(), ErrorKind> {
        std::future::poll_fn(|_| {
            if self.0.0.borrow().ways[self.1].is_empty() { Poll::Ready(Ok(())) } else { Poll::Pending }
        })
        .await
    }
}

#[derive(Default)]
struct Seen {
    commands: Vec<String>,
    speaks: Vec<bool>,
    serves: bool,
}

struct Bench(Rc<RefCell<Seen>>, Wire);

impl Outside for Bench {
    async fn command(&mut self, line: &str) {
        self.0.borrow_mut().commands.push(line.into());
    }
    fn speak(&mut self, on: bool) {
        self.0.borrow_mut().speaks.push(on);
    }
    fn serves(&self) -> bool {
        self.0.borrow().serves
    }
    fn is_connected(&mut self) -> bool {
        self.1.0.borrow().plugged
    }
}

fn poll<T>(f: Pin<&mut (impl Future<Output = T> + ?Sized)>) -> Option<T> {
    match f.poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(t) => Some(t),
        Poll::Pending => None,
    }
}

fn me() -> New {
    New { computer: [7; 16], name: Name::new("workbench"), replica: 0 }
}

/// As the tool does it: nothing is sent before the device is ready.
async fn hail(wire: &Wire, x: u32) -> End {
    let mut end = End(wire.clone(), 0);
    let n = number(x.to_le_bytes());
    end.write_all(&word(Word::Asks, &n)).await.unwrap();
    let mut last = [0; LEN];
    while last != word(Word::Ready, &n) {
        last.rotate_left(1);
        end.read_exact(&mut last[LEN - 1..]).await.unwrap();
    }
    end
}

/// Everything in one thread, as far as it can go at once.
struct Desk {
    unit: Unit,
    wire: Wire,
    seen: Rc<RefCell<Seen>>,
    port: &'static Port,
    ends: Rc<RefCell<Vec<Result<Done, Error>>>>,
    keep: Pin<Box<dyn Future<Output = ()>>>,
    task: Pin<Box<dyn Future<Output = ()>>>,
    /// The interface's thread goes on.
    runs: bool,
    /// The owner says yes to everything.
    agrees: bool,
    /// The longest that the flash would have taken for one piece, ms, and what
    /// was done to it then.
    longest: (u32, Traffic),
}

impl Desk {
    fn new(unit: Unit, mut session: Session) -> Self {
        let (wire, port): (_, &'static Port) = (Wire::new(), Box::leak(Box::new(Port::new())));
        let seen = Rc::new(RefCell::new(Seen { serves: true, ..Seen::default() }));
        let ends = Rc::new(RefCell::new(Vec::new()));
        let ((rx, tx), mut outside) = (wire.device(), Bench(seen.clone(), wire.clone()));
        let keep = Box::pin(async move { port.keep(rx, tx, &mut outside).await });
        let told = ends.clone();
        let sealer: &'static sealing::Desk = Box::leak(Box::new(sealing::Desk::new()));
        session.sealer = Some(sealer);
        let sessions = async move {
            let mut memory = Box::new(Memory::NEW);
            loop {
                let line = port.computer(|| false).await;
                let end = session.serve(line, &mut memory).await;
                told.borrow_mut().push(end);
            }
        };
        let task = Box::pin(async move { join(sessions, sealer.keep(|| ())).await.1 });
        Self { unit, wire, seen, port, ends, keep, task, runs: true, agrees: true, longest: Default::default() }
    }

    fn step(&mut self) {
        assert!(poll(self.keep.as_mut()).is_none());
        if self.runs {
            let before = self.unit.traffic.get();
            assert!(poll(self.task.as_mut()).is_none());
            let after = self.unit.traffic.get();
            let done = Traffic {
                reads: after.reads - before.reads,
                bytes_read: after.bytes_read - before.bytes_read,
                writes: after.writes - before.writes,
                bytes_written: after.bytes_written - before.bytes_written,
                erases: after.erases - before.erases,
            };
            // As measured on the chip: 46 ms for a sector, 14 ms for writing it.
            let ms = done.erases * 46 + done.bytes_written * 14 / 4096;
            if ms > self.longest.0 {
                self.longest = (ms, done);
            }
        }
        let sys = &mut self.unit.stage.sys;
        if let Some(a) = sys.asked().filter(|_| self.runs && self.agrees) {
            sys.answer_computer(a.number, true, true);
        }
    }

    /// Until the computer is done, or the time is over.
    fn run<T>(&mut self, computer: impl Future<Output = T>, secs: f32) -> Option<T> {
        let mut computer = pin!(computer);
        let end = Instant::now() + Duration::from_secs_f32(secs);
        while Instant::now() < end {
            for _ in 0..50 {
                self.step();
                if let Some(t) = poll(computer.as_mut()) {
                    return Some(t);
                }
            }
            std::thread::sleep(Duration::from_micros(200));
        }
        None
    }

    fn wait(&mut self, secs: f32) {
        assert!(self.run(std::future::pending::<()>(), secs).is_none());
    }

    /// Until the console has the port. Returns how long that took.
    fn wait_for_console(&mut self, most: f32) -> f32 {
        let start = Instant::now();
        while self.seen.borrow().speaks.last() == Some(&false) {
            self.wait(0.01);
            assert!(start.elapsed().as_secs_f32() < most, "the port does not come back");
        }
        self.seen.borrow_mut().commands.clear();
        self.wire.0.borrow_mut().ways[0].clear();
        self.wire.send(b"state\n");
        self.wait(0.05);
        assert_eq!(self.seen.borrow().commands, ["state"]);
        start.elapsed().as_secs_f32()
    }

    fn last(&self) -> Result<Done, Error> {
        self.ends.borrow().last().copied().unwrap()
    }
}

type Disk = hand_fs::Volume<'static, SparseDisk>;

struct Slot(Rc<RefCell<Disk>>);

impl Cards for Slot {
    type Device = SparseDisk;
    #[expect(clippy::await_holding_refcell_ref, reason = "a disk in memory never waits")]
    async fn with<T>(
        &mut self,
        f: impl AsyncFnOnce(&mut hand_fs::Volume<'_, SparseDisk>) -> Result<T, Failed>,
    ) -> Result<T, Failed> {
        f(&mut self.0.borrow_mut()).await
    }
}

/// As [`paired`], with a card for files.
fn with_card() -> (Desk, Secret, Rc<RefCell<Disk>>) {
    let cache = Box::leak(Box::new([CacheSlot::EMPTY; 8]));
    let disk = blank(FsKind::ExFat, 8, 64 << 11);
    let card = embassy_futures::block_on(hand_fs::Volume::mount(disk, cache, MountOptions::default())).unwrap();
    let card = Rc::new(RefCell::new(card));
    let files: &'static incoming::Desk = Box::leak(Box::new(incoming::Desk::new()));
    let (mut d, key) = paired_with(Some(files));
    let (task, slot) = (std::mem::replace(&mut d.task, Box::pin(async {})), card.clone());
    d.task = Box::pin(async move {
        let mut m = Box::new(hand_system::put::Memory::new());
        embassy_futures::join::join(task, files.keep(|| Slot(slot.clone()), &mut m, || ())).await;
    });
    (d, key, card)
}

/// A device that knows this computer, by the same port.
fn paired() -> (Desk, Secret) {
    paired_with(None)
}

fn paired_with(files: Option<&'static incoming::Desk>) -> (Desk, Secret) {
    let (mut unit, mut session) = Unit::with_sync(&Parts::new(), Some(NOW));
    let id = unit.stage.sys.add_note();
    assert!(unit.stage.sys.note_text(id).unwrap().splice(0..0, "From the device"));
    unit.stage.open(Id::Pair, 0);
    unit.wait(3000);
    session.files = files;
    let services::Pairing::Code(code) = unit.stage.sys.pairing() else { panic!("no code") };
    let mut d = Desk::new(unit, session);
    // The rest of a line that nobody has finished must not become a command.
    d.wire.send(b"hello\nkey ");
    let (wire, me) = (d.wire.clone(), me());
    let key = d.run(
        async {
            let line = hail(&wire, 1).await;
            pair(line, &code, &me, &[3; 80 + RANDOM], &mut Box::new(Memory::NEW)).await.map(|p| p.key)
        },
        10.0,
    );
    let key = key.unwrap().unwrap_or_else(|e| panic!("{e:?}"));
    d.wait(0.05);
    assert_eq!(d.last(), Ok(Done::Paired(me.name)));
    assert_eq!(d.seen.borrow().commands, ["hello"]);
    assert_eq!(d.seen.borrow().speaks, [false]);
    let back = d.wait_for_console(2.0);
    assert!(back > 0.2, "{back}");
    d.unit.stage.home();
    d.wire.heard();
    (d, key)
}

/// Fetches all there is; returns how many records.
async fn sync(wire: &Wire, key: &Secret, x: u32) -> Result<usize, Error> {
    let line = hail(wire, x).await;
    let mut memory = Box::new(Memory::NEW);
    let (mut c, _) = Client::open(line, key, &me(), false, &[x as u8; RANDOM], &mut memory).await?;
    let (mut ids, mut got) = (Vec::new(), 0);
    let listed = c.list(|e| ids.extend(e.filter(|e| !e.deleted).map(|e| e.id))).await?;
    c.get(&ids, |_, r| got += usize::from(r.is_some())).await?;
    c.finish(listed.change).await?;
    Ok(got)
}

#[test]
fn the_console_and_two_sessions() {
    let (mut d, key) = paired();
    let wire = d.wire.clone();
    for x in [5, 6] {
        assert_eq!(d.run(sync(&wire, &key, x), 10.0), Some(Ok(1)));
        d.wait(0.05);
        assert!(matches!(d.last(), Ok(Done::Synced { .. } | Done::Looked)), "{:?}", d.last());
        // The word that it is over is the last thing, and on a line of its own.
        let mut end = word(Word::End, &number(u32::to_le_bytes(x))).to_vec();
        end.push(b'\n');
        assert!(wire.heard().ends_with(&end));
    }
    d.wait_for_console(2.0);
    let c = d.port.counts();
    assert_eq!((c.sessions, c.refused, c.pulled, c.stuck, c.anew), (3, 0, 0, 0, 0));
    assert!(c.bytes_in > 500 && c.bytes_out > 500);
}

#[test]
fn a_pulled_cable() {
    let (mut d, key) = paired();
    let wire = d.wire.clone();
    // The owner has not answered yet.
    let mut memory = Box::new(Memory::NEW);
    let opened = d.run(
        async { Client::open(hail(&wire, 9).await, &key, &me(), false, &[1; RANDOM], &mut memory).await.is_ok() },
        5.0,
    );
    assert_eq!(opened, Some(true));
    wire.0.borrow_mut().plugged = false;
    d.wait(1.8);
    assert_eq!(d.last(), Err(Error::Cut));
    assert_eq!((d.port.counts().pulled, d.port.is_busy()), (1, false));
    assert!(d.unit.stage.sys.syncing().is_none());
    wire.0.borrow_mut().plugged = true;
    d.wait_for_console(1.0);
    wire.heard();
    assert_eq!(d.run(sync(&wire, &key, 7), 10.0), Some(Ok(1)));
}

/// The computer's program hangs and takes nothing.
#[test]
fn nobody_takes_what_is_sent() {
    let (mut d, key) = paired();
    let wire = d.wire.clone();
    let mut memory = Box::new(Memory::NEW);
    let c =
        d.run(async { Client::open(hail(&wire, 9).await, &key, &me(), false, &[1; RANDOM], &mut memory).await }, 5.0);
    let Some(Ok((mut c, _))) = c else { panic!("not open") };
    wire.0.borrow_mut().reads = false;
    // The device's answer fits into the hardware and stays there.
    assert!(d.run(c.list(|_| ()), 5.0).is_none());
    assert_eq!(d.port.counts().stuck, 0);
    let took = d.wait_for_console(9.0);
    assert!(took > 4.0, "{took}");
    assert_eq!((d.last(), d.port.counts().stuck), (Err(Error::Cut), 1));
}

/// The program was killed while the owner is asked, and somebody types a command:
/// that one is lost, and the next one works.
#[test]
fn a_command_ends_the_waiting() {
    let (mut d, key) = paired();
    let wire = d.wire.clone();
    d.agrees = false;
    let mut sync = Box::pin(sync(&wire, &key, 7));
    let start = Instant::now();
    while d.unit.stage.sys.asked().is_none() {
        assert!(d.run(sync.as_mut(), 0.05).is_none());
        assert!(start.elapsed().as_secs() < 20, "no question");
    }
    d.seen.borrow_mut().commands.clear();
    wire.send(b"state\n");
    d.wait(0.05);
    assert!(d.unit.stage.sys.asked().is_none() && d.seen.borrow().commands.is_empty());
    d.wait_for_console(1.0);
}

/// All that the session has written arrives before the end, also if the
/// computer is slow. And a line that leads nowhere says so each time.
#[test]
fn a_line_to_its_end() {
    let (wire, port) = (Wire::new(), Port::new());
    let ((rx, tx), seen) = (wire.device(), Rc::new(RefCell::new(Seen { serves: true, ..Seen::default() })));
    let mut outside = Bench(seen, wire.clone());
    let mut keep = pin!(port.keep(rx, tx, &mut outside));
    let mut go = |work: Pin<&mut dyn Future<Output = ()>>, ms: u32| {
        let mut work = work;
        for _ in 0..ms {
            assert!(poll(keep.as_mut()).is_none());
            if poll(work.as_mut()).is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        false
    };
    let n = number([3; 4]);
    wire.send(&word(Word::Asks, &n));
    assert!(!go(pin!(std::future::pending::<()>()), 5));
    wire.send(&[0xf5, 1, 2]);
    wire.heard();
    assert!(go(
        pin!(async {
            let mut line = port.computer(|| false).await;
            assert_eq!(line.read(&mut [0; 9]).await, Ok(3));
            // Stays on the way when the line is let go.
            line.write_all(&[7; 200]).await.unwrap();
        }),
        1000
    ));
    let mut got = Vec::new();
    for _ in 0..20 {
        go(pin!(std::future::pending::<()>()), 3);
        got.extend(wire.heard());
    }
    assert_eq!(got.iter().filter(|b| **b == 7).count(), 200);
    assert_eq!(got[200..220], word(Word::End, &n));

    // Another one; the computer goes away.
    wire.send(&word(Word::Asks, &n));
    assert!(!go(pin!(std::future::pending::<()>()), 5));
    wire.send(&[0xf5, 1, 2]);
    wire.send(&word(Word::End, &n));
    assert!(go(
        pin!(async {
            let mut line = port.computer(|| false).await;
            // What came before the end still counts.
            assert_eq!(line.read(&mut [0; 9]).await, Ok(3));
            for _ in 0..3 {
                assert_eq!(line.read(&mut [0; 9]).await, Err(ErrorKind::ConnectionReset));
                assert_eq!(line.write(&[1]).await, Err(ErrorKind::ConnectionReset));
            }
        }),
        1000
    ));
}

/// The program is killed, and the next one is begun at once.
#[test]
fn a_program_that_begins_anew() {
    let (mut d, key) = paired();
    let wire = d.wire.clone();
    let mut memory = Box::new(Memory::NEW);
    let c =
        d.run(async { Client::open(hail(&wire, 9).await, &key, &me(), false, &[1; RANDOM], &mut memory).await }, 5.0);
    let Some(Ok((c, _))) = c else { panic!("not open") };
    // In the middle of a frame.
    wire.send(&[0xf5, 6, 200, 0, 0, 1, 2, 3]);
    std::mem::forget(c);
    assert_eq!(d.run(sync(&wire, &key, 7), 5.0), Some(Ok(1)));
    assert_eq!((d.port.counts().anew, d.port.counts().sessions), (1, 3));
    assert_eq!(d.ends.borrow()[1], Err(Error::Cut));
}

/// Sends the first `pieces` of a file, and all of it if there are no more.
/// Then it is as if the program had been killed.
async fn send(wire: &Wire, key: &Secret, x: u32, bytes: &[u8], pieces: usize) -> Result<(), Error> {
    let mut memory = Box::new(Memory::NEW);
    let line = hail(wire, x).await;
    let mut c = Files::open(line, key, &me(), &[x as u8; RANDOM], &mut memory).await?;
    c.offer(&Offer { count: 1, bytes: bytes.len() as u64, folder: "/Music", replace: None }).await?;
    assert_eq!(c.file("a", bytes.len() as u64, &Sha256::digest(bytes).into()).await?, Way::At(0));
    for b in bytes.chunks(PIECE).take(pieces) {
        c.piece(b).await?;
        c.way().await?;
    }
    if pieces * PIECE >= bytes.len() { c.finish().await } else { Ok(()) }
}

/// Killed in the middle of a file, with half a frame on its way: the next one
/// is served at once, and nothing of the first counts.
#[test]
fn files_that_begin_anew() {
    let (mut d, key, card) = with_card();
    let (wire, bytes) = (d.wire.clone(), vec![7; 5 * PIECE]);
    for reads in [true, false] {
        assert_eq!(d.run(send(&wire, &key, 7, &bytes, 2), 10.0), Some(Ok(())));
        // Nobody takes what the device says any more, or it still goes somewhere.
        wire.0.borrow_mut().reads = reads;
        wire.send(&[&[0xf5, 6, 0, 16, !(6 ^ 16)][..], &[1; 1500]].concat());
        d.wait(0.05);
        assert_eq!(card.try_borrow_mut().map(|mut c| there(&mut c, "/Music/a")).unwrap(), None);
        wire.0.borrow_mut().reads = true;
        let start = Instant::now();
        assert_eq!(d.run(send(&wire, &key, 8, &bytes, 5), 10.0), Some(Ok(())));
        assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
        let ends = d.ends.borrow().clone();
        assert!(matches!(ends[ends.len() - 2..], [Err(Error::Cut), Ok(Done::Took { files: 1, .. })]), "{ends:?}");
        let mut c = card.borrow_mut();
        assert_eq!(there(&mut c, "/Music/a"), Some(bytes.len() as u64));
        embassy_futures::block_on(c.remove("/Music/a")).unwrap();
    }
    assert_eq!(d.port.counts().anew, 2);
}

fn there(card: &mut Disk, path: &str) -> Option<u64> {
    embassy_futures::block_on(async { Some(card.open(path, OpenMode::Read).await.ok()?.size()) })
}

/// And if nobody comes after it, the console has the port again soon, without
/// the patience that a sync needs.
#[test]
fn files_that_stop_coming() {
    let (mut d, key, card) = with_card();
    let (wire, bytes) = (d.wire.clone(), vec![7; 5 * PIECE]);
    assert_eq!(d.run(send(&wire, &key, 7, &bytes, 2), 10.0), Some(Ok(())));
    let took = d.wait_for_console(30.0);
    assert!((8.0..20.0).contains(&took), "{took}");
    assert_eq!(d.last(), Err(Error::Late));
    assert_eq!(there(&mut card.borrow_mut(), "/Music/a"), None);
}

/// The console works all the same, and the next computer hears a no.
#[test]
fn an_interface_that_stands_still() {
    let (mut d, key) = paired();
    let wire = d.wire.clone();
    d.runs = false;
    let mut sync_ = Box::pin(sync(&wire, &key, 7));
    assert!(d.run(sync_.as_mut(), 0.3).is_none());
    drop(sync_);
    wire.send(&word(Word::End, &number([7, 0, 0, 0])));
    d.wait_for_console(2.0);
    wire.heard();
    wire.send(&word(Word::Asks, &number([8, 0, 0, 0])));
    d.wait(5.5);
    let no = word(Word::No, &number([8, 0, 0, 0]));
    assert!(wire.heard().windows(LEN).any(|w| w == no));
    assert_eq!(d.port.counts().refused, 1);
    d.wait_for_console(1.0);
    // It goes on, and finds that its computer has gone.
    d.runs = true;
    d.wait(0.05);
    assert_eq!((d.last(), d.port.is_busy()), (Err(Error::Cut), false));
    assert_eq!(d.run(sync(&wire, &key, 9), 10.0), Some(Ok(1)));
}

#[test]
fn a_lock_ends_it_and_says_so() {
    let (mut d, key) = paired();
    let wire = d.wire.clone();
    let mut memory = Box::new(Memory::NEW);
    let c =
        d.run(async { Client::open(hail(&wire, 9).await, &key, &me(), false, &[1; RANDOM], &mut memory).await }, 5.0);
    assert!(matches!(c, Some(Ok(_))));
    wire.heard();
    d.unit.stage.keys(&[hand_ui::Key::Lock]);
    d.wait(0.05);
    assert_eq!(wire.heard()[..LEN], word(Word::End, &number([9, 0, 0, 0])));
    d.wait_for_console(1.0);
}

#[test]
fn a_start_without_the_sync() {
    let (mut d, _) = paired();
    d.seen.borrow_mut().serves = false;
    d.wire.send(&word(Word::Asks, &number([1; 4])));
    d.wait(0.05);
    assert_eq!(d.wire.heard()[..LEN], word(Word::No, &number([1; 4])));
    d.wait_for_console(1.0);
}

/// Whatever is damaged on the way, the port comes back, and no part of a frame
/// is a command.
#[test]
fn damaged_on_the_way() {
    let (mut d, key) = paired();
    let wire = d.wire.clone();
    for every in [7, 23, 61, 97, 131, 170, 211, 260, 307, 401] {
        (wire.0.borrow_mut().damage, wire.0.borrow_mut().sent) = (Some(every), 0);
        d.seen.borrow_mut().commands.clear();
        let done = d.run(sync(&wire, &key, every), 0.4);
        assert!(!matches!(done, Some(Ok(_))) || every > 300, "{every}: {done:?}");
        assert!(d.seen.borrow().commands.is_empty());
        wire.0.borrow_mut().damage = None;
        // The program gives up.
        wire.send(&word(Word::End, &number(every.to_le_bytes())));
        d.wait_for_console(7.0);
    }
    assert_eq!(d.run(sync(&wire, &key, 1), 10.0), Some(Ok(1)));
}

/// Puts these notes, each in one piece, and says which counters they have then.
async fn put(wire: &Wire, key: &Secret, x: u32, notes: &[(u32, u32, usize)]) -> Result<Vec<u32>, Error> {
    let line = hail(wire, x).await;
    let mut memory = Box::new(Memory::NEW);
    let (mut c, started) = Client::open(line, key, &me(), false, &[x as u8; RANDOM], &mut memory).await?;
    // The numbers of this computer.
    let id = |n: u32| u32::from(started.replica) << 24 | n;
    let new = notes.iter().filter(|n| n.1 == 0).count() as u32;
    let mut what = Changes::default();
    what.kinds[usize::from(Kind::NOTE.0)] = Count { new, changed: notes.len() as u32 - new, ..Count::default() };
    let mut made = Vec::new();
    let text = char::from(b'a' + (x % 26) as u8).to_string().repeat(34_000);
    let mut buf = vec![0; 40_000];
    let class = |id: u32| Class { private: id.is_multiple_of(2), ..Class::new(Kind::NOTE) };
    for (n, over, len) in notes {
        if *over != 0 {
            let content = Note { text: &text[..*len], uid: "" }.encode(&mut buf).unwrap();
            what.old = what.old.and(room_for_copy(class(*n), content));
        }
    }
    assert_ne!(c.propose(&what).await?, 0);
    for (n, over, len) in notes {
        let content = Note { text: &text[..*len], uid: "" }.encode(&mut buf).unwrap();
        c.put(&Record { id: id(*n), change: *over, modified: 0, class: class(*n), content }).await?;
        made.push(c.stored(id(*n)).await?.expect("stored"));
    }
    c.finish(0).await?;
    Ok(made)
}

/// How long the interface has to wait at most: a note of 32 KB with a copy of
/// the old one, in a store that is as good as full and has to be tidied.
#[test]
fn the_longest_piece() {
    let (mut d, key) = paired();
    let wire = d.wire.clone();
    let mut notes: Vec<_> = (0..60).map(|i| (1000 + i, 0, 32_000)).collect();
    notes.extend((60..1100).map(|i| (1000 + i, 0, 900 + i as usize % 200)));
    let mut x = 20;
    let mut go = |d: &mut Desk, notes: &mut [(u32, u32, usize)]| {
        x += 1;
        d.longest = Default::default();
        let made = d.run(put(&wire, &key, x, notes), 60.0).expect("in time").unwrap_or_else(|e| panic!("{e:?}"));
        notes.iter_mut().zip(made).for_each(|(n, c)| n.1 = c);
        d.wait(0.02);
        d.longest.0
    };
    let mut most = go(&mut d, &mut notes);
    for round in 0..3 {
        // Between them the owner uses the device, which tidies up.
        if round % 2 == 0 {
            d.unit.wait(2000);
        }
        most = most.max(go(&mut d, &mut notes[..60]));
        most = most.max(go(&mut d, &mut notes[60..120]));
    }
    // With more rounds it was 1.4 s. Keys and fingers are kept meanwhile, and
    // the dog waits for 20 s.
    println!("{most} ms");
    assert!((700..2000).contains(&most), "{most} ms");
}

/// Somebody else than the sync waits for a computer: it gets the next one, and
/// only that one, also if there is no sync.
#[test]
fn the_next_computer_is_for_somebody_else() {
    let (mut d, key) = paired();
    let wire = d.wire.clone();
    let (port, sessions) = (d.port, d.ends.borrow().len());
    // Nobody comes.
    assert!(matches!(d.run(port.other(embassy_time::Duration::from_millis(50)), 5.0), Some(None)));
    d.seen.borrow_mut().serves = false;
    let bench = async {
        let mut line = port.other(embassy_time::Duration::from_secs(5)).await.unwrap();
        let mut b = [0; 3];
        line.read_exact(&mut b).await.unwrap();
        line.write_all(b"yes").await.unwrap();
        b
    };
    let tool = async {
        let mut end = hail(&wire, 4).await;
        end.write_all(&[0xf5, 1, 2]).await.unwrap();
        // A new line comes after the word.
        let mut b = [0; 4];
        end.read_exact(&mut b).await.unwrap();
        b
    };
    let both = d.run(embassy_futures::join::join(bench, tool), 10.0);
    assert_eq!(both, Some(([0xf5, 1, 2], *b"\nyes")));
    d.wait_for_console(2.0);
    assert_eq!(d.ends.borrow().len(), sessions);
    d.seen.borrow_mut().serves = true;
    wire.heard();
    assert_eq!(d.run(sync(&wire, &key, 7), 10.0), Some(Ok(1)));
}

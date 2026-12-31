//! Devices with [`post`] on a network that exists only in memory, with a clock
//! that runs as fast as the test does.
#![allow(dead_code)] // each test takes what it needs

use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embedded_io_async::{ErrorKind, ErrorType, Read, Write};
use hand_rns::frame::{Decoder, Framing};
use hand_rns::identity::Identity;
use hand_rns::lxmf::delivery_address;
use hand_rns::stamp::{Job, STAMP, Search, Work};
use hand_system::post::{self, Account, Became, Buffers, Known, Piece, Worker};
use hand_system::ssh::Dial;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::poll_fn;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

pub type Line = post::Line<NoopRawMutex>;

/// A day of the year 2026, in seconds since 1970.
pub const DAY: u32 = 1_790_000_000;

thread_local!(static SEED: Cell<u64> = const { Cell::new(1) });

/// Numbers that are the same in each run, and good for nothing else.
pub fn dice(out: &mut [u8]) {
    for part in out.chunks_mut(8) {
        let x = SEED.get().wrapping_add(0x9e37_79b9_7f4a_7c15);
        SEED.set(x);
        let y = (x ^ x >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (y ^ y >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        part.copy_from_slice(&(z ^ z >> 31).to_le_bytes()[..part.len()]);
    }
}

pub struct Dice;

impl hand_rns::Random for Dice {
    fn fill(&mut self, out: &mut [u8]) {
        dice(out);
    }
}

#[derive(Clone, Default)]
pub struct Clock(Rc<Cell<u64>>);

impl Clock {
    pub fn ms(&self) -> u64 {
        self.0.get()
    }
}

impl hand_ssh::Time for Clock {
    fn now(&self) -> u64 {
        self.ms()
    }
    async fn sleep(&self, ms: u64) {
        let end = self.ms() + ms;
        poll_fn(|_| if self.ms() >= end { Poll::Ready(()) } else { Poll::Pending }).await;
    }
}

/// Both directions of a connection, as the server sees them.
#[derive(Default)]
pub struct Cable {
    pub up: RefCell<VecDeque<u8>>,
    pub down: RefCell<VecDeque<u8>>,
    pub open: Cell<bool>,
    /// The server takes nobody.
    pub shut: Cell<bool>,
    /// It takes nothing out of `up`, which is full after so many bytes.
    pub room: Cell<usize>,
    pub dialled: Cell<u32>,
}

pub struct End<'c>(&'c Cable);

impl ErrorType for End<'_> {
    type Error = ErrorKind;
}

impl Read for End<'_> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, ErrorKind> {
        poll_fn(|_| {
            let mut d = self.0.down.borrow_mut();
            let n = d.len().min(buf.len());
            if n == 0 && self.0.open.get() {
                return Poll::Pending;
            }
            d.drain(..n).zip(buf.iter_mut()).for_each(|(b, to)| *to = b);
            Poll::Ready(Ok(n))
        })
        .await
    }
}

impl Write for End<'_> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, ErrorKind> {
        poll_fn(|_| {
            let mut u = self.0.up.borrow_mut();
            let n = self.0.room.get().saturating_sub(u.len()).min(buf.len());
            if !self.0.open.get() {
                return Poll::Ready(Err(ErrorKind::ConnectionReset));
            }
            if n == 0 {
                return Poll::Pending;
            }
            u.extend(&buf[..n]);
            Poll::Ready(Ok(n))
        })
        .await
    }
    async fn flush(&mut self) -> Result<(), ErrorKind> {
        Ok(())
    }
}

struct Plug(Rc<Cable>);

impl Dial for Plug {
    type Reader<'a> = End<'a>;
    type Writer<'a> = End<'a>;
    async fn dial(&mut self, address: &str, port: u16) -> Option<(End<'_>, End<'_>)> {
        assert_eq!((address, port), ("192.0.2.1", 4242), "only where the owner wants to go");
        self.0.dialled.set(self.0.dialled.get() + 1);
        if self.0.shut.get() {
            return None;
        }
        self.0.up.borrow_mut().clear();
        self.0.down.borrow_mut().clear();
        self.0.open.set(true);
        Some((End(&self.0), End(&self.0)))
    }
    fn close(&mut self) {
        self.0.open.set(false);
    }
}

/// Works a little whenever somebody looks.
#[derive(Default)]
pub struct Slow {
    search: RefCell<Option<Search>>,
    /// The work that was asked for, one after the other.
    pub asked: RefCell<Vec<Work>>,
    pub stopped: Cell<bool>,
}

/// The end for `run`.
struct Hand(Rc<Slow>);

impl Worker for Hand {
    fn begin(&self, job: Job) {
        self.0.asked.borrow_mut().push(job.least());
        *self.0.search.borrow_mut() = Some(job.into());
    }
    async fn found(&self) -> [u8; STAMP] {
        poll_fn(|_| {
            let mut s = self.0.search.borrow_mut();
            match s.as_mut().filter(|_| !self.0.stopped.get()).and_then(|s| s.step(20_000)) {
                Some(stamp) => {
                    *s = None;
                    Poll::Ready(stamp)
                }
                None => Poll::Pending,
            }
        })
        .await
    }
}

pub struct Device {
    pub line: &'static Line,
    pub cable: Rc<Cable>,
    pub worker: Rc<Slow>,
    pub me: Identity,
    pub online: bool,
    /// What its screens have heard.
    pub pieces: Vec<Piece>,
    pub became: Vec<(u32, Became)>,
    pub heard: Vec<post::Heard>,
    /// The work for its announces.
    pub made: Option<[u8; STAMP]>,
    /// Its screens look for news.
    pub looks: bool,
    decoder: Decoder,
    task: Pin<Box<dyn Future<Output = ()>>>,
}

pub fn account(secret: [u8; 64], name: &str) -> Account {
    Account {
        server: "192.0.2.1".into(),
        port: 4242,
        secret,
        name: name.into(),
        stamp: None,
        on: true,
        by_itself: false,
        strangers: true,
    }
}

impl Device {
    pub fn new(clock: &Clock, name: &str) -> Self {
        let me = Identity::generate(&mut Dice);
        let d = Self::again(clock, me.to_bytes());
        d.line.set_account(Some(&account(me.to_bytes(), name)));
        d
    }

    /// One that has nobody to be yet, as after a start.
    pub fn again(clock: &Clock, secret: [u8; 64]) -> Self {
        let line: &'static Line = Box::leak(Box::default());
        let cable = Rc::new(Cable { room: Cell::new(4096), ..Cable::default() });
        let worker = Rc::new(Slow::default());
        let (mut plug, clock, w) = (Plug(cable.clone()), clock.clone(), Hand(worker.clone()));
        let task = Box::pin(async move {
            let mut buffers = Box::new(Buffers::new());
            post::run(line, &mut plug, &clock, dice, &w, Work::whole(8), &mut buffers).await;
        });
        Self {
            line,
            cable,
            worker,
            me: Identity::from_bytes(&secret),
            online: true,
            pieces: vec![],
            became: vec![],
            heard: vec![],
            made: None,
            looks: true,
            decoder: Decoder::new(Framing::Hdlc),
            task,
        }
    }

    pub fn address(&self) -> [u8; 16] {
        delivery_address(self.me.public())
    }

    pub fn known(&self) -> Known {
        Known { address: self.address(), mine: true, public: Some(*self.me.public()) }
    }

    /// The packets that it has sent since the last time.
    pub fn sent(&mut self) -> Vec<Vec<u8>> {
        let bytes: Vec<u8> = self.cable.up.borrow_mut().drain(..).collect();
        bytes.into_iter().filter_map(|b| self.decoder.push(b).map(<[u8]>::to_vec)).collect()
    }

    pub fn give(&self, packet: &[u8]) {
        if self.cable.open.get() {
            self.cable.down.borrow_mut().extend(Framing::Hdlc.encode(packet));
        }
    }

    pub fn cut(&self) {
        self.cable.open.set(false);
    }

    fn turn(&mut self, clock: &Clock) {
        self.line.set_world(self.online, DAY + (clock.ms() / 1000) as u32, clock.ms());
        assert!(self.task.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_pending());
        if self.looks {
            self.pieces.extend(std::iter::from_fn(|| self.line.piece()));
            self.became.extend(std::iter::from_fn(|| self.line.became()));
            self.heard.extend(std::iter::from_fn(|| self.line.heard()));
            self.made = self.line.made().or(self.made);
        }
    }

    pub fn texts(&self) -> Vec<&str> {
        self.pieces.iter().map(|p| &*p.text).collect()
    }
}

/// Lets time pass, 20 ms at a time. `hub` sees every packet and says whether
/// the others get it.
pub fn pass(clock: &Clock, all: &mut [&mut Device], ms: u64, mut hub: impl FnMut(usize, &[u8]) -> bool) {
    let end = clock.ms() + ms;
    while clock.ms() < end {
        // Several times: one step may follow from another.
        for _ in 0..4 {
            for d in all.iter_mut() {
                d.turn(clock);
            }
            for i in 0..all.len() {
                for p in all[i].sent() {
                    if hub(i, &p) {
                        all.iter().enumerate().filter(|(j, _)| *j != i).for_each(|(_, d)| d.give(&p));
                    }
                }
            }
        }
        clock.0.set(clock.ms() + 20);
    }
}

/// A hub that carries everything.
pub fn all(_: usize, _: &[u8]) -> bool {
    true
}

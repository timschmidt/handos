//! Two network cards with a cable between them, and tasks of their own, as the
//! firmware has them.
#![allow(dead_code)] // each test takes what it needs

use embassy_net_driver::{Capabilities, Driver, HardwareAddress, LinkState, RxToken, TxToken};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Wake, Waker};
use std::time::{Duration, Instant};

/// What is on its way in one direction, and who waits for it.
#[derive(Default)]
struct Lane {
    frames: VecDeque<Vec<u8>>,
    waits: Option<Waker>,
}

/// One end of the cable. It loses nothing unless it is cut.
pub struct Card {
    comes: Rc<RefCell<Lane>>,
    goes: Rc<RefCell<Lane>>,
    number: u8,
    pub cut: Rc<Cell<bool>>,
}

pub fn cable() -> (Card, Card) {
    let (a, b, cut) = (Rc::<RefCell<Lane>>::default(), Rc::<RefCell<Lane>>::default(), Rc::<Cell<bool>>::default());
    let near = Card { comes: a.clone(), goes: b.clone(), number: 1, cut: cut.clone() };
    (near, Card { comes: b, goes: a, number: 2, cut })
}

pub struct Came(Vec<u8>);

impl RxToken for Came {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(mut self, f: F) -> R {
        f(&mut self.0)
    }
}

pub struct Goes<'a>(&'a RefCell<Lane>, bool);

impl TxToken for Goes<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut frame = vec![0; len];
        let r = f(&mut frame);
        if self.1 {
            return r;
        }
        let mut lane = self.0.borrow_mut();
        lane.frames.push_back(frame);
        if let Some(w) = lane.waits.take() {
            w.wake();
        }
        r
    }
}

impl Driver for Card {
    type RxToken<'a> = Came;
    type TxToken<'a> = Goes<'a>;

    fn receive(&mut self, cx: &mut Context<'_>) -> Option<(Came, Goes<'_>)> {
        let mut lane = self.comes.borrow_mut();
        let Some(frame) = lane.frames.pop_front() else {
            lane.waits = Some(cx.waker().clone());
            return None;
        };
        Some((Came(frame), Goes(&self.goes, self.cut.get())))
    }
    fn transmit(&mut self, _: &mut Context<'_>) -> Option<Goes<'_>> {
        Some(Goes(&self.goes, self.cut.get()))
    }
    fn link_state(&mut self, _: &mut Context<'_>) -> LinkState {
        LinkState::Up
    }
    fn capabilities(&self) -> Capabilities {
        let mut c = Capabilities::default();
        c.max_transmission_unit = 1514;
        c
    }
    fn hardware_address(&self) -> HardwareAddress {
        HardwareAddress::Ethernet([2, 0, 0, 0, 0, self.number])
    }
}

struct Flag(AtomicBool);

impl Wake for Flag {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Relaxed);
    }
}

type Task<'a> = Pin<Box<dyn Future<Output = ()> + 'a>>;

/// Each has its own waker, which `join` does not give.
#[derive(Default)]
pub struct Tasks<'a>(Vec<(Task<'a>, Arc<Flag>)>);

impl<'a> Tasks<'a> {
    /// One that never ends.
    pub fn add(&mut self, work: impl Future + 'a) {
        let work = async {
            work.await;
        };
        self.0.push((Box::pin(work), Arc::new(Flag(AtomicBool::new(true)))));
    }

    /// Lets each work that was woken, until all sleep, but not for ever.
    /// Returns how often somebody was.
    pub fn settle(&mut self) -> usize {
        let mut polls = 0;
        loop {
            let before = polls;
            for (task, flag) in &mut self.0 {
                if flag.0.swap(false, Ordering::Relaxed) {
                    polls += 1;
                    let waker = Waker::from(flag.clone());
                    assert!(task.as_mut().poll(&mut Context::from_waker(&waker)).is_pending(), "a task has ended");
                }
            }
            if polls == before || polls > 10_000 {
                return polls;
            }
        }
    }
}

/// Lets `tasks` work until `f` finds something, in real time.
#[track_caller]
pub fn until<T>(tasks: &mut Tasks<'_>, what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        tasks.settle();
        if let Some(t) = f() {
            return t;
        }
        std::thread::sleep(Duration::from_micros(200));
    }
    panic!("no {what}");
}

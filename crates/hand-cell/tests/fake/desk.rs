//! Somebody who wants something of the modem, and a clock that runs as fast as nothing happens.
#![allow(dead_code, reason = "each user takes what it needs")]

use crate::fake::Fake;
use core::cell::{Cell, RefCell};
use core::future::{Future, poll_fn};
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use embedded_io_async::{ErrorType, Read, Write};
use hand_cell::{Body, Call, Clock, Ended, Fate, Modem, Order, Owner, Pins, Radio, Work};
use std::collections::VecDeque;
use std::rc::Rc;

/// The modem, the clock and what was told, for the test and for the driver.
#[derive(Clone)]
pub struct Bench(pub Rc<Inner>);

pub struct Inner {
    pub fake: RefCell<Fake>,
    now: Cell<u64>,
    /// The earliest that somebody sleeps for.
    until: Cell<u64>,
    pub on: Cell<bool>,
    changed: Cell<bool>,
    pub orders: RefCell<VecDeque<Order>>,
    pub radio: RefCell<Radio>,
    /// Every state that was told.
    pub states: RefCell<Vec<Radio>>,
    pub call: RefCell<Option<Call>>,
    pub calls: RefCell<Vec<Call>>,
    pub ended: RefCell<Vec<Ended>>,
    pub missed: RefCell<Vec<String>>,
    pub sent: RefCell<Vec<(u32, Fate)>>,
    pub messages: RefCell<Vec<(String, u32, String, Body)>>,
    /// Room for a message, and whether what is there is written down.
    pub room: Cell<bool>,
    pub kept: Cell<bool>,
    pub time: Cell<Option<(u32, i8)>>,
}

impl Bench {
    pub fn new(fake: Fake) -> Self {
        Self(Rc::new(Inner {
            fake: RefCell::new(fake),
            now: Cell::new(0),
            until: Cell::new(u64::MAX),
            on: Cell::new(false),
            changed: Cell::new(false),
            orders: RefCell::default(),
            radio: RefCell::default(),
            states: RefCell::default(),
            call: RefCell::default(),
            calls: RefCell::default(),
            ended: RefCell::default(),
            missed: RefCell::default(),
            sent: RefCell::default(),
            messages: RefCell::default(),
            room: Cell::new(true),
            kept: Cell::new(true),
            time: Cell::new(None),
        }))
    }

    /// Runs `test` beside the driver until it returns.
    pub fn run<T>(&self, test: impl AsyncFnOnce(Bench) -> T) -> T {
        let mut work = Box::new(Work::new());
        let mut modem = Modem::new(self.clone(), self.clone(), self.clone(), self.clone(), &mut work, 9);
        let mut driver = pin!(modem.run());
        let mut test = pin!(test(self.clone()));
        let mut cx = Context::from_waker(Waker::noop());
        let mut idle = 0;
        loop {
            let s = &*self.0;
            s.until.set(u64::MAX);
            s.fake.borrow_mut().set_time(s.now.get());
            if let Poll::Ready(t) = test.as_mut().poll(&mut cx) {
                return t;
            }
            assert!(driver.as_mut().poll(&mut cx).is_pending());
            let now = s.now.get();
            // What it has said already was not wanted.
            let next = s.fake.borrow().next().filter(|t| *t > now).unwrap_or(u64::MAX).min(s.until.get());
            idle = if next <= now { idle + 1 } else { 0 };
            assert!(idle < 10_000, "somebody turns in a circle");
            s.now.set(next.clamp(now, now + 1_000));
        }
    }

    /// Runs a driver that somebody else has made with this as its UART, pins and clock, until this moment.
    pub fn go(&self, mut driver: core::pin::Pin<&mut dyn Future<Output = ()>>, to: u64) {
        let s = &*self.0;
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            // Whoever woke it did not say so: twice does for what it says to itself.
            for _ in 0..2 {
                s.until.set(u64::MAX);
                s.fake.borrow_mut().set_time(s.now.get());
                assert!(driver.as_mut().poll(&mut cx).is_pending());
            }
            let now = s.now.get();
            if now >= to {
                return;
            }
            let next = s.fake.borrow().next().filter(|t| *t > now).unwrap_or(u64::MAX).min(s.until.get());
            s.now.set(next.clamp(now + 1, to));
        }
    }

    pub fn now(&self) -> u64 {
        self.0.now.get()
    }
    pub fn poke(&self) {
        self.0.changed.set(true);
    }
    pub fn switch(&self, on: bool) {
        self.0.on.set(on);
        self.poke();
    }
    pub fn order(&self, o: Order) {
        self.0.orders.borrow_mut().push_back(o);
        self.poke();
    }
    pub fn fake(&self) -> std::cell::RefMut<'_, Fake> {
        self.0.fake.borrow_mut()
    }
    pub async fn wait(&self, ms: u64) {
        Clock::sleep(self, ms).await;
    }
    /// Until this is so, or the test fails after so many ms.
    pub async fn until(&self, ms: u64, what: &str, f: impl Fn(&Inner) -> bool) {
        let end = self.now() + ms;
        while !f(&self.0) {
            if self.now() >= end {
                let i = &self.0;
                let heard = i.fake.borrow().heard.clone();
                panic!("not within {ms} ms: {what}; {:?} {heard:?}", i.radio.borrow());
            }
            self.wait(10).await;
        }
    }
}

impl Clock for Bench {
    fn now(&self) -> u64 {
        self.0.now.get()
    }
    fn sleep(&self, ms: u64) -> impl Future<Output = ()> {
        let (s, end) = (self.0.clone(), self.0.now.get() + ms);
        poll_fn(move |_| {
            if s.now.get() >= end {
                return Poll::Ready(());
            }
            s.until.set(s.until.get().min(end));
            Poll::Pending
        })
    }
}

impl Pins for Bench {
    fn supply(&mut self, on: bool) {
        self.fake().set_supply(on);
    }
    fn key(&mut self, pressed: bool) {
        self.fake().set_key(pressed);
    }
    fn reset(&mut self, held: bool) {
        self.fake().set_reset(held);
    }
}

impl ErrorType for Bench {
    type Error = core::convert::Infallible;
}

impl Read for Bench {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
        poll_fn(|_| match self.fake().read(buf) {
            0 => Poll::Pending,
            n => Poll::Ready(Ok(n)),
        })
        .await
    }
}

impl Write for Bench {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
        self.fake().write(buf);
        Ok(buf.len())
    }
    async fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

impl Owner for Bench {
    fn wanted(&self) -> bool {
        self.0.on.get()
    }
    fn changed(&self) -> impl Future<Output = ()> {
        poll_fn(|_| if self.0.changed.take() { Poll::Ready(()) } else { Poll::Pending })
    }
    fn order(&self, may_send: bool) -> Option<Order> {
        let mut all = self.0.orders.borrow_mut();
        let i = all.iter().position(|o| may_send || !matches!(o, Order::Send { .. }))?;
        all.remove(i)
    }
    fn radio(&self, r: &Radio) {
        *self.0.radio.borrow_mut() = r.clone();
        self.0.states.borrow_mut().push(r.clone());
    }
    fn call(&self, c: &Call) {
        *self.0.call.borrow_mut() = Some(c.clone());
        self.0.calls.borrow_mut().push(c.clone());
    }
    fn ended(&self, why: Ended) {
        *self.0.call.borrow_mut() = None;
        self.0.ended.borrow_mut().push(why);
    }
    fn missed(&self, number: &str) {
        self.0.missed.borrow_mut().push(number.into());
    }
    fn sent(&self, id: u32, fate: Fate) {
        self.0.sent.borrow_mut().push((id, fate));
    }
    fn message(&self, from: &str, sent: u32, text: &str, how: Body) -> bool {
        if self.0.room.get() {
            self.0.messages.borrow_mut().push((from.into(), sent, text.into(), how));
        }
        self.0.room.get()
    }
    fn kept(&self) -> bool {
        self.0.kept.get()
    }
    fn unix(&self) -> u32 {
        0
    }
    fn time(&self, unix: u32, quarters: i8) {
        self.0.time.set(Some((unix, quarters)));
    }
}

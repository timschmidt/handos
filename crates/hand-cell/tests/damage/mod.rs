//! What must never panic or go on for ever, whatever comes. Shared by the tests of the crate and `cargo xtask soak`.

use core::cell::Cell;
use core::future::{Future, poll_fn};
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use embedded_io_async::{ErrorType, Read, Write};
use hand_cell::gsm::Units;
use hand_cell::pdu::{MAX, Pdu, parse};
use hand_cell::{Body, Call, Clock, Ended, Fate, Modem, Order, Owner, Pins, Radio, Work};

/// A message with its service centre.
pub fn message(b: &[u8]) {
    let b = &b[..b.len().min(MAX)];
    let Some(centre) = b.first() else { return };
    let Some(len) = b.len().checked_sub(1 + usize::from(*centre)) else { return };
    if let Some(Pdu::Deliver(d)) = parse(b, len) {
        let (mut n, mut units) = (0, Units::default());
        d.letters(&mut units, |_| n += 1);
        assert!(n <= 160);
    }
}

/// What a modem says to a driver that does its usual things: a start, a message in the store, one that is sent, calls.
pub const TALK: &str = "\r\nOK\r\n\r\nOK\r\n\r\nOK\r\n\r\nOK\r\n\r\nOK\r\n\r\nOK\r\n\r\nOK\r\n\r\nOK\r\n\r\nOK\r\n\r\nOK\r\n\
    \r\n+CPIN: READY\r\n\r\nOK\r\n\r\nOK\r\n\r\n+CPMS: 1,180,1,180,1,180\r\n\r\nOK\r\n\r\nOK\r\n\
    \r\n+CREG: 1,1\r\n\r\nOK\r\n\r\n+CEREG: 1,1\r\n\r\nOK\r\n\r\n+CSQ: 18,99\r\n\r\nOK\r\n\
    \r\n+COPS: 0,0,\"Example\",7\r\n\r\nOK\r\n\r\n+CTZV: +4,26/12/31,11:00:00\r\nRING\r\n\r\n+CLIP: \"+1\",145\r\n\
    \r\n+CLCC: 1,1,4,0,0,\"+1\",145\r\n+CLCC: 2,1,5,0,0,\"\",128\r\n\r\nOK\r\n\r\nOK\r\n\r\nOK\r\n\r\nOK\r\n\r\nOK\r\n\r\nOK\r\n\
    \r\nOK\r\n\r\nOK\r\n\r\n+CMGL: 1,1,\"\",30\r\n\
    0891180978563412F0040B809010325476F80008022031611463630A30533093306B3061306F\r\n\r\nOK\r\n\
    \r\n+CMGR: 1,\"\",30\r\n0891180978563412F0040B809010325476F80008022031611463630A30533093306B3061306F\r\n\
    \r\nOK\r\n\r\nOK\r\n\r\n> +CMGS: 41\r\n\r\nOK\r\n\r\n+CDS: 25\r\n00062901810162211321000040622113210000400 0\r\n";

/// Everything that a modem says, cut at each OK: every command gets the next piece, whatever it was.
pub fn modem(said: &[u8]) {
    let world = World {
        said,
        at: Cell::new(0),
        end: Cell::new(0),
        now: Cell::new(0),
        until: Cell::new(0),
        order: Cell::new(0),
    };
    let mut work = Box::new(Work::new());
    let mut m = Modem::new(&world, &world, &world, &world, &mut work, 1);
    let mut run = pin!(m.run());
    let mut cx = Context::from_waker(Waker::noop());
    // Long enough for a start that fails, another one, and everything that is asked again.
    while world.now.get() < 400_000 {
        world.until.set(u64::MAX);
        assert!(run.as_mut().poll(&mut cx).is_pending());
        let next = world.until.get().max(world.now.get() + 1);
        world.now.set(next);
    }
}

struct World<'a> {
    said: &'a [u8],
    at: Cell<usize>,
    /// So much of it may be heard by now.
    end: Cell<usize>,
    now: Cell<u64>,
    until: Cell<u64>,
    order: Cell<u32>,
}

impl Clock for &World<'_> {
    fn now(&self) -> u64 {
        self.now.get()
    }
    fn sleep(&self, ms: u64) -> impl Future<Output = ()> {
        let end = self.now.get() + ms;
        poll_fn(move |_| {
            if self.now.get() >= end {
                return Poll::Ready(());
            }
            self.until.set(self.until.get().min(end));
            Poll::Pending
        })
    }
}

impl Pins for &World<'_> {
    fn supply(&mut self, _: bool) {}
    fn key(&mut self, _: bool) {}
    fn reset(&mut self, _: bool) {}
}

impl ErrorType for &World<'_> {
    type Error = core::convert::Infallible;
}

impl Read for &World<'_> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
        let rest = self.said.get(self.at.get()..self.end.get()).unwrap_or(&[]);
        if rest.is_empty() {
            return core::future::pending().await;
        }
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        self.at.set(self.at.get() + n);
        Ok(n)
    }
}

impl Write for &World<'_> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
        if matches!(buf.last(), Some(b'\r' | 0x1a)) {
            let rest = &self.said[self.end.get()..];
            let n = rest.windows(4).position(|w| w == b"OK\r\n" || w[..2] == *b"> ").map_or(rest.len(), |i| i + 4);
            self.end.set(self.end.get() + n);
        }
        Ok(buf.len())
    }
    async fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

impl Owner for &World<'_> {
    fn wanted(&self) -> bool {
        true
    }
    fn changed(&self) -> impl Future<Output = ()> {
        core::future::pending()
    }
    fn order(&self, may_send: bool) -> Option<Order> {
        let n = self.order.get();
        self.order.set(n + 1);
        match n {
            1 => Some(Order::Pin("1234".try_into().unwrap())),
            3 => Some(Order::Dial("112".try_into().unwrap())),
            5 => Some(Order::Answer),
            9 if may_send => {
                Some(Order::Send { id: 1, to: "1".try_into().unwrap(), text: "Hello".try_into().unwrap() })
            }
            12 => Some(Order::HangUp),
            _ => None,
        }
    }
    fn radio(&self, _: &Radio) {}
    fn call(&self, _: &Call) {}
    fn ended(&self, _: Ended) {}
    fn missed(&self, _: &str) {}
    fn sent(&self, _: u32, _: Fate) {}
    fn message(&self, _: &str, _: u32, _: &str, _: Body) -> bool {
        true
    }
    fn kept(&self) -> bool {
        true
    }
    fn unix(&self) -> u32 {
        0
    }
    fn time(&self, _: u32, _: i8) {}
}

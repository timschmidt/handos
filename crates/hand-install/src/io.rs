//! What a task wants of the port, and how the caller does it: one wish at a time.
use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use crate::Stop;

/// A wish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// Send all of this.
    Write(Vec<u8>),
    /// Whatever has come, as soon as there is something; nothing after so many ms.
    Read { ms: u32 },
    /// The two lines of the serial port. The chip's USB unit takes them as orders.
    Lines { dtr: bool, rts: bool },
    /// Wait.
    Sleep { ms: u32 },
}

/// What came of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Done,
    Bytes(Vec<u8>),
    /// The port is gone.
    Lost,
}

/// What is being done, for the page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Connect,
    Look,
    Read,
    Compare,
    Write,
    Switch,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Progress {
    pub stage: Stage,
    /// Bytes.
    pub done: u64,
    pub total: u64,
    began: f64,
}

impl Progress {
    /// Milliseconds that are left at the present pace; `None` while that would be a guess from too little.
    #[must_use]
    pub fn left(&self, now: f64) -> Option<f64> {
        let took = now - self.began;
        let enough = took >= 3_000.0 && self.done > 0 && self.done <= self.total;
        enough.then(|| took / self.done as f64 * (self.total - self.done) as f64)
    }
}

#[derive(Default)]
struct Shared {
    ask: Option<Ask>,
    answer: Option<Answer>,
    now: f64,
    progress: Progress,
}

/// The task's end.
#[derive(Clone, Default)]
pub struct Io(Rc<RefCell<Shared>>);

impl Io {
    async fn ask(&self, ask: Ask) -> Answer {
        self.0.borrow_mut().ask = Some(ask);
        std::future::poll_fn(|_| self.0.borrow_mut().answer.take().map_or(Poll::Pending, Poll::Ready)).await
    }

    async fn order(&self, ask: Ask) -> Result<(), Stop> {
        if self.ask(ask).await == Answer::Lost { Err(Stop::Lost) } else { Ok(()) }
    }

    pub async fn write(&self, data: Vec<u8>) -> Result<(), Stop> {
        self.order(Ask::Write(data)).await
    }

    pub async fn read(&self, ms: u32) -> Result<Vec<u8>, Stop> {
        match self.ask(Ask::Read { ms }).await {
            Answer::Bytes(b) => Ok(b),
            Answer::Done => Ok(Vec::new()),
            Answer::Lost => Err(Stop::Lost),
        }
    }

    pub async fn lines(&self, dtr: bool, rts: bool) -> Result<(), Stop> {
        self.order(Ask::Lines { dtr, rts }).await
    }

    pub async fn sleep(&self, ms: u32) -> Result<(), Stop> {
        self.order(Ask::Sleep { ms }).await
    }

    /// Milliseconds since some moment.
    #[must_use]
    pub fn now(&self) -> f64 {
        self.0.borrow().now
    }

    pub fn begin(&self, stage: Stage, total: u64) {
        let mut s = self.0.borrow_mut();
        s.progress = Progress { stage, done: 0, total, began: s.now };
    }

    pub fn more(&self, bytes: u64) {
        let p = &mut self.0.borrow_mut().progress;
        p.done = (p.done + bytes).min(p.total);
    }

    #[must_use]
    pub fn progress(&self) -> Progress {
        self.0.borrow().progress
    }
}

/// What the caller has to do next.
#[derive(Debug, PartialEq)]
pub enum Step<T> {
    Ask(Ask),
    Done(T),
}

/// A task on its way. The caller's end.
pub struct Running<T> {
    io: Io,
    task: Pin<Box<dyn Future<Output = T>>>,
}

impl<T> Running<T> {
    pub fn new<F: Future<Output = T> + 'static>(io: Io, task: F) -> Self {
        Self { io, task: Box::pin(task) }
    }

    /// `answer` is that to the wish before, and `None` the first time.
    pub fn step(&mut self, answer: Option<Answer>, now: f64) -> Step<T> {
        {
            let mut s = self.io.0.borrow_mut();
            s.answer = answer;
            s.now = now;
        }
        match self.task.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(t) => Step::Done(t),
            // Nothing in a task waits for anything but a wish.
            Poll::Pending => Step::Ask(self.io.0.borrow_mut().ask.take().unwrap_or(Ask::Sleep { ms: 10 })),
        }
    }
}

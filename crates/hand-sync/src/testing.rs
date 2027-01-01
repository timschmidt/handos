//! A cable that can be cut, and a device around a store. `handsync` uses this
//! file for its tests too.

use crate::flash::{Flash, Random, TestEnv};
use crate::{
    Changes, Consent, Host, Item, Job, Key, Names, Offer, PUBLIC, Pairing, Partner, Question, Reason, SEALED,
    encapsulate,
};
use core::future::{Future, poll_fn};
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use embedded_io_async::{ErrorKind, ErrorType, Read, Write};
use embedded_storage_async::nor_flash::NorFlash;
use hand_pim::store::{Arena, Env, Memory, Store, Work};
use hand_pim::zone::ZoneRule;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

/// What becomes of the frame that is just being sent when the cable is cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Last {
    Lost,
    Half,
    Arrives,
}

#[derive(Default)]
struct Wire {
    /// To the device, to the computer.
    ways: [VecDeque<u8>; 2],
    room: usize,
    /// Frames sent so far, both ways together.
    frames: u32,
    cut: Option<(u32, Last)>,
    /// This byte arrives as another one, of those to the device or to the
    /// computer.
    spoils: Option<(usize, usize)>,
    /// Bytes so far, by way.
    sent: [usize; 2],
    off: bool,
    /// All that went over it.
    seen: Option<Vec<u8>>,
    steps: u64,
}

/// One end.
#[derive(Clone)]
pub struct End(Rc<RefCell<Wire>>, usize);

pub struct Cable(Rc<RefCell<Wire>>);

impl Cable {
    /// `room` is how many bytes may be on their way in each direction.
    pub fn new(room: usize) -> Self {
        Cable(Rc::new(RefCell::new(Wire { room, ..Wire::default() })))
    }

    /// Needs so much room that a frame is written in one piece.
    pub fn cut_at(self, frame: u32, last: Last) -> Self {
        self.0.borrow_mut().cut = Some((frame, last));
        self
    }

    /// Somebody on the line changes one bit of byte `at` that goes to the device
    /// (`way` 0) or to the computer (1).
    pub fn spoil(self, way: usize, at: usize) -> Self {
        self.0.borrow_mut().spoils = Some((way, at));
        self
    }

    /// How many bytes went to the device, and how many to the computer.
    pub fn sent(&self) -> [usize; 2] {
        self.0.borrow().sent
    }

    pub fn listen(self) -> Self {
        self.0.borrow_mut().seen = Some(Vec::new());
        self
    }

    pub fn heard(&self) -> Vec<u8> {
        self.0.borrow().seen.clone().unwrap()
    }

    pub fn frames(&self) -> u32 {
        self.0.borrow().frames
    }

    /// The computer's end and the device's.
    pub fn ends(&self) -> (End, End) {
        (End(self.0.clone(), 0), End(self.0.clone(), 1))
    }
}

impl Drop for End {
    /// As if this side had closed it.
    fn drop(&mut self) {
        if Rc::strong_count(&self.0) <= 3 {
            self.0.borrow_mut().off = true;
        }
    }
}

impl ErrorType for End {
    type Error = ErrorKind;
}

impl Read for End {
    async fn read(&mut self, to: &mut [u8]) -> Result<usize, ErrorKind> {
        poll_fn(|_| {
            let w = &mut *self.0.borrow_mut();
            let way = &mut w.ways[1 - self.1];
            let n = way.len().min(to.len());
            to.iter_mut().zip(way.drain(..n)).for_each(|(t, b)| *t = b);
            w.steps += n as u64;
            if n > 0 || w.off { Poll::Ready(Ok(n)) } else { Poll::Pending }
        })
        .await
    }
}

impl Write for End {
    async fn write(&mut self, bytes: &[u8]) -> Result<usize, ErrorKind> {
        poll_fn(|_| {
            let w = &mut *self.0.borrow_mut();
            if w.off {
                return Poll::Ready(Err(ErrorKind::ConnectionReset));
            }
            let mut n = bytes.len().min(w.room - w.ways[self.1].len());
            if n == 0 {
                return Poll::Pending;
            }
            w.steps += 1;
            w.frames += 1;
            if let Some((at, last)) = w.cut
                && at == w.frames
            {
                w.off = true;
                n = match last {
                    Last::Lost => 0,
                    Last::Half => n / 2,
                    Last::Arrives => n,
                };
            }
            w.ways[self.1].extend(&bytes[..n]);
            if let Some((way, at)) = w.spoils
                && let Some(back) = (w.sent[way] + n).checked_sub(at + 1).filter(|b| way == self.1 && *b < n)
            {
                let len = w.ways[way].len();
                w.ways[way][len - 1 - back] ^= 1 << (at % 8);
            }
            w.sent[self.1] += n;
            if let Some(s) = &mut w.seen {
                s.extend(&bytes[..n]);
            }
            Poll::Ready(Ok(bytes.len().min(n.max(1))))
        })
        .await
    }

    async fn flush(&mut self) -> Result<(), ErrorKind> {
        Ok(())
    }
}

/// Runs both sides until both are done. Panics if they wait for each other.
pub fn both<A, B>(cable: &Cable, a: impl Future<Output = A>, b: impl Future<Output = B>) -> (A, B) {
    let (mut a, mut b) = (pin!(a), pin!(b));
    let (mut left, mut right) = (None, None);
    let mut cx = Context::from_waker(Waker::noop());
    let mut idle = 0;
    loop {
        let before = cable.0.borrow().steps;
        if left.is_none()
            && let Poll::Ready(r) = a.as_mut().poll(&mut cx)
        {
            left = Some(r);
            cable.0.borrow_mut().off = true;
        }
        if right.is_none()
            && let Poll::Ready(r) = b.as_mut().poll(&mut cx)
        {
            right = Some(r);
            cable.0.borrow_mut().off = true;
        }
        (left, right) = match (left, right) {
            (Some(a), Some(b)) => return (a, b),
            other => other,
        };
        idle = if cable.0.borrow().steps == before { idle + 1 } else { 0 };
        assert!(idle < 100, "both wait");
    }
}

/// Randomness for the computer's side.
pub fn bytes<const N: usize>(x: &mut Random) -> [u8; N] {
    core::array::from_fn(|_| x.next() as u8)
}

type Act<'m, F> = fn(&mut Store<'m, F>, &mut TestEnv);

/// A device: its flash, and what is only in memory.
pub struct Device<'m, F: NorFlash = Flash> {
    pub store: Store<'m, F>,
    pub env: TestEnv,
    pub pairing: Option<Pairing>,
    pub consent: Consent,
    /// The kinds that the owner agrees to.
    pub kinds: u8,
    /// The owner is not there when it is about changes.
    pub no_answer: Option<Reason>,
    /// What the owner was shown.
    pub shown: Vec<Changes>,
    /// The name it was asked with, and whether old versions are kept, for each.
    pub asked: Vec<(String, bool)>,
    /// Goes on by `tick` each time that it is looked at.
    pub clock: u32,
    pub tick: u32,
    /// Does something to the store after so many jobs, as an owner might.
    pub meanwhile: Option<(u32, Act<'m, F>)>,
    /// So long may the other side keep it waiting.
    pub patience: u32,
    pub zone: &'static str,
    /// The thread that would seal the secret has no time.
    pub no_thread: bool,
    /// What was written and deleted in the last session that did.
    pub changed: (u32, u32),
    pub card: Card,
}

/// Files that came, and what the owner and the card say.
#[derive(Default)]
pub struct Card {
    pub files: Vec<(String, Vec<u8>)>,
    /// Begun, and not at its end.
    pub open: Option<(String, u64, Vec<u8>)>,
    /// What was offered.
    pub asked: Vec<(u32, u64, String)>,
    /// The answer to that, if it is not yes.
    pub no: Option<Reason>,
    /// After so many bytes together, something is wrong.
    pub fails: Option<(u64, Reason)>,
    /// What is being read, and how much of it was.
    pub reads: Option<(usize, usize)>,
    /// So many names of the list were given.
    pub listed: usize,
}

pub const RECORDS_KEY: [u8; 32] = [9; 32];

pub fn formatted(sectors: usize) -> Flash {
    let mut flash = Flash::new(sectors);
    run(Store::<Flash>::format(&mut flash, &mut Box::new(Work::NEW))).unwrap();
    flash
}

pub use crate::flash::run;

impl<'m> Device<'m> {
    /// Switch it on and unlock it.
    pub fn start(mut flash: Flash, memory: Memory<'m>, env: TestEnv) -> Self {
        flash.power_on();
        let (store, _) = run(Store::mount(flash, memory, 1)).unwrap();
        let mut d = Device::around(store, env);
        run(d.store.unlock(&RECORDS_KEY, &mut d.env)).unwrap();
        d
    }
}

impl<'m, F: NorFlash> Device<'m, F> {
    /// With a store that is open.
    pub fn around(store: Store<'m, F>, env: TestEnv) -> Self {
        Device {
            store,
            env,
            pairing: None,
            consent: Consent::WithPrivate,
            kinds: 0xff,
            no_answer: None,
            shown: Vec::new(),
            asked: Vec::new(),
            clock: u32::MAX - 5,
            tick: 0,
            meanwhile: None,
            patience: u32::MAX,
            zone: "Europe/Berlin",
            no_thread: false,
            changed: (0, 0),
            card: Card::default(),
        }
    }

    /// Open the page with the code.
    pub fn show_code(&mut self) -> String {
        let p = Pairing::new(|b| self.env.random(b));
        let code = p.code().unwrap().to_owned();
        self.pairing = Some(p);
        code
    }
}

impl<F: NorFlash> Host for Device<'_, F> {
    async fn run(&mut self, job: &mut Job<'_>) {
        job.run(&mut self.store, &mut self.env).await;
        if let Some((left, act)) = self.meanwhile.take() {
            if left > 0 {
                self.meanwhile = Some((left - 1, act));
            } else {
                act(&mut self.store, &mut self.env);
            }
        }
    }

    fn random(&mut self, out: &mut [u8]) {
        self.env.random(out);
    }

    async fn encapsulate(&mut self, public: &[u8; PUBLIC], random: &[u8; 32], to: &mut [u8; SEALED]) -> Option<Key> {
        if self.no_thread { None } else { encapsulate(public, random, to) }
    }

    fn zone(&mut self) -> ZoneRule {
        hand_pim::zone::Zone::by_name(self.zone).unwrap().rule(&ZoneRule::UTC)
    }

    fn pairing(&mut self) -> Option<&mut Pairing> {
        self.pairing.as_mut()
    }

    async fn connect(&mut self, _: &Partner, _: bool) -> Consent {
        self.consent
    }

    fn changed(&mut self, written: u32, deleted: u32) {
        self.changed = (written, deleted);
    }

    fn uptime(&mut self) -> u32 {
        self.clock = self.clock.wrapping_add(self.tick);
        self.clock
    }

    async fn agree(&mut self, who: &Partner, what: &Question<'_>) -> Result<u8, Reason> {
        self.shown.push(*what.changes);
        self.asked.push((who.name.as_str().to_owned(), what.keeps_old));
        self.no_answer.map_or(Ok(self.kinds), Err)
    }

    async fn offered(&mut self, _: &Partner, f: &Offer<'_>) -> Result<(), Reason> {
        self.card.asked.push((f.count, f.bytes, f.folder.to_owned()));
        self.card.no.map_or(Ok(()), Err)
    }

    async fn begin(&mut self, name: &str, size: u64) -> Result<(), Reason> {
        assert!(self.card.open.is_none());
        if name.is_empty() || name.contains('/') {
            return Err(Reason::Path);
        }
        if self.card.files.iter().any(|f| f.0 == name) {
            return Err(Reason::Exists);
        }
        self.card.open = Some((name.to_owned(), size, Vec::new()));
        Ok(())
    }

    async fn piece(&mut self, bytes: &[u8]) -> Result<(), Reason> {
        if let Some((left, why)) = &mut self.card.fails {
            *left = left.checked_sub(bytes.len() as u64).ok_or(*why)?;
        }
        self.card.open.as_mut().unwrap().2.extend(bytes);
        Ok(())
    }

    async fn end(&mut self, good: bool) -> Result<(), Reason> {
        let (name, size, all) = self.card.open.take().unwrap();
        assert_eq!(size, all.len() as u64);
        if good {
            self.card.files.push((name, all));
        }
        Ok(())
    }

    async fn look(&mut self, _: &Partner, folder: &str) -> Result<(), Reason> {
        self.card.asked.push((0, 0, folder.to_owned()));
        self.card.listed = 0;
        self.card.no.map_or(Ok(()), Err)
    }

    async fn items(&mut self, to: &mut [u8]) -> Result<usize, Reason> {
        let mut at = 0;
        while let Some((name, all)) = self.card.files.get(self.card.listed)
            && let Some(end) = (Item { folder: false, size: all.len() as u64, name }).write(to, at)
        {
            (at, self.card.listed) = (end, self.card.listed + 1);
        }
        Ok(at)
    }

    async fn wanted(&mut self, _: &Partner, all: &Names<'_>) -> Result<u64, Reason> {
        let size = |n: &str| self.card.files.iter().find(|f| f.0 == n).map_or(0, |f| f.1.len() as u64);
        let bytes = all.iter().map(size).sum();
        self.card.asked.push((all.iter().count() as u32, bytes, all.folder.to_owned()));
        self.card.no.map_or(Ok(bytes), Err)
    }

    async fn open(&mut self, name: &str) -> Result<u64, Reason> {
        let i = self.card.files.iter().position(|f| f.0 == name).ok_or(Reason::Missing)?;
        self.card.reads = Some((i, 0));
        Ok(self.card.files[i].1.len() as u64)
    }

    async fn read(&mut self, to: &mut [u8]) -> Result<usize, Reason> {
        let (i, at) = self.card.reads.as_mut().unwrap();
        let rest = &self.card.files[*i].1[*at..];
        let n = rest.len().min(to.len());
        if let Some((left, why)) = &mut self.card.fails {
            let why = *why;
            match left.checked_sub(n as u64) {
                Some(rest) => *left = rest,
                None => {
                    self.card.fails = None;
                    return Err(why);
                }
            }
        }
        to[..n].copy_from_slice(&rest[..n]);
        *at += n;
        Ok(n)
    }

    async fn patience(&mut self) {
        let mut left = self.patience;
        poll_fn(|_| {
            left = left.saturating_sub(1);
            if left == 0 { Poll::Ready(()) } else { Poll::Pending }
        })
        .await;
    }
}

pub type Small = Arena<1200, 2048, 64, 20_000>;

pub fn small() -> Box<Small> {
    Box::new(Arena::new())
}

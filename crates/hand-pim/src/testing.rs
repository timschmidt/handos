//! Shared by the tests: repeatable randomness and a model of NOR flash that
//! can lose power.

use crate::store::{Arena, Env};
use core::future::Future;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use embedded_storage_async::nor_flash::{ErrorType, NorFlash, NorFlashErrorKind, ReadNorFlash};

/// xorshift64*, so that every run is the same.
#[derive(Clone)]
pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    pub fn below(&mut self, n: usize) -> usize {
        ((self.next() >> 32) as usize) % n.max(1)
    }
}

/// The model answers at once, so a future is ready at its first poll.
pub fn run<T>(f: impl Future<Output = T>) -> T {
    match pin!(f).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(t) => t,
        Poll::Pending => panic!("waits for something that never comes"),
    }
}

/// How a step looks that was cut short.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tear {
    /// Nothing happened yet.
    None,
    /// A write got part of the way, an erase wiped the first part.
    Prefix,
    /// Each word, or each block of an erase, is old, new, or in between.
    Scattered,
    /// All of it happened, only the answer is missing.
    Whole,
}

pub const TEARS: [Tear; 4] = [Tear::None, Tear::Prefix, Tear::Scattered, Tear::Whole];

/// What a second write to the same words does. Some flash cannot do it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Again {
    Works,
    Error,
    Nothing,
}

#[derive(Clone)]
pub struct Flash {
    pub data: Vec<u8>,
    /// Words written since their last erase: a second write is a mistake,
    /// unless it writes zeros.
    written: Vec<bool>,
    pub again: Again,
    /// Page writes over words that were written before.
    pub rewrites: u64,
    pub erases: Vec<u32>,
    /// Page writes and erases so far.
    pub steps: u64,
    pub cut: Option<(u64, Tear)>,
    pub off: bool,
    pub reads: u64,
    pub read_bytes: u64,
    pub writes: u64,
    /// Roughly how long the chip was busy with writing, in microseconds.
    pub busy: u64,
    /// The n-th page write from now goes wrong without an error.
    pub bad_write: Option<u32>,
    /// It also gives an error.
    pub bad_is_error: bool,
    /// Erasing this sector gives an error and does nothing.
    pub stuck: Option<usize>,
    pub stuck_erases: u32,
    /// Bytes were changed behind the store's back.
    pub damaged: bool,
    pub random: Random,
}

impl Flash {
    pub fn new(sectors: usize) -> Self {
        Flash {
            data: vec![0xff; sectors * 4096],
            written: vec![false; sectors * 1024],
            again: Again::Works,
            rewrites: 0,
            erases: vec![0; sectors],
            steps: 0,
            cut: None,
            off: false,
            reads: 0,
            read_bytes: 0,
            writes: 0,
            busy: 0,
            bad_write: None,
            bad_is_error: false,
            stuck: None,
            stuck_erases: 0,
            damaged: false,
            random: Random(99),
        }
    }

    /// Whether this step is the one that is cut.
    fn step(&mut self) -> Result<Option<Tear>, NorFlashErrorKind> {
        if self.off {
            return Err(NorFlashErrorKind::Other);
        }
        self.steps += 1;
        match self.cut {
            Some((at, tear)) if at == self.steps => {
                self.off = true;
                Ok(Some(tear))
            }
            _ => Ok(None),
        }
    }

    pub fn power_on(&mut self) {
        (self.off, self.cut) = (false, None);
    }
}

impl ErrorType for Flash {
    type Error = NorFlashErrorKind;
}

impl ReadNorFlash for Flash {
    const READ_SIZE: usize = 4;

    async fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), NorFlashErrorKind> {
        if self.off {
            return Err(NorFlashErrorKind::Other);
        }
        assert!(offset.is_multiple_of(4) && bytes.len().is_multiple_of(4), "read not aligned");
        self.reads += 1;
        self.read_bytes += bytes.len() as u64;
        bytes.copy_from_slice(&self.data[offset as usize..offset as usize + bytes.len()]);
        Ok(())
    }

    fn capacity(&self) -> usize {
        self.data.len()
    }
}

impl NorFlash for Flash {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = 4096;

    async fn erase(&mut self, from: u32, to: u32) -> Result<(), NorFlashErrorKind> {
        assert!(from.is_multiple_of(4096) && to.is_multiple_of(4096));
        for s in from as usize / 4096..to as usize / 4096 {
            if self.stuck == Some(s) {
                self.stuck_erases += 1;
                return Err(NorFlashErrorKind::Other);
            }
            let cut = self.step()?;
            let at = s * 4096;
            let n = match cut {
                None | Some(Tear::Whole) => 4096,
                Some(Tear::None | Tear::Scattered) => 0,
                Some(Tear::Prefix) => self.random.below(1025) * 4,
            };
            self.data[at..at + n].fill(0xff);
            if cut == Some(Tear::Scattered) {
                // Sometimes whole frames survive.
                let block = [4, 32, 256][self.random.below(3)];
                for w in self.data[at..at + 4096].chunks_mut(block) {
                    match self.random.below(4) {
                        0 => {}
                        1 => w.iter_mut().for_each(|b| *b |= self.random.next() as u8),
                        _ => w.fill(0xff),
                    }
                }
            }
            if cut.is_some() {
                // What reads as blank may be written: nothing could tell it from
                // a finished erase, and what is written is read back anyway.
                for (w, b) in self.written[s * 1024..].iter_mut().zip(self.data[at..at + 4096].chunks(4)) {
                    *w &= b != [0xff; 4];
                }
                return Err(NorFlashErrorKind::Other);
            }
            self.written[s * 1024..(s + 1) * 1024].fill(false);
            self.erases[s] += 1;
        }
        Ok(())
    }

    async fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), NorFlashErrorKind> {
        let mut at = offset as usize;
        assert!(at.is_multiple_of(4) && bytes.len().is_multiple_of(4), "write not aligned");
        let mut rest = bytes;
        while !rest.is_empty() {
            // The chip takes one page at a time.
            let (page, after) = rest.split_at(rest.len().min(256 - at % 256));
            rest = after;
            let second = self.written[at / 4..(at + page.len()) / 4].contains(&true);
            if second {
                assert!(page.iter().all(|b| *b == 0), "word written twice at {at:x}");
                self.rewrites += 1;
                match self.again {
                    Again::Works => {}
                    Again::Error => return Err(NorFlashErrorKind::Other),
                    Again::Nothing => {
                        at += page.len();
                        continue;
                    }
                }
            }
            let mut cut = self.step()?;
            let mut fine = cut.is_none();
            self.writes += 1;
            self.busy += 155 + 3 * page.len() as u64;
            if let Some(n) = self.bad_write {
                self.bad_write = n.checked_sub(1);
                if n == 0 {
                    cut = Some(Tear::Scattered);
                    fine &= !self.bad_is_error;
                }
            }
            let done = match cut {
                Some(Tear::None) => 0,
                Some(Tear::Prefix) => self.random.below(page.len() / 4 + 1) * 4,
                _ => page.len(),
            };
            for (i, b) in page.iter().enumerate().take(done) {
                let old = &mut self.data[at + i];
                if i % 4 == 0 {
                    self.written[(at + i) / 4] = true;
                }
                let missing = if cut == Some(Tear::Scattered) && self.random.below(2) == 0 {
                    self.random.next() as u8
                } else {
                    0
                };
                assert!(self.damaged || *old & b == *b, "bits cannot go from 0 to 1");
                *old &= b | missing;
            }
            if !fine {
                return Err(NorFlashErrorKind::Other);
            }
            at += page.len();
        }
        Ok(())
    }
}

/// A clock that ticks at every look, and bad but repeatable randomness.
#[derive(Clone)]
pub struct TestEnv(pub u32, pub Random);

impl TestEnv {
    pub fn new() -> Self {
        TestEnv(1_798_000_000, Random(17))
    }
}

impl Env for TestEnv {
    fn now(&mut self) -> u32 {
        self.0 += 1;
        self.0
    }

    fn random(&mut self, out: &mut [u8]) {
        out.fill_with(|| self.1.next() as u8);
    }
}

pub type Small = Arena<1200, 2048, 64, 20_000>;

pub fn small() -> Box<Small> {
    Box::new(Arena::new())
}

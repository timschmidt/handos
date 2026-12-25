//! Shared by the tests: repeatable randomness, a model of NOR flash that can
//! lose power (as in `hand-pim`), vectors.

use crate::{NoRandom, Random};
use core::future::Future;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use embedded_storage_async::nor_flash::{ErrorType, NorFlash, NorFlashErrorKind, ReadNorFlash};

pub fn hex(s: &str) -> Vec<u8> {
    let s = s.trim_start_matches('-');
    (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect()
}

/// xorshift64*, so that every run is the same.
#[derive(Clone)]
pub struct Xorshift(pub u64);

impl Xorshift {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 24
    }

    pub fn below(&mut self, n: usize) -> usize {
        self.next() as usize % n.max(1)
    }
}

pub struct TestRandom(pub Xorshift);

impl TestRandom {
    pub fn new() -> Self {
        TestRandom(Xorshift(17))
    }
}

impl Random for TestRandom {
    fn fill(&mut self, out: &mut [u8]) -> Result<(), NoRandom> {
        out.fill_with(|| self.0.next() as u8);
        Ok(())
    }
}

/// Always the same bytes.
pub struct Broken;

impl Random for Broken {
    fn fill(&mut self, out: &mut [u8]) -> Result<(), NoRandom> {
        (0..).zip(out).for_each(|(i, b)| *b = i);
        Ok(())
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

#[derive(Clone)]
pub struct Flash {
    pub data: Vec<u8>,
    /// Words written since their last erase: a second write is a mistake,
    /// unless it writes zeros, as `hand-pim` does over old copies.
    written: Vec<bool>,
    /// Page writes over words that were written before.
    pub rewrites: u64,
    pub steps: u64,
    pub cut: Option<(u64, Tear)>,
    pub off: bool,
    /// The n-th page write from now goes wrong without an error.
    pub bad_write: Option<u32>,
    /// And all after it.
    pub worse: bool,
    /// Bytes were changed behind the code's back.
    pub damaged: bool,
    pub random: Xorshift,
}

impl Flash {
    pub fn new(sectors: usize) -> Self {
        Flash {
            data: vec![0xff; sectors * 4096],
            written: vec![false; sectors * 1024],
            rewrites: 0,
            steps: 0,
            cut: None,
            off: false,
            bad_write: None,
            worse: false,
            damaged: false,
            random: Xorshift(99),
        }
    }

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
            let cut = self.step()?;
            let at = s * 4096;
            let n = match cut {
                None | Some(Tear::Whole) => 4096,
                Some(Tear::None | Tear::Scattered) => 0,
                Some(Tear::Prefix) => self.random.below(1025) * 4,
            };
            self.data[at..at + n].fill(0xff);
            if cut == Some(Tear::Scattered) {
                let block = [4, 16, 256][self.random.below(3)];
                for w in self.data[at..at + 4096].chunks_mut(block) {
                    match self.random.below(4) {
                        0 => {}
                        1 => w.iter_mut().for_each(|b| *b |= self.random.next() as u8),
                        _ => w.fill(0xff),
                    }
                }
            }
            if cut.is_some() {
                for (w, b) in self.written[s * 1024..].iter_mut().zip(self.data[at..at + 4096].chunks(4)) {
                    *w &= b != [0xff; 4];
                }
                return Err(NorFlashErrorKind::Other);
            }
            self.written[s * 1024..(s + 1) * 1024].fill(false);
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
            if self.written[at / 4..(at + page.len()) / 4].contains(&true) && !self.damaged {
                assert!(page.iter().all(|b| *b == 0), "written twice at {at:x}");
                self.rewrites += 1;
            }
            let mut cut = self.step()?;
            let powered = cut.is_none();
            if let Some(n) = self.bad_write {
                self.bad_write = if self.worse { Some(0) } else { n.checked_sub(1) };
                if n == 0 {
                    cut = Some(Tear::Scattered);
                }
            }
            let done = match cut {
                Some(Tear::None) => 0,
                Some(Tear::Prefix) => self.random.below(page.len() / 4 + 1) * 4,
                _ => page.len(),
            };
            for (i, b) in page.iter().enumerate().take(done) {
                let missing = match cut {
                    Some(Tear::Scattered) if self.random.below(2) == 0 => self.random.next() as u8,
                    _ => 0,
                };
                let old = &mut self.data[at + i];
                assert!(self.damaged || *old & b == *b, "bits cannot go from 0 to 1 at {:x}", at + i);
                *old &= b | missing;
                if i % 4 == 3 {
                    let word = (at + i) / 4;
                    // A torn write that left nothing cannot be told from none.
                    self.written[word] = cut.is_none() || self.data[word * 4..word * 4 + 4] != [0xff; 4];
                }
            }
            if !powered {
                return Err(NorFlashErrorKind::Other);
            }
            at += page.len();
        }
        Ok(())
    }
}

/// A flash that the test can still see while something else owns it.
#[derive(Clone)]
pub struct Shared(pub std::rc::Rc<std::cell::RefCell<Flash>>);

impl Shared {
    pub fn new(flash: Flash) -> Self {
        Shared(std::rc::Rc::new(std::cell::RefCell::new(flash)))
    }
}

impl ErrorType for Shared {
    type Error = NorFlashErrorKind;
}

#[allow(clippy::await_holding_refcell_ref, reason = "the model never waits")]
impl ReadNorFlash for Shared {
    const READ_SIZE: usize = 4;
    async fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), NorFlashErrorKind> {
        self.0.borrow_mut().read(offset, bytes).await
    }
    fn capacity(&self) -> usize {
        self.0.borrow().data.len()
    }
}

#[allow(clippy::await_holding_refcell_ref, reason = "the model never waits")]
impl NorFlash for Shared {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = 4096;
    async fn erase(&mut self, from: u32, to: u32) -> Result<(), NorFlashErrorKind> {
        self.0.borrow_mut().erase(from, to).await
    }
    async fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), NorFlashErrorKind> {
        self.0.borrow_mut().write(offset, bytes).await
    }
}

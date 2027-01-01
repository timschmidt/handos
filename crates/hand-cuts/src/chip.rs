//! The chip's flash: the model of `hand-pim`, seen by several users at a time. One step is a page of 256 bytes written
//! or a sector erased.
use crate::flash::Flash;
use crate::{Dice, Medium, Tear};
use embedded_storage_async::nor_flash::{
    ErrorType, MultiwriteNorFlash, NorFlash, NorFlashErrorKind, ReadNorFlash,
};
use std::cell::RefCell;
use std::rc::Rc;

/// All of it. A clone is the same chip.
#[derive(Clone)]
pub struct Chip(Rc<RefCell<Flash>>);

impl Chip {
    /// Erased, with so many sectors of 4 KB.
    #[must_use]
    pub fn new(sectors: usize) -> Self {
        Self(Rc::new(RefCell::new(Flash::new(sectors))))
    }

    /// A partition, in sectors.
    #[must_use]
    pub fn part(&self, first: usize, sectors: usize) -> Area {
        Area { chip: self.clone(), at: first as u32 * 4096, len: sectors * 4096 }
    }

    /// All of it as one partition.
    #[must_use]
    pub fn whole(&self) -> Area {
        let len = self.0.borrow().data.len();
        Area { chip: self.clone(), at: 0, len }
    }
}

impl Medium for Chip {
    const TEARS: &'static [Tear] = &crate::flash::TEARS;

    fn copy(&self) -> Self {
        Self(Rc::new(RefCell::new(self.0.borrow().clone())))
    }
    fn steps(&self) -> u64 {
        self.0.borrow().steps
    }
    fn cut(&self, at: u64, tear: Tear, seed: u64) {
        let mut f = self.0.borrow_mut();
        (f.cut, f.random) = (Some((at, tear)), Dice(seed | 1));
    }
    fn is_off(&self) -> bool {
        self.0.borrow().off
    }
    fn power_on(&self) {
        self.0.borrow_mut().power_on();
    }
}

/// A partition of a [`Chip`]. A clone is the same one.
#[derive(Clone)]
pub struct Area {
    chip: Chip,
    at: u32,
    len: usize,
}

impl Area {
    fn place(&self, at: u32, len: usize) -> Result<u32, NorFlashErrorKind> {
        let fits = (at as usize).checked_add(len).is_some_and(|end| end <= self.len);
        fits.then_some(self.at + at).ok_or(NorFlashErrorKind::OutOfBounds)
    }
}

impl ErrorType for Area {
    type Error = NorFlashErrorKind;
}

#[allow(clippy::await_holding_refcell_ref, reason = "the model never waits")]
impl ReadNorFlash for Area {
    const READ_SIZE: usize = 1;

    async fn read(&mut self, at: u32, to: &mut [u8]) -> Result<(), NorFlashErrorKind> {
        let at = self.place(at, to.len())? as usize;
        let f = self.chip.0.borrow();
        if f.off {
            return Err(NorFlashErrorKind::Other);
        }
        to.copy_from_slice(&f.data[at..at + to.len()]);
        Ok(())
    }

    fn capacity(&self) -> usize {
        self.len
    }
}

#[allow(clippy::await_holding_refcell_ref, reason = "the model never waits")]
impl NorFlash for Area {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = 4096;

    async fn erase(&mut self, from: u32, to: u32) -> Result<(), NorFlashErrorKind> {
        let at = self.place(from, to.checked_sub(from).ok_or(NorFlashErrorKind::OutOfBounds)? as usize)?;
        self.chip.0.borrow_mut().erase(at, at + (to - from)).await
    }

    async fn write(&mut self, at: u32, bytes: &[u8]) -> Result<(), NorFlashErrorKind> {
        let at = self.place(at, bytes.len())?;
        self.chip.0.borrow_mut().write(at, bytes).await
    }
}

impl MultiwriteNorFlash for Area {}

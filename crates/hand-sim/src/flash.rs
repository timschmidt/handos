//! Flash that behaves like the chip's: sectors are erased whole, writing only
//! clears bits, and the power can go in the middle of it.

use embedded_storage_async::nor_flash::{
    ErrorType, MultiwriteNorFlash, NorFlash, NorFlashError, NorFlashErrorKind, ReadNorFlash,
};
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::rc::Rc;

const SECTOR: usize = 4096;
/// The chip programs so many bytes at once.
const PROGRAM: usize = 16;

struct Chip {
    bytes: RefCell<Vec<u8>>,
    file: Option<RefCell<File>>,
    /// Steps until the power goes: 16 bytes written, or a sector erased.
    left: Cell<Option<u32>>,
    /// The step in which the power goes is half done, in a way that follows
    /// from this number. Without one it is not done at all.
    torn: Cell<Option<u32>>,
    steps: Cell<u32>,
    /// Sectors that are not as they were when somebody last asked, if anybody does.
    changed: RefCell<Option<BTreeSet<usize>>>,
}

/// A partition in memory, and in a file if there is one. A clone is the same
/// partition.
#[derive(Clone)]
pub struct Flash(Rc<Chip>);

/// What the flash answers without power, or to a wrong request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Failed(NorFlashErrorKind);

impl NorFlashError for Failed {
    fn kind(&self) -> NorFlashErrorKind {
        self.0
    }
}

impl Flash {
    fn make(bytes: Vec<u8>, file: Option<File>) -> Self {
        let file = file.map(RefCell::new);
        let (left, torn, steps) = (Cell::new(None), Cell::new(None), Cell::new(0));
        Self(Rc::new(Chip { bytes: bytes.into(), file, left, torn, steps, changed: RefCell::new(None) }))
    }

    /// Erased flash in memory.
    #[must_use]
    pub fn new(size: usize) -> Self {
        Self::make(vec![0xff; size.next_multiple_of(SECTOR)], None)
    }

    /// Whoever keeps the partition elsewhere hears from here on which sectors
    /// have changed.
    pub fn watch(&self) {
        self.0.changed.replace(Some(BTreeSet::new()));
    }

    /// Sectors that have changed since the last call: where they begin, and
    /// what is in them.
    #[must_use]
    pub fn take_changed(&self) -> Vec<(usize, Vec<u8>)> {
        let all = self.0.changed.borrow_mut().as_mut().map(std::mem::take).unwrap_or_default();
        let bytes = self.0.bytes.borrow();
        all.into_iter().map(|s| (s * SECTOR, bytes[s * SECTOR..(s + 1) * SECTOR].to_vec())).collect()
    }

    /// Puts back what was kept elsewhere. False if it does not lie in here.
    pub fn restore(&self, at: usize, part: &[u8]) -> bool {
        let mut bytes = self.0.bytes.borrow_mut();
        let place = at.checked_add(part.len()).and_then(|end| bytes.get_mut(at..end));
        place.map(|p| p.copy_from_slice(part)).is_some()
    }

    /// A partition in a file, which is made if it is not there. Every step
    /// goes to the file before the call returns.
    ///
    /// # Errors
    /// Those of the file, or if it has another size.
    pub fn open(path: &Path, size: usize) -> io::Result<Self> {
        let size = size.next_multiple_of(SECTOR);
        let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        if bytes.is_empty() {
            bytes = vec![0xff; size];
            file.write_all(&bytes)?;
        } else if bytes.len() != size {
            // Whatever it is, it is not ours to write into.
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("not a store of {size} bytes")));
        }
        Ok(Self::make(bytes, Some(file)))
    }

    /// The power goes after so many steps; `None` brings it back.
    pub fn cut_after(&self, steps: Option<u32>) {
        self.0.left.set(steps);
        self.0.torn.set(None);
    }

    /// The same, but the step in which it goes is half done, as on a real chip:
    /// some bytes of the sector are erased, or some bits are written.
    pub fn tear_after(&self, steps: u32) {
        self.0.left.set(Some(steps));
        self.0.torn.set(Some(steps.wrapping_mul(0x9e37_79b9) | 1));
    }

    /// Steps so far.
    #[must_use]
    pub fn steps(&self) -> u32 {
        self.0.steps.get()
    }

    /// All that is in it now.
    #[must_use]
    pub fn bytes(&self) -> Vec<u8> {
        self.0.bytes.borrow().clone()
    }

    /// Refuses what the chip's driver refuses.
    fn check(&self, from: usize, to: usize, unit: usize) -> Result<(), Failed> {
        if from > to || to > self.0.bytes.borrow().len() {
            return Err(Failed(NorFlashErrorKind::OutOfBounds));
        }
        let even = from.is_multiple_of(unit) && to.is_multiple_of(unit);
        if even { Ok(()) } else { Err(Failed(NorFlashErrorKind::NotAligned)) }
    }

    /// One step, if there is power for it.
    fn step(&self, at: usize, change: impl FnOnce(&mut [u8]), len: usize) -> Result<(), Failed> {
        let gone = Failed(NorFlashErrorKind::Other);
        let torn = match self.0.left.get() {
            Some(0) => Some(self.0.torn.take().ok_or(gone)?),
            Some(n) => {
                self.0.left.set(Some(n - 1));
                None
            }
            None => None,
        };
        self.0.steps.set(self.0.steps.get() + 1);
        let mut bytes = self.0.bytes.borrow_mut();
        let part = bytes.get_mut(at..at + len).ok_or(Failed(NorFlashErrorKind::OutOfBounds))?;
        if let Some(mut dice) = torn {
            let old = part.to_vec();
            change(part);
            for (b, old) in part.iter_mut().zip(old) {
                dice ^= dice << 13;
                dice ^= dice >> 17;
                dice ^= dice << 5;
                // Each bit is the old one or the new one.
                let new = dice as u8;
                *b = *b & new | old & !new;
            }
        } else {
            change(part);
        }
        if let Some(c) = self.0.changed.borrow_mut().as_mut() {
            // A step never crosses the end of a sector.
            c.insert(at / SECTOR);
        }
        if let Some(f) = &self.0.file {
            let mut f = f.borrow_mut();
            let done = f.seek(SeekFrom::Start(at as u64)).and_then(|_| f.write_all(part));
            done.map_err(|_| gone)?;
        }
        if torn.is_some() { Err(gone) } else { Ok(()) }
    }
}

impl ErrorType for Flash {
    type Error = Failed;
}

impl ReadNorFlash for Flash {
    const READ_SIZE: usize = 1;

    async fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Failed> {
        let at = offset as usize;
        self.check(at, at + bytes.len(), 1)?;
        bytes.copy_from_slice(&self.0.bytes.borrow()[at..at + bytes.len()]);
        Ok(())
    }

    fn capacity(&self) -> usize {
        self.0.bytes.borrow().len()
    }
}

impl MultiwriteNorFlash for Flash {}

impl NorFlash for Flash {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = SECTOR;

    async fn erase(&mut self, from: u32, to: u32) -> Result<(), Failed> {
        self.check(from as usize, to as usize, SECTOR)?;
        (from as usize..to as usize).step_by(SECTOR).try_for_each(|at| self.step(at, |b| b.fill(0xff), SECTOR))
    }

    async fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Failed> {
        let mut at = offset as usize;
        self.check(at, at + bytes.len(), Self::WRITE_SIZE)?;
        for part in bytes.chunks(PROGRAM) {
            self.step(at, |b| b.iter_mut().zip(part).for_each(|(b, new)| *b &= new), part.len())?;
            at += part.len();
        }
        Ok(())
    }
}

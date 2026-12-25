//! NOR flash in memory: erasing sets bits, writing only clears them.

use embedded_storage_async::nor_flash::{ErrorType, NorFlash, NorFlashErrorKind, ReadNorFlash};

pub struct Flash(pub Vec<u8>);

impl Flash {
    pub fn new(len: usize) -> Self {
        Self(vec![0; len])
    }
    fn part(&mut self, at: u32, len: usize) -> Result<&mut [u8], NorFlashErrorKind> {
        self.0.get_mut(at as usize..at as usize + len).ok_or(NorFlashErrorKind::OutOfBounds)
    }
}

impl ErrorType for Flash {
    type Error = NorFlashErrorKind;
}

impl ReadNorFlash for Flash {
    const READ_SIZE: usize = 1;
    async fn read(&mut self, at: u32, out: &mut [u8]) -> Result<(), Self::Error> {
        out.copy_from_slice(self.part(at, out.len())?);
        Ok(())
    }
    fn capacity(&self) -> usize {
        self.0.len()
    }
}

impl NorFlash for Flash {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = 4096;
    async fn erase(&mut self, from: u32, to: u32) -> Result<(), Self::Error> {
        assert!(from.is_multiple_of(4096) && to.is_multiple_of(4096));
        self.part(from, (to - from) as usize)?.fill(0xff);
        Ok(())
    }
    async fn write(&mut self, at: u32, data: &[u8]) -> Result<(), Self::Error> {
        assert!(at.is_multiple_of(4) && data.len().is_multiple_of(4));
        self.part(at, data.len())?.iter_mut().zip(data).for_each(|(a, b)| *a &= b);
        Ok(())
    }
}

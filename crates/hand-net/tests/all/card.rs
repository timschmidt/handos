//! A card in memory. Only what was flushed survives a power cut.

use hand_net::maps::{Card, Failed, NOTE};

#[derive(Default)]
pub struct Sd {
    pub file: Vec<u8>,
    pub safe: Vec<u8>,
    pub note: Option<[u8; NOTE]>,
    pub finished: Option<Vec<u8>>,
    pub free: u64,
    /// Calls until the card fails for good.
    pub left: Option<usize>,
}

impl Sd {
    pub fn new() -> Self {
        Self { free: 1 << 30, ..Self::default() }
    }

    pub fn power_cut(&mut self) {
        self.file = self.safe.clone();
        self.left = None;
    }

    fn step(&mut self) -> Result<(), Failed> {
        match &mut self.left {
            Some(0) => Err(Failed),
            Some(n) => {
                *n -= 1;
                Ok(())
            }
            None => Ok(()),
        }
    }
}

impl Card for Sd {
    async fn free(&mut self) -> Result<u64, Failed> {
        self.step()?;
        Ok(self.free - self.file.len() as u64)
    }
    async fn len(&mut self) -> Result<u64, Failed> {
        self.step()?;
        Ok(self.file.len() as u64)
    }
    async fn read(&mut self, at: u64, out: &mut [u8]) -> Result<(), Failed> {
        self.step()?;
        out.copy_from_slice(self.file.get(at as usize..at as usize + out.len()).ok_or(Failed)?);
        Ok(())
    }
    async fn write(&mut self, at: u64, data: &[u8]) -> Result<(), Failed> {
        self.step()?;
        let at = at as usize;
        assert!(at <= self.file.len(), "a hole in the file");
        self.file.resize(self.file.len().max(at + data.len()), 0);
        self.file[at..at + data.len()].copy_from_slice(data);
        Ok(())
    }
    async fn flush(&mut self) -> Result<(), Failed> {
        self.step()?;
        self.safe = self.file.clone();
        Ok(())
    }
    async fn note(&mut self, out: &mut [u8; NOTE]) -> Result<bool, Failed> {
        self.step()?;
        *out = self.note.unwrap_or([0; NOTE]);
        Ok(self.note.is_some())
    }
    async fn set_note(&mut self, note: &[u8; NOTE]) -> Result<(), Failed> {
        self.step()?;
        self.note = Some(*note);
        Ok(())
    }
    async fn discard(&mut self) -> Result<(), Failed> {
        self.step()?;
        (self.file, self.safe, self.note) = (Vec::new(), Vec::new(), None);
        Ok(())
    }
    async fn finish(&mut self) -> Result<(), Failed> {
        self.step()?;
        self.finished = Some(std::mem::take(&mut self.file));
        (self.safe, self.note) = (Vec::new(), None);
        Ok(())
    }
}

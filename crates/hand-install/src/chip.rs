//! Reading and writing flash so that nothing has to be believed: every block is compared with the chip's own MD5.
use md5::{Digest, Md5};

use crate::io::Stage;
use crate::map::{Area, BLOCK, SECTOR};
use crate::rom::{CHUNK, Mac, Rom};
use crate::stop::Stop;

/// So often is one place read or written before it counts as impossible.
const TRIES: u32 = 3;

#[must_use]
pub fn md5(data: &[u8]) -> [u8; 16] {
    Md5::digest(data).into()
}

fn is_blank(data: &[u8]) -> bool {
    data.iter().all(|b| *b == 0xFF)
}

/// What goes where. Both ends are at the edge of a sector.
#[derive(Clone, PartialEq, Eq)]
pub struct Piece {
    pub what: &'static str,
    pub at: u32,
    pub data: Vec<u8>,
}

impl Piece {
    /// Filled up to a whole sector with what erased flash holds.
    #[must_use]
    pub fn new(what: &'static str, at: u32, data: &[u8]) -> Self {
        assert!(at.is_multiple_of(SECTOR), "{what} begins inside a sector");
        let mut data = data.to_vec();
        data.resize(data.len().next_multiple_of(SECTOR as usize), 0xFF);
        Self { what, at, data }
    }

    #[must_use]
    pub fn blank(what: &'static str, at: u32, len: u32) -> Self {
        Self::new(what, at, &vec![0xFF; len as usize])
    }

    #[must_use]
    pub fn end(&self) -> u32 {
        self.at + self.data.len() as u32
    }

    /// In blocks as the flash has them.
    fn blocks(&self) -> impl Iterator<Item = (u32, &[u8])> {
        let first = (BLOCK - self.at % BLOCK).min(self.data.len() as u32) as usize;
        let (head, rest) = self.data.split_at(first);
        let next = self.at + first as u32;
        std::iter::once((self.at, head))
            .chain(rest.chunks(BLOCK as usize).enumerate().map(move |(i, b)| (next + i as u32 * BLOCK, b)))
            .filter(|(_, b)| !b.is_empty())
    }
}

impl std::fmt::Debug for Piece {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {:#x}..{:#x}", self.what, self.at, self.end())
    }
}

/// A device that has been found to be of the right kind.
pub struct Chip {
    pub(crate) rom: Rom,
    pub(crate) mac: Mac,
}

impl Chip {
    /// Reads any part, compared as a whole. For small things.
    pub async fn read(&mut self, at: u32, len: u32) -> Result<Vec<u8>, Stop> {
        for _ in 0..TRIES {
            let mut data = Vec::with_capacity(len as usize);
            while data.len() < len as usize {
                data.extend(self.rom.read(at + data.len() as u32).await?);
            }
            data.truncate(len as usize);
            if self.rom.md5(at, len).await? == md5(&data) {
                return Ok(data);
            }
        }
        Err(Stop::Garbled)
    }

    /// Whether the flash holds this.
    pub async fn holds(&mut self, at: u32, data: &[u8]) -> Result<bool, Stop> {
        Ok(self.rom.md5(at, data.len() as u32).await? == md5(data))
    }

    /// Whether nothing at all is stored there.
    pub async fn is_blank(&mut self, area: Area) -> Result<bool, Stop> {
        self.holds(area.at, &vec![0xFF; area.len as usize]).await
    }

    /// Fills `out`, one block. What is erased is not fetched: its MD5 is known.
    pub async fn read_block(&mut self, at: u32, out: &mut [u8]) -> Result<(), Stop> {
        out.fill(0xFF);
        if self.holds(at, out).await? {
            self.rom.io().more(out.len() as u64);
            return Ok(());
        }
        for (i, sector) in out.chunks_mut(SECTOR as usize).enumerate() {
            let at = at + i as u32 * SECTOR;
            let mut left = TRIES;
            // The sum came over the same cable, so it is asked for anew each time.
            while self.rom.md5(at, sector.len() as u32).await? != md5(sector) {
                if left == 0 {
                    return Err(Stop::Garbled);
                }
                left -= 1;
                for (n, part) in sector.chunks_mut(CHUNK).enumerate() {
                    part.copy_from_slice(&self.rom.read(at + (n * CHUNK) as u32).await?);
                }
            }
            self.rom.io().more(u64::from(SECTOR));
        }
        // That the sectors fit together, by a sum of its own.
        if self.holds(at, out).await? { Ok(()) } else { Err(Stop::Garbled) }
    }

    /// Writes what is not there yet, and reads its MD5 back.
    async fn write_block(&mut self, at: u32, data: &[u8]) -> Result<(), Stop> {
        let blank = is_blank(data);
        for n in 0..=TRIES {
            if self.holds(at, data).await? {
                self.rom.io().more(data.len() as u64);
                return Ok(());
            }
            if n == TRIES {
                break;
            }
            match self.rom.write(at, data.len() as u32, if blank { &[] } else { data }).await {
                Ok(()) => {}
                Err(Stop::Lost) => return Err(Stop::Lost),
                // Whatever went wrong shows in the MD5, and then the block begins anew.
                Err(_) => {
                    self.rom.quiet().await?;
                    self.rom.sync().await?;
                }
            }
        }
        Err(Stop::Memory)
    }

    /// Writes all pieces in their order and then compares all of them once more. Only after that comes `switch`, which
    /// makes the device start what was written.
    pub async fn write(&mut self, pieces: &[Piece], switch: &[Piece]) -> Result<(), Stop> {
        let total = pieces.iter().map(|p| p.data.len() as u64).sum();
        self.rom.io().begin(Stage::Write, total);
        for p in pieces {
            for (at, data) in p.blocks() {
                self.write_block(at, data).await?;
            }
        }
        self.rom.io().begin(Stage::Compare, total);
        for (i, p) in pieces.iter().enumerate() {
            for (at, data) in p.blocks() {
                let end = at + data.len() as u32;
                // A sector may be cleared first and written later: what counts is the last word.
                let later = pieces[i + 1..].iter().any(|q| q.at < end && at < q.end());
                if !later && !self.holds(at, data).await? {
                    return Err(Stop::Memory);
                }
                self.rom.io().more(data.len() as u64);
            }
        }
        self.rom.io().begin(Stage::Switch, switch.iter().map(|p| p.data.len() as u64).sum());
        for p in switch {
            for (at, data) in p.blocks() {
                self.write_block(at, data).await?;
            }
        }
        Ok(())
    }
}

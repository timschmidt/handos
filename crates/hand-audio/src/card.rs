//! A source as the player's: a ring that fills up, seeks that fail.

use hand_stream::{ByteSource, SeekSource, SliceSource, SourceError};

/// A source whose seek number `fail` (from 0) fails as a card does.
#[derive(Debug, Clone)]
pub struct Card<'d> {
    pub s: SliceSource<'d>,
    pub seeks: u32,
    pub fail: Option<u32>,
}

impl<'d> Card<'d> {
    /// `file` through a ring of `ring` bytes; no seek fails yet.
    pub fn new(file: &'d [u8], ring: usize) -> Self {
        Self { s: SliceSource::ring(file, ring), seeks: 0, fail: None }
    }
}

impl ByteSource for Card<'_> {
    fn peek(&self, n: usize) -> Option<(&[u8], &[u8])> {
        self.s.peek(n)
    }
    fn available(&self) -> usize {
        self.s.available()
    }
    fn consume(&mut self, n: usize) {
        self.s.consume(n);
    }
    fn position(&self) -> u64 {
        self.s.position()
    }
    fn len(&self) -> Option<u64> {
        self.s.len()
    }
    fn at_end(&self) -> bool {
        self.s.at_end()
    }
}

impl SeekSource for Card<'_> {
    fn seek(&mut self, pos: u64) -> Result<(), SourceError> {
        self.seeks += 1;
        if self.fail == Some(self.seeks - 1) {
            return Err(SourceError::Io);
        }
        self.s.seek(pos)
    }
}

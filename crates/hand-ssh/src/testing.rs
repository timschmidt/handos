//! Helpers for the unit tests.

/// Xorshift. Repeatable, and good for nothing else.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

impl crate::Random for Rng {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), crate::RandomError> {
        buf.iter_mut().for_each(|b| *b = self.next() as u8);
        Ok(())
    }
}

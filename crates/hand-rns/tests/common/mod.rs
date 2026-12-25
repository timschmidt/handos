#![allow(dead_code)]
use hand_rns::Random;

/// Hands out the same byte for ever, for reproducible keys.
pub struct Fixed(pub u8);
impl Random for Fixed {
    fn fill(&mut self, out: &mut [u8]) {
        out.fill(self.0);
    }
}

/// Small repeatable generator (xorshift). For tests only.
pub struct Dice(pub u64);
impl Dice {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() >> 33) as usize % n
    }

    pub fn vec(&mut self, n: usize) -> Vec<u8> {
        let mut b = vec![0; n];
        self.fill(&mut b);
        b
    }
}
impl Random for Dice {
    fn fill(&mut self, out: &mut [u8]) {
        out.iter_mut().for_each(|b| *b = (self.next() >> 40) as u8);
    }
}

pub fn unhex(s: &str) -> Vec<u8> {
    (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect()
}

/// Lines of `vectors.txt` with this first word, without it.
pub fn vectors(name: &str) -> Vec<Vec<&'static str>> {
    let all = include_str!("../vectors.txt").lines().map(|l| l.split(' ').collect::<Vec<_>>());
    all.filter(|w| w[0] == name).map(|w| w[1..].to_vec()).collect()
}

pub fn vector(name: &str) -> Vec<u8> {
    unhex(vectors(name)[0][0])
}

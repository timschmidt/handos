//! Makes the input of a case out of samples.
use crate::Target;

/// xorshift64*, the same as in many tests here.
pub struct Dice(u64);

impl Dice {
    /// Any seed will do, also 0.
    pub fn new(seed: u64) -> Self {
        // Neighbouring seeds must not give similar numbers (splitmix64).
        let mut z = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ z >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        Self((z ^ z >> 31) | 1)
    }

    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() >> 32) as usize % n.max(1)
    }

    pub fn fill(&mut self, out: &mut [u8]) {
        out.fill_with(|| (self.next() >> 40) as u8);
    }
}

/// The input of case `number`.
pub fn input(target: &Target, samples: &[Vec<u8>], seed: u64, number: u64) -> Vec<u8> {
    let name =
        target.name.bytes().fold(0xcbf2_9ce4_8422_2325, |h: u64, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    let mut dice = Dice::new(seed ^ name ^ number.wrapping_mul(0xd6e8_feb8_6659_fd93));
    let mut data = samples[dice.below(samples.len())].clone();
    // One in fifty is as it was; most have little damage, for much is noticed at once.
    let times = match dice.below(50) {
        0 => 0,
        1..30 => 1 + dice.below(4),
        30..45 => 1 + dice.below(20),
        _ => 1 + dice.below(200),
    };
    for _ in 0..times {
        change(&mut data, samples, target.words, &mut dice);
    }
    data.truncate(target.most);
    data
}

/// Where: anywhere, or near the start, where the tables and lengths are.
fn place(len: usize, dice: &mut Dice) -> usize {
    match dice.below(3) {
        0 => dice.below(len.min(64)),
        1 => dice.below(len.min(1024)),
        _ => dice.below(len),
    }
}

fn change(data: &mut Vec<u8>, samples: &[Vec<u8>], words: &[&[u8]], dice: &mut Dice) {
    if data.is_empty() {
        data.push(dice.next() as u8);
        return;
    }
    let at = place(data.len(), dice);
    let size = [4, 16, 64, 1024][dice.below(4)];
    let end = (at + 1 + dice.below(size)).min(data.len());
    match dice.below(14) {
        0 | 1 => data[at] ^= 1 << dice.below(8),
        2 | 3 => data[at] = dice.next() as u8,
        4 => data[at] = data[at].wrapping_add([1, 255, 16, 240][dice.below(4)]),
        // Numbers at the edge of what fits, in both orders.
        5 | 6 => {
            let n = [1, 2, 4, 8][dice.below(4)].min(data.len() - at);
            let v = [
                0,
                1,
                0x7f,
                0x80,
                0xff,
                0x7fff,
                0x8000,
                0xffff,
                0x7fff_ffff,
                0x8000_0000,
                0xffff_ffff,
                u64::MAX,
                1 << 63,
            ];
            let v = v[dice.below(v.len())].wrapping_sub(dice.below(3) as u64);
            if dice.below(2) == 0 {
                data[at..at + n].copy_from_slice(&v.to_le_bytes()[..n]);
            } else {
                data[at..at + n].copy_from_slice(&v.to_be_bytes()[8 - n..]);
            }
        }
        7 => data.truncate(at),
        8 => drop(data.drain(at..end)),
        9 => {
            let part = data[at..end].to_vec();
            // Now and then very often: depth and length.
            let times = if dice.below(20) == 0 { 200 } else { 1 };
            data.splice(at..at, part.repeat(times));
        }
        10 => {
            let to = place(data.len(), dice);
            let part = data[at..end].to_vec();
            let n = part.len().min(data.len() - to);
            data[to..to + n].copy_from_slice(&part[..n]);
        }
        11 => {
            let fill = [0, 0xff, dice.next() as u8][dice.below(3)];
            data[at..end].fill(fill);
        }
        12 if !words.is_empty() => {
            let word = words[dice.below(words.len())];
            let end = if dice.below(2) == 0 { at } else { (at + word.len()).min(data.len()) };
            data.splice(at..end, word.iter().copied());
        }
        12 => {
            let n = dice.below(8);
            let part: Vec<u8> = (0..n).map(|_| dice.next() as u8).collect();
            data.splice(at..at, part);
        }
        // The start of this and the end of another.
        _ => {
            let other = &samples[dice.below(samples.len())];
            let from = if dice.below(2) == 0 { at.min(other.len()) } else { dice.below(other.len()) };
            data.truncate(at);
            data.extend_from_slice(&other[from..]);
        }
    }
}

#[test]
fn a_case_is_the_same_every_time() {
    let t = Target { name: "x", samples: Vec::new, most: 100, words: &[b"word"], run: |_| {} };
    let samples = [b"the first sample".to_vec(), vec![], vec![7; 300]];
    let all: Vec<_> = (0..2000).map(|n| input(&t, &samples, 5, n)).collect();
    assert!((0..2000).all(|n| input(&t, &samples, 5, n) == all[n as usize]));
    assert!(all.iter().all(|d| d.len() <= 100));
    let other = (0..2000).filter(|n| input(&t, &samples, 6, *n) != all[*n as usize]).count();
    assert!(other > 1500, "{other}");
}

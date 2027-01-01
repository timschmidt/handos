//! Hostile computers.

#[path = "damage/mod.rs"]
mod bodies;

use bodies::{hostile, samples};

#[test]
fn nothing_that_a_computer_sends_does_harm() {
    let mut dice = 0x2545_f491_4f6c_dd1du64;
    let mut roll = |n: usize| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        (dice >> 16) as usize % n
    };
    for sample in samples() {
        for end in 0..=sample.len() {
            hostile(&sample[..end]);
        }
        for _ in 0..1_500 {
            let mut d = sample.clone();
            for _ in 0..1 + roll(5) {
                let (i, b) = (roll(d.len()), roll(256) as u8);
                match roll(4) {
                    0 => d[i] = b,
                    1 => d[i] ^= 1 << (b & 7),
                    2 => d.insert(i, b),
                    _ if d.len() > 1 => _ = d.remove(i),
                    _ => {}
                }
            }
            hostile(&d);
        }
    }
}

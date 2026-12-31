//! Damaged and random packets from the controller.

#[path = "damage/mod.rs"]
mod bodies;

use bodies::{Tally, radio, samples};

/// So that the test below is about something.
#[test]
fn whole_packets() {
    let all: Vec<_> = samples().iter().map(|s| radio(s)).collect();
    let t = |to_host, reports, answers, said| Tally { to_host, reports, answers, said };
    assert_eq!(all, [t(4, 2, 1, 2), t(6, 1, 0, 2), t(2, 0, 0, 3), t(3, 1, 0, 1), t(3, 0, 0, 1)]);
}

#[test]
fn damaged_packets() {
    let mut dice = 0x2545_f491_4f6c_dd1du64;
    let mut roll = |n: usize| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        (dice >> 16) as usize % n
    };
    for sample in samples() {
        radio(&sample);
        for end in 0..sample.len() {
            radio(&sample[..end]);
        }
        for _ in 0..20_000 {
            let mut bytes = sample.clone();
            for _ in 0..=roll(4) {
                let at = roll(bytes.len());
                match roll(3) {
                    0 => bytes[at] = roll(256) as u8,
                    1 => bytes[at] ^= 1 << roll(8),
                    _ => {
                        let from = roll(bytes.len());
                        let piece = bytes[from..bytes.len().min(from + 30)].to_vec();
                        bytes.splice(at..at, piece);
                    }
                }
            }
            radio(&bytes);
        }
    }
}

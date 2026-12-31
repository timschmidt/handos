//! Hostile keyboards.

#[path = "damage/mod.rs"]
mod bodies;

use bodies::{MANY, PLAIN, keyboard, samples};
use hand_hid::Map;
use hand_hid::map::Error;

#[test]
fn damaged_maps_and_reports() {
    let mut dice = 0x2545_f491_4f6c_dd1du64;
    let mut roll = |n: usize| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        (dice >> 16) as usize % n
    };
    let mut parsed = 0;
    for sample in samples() {
        keyboard(&sample);
        for end in 0..sample.len() {
            keyboard(&sample[..end]);
        }
        for _ in 0..20_000 {
            let mut d = sample.clone();
            for _ in 0..1 + roll(4) {
                let (i, b) = (roll(d.len()), roll(256) as u8);
                match roll(4) {
                    0 => d[i] = b,
                    1 => d[i] ^= 1 << (b & 7),
                    2 => d.insert(i, b),
                    _ => _ = d.remove(i),
                }
            }
            let len = usize::from(u16::from_le_bytes([d[0], d[1]])).min(d.len() - 2);
            parsed += usize::from(Map::parse(&d[2..2 + len]).is_ok());
            keyboard(&d);
        }
    }
    assert!(parsed > 10_000, "only {parsed} were near enough to be read");
}

#[test]
fn sizes_that_run_over() {
    // A size and a count of four bytes each, whose product is 0 in 32 bits.
    let huge = [0x05, 7, 0x77, 0, 0, 1, 0, 0x97, 0, 0, 1, 0, 0x81, 2];
    assert_eq!(Map::parse(&huge), Err(Error::TooLong));
    // Many fields of nothing.
    assert_eq!(Map::parse(&[0x81; 1024]), Err(Error::NoKeys));
    assert_eq!(Map::parse(&[0x00; 1025]), Err(Error::TooLong));
    // Opened, and never closed; closed, and never opened; taken back, and never put away.
    assert_eq!(Map::parse(&[0xa1, 1]), Err(Error::Damaged));
    assert_eq!(Map::parse(&[0xc0]), Err(Error::Damaged));
    assert_eq!(Map::parse(&[0xb4]), Err(Error::Damaged));
    assert_eq!(Map::parse(&[0xa4; 5]), Err(Error::TooLong));
    // More reports with keys than there is room for.
    let mut many = vec![0x05, 7, 0x19, 4, 0x29, 5, 0x75, 1, 0x95, 1];
    (1..=5).for_each(|i| many.extend([0x85, i, 0x19, 4, 0x81, 2]));
    assert_eq!(Map::parse(&many), Err(Error::TooLong));
    many.truncate(many.len() - 6);
    assert!(Map::parse(&many).is_ok());
    for end in 1..PLAIN.len() {
        assert!(Map::parse(&PLAIN[..end]).is_err(), "{end}");
    }
    assert!(Map::parse(MANY).is_ok());
}

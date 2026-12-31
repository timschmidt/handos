//! Files and datagrams with damage in them.

#[path = "damage/mod.rs"]
mod damage;

mod common;

/// A head that says it is longer than the packet. `cargo xtask soak` found it.
#[test]
fn a_head_without_end() {
    let mut frame = damage::samples().into_iter().find(|s| s[0] == 3).unwrap();
    (frame[15], frame[18]) = (0x4f, 40);
    frame.truncate(1 + 14 + 40);
    (frame[17], frame[18]) = (0, 40);
    damage::run(&frame);
}

#[test]
fn nothing_breaks_it() {
    let (samples, mut dice) = (damage::samples(), common::Dice(11));
    samples.iter().for_each(|s| damage::run(s));
    for i in 0..20_000 {
        let mut s = samples[i % samples.len()].clone();
        for _ in 0..=dice.below(4) {
            let at = 1 + dice.below(s.len() as u64 - 1) as usize;
            match dice.below(5) {
                0 => s.truncate(at.max(2)),
                1 => _ = s.splice(at..at, damage::WORDS[dice.below(10) as usize].iter().copied()),
                2 => s[at] = dice.next() as u8,
                3 => s[at] ^= 1 << dice.below(8),
                _ => _ = s.drain(at..(at + dice.below(20) as usize).min(s.len())).count(),
            }
            if s.len() < 3 {
                break;
            }
        }
        damage::run(&s);
    }
}

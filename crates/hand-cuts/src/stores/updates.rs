//! The record of an update and of its trial: which firmware the boot loader starts next, and how often the new one has
//! tried. The boot loader is a model of its own, written after `bootloader_common_loader.c` of ESP-IDF 5.5.1 without
//! rollback, which is the one that the device has.
use crate::chip::Chip;
use crate::flash::run;
use crate::{Dice, Medium as _, Truth};
use embedded_storage_async::nor_flash::ReadNorFlash as _;
use hand_trial::{Begin, TRIES, begin, healthy, pardon};
use hand_update::boot::{RECORD_LEN, Write};

/// What starts next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Next {
    slot: u32,
    /// The starts of a firmware that has not got well yet.
    trial: Option<u32>,
}

pub struct Updates;

/// CRC-32 as the chip's ROM computes it from `u32::MAX`, a bit at a time from its definition.
fn crc(b: &[u8]) -> u32 {
    let bit = |c: u32, _| (c >> 1) ^ if c & 1 == 1 { 0xedb8_8320 } else { 0 };
    !b.iter().fold(0, |c, b| (0..8).fold(c ^ u32::from(*b), bit))
}

fn word(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The record that counts: its sector, its number, its state.
fn counts(m: &Chip) -> Option<(u32, u32, u32)> {
    let mut all = Vec::new();
    for sector in 0..2 {
        let mut b = [0; RECORD_LEN];
        run(m.whole().read(sector * 4096, &mut b)).ok()?;
        let (seq, state) = (word(&b, 0), word(&b, 24));
        if seq != u32::MAX && word(&b, 28) == crc(&seq.to_le_bytes()) && state != 3 && state != 4 {
            all.push((sector, seq, state));
        }
    }
    all.into_iter().max_by_key(|r| r.1)
}

fn next(m: &Chip) -> Next {
    // Without a record it is the first slot.
    let Some((sector, seq, state)) = counts(m) else { return Next { slot: 0, trial: None } };
    let mut tally = [0; 4 * TRIES as usize];
    _ = run(m.whole().read(sector * 4096 + 64, &mut tally));
    let starts = tally.as_chunks::<4>().0.iter().take_while(|w| **w != [0xff; 4]).count() as u32;
    Next { slot: (seq - 1) % 2, trial: (state == 0).then_some(starts) }
}

fn record(sector: u32, seq: u32, state: u32) -> Write {
    let mut record = [0xff; RECORD_LEN];
    record[..4].copy_from_slice(&seq.to_le_bytes());
    record[24..28].copy_from_slice(&state.to_le_bytes());
    record[28..].copy_from_slice(&crc(&seq.to_le_bytes()).to_le_bytes());
    Write { sector, record }
}

impl crate::Store for Updates {
    type Medium = Chip;
    type State = Next;

    fn begin(_: &mut Dice) -> (Self, Chip, Next) {
        // As `espflash` leaves it: no record.
        (Self, Chip::new(2), Next { slot: 0, trial: None })
    }

    fn work(&mut self, m: &Chip, dice: &mut Dice, truth: &mut Truth<Next>) {
        let mut flash = m.whole();
        for _ in 0..6 {
            let Next { slot, trial } = truth.sure;
            let old = Next { slot: 1 - slot, trial: None };
            let done = match trial {
                None if dice.below(3) > 0 => {
                    // An update, as `BootData::select` has it done. The firmware that runs needs a record first.
                    let (sector, seq) = match counts(m) {
                        Some((sector, seq, _)) => (sector, seq),
                        None => {
                            let first = run(record(0, slot + 1, 2).store(&mut flash, 0));
                            if truth.one(truth.sure, first).is_none() {
                                return;
                            }
                            (0, slot + 1)
                        }
                    };
                    let new = Next { slot: 1 - slot, trial: Some(0) };
                    truth.one(new, run(record(1 - sector, seq + 1, 0).store(&mut flash, 0)))
                }
                None => {
                    let done = run(begin(&mut flash, 0, slot));
                    assert!(m.is_off() || done == Ok(Begin::Settled), "{done:?}");
                    truth.one(truth.sure, done).map(drop)
                }
                Some(starts) => {
                    let after = if starts < TRIES { Next { slot, trial: Some(starts + 1) } } else { old };
                    let done = run(begin(&mut flash, 0, slot));
                    if let Ok(done) = done {
                        let want = if starts < TRIES { Begin::Trial { start: starts + 1 } } else { Begin::WentBack };
                        assert_eq!(done, want);
                    }
                    if truth.one(after, done).is_none() {
                        return;
                    }
                    if starts == TRIES {
                        continue;
                    }
                    // Without its record the old firmware is next, as it says there.
                    // Of its count, the first may be gone before the rest.
                    let fewer = (0..=starts).map(|n| Next { slot, trial: Some(n) });
                    match dice.below(4) {
                        0 => {
                            truth.maybe.extend(fewer.chain([old]));
                            truth.one(Next { slot, trial: None }, run(healthy(&mut flash, 0, slot))).map(drop)
                        }
                        1 => {
                            truth.maybe.extend(fewer.chain([old]));
                            truth.one(Next { slot, trial: Some(0) }, run(pardon(&mut flash, 0, slot)))
                        }
                        _ => Some(()),
                    }
                }
            };
            if done.is_none() {
                return;
            }
        }
    }

    fn read(&mut self, m: &Chip) -> Result<Next, String> {
        if m.is_off() { Err("no power".into()) } else { Ok(next(m)) }
    }
}

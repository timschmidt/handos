//! Counting wrong tries in flash, and the waiting time they cost.
//!
//! Two sectors hold a log of 16-byte entries: sequence number, number of
//! tries that have not been followed by a right one, checksum. A try is
//! counted before it is checked, so pulling the battery does not save one.
//! An entry that was cut short counts as a try as well.

use crate::Error;
use embedded_storage_async::nor_flash::{NorFlash, NorFlashErrorKind};
use sha2::{Digest, Sha256};

use crate::lock::{SECTOR, flash_error};

const ENTRY: usize = 16;
const PER_SECTOR: usize = SECTOR as usize / ENTRY;
/// How much is read at once.
const PIECE: usize = 256;

/// Milliseconds to wait after so many wrong tries in a row. The first three
/// are free, because fingers slip on small keys.
pub fn delay(failures: u32) -> u64 {
    1000 * match failures {
        0..=3 => 0,
        4 => 30,
        5 => 60,
        6 => 5 * 60,
        7 => 15 * 60,
        _ => 60 * 60,
    }
}

/// Where the wait stops growing. Assumed when the log is unreadable.
const MANY: u32 = 8;

/// A wait that is measured by the time since the start only. The time of day
/// never enters, so setting the clock changes nothing, and a restart begins
/// the wait anew.
#[derive(Debug)]
pub(crate) struct Wait {
    left: u64,
    seen: u64,
}

impl Wait {
    pub fn new(now: u64, failures: u32) -> Self {
        Wait { left: delay(failures), seen: now }
    }

    pub fn left(&mut self, now: u64) -> u64 {
        // Time that was counted once is not counted again, should the clock jump back.
        self.left = self.left.saturating_sub(now.saturating_sub(self.seen));
        self.seen = self.seen.max(now);
        self.left
    }

    pub fn restart(&mut self, now: u64, failures: u32) {
        self.left(now);
        self.left = delay(failures);
    }
}

#[derive(Debug)]
pub(crate) struct Tries {
    pub failures: u32,
    seq: u32,
    /// Offset of the pair of sectors.
    base: u32,
    sector: u32,
    /// Next free entry of the sector.
    next: usize,
}

fn encode(seq: u32, failures: u32) -> [u8; ENTRY] {
    let mut e = [0; ENTRY];
    e[..4].copy_from_slice(&seq.to_le_bytes());
    e[4..8].copy_from_slice(&failures.to_le_bytes());
    let mut h = Sha256::new();
    h.update(b"HandOS tries 1");
    h.update(&e[..8]);
    e[8..].copy_from_slice(&h.finalize()[..8]);
    e
}

fn decode(e: &[u8; ENTRY]) -> Option<(u32, u32)> {
    let word = |i: usize| u32::from_le_bytes([e[i], e[i + 1], e[i + 2], e[i + 3]]);
    let (seq, failures) = (word(0), word(4));
    (*e == encode(seq, failures)).then_some((seq, failures))
}

impl Tries {
    /// A new log. One sector is always readable once this is done.
    pub async fn create<F: NorFlash>(flash: &mut F, base: u32, failures: u32) -> Result<Self, Error> {
        let mut t = Tries { failures, seq: 0, base, sector: 1, next: PER_SECTOR };
        t.put(flash, failures).await?;
        Ok(t)
    }

    pub async fn mount<F: NorFlash>(flash: &mut F, base: u32) -> Result<Self, Error> {
        let mut t = Tries { failures: 0, seq: 0, base, sector: 0, next: 0 };
        for sector in 0..2 {
            // Written entries behind the latest good one, and the end of all.
            let (mut latest, mut torn, mut end) = (false, 0, 0);
            let mut piece = [0; PIECE];
            for p in 0..SECTOR as usize / PIECE {
                let at = base + sector * SECTOR + (p * PIECE) as u32;
                flash.read(at, &mut piece).await.map_err(flash_error)?;
                for (i, e) in piece.as_chunks::<ENTRY>().0.iter().enumerate() {
                    if *e == [0xff; ENTRY] {
                        continue;
                    }
                    end = p * PIECE / ENTRY + i + 1;
                    match decode(e) {
                        Some((seq, failures)) if seq > t.seq => {
                            (t.seq, t.failures, t.sector) = (seq, failures, sector);
                            (latest, torn) = (true, 0);
                        }
                        _ => torn += 1,
                    }
                }
            }
            if latest {
                t.failures = t.failures.saturating_add(torn);
                t.next = end;
            }
        }
        if t.seq == 0 {
            // No cut leaves it like this, so the flash is damaged or was
            // tampered with. The owner waits once, and is not locked out.
            return Self::create(flash, base, MANY).await;
        }
        Ok(t)
    }

    /// When this returns, the number is in flash and has been read back.
    pub async fn put<F: NorFlash>(&mut self, flash: &mut F, failures: u32) -> Result<(), Error> {
        // If the sector does not take it, the other one may.
        let mut last = Error::Flash(NorFlashErrorKind::Other);
        for _ in 0..2 {
            match self.append(flash, failures).await {
                Ok(()) => return Ok(()),
                Err(e) => last = e,
            }
            self.next = PER_SECTOR;
        }
        Err(last)
    }

    async fn append<F: NorFlash>(&mut self, flash: &mut F, failures: u32) -> Result<(), Error> {
        if self.next >= PER_SECTOR {
            let other = 1 - self.sector;
            let from = self.base + other * SECTOR;
            // Until the first entry is written there, the old sector counts.
            flash.erase(from, from + SECTOR).await.map_err(flash_error)?;
            (self.sector, self.next) = (other, 0);
        }
        let at = self.base + self.sector * SECTOR + (self.next * ENTRY) as u32;
        let entry = encode(self.seq + 1, failures);
        self.next += 1;
        flash.write(at, &entry).await.map_err(flash_error)?;
        let mut back = [0; ENTRY];
        flash.read(at, &mut back).await.map_err(flash_error)?;
        if back != entry {
            return Err(Error::Flash(NorFlashErrorKind::Other));
        }
        self.seq += 1;
        self.failures = failures;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Flash, TEARS, TestRandom, run};

    #[test]
    fn delays_grow() {
        assert!((0..20).all(|n| delay(n) <= delay(n + 1)));
        assert_eq!((delay(3), delay(4), delay(1000)), (0, 30_000, 3_600_000));
    }

    #[test]
    fn no_clock_trick_shortens_the_wait() {
        let mut w = Wait::new(5000, 5);
        assert_eq!(w.left(5000), 60_000);
        assert_eq!(w.left(15_000), 50_000);
        // Back and forth over the same ten seconds.
        for _ in 0..100 {
            assert_eq!((w.left(0), w.left(15_000)), (50_000, 50_000));
        }
        assert_eq!((w.left(64_999), w.left(65_000), w.left(u64::MAX)), (1, 0, 0));
        w.restart(0, 4);
        assert_eq!(w.left(u64::MAX), 30_000, "this clock has run out");
    }

    /// Through many sector changes, cut at every step in every way: the
    /// number read is the old or the new one, or one more for a torn entry.
    #[test]
    fn cuts() {
        let mut random = TestRandom::new();
        let mut torn = 0;
        for start in [0usize, 1, 254, 255, 256, 511, 700] {
            let mut flash = Flash::new(2);
            let mut t = run(Tries::create(&mut flash, 0, 0)).unwrap();
            for i in 0..start {
                run(t.put(&mut flash, i as u32 % 3)).unwrap();
            }
            let before = t.failures;
            for tear in TEARS {
                for step in 1.. {
                    let mut f = flash.clone();
                    f.random = random.0.clone();
                    random.0.next();
                    f.cut = Some((f.steps + step, tear));
                    let mut t = run(Tries::mount(&mut f, 0)).unwrap();
                    assert_eq!(t.failures, before);
                    let done = run(t.put(&mut f, 7)).is_ok();
                    let cut = f.off;
                    f.power_on();
                    let mut t = run(Tries::mount(&mut f, 0)).unwrap();
                    if done {
                        assert_eq!(t.failures, 7);
                    } else {
                        assert!([before, before + 1, 7].contains(&t.failures), "{} from {before}", t.failures);
                        torn += u32::from(t.failures == before + 1);
                    }
                    // It goes on from there.
                    for n in [3, 9] {
                        run(t.put(&mut f, n)).unwrap();
                        assert_eq!(run(Tries::mount(&mut f, 0)).unwrap().failures, n);
                    }
                    if !cut {
                        break;
                    }
                }
            }
        }
        assert!(torn > 0);
    }

    /// Damage never lowers the number by more than the entries it hit.
    #[test]
    fn damage() {
        let mut flash = Flash::new(2);
        let mut t = run(Tries::create(&mut flash, 0, 0)).unwrap();
        for i in 1..=5 {
            run(t.put(&mut flash, i)).unwrap();
        }
        for at in 0..8192 {
            for bit in 0..8 {
                let mut f = flash.clone();
                f.data[at] ^= 1 << bit;
                f.damaged = true;
                let n = run(Tries::mount(&mut f, 0)).unwrap().failures;
                assert!(n >= 5, "{n} at {at}");
            }
        }
        flash.damaged = true;
        flash.data.fill(0xff);
        assert_eq!(run(Tries::mount(&mut flash.clone(), 0)).unwrap().failures, MANY);
        let mut random = TestRandom::new();
        flash.data.fill_with(|| random.0.next() as u8);
        assert_eq!(run(Tries::mount(&mut flash, 0)).unwrap().failures, MANY);
    }

    #[test]
    fn a_worn_sector_is_left() {
        let mut flash = Flash::new(2);
        let mut t = run(Tries::create(&mut flash, 0, 0)).unwrap();
        flash.bad_write = Some(0);
        run(t.put(&mut flash, 1)).unwrap();
        assert_eq!((t.sector, run(Tries::mount(&mut flash, 0)).unwrap().failures), (1, 1));
        flash.bad_write = Some(0);
        flash.worse = true;
        assert!(run(t.put(&mut flash, 2)).is_err(), "not counted, so the caller must not try");
    }
}

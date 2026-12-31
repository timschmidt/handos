//! How much of each hour has been used, band by band, in a form that survives restarts.
//!
//! EN 300 220-2 clause 4.4.3 limits the sum of transmissions within any hour. The sum is kept in steps of five minutes
//! and always covers a little more than an hour, so rounding only ever costs airtime.
//!
//! **Restarts.** A crash right after sending must not lose the entry. So airtime is paid for in advance: the caller
//! stores a record in which some airtime is already spent, and only then may it be used. One record covers several
//! packets, which keeps flash writes rare. After a restart, whatever was paid for counts as used just now.

use crate::region::EU_BANDS;

const BANDS: usize = EU_BANDS.len();
const STEP_MS: u64 = 5 * 60 * 1000;
/// Twelve full steps are an hour; the thirteenth is the one still running.
const STEPS: usize = 13;
const HOUR_MS: u32 = 3_600_000;

const MAGIC: [u8; 2] = *b"A1";
/// Size of the stored record: mark, bands of (steps + advance) in milliseconds, checksum.
pub const RECORD_LEN: usize = 2 + BANDS * (STEPS + 1) * 4 + 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    /// The hour is used up. Try again after this many milliseconds at the earliest.
    Wait(u32),
    /// Store a new record first.
    StoreFirst,
    /// One such packet alone is longer than the hour allows.
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Band {
    /// Milliseconds sent per step, newest first.
    steps: [u32; STEPS],
    /// Stored as spent, not sent yet.
    paid: u32,
}

impl Band {
    const fn new() -> Self {
        Self { steps: [0; STEPS], paid: 0 }
    }

    fn used(&self) -> u32 {
        self.steps.iter().fold(0, |sum, s| sum.saturating_add(*s))
    }

    fn age(&mut self, steps: u64) {
        let n = steps.min(STEPS as u64) as usize;
        self.steps.rotate_right(n);
        self.steps[..n].fill(0);
    }
}

fn limit_ms(band: usize) -> u32 {
    HOUR_MS / 1000 * EU_BANDS[band].duty_permille as u32
}

/// A record on its way to storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub bytes: [u8; RECORD_LEN],
    paid: [u32; BANDS],
    spends: u32,
}

#[derive(Clone, Debug)]
pub struct Airtime {
    bands: [Band; BANDS],
    /// Start of the running step on the caller's clock.
    step_start: u64,
    /// Counts transmissions, to tell a record that was overtaken by one.
    spends: u32,
}

impl Airtime {
    /// Only for a device that has never sent, such as at first setup.
    pub const fn never_used() -> Self {
        Self { bands: [Band::new(); BANDS], step_start: 0, spends: 0 }
    }

    /// Continue from a stored record. `elapsed_ms` is the time since it was stored, if a clock that ran through the
    /// restart can tell; otherwise none is assumed to have passed. A damaged or missing record counts as all used.
    pub fn restore(bytes: &[u8], elapsed_ms: Option<u64>, now_ms: u64) -> Self {
        let mut this = Self { bands: [Band::new(); BANDS], step_start: now_ms, spends: 0 };
        if this.read(bytes).is_none() {
            for (i, band) in this.bands.iter_mut().enumerate() {
                *band = Band::new();
                band.steps[0] = limit_ms(i);
            }
            return this;
        }
        for band in &mut this.bands {
            band.age(elapsed_ms.unwrap_or(0) / STEP_MS);
            // The advance may have been used at any time up to now.
            band.steps[0] = band.steps[0].saturating_add(band.paid);
            band.paid = 0;
        }
        this
    }

    fn read(&mut self, bytes: &[u8]) -> Option<()> {
        let bytes: &[u8; RECORD_LEN] = bytes.try_into().ok()?;
        let (body, sum) = bytes.split_at(RECORD_LEN - 4);
        if body[..2] != MAGIC || checksum(body).to_le_bytes() != sum {
            return None;
        }
        let mut words = body[2..].as_chunks().0.iter().map(|w| u32::from_le_bytes(*w));
        for band in &mut self.bands {
            for step in &mut band.steps {
                *step = words.next()?;
            }
            band.paid = words.next()?;
        }
        Some(())
    }

    fn advance(&mut self, now_ms: u64) {
        let steps = now_ms.saturating_sub(self.step_start) / STEP_MS;
        if steps > 0 {
            for band in &mut self.bands {
                band.age(steps);
            }
            self.step_start += steps * STEP_MS;
        }
    }

    /// Milliseconds left in this band at the moment.
    pub fn left_ms(&mut self, band: u8, now_ms: u64) -> u32 {
        self.advance(now_ms);
        match self.bands.get(band as usize) {
            Some(b) => limit_ms(band as usize).saturating_sub(b.used()),
            None => 0,
        }
    }

    /// May `ms` be sent now?
    pub fn check(&mut self, band: u8, ms: u32, now_ms: u64) -> Result<(), Hold> {
        self.advance(now_ms);
        let index = band as usize;
        let Some(b) = self.bands.get(index) else { return Err(Hold::Never) };
        let limit = limit_ms(index);
        if ms > limit {
            return Err(Hold::Never);
        }
        if b.used().saturating_add(ms) > limit {
            // Steps leave from the oldest end, one every five minutes.
            let mut used = b.used();
            let mut wait = STEP_MS - (now_ms.saturating_sub(self.step_start)).min(STEP_MS);
            for step in b.steps.iter().rev() {
                used -= (*step).min(used);
                if used.saturating_add(ms) <= limit {
                    break;
                }
                wait += STEP_MS;
            }
            return Err(Hold::Wait(wait as u32));
        }
        if b.paid < ms { Err(Hold::StoreFirst) } else { Ok(()) }
    }

    /// Enter a transmission. Call before it starts, after [`check`](Self::check).
    #[cfg(feature = "transmit")]
    pub(crate) fn spend(&mut self, band: u8, ms: u32) {
        if let Some(b) = self.bands.get_mut(band as usize) {
            b.paid = b.paid.saturating_sub(ms);
            b.steps[0] = b.steps[0].saturating_add(ms);
        }
        self.spends = self.spends.wrapping_add(1);
    }

    /// A record that pays for at least `ms` more in this band. It counts once [`stored`](Self::stored) is called.
    pub fn record(&mut self, band: u8, ms: u32, now_ms: u64) -> Record {
        self.advance(now_ms);
        let mut paid = [0; BANDS];
        for (i, b) in self.bands.iter().enumerate() {
            paid[i] = b.paid;
            if i == band as usize {
                // An eighth of the allowance at a time, so about eight writes an hour at most.
                paid[i] = paid[i].max(ms).max(limit_ms(i) / 8).min(limit_ms(i).saturating_sub(b.used()).max(b.paid));
            }
        }
        let mut bytes = [0; RECORD_LEN];
        bytes[..2].copy_from_slice(&MAGIC);
        let words = self.bands.iter().zip(paid).flat_map(|(b, p)| b.steps.into_iter().chain([p]));
        for (out, word) in bytes[2..RECORD_LEN - 4].as_chunks_mut::<4>().0.iter_mut().zip(words) {
            out.copy_from_slice(&word.to_le_bytes());
        }
        let sum = checksum(&bytes[..RECORD_LEN - 4]);
        bytes[RECORD_LEN - 4..].copy_from_slice(&sum.to_le_bytes());
        Record { bytes, paid, spends: self.spends }
    }

    /// The record has safely reached storage. Has no effect if something was sent since the record was made: it then
    /// no longer tells the truth, and the next check asks for a new one.
    pub fn stored(&mut self, record: &Record) {
        if record.spends != self.spends {
            return;
        }
        for (band, paid) in self.bands.iter_mut().zip(record.paid) {
            band.paid = paid;
        }
    }
}

/// CRC-32 (IEEE), bit by bit: the record is small and rarely written.
fn checksum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0u32, |crc, b| {
        (0..8).fold(crc ^ *b as u32, |c, _| if c & 1 == 1 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 })
    })
}

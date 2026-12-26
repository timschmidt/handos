//! What the output does with a stream's sample rate.
//!
//! The usual rates up to 48 kHz go out as they are. 88.2 and 96 kHz do too if
//! the DAC takes them (`direct_high`; the PCM5102A does), 176.4 and 192 kHz
//! are divided by four: nobody hears the difference, and every later stage
//! costs a quarter. Anything else is refused here; [`crate::resample`] can turn it
//! into one of the others.

/// The DAC's native rates (Hz), ascending.
pub const NATIVE_RATES: [u32; 9] = [8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RatePlan {
    /// Play at this rate, no conversion.
    Native(u32),
    /// Decimate by `factor` (2 or 4) and play at `rate`.
    Decimate { factor: u8, rate: u32 },
    /// The DAC takes this high rate directly.
    DirectHigh(u32),
    /// Not playable.
    Unsupported,
}

/// Decide how a stream at `rate` Hz is played. `direct_high` says whether
/// the DAC accepts 96 kHz (and 88.2 kHz) directly.
#[must_use]
pub fn rate_plan(rate: u32, direct_high: bool) -> RatePlan {
    if NATIVE_RATES.contains(&rate) {
        return RatePlan::Native(rate);
    }
    match rate {
        88200 | 96000 if direct_high => RatePlan::DirectHigh(rate),
        88200 | 96000 => RatePlan::Decimate { factor: 2, rate: rate / 2 },
        176_400 | 192_000 => RatePlan::Decimate { factor: 4, rate: rate / 4 },
        _ => RatePlan::Unsupported,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans() {
        assert_eq!(rate_plan(44100, false), RatePlan::Native(44100));
        assert_eq!(rate_plan(96000, false), RatePlan::Decimate { factor: 2, rate: 48000 });
        assert_eq!(rate_plan(96000, true), RatePlan::DirectHigh(96000));
        assert_eq!(rate_plan(176_400, false), RatePlan::Decimate { factor: 4, rate: 44100 });
        assert_eq!(rate_plan(64000, false), RatePlan::Unsupported);
    }
}

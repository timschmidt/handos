//! What the law allows. Nothing in this crate transmits without asking here first.
//!
//! Every number names the rule it comes from. Read on 2026-12-24:
//! - US: 47 CFR 15.247 and 15.249, ecfr.gov, text of 2026-12-01.
//! - EU: ETSI EN 300 220-2 V3.3.1 (2025-03), table 4 (bands K to Q) and clause 4.4.3 (duty cycle over one hour).
//!   Single countries may differ; ERC Recommendation 70-03 lists where.
//! - Australia: Radiocommunications (Low Interference Potential Devices) Class Licence 2015, compilation 9 of
//!   2023-03-02, legislation.gov.au F2015L01438, item 58. Read on 2027-01-01.
//! - New Zealand: **its table was not read**, the page of the gazette did not open. It is Notice 2022-go3100 (short range
//!   devices). Until somebody has, the lower Australian limits are kept there too.
//!
//! These are the limits a device must keep. They do not replace the equipment authorisation of a product.

use crate::lora::{Bandwidth, Link};

/// Power and gain are in hundredths of a decibel, to stay exact without floating point.
pub type CentiDb = i32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Region {
    /// United States, 902-928 MHz.
    Us902,
    /// European Union and countries that follow EN 300 220, 863-870 MHz.
    Eu863,
    /// Australia and New Zealand, 915-928 MHz.
    Anz915,
}

/// The owner says that an antenna is connected, and which. Transmitting without one can destroy the power amplifier.
///
/// There is no default on purpose: only a question put to a person can produce this value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AntennaFitted {
    gain: CentiDb,
}

impl AntennaFitted {
    /// `gain_centi_dbi` is the antenna's gain over an isotropic one. If unknown, state too much rather than too little:
    /// 215 is a perfect half-wave antenna.
    pub const fn confirmed_by_owner(gain_centi_dbi: i16) -> Self {
        Self { gain: gain_centi_dbi as CentiDb }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The signal would lie outside the region's bands, wholly or in part.
    OutsideBand,
    /// The rule allows less power than the chip can be set to.
    PowerTooLow,
}

/// Which rule a transmission runs under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    /// 47 CFR 15.247(a)(2), (b)(3): digital modulation at least 500 kHz wide, 1 W.
    UsDigital,
    /// 47 CFR 15.249(a): any modulation, 50 mV/m at 3 m.
    UsLowPower,
    /// A row of EN 300 220-2 table 4, by its place in [`EU_BANDS`].
    Eu(u8),
    /// Item 58 of the Australian class licence: digital modulation, 1 W radiated, 25 mW in any 3 kHz.
    AuDigital,
}

/// Permission for one transmission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grant {
    /// What the chip is set to: the wish, or the legal maximum if that is lower.
    pub power_dbm: i8,
    pub rule: Rule,
}

pub struct EuBand {
    pub from_hz: u32,
    pub to_hz: u32,
    /// Effective radiated power, relative to a half-wave dipole.
    pub erp: CentiDb,
    /// Share of any hour, in units of 0.1 %.
    pub duty_permille: u16,
}

const fn eu(from_khz: u32, to_khz: u32, erp: CentiDb, duty_permille: u16) -> EuBand {
    EuBand { from_hz: from_khz * 1000, to_hz: to_khz * 1000, erp, duty_permille }
}

const MW_25: CentiDb = 1397;
const MW_500: CentiDb = 2698;

/// EN 300 220-2 table 4. The alternative to the duty cycle, "polite spectrum access", has timing rules of its own that
/// this driver does not claim to meet, so listening first never buys more airtime here.
///
/// Row P (869.7-870 MHz, 5 mW, no duty limit) is left out: row Q covers the same band.
/// The order is part of the stored airtime record: add at the end only.
pub static EU_BANDS: [EuBand; 6] = [
    eu(863_000, 865_000, MW_25, 1),    // K
    eu(865_000, 868_000, MW_25, 10),   // L
    eu(868_000, 868_600, MW_25, 10),   // M
    eu(868_700, 869_200, MW_25, 1),    // N
    eu(869_400, 869_650, MW_500, 100), // O
    eu(869_700, 870_000, MW_25, 10),   // Q
];

/// What the high-power amplifier can be set to (data sheet 13.4.4).
pub const CHIP_MIN_DBM: i8 = -9;
pub const CHIP_MAX_DBM: i8 = 22;

impl Region {
    /// Decide whether and how strongly this may be sent. `wish_dbm` is the power at the antenna connector.
    pub fn grant(self, link: &Link, antenna: AntennaFitted, wish_dbm: i8) -> Result<Grant, Refusal> {
        let half = link.bandwidth.hz().div_ceil(2);
        let low = link.frequency_hz.saturating_sub(half);
        let high = link.frequency_hz.saturating_add(half);
        let inside = |from: u32, to: u32| low >= from && high <= to;

        let (limit, rule) = match self {
            Self::Us902 => {
                if !inside(902_000_000, 928_000_000) {
                    return Err(Refusal::OutsideBand);
                }
                if link.bandwidth >= Bandwidth::Khz500 {
                    // 1 W conducted, less what the antenna has above 6 dBi (15.247(b)(3) and (4)). The density limit
                    // of (e), 8 dBm in 3 kHz, is 30.2 dBm for this width and so never the tighter one.
                    (3000 - (antenna.gain - 600).max(0), Rule::UsDigital)
                } else {
                    // Narrower signals reach 15.247 only by hopping over 25 or 50 channels, with 0.4 s per channel
                    // (15.247(a)(1)(i)). This driver stays on one frequency, so that rule and its 1 W are never used.
                    // What is left is 15.249: 50 mV/m at 3 m, which is (0.05 V/m * 3 m)^2 / 30 = 0.75 mW, -1.25 dBm
                    // radiated.
                    (-125 - antenna.gain, Rule::UsLowPower)
                }
            }
            Self::Eu863 => {
                let at = EU_BANDS.iter().position(|b| inside(b.from_hz, b.to_hz)).ok_or(Refusal::OutsideBand)?;
                // A dipole has 2.15 dB over the isotropic antenna that gains are stated against.
                (EU_BANDS[at].erp - antenna.gain + 215, Rule::Eu(at as u8))
            }
            Self::Anz915 => {
                if !inside(915_000_000, 928_000_000) {
                    return Err(Refusal::OutsideBand);
                }
                // 25 mW in 3 kHz would allow 27.2 dBm in the narrowest width that there is here, 62.5 kHz, if the
                // signal were flat. It is not quite: 2 dB are kept for that.
                let dense = match link.bandwidth {
                    Bandwidth::Khz62 => 2517,
                    Bandwidth::Khz125 => 2818,
                    _ => 3000,
                };
                (dense - antenna.gain, Rule::AuDigital)
            }
        };
        let allowed = limit.div_euclid(100).min(CHIP_MAX_DBM as CentiDb);
        if allowed < CHIP_MIN_DBM as CentiDb {
            return Err(Refusal::PowerTooLow);
        }
        // `allowed` lies between the two chip limits here.
        Ok(Grant { power_dbm: (allowed as i8).min(wish_dbm).max(CHIP_MIN_DBM), rule })
    }
}

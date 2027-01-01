//! Radio settings a MeshCore network agrees on. A radio with others hears nothing of it.
//!
//! From <https://api.meshcore.nz/api/v1/config>, which MeshCore's own documentation (docs/radio_presets.md) names as
//! the official list. Read on 2026-12-25, and again on 2027-01-01. The names are shorter here.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preset {
    pub name: &'static str,
    pub frequency_hz: u32,
    pub bandwidth_hz: u32,
    pub spreading_factor: u8,
    /// The second number of the coding rate 4/n.
    pub coding_rate: u8,
    /// For [`Config::path_hash_size`](crate::Config::path_hash_size).
    pub path_hash_size: u8,
}

const fn narrow(name: &'static str, khz: u32, spreading_factor: u8, coding_rate: u8, path_hash_size: u8) -> Preset {
    Preset { name, frequency_hz: khz * 1000, bandwidth_hz: 62_500, spreading_factor, coding_rate, path_hash_size }
}

/// Power is not part of a preset: what is allowed depends on region, bandwidth and antenna. **In the US, a fixed
/// channel this narrow falls under 47 CFR 15.249, about -1 dBm; see `hand-radio`.**
pub const USA: Preset = narrow("USA", 910_525, 7, 5, 1);
pub const CANADA: Preset = narrow("Canada", 910_525, 7, 5, 3);
pub const SOUTHERN_CALIFORNIA: Preset = narrow("S. California", 927_875, 7, 5, 3);

pub const EU_UK_NARROW: Preset = narrow("EU, UK", 869_618, 8, 8, 1);
pub const NETHERLANDS: Preset = narrow("Netherlands", 869_618, 7, 5, 1);
/// Also for Slovakia.
pub const HUNGARY: Preset = narrow("Hungary", 869_618, 7, 5, 2);
pub const CZECHIA: Preset = narrow("Czechia", 869_432, 7, 5, 2);

pub const AUSTRALIA: Preset = narrow("Australia", 916_575, 7, 7, 2);
pub const AUSTRALIA_MID: Preset = Preset { bandwidth_hz: 125_000, ..narrow("Australia Mid", 915_075, 9, 5, 2) };
pub const SOUTH_AUSTRALIA: Preset = narrow("SA, WA", 923_125, 8, 8, 2);
pub const QUEENSLAND: Preset = narrow("Queensland", 923_125, 8, 5, 2);
pub const NEW_ZEALAND: Preset = narrow("New Zealand", 917_375, 7, 5, 2);

impl Preset {
    /// Symbols before each packet. The original uses these two, and so must anyone who wants sleeping receivers to
    /// hear them.
    pub const fn preamble(&self) -> u16 {
        if self.spreading_factor <= 8 { 32 } else { 16 }
    }
}

//! Radio settings a MeshCore network agrees on. A radio with others hears nothing of it.
//!
//! From <https://api.meshcore.nz/api/v1/config>, which MeshCore's own documentation (docs/radio_presets.md) names as
//! the official list. Read on 2026-12-25.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preset {
    pub name: &'static str,
    pub frequency_hz: u32,
    pub bandwidth_hz: u32,
    pub spreading_factor: u8,
    /// The second number of the coding rate 4/n.
    pub coding_rate: u8,
}

/// Power is not part of a preset: what is allowed depends on region, bandwidth and antenna. **In the US, a fixed
/// channel this narrow falls under 47 CFR 15.249, about -1 dBm; see `hand-radio`.**
pub const USA: Preset =
    Preset { name: "USA", frequency_hz: 910_525_000, bandwidth_hz: 62_500, spreading_factor: 7, coding_rate: 5 };

pub const EU_UK_NARROW: Preset = Preset {
    name: "EU/UK (Narrow)",
    frequency_hz: 869_618_000,
    bandwidth_hz: 62_500,
    spreading_factor: 8,
    coding_rate: 8,
};

impl Preset {
    /// Symbols before each packet. The original uses these two, and so must anyone who wants sleeping receivers to
    /// hear them.
    pub const fn preamble(&self) -> u16 {
        if self.spreading_factor <= 8 { 32 } else { 16 }
    }
}

//! Where the radio of the mesh may send, from what the owner has chosen.
//!
//! Nothing here sends. Whoever has a radio that can asks [`Joined::tune_mesh`](crate::Joined::tune_mesh) how to set it,
//! and gives [`Plan::region`] to `hand-radio`, which looks at each packet again: band, power and the time that is left.

use hand_apps::services::{Air, Pref, Settings};
use hand_meshcore::Timing;
use hand_meshcore::presets::{self, Preset};
use hand_radio::region::{EU_BANDS, Rule};
use hand_radio::{AntennaFitted, Bandwidth, Coding, Link, Region, SYNC_PRIVATE, Spreading};

/// A perfect half-wave antenna. That of the T-Deck Pro is weaker, so less is sent than would be allowed.
pub const ANTENNA: AntennaFitted = AntennaFitted::confirmed_by_owner(215);

/// In the order of `Strings::setup_regions`, without the last one, which only receives.
const REGIONS: [(Region, &[Preset]); 3] = [
    (Region::Eu863, &[presets::EU_UK_NARROW, presets::NETHERLANDS, presets::HUNGARY, presets::CZECHIA]),
    (Region::Us902, &[presets::USA, presets::CANADA, presets::SOUTHERN_CALIFORNIA]),
    (
        Region::Anz915,
        &[
            presets::AUSTRALIA,
            presets::AUSTRALIA_MID,
            presets::SOUTH_AUSTRALIA,
            presets::QUEENSLAND,
            presets::NEW_ZEALAND,
        ],
    ),
];

/// How the radio is to be set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub region: Region,
    pub link: Link,
    pub path_hash_size: u8,
}

impl Plan {
    /// The one that the owner has chosen. `None` if nothing may be sent: they were never asked, or want only to receive.
    #[must_use]
    pub fn chosen(s: &(impl Settings + ?Sized)) -> Option<Self> {
        let preset = usize::try_from(s.pref(Pref::MeshPreset)).ok()?.checked_sub(1)?;
        let (region, all) = REGIONS.get(usize::try_from(s.pref(Pref::Region)).ok()?)?;
        // One of another region, after a power cut between the two settings: then the usual one of this region.
        Self::new(*region, all.get(preset).or(all.first())?)
    }

    fn new(region: Region, p: &Preset) -> Option<Self> {
        let bandwidth = match p.bandwidth_hz {
            62_500 => Bandwidth::Khz62,
            125_000 => Bandwidth::Khz125,
            250_000 => Bandwidth::Khz250,
            _ => return None,
        };
        let spreading = match p.spreading_factor {
            7 => Spreading::Sf7,
            8 => Spreading::Sf8,
            9 => Spreading::Sf9,
            10 => Spreading::Sf10,
            11 => Spreading::Sf11,
            _ => return None,
        };
        let coding = match p.coding_rate {
            5 => Coding::Of5,
            6 => Coding::Of6,
            7 => Coding::Of7,
            8 => Coding::Of8,
            _ => return None,
        };
        let (frequency_hz, preamble) = (p.frequency_hz, p.preamble());
        let link = Link { frequency_hz, bandwidth, spreading, coding, preamble, sync_word: SYNC_PRIVATE };
        Some(Self { region, link, path_hash_size: p.path_hash_size })
    }

    #[must_use]
    pub fn timing(&self) -> Timing {
        Timing { empty_us: self.link.airtime_us(0), full_us: self.link.airtime_us(255) }
    }

    /// What the law leaves: nothing if the signal would not lie within the region's bands.
    #[must_use]
    pub fn air(&self) -> Option<Air> {
        let grant = self.region.grant(&self.link, ANTENNA, i8::MAX).ok()?;
        let share = match grant.rule {
            Rule::Eu(band) => EU_BANDS.get(usize::from(band))?.duty_permille,
            _ => 1000,
        };
        Some(Air { khz: self.link.frequency_hz / 1000, dbm: grant.power_dbm, share })
    }
}

/// The networks of a region, by their names.
#[must_use]
pub fn preset(region: i32, i: usize) -> Option<&'static str> {
    REGIONS.get(usize::try_from(region).ok()?)?.1.get(i).map(|p| p.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name on a list is no proof: each one is asked of the code that keeps the limits.
    #[test]
    fn each_network_lies_in_its_region() {
        for (region, all) in REGIONS {
            for p in all {
                let plan = Plan::new(region, p).unwrap();
                let air = plan.air().unwrap_or_else(|| panic!("{} is outside", p.name));
                assert_eq!(air.khz * 1000, p.frequency_hz);
                assert!((-9..=22).contains(&air.dbm), "{}", p.name);
                let (most, share) = match region {
                    Region::Eu863 => (22, 100),
                    Region::Us902 => (-4, 1000),
                    _ => (22, 1000),
                };
                assert_eq!((air.dbm, air.share), (most, share), "{}", p.name);
                assert!(plan.timing().full_us > plan.timing().empty_us);
            }
        }
        assert_eq!((preset(3, 0), preset(-1, 0), preset(0, 4)), (None, None, None));
    }
}

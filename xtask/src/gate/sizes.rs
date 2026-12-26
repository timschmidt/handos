//! Does the firmware still fit into its slot, and the Rune image into its partition?
use anyhow::{Context, ensure};
use std::path::Path;

/// From this share of its place on, a warning.
const TIGHT: f64 = 95.0;
/// `crates/hand-update` keeps two sectors at the end of the Rune partition for itself.
const RUNE_KEPT: u64 = 2 * 4096;

/// The bytes that an image may have at most.
pub struct Room {
    pub slot: u64,
    pub rune: u64,
}

impl Room {
    pub fn read(table: &Path) -> anyhow::Result<Self> {
        Self::parse(&std::fs::read_to_string(table).with_context(|| table.display().to_string())?)
    }

    fn parse(table: &str) -> anyhow::Result<Self> {
        let (mut slot, mut rune) = (None::<u64>, None);
        for l in table.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let f: Vec<&str> = l.split(',').map(str::trim).collect();
            ensure!(f.len() >= 5, "not a line of a partition table: {l}");
            let size = bytes(f[4]).with_context(|| format!("no size: {l}"))?;
            // An update goes into either slot, so the smaller one counts.
            if f[1] == "app" {
                slot = Some(slot.map_or(size, |s| s.min(size)));
            }
            if f[0] == "rune" {
                rune = size.checked_sub(RUNE_KEPT);
            }
        }
        Ok(Self { slot: slot.context("no slot for the firmware")?, rune: rune.context("no partition for Rune")? })
    }
}

/// A size the way the table may have it: 0x400000, 4194304, 4096K or 4M.
fn bytes(s: &str) -> Option<u64> {
    if let Some(hex) = s.strip_prefix("0x") {
        return u64::from_str_radix(hex, 16).ok();
    }
    let (digits, unit) = match s.char_indices().last()? {
        (i, 'K' | 'k') => (&s[..i], 1 << 10),
        (i, 'M' | 'm') => (&s[..i], 1 << 20),
        _ => (s, 1),
    };
    digits.parse::<u64>().ok()?.checked_mul(unit)
}

/// One line about an image, and whether it fits.
pub fn line(name: &str, size: u64, room: u64) -> (String, bool) {
    let share = size as f64 * 100.0 / room as f64;
    let more = match size {
        _ if size > room => ", TOO LARGE",
        _ if share > TIGHT => ", WARNING: almost full",
        _ => "",
    };
    (format!("{name} {size} of {room} bytes ({share:.1} %{more})"), size <= room)
}

#[test]
fn places_and_shares() {
    let table = "# name, type, subtype, offset, size\notadata, data, ota, 0x9000, 0x2000\n\
        ota_0, app, ota_0, 0x10000, 0x400000\nota_1, app, ota_1, 0x410000, 4M\nrune, 0x40, 0x01, 0x810000, 3072K\n";
    let r = Room::parse(table).unwrap();
    assert_eq!((r.slot, r.rune), (4_194_304, 3_137_536));
    assert!(Room::parse("ota_0, app, ota_0, 0x10000, much\n").is_err() && Room::parse("").is_err());
    assert_eq!(line("plain", 3_712_768, r.slot), ("plain 3712768 of 4194304 bytes (88.5 %)".into(), true));
    assert!(line("x", 96, 100).0.contains("WARNING") && line("x", 100, 100).1);
    assert!(!line("x", 95, 100).0.contains("WARNING") && !line("x", 101, 100).1);
}

//! Does the firmware still fit into its slot, and the Rune image into its partition?
use anyhow::{Context, ensure};
use std::path::Path;

/// From this share of its place on, a warning.
const TIGHT: f64 = 95.0;
/// What a release leaves free in its slot. The slots cannot grow after the first release, and what comes later has to
/// fit, too. Less needs a decision, and a line in docs/STATUS.md that says what took it.
const KEPT: u64 = 200 * 1024;
/// The same for what is not built as a release: the console and what it asks for take some 70 KB more.
const KEPT_WITH_CONSOLE: u64 = 130 * 1024;
/// The same for a build with Bluetooth that is none for a release: the 200 count for that. This one is replaced by
/// the next trial, so it only has to fit, and to show early when it will not.
const KEPT_ON_THE_BENCH: u64 = 32 * 1024;
/// `crates/hand-update` keeps four sectors at the end of the Rune partition for itself.
const RUNE_KEPT: u64 = 4 * 4096;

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

/// What this image has to leave free, if it is one for a device.
pub fn kept(name: &str) -> Option<u64> {
    match name {
        "release" => Some(KEPT),
        "plain" | "cellular" => Some(KEPT_WITH_CONSOLE),
        "bluetooth" => Some(KEPT_ON_THE_BENCH),
        _ => None,
    }
}

/// Why an image for a device is too large, though it may fit.
pub fn too_large(size: u64, slot: u64, kept: u64) -> Option<String> {
    let free = slot.saturating_sub(size);
    (free < kept).then(|| format!("leaves {} KB free, not {} (see docs/WORKING.md)", free / 1024, kept / 1024))
}

/// The same for one that goes out.
pub fn of_a_release(size: u64, slot: u64) -> Option<String> {
    too_large(size, slot, KEPT)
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

/// The firmware's crates have their sums checked, or a reason beside them in fw/Cargo.toml why not. Those of others
/// are built the way their authors release them.
#[test]
fn each_own_crate_says_if_its_sums_are_checked() {
    let fw = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fw");
    let read = |name: &str| std::fs::read_to_string(fw.join(name)).unwrap();
    let (profile, lock) = (read("Cargo.toml"), read("Cargo.lock"));
    let own = lock.split("[[package]]").skip(1).filter(|p| !p.contains("\nsource = "));
    let names: Vec<_> = own.map(|p| p.split('"').nth(1).unwrap()).filter(|n| *n != "handos-fw").collect();
    assert!(names.contains(&"hand-fs") && names.contains(&"uc8253"), "{names:?}");
    for name in names {
        let of = profile.split(&format!("\n[profile.release.package.{name}]\n")).nth(1).map(|p| p.split("\n[").next());
        let said =
            of.flatten().is_some_and(|p| p.contains("\noverflow-checks = ") || p.starts_with("overflow-checks = "));
        assert!(said, "fw/Cargo.toml: no overflow-checks for {name}, so they are off");
    }
}

/// Nobody asks for the code that sends by LoRa but the trial at the bench, and that does not come by itself. `tools/check_radio.py` looks at the
/// finished firmware as well.
#[test]
fn no_crate_asks_for_the_code_that_sends() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let crates = std::fs::read_dir(root.join("crates")).unwrap().map(|e| e.unwrap().path());
    let (mut own, mut read) = (0, 0);
    for folder in crates.chain(["fw", "fw-rune", "xtask", "."].map(|f| root.join(f))) {
        let Ok(text) = std::fs::read_to_string(folder.join("Cargo.toml")) else { continue };
        read += 1;
        let lines = || text.lines().map(|l| l.split('#').next().unwrap_or("").trim());
        if folder.ends_with("hand-radio") {
            own += 1;
            assert!(lines().any(|l| l == "transmit = []") && !lines().any(|l| l.starts_with("default")));
        } else {
            const TRIAL: &str = r#"lora-trial = ["hand-radio/transmit"]"#;
            let is_fw = folder.ends_with("fw");
            assert!(!lines().any(|l| l.contains("transmit") && !(is_fw && l == TRIAL)), "{}", folder.display());
            // Nor does another feature bring the trial.
            assert!(!lines().any(|l| l.contains("lora-trial") && l != TRIAL), "{}", folder.display());
        }
    }
    assert!(own == 1 && read > 20);
}

#[test]
fn an_image_leaves_room() {
    let slot = 4_980_736;
    assert!(too_large(slot - KEPT, slot, KEPT).is_none());
    assert!(too_large(slot - 40_000, slot, KEPT).unwrap().contains("39 KB"));
    assert!(too_large(slot + 1, slot, KEPT).unwrap().contains(" 0 KB"));
}

#[test]
fn places_and_shares() {
    let table = "# name, type, subtype, offset, size\notadata, data, ota, 0x9000, 0x2000\n\
        ota_0, app, ota_0, 0x10000, 0x400000\nota_1, app, ota_1, 0x410000, 4M\nrune, 0x40, 0x01, 0x810000, 3072K\n";
    let r = Room::parse(table).unwrap();
    assert_eq!((r.slot, r.rune), (4_194_304, 3_129_344));
    assert!(Room::parse("ota_0, app, ota_0, 0x10000, much\n").is_err() && Room::parse("").is_err());
    assert_eq!(line("plain", 3_712_768, r.slot), ("plain 3712768 of 4194304 bytes (88.5 %)".into(), true));
    assert!(line("x", 96, 100).0.contains("WARNING") && line("x", 100, 100).1);
    assert!(!line("x", 95, 100).0.contains("WARNING") && !line("x", 101, 100).1);
}

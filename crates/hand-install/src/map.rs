//! Where everything lies in the 16 MB. `fw/partitions.csv` is the original; a test compares.
use crate::chip::md5;

pub const SECTOR: u32 = 0x1000;
pub const BLOCK: u32 = 0x1_0000;
pub const FLASH: u32 = 16 << 20;

/// A part of the flash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub at: u32,
    pub len: u32,
}

const fn area(at: u32, len: u32) -> Area {
    Area { at, len }
}

pub const TABLE: Area = area(0x8000, 0x1000);
pub const LOADER: Area = area(0, TABLE.at);
pub const OTADATA: Area = area(0x9000, 0x2000);
pub const LOCK: Area = area(0xB000, 0x4000);
pub const SLOTS: [Area; 2] = [area(0x1_0000, 0x4C_0000), area(0x4D_0000, 0x4C_0000)];
pub const RUNE: Area = area(0x99_0000, 0x30_0000);
/// Records, messages, settings and log, which lie side by side.
pub const STORES: Area = area(0xC9_0000, 0x37_0000);

/// The boot loader of a first installation, `site/install/loader.bin`: length and SHA-256. The signature of a release
/// does not cover it, so this module names the only one that it writes. docs/VENDORED.md says where it is from.
pub const LOADER_LEN: usize = 21_056;
pub const LOADER_SHA256: [u8; 32] = [
    0x68, 0x42, 0x66, 0xaf, 0x0f, 0x89, 0x91, 0xb9, 0x25, 0x20, 0x6f, 0x7a, 0x28, 0x41, 0x05, 0xde, 0x8d, 0x04, 0x18,
    0x71, 0x29, 0x56, 0x67, 0xcf, 0xb7, 0xbc, 0x0e, 0x22, 0x56, 0xf0, 0x26, 0x23,
];

const OURS: u8 = 0x40;
/// Name, type, subtype, place: as `espflash partition-table --to-binary` takes them from the file.
pub const PARTITIONS: [(&str, u8, u8, u32, u32); 9] = [
    ("otadata", 1, 0, OTADATA.at, OTADATA.len),
    ("lock", OURS, 0, LOCK.at, LOCK.len),
    ("ota_0", 0, 0x10, SLOTS[0].at, SLOTS[0].len),
    ("ota_1", 0, 0x11, SLOTS[1].at, SLOTS[1].len),
    ("rune", OURS, 1, RUNE.at, RUNE.len),
    ("records", OURS, 2, 0xC9_0000, 0x24_0000),
    ("messages", OURS, 3, 0xED_0000, 0x10_0000),
    ("settings", OURS, 4, 0xFD_0000, 0x2_0000),
    ("log", OURS, 5, 0xFF_0000, 0x1_0000),
];

/// The bytes of a table that count.
pub const TABLE_LEN: usize = 0xC00;
const ENTRY: usize = 32;

/// The table as it lies in the flash of a HandOS device.
#[must_use]
pub fn table() -> Vec<u8> {
    let mut t = Vec::with_capacity(TABLE_LEN);
    for (name, kind, sub, at, len) in PARTITIONS {
        t.extend([0xAA, 0x50, kind, sub]);
        t.extend(at.to_le_bytes());
        t.extend(len.to_le_bytes());
        t.extend(name.as_bytes());
        t.resize(t.len().next_multiple_of(ENTRY), 0);
    }
    let sum = md5(&t);
    t.extend([0xEB; 2]);
    t.extend([0xFF; 14]);
    t.extend(sum);
    t.resize(TABLE_LEN, 0xFF);
    t
}

/// The places for firmware in any table. Empty if it is none: no entry, or its own MD5 is wrong.
#[must_use]
pub fn apps(table: &[u8]) -> Vec<Area> {
    let mut found = Vec::new();
    for (i, e) in table.as_chunks::<ENTRY>().0.iter().enumerate() {
        let word = |at: usize| u32::from_le_bytes([e[at], e[at + 1], e[at + 2], e[at + 3]]);
        match e[..4] {
            [0xAA, 0x50, 0, _] => found.push(area(word(4), word(8))),
            [0xAA, 0x50, _, _] => {}
            [0xEB, 0xEB, _, _] if e[16..] == md5(&table[..i * ENTRY]) => break,
            [0xEB, 0xEB, _, _] => return Vec::new(),
            _ => break,
        }
    }
    found.retain(|a| a.at >= SECTOR && u64::from(a.at) + u64::from(a.len) <= u64::from(FLASH) && a.len >= SECTOR);
    found
}

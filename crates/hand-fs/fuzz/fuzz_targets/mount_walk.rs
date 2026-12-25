//! Mount, list and (some inputs) write on damaged FAT12, FAT16, FAT32 and exFAT images. The input selects a base image
//! and changes bytes in its first 16 MiB (see `hand_fs::host::fuzz_one`).
#![no_main]

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;

static BASES: LazyLock<Vec<Vec<u8>>> = LazyLock::new(hand_fs::host::fuzz_bases);

fuzz_target!(|data: &[u8]| {
    let refs: Vec<&[u8]> = BASES.iter().map(Vec::as_slice).collect();
    hand_fs::host::fuzz_one(&refs, data);
});

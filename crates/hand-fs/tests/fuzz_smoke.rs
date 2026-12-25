//! Stable-toolchain smoke run of the fuzz harness (`fuzz/`): mutated images
//! must never panic or hang. Also replays the
//! regression inputs in `fuzz/regress/`, the committed corpus of the
//! `mount_walk` target (`tests/corpus/mount_walk/`) and its regression
//! inputs (`tests/regress/mount_walk/`); with `HANDOS_WRITE_SEEDS=1` it
//! rewrites the target's seed inputs.

mod common;
use hand_testkit::replay;

use common::*;
use hand_fs::host::{RamDisk, block_on, fuzz_bases, fuzz_one};
use hand_fs::{CacheSlot, MountOptions, Volume};

#[test]
fn fuzz_smoke() {
    let bases = fuzz_bases();
    if TOOLS {
        let dir = scratch("fuzz-bases");
        for (i, b) in bases.iter().enumerate() {
            let img = dir.join(format!("{i}.img"));
            RamDisk::from_bytes(b.clone()).save(&img).unwrap();
            assert_fsck(&img, i == 3);
        }
    }
    let refs: Vec<&[u8]> = bases.iter().map(Vec::as_slice).collect();
    // Unmutated bases walk cleanly.
    for b in &refs {
        let mut d = hand_fs::host::OverlayDisk::new(b);
        let mut c = vec![CacheSlot::EMPTY; 3];
        let mut v = block_on(Volume::mount(&mut d, &mut c, MountOptions::default())).unwrap();
        let (_, files, _) = hand_fs::host::exercise(&mut v, 100_000).unwrap();
        assert!(files >= 14);
    }
    // Regression inputs.
    let regress = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fuzz").join("regress");
    if let Ok(rd) = std::fs::read_dir(&regress) {
        for e in rd.flatten() {
            let data = std::fs::read(e.path()).unwrap();
            fuzz_one(&refs, &data);
        }
    }
    // The cargo-fuzz target's corpus and regression inputs. The
    // seeds: each base as it is, with writes, and every 23rd directed case.
    replay::replay("mount_walk", |d| fuzz_one(&refs, d));
    let mut seeds: Vec<(String, Vec<u8>)> = Vec::new();
    for b in 0..4u8 {
        seeds.push((format!("base-{b}"), vec![b]));
        seeds.push((format!("base-{b}-writes"), vec![b | 0x80]));
    }
    let mut case = 0usize;
    // Directed: hostile cluster numbers and sizes in real directory entries.
    let edge32: [u32; 7] = [0, 1, 2, 3, 0x0FFF_FFF7, 0x0FFF_FFFF, 0xFFFF_FFFF];
    let mut directed = [0usize; 4];
    for (bi, b) in refs.iter().enumerate() {
        let window = b.len().min(1 << 24);
        for off in (0..window).step_by(32) {
            let e = &b[off..off + 32];
            let fat_entry = bi < 3
                && e[0] > b' '
                && e[0] != 0xE5
                && e[11] & 0x0F != 0x0F
                && e[11] & 0xC8 == 0
                && e[..11].iter().all(|&c| c >= b' ');
            let ex_stream = bi == 3 && e[0] == 0xC0;
            if !fat_entry && !ex_stream {
                continue;
            }
            directed[bi] += 1;
            for &v in &edge32 {
                for field in 0..2 {
                    let mut data = vec![bi as u8 | 0x80];
                    let mut patch = |o: usize, x: u8| {
                        let p = (off + o) as u32;
                        data.extend_from_slice(&[p as u8, (p >> 8) as u8, (p >> 16) as u8, x]);
                    };
                    let bytes = v.to_le_bytes();
                    if ex_stream {
                        let base = if field == 0 { 20 } else { 24 };
                        for (k, &x) in bytes.iter().enumerate() {
                            patch(base + k, x);
                        }
                    } else if field == 0 {
                        patch(26, bytes[0]);
                        patch(27, bytes[1]);
                        patch(20, bytes[2]);
                        patch(21, bytes[3]);
                    } else {
                        for (k, &x) in bytes.iter().enumerate() {
                            patch(28 + k, x);
                        }
                    }
                    fuzz_one(&refs, &data);
                    if case.is_multiple_of(23) {
                        seeds.push((format!("directed-{bi}-{case}"), data.clone()));
                    }
                    case += 1;
                }
            }
        }
    }
    replay::write_seeds("mount_walk", &seeds);
    assert!(directed.iter().all(|&n| n >= 3), "directed cases per image: {directed:?}");
    // Random mutations, biased to the first sectors and directory areas.
    let mut rng = Rng(0x5EED);
    let iters: usize = std::env::var("HANDOS_FS_FUZZ_ITERS").ok().and_then(|s| s.parse().ok()).unwrap_or(3000);
    for _ in 0..iters {
        let mut data = vec![rng.next() as u8];
        let patches = 1 + rng.below(24) as usize;
        for _ in 0..patches {
            let off = match rng.below(3) {
                0 => rng.below(1024),
                1 => rng.below(64 * 1024),
                _ => rng.below(1 << 24),
            } as u32;
            let val = match rng.below(4) {
                0 => 0,
                1 => 0xFF,
                _ => rng.next() as u8,
            };
            data.extend_from_slice(&[off as u8, (off >> 8) as u8, (off >> 16) as u8, val]);
        }
        fuzz_one(&refs, &data);
    }
}

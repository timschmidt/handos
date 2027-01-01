//! Long files and folders are removed in steps, so that nobody waits for the whole of it.

mod common;

use common::*;
use hand_fs::host::{RamDisk, SparseDisk, blank, block_on, plays_again};
use hand_fs::{CacheSlot, DirEntry, Error, FsKind, MountOptions, OpenMode, Removal, Volume};

/// Sectors that one step may read and write. A card takes 1 to 3 ms to write one.
const STEP: (u64, u64) = (40, 24);

/// 4 GB, or nearly, without its contents.
async fn long_file(vol: &mut Volume<'_, SparseDisk>, path: &str, clusters: u32) {
    let size = vol.cluster_size();
    let mut f = vol.open(path, OpenMode::CreateNew).await.unwrap();
    for k in 0..clusters {
        vol.write(&mut f, &vec![0; size as usize]).await.unwrap();
        if k == 9 {
            // So that it is not in one piece.
            let mut g = vol.open(&format!("{path}.x"), OpenMode::CreateNew).await.unwrap();
            vol.write(&mut g, &[1; 9]).await.unwrap();
            vol.close(g).await.unwrap();
        }
    }
    vol.close(f).await.unwrap();
}

/// On the card of 2026-12 such a file took all sectors of its chain in one go, each written twice.
#[test]
fn regress_a_long_file_went_in_one_go() {
    for kind in [FsKind::Fat32, FsKind::ExFat] {
        let mut slots = vec![CacheSlot::EMPTY; 8];
        let disk = blank(kind, 1, 200 << 11);
        let mut vol = block_on(Volume::mount(disk, &mut slots, MountOptions::default())).unwrap();
        block_on(async {
            vol.create_dir("/tree").await.unwrap();
            let free = vol.free_clusters().await.unwrap();
            long_file(&mut vol, "/tree/a", 60_000).await;
            long_file(&mut vol, "/b", 60_000).await;
            long_file(&mut vol, "/c", 60_000).await;
            vol.flush().await.unwrap();
            let cost = |vol: &mut Volume<'_, SparseDisk>| (vol.device().reads, vol.device().writes);
            let check = |from: (u64, u64), to: (u64, u64), what: &str| {
                let cost = (to.0 - from.0, to.1 - from.1);
                assert!(cost.0 <= STEP.0 && cost.1 <= STEP.1, "{kind:?} {what}: {cost:?}");
            };

            let (mut r, mut buf, mut e, mut n) = (Removal::START, [0; 64], DirEntry::new(), 0);
            loop {
                let from = cost(&mut vol);
                let done = vol.remove_tree_step(&mut r, "/tree", &mut buf, &mut e).await;
                check(from, cost(&mut vol), "tree");
                n += 1;
                if done != Err(Error::Again) {
                    break assert_eq!(done, Ok(2));
                }
            }
            assert!(n > 100, "{n}");
            // Removing and making it shorter leave it for later.
            let mut f = vol.open("/c", OpenMode::ReadWrite).await.unwrap();
            let from = cost(&mut vol);
            vol.set_len(&mut f, 0).await.unwrap();
            check(from, cost(&mut vol), "set_len");
            while vol.tidy_step().await.is_err() {}
            let from = cost(&mut vol);
            vol.remove("/b").await.unwrap();
            check(from, cost(&mut vol), "remove");
            assert!(vol.stat("/b", &mut e).await.is_err());
            loop {
                let from = cost(&mut vol);
                let done = vol.tidy_step().await;
                check(from, cost(&mut vol), "tidy");
                if done != Err(Error::Again) {
                    break done.unwrap();
                }
            }
            vol.close(f).await.unwrap();
            for p in ["/b.x", "/c.x", "/c"] {
                vol.remove(p).await.unwrap();
            }
            vol.create_dir("/tree").await.unwrap();
            // The root has one more now.
            assert!(free - vol.free_clusters().await.unwrap() <= 1);
            vol.flush().await.unwrap();
        });
        if TOOLS {
            let dir = scratch("remove-step");
            let img = dir.join("a.img");
            vol.into_device().save(&img).unwrap();
            assert_fsck(&img, kind == FsKind::ExFat);
        }
    }
}

/// In steps, with others at work in between, it is the same as in one go.
#[test]
fn a_tree_in_steps() {
    for fmt in matrix() {
        let dir = scratch(&format!("tree-steps-{}", fmt.label()));
        let img = dir.join("a.img");
        make_image(&img, fmt);
        let mut c = cache();
        let mut vol = block_on(Volume::mount(RamDisk::load(&img).unwrap(), &mut c, MountOptions::default())).unwrap();
        block_on(async {
            let mut e = DirEntry::new();
            let put = async |vol: &mut Volume<'_, RamDisk>, p: &str| {
                let mut f = vol.open(p, OpenMode::Create).await.unwrap();
                vol.write(&mut f, &[5; 1500]).await.unwrap();
                vol.close(f).await.unwrap();
            };
            put(&mut vol, "/stays").await;
            let free = vol.free_clusters().await.unwrap();
            vol.create_dir("/t").await.unwrap();
            vol.create_dir("/t/an inner folder").await.unwrap();
            for i in 0..12 {
                put(&mut vol, &format!("/t/{i}, a longer name")).await;
                put(&mut vol, &format!("/t/an inner folder/{i}")).await;
            }
            let (mut r, mut buf, mut n) = (Removal::START, [0; 64], 0);
            let done = loop {
                match vol.remove_tree_step(&mut r, "/t", &mut buf, &mut e).await {
                    Err(Error::Again) => n += 1,
                    done => break done,
                }
                assert!(n < 500);
                // Somebody puts a file into it, and removes others.
                match n {
                    8 => put(&mut vol, "/t/late").await,
                    9 => put(&mut vol, "/passes").await,
                    10 => vol.remove("/passes").await.unwrap(),
                    _ => {}
                }
            };
            assert_eq!(done, Ok(25), "{}", fmt.label());
            assert!(n > 25);
            // What is not there is removed.
            loop {
                match vol.remove_tree_step(&mut r, "/t", &mut buf, &mut e).await {
                    Err(Error::Again) => assert!(plays_again()),
                    done => break assert_eq!(done, Ok(0)),
                }
            }
            assert_eq!(vol.free_clusters().await.unwrap(), free);
            assert_eq!(vol.remove_tree("/", &mut buf, &mut e).await, Err(Error::InvalidName));
            assert!(vol.exists("/stays").await.unwrap());
            vol.flush().await.unwrap();
        });
        vol.into_device().save(&img).unwrap();
        assert_fsck(&img, fmt.is_exfat());
    }
}

/// Another folder is in its place by the next step: nothing in that one is touched.
#[test]
fn a_folder_that_was_exchanged_meanwhile() {
    if plays_again() {
        // It is not known then how far the two steps got.
        return;
    }
    for kind in [FsKind::Fat16, FsKind::ExFat] {
        let mut slots = vec![CacheSlot::EMPTY; 8];
        let mut vol = block_on(Volume::mount(blank(kind, 8, 32 << 11), &mut slots, MountOptions::default())).unwrap();
        block_on(async {
            let mut e = DirEntry::new();
            for p in ["/t", "/other"] {
                vol.create_dir(p).await.unwrap();
                for i in 0..3 {
                    let f = vol.open(&format!("{p}/{i}"), OpenMode::CreateNew).await.unwrap();
                    vol.close(f).await.unwrap();
                }
            }
            let (mut r, mut buf) = (Removal::START, [0; 64]);
            for _ in 0..2 {
                assert_eq!(vol.remove_tree_step(&mut r, "/t", &mut buf, &mut e).await, Err(Error::Again));
            }
            let (mut aside, mut b) = (Removal::START, [0; 64]);
            while vol.remove_tree_step(&mut aside, "/t", &mut b, &mut e).await.is_err() {}
            vol.rename("/other", "/t").await.unwrap();
            assert_eq!(vol.remove_tree_step(&mut r, "/t", &mut buf, &mut e).await, Err(Error::Corrupt));
            for i in 0..3 {
                assert!(vol.exists(&format!("/t/{i}")).await.unwrap());
            }
        });
    }
}

/// A chain in a circle, on a damaged card: its clusters stay taken. Freed in steps, one of them could be another
/// file's by the time the circle comes round.
#[test]
fn a_long_circle() {
    let mut slots = vec![CacheSlot::EMPTY; 8];
    let mut vol =
        block_on(Volume::mount(blank(FsKind::Fat32, 1, 40 << 11), &mut slots, MountOptions::default())).unwrap();
    let first = block_on(async {
        long_file(&mut vol, "/a", 3000).await;
        vol.flush().await.unwrap();
        vol.open("/a", OpenMode::Read).await.unwrap().first_cluster()
    });
    let mut disk = vol.into_device();
    let boot = disk.sector(0);
    let fat = u32::from(u16::from_le_bytes([boot[14], boot[15]]));
    // The 2900th cluster or so leads back to the 1000th.
    let (from, to) = (first + 2900, first + 1000);
    let mut s = disk.sector(fat + from / 128);
    s[(from % 128) as usize * 4..][..4].copy_from_slice(&to.to_le_bytes());
    disk.set_sector(fat + from / 128, &s);
    let mut slots = vec![CacheSlot::EMPTY; 8];
    let mut vol = block_on(Volume::mount(disk, &mut slots, MountOptions::default())).unwrap();
    block_on(async {
        let free = vol.free_clusters().await.unwrap();
        vol.remove("/a").await.unwrap();
        let mut n = 0;
        while vol.tidy_step().await.is_err() {
            n += 1;
            assert!(n < 1000);
        }
        assert_eq!(vol.free_clusters().await.unwrap(), free);
        vol.flush().await.unwrap();
    });
}

/// On exFAT the size says which clusters are a file's. Behind them a link can lead into another file, on a card that was
/// used further after a power cut: that one keeps its clusters, also when the first one is so long that it goes in steps.
#[test]
fn what_follows_a_file_by_its_links_is_not_freed() {
    for clusters in [20, 3000] {
        let mut slots = vec![CacheSlot::EMPTY; 8];
        let disk = blank(FsKind::ExFat, 1, 40 << 11);
        let mut vol = block_on(Volume::mount(disk, &mut slots, MountOptions::default())).unwrap();
        let (from, to) = block_on(async {
            long_file(&mut vol, "/a", clusters).await;
            long_file(&mut vol, "/b", 12).await;
            vol.flush().await.unwrap();
            let ends = [vol.open("/a", OpenMode::Read).await.unwrap(), vol.open("/b", OpenMode::Read).await.unwrap()];
            // One cluster of another file lies between the first ten and the rest.
            (ends[0].first_cluster() + clusters, ends[1].first_cluster())
        });
        let mut disk = vol.into_device();
        let boot = disk.sector(0);
        let fat = u32::from_le_bytes(boot[80..84].try_into().unwrap());
        let mut s = disk.sector(fat + from / 128);
        let link = &mut s[(from % 128) as usize * 4..][..4];
        assert_eq!(link, [0xFF; 4], "the last cluster");
        link.copy_from_slice(&to.to_le_bytes());
        disk.set_sector(fat + from / 128, &s);
        let mut slots = vec![CacheSlot::EMPTY; 8];
        let mut vol = block_on(Volume::mount(disk, &mut slots, MountOptions::default())).unwrap();
        block_on(async {
            let free = vol.free_clusters().await.unwrap();
            vol.remove("/a").await.unwrap();
            while vol.tidy_step().await.is_err() {}
            assert_eq!(vol.free_clusters().await.unwrap(), free + clusters);
        });
    }
}

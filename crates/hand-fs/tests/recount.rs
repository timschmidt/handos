//! The free clusters of FAT32 after a power cut. FSINFO is written by a flush, so the number on the card can be from
//! before what was written last. The mount sees the missing clean mark and does not believe it.

mod common;

use common::*;
use hand_fs::host::{RamDisk, block_on, plays_again};
use hand_fs::{CacheSlot, DirEntry, Error, MountOptions, OpenMode, Removal, Volume};

type RamVol<'c> = Volume<'c, RamDisk>;

const FMT: Fmt = Fmt::Fat(32, 1, 40);
const UNKNOWN: u32 = u32::MAX;

fn on<T>(disk: RamDisk, slots: usize, f: impl AsyncFnOnce(&mut RamVol<'_>) -> T) -> (RamDisk, T) {
    let mut c = vec![CacheSlot::EMPTY; slots];
    block_on(async {
        let mut vol = Volume::mount(disk, &mut c, MountOptions::default()).await.expect("mount");
        let t = f(&mut vol).await;
        (vol.into_device(), t)
    })
}

/// The free clusters by the FAT on the card, its count, and its clean mark.
fn on_card(disk: &RamDisk, clusters: u32) -> (u32, u32, bool) {
    let d = &disk.data;
    let le = |o: usize| u32::from_le_bytes(d[o..o + 4].try_into().unwrap());
    let fat = usize::from(u16::from_le_bytes([d[14], d[15]])) * 512;
    let free = (2..clusters + 2).filter(|c| le(fat + *c as usize * 4) & 0x0FFF_FFFF == 0).count();
    (free as u32, le(512 + 488), d[fat + 7] & 8 != 0)
}

async fn put(vol: &mut RamVol<'_>, path: &str, n: usize) {
    let mut f = vol.open(path, OpenMode::Truncate).await.unwrap();
    vol.write(&mut f, &vec![3; n]).await.unwrap();
    vol.close(f).await.unwrap();
}

/// A card on which the power went while `rec.wav` was written, which is long and in two pieces.
fn cut() -> (RamDisk, u32) {
    let dir = scratch("recount");
    let img = dir.join("fs.img");
    make_image(&img, FMT);
    let (disk, clusters) = on(RamDisk::load(&img).unwrap(), 8, async |vol| {
        for i in 0..40 {
            put(vol, &format!("/f{i}"), 20_000).await;
        }
        vol.flush().await.unwrap();
        let mut f = vol.open("/rec.wav", OpenMode::CreateNew).await.unwrap();
        let mut g = vol.open("/beside", OpenMode::CreateNew).await.unwrap();
        for _ in 0..2 {
            vol.write(&mut f, &[2; 900_000]).await.unwrap();
            vol.write_entry(&mut f).await.unwrap();
            vol.write(&mut g, &[2; 900]).await.unwrap();
            vol.write_entry(&mut g).await.unwrap();
        }
        vol.cluster_count()
    });
    let (free, said, clean) = on_card(&disk, clusters);
    assert!(said > free && !clean, "{said} {free} {clean}");
    (disk, clusters)
}

async fn step(vol: &mut RamVol<'_>) -> bool {
    match vol.free_bytes_step().await {
        Err(Error::Again) => false,
        r => r.is_ok(),
    }
}

#[test]
fn regress_free_space_too_high_after_a_cut() {
    let (disk, clusters) = cut();
    let free = on_card(&disk, clusters).0;
    // Nobody has asked: the flush says that it is not known, instead of a number that is wrong.
    let (unasked, ()) = on(disk.clone(), 8, async |vol| vol.flush().await.unwrap());
    assert_eq!(on_card(&unasked, clusters).1, UNKNOWN);
    for disk in [disk, unasked] {
        let (disk, writes) = on(disk, 8, async |vol| {
            let before = vol.device().writes;
            assert!(!step(vol).await, "nobody waits for the whole of it");
            assert_eq!(vol.free_clusters().await.unwrap(), free);
            let writes = vol.device().writes - before;
            vol.flush().await.unwrap();
            writes
        });
        assert_eq!((on_card(&disk, clusters).1, writes), (free, 0));
    }
}

/// Files come, grow and go between the steps, below and above where the count is, and one that is long is freed in
/// steps of its own.
#[test]
fn what_is_written_between_the_steps_is_counted() {
    let (disk, clusters) = cut();
    for lead in 0..4 {
        let (disk, n) = on(disk.clone(), 5, async |vol| {
            for _ in 0..lead {
                step(vol).await;
            }
            let (mut r, mut buf, mut e, mut k) = (Removal::START, [0; 32], DirEntry::new(), 0);
            while let Err(x) = vol.remove_tree_step(&mut r, "/rec.wav", &mut buf, &mut e).await {
                assert_eq!(x, Error::Again);
                k += 1;
                put(vol, &format!("/n{k}"), 5_000 + k * 100).await;
                let gone = vol.remove(&format!("/f{k}")).await;
                // With steps that do nothing there are more of them than files.
                assert!(gone.is_ok() || plays_again(), "{k}: {gone:?}");
            }
            assert!(k > 3, "{k}");
            let n = vol.free_clusters().await.unwrap();
            vol.flush().await.unwrap();
            n
        });
        assert_eq!(on_card(&disk, clusters), (n, n, true), "{lead} steps before");
    }
}

/// The card is full before the count is through: that is a count too.
#[test]
fn a_full_card_ends_the_count() {
    let (disk, clusters) = cut();
    let (disk, ()) = on(disk, 8, async |vol| {
        step(vol).await;
        // What is still to be freed is room as well.
        let room = on_card(vol.device(), clusters).0 as usize * 512 + 1_800_000;
        vol.remove("/rec.wav").await.unwrap();
        let mut f = vol.open("/all", OpenMode::CreateNew).await.unwrap();
        vol.write(&mut f, &vec![1; room - 20_000]).await.unwrap();
        assert!(vol.write(&mut f, &vec![1; 100_000]).await.is_err());
        assert_eq!(vol.free_clusters().await.unwrap(), 0);
        vol.close(f).await.unwrap();
        vol.flush().await.unwrap();
    });
    assert_eq!(on_card(&disk, clusters), (0, 0, true));
}

/// A chain that runs into a free cluster, on a damaged card: that one was counted once more.
#[test]
fn regress_a_broken_chain_counted_a_free_cluster_twice() {
    let (disk, clusters) = cut();
    for (path, at) in [("/f3", 3), ("/rec.wav", 1500)] {
        let (mut disk, first) =
            on(disk.clone(), 8, async |vol| vol.open(path, OpenMode::Read).await.unwrap().first_cluster());
        let fat = usize::from(u16::from_le_bytes([disk.data[14], disk.data[15]])) * 512;
        let mut c = first as usize;
        for _ in 0..at {
            c = u32::from_le_bytes(disk.data[fat + c * 4..][..4].try_into().unwrap()) as usize;
        }
        disk.data[fat + c * 4..][..4].fill(0);
        let (disk, n) = on(disk, 8, async |vol| {
            vol.free_clusters().await.unwrap();
            vol.remove(path).await.ok();
            let n = vol.free_clusters().await.unwrap();
            vol.flush().await.unwrap();
            n
        });
        assert_eq!(on_card(&disk, clusters).0, n, "{path}");
    }
}

/// A clean card is believed.
#[test]
fn a_clean_card_is_not_counted() {
    if plays_again() {
        return;
    }
    let (disk, _) = cut();
    let (disk, ()) = on(disk, 8, async |vol| {
        vol.free_clusters().await.unwrap();
        put(vol, "/x", 10).await;
        vol.flush().await.unwrap();
    });
    on(disk, 8, async |vol| {
        let before = vol.device().reads;
        assert!(step(vol).await && vol.device().reads == before);
    });
}

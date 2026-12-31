//! What everyday work costs on a sound card, in sectors read.

use hand_fs::host::{SparseDisk, blank, block_on};
use hand_fs::{CacheSlot, DirEntry, FsKind, MountOptions, OpenMode, Volume};

const MB: usize = 1 << 20;

/// One file in one piece and one in pieces of a cluster, of 10 MB each, and a folder of 1000 files.
fn card(kind: FsKind, cluster: u32) -> SparseDisk {
    let mut disk = blank(kind, cluster, 40 << 11 << if cluster > 8 { 6 } else { 5 });
    let mut slots = vec![CacheSlot::EMPTY; 16];
    let mut vol = block_on(Volume::mount(&mut disk, &mut slots, MountOptions::default())).unwrap();
    block_on(async {
        let piece = vec![7; cluster as usize * 512];
        let mut whole = vol.open("/whole", OpenMode::CreateNew).await.unwrap();
        for _ in 0..10 * MB / piece.len() {
            vol.write(&mut whole, &piece).await.unwrap();
        }
        vol.close(whole).await.unwrap();
        let mut a = vol.open("/pieces", OpenMode::CreateNew).await.unwrap();
        let mut b = vol.open("/other", OpenMode::CreateNew).await.unwrap();
        for _ in 0..10 * MB / piece.len() {
            vol.write(&mut a, &piece).await.unwrap();
            vol.write(&mut b, &piece).await.unwrap();
        }
        vol.close(a).await.unwrap();
        vol.close(b).await.unwrap();
        vol.create_dir("/many").await.unwrap();
        for i in 0..1000 {
            let f = vol.open(&format!("/many/A song with a name {i:04}.mp3"), OpenMode::CreateNew).await.unwrap();
            vol.close(f).await.unwrap();
        }
        vol.flush().await.unwrap();
    });
    disk.freeze()
}

/// Sectors read by `work` after mounting.
fn cost(disk: &SparseDisk, work: impl AsyncFnOnce(&mut Volume<'_, SparseDisk>)) -> u64 {
    let mut slots = vec![CacheSlot::EMPTY; 16];
    let mut vol = block_on(Volume::mount(disk.clone(), &mut slots, MountOptions::default())).unwrap();
    let before = vol.device().reads;
    block_on(work(&mut vol));
    vol.device().reads - before
}

async fn read_at(vol: &mut Volume<'_, SparseDisk>, f: &mut hand_fs::File, at: usize, buf: &mut [u8]) {
    f.set_position(at as u64);
    assert_eq!(vol.read_exact_or_eof(f, buf).await.unwrap(), buf.len());
    assert!(buf.iter().all(|b| *b == 7));
}

#[test]
fn costs() {
    // For each volume the folder, then of the file in one piece and of the one in pieces: all of it, its end, and all of
    // it from the end back. 20480 sectors are the 10 MB themselves.
    let all = [
        (FsKind::Fat32, 1, [254, 20641, 177, 20641, 20801, 337, 32716]),
        (FsKind::Fat32, 8, [253, 20501, 37, 20501, 20521, 57, 20676]),
        (FsKind::Fat32, 64, [255, 20483, 19, 20483, 20487, 23, 20487]),
        (FsKind::ExFat, 8, [251, 20480, 16, 20480, 20521, 57, 20679]),
    ];
    for (kind, cluster, most) in all {
        let disk = card(kind, cluster);
        let list = cost(&disk, async |vol| {
            let (mut at, mut e, mut n) = (vol.open_dir("/many").await.unwrap(), DirEntry::new(), 0);
            while vol.read_dir(&mut at, &mut e).await.unwrap() {
                n += 1;
            }
            assert_eq!(n, 1000);
        });
        let mut costs = vec![list];
        for name in ["/whole", "/pieces"] {
            let mut buf = vec![0; 8192];
            let forward = cost(&disk, async |vol| {
                let mut f = vol.open(name, OpenMode::Read).await.unwrap();
                for at in (0..10 * MB).step_by(8192) {
                    read_at(vol, &mut f, at, &mut buf).await;
                }
            });
            let end = cost(&disk, async |vol| {
                let mut f = vol.open(name, OpenMode::Read).await.unwrap();
                read_at(vol, &mut f, 10 * MB - 8192, &mut buf).await;
            });
            let backward = cost(&disk, async |vol| {
                let mut f = vol.open(name, OpenMode::Read).await.unwrap();
                for at in (0..10 * MB).step_by(8192).rev() {
                    read_at(vol, &mut f, at, &mut buf).await;
                }
            });
            costs.extend([forward, end, backward]);
        }
        println!("{kind:?} {cluster}: {costs:?}");
        assert!(costs.iter().zip(most).all(|(cost, most)| *cost <= most), "more than {most:?}");
    }
}

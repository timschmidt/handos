//! Files that stay open while others are removed, shortened and written, and get each other's clusters. Whatever an
//! old handle reads, one whose own file was left alone, or a new one, reads what is there.

use hand_fs::host::{SparseDisk, blank, block_on};
use hand_fs::{CacheSlot, Error, File, FsKind, MountOptions, OpenMode, Volume};

type Vol<'c> = Volume<'c, SparseDisk>;

struct Rng(u32);

impl Rng {
    fn below(&mut self, n: u32) -> u32 {
        self.0 = self.0.wrapping_mul(0x9E37_79B1).wrapping_add(0x7F4A_7C15);
        (self.0 >> 8) % n
    }
}

/// What a sector of a file says: whose it is, and which.
fn sector(id: u32, i: u32) -> [u8; 512] {
    let mut b = [0; 512];
    b[..4].copy_from_slice(&id.to_le_bytes());
    b[508..].copy_from_slice(&i.to_le_bytes());
    b
}

async fn check(vol: &mut Vol<'_>, f: &mut File, id: u32, i: u32) {
    let i = i % (f.size() / 512) as u32;
    let mut b = [0; 512];
    f.set_position(u64::from(i) * 512);
    assert_eq!(vol.read(f, &mut b).await, Ok(512), "file {id}, sector {i} of {}", f.size() / 512);
    assert_eq!(b, sector(id, i), "file {id}, sector {i}");
}

/// Writes these by turns, so that their chains are in pieces.
async fn write(vol: &mut Vol<'_>, files: &mut [(File, u32)], n: u32) {
    for _ in 0..n {
        for (f, id) in &mut *files {
            let i = (f.size() / 512) as u32;
            f.set_position(f.size());
            assert_eq!(vol.write(f, &sector(*id, i)).await, Ok(512));
        }
    }
}

fn on(kind: FsKind, f: impl AsyncFnOnce(&mut Vol<'_>)) {
    let mut slots = vec![CacheSlot::EMPTY; 16];
    let mut vol = block_on(Volume::mount(blank(kind, 1, 1 << 18), &mut slots, MountOptions::default())).unwrap();
    block_on(f(&mut vol));
}

/// New files with these numbers, written by turns.
async fn make(vol: &mut Vol<'_>, ids: &[u32], n: u32) {
    let mut new = Vec::new();
    for id in ids {
        new.push((vol.open(&format!("/{id}"), OpenMode::Create).await.unwrap(), *id));
    }
    write(vol, &mut new, n).await;
    for (f, _) in new {
        vol.close(f).await.unwrap();
    }
}

/// Goes far into a file that is not what the handle takes it for. It may find anything or nothing.
async fn jump(vol: &mut Vol<'_>, f: &mut File, i: u32) {
    f.set_position(u64::from(i) * 512);
    let done = vol.read(f, &mut [0; 512]).await;
    assert!(matches!(done, Ok(_) | Err(Error::Corrupt)), "{done:?}");
}

#[test]
fn a_removed_file_that_is_open_tells_nothing_about_the_next() {
    // On exFAT the table still has the old chain, and the next file begins where it began.
    on(FsKind::ExFat, async |vol| {
        make(vol, &[1, 2], 8000).await;
        let mut old = vol.open("/1", OpenMode::Read).await.unwrap();
        vol.remove("/1").await.unwrap();
        jump(vol, &mut old, 7000).await;
        while vol.tidy_step().await.is_err() {}
        make(vol, &[3, 4], 7500).await;
        let mut f = vol.open("/3", OpenMode::Read).await.unwrap();
        assert_eq!(f.first_cluster(), old.first_cluster());
        for i in [7400, 6900, 6000, 10] {
            check(vol, &mut f, 3, i).await;
        }
    });
}

#[test]
fn a_file_that_was_cut_is_not_what_an_old_handle_knows() {
    for kind in [FsKind::Fat32, FsKind::ExFat] {
        on(kind, async |vol| {
            make(vol, &[1, 2], 8000).await;
            let mut old = vol.open("/1", OpenMode::Read).await.unwrap();
            check(vol, &mut old, 1, 3500).await;
            let mut f = vol.open("/1", OpenMode::ReadWrite).await.unwrap();
            vol.set_len(&mut f, 1000 * 512).await.unwrap();
            // It gets some of its clusters again, for other sectors.
            let g = vol.open("/3", OpenMode::Create).await.unwrap();
            let mut two = [(f, 1), (g, 3)];
            write(vol, &mut two, 7000).await;
            for (f, _) in two {
                vol.close(f).await.unwrap();
            }
            jump(vol, &mut old, 7900).await;
            let mut f = vol.open("/1", OpenMode::Read).await.unwrap();
            for i in [7900, 7700, 3500, 10] {
                check(vol, &mut f, 1, i).await;
            }
        });
    }
}

/// Everything that frees clusters, by chance, with many handles open; a model knows what each sector has to say.
fn round(kind: FsKind, seed: u32) {
    on(kind, async |vol| {
        let mut r = Rng(seed);
        // The files: a number that is not used twice, and handles, of which some may write, that were opened since
        // the file was last cut. Files may have been cut and removed next to it meanwhile.
        let mut files: Vec<(u32, Vec<File>)> = Vec::new();
        let mut stale: Vec<File> = Vec::new();
        let mut next = 0;
        vol.create_dir("/d").await.unwrap();
        for _ in 0..60 {
            let some = r.below(files.len().max(1) as u32) as usize;
            match r.below(8) {
                0 | 1 => {
                    let mut new = Vec::new();
                    for _ in 0..1 + r.below(3) {
                        next += 1;
                        new.push((vol.open(&format!("/{next}"), OpenMode::Create).await.unwrap(), next));
                        files.push((next, Vec::new()));
                    }
                    let n = 1 + r.below(3000);
                    write(vol, &mut new, n).await;
                    for (f, _) in new {
                        vol.close(f).await.unwrap();
                    }
                }
                2 if !files.is_empty() => {
                    let (id, open) = files.swap_remove(some);
                    vol.remove(&format!("/{id}")).await.unwrap();
                    stale.extend(open);
                }
                3 if !files.is_empty() => {
                    let (id, open) = &mut files[some];
                    let mut f = vol.open(&format!("/{id}"), OpenMode::ReadWrite).await.unwrap();
                    check(vol, &mut f, *id, r.below(1 << 20)).await;
                    let len = 1 + r.below((f.size() / 512) as u32);
                    vol.set_len(&mut f, u64::from(len) * 512).await.unwrap();
                    check(vol, &mut f, *id, r.below(1 << 20)).await;
                    let mut one = [(f, *id)];
                    write(vol, &mut one, r.below(3000)).await;
                    let [(mut f, _)] = one;
                    check(vol, &mut f, *id, r.below(1 << 20)).await;
                    vol.close(f).await.unwrap();
                    stale.append(open);
                }
                4 if files.len() > 1 => {
                    // Over another file, which is the one that goes.
                    let (id, mut open) = files.swap_remove(some);
                    let k = r.below(files.len() as u32) as usize;
                    let (to, gone) = &mut files[k];
                    vol.rename(&format!("/{id}"), "/d/x").await.unwrap();
                    vol.rename("/d/x", &format!("/{to}")).await.unwrap();
                    stale.append(gone);
                    stale.append(&mut open);
                    // Under its old number again: the sectors say it.
                    vol.rename(&format!("/{to}"), &format!("/{id}")).await.unwrap();
                    files[k] = (id, Vec::new());
                }
                5 => {
                    vol.create_dir("/d/e").await.unwrap();
                    vol.remove("/d/e").await.unwrap();
                }
                _ => {}
            }
            for f in &mut stale {
                // From where it is, and from the start.
                let (a, b) = (r.below((f.size() / 512) as u32), r.below((f.size() / 512) as u32));
                jump(vol, f, a.min(b)).await;
                jump(vol, f, a.max(b)).await;
            }
            for (id, open) in &mut files {
                let mode = if r.below(4) == 0 { OpenMode::ReadWrite } else { OpenMode::Read };
                open.push(vol.open(&format!("/{id}"), mode).await.unwrap());
                for f in open {
                    let i = r.below(1 << 20);
                    check(vol, f, *id, i).await;
                    // In place, so that all the others stay right.
                    let i = i % (f.size() / 512) as u32;
                    f.set_position(u64::from(i) * 512);
                    if r.below(3) == 0 {
                        let done = vol.write(f, &sector(*id, i)).await;
                        assert!(matches!(done, Ok(512) | Err(Error::ReadOnly)), "{done:?}");
                    }
                }
            }
        }
        // Every sector of every file.
        for (id, _) in files {
            let mut f = vol.open(&format!("/{id}"), OpenMode::Read).await.unwrap();
            for i in 0..(f.size() / 512) as u32 {
                check(vol, &mut f, id, i).await;
            }
        }
    });
}

/// `HANDLES_SEEDS` for more of them.
#[test]
fn who_reads_a_file_that_was_left_alone_reads_that_file() {
    let seeds = std::env::var("HANDLES_SEEDS").ok().and_then(|n| n.parse().ok()).unwrap_or(12);
    for seed in 0..seeds {
        for kind in [FsKind::Fat32, FsKind::ExFat] {
            let done = std::panic::catch_unwind(|| round(kind, seed));
            assert!(done.is_ok(), "{kind:?}, seed {seed}");
        }
    }
}

/// Somebody removes or renames a file that another has open for writing. What that one writes then must not go into the
/// next file, which has its clusters and the place of its entry.
#[test]
fn regress_an_old_handle_wrote_into_the_next_file() {
    for kind in [FsKind::Fat16, FsKind::Fat32, FsKind::ExFat] {
        // Saved once before, or not at all: then the entry knows nothing of its clusters.
        for saved in [true, false] {
            for renamed in [true, false] {
                let mut slots = vec![CacheSlot::EMPTY; 16];
                let size = if kind == FsKind::Fat16 { 1 << 15 } else { 1 << 18 };
                let mut vol =
                    block_on(Volume::mount(blank(kind, 1, size), &mut slots, MountOptions::default())).unwrap();
                block_on(async {
                    let vol = &mut vol;
                    let mut old = vol.open("/a", OpenMode::CreateNew).await.unwrap();
                    vol.write(&mut old, &sector(1, 0)).await.unwrap();
                    if saved {
                        vol.flush_file(&mut old).await.unwrap();
                    }
                    if renamed {
                        vol.rename("/a", "/with a longer name").await.unwrap();
                    } else {
                        vol.remove("/a").await.unwrap();
                    }
                    make(vol, &[2], 3).await;
                    let gone = Err(Error::NotFound);
                    if !renamed {
                        assert_eq!(vol.write(&mut old, &sector(1, 1)).await, gone.clone().map(|()| 0));
                    }
                    assert_eq!(vol.set_len(&mut old, 0).await, gone);
                    _ = vol.write(&mut old, &sector(1, 1)).await;
                    assert!(vol.close(old).await.is_err() || (saved && !renamed));
                    let mut f = vol.open("/2", OpenMode::Read).await.unwrap();
                    assert_eq!(f.size(), 3 * 512, "{kind:?} {saved} {renamed}");
                    for i in 0..3 {
                        check(vol, &mut f, 2, i).await;
                    }
                });
            }
        }
    }
}

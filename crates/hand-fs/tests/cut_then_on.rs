//! The power goes at every single write, the card is used further, and everything else on it is still whole. What is
//! left behind by a cut can be harmless by itself and do harm later, so looking at the card after the cut is not
//! enough. `cargo xtask cuts` does the same with random work; these are the cases in which it found something.

use hand_fs::host::{FaultyDisk, SparseDisk, blank, block_on};
use hand_fs::{CacheSlot, DirEntry, Error, FsKind, MountOptions, OpenMode, Volume};
use std::collections::BTreeMap;

type Vol<'c> = Volume<'c, FaultyDisk<SparseDisk>>;
type Files = BTreeMap<String, Vec<u8>>;

fn with<T>(disk: SparseDisk, writes: Option<u64>, f: impl AsyncFnOnce(&mut Vol<'_>) -> T) -> (T, SparseDisk) {
    let mut slots = vec![CacheSlot::EMPTY; 4];
    block_on(async {
        let mut vol = Volume::mount(FaultyDisk::new(disk, writes), &mut slots, MountOptions::default()).await.unwrap();
        let r = f(&mut vol).await;
        (r, vol.unmount().await.0.inner.freeze())
    })
}

fn text(n: usize, seed: u8) -> Vec<u8> {
    (0..n).map(|k| (k as u8).wrapping_mul(31) ^ seed ^ (k >> 8) as u8).collect()
}

async fn add(vol: &mut Vol<'_>, path: &str, data: &[u8]) -> Result<(), Error<hand_fs::host::HostError>> {
    let mut f = match vol.open(path, OpenMode::ReadWrite).await {
        Err(Error::NotFound) => vol.open(path, OpenMode::CreateNew).await?,
        f => f?,
    };
    f.set_position(f.size());
    vol.write(&mut f, data).await?;
    vol.close(f).await
}

/// All files. Panics if two share a cluster or one cannot be read.
fn files(disk: &SparseDisk) -> Files {
    let (mut all, mut runs) = (Files::new(), Vec::new());
    with(disk.clone(), None, async |vol| {
        let (mut open, mut e) = (vec![(String::new(), vol.root())], DirEntry::new());
        while let Some((path, mut at)) = open.pop() {
            while vol.read_dir(&mut at, &mut e).await.unwrap() {
                let name = format!("{path}/{}", e.name());
                if e.is_dir() {
                    open.push((name, vol.dir_cursor(&e).unwrap()));
                    continue;
                }
                let mut f = vol.open_entry(&e).unwrap();
                let mut data = vec![0; f.size() as usize];
                assert_eq!(vol.read_exact_or_eof(&mut f, &mut data).await.unwrap(), data.len(), "{name}");
                let mut it = vol.extents(&f);
                while let Some(x) = vol.next_extent(&mut it).await.unwrap() {
                    runs.push((x.lba, x.lba + x.sectors, name.clone()));
                }
                all.insert(name, data);
            }
        }
    });
    runs.sort();
    runs.windows(2).for_each(|w| assert!(w[0].1 <= w[1].0, "{:?} and {:?} share clusters", w[0], w[1]));
    all
}

/// `work` with the power cut behind each of its writes; then `check`, which gets the card and how many writes there
/// were. At the end it is not cut at all.
fn every_cut(base: &SparseDisk, work: impl AsyncFn(&mut Vol<'_>), check: impl Fn(SparseDisk, u64)) {
    for writes in 0.. {
        let mut cut = true;
        let (_, disk) = with(base.clone(), Some(writes), async |vol| {
            work(vol).await;
            cut = vol.flush().await.is_err();
        });
        check(disk, writes);
        if !cut {
            assert!(writes > 3, "nothing was cut");
            return;
        }
    }
}

/// Fills clusters up to shortly before the `n`th, so that what comes next has its links in two sectors of the FAT.
async fn fill(vol: &mut Vol<'_>, n: usize) {
    add(vol, "/filler", &text(n * 512, 9)).await.unwrap();
}

/// A file with a long name was there under its short one, as the parts of the long one lie in the sector before and
/// went first.
#[test]
fn no_file_under_its_short_name() {
    const LONG: &str = "/A name of some length for a file.dat";
    for (kind, mb) in [(FsKind::Fat12, 1), (FsKind::Fat16, 8), (FsKind::Fat32, 34)] {
        // So many entries that the next one begins before the end of a sector.
        for before in 9..16 {
            let ((), base) = with(blank(kind, 1 + u32::from(kind == FsKind::Fat16), mb << 11), None, async |vol| {
                for i in 0..before {
                    add(vol, &format!("/F{i}"), b"x").await.unwrap();
                }
                vol.create_dir("/D").await.unwrap();
            });
            let whole = |disk: SparseDisk, writes| {
                let names: Vec<String> = files(&disk).into_keys().filter(|n| !n.starts_with("/F")).collect();
                assert!(names.iter().all(|n| n == LONG), "{kind:?} {before} {writes}: {names:?}");
            };
            let make = async |vol: &mut Vol<'_>| _ = add(vol, LONG, &text(700, 1)).await;
            every_cut(&base, make, whole);
            let (_, full) = with(base, None, make);
            every_cut(&full, async |vol| _ = vol.remove(LONG).await, whole);
        }
    }
}

/// A file that became longer or shorter was led into free clusters: it could be read, but not removed.
#[test]
fn a_file_can_be_removed_after_a_cut() {
    for (kind, mb, links) in [(FsKind::Fat12, 1, 341), (FsKind::Fat16, 16, 256), (FsKind::Fat32, 34, 128)] {
        let ((), base) = with(blank(kind, 1, mb << 11), None, async |vol| {
            add(vol, "/other", &text(3000, 2)).await.unwrap();
            fill(vol, links - 16).await;
            add(vol, "/song", &text(1000, 3)).await.unwrap();
        });
        let longer = async |vol: &mut Vol<'_>| _ = add(vol, "/song", &text(9000, 4)).await;
        let (_, long) = with(base.clone(), None, longer);
        // Its links go back to the sector of the FAT before.
        let ((), back) = with(blank(kind, 1, mb << 11), None, async |vol| {
            add(vol, "/other", &text(3000, 2)).await.unwrap();
            fill(vol, links - 30).await;
            for i in 0..50 {
                add(vol, if i % 2 == 0 { "/song" } else { "/between" }, &text(512, i)).await.unwrap();
            }
        });
        let shorter = async |vol: &mut Vol<'_>| {
            let Ok(mut f) = vol.open("/song", OpenMode::ReadWrite).await else { return };
            if vol.set_len(&mut f, 600).await.is_ok() {
                _ = vol.close(f).await;
            }
        };
        let gone = |disk: SparseDisk, writes| {
            let (r, disk) = with(disk, None, async |vol| {
                add(vol, "/song", b"and on").await.map_err(|e| format!("add: {e:?}"))?;
                vol.remove("/song").await.map_err(|e| format!("remove: {e:?}"))
            });
            assert_eq!(r, Ok(()), "{kind:?} after {writes} writes");
            assert_eq!(files(&disk)["/other"], text(3000, 2));
        };
        every_cut(&base, longer, gone);
        every_cut(&long, shorter, gone);
        every_cut(&back, shorter, gone);
    }
}

/// On exFAT a link could be on the card and the mark that its cluster is taken not yet. Another file got the cluster,
/// and lost it when the first one was removed: the next file was written over it.
#[test]
fn removing_a_file_takes_nothing_from_others() {
    let ((), base) = with(blank(FsKind::ExFat, 1, 4 << 11), None, async |vol| {
        // In pieces, so that it has links.
        for i in 0..6 {
            add(vol, if i % 2 == 0 { "/song" } else { "/between" }, &text(512, i)).await.unwrap();
        }
    });
    every_cut(
        &base,
        async |vol| _ = add(vol, "/song", &text(2000, 7)).await,
        |disk, writes| {
            for shorter in [false, true] {
                let ((), disk) = with(disk.clone(), None, async |vol| {
                    add(vol, "/second", &text(4000, 8)).await.unwrap();
                    if shorter {
                        let mut f = vol.open("/song", OpenMode::ReadWrite).await.unwrap();
                        vol.set_len(&mut f, 100).await.unwrap();
                        vol.close(f).await.unwrap();
                    } else {
                        vol.remove("/song").await.unwrap();
                    }
                    add(vol, "/third", &text(6000, 9)).await.unwrap();
                });
                let all = files(&disk);
                assert_eq!(all["/second"], text(4000, 8), "after {writes} writes");
                assert_eq!(all["/third"], text(6000, 9), "after {writes} writes");
            }
        },
    );
}

/// A folder of exFAT that became longer while the power went had one cluster more by its links than by its length. What
/// was put there next came behind an empty cluster, and nobody found it again.
#[test]
fn a_folder_that_became_longer_shows_all_that_is_put_there() {
    let ((), base) = with(blank(FsKind::ExFat, 1, 4 << 11), None, async |vol| {
        vol.create_dir("/Folder").await.unwrap();
        for i in 0..9 {
            // The folder is in pieces.
            add(vol, &format!("/between {i}"), &text(300, i)).await.unwrap();
            add(vol, &format!("/Folder/{i}"), b"x").await.unwrap();
        }
    });
    // How many more it takes until it grows depends on the slots that are free.
    for more in 0..6 {
        let ((), base) = with(base.clone(), None, async |vol| {
            for i in 0..more {
                add(vol, &format!("/Folder/more {i}"), b"y").await.unwrap();
            }
        });
        every_cut(
            &base,
            async |vol| _ = add(vol, "/Folder/new", &text(700, 1)).await,
            |disk, writes| {
                let (r, disk) = with(disk, None, async |vol| {
                    vol.rename("/between 3", "/Folder/moved").await?;
                    add(vol, "/Folder/last", &text(900, 2)).await
                });
                assert!(r.is_ok(), "{r:?}");
                let all = files(&disk);
                assert_eq!(all.get("/Folder/moved"), Some(&text(300, 3)), "{more} more, after {writes} writes");
                assert_eq!(all.get("/Folder/last"), Some(&text(900, 2)), "{more} more, after {writes} writes");
            },
        );
    }
}

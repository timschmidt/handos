//! `remove_tree` on a card where a folder of ours is in truth one of the owner's: their files must stay.

#[allow(dead_code)]
#[path = "common/damage.rs"]
mod damage;

use damage::redirect;
use hand_fs::host::{HostError, RamDisk, blank, block_on};
use hand_fs::{CacheSlot, DirEntry, Error, FsKind, MountOptions, OpenMode, Volume};

const KINDS: [(FsKind, u32); 4] =
    [(FsKind::Fat12, 2048), (FsKind::Fat16, 8192), (FsKind::Fat32, 67_584), (FsKind::ExFat, 6144)];
const TRASH: &str = "/.handos/trash";
const FOLDERS: [&str; 7] =
    ["/Music", "/Music/Old", "/Music/trash", "/.handos", TRASH, "/.handos/trash/sub", "/.handos/trash/sub/deep"];
const OWNERS: [&str; 5] = ["/a.txt", "/Music/b.txt", "/Music/Old/c.txt", "/Music/trash/d.txt", "/.handos/kept.txt"];
const OURS: [&str; 4] =
    ["/.handos/trash/1.txt", "/.handos/trash/2.txt", "/.handos/trash/sub/3.txt", "/.handos/trash/sub/deep/4.txt"];

fn with<R>(disk: &mut RamDisk, f: impl FnOnce(&mut Volume<'_, &mut RamDisk>) -> R) -> R {
    let mut slots = vec![CacheSlot::EMPTY; 4];
    let options = MountOptions { write_prefix: Some("/.handos"), ..MountOptions::default() };
    let mut vol = block_on(Volume::mount(disk, &mut slots, options)).unwrap();
    let r = f(&mut vol);
    block_on(vol.flush()).unwrap();
    r
}

fn card(kind: FsKind, sectors: u32) -> RamDisk {
    let mut disk = RamDisk::from_bytes(blank(kind, 1, sectors).to_bytes());
    with(&mut disk, |vol| {
        vol.set_write_prefix(None);
        FOLDERS.iter().for_each(|d| block_on(vol.create_dir(d)).unwrap());
        for p in OWNERS.iter().chain(&OURS) {
            let mut f = block_on(vol.open(p, OpenMode::CreateNew)).unwrap();
            block_on(vol.write(&mut f, p.as_bytes())).unwrap();
            block_on(vol.close(f)).unwrap();
        }
    });
    disk
}

fn first(disk: &mut RamDisk, path: &str) -> u32 {
    with(disk, |vol| block_on(vol.open_dir(path)).unwrap().dir_cluster())
}

fn remove(vol: &mut Volume<'_, &mut RamDisk>) -> Result<u32, Error<HostError>> {
    block_on(vol.remove_tree(TRASH, &mut [0; 200], &mut DirEntry::new()))
}

/// The names of the owner's files that can no longer be read.
fn lost(disk: &mut RamDisk) -> Vec<&'static str> {
    with(disk, |vol| {
        let mut whole = |p: &str| {
            let mut buf = [0; 100];
            let mut f = block_on(vol.open(p, OpenMode::Read)).ok()?;
            let n = block_on(vol.read(&mut f, &mut buf)).ok()?;
            (&buf[..n] == p.as_bytes()).then_some(())
        };
        OWNERS.into_iter().filter(|p| whole(p).is_none()).collect()
    })
}

#[test]
fn a_whole_card_is_no_trouble() {
    for (kind, sectors) in KINDS {
        let mut disk = card(kind, sectors);
        assert_eq!(with(&mut disk, remove), Ok(4), "{kind:?}");
        assert!(lost(&mut disk).is_empty());
        with(&mut disk, |vol| assert!(!block_on(vol.exists(TRASH)).unwrap()));
    }
}

#[test]
fn folders_of_the_owner_stay() {
    for (kind, sectors) in KINDS {
        let whole = card(kind, sectors);
        for (from, to) in [
            (TRASH, "/Music"),
            (TRASH, "/Music/Old"),
            (TRASH, "/"),
            (TRASH, "/.handos"),
            // There is a "trash" in this one too.
            ("/.handos", "/Music"),
            ("/.handos", "/"),
            ("/.handos/trash/sub", "/Music"),
            ("/.handos/trash/sub", "/"),
            ("/.handos/trash/sub", "/.handos"),
            ("/.handos/trash/sub/deep", "/Music/Old"),
            // Two of the owner's in one place, one of them ours: nobody knows whose it is.
            ("/Music/Old", TRASH),
        ] {
            let mut disk = whole.clone();
            let (a, b) = (first(&mut disk, from), first(&mut disk, to));
            let mut disk = RamDisk::from_bytes(redirect(&disk.data, a, b));
            // What the damage itself has made unreachable does not count.
            let before = lost(&mut disk);
            let r = with(&mut disk, remove);
            assert_eq!(lost(&mut disk), before, "{kind:?}: {from} is {to}, {r:?}");
            assert_eq!(r, Err(Error::Corrupt), "{kind:?}: {from} is {to}");
        }
    }
}

/// The only entry that leads to a folder of the owner's is ours, for their own is gone. On FAT the folder itself says
/// where it belongs.
#[test]
fn a_lost_folder_is_still_not_ours() {
    for (kind, sectors) in &KINDS[..3] {
        let mut disk = card(*kind, *sectors);
        let (trash, old) = (first(&mut disk, TRASH), first(&mut disk, "/Music/Old"));
        // The two change places.
        let image = redirect(&disk.data, trash, u16::MAX.into());
        let image = redirect(&image, old, trash);
        let mut disk = RamDisk::from_bytes(redirect(&image, u16::MAX.into(), old));
        let r = with(&mut disk, remove);
        assert_eq!(r, Err(Error::Corrupt), "{kind:?}");
        with(&mut disk, |vol| assert!(block_on(vol.exists("/.handos/trash/c.txt")).unwrap()));
    }
}

/// Where folders contain themselves, the card cannot be looked through.
#[test]
fn a_circle_elsewhere_forbids_it() {
    for (kind, sectors) in KINDS {
        let mut disk = card(kind, sectors);
        let (old, music) = (first(&mut disk, "/Music/Old"), first(&mut disk, "/Music"));
        let mut disk = RamDisk::from_bytes(redirect(&disk.data, old, music));
        assert_eq!(with(&mut disk, remove), Err(Error::Corrupt), "{kind:?}");
    }
}

/// Looking through the card costs time while music plays: once after mounting, and not for new folders.
#[test]
fn the_card_is_searched_once() {
    for (kind, sectors) in KINDS {
        let mut disk = card(kind, sectors);
        with(&mut disk, |vol| {
            vol.set_write_prefix(None);
            (0..100).for_each(|i| block_on(vol.create_dir(&format!("/Music/{i}"))).unwrap());
        });
        let steps = with(&mut disk, |vol| {
            [(); 3].map(|()| {
                let before = vol.dir_steps();
                remove(vol).unwrap();
                let steps = vol.dir_steps() - before;
                block_on(vol.create_dir(TRASH)).unwrap();
                steps
            })
        });
        assert!(steps[0] > 1000 && steps[1] < 100 && steps[2] < 100, "{kind:?}: {steps:?}");
    }
}

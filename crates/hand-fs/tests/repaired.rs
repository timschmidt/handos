//! Structures of a card with hostile values and right checksums: see `common/damage.rs`.

#[path = "common/damage.rs"]
mod damage;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use hand_fs::host::{RamDisk, blank, block_on};
use hand_fs::{CacheSlot, DirEntry, FsKind, MountOptions, Volume};

use damage::{Tally, bases, case, every_entry};

/// `first + 1` was too much for the first of these.
#[test]
fn an_entry_that_begins_nowhere_or_never_ends() {
    let (bases, mut tally) = (bases(), Tally::default());
    for first in [u32::MAX, u32::MAX - 1, 0x0FFF_FFFF, 0, 1, 2, 5] {
        for size in [1, 1024, 1 << 32, u64::MAX] {
            every_entry(&bases, first, size, &mut tally);
        }
    }
    assert!(tally.mounted > 1000 && tally.read > 1 << 20);
}

/// Each folder of a card says that it is the one above it, or itself. Looking through all would take for ever, and
/// `check` says that something is wrong.
#[test]
fn folders_that_contain_themselves() {
    for (kind, sectors) in [(FsKind::Fat12, 256), (FsKind::Fat16, 8192), (FsKind::Fat32, 67_584)] {
        let mut disk = RamDisk::from_bytes(blank(kind, 1, sectors).to_bytes());
        let mut slots = vec![CacheSlot::EMPTY; 4];
        let mut vol = block_on(Volume::mount(&mut disk, &mut slots, MountOptions::default())).unwrap();
        for path in ["/a", "/a/b1", "/a/b2", "/a/b3", "/a/b4"] {
            block_on(vol.create_dir(path)).unwrap();
        }
        block_on(vol.flush()).unwrap();
        let entry = |disk: &RamDisk, name: &[u8; 11]| {
            (0..disk.data.len()).step_by(32).find(|i| disk.data[*i..].starts_with(name)).unwrap()
        };
        let a = entry(&disk, b"A          ");
        for name in [b"B1         ", b"B2         ", b"B3         ", b"B4         "] {
            let b = entry(&disk, name);
            disk.data.copy_within(a + 20..a + 22, b + 20);
            disk.data.copy_within(a + 26..a + 28, b + 26);
        }
        let mut slots = vec![CacheSlot::EMPTY; 4];
        let mut vol = block_on(Volume::mount(&mut disk, &mut slots, MountOptions::default())).unwrap();
        let (mut stack, mut asked) = (vec![vol.root(); 24], 0);
        let report = block_on(vol.check(&mut stack, &mut DirEntry::new(), &mut |_| {
            asked += 1;
            asked > 1000
        }));
        let report = report.unwrap();
        assert!(!report.stopped && report.problems == 4 && report.dirs == 5, "{kind:?}: {report:?}");
    }
}

/// A size beyond the end of the card says nothing about which clusters are the file's. Removing it must not free those
/// of others.
#[test]
fn a_file_with_a_wrong_size_takes_nothing_along() {
    let bases = bases();
    let (before, after) = damage::remove_with_size(&bases, 1 << 40);
    assert_eq!(before, after);
    let (before, after) = damage::remove_with_size(&bases, 512);
    assert_eq!(before + 1, after);
}

/// `HANDOS_FS_DAMAGE=N` for more cases, `HANDOS_FS_CASE=SEED` for one.
#[test]
fn repaired_damage_is_survived() {
    static NOW: AtomicU64 = AtomicU64::new(0);
    let number = |name| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    let range = number("HANDOS_FS_CASE").map_or(0..number("HANDOS_FS_DAMAGE").unwrap_or(3000), |n| n..n + 1);
    let one = range.end - range.start == 1;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let bases = bases();
        let mut tally = Tally::default();
        // Every place that panics, with one case for it.
        let mut bad: BTreeMap<String, (u64, u32)> = BTreeMap::new();
        if !one {
            std::panic::set_hook(Box::new(|i| {
                let place = i.location().map(ToString::to_string).unwrap_or_default();
                let text = i.to_string();
                LAST.with(|l| *l.borrow_mut() = format!("{place} {}", text.lines().nth(1).unwrap_or("")));
            }));
        }
        for seed in range {
            NOW.store(seed, Ordering::Relaxed);
            let run = std::panic::AssertUnwindSafe(|| case(&bases, seed, &mut tally));
            if std::panic::catch_unwind(run).is_err() {
                let at = LAST.with(|l| l.borrow().clone());
                // The numbers in the message differ, the place counts.
                let place = at.split(' ').next().unwrap_or_default().to_owned();
                bad.entry(place).or_insert((seed, 0)).1 += 1;
            }
        }
        let _ = std::panic::take_hook();
        tx.send((tally, bad)).unwrap();
    });
    let mut last = u64::MAX;
    let (tally, bad) = loop {
        match rx.recv_timeout(Duration::from_secs(60)) {
            Ok(done) => break done,
            Err(RecvTimeoutError::Disconnected) => panic!("case {} ended the thread", NOW.load(Ordering::Relaxed)),
            Err(RecvTimeoutError::Timeout) => {
                let now = NOW.load(Ordering::Relaxed);
                assert_ne!(now, last, "case {now} does not end");
                last = now;
            }
        }
    };
    println!("{} mounts, {} entries, {} bytes read", tally.mounted, tally.listed, tally.read);
    assert!(bad.is_empty(), "place: (first case, number of cases)\n{bad:#?}");
    assert!(one || tally.mounted > 1000, "too little is still mounted: {}", tally.mounted);
}

std::thread_local! {
    static LAST: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

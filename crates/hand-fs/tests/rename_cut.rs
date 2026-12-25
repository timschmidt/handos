//! `rename` with the power cut at every single sector write, and at every write of the repair after it: the file is
//! always there with its contents, after the repair under exactly one name, and nothing else has changed.

mod common;

use std::collections::BTreeMap;

use common::*;
use hand_fs::host::{FaultyDisk, SparseDisk, blank, block_on};
use hand_fs::{CacheSlot, DirEntry, FsKind, MountOptions, OpenMode, Volume};

type Vol<'c> = Volume<'c, FaultyDisk<SparseDisk>>;
/// What is on a volume: files with their contents, folders with nothing.
type State = BTreeMap<String, Option<Vec<u8>>>;

const RECORD: &str = "/.handos/rename.jnl";

fn slots() -> Vec<CacheSlot> {
    vec![CacheSlot::EMPTY; 4]
}

fn mount(disk: SparseDisk, writes: Option<u64>, read_only: bool, slots: &mut [CacheSlot]) -> Vol<'_> {
    let options = MountOptions { read_only, ..Default::default() };
    block_on(Volume::mount(FaultyDisk::new(disk, writes), slots, options)).expect("mount")
}

/// Everything on the volume; panics if two files share a sector.
fn state(vol: &mut Vol<'_>, shared_allowed: bool) -> State {
    let mut all = State::new();
    let mut runs = Vec::new();
    block_on(async {
        let mut open = vec![(String::new(), vol.root())];
        let mut e = DirEntry::new();
        while let Some((path, mut cur)) = open.pop() {
            while vol.read_dir(&mut cur, &mut e).await.unwrap() {
                let name = format!("{path}/{}", e.name());
                if e.is_dir() {
                    open.push((name.clone(), vol.dir_cursor(&e).unwrap()));
                    if name != "/.handos" {
                        assert!(all.insert(name, None).is_none());
                    }
                    continue;
                }
                let mut f = vol.open_entry(&e).unwrap();
                let mut data = vec![0; f.size() as usize];
                assert_eq!(vol.read_exact_or_eof(&mut f, &mut data).await.unwrap(), data.len());
                let mut it = vol.extents(&f);
                while let Some(x) = vol.next_extent(&mut it).await.unwrap() {
                    runs.push((x.lba, x.lba + x.sectors, name.clone()));
                }
                if name != RECORD {
                    let twice = all.insert(name.clone(), Some(data)).is_some();
                    assert!(shared_allowed || !twice, "{name} twice");
                }
            }
        }
    });
    runs.sort();
    for w in runs.windows(2) {
        assert!(shared_allowed || w[0].1 <= w[1].0, "{:?} and {:?} share clusters", w[0], w[1]);
    }
    all
}

fn put(vol: &mut Vol<'_>, path: &str, data: &[u8]) {
    block_on(async {
        let mut f = vol.open(path, OpenMode::CreateNew).await.unwrap();
        vol.write(&mut f, data).await.unwrap();
        vol.close(f).await.unwrap();
    });
}

fn text(n: usize, seed: u8) -> Vec<u8> {
    (0..n).map(|k| (k as u8).wrapping_mul(31) ^ seed ^ (k >> 8) as u8).collect()
}

#[derive(Clone, Copy)]
struct Fs {
    kind: FsKind,
    cluster: u32,
    mib: u32,
}

const ALL: [Fs; 6] = [
    Fs { kind: FsKind::Fat12, cluster: 1, mib: 1 },
    Fs { kind: FsKind::Fat16, cluster: 2, mib: 8 },
    Fs { kind: FsKind::Fat32, cluster: 1, mib: 34 },
    Fs { kind: FsKind::Fat32, cluster: 8, mib: 260 },
    Fs { kind: FsKind::ExFat, cluster: 1, mib: 4 },
    Fs { kind: FsKind::ExFat, cluster: 8, mib: 32 },
];

/// A volume that `setup` has filled, with or without the record file that the first rename makes.
fn base(fs: Fs, primed: bool, setup: &dyn Fn(&mut Vol<'_>)) -> SparseDisk {
    let mut c = slots();
    let mut vol = mount(blank(fs.kind, fs.cluster, fs.mib << 11), None, false, &mut c);
    if primed {
        put(&mut vol, "/first", b"1");
        block_on(vol.rename("/first", "/second")).unwrap();
    }
    setup(&mut vol);
    let (d, r) = block_on(vol.unmount());
    r.unwrap();
    d.inner.freeze()
}

fn check_fsck(disk: &SparseDisk, fs: Fs, clean: bool, what: &str) {
    if !TOOLS {
        return;
    }
    let dir = scratch("rename-cut");
    let img = dir.join("cut.img");
    disk.save(&img).unwrap();
    let (ok, out) = fsck(&img, fs.kind == FsKind::ExFat);
    // A cut may leak clusters and leave counts and the "in use" mark behind, but never damaged folders.
    const LEFT: &[&str] = &[
        "Reclaimed",
        "Free cluster summary wrong",
        "Auto-correcting",
        "FATs differ but appear to be intact",
        "Using first FAT",
        "Dirty bit is set",
        "Automatically removing dirty bit",
        "Leaving filesystem unchanged",
        "fsck.fat",
        "exfatprogs version",
        "cut.img",
    ];
    let bad = out.lines().map(str::trim).find(|l| !l.is_empty() && !LEFT.iter().any(|a| l.contains(a)));
    assert!(ok || (!clean && bad.is_none()), "{what}: {out}");
}

/// Rename with every cut. `fsck_each`: after each of them.
fn cut_everywhere(fs: Fs, disk: &SparseDisk, from: &str, to: &str) {
    let name = format!("{:?} with {} sectors per cluster, {from} to {to}", fs.kind, fs.cluster);
    let run = |disk: &SparseDisk, writes| {
        let mut c = slots();
        let mut vol = mount(disk.clone(), writes, false, &mut c);
        let r = block_on(async {
            vol.rename(from, to).await?;
            vol.flush().await
        });
        (r, vol.into_device())
    };
    let look = |disk: &SparseDisk, read_only, shared| {
        let mut c = slots();
        state(&mut mount(disk.clone(), None, read_only, &mut c), shared)
    };
    let before = look(disk, true, false);
    let (r, whole) = run(disk, None);
    r.unwrap_or_else(|e| panic!("{name}: {e:?}"));
    let after = look(&whole.inner, true, false);
    let moved = |s: &State, p: &str| s.iter().find(|(k, _)| k.eq_ignore_ascii_case(p)).map(|(_, v)| v.clone());
    assert_eq!(moved(&before, from), moved(&after, to), "{name}");
    assert_ne!(before, after);
    check_fsck(&whole.inner, fs, true, &name);

    let (mut repairs, mut forward) = (0, 0);
    for n in 0..whole.writes_done {
        let what = format!("{name}, cut after {n} of {} writes", whole.writes_done);
        let (r, cut) = run(disk, Some(n));
        assert!(r.is_err(), "{what}");
        // Before any repair, as a PC or a read-only mount sees it.
        let seen = look(&cut.inner, true, true);
        let held = [from, to].iter().any(|p| moved(&seen, p) == moved(&before, from));
        assert!(held, "{what}: lost before the repair");
        // The repair.
        let mut c = slots();
        let mut vol = mount(cut.inner.clone(), None, false, &mut c);
        assert!(!vol.is_read_only(), "{what}");
        let now = state(&mut vol, false);
        assert!(now == before || now == after, "{what}: {:?}", now.keys());
        forward += usize::from(now == after);
        let repaired = vol.into_device();
        check_fsck(&repaired.inner, fs, false, &what);
        repairs += usize::from(repaired.writes_done > 0);
        // The power goes again during the repair.
        for m in 0..repaired.writes_done {
            let mut c = slots();
            let vol = mount(cut.inner.clone(), Some(m), false, &mut c);
            assert!(vol.is_read_only(), "{what}: the repair failed after {m} writes, and nothing says so");
            let again = look(&vol.into_device().inner, false, false);
            assert!(again == before || again == after, "{what}, again after {m}: {:?}", again.keys());
        }
        // The card is as good as new.
        if now == before {
            let (r, d) = run(&repaired.inner, None);
            r.unwrap_or_else(|e| panic!("{what}: {e:?}"));
            assert_eq!(look(&d.inner, false, false), after, "{what}");
        }
    }
    assert!(repairs > 0 && forward > 0, "{name}: no cut hit the move ({repairs}, {forward})");
}

fn everywhere(which: &[Fs], setup: &dyn Fn(&mut Vol<'_>), from: &str, to: &str) {
    for &fs in which {
        for primed in [false, true] {
            cut_everywhere(fs, &base(fs, primed, setup), from, to);
        }
    }
}

const LONG: &str = "A name that is long enough to need its slots in more than one sector of the folder, because it goes \
                    on and on until there is no room for it in one of them, and then on for a while longer, the way \
                    that names of recorded concerts do.flac";

#[test]
fn within_a_folder() {
    let setup = |v: &mut Vol<'_>| {
        put(v, "/one.txt", &text(3000, 1));
        put(v, "/Other file.txt", &text(700, 2));
    };
    everywhere(&ALL, &setup, "/one.txt", "/A longer name.txt");
    everywhere(&ALL[..3], &setup, "/Other file.txt", "/OTHER FILE.txt");
    everywhere(&ALL, &setup, "/one.txt", &format!("/{LONG}"));
}

#[test]
fn into_another_folder() {
    let setup = |v: &mut Vol<'_>| {
        block_on(v.create_dir("/From here")).unwrap();
        block_on(v.create_dir("/There")).unwrap();
        put(v, "/From here/Some music.mp3", &text(5000, 3));
        put(v, "/From here/empty.txt", b"");
        put(v, "/There/keep.txt", &text(10, 4));
    };
    everywhere(&ALL, &setup, "/From here/Some music.mp3", "/There/Some music.mp3");
    everywhere(&ALL, &setup, "/From here/empty.txt", "/There/still empty.txt");
    everywhere(&ALL, &setup, "/From here", "/There/Sub folder");
}

#[test]
fn over_another_file() {
    let setup = |v: &mut Vol<'_>| {
        block_on(v.create_dir("/d")).unwrap();
        put(v, "/The new version.tmp", &text(4000, 5));
        put(v, "/The settings file.cfg", &text(2500, 6));
        put(v, "/d/The settings file.cfg", &text(900, 7));
        put(v, "/last.txt", &text(100, 8));
    };
    everywhere(&ALL, &setup, "/The new version.tmp", "/The settings file.cfg");
    everywhere(&ALL, &setup, "/The new version.tmp", "/d/the settings FILE.cfg");
}

/// How many entries of three slots fill the first cluster of a folder: on FAT it starts with `.` and `..`, on exFAT no
/// set starts in the last slot of a sector.
fn fill(v: &Vol<'_>) -> u32 {
    let sectors = v.cluster_size() / 512;
    if v.kind() == FsKind::ExFat { 5 * sectors } else { (16 * sectors - 2) / 3 }
}

/// The new entry needs another cluster for the folder, far away in the FAT.
#[test]
fn into_a_full_folder() {
    let setup = |v: &mut Vol<'_>| {
        block_on(v.create_dir("/Album")).unwrap();
        for i in 0..fill(v) {
            put(v, &format!("/Album/{i:02} a title.mp3"), b"");
        }
        put(v, "/moved.mp3", &text(80_000, 9));
    };
    let some: Vec<Fs> = ALL.iter().copied().filter(|f| f.kind != FsKind::Fat16).collect();
    everywhere(&some, &setup, "/moved.mp3", &format!("/Album/{LONG}"));
}

/// Other programs put an exFAT folder's entry anywhere, also with its length in one sector and the checksum over it
/// in the one before.
#[test]
fn into_a_folder_with_a_parted_entry() {
    let fs = Fs { kind: FsKind::ExFat, cluster: 8, mib: 32 };
    let mut disk = base(fs, true, &|v| {
        block_on(v.create_dir("/Album")).unwrap();
        for i in 0..fill(v) {
            put(v, &format!("/Album/{i:02} a title.mp3"), b"");
        }
        put(v, "/moved.mp3", &text(5000, 9));
    });
    let boot = disk.sector(0);
    let word = |at: usize| u32::from_le_bytes(boot[at..at + 4].try_into().unwrap());
    let root = word(88) + (word(96) - 2) * 8;
    let mut slots: Vec<[u8; 32]> =
        (0..8).flat_map(|k| disk.sector(root + k).as_chunks::<32>().0.to_vec()).collect::<Vec<_>>();
    // The second slot after a file entry holds its name.
    let at = slots.windows(3).position(|w| w[0][0] == 0x85 && w[2][2..12] == *b"A\0l\0b\0u\0m\0").unwrap();
    let end = slots.iter().position(|s| s[0] == 0).unwrap();
    let to = end.next_multiple_of(16) + 15;
    for s in &mut slots[end..to] {
        s[0] = 5;
    }
    for k in 0..3 {
        slots[to + k] = slots[at + k];
        slots[at + k][0] &= 0x7F;
    }
    for (k, s) in slots.as_chunks::<16>().0.iter().enumerate() {
        disk.set_sector(root + k as u32, s.as_flattened().try_into().unwrap());
    }
    let disk = disk.freeze();
    cut_everywhere(fs, &disk, "/moved.mp3", &format!("/Album/{LONG}"));
}

/// The state after a cut at which both names exist.
fn half_moved(fs: Fs, from: &str, to: &str, setup: &dyn Fn(&mut Vol<'_>)) -> SparseDisk {
    let disk = base(fs, true, setup);
    for n in 0.. {
        let mut c = slots();
        let mut vol = mount(disk.clone(), Some(n), false, &mut c);
        block_on(vol.rename(from, to)).expect_err("no cut leaves both names");
        let cut = vol.into_device().inner;
        let mut c = slots();
        let mut vol = mount(cut.clone(), None, true, &mut c);
        let now = state(&mut vol, true);
        if now.contains_key(from) && now.get(from) == now.get(to) {
            return cut;
        }
    }
    unreachable!()
}

/// Before HandOS sees the card again, a PC has written the file under one of its two names.
#[test]
fn edited_between_cut_and_repair() {
    let setup = |v: &mut Vol<'_>| put(v, "/Before the move.txt", &text(3000, 1));
    for fs in ALL {
        for edited in ["/Before the move.txt", "/After the move.txt"] {
            let cut = half_moved(fs, "/Before the move.txt", "/After the move.txt", &setup);
            // The PC does not know about the record: hide it while editing.
            let mut hidden = cut.clone();
            let at = (0..fs.mib << 11).find(|&l| cut.sector(l).starts_with(b"HMV1\x01")).expect("a record");
            hidden.set_sector(at, &[0; 512]);
            let mut c = slots();
            let mut vol = mount(hidden, None, false, &mut c);
            block_on(async {
                let mut f = vol.open(edited, OpenMode::ReadWrite).await.unwrap();
                vol.set_len(&mut f, 1000).await.unwrap();
                vol.close(f).await.unwrap();
            });
            // Not unmounted: the volume is still marked as in use.
            let mut disk = vol.into_device().inner;
            disk.set_sector(at, &cut.sector(at));
            mark_in_use(&mut disk, fs);
            let mut c = slots();
            let now = state(&mut mount(disk, None, false, &mut c), false);
            let files: Vec<_> = now.iter().filter(|(k, _)| k.contains("the move")).collect();
            assert_eq!(files, [(&edited.to_string(), &Some(text(1000, 1)))], "{:?}", fs.kind);
        }
    }
}

fn mark_in_use(disk: &mut SparseDisk, fs: Fs) {
    let boot = disk.sector(0);
    let (lba, at, bit, set) = match fs.kind {
        FsKind::ExFat => (0, 106, 2, true),
        FsKind::Fat32 => (u32::from(u16::from_le_bytes([boot[14], boot[15]])), 7, 8, false),
        FsKind::Fat16 => (u32::from(u16::from_le_bytes([boot[14], boot[15]])), 3, 0x80, false),
        FsKind::Fat12 => return,
    };
    let mut s = disk.sector(lba);
    s[at] = if set { s[at] | bit } else { s[at] & !bit };
    disk.set_sector(lba, &s);
}

/// A record with any contents never costs a file and never stops the mount.
#[test]
fn damaged_records() {
    let setup = |v: &mut Vol<'_>| {
        put(v, "/Before the move.txt", &text(3000, 1));
        put(v, "/After the move.txt", &text(1000, 2));
        for i in 0..20 {
            put(v, &format!("/Another file {i}"), &text(600, i));
        }
    };
    let mut rng = Rng(99);
    for fs in ALL {
        let cut = half_moved(fs, "/Before the move.txt", "/After the move.txt", &setup);
        let at = (0..fs.mib << 11).find(|&l| cut.sector(l).starts_with(b"HMV1\x01")).expect("a record");
        for _ in 0..400 {
            let mut disk = cut.clone();
            let mut s = disk.sector(at);
            for _ in 0..=rng.below(4) {
                let k = 4 + rng.below(250) as usize;
                s[k] = if rng.below(2) == 0 { rng.below(256) as u8 } else { s[k] ^ (1 << rng.below(8)) };
            }
            let sum = s[..508].iter().fold(0u32, |sum, &b| sum.rotate_right(1).wrapping_add(b.into()));
            s[508..].copy_from_slice(&sum.to_le_bytes());
            disk.set_sector(at, &s);
            let mut c = slots();
            let now = state(&mut mount(disk, None, false, &mut c), true);
            let moved = [&now.get("/Before the move.txt"), &now.get("/After the move.txt")];
            assert!(moved.contains(&&Some(&Some(text(3000, 1)))), "{:?}: {:?}", fs.kind, &s[..260]);
            for i in 0..20 {
                assert_eq!(now.get(&format!("/Another file {i}")), Some(&Some(text(600, i))));
            }
        }
    }
}

/// The record's own file cannot be moved or replaced, and the volume says so without a change.
#[test]
fn the_record_stays() {
    for fs in ALL {
        let mut c = slots();
        let mut vol = mount(base(fs, true, &|v| put(v, "/a", b"a")), None, false, &mut c);
        assert_eq!(block_on(vol.rename(RECORD, "/b")), Err(hand_fs::Error::InvalidName));
        assert_eq!(block_on(vol.rename("/a", RECORD)), Err(hand_fs::Error::InvalidName));
        block_on(vol.rename("/a", "/b")).unwrap();
    }
}

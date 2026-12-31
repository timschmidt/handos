//! Cards for the tests of files, whose power can fail at any write.
#![allow(dead_code, reason = "each test uses a part")]

use hand_apps::services::{Day, Files, Moment};
use hand_fs::host::{FaultyDisk, SparseDisk, blank, block_on};
use hand_fs::{CacheSlot, DirEntry, FsKind, MountOptions, OpenMode, Volume};
use hand_system::Work;
use hand_system::folder::{Folder, Rows};
use hand_system::listing::{NextList, SLOTS, Slot};
use std::collections::BTreeMap;

pub type Vol<'c> = Volume<'c, FaultyDisk<SparseDisk>>;
/// Files with their contents, folders with nothing.
pub type State = BTreeMap<String, Option<Vec<u8>>>;

pub const KINDS: [(FsKind, u32, u32); 3] = [(FsKind::Fat16, 2, 8), (FsKind::Fat32, 1, 34), (FsKind::ExFat, 8, 32)];
pub const TODAY: Day = 20_811;

pub fn at(day: Day) -> Option<Moment> {
    Some(Moment { day, minute: 641 })
}

/// Does something on a volume; `None` if the power failed on the way.
pub fn on<R>(
    disk: &SparseDisk,
    writes: Option<u64>,
    what: impl AsyncFnOnce(&mut Vol<'_>) -> R,
) -> (R, FaultyDisk<SparseDisk>) {
    let mut cache = [CacheSlot::EMPTY; 8];
    block_on(async {
        let disk = FaultyDisk::new(disk.clone(), writes);
        let mut v = Volume::mount(disk, &mut cache, MountOptions::default()).await.unwrap();
        let r = what(&mut v).await;
        _ = v.flush().await;
        (r, v.into_device())
    })
}

/// Memory for reading lists.
pub fn slots() -> Vec<Slot> {
    vec![Slot::NEW; SLOTS]
}

pub async fn settle(f: &mut Folder<'_>, v: &mut Vol<'_>, now: Option<Moment>) {
    let (mut slots, mut next) = (slots(), NextList::new());
    next.set_slots(&mut slots);
    for _ in 0..20_000 {
        let idle = f.step(v, &mut next, now).await == Work::Idle && f.copy_step(v).await == Work::Idle;
        if idle && f.count_step(v).await == Work::Idle {
            return;
        }
    }
    panic!("it never comes to rest");
}

/// The folder and its trash on a card, as after a start.
pub fn with<R>(
    disk: &SparseDisk,
    writes: Option<u64>,
    now: Option<Moment>,
    what: impl AsyncFnOnce(&mut Folder<'_>, &mut Vol<'_>) -> R,
) -> (R, FaultyDisk<SparseDisk>) {
    let mut rows = Box::new(Rows::new());
    let mut f = Folder::new(&mut rows, &[]);
    f.set_card(true);
    on(disk, writes, async |v| {
        settle(&mut f, v, now).await;
        what(&mut f, v).await
    })
}

pub async fn put(v: &mut Vol<'_>, path: &str, data: &[u8]) {
    let mut f = v.open(path, OpenMode::CreateNew).await.unwrap();
    let mut done = 0;
    while done < data.len() {
        done += v.write(&mut f, &data[done..]).await.unwrap();
    }
    v.close(f).await.unwrap();
}

pub fn state(disk: &SparseDisk) -> State {
    on(disk, None, async |v| {
        let (mut all, mut e) = (State::new(), DirEntry::new());
        let mut open = vec![(String::new(), v.root())];
        while let Some((path, mut at)) = open.pop() {
            while v.read_dir(&mut at, &mut e).await.unwrap() {
                let name = format!("{path}/{}", e.name());
                if name == "/.handos/rename.jnl" {
                    continue;
                }
                let mut data = None;
                if e.is_dir() {
                    open.push((name.clone(), v.dir_cursor(&e).unwrap()));
                } else {
                    let mut f = v.open_entry(&e).unwrap();
                    let mut b = vec![0; f.size() as usize];
                    v.read_exact_or_eof(&mut f, &mut b).await.unwrap();
                    data = Some(b);
                }
                assert!(all.insert(name.clone(), data).is_none(), "{name} twice");
            }
        }
        all
    })
    .0
}

/// Without what the system keeps for itself.
pub fn owners(s: &State) -> State {
    s.iter().filter(|(k, _)| !k.starts_with("/.handos")).map(|(k, v)| (k.clone(), v.clone())).collect()
}

pub fn index_of(f: &Folder<'_>, name: &str) -> usize {
    (0..f.files()).find(|i| f.file(*i).unwrap().name == *name).unwrap_or_else(|| panic!("{name}"))
}

pub fn card((kind, cluster, mib): (FsKind, u32, u32)) -> SparseDisk {
    let disk = blank(kind, cluster, mib << 11);
    let ((), d) = on(&disk, None, async |v| {
        v.create_dir("/Walks").await.unwrap();
        v.create_dir("/Walks/Old").await.unwrap();
        put(v, "/Walks/Old/a.txt", &[7; 3000]).await;
        put(v, "/Walks/b.txt", b"b").await;
        put(v, "/Pier with a long name.bmp", &[9; 5000]).await;
        put(v, "/keep.txt", b"keep").await;
    });
    d.inner.freeze()
}

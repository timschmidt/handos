//! What is deleted on the card: into the trash and out of it, with the power
//! cut at every write, on full cards and on those of a stranger.

use hand_apps::services::{Day, Files, FolderState, Moment, Waste};
use hand_fs::host::{FaultyDisk, SparseDisk, blank, block_on};
use hand_fs::{CacheSlot, DirEntry, FsKind, MountOptions, OpenMode, Volume};
use hand_system::Work;
use hand_system::folder::{Folder, Rows};
use std::collections::BTreeMap;

type Vol<'c> = Volume<'c, FaultyDisk<SparseDisk>>;
/// Files with their contents, folders with nothing.
type State = BTreeMap<String, Option<Vec<u8>>>;

const KINDS: [(FsKind, u32, u32); 3] = [(FsKind::Fat16, 2, 8), (FsKind::Fat32, 1, 34), (FsKind::ExFat, 8, 32)];
const TODAY: Day = 20_811;

fn at(day: Day) -> Option<Moment> {
    Some(Moment { day, minute: 641 })
}

/// Does something on a volume; `None` if the power failed on the way.
fn on<R>(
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

async fn settle(f: &mut Folder<'_>, v: &mut Vol<'_>, now: Option<Moment>) {
    for _ in 0..20_000 {
        if f.step(v, now).await == Work::Idle && f.count_step(v).await == Work::Idle {
            return;
        }
    }
    panic!("it never comes to rest");
}

/// The folder and its trash on a card, as after a start.
fn with<R>(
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

async fn put(v: &mut Vol<'_>, path: &str, data: &[u8]) {
    let mut f = v.open(path, OpenMode::CreateNew).await.unwrap();
    let mut done = 0;
    while done < data.len() {
        done += v.write(&mut f, &data[done..]).await.unwrap();
    }
    v.close(f).await.unwrap();
}

fn state(disk: &SparseDisk) -> State {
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
fn owners(s: &State) -> State {
    s.iter().filter(|(k, _)| !k.starts_with("/.handos")).map(|(k, v)| (k.clone(), v.clone())).collect()
}

fn index_of(f: &Folder<'_>, name: &str) -> usize {
    (0..f.files()).find(|i| f.file(*i).unwrap().name == *name).unwrap_or_else(|| panic!("{name}"))
}

fn thrown(f: &Folder<'_>) -> Vec<(Waste, String)> {
    (0..f.trash().things()).map(|i| f.trash().get(i).unwrap()).map(|t| (t.what, t.title.as_str().into())).collect()
}

fn card((kind, cluster, mib): (FsKind, u32, u32)) -> SparseDisk {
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

#[test]
fn the_power_may_fail_at_any_write() {
    for kind in KINDS {
        let disk = card(kind);
        let first = owners(&state(&disk));
        for (folder, name) in [("", "Pier with a long name.bmp"), ("Walks", "b.txt"), ("Walks", "Old")] {
            let path = if folder.is_empty() { format!("/{name}") } else { format!("/{folder}/{name}") };
            let throw = |disk: &SparseDisk, writes| {
                with(disk, writes, at(TODAY), async |f, v| {
                    if !folder.is_empty() {
                        f.enter_folder(index_of(f, folder));
                        settle(f, v, at(TODAY)).await;
                    }
                    f.trash_file(index_of(f, name)).unwrap();
                    settle(f, v, at(TODAY)).await;
                })
                .1
            };
            let back = |disk: &SparseDisk, writes| {
                with(disk, writes, at(TODAY), async |f, v| {
                    let id = f.trash().get(0).unwrap().id;
                    assert!(f.restore_file(id));
                    settle(f, v, at(TODAY)).await;
                })
                .1
            };
            let gone: State =
                first.iter().filter(|(k, _)| !k.starts_with(&path)).map(|(k, v)| (k.clone(), v.clone())).collect();
            let whole = throw(&disk, None);
            assert_eq!(owners(&state(&whole.inner)), gone);
            let (mut here, mut there) = (0, 0);
            // Wherever it was cut, the next start finds it in one of the two
            // places, and nothing of it in the other.
            let mut check = |cut: FaultyDisk<SparseDisk>, what: &str| {
                let (list, d) = with(&cut.inner, None, at(TODAY), async |f, _| thrown(f));
                let now = state(&d.inner);
                if list.is_empty() {
                    here += 1;
                    assert_eq!(owners(&now), first, "{what}");
                    let left = now.keys().filter(|k| k.starts_with("/.handos/trash/")).count();
                    assert_eq!(left, 0, "{what}: {:?}", now.keys());
                    return;
                }
                there += 1;
                assert_eq!((list.len(), &*list[0].1), (1, name), "{what}");
                assert_eq!(owners(&now), gone, "{what}");
                assert_eq!(owners(&state(&back(&d.inner, None).inner)), first, "{what}");
            };
            for n in 0..whole.writes_done {
                check(throw(&disk, Some(n)), &format!("{kind:?} {name}: cut after {n}"));
            }
            let returned = back(&whole.inner, None);
            assert_eq!(owners(&state(&returned.inner)), first);
            for n in 0..returned.writes_done {
                check(back(&whole.inner, Some(n)), &format!("{kind:?} {name}: back, cut after {n}"));
            }
            assert!(here > 2 && there > 2, "{here} {there}");
        }
    }
}

#[test]
fn each_comes_back_by_its_own_id() {
    for kind in KINDS {
        let disk = card(kind);
        let first = owners(&state(&disk));
        let ((), d) = with(&disk, None, at(TODAY), async |f, v| {
            // Both before the card had time for the first.
            let one = f.trash_file(index_of(f, "keep.txt")).unwrap();
            let two = f.trash_file(index_of(f, "Walks")).unwrap();
            settle(f, v, at(TODAY)).await;
            assert_eq!(thrown(f), [(Waste::Folder, "Walks".into()), (Waste::File, "keep.txt".into())]);
            assert_eq!(f.trash().bytes(), 3005);
            assert_eq!(f.trash().get(0).unwrap().since, Some((at(TODAY).unwrap(), 30)));
            assert!(f.restore_file(one));
            assert_eq!(f.trash().things(), 1);
            settle(f, v, at(TODAY)).await;
            assert!(!f.restore_file(one), "only once");
            assert!(f.restore_file(two));
            settle(f, v, at(TODAY)).await;
            assert_eq!((thrown(f).len(), f.trash().bytes(), f.take_failed()), (0, 0, None));
            // Undo that is faster than the card.
            let id = f.trash_file(index_of(f, "keep.txt")).unwrap();
            assert!(f.restore_file(id));
            settle(f, v, at(TODAY)).await;
        });
        assert_eq!(owners(&state(&d.inner)), first);
    }
}

#[test]
fn a_taken_name_and_a_folder_that_is_gone() {
    for kind in KINDS {
        let ((), d) = with(&card(kind), None, at(TODAY), async |f, v| {
            let place = {
                f.enter_folder(index_of(f, "Walks"));
                settle(f, v, at(TODAY)).await;
                index_of(f, "b.txt")
            };
            let b = f.trash_file(place).unwrap();
            settle(f, v, at(TODAY)).await;
            put(v, "/Walks/B.TXT", b"another").await;
            assert!(f.restore_file(b));
            settle(f, v, at(TODAY)).await;
            assert_eq!(f.file(index_of(f, "b (2).txt")).unwrap().bytes, 1);
            let b = f.trash_file(index_of(f, "b (2).txt")).unwrap();
            f.leave_folder();
            settle(f, v, at(TODAY)).await;
            let walks = f.trash_file(index_of(f, "Walks")).unwrap();
            settle(f, v, at(TODAY)).await;
            assert!(f.restore_file(b));
            settle(f, v, at(TODAY)).await;
            assert!(f.restore_file(walks));
            settle(f, v, at(TODAY)).await;
        });
        let s = state(&d.inner);
        let has = |p: &str| s.get(p).cloned().flatten().unwrap_or_else(|| panic!("{p}: {:?}", s.keys()));
        assert_eq!(has("/Walks/b (2).txt"), b"b");
        assert_eq!(has("/Walks (2)/B.TXT"), b"another");
        assert_eq!(has("/Walks (2)/Old/a.txt").len(), 3000);

        // A file has the name of the folder now.
        let ((), d) = with(&card(kind), None, at(TODAY), async |f, v| {
            f.enter_folder(index_of(f, "Walks"));
            settle(f, v, at(TODAY)).await;
            let b = f.trash_file(index_of(f, "b.txt")).unwrap();
            f.leave_folder();
            settle(f, v, at(TODAY)).await;
            f.trash_file(index_of(f, "Walks")).unwrap();
            settle(f, v, at(TODAY)).await;
            put(v, "/Walks", b"a file").await;
            assert!(f.restore_file(b));
            settle(f, v, at(TODAY)).await;
        });
        let s = state(&d.inner);
        assert_eq!((s["/b.txt"].as_deref(), s["/Walks"].as_deref()), (Some(&b"b"[..]), Some(&b"a file"[..])));
    }
}

#[test]
fn a_full_card_says_so_and_deletes_nothing() {
    for kind in KINDS {
        let disk = card(kind);
        let mut done = 0;
        for spare in 0..12 {
            // All but a few clusters are taken.
            let ((), full) = on(&disk, None, async |v| {
                let size = u64::from(v.cluster_size());
                let mut f = v.open("/fill", OpenMode::CreateNew).await.unwrap();
                let mut left = v.free_bytes().await.unwrap() - spare * size;
                let block = vec![1; 64 * 1024];
                while left > 0 {
                    let n = left.min(block.len() as u64) as usize;
                    left -= v.write(&mut f, &block[..n]).await.unwrap() as u64;
                }
                v.close(f).await.unwrap();
            });
            let first = owners(&state(&full.inner));
            let (failed, d) = with(&full.inner, None, at(TODAY), async |f, v| {
                f.trash_file(index_of(f, "keep.txt")).unwrap();
                settle(f, v, at(TODAY)).await;
                assert_eq!(f.folder_state(), FolderState::Ready);
                (f.take_failed(), thrown(f).len())
            });
            let now = state(&d.inner);
            if failed.1 == 1 {
                done += 1;
                assert_eq!((failed.0, owners(&now).contains_key("/keep.txt")), (None, false));
            } else {
                assert_eq!((failed.0, owners(&now)), (Some(true), first), "{kind:?} with {spare}");
                let left: Vec<_> = now.keys().filter(|k| k.starts_with("/.handos/trash/")).collect();
                assert!(left.is_empty(), "{left:?}");
            }
        }
        assert!((1..12).contains(&done), "{kind:?}: {done}");
    }
}

#[test]
fn after_thirty_days_or_when_emptied() {
    for kind in KINDS {
        let ((), d) = with(&card(kind), None, at(TODAY), async |f, v| {
            f.trash_file(index_of(f, "Walks")).unwrap();
            settle(f, v, at(TODAY)).await;
        });
        let count = |day| with(&d.inner, None, day, async |f, _| f.trash().get(0).map(|t| t.since.unwrap().1));
        assert_eq!(count(at(TODAY + 30)).0, Some(0));
        // A clock that is wrong, or none at all, deletes nothing.
        assert_eq!([count(at(TODAY - 400)).0, count(None).0], [Some(30), Some(30)]);
        let (left, d2) = count(at(TODAY + 31));
        assert_eq!(left, None);
        assert!(!state(&d2.inner).keys().any(|k| k.starts_with("/.handos/trash/")));
        // Also while it is switched on.
        with(&d.inner, None, at(TODAY + 30), async |f, v| {
            settle(f, v, at(TODAY + 31)).await;
            assert_eq!(f.trash().things(), 0);
        });

        let ((), d) = with(&d.inner, None, at(TODAY), async |f, v| {
            f.trash_file(index_of(f, "keep.txt")).unwrap();
            f.trash_file(index_of(f, "Pier with a long name.bmp")).unwrap();
            settle(f, v, at(TODAY)).await;
            let t = f.trash().get(1).unwrap();
            assert_eq!((f.trash().things(), t.what, &*t.title), (3, Waste::File, "keep.txt"));
            assert!(f.trash_mut().drop_for_good(t.id));
            assert_eq!(f.trash().things(), 2);
            settle(f, v, at(TODAY)).await;
            assert_eq!(f.trash().things(), 2);
            assert!(f.trash_mut().empty());
            assert_eq!(f.trash().things(), 0);
            settle(f, v, at(TODAY)).await;
            assert_eq!((f.trash().things(), f.trash().bytes()), (0, 0));
        });
        let s = state(&d.inner);
        assert_eq!(s.keys().collect::<Vec<_>>(), ["/.handos"]);
    }
}

#[test]
fn what_a_stranger_put_there_does_no_harm() {
    for kind in KINDS {
        let ((), d) = on(&card(kind), None, async |v| {
            for d in ["", "/0", "/01", "/abc", "/7", "/8", "/9", "/10", "/16777215", "/99999999999"] {
                if d.is_empty() {
                    v.create_dir("/.handos").await.unwrap();
                }
                v.create_dir(&format!("/.handos/trash{d}")).await.unwrap();
            }
            for (path, text) in [
                ("0/x", ""),
                ("01/x", ""),
                ("abc/x", ""),
                ("5", "loose"),
                // Two things in one, and a path out of the card.
                ("7/one.mp3", "1"),
                ("7/two.mp3", "2"),
                ("7.was", "HandOS trash 1\n/../../etc\n2026-12-24 10:41\n"),
                // Over what is ours.
                ("8/rename.jnl", "8"),
                ("8.was", "HandOS trash 1\n/.handos/rename.jnl\n2026-99-99 10:41\n"),
                // No text at all, and one that is far too long.
                ("9/9", "9"),
                ("16777215/big", ""),
                ("16777215.was", &"x".repeat(5000)),
                // Without a thing.
                ("11.was", "HandOS trash 1\n/a\n-\n"),
            ] {
                put(v, &format!("/.handos/trash/{path}"), text.as_bytes()).await;
            }
        });
        let ((), d) = with(&d.inner, None, at(TODAY), async |f, v| {
            let mut all = thrown(f);
            all.sort_by(|a, b| a.1.cmp(&b.1));
            let names: Vec<_> = all.iter().map(|t| &*t.1).collect();
            assert_eq!(names, ["9", "big", "one.mp3", "rename.jnl"]);
            assert_eq!(all[2].0, Waste::Song);
            assert_eq!((0..4).filter(|i| f.trash().get(*i).unwrap().since.is_some()).count(), 1);
            // A number of its own, although 5, 7 and the very last are taken.
            let id = f.trash_file(index_of(f, "keep.txt")).unwrap();
            settle(f, v, at(TODAY)).await;
            assert_eq!((f.take_failed(), f.trash().things()), (None, 5));
            assert!(f.restore_file(id));
            for _ in 0..5 {
                while let Some(t) = f.trash().get(0) {
                    assert!(f.restore_file(t.id));
                    settle(f, v, at(TODAY)).await;
                }
            }
        });
        let s = state(&d.inner);
        let o = owners(&s);
        for (path, text) in
            [("/one.mp3", "1"), ("/two.mp3", "2"), ("/rename.jnl", "8"), ("/9", "9"), ("/keep.txt", "keep")]
        {
            assert_eq!(o.get(path).cloned().flatten().as_deref(), Some(text.as_bytes()), "{path}: {:?}", o.keys());
        }
        // Not ours, so not touched.
        assert!(["0/x", "01/x", "abc/x", "5"].iter().all(|p| s.contains_key(&format!("/.handos/trash/{p}"))));
        assert!(!s.contains_key("/.handos/trash/11.was") && !s.contains_key("/.handos/trash/10"));
    }
}

#[test]
fn more_than_the_list_has_room_for() {
    let ((), d) = on(&card(KINDS[2]), None, async |v| {
        v.create_dir("/.handos").await.unwrap();
        v.create_dir("/.handos/trash").await.unwrap();
        for i in 1..=80 {
            v.create_dir(&format!("/.handos/trash/{i}")).await.unwrap();
            put(v, &format!("/.handos/trash/{i}/f{i}"), b"").await;
            let text = format!("HandOS trash 1\n/f{i}\n2026-12-{:02} 10:41\n", 1 + i % 25);
            put(v, &format!("/.handos/trash/{i}.was"), text.as_bytes()).await;
        }
    });
    let ((), d) = with(&d.inner, None, at(TODAY), async |f, v| {
        assert_eq!(f.trash().things(), 64);
        let days: Vec<_> = (0..64).map(|i| f.trash().get(i).unwrap().since.unwrap().0.day).collect();
        assert!(days.is_sorted_by(|a, b| a >= b));
        // The older ones follow.
        for _ in 0..20 {
            let id = f.trash().get(0).unwrap().id;
            assert!(f.trash_mut().drop_for_good(id));
            settle(f, v, at(TODAY)).await;
        }
        assert_eq!(f.trash().things(), 60);
    });
    let ((), d) = with(&d.inner, None, at(TODAY + 40), async |f, _| assert_eq!(f.trash().things(), 0));
    assert_eq!(state(&d.inner).keys().filter(|k| k.starts_with("/.handos/trash/")).count(), 0);
}

#[test]
fn an_id_belongs_to_its_card() {
    let (one, two) = (card(KINDS[0]), card(KINDS[2]));
    let mut rows = Box::new(Rows::new());
    let mut f = Folder::new(&mut rows, &[]);
    let mut ids = Vec::new();
    for disk in [&one, &two] {
        f.set_card(true);
        on(disk, None, async |v| {
            settle(&mut f, v, at(TODAY)).await;
            let id = f.trash_file(index_of(&f, "keep.txt")).unwrap();
            settle(&mut f, v, at(TODAY)).await;
            assert!(ids.iter().all(|old| !f.restore_file(*old)));
            ids.push(id);
        });
    }
    f.set_card(false);
    assert!(!f.restore_file(ids[1]));
    assert_eq!((f.trash().things(), f.trash_in("", 0, "keep.txt")), (0, None));
}

/// Whoever waits for it holds it on the stack of the interface.
#[test]
fn a_step_on_the_card_is_small() {
    let (mut rows, mut cache) = (Box::new(Rows::new()), [CacheSlot::EMPTY; 8]);
    let mut f = Folder::new(&mut rows, &[]);
    let mut v = block_on(Volume::mount(card(KINDS[0]), &mut cache, MountOptions::default())).unwrap();
    let step = size_of_val(&f.step(&mut v, None));
    // Most of it is `rename` in `hand-fs`.
    assert!(step <= 3500, "{step}");
}

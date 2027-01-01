//! What is deleted on the card: into the trash and out of it, with the power
//! cut at every write, on full cards and on those of a stranger.

mod disk;

use disk::*;
use hand_apps::services::{CardFault, Files, FolderState, Waste};
use hand_fs::host::{FaultyDisk, SparseDisk, block_on};
use hand_fs::{CacheSlot, FsKind, MountOptions, OpenMode, Volume};
use hand_system::Work;
use hand_system::folder::{Folder, Rows};
use hand_system::listing::NextList;

fn thrown(f: &Folder<'_>) -> Vec<(Waste, String)> {
    (0..f.trash().things()).map(|i| f.trash().get(i).unwrap()).map(|t| (t.what, t.title.as_str().into())).collect()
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

/// The marks of a recording lie in a file beside it. They go with it and come
/// back with it, under its new name if it gets one.
#[test]
fn the_marks_go_with_their_recording() {
    go_with_marks(hand_recorder::name::FOLDER);
    // Its owner has moved it.
    go_with_marks("/Away");
}

fn go_with_marks(folder: &str) {
    let (sound, marks) = (format!("{folder}/Talk.wav"), format!("{folder}/Talk.marks.txt"));
    let ((), d) = on(&card(KINDS[1]), None, async |v| {
        v.create_dir(folder).await.unwrap();
        put(v, &sound, &[1; 2000]).await;
        put(v, &marks, b"0:07\n").await;
    });
    let disk = d.inner.freeze();
    let first = owners(&state(&disk));
    let throw = |disk: &SparseDisk, writes| {
        with(disk, writes, at(TODAY), async |f, v| {
            f.enter_folder(index_of(f, &folder[1..]));
            settle(f, v, at(TODAY)).await;
            f.trash_file(index_of(f, "Talk.wav")).unwrap();
            settle(f, v, at(TODAY)).await;
        })
        .1
    };
    let back = |disk: &SparseDisk, writes| {
        with(disk, writes, at(TODAY), async |f, v| {
            if let Some(t) = f.trash().get(0) {
                f.restore_file(t.id);
            }
            settle(f, v, at(TODAY)).await;
        })
        .1
    };
    let gone = throw(&disk, None);
    let now = owners(&state(&gone.inner));
    assert!(!now.contains_key(&sound) && !now.contains_key(&marks), "{:?}", now.keys());
    let returned = back(&gone.inner, None);
    assert_eq!(owners(&state(&returned.inner)), first);
    for n in 0..gone.writes_done {
        assert_eq!(owners(&state(&back(&throw(&disk, Some(n)).inner, None).inner)), first, "cut after {n}");
    }
    for n in 0..returned.writes_done {
        let cut = back(&gone.inner, Some(n));
        assert_eq!(owners(&state(&back(&cut.inner, None).inner)), first, "back, cut after {n}");
    }

    // Marks that belong to nothing any more are not replaced.
    let ((), other) = on(&gone.inner, None, async |v| put(v, &marks, b"other").await);
    let now = state(&back(&other.inner, None).inner);
    let there = |name: &str| now.get(&format!("{folder}/{name}")).cloned().flatten().unwrap_or_default();
    assert_eq!((there("Talk.marks.txt"), there("Talk (2).marks.txt")), (b"other".to_vec(), b"0:07\n".to_vec()));
    assert_eq!(there("Talk (2).wav"), [1; 2000]);

    // Its place is taken, by one with marks of its own.
    let ((), other) = on(&gone.inner, None, async |v| {
        put(v, &sound, b"other").await;
        put(v, &marks, b"0:01\n").await;
    });
    let now = state(&back(&other.inner, None).inner);
    let there = |name: &str| now.get(&format!("{folder}/{name}")).cloned().flatten().unwrap_or_default();
    assert_eq!((there("Talk.wav"), there("Talk.marks.txt")), (b"other".to_vec(), b"0:01\n".to_vec()));
    assert_eq!((there("Talk (2).wav"), there("Talk (2).marks.txt")), (vec![1; 2000], b"0:07\n".to_vec()));

    // Deleted for good, nothing is left of either.
    let ((), d) = with(&gone.inner, None, at(TODAY), async |f, v| {
        let id = f.trash().get(0).unwrap().id;
        assert!(f.trash_mut().drop_for_good(id));
        settle(f, v, at(TODAY)).await;
    });
    let left = state(&d.inner);
    assert!(!left.keys().any(|k| k.starts_with("/.handos/trash/")), "{:?}", left.keys());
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
                (f.take_failed(), thrown(f).len(), f.card_fault())
            });
            let now = state(&d.inner);
            if failed.1 == 1 {
                done += 1;
                assert_eq!((failed.0, owners(&now).contains_key("/keep.txt")), (None, false));
            } else {
                assert_eq!((failed.0, owners(&now)), (Some(true), first), "{kind:?} with {spare}");
                let left: Vec<_> = now.keys().filter(|k| k.starts_with("/.handos/trash/")).collect();
                assert!(left.is_empty(), "{left:?}");
                assert_eq!(failed.2, Some(CardFault::NoTrash("keep.txt".into())));
            }
        }
        assert!((1..12).contains(&done), "{kind:?}: {done}");
    }
}

#[test]
fn on_a_full_card_things_can_go_for_good() {
    for kind in KINDS {
        let ((), full) = on(&card(kind), None, async |v| {
            put(v, "/take.wav", b"sound").await;
            put(v, "/take.marks.txt", b"marks").await;
            let mut f = v.open("/fill", OpenMode::CreateNew).await.unwrap();
            let mut left = v.free_bytes().await.unwrap();
            let block = vec![1; 64 * 1024];
            while left > 0 {
                let n = left.min(block.len() as u64) as usize;
                left -= v.write(&mut f, &block[..n]).await.unwrap() as u64;
            }
            v.close(f).await.unwrap();
        });
        let first = owners(&state(&full.inner));
        let mut gone = first.clone();
        for name in ["take.wav", "Walks"] {
            let (_, d) = with(&full.inner, None, at(TODAY), async |f, v| {
                assert!(!f.delete_for_good(), "nobody has asked");
                f.trash_file(index_of(f, name)).unwrap();
                settle(f, v, at(TODAY)).await;
                assert_eq!((f.take_failed(), f.card_fault()), (Some(true), Some(CardFault::NoTrash(name.into()))));
                assert_eq!(f.card_fault(), None, "said once");
                assert!(f.delete_for_good() && !f.delete_for_good());
                settle(f, v, at(TODAY)).await;
                assert_eq!((f.take_failed(), thrown(f).len()), (None, 0));
                assert!((0..f.files()).all(|i| f.file(i).unwrap().name != *name));
            });
            gone = first.clone();
            gone.retain(|k, _| !k.starts_with(&format!("/{}", name.trim_end_matches("wav"))));
            assert_eq!(owners(&state(&d.inner)), gone, "{kind:?} {name}");
        }
        assert!(gone.len() < first.len());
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

/// It is looked at after each start, so it may not take long, whatever it is.
#[test]
fn a_folder_of_deleted_entries_holds_nobody_up() {
    for kind in KINDS {
        let ((), d) = on(&card(kind), None, async |v| {
            for d in ["/.handos", "/.handos/trash", "/.handos/trash/3", "/.handos/trash/4"] {
                v.create_dir(d).await.unwrap();
            }
            for i in 0..1500 {
                put(v, &format!("/.handos/trash/3/a rather long name {i}"), b"").await;
            }
            put(v, "/.handos/trash/3/late", b"late").await;
            for i in 0..1500 {
                v.remove(&format!("/.handos/trash/3/a rather long name {i}")).await.unwrap();
            }
            put(v, "/.handos/trash/4/x", b"x").await;
        });
        let mut rows = Box::new(Rows::new());
        let (mut slots, mut next) = (slots(), NextList::new());
        next.set_slots(&mut slots);
        let mut f = Folder::new(&mut rows, &[]);
        f.set_card(true);
        on(&d.inner, None, async |v| {
            let mut longest = 0;
            for _ in 0..500 {
                let before = v.dir_steps();
                f.step(v, &mut next, at(TODAY)).await;
                longest = longest.max(v.dir_steps() - before);
            }
            assert!(longest < 1300, "{kind:?}: {longest} entries in a step");
            // What we put there stands at the beginning. That one is not ours, and stays.
            assert_eq!(thrown(&f), [(Waste::File, "x".into())]);
            assert!(v.exists("/.handos/trash/3/late").await.unwrap());
        });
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

/// A file of many clusters goes in short steps, by each of the ways on which something goes for good, and the page can say
/// that it takes a while. In one go the interface stood still, and the card was given up after 5 s.
#[test]
fn a_long_file_goes_in_short_steps() {
    let long = [(FsKind::Fat32, 1, 64), (FsKind::ExFat, 1, 64)];
    for kind in long {
        let ((), disk) = on(&card(kind), None, async |v| {
            v.create_dir("/Long").await.unwrap();
            put(v, "/Long/a.bin", &vec![1; 12_000_000]).await;
            put(v, "/Long/b", b"b").await;
            // Now it is not in one piece.
            let mut f = v.open("/Long/a.bin", OpenMode::ReadWrite).await.unwrap();
            f.set_position(f.size());
            v.write(&mut f, &vec![1; 1_000_000]).await.unwrap();
            v.close(f).await.unwrap();
        });
        for way in ["drop", "empty", "old", "full card"] {
            let ((), disk) = on(&disk.inner, None, async |v| {
                if way == "full card" {
                    let mut f = v.open("/fill", OpenMode::CreateNew).await.unwrap();
                    let room = v.free_bytes().await.unwrap();
                    v.write(&mut f, &vec![1; room as usize]).await.unwrap();
                    v.close(f).await.unwrap();
                }
            });
            let first = owners(&state(&disk.inner));
            let (said, d) = with(&disk.inner, None, at(TODAY), async |f, v| {
                let mut now = at(TODAY);
                f.trash_file(index_of(f, "Long")).unwrap();
                settle(f, v, now).await;
                match way {
                    "full card" => assert!(f.delete_for_good()),
                    "drop" => {
                        let id = f.trash().get(0).unwrap().id;
                        assert!(f.trash_mut().drop_for_good(id));
                    }
                    "empty" => assert!(f.trash_mut().empty()),
                    "old" => now = at(TODAY + 31),
                    _ => {}
                }
                let (mut slots, mut next, mut said, mut most) = (slots(), NextList::new(), 0, 0);
                next.set_slots(&mut slots);
                loop {
                    let before = v.device().writes_done;
                    let work = f.step(v, &mut next, now).await;
                    most = most.max(v.device().writes_done - before);
                    if f.is_deleting() {
                        // Another folder is listed meanwhile.
                        if f.folder().ends_with("Walks") {
                            said += 1;
                        } else {
                            f.enter_folder(index_of(f, "Walks"));
                        }
                    }
                    if work == Work::Idle {
                        break;
                    }
                }
                assert!(most <= 40, "{kind:?} {way}: {most} writes in one step");
                assert!(!f.is_deleting());
                said
            });
            assert!(said > 0, "{kind:?} {way}: nobody was told");
            let mut rest = first.clone();
            rest.retain(|k, _| !k.starts_with("/Long"));
            assert_eq!(owners(&state(&d.inner)), rest, "{kind:?} {way}");
        }
    }
}

/// Whoever waits for it holds it on the stack of the interface.
#[test]
fn a_step_on_the_card_is_small() {
    let (mut rows, mut cache) = (Box::new(Rows::new()), [CacheSlot::EMPTY; 8]);
    let mut f = Folder::new(&mut rows, &[]);
    let mut v = block_on(Volume::mount(card(KINDS[0]), &mut cache, MountOptions::default())).unwrap();
    let step = size_of_val(&f.step(&mut v, &mut NextList::new(), None));
    // Most of it is `rename` in `hand-fs`.
    assert!(step <= 3500, "{step}");
}

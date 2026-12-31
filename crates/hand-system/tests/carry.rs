//! Copy, move, rename and new folders on the card, with the power cut at
//! every write: no other file is harmed, and no half one is left.

mod disk;

use disk::*;
use hand_apps::services::{CardFault, Errand, Files, FolderState, NameFault, Trouble};
use hand_fs::OpenMode;
use hand_fs::host::{FaultyDisk, SparseDisk};
use hand_system::Work;
use hand_system::folder::Folder;
use hand_system::listing::NextList;

async fn go(f: &mut Folder<'_>, v: &mut Vol<'_>, path: &[&str]) {
    while f.leave_folder() {
        settle(f, v, at(TODAY)).await;
    }
    for name in path {
        f.enter_folder(index_of(f, name));
        settle(f, v, at(TODAY)).await;
    }
}

/// Brings `name` from one folder into another.
fn bring(
    disk: &SparseDisk,
    writes: Option<u64>,
    from: &[&str],
    name: &str,
    to: &[&str],
    copy: bool,
) -> FaultyDisk<SparseDisk> {
    with(disk, writes, at(TODAY), async |f, v| {
        go(f, v, from).await;
        assert!(f.pick_up(index_of(f, name), copy));
        go(f, v, to).await;
        assert!(f.put_down());
        settle(f, v, at(TODAY)).await;
    })
    .1
}

/// The files of `s` with those under `from` also, or only, under `to`.
fn brought(s: &State, from: &str, to: &str, copy: bool) -> State {
    let mut all = s.clone();
    for (k, v) in s {
        if let Some(rest) = k.strip_prefix(from).filter(|r| r.is_empty() || r.starts_with('/')) {
            if !copy {
                all.remove(k);
            }
            all.insert(format!("{to}{rest}"), v.clone());
        }
    }
    all
}

#[test]
fn the_power_may_fail_at_any_write() {
    let long = "Pier with a long name.bmp";
    for kind in KINDS {
        let disk = card(kind);
        let first = owners(&state(&disk));
        let ways: [(&[&str], &str, &[&str], String); 3] = [
            (&[], long, &["Walks"], format!("/Walks/{long}")),
            (&["Walks"], "b.txt", &[], "/b.txt".into()),
            (&["Walks"], "Old", &[], "/Old".into()),
        ];
        for (from, name, to, new) in ways {
            for copy in [false, true] {
                let old: String = from.iter().chain([&name]).map(|p| format!("/{p}")).collect();
                let whole = bring(&disk, None, from, name, to, copy);
                let there = brought(&first, &old, &new, copy);
                assert_eq!(owners(&state(&whole.inner)), there);
                let (mut before, mut after) = (0, 0);
                for n in 0..whole.writes_done {
                    let cut = bring(&disk, Some(n), from, name, to, copy);
                    // The next start clears away what is left.
                    let ((), d) = with(&cut.inner, None, at(TODAY), async |_, _| ());
                    let now = state(&d.inner);
                    let what = format!("{kind:?} {name} copy {copy}: cut after {n}");
                    if owners(&now) == first {
                        before += 1;
                    } else {
                        after += 1;
                        assert_eq!(owners(&now), there, "{what}");
                    }
                    assert!(!now.keys().any(|k| k.starts_with("/.handos/copy")), "{what}: {:?}", now.keys());
                }
                assert!(before > 2 && after > 0, "{kind:?} {name} {copy}: {before} {after}");
            }
        }
    }
}

#[test]
fn a_taken_name_gets_a_number_and_nothing_is_replaced() {
    for kind in KINDS {
        let disk = card(kind);
        let first = owners(&state(&disk));
        // A copy beside itself.
        let twice = bring(&disk, None, &["Walks"], "b.txt", &["Walks"], true);
        assert_eq!(owners(&state(&twice.inner)), brought(&first, "/Walks/b.txt", "/Walks/b (2).txt", true));
        // Moved to where it is.
        let same = bring(&disk, None, &["Walks"], "Old", &["Walks"], false);
        assert_eq!(owners(&state(&same.inner)), first);
        // A folder into itself: as a copy only.
        let (put, d) = with(&disk, None, at(TODAY), async |f, v| {
            f.pick_up(index_of(f, "Walks"), false);
            go(f, v, &["Walks", "Old"]).await;
            let put = (f.fits_here(), f.put_down());
            f.let_go();
            settle(f, v, at(TODAY)).await;
            put
        });
        assert_eq!((put, owners(&state(&d.inner))), ((false, false), first.clone()));
        let inside = bring(&disk, None, &[], "Walks", &["Walks", "Old"], true);
        assert_eq!(owners(&state(&inside.inner)), brought(&first, "/Walks", "/Walks/Old/Walks", true));
    }
}

#[test]
fn a_name_is_changed_and_a_folder_made() {
    for kind in KINDS {
        let disk = card(kind);
        let first = owners(&state(&disk));
        let long = format!("{}.epub", "n".repeat(90));
        let ((), d) = with(&disk, None, at(TODAY), async |f, v| {
            put(v, &format!("/{long}"), b"book").await;
            f.look_in_folder();
            settle(f, v, at(TODAY)).await;
            let keep = index_of(f, "keep.txt");
            for bad in ["", " ", "a/b", "a\\b", "what?", ".hidden", "end.", "a\nb", ".."] {
                assert_eq!(f.rename_file(keep, bad), Err(NameFault::Bad), "{bad:?}");
                assert_eq!(f.make_folder(bad), Err(NameFault::Bad), "{bad:?}");
            }
            for taken in ["walks", "PIER with a long name.bmp"] {
                assert_eq!(f.rename_file(keep, taken), Err(NameFault::Taken));
                assert_eq!(f.make_folder(taken), Err(NameFault::Taken));
            }
            assert_eq!(f.make_folder("keep.txt"), Err(NameFault::Taken));
            // Only its letters.
            assert_eq!(f.rename_file(keep, "Keep.txt"), Ok(()));
            assert_eq!(f.make_folder("Two"), Err(NameFault::Busy));
            settle(f, v, at(TODAY)).await;
            assert_eq!(f.folder_opened().1, index_of(f, "Keep.txt"));
            f.rename_file(index_of(f, "Walks"), "Wege").unwrap();
            settle(f, v, at(TODAY)).await;
            f.make_folder("Two").unwrap();
            settle(f, v, at(TODAY)).await;
            assert_eq!((f.folder_opened().1, f.file(0).unwrap().name.as_str()), (0, "Two"));
            // Of a long name the owner sees the beginning and the ending.
            f.rename_file(index_of(f, &format!("{}….epub", &long[..56])), "Short.epub").unwrap();
            settle(f, v, at(TODAY)).await;
            assert_eq!((f.take_failed(), f.folder_state()), (None, FolderState::Ready));
        });
        let mut want = brought(&brought(&first, "/keep.txt", "/Keep.txt", false), "/Walks", "/Wege", false);
        want.insert("/Two".into(), None);
        want.insert("/Short.epub".into(), Some(b"book".to_vec()));
        assert_eq!(owners(&state(&d.inner)), want);
    }
}

/// A copy takes long: one goes on with the files meanwhile, or stops it.
#[test]
fn others_go_first_while_something_is_copied() {
    for kind in KINDS {
        let ((), disk) = on(&card(kind), None, async |v| put(v, "/big", &vec![5; 1 << 20]).await);
        let disk = disk.inner.freeze();
        let first = owners(&state(&disk));
        for stop in [false, true] {
            let ((), d) = with(&disk, None, at(TODAY), async |f, v| {
                f.pick_up(index_of(f, "big"), true);
                go(f, v, &["Walks"]).await;
                assert!(f.carried().is_some_and(|c| c.done.is_none()) && f.put_down());
                for _ in 0..50 {
                    assert_ne!(f.copy_step(v).await, Work::Idle);
                }
                assert!(f.carried().is_some_and(|c| c.done.is_some()));
                assert!(!f.pick_up(0, true) && !f.put_down(), "one at a time");
                // It is deleted for good only when its copy is done.
                f.leave_folder();
                let (mut slots, mut next) = (slots(), NextList::new());
                next.set_slots(&mut slots);
                while f.step(v, &mut next, at(TODAY)).await != Work::Idle {}
                f.trash_file(index_of(f, "big")).unwrap();
                while f.step(v, &mut next, at(TODAY)).await != Work::Idle {}
                f.trash_mut().empty();
                while f.step(v, &mut next, at(TODAY)).await != Work::Idle {}
                if stop {
                    f.let_go();
                    assert_eq!(f.carried(), None);
                }
                settle(f, v, at(TODAY)).await;
                assert_eq!((f.carried(), f.take_failed(), f.trash().things()), (None, None, 0));
            });
            let mut want = brought(&first, "/big", "/Walks/big", false);
            if stop {
                want.remove("/Walks/big");
            }
            let now = state(&d.inner);
            assert!(owners(&now) == want, "{:?}", now.keys());
            assert!(!now.keys().any(|k| k.starts_with("/.handos/copy/")), "{:?}", now.keys());
        }
    }
}

#[test]
fn a_full_card_says_so_and_has_no_half_file() {
    for kind in KINDS {
        let (free, disk) = on(&card(kind), None, async |v| {
            put(v, "/big", &vec![5; 1 << 20]).await;
            let mut f = v.open("/fill", OpenMode::CreateNew).await.unwrap();
            let mut left = v.free_bytes().await.unwrap() - (600 << 10);
            let block = vec![1; 64 * 1024];
            while left > 0 {
                let n = left.min(block.len() as u64) as usize;
                left -= v.write(&mut f, &block[..n]).await.unwrap() as u64;
            }
            v.close(f).await.unwrap();
            v.free_bytes().await.unwrap()
        });
        let disk = disk.inner.freeze();
        let first = owners(&state(&disk));
        let (after, d) = with(&disk, None, at(TODAY), async |f, v| {
            f.pick_up(index_of(f, "big"), true);
            go(f, v, &["Walks"]).await;
            f.put_down();
            settle(f, v, at(TODAY)).await;
            assert_eq!((f.take_failed(), f.carried()), (Some(true), None));
            assert_eq!(f.card_fault(), Some(CardFault::NotDone(Errand::Copy, "big".into(), Trouble::Full)));
            v.free_bytes().await.unwrap()
        });
        assert_eq!(owners(&state(&d.inner)), first);
        // All of it is free again, but for the system's own folder.
        assert!(free - after <= 3 * (32 << 10), "{kind:?}: {free} {after}");
    }
}

/// The marks of a recording lie beside it. Wherever it goes, they go along;
/// after a cut the next start sees to that.
#[test]
fn a_recording_takes_its_marks_along() {
    for kind in KINDS {
        let ((), disk) = on(&card(kind), None, async |v| {
            v.create_dir("/Recordings").await.unwrap();
            put(v, "/Recordings/Talk.wav", &[1; 2000]).await;
            put(v, "/Recordings/Talk.marks.txt", b"0:07\n").await;
        });
        let disk = disk.inner.freeze();
        let first = owners(&state(&disk));
        let both = |s: &State, to: &str, copy: bool| {
            let s = brought(s, "/Recordings/Talk.wav", &format!("{to}.wav"), copy);
            brought(&s, "/Recordings/Talk.marks.txt", &format!("{to}.marks.txt"), copy)
        };
        let rename = |disk: &SparseDisk, writes, new: &str| {
            with(disk, writes, at(TODAY), async |f, v| {
                go(f, v, &["Recordings"]).await;
                assert_eq!(f.rename_file(index_of(f, "Talk.wav"), new), Ok(()));
                settle(f, v, at(TODAY)).await;
            })
            .1
        };
        type Way<'a> = (&'a str, State, &'a dyn Fn(&SparseDisk, Option<u64>) -> FaultyDisk<SparseDisk>);
        let ways: [Way<'_>; 3] = [
            ("move", both(&first, "/Walks/Talk", false), &|d, n| {
                bring(d, n, &["Recordings"], "Talk.wav", &["Walks"], false)
            }),
            ("copy", both(&first, "/Walks/Talk", true), &|d, n| {
                bring(d, n, &["Recordings"], "Talk.wav", &["Walks"], true)
            }),
            ("rename", both(&first, "/Recordings/Ida", false), &|d, n| rename(d, n, "Ida.wav")),
        ];
        for (what, there, act) in ways {
            let whole = act(&disk, None);
            assert_eq!(owners(&state(&whole.inner)), there, "{kind:?} {what}");
            let (mut before, mut after) = (0, 0);
            for n in 0..whole.writes_done {
                let cut = act(&disk, Some(n));
                let ((), d) = with(&cut.inner, None, at(TODAY), async |_, _| ());
                let now = state(&d.inner);
                if owners(&now) == first {
                    before += 1;
                } else {
                    after += 1;
                    assert_eq!(owners(&now), there, "{kind:?} {what}: cut after {n}");
                }
                let left = |k: &String| k.starts_with("/.handos/copy") || k.starts_with("/.handos/marks");
                assert!(!now.keys().any(left), "{kind:?} {what}: cut after {n}: {:?}", now.keys());
            }
            assert!(before > 2 && after > 1, "{kind:?} {what}: {before} {after}");
        }
        // Only the ending, or only the size of a letter.
        let now = owners(&state(&rename(&disk, None, "Talk.ogg").inner));
        assert_eq!(now, brought(&first, "/Recordings/Talk.wav", "/Recordings/Talk.ogg", false));
        assert_eq!(owners(&state(&rename(&disk, None, "talk.wav").inner)), both(&first, "/Recordings/talk", false));

        // Marks that belong to nothing any more are not replaced.
        let ((), other) = on(&disk, None, async |v| {
            put(v, "/Walks/Talk.marks.txt", b"other").await;
            put(v, "/Recordings/Ida.marks.txt", b"other").await;
        });
        let other = other.inner.freeze();
        let first = owners(&state(&other));
        for copy in [false, true] {
            let now = bring(&other, None, &["Recordings"], "Talk.wav", &["Walks"], copy);
            assert_eq!(owners(&state(&now.inner)), both(&first, "/Walks/Talk (2)", copy));
        }
        assert_eq!(owners(&state(&rename(&other, None, "Ida.wav").inner)), first);
    }
}

/// Whoever writes on the card may write that note too.
#[test]
fn a_strange_note_about_marks_moves_nothing() {
    let ((), disk) = on(&card(KINDS[1]), None, async |v| {
        put(v, "/Talk.wav", b"new").await;
        put(v, "/Walks/Old.marks.txt", b"0:07\n").await;
    });
    let first = owners(&state(&disk.inner));
    let (old, new) = ("/Walks/Old.wav", "/Talk.wav");
    let head = "HandOS marks 1";
    for text in [
        format!("{head}\n{old}\n{new}\n"),
        format!("{head}\n{old}\n{new}\nen"),
        format!("{head}\n/Walks/../Walks/Old.wav\n{new}\nend\n"),
        format!("{head}\n{old}\n/.handos/x.wav\nend\n"),
        format!("{head}\n{old}\n/Gone.wav\nend\n"),
        "x".repeat(5000),
    ] {
        let ((), d) = on(&disk.inner, None, async |v| {
            v.create_dir("/.handos").await.unwrap();
            put(v, "/.handos/marks.was", text.as_bytes()).await;
        });
        let ((), d) = with(&d.inner, None, at(TODAY), async |_, _| ());
        let now = state(&d.inner);
        assert_eq!(owners(&now), first, "{text:.60}");
        assert!(!now.contains_key("/.handos/marks.was"));
    }
}

/// What fails is said with its name and the reason.
#[test]
fn what_was_not_done_is_told() {
    for kind in KINDS {
        let (_, _) = with(&card(kind), None, at(TODAY), async |f, v| {
            // Somebody else was quicker.
            f.pick_up(index_of(f, "keep.txt"), false);
            f.enter_folder(index_of(f, "Walks"));
            settle(f, v, at(TODAY)).await;
            v.remove("/keep.txt").await.unwrap();
            assert!(f.put_down());
            settle(f, v, at(TODAY)).await;
            let gone = CardFault::NotDone(Errand::Move, "keep.txt".into(), Trouble::Gone);
            assert_eq!((f.take_failed(), f.card_fault()), (Some(false), Some(gone)));
            // A name that the list did not know yet.
            put(v, "/Walks/new.txt", b"n").await;
            f.rename_file(index_of(f, "b.txt"), "new.txt").unwrap();
            settle(f, v, at(TODAY)).await;
            let taken = CardFault::NotDone(Errand::Rename, "b.txt".into(), Trouble::Taken);
            assert_eq!((f.take_failed(), f.card_fault()), (Some(false), Some(taken)));
            put(v, "/Walks/More", b"m").await;
            f.make_folder("More").unwrap();
            settle(f, v, at(TODAY)).await;
            let taken = CardFault::NotDone(Errand::MakeFolder, "More".into(), Trouble::Taken);
            assert_eq!((f.take_failed(), f.card_fault(), f.card_fault()), (Some(false), Some(taken), None));
        });
    }
}

/// The hardware test of the card leaves nothing behind, and calls no card bad
/// for being full.
#[test]
fn a_card_proves_itself() {
    for kind in KINDS {
        let first = card(kind);
        for left in [None, Some(40 << 10)] {
            let (_, d) = on(&first, None, async |v| {
                let Some(left) = left else { return };
                let mut f = v.open("/fill", OpenMode::CreateNew).await.unwrap();
                let mut n = v.free_bytes().await.unwrap() - left;
                while n > 0 {
                    n -= v.write(&mut f, &vec![1; n.min(65536) as usize]).await.unwrap() as u64;
                }
                v.close(f).await.unwrap();
            });
            let d = d.inner.freeze();
            let was = owners(&state(&d));
            let (before, proof, after) = with(&d, None, at(TODAY), async |f, v| {
                let before = v.free_bytes().await.unwrap();
                assert_eq!(f.proof(), None);
                f.prove();
                assert_eq!(f.proof(), None);
                settle(f, v, at(TODAY)).await;
                (before, f.proof(), v.free_bytes().await.unwrap())
            })
            .0;
            assert_eq!(proof, Some(if left.is_some() { Err(Trouble::Full) } else { Ok(128) }), "{kind:?}");
            // The system's own folder may be new.
            assert!(before - after <= 32 << 10, "{kind:?} {before} {after}");
            assert_eq!(owners(&state(&d)), was);
        }
        // A card that fails says so.
        let bad = with(&first, Some(40), at(TODAY), async |f, v| {
            f.prove();
            let (mut slots, mut next) = (slots(), NextList::new());
            next.set_slots(&mut slots);
            for _ in 0..200 {
                f.step(v, &mut next, at(TODAY)).await;
            }
            f.proof()
        });
        assert_ne!(bad.0, Some(Ok(128)));
    }
}

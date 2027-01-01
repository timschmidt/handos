//! The build when the card is at fault: a damaged old library, files that
//! cannot be read, a storage error at any one access.

mod common;

use common::*;
use hand_library::{Config, Error, Library, List};

fn cfg() -> Config {
    Config { serial: 7, now: 300_000, ..Config::default() }
}

/// Artists, titles and albums as the lists show them.
fn dump(l: &Library, s: &mut MemStore) -> Vec<String> {
    let mut out = Vec::new();
    for list in [List::Artists, List::Albums, List::Songs, List::Genres] {
        for i in all_rows(l, s, list) {
            let (a, b) = (text(l, s, i.name), text(l, s, i.sub));
            out.push(format!("{list:?} {a} / {b} {} {} {} {}", i.tracks, i.year, i.track, i.duration_ms));
        }
    }
    out
}

fn small(n: usize) -> Card {
    random_card(&mut Rng(77), n)
}

/// The same card with one file more in every third folder.
fn grown(card: &Card) -> Card {
    let mut c = card.clone();
    for d in (1..c.dirs.len()).step_by(3) {
        if c.dirs[d].entries.iter().any(|e| e.file.is_some()) {
            c.add_file(d, "zz new.mp3", Carrier::None, empty_tags(), 100_000, 250_000);
        }
    }
    c
}

/// A build takes unchanged folders over from the old
/// library. With one sector of that damaged or unreadable every build
/// failed, "Rebuild library" too: only deleting the files on a computer
/// helped.
#[test]
fn a_damaged_library_is_renewed() {
    let card = small(120);
    let mut base = MemStore::new();
    build(&mut base, &mut card.clone(), cfg());
    let new = grown(&card);
    let mut fresh = MemStore::new();
    let want = dump(&build(&mut fresh, &mut new.clone(), cfg()), &mut fresh);
    let (name, len) = base.files.iter().map(|(n, v)| (n.clone(), v.len())).next().unwrap();
    let mut r = Rng(3);
    for at in (512..len).step_by(512) {
        let end = (at + 512).min(len);
        for how in 0..4 {
            let mut store = base.clone();
            let f = store.files.get_mut(&name).unwrap();
            match how {
                0 => f[at..end].fill(0),
                1 => f[at..end].fill(0xFF),
                2 => f[at..end].iter_mut().for_each(|b| *b = r.next() as u8),
                _ => store.bad = Some((name.clone(), at..end)),
            }
            let res = build_with(&mut store, &mut new.clone(), cfg(), 12 * 1024, 64, 5, &mut Rng(9));
            let (l, ..) = res.unwrap_or_else(|e| panic!("sector at {at}, damage {how}: {e:?}"));
            assert!(dump(&l, &mut store) == want, "sector at {at}, damage {how}");
        }
    }
}

/// A library of a version that read tags worse is shown as it is. The next
/// build reads all tags again, and keeps the days the songs came.
#[test]
fn an_older_library_is_read_again() {
    let card = small(60);
    let mut store = MemStore::new();
    let first = build(&mut store, &mut card.clone(), cfg());
    let want = dump(&first, &mut store);
    let f = store.files.values_mut().find(|f| f.starts_with(b"YLIB")).unwrap();
    f[4] = 2;
    let c = hand_index::crc32_update(0, &f[..508]);
    f[508..512].copy_from_slice(&c.to_le_bytes());
    let old = Library::open(&mut store).unwrap().expect("it can be used");
    assert!(dump(&old, &mut store) == want);
    let recent = all_rows(&old, &mut store, List::Recent);
    let later = Config { now: cfg().now + 1_000_000, ..cfg() };
    let update =
        |store: &mut MemStore| build_with(store, &mut card.clone(), later, 12 * 1024, 64, 5, &mut Rng(9)).unwrap();
    let (new, _, scan) = update(&mut store);
    assert!(scan.reused == 0 && scan.read > 50, "{scan:?}");
    assert!(dump(&new, &mut store) == want);
    assert_eq!(all_rows(&new, &mut store, List::Recent), recent);
    // And then no more.
    assert_eq!(update(&mut store).2.read, 0);
}

/// One music file with an unreadable sector, and there was no library at all.
#[test]
fn one_unreadable_file_costs_no_library() {
    let card = small(120);
    let mut fresh = MemStore::new();
    let whole = build(&mut fresh, &mut card.clone(), cfg());
    let want = dump(&whole, &mut fresh);
    let bad: Vec<String> = card
        .dirs
        .iter()
        .flat_map(|d| &d.entries)
        .filter(|e| e.file.as_ref().is_some_and(|f| matches!(f.0, Carrier::Id3v2 { .. })))
        .map(|e| e.name.clone())
        .step_by(9)
        .collect();
    assert!(bad.len() > 2);
    for names in [&bad[..1], &bad[..]] {
        let mut store = MemStore::new();
        let mut c = card.clone();
        c.bad = names.iter().cloned().collect();
        let l = build(&mut store, &mut c, cfg());
        assert_eq!(l.tracks(), whole.tracks(), "listed by its name");
        for n in names {
            let stem = n.rsplit_once('.').unwrap().0;
            assert!(all_rows(&l, &mut store, List::Songs).iter().any(|i| {
                let t = text(&l, &mut store, i.name);
                stem.starts_with(&t)
            }));
        }
        // Readable again, nothing else changed: its tags are read then.
        c.bad.clear();
        let l = build(&mut store, &mut c, cfg());
        assert_eq!(dump(&l, &mut store), want);
        let (_, _, st) = build_with(&mut store, &mut c, cfg(), 12 * 1024, 64, 0, &mut Rng(1)).unwrap();
        assert_eq!(st.read, 0, "and only once");
    }
}

/// One access that fails, at every place: the build says so or is whole;
/// what opens afterwards is whole; the next build is as if nothing was.
#[test]
fn one_storage_fault_at_every_access() {
    let card = small(25);
    let mut base = MemStore::new();
    let old = build(&mut base, &mut card.clone(), cfg());
    let old_dump = dump(&old, &mut base);
    let new = grown(&card);
    let mut fresh = MemStore::new();
    let want = dump(&build(&mut fresh, &mut new.clone(), cfg()), &mut fresh);
    let ops = |s: &MemStore| {
        let mut s = s.clone();
        s.ops = 0;
        build(&mut s, &mut new.clone(), cfg());
        s.ops
    };
    for start in [&base, &MemStore::new()] {
        for k in 1..=ops(start) {
            let mut store = start.clone();
            (store.ops, store.fail_at) = (0, Some(k));
            let res = build_with(&mut store, &mut new.clone(), cfg(), 8192, 32, 10, &mut Rng(k));
            store.fail_at = None;
            let seen = Library::open(&mut store).unwrap();
            if let Ok((l, ..)) = &res {
                assert!(dump(l, &mut store) == want, "fault at {k}");
                assert_eq!(seen.as_ref(), Some(l), "fault at {k}");
            }
            match seen {
                Some(l) => {
                    assert!(l.verify(&mut store, &mut [0; 700]).unwrap(), "fault at {k}");
                    let d = dump(&l, &mut store);
                    assert!(d == want || d == old_dump, "fault at {k}");
                }
                None => assert!(start.files.is_empty() && res.is_err(), "fault at {k}"),
            }
            let l = build(&mut store, &mut new.clone(), cfg());
            assert!(dump(&l, &mut store) == want, "after a fault at {k}");
            assert_eq!(store.files.len(), 1, "after a fault at {k}: {:?}", store.files.keys());
        }
    }
}

/// Folders that contain each other (a damaged card): the scan ends, and
/// what it queued stays small.
#[test]
fn folders_in_a_circle() {
    let mut card = Card::new();
    let round: Vec<usize> = (0..6).map(|i| card.path_dir(&["Music", &format!("D{i}")])).collect();
    let t = Tags { title: "Only".into(), ..empty_tags() };
    card.add_file(round[0], "one.mp3", Carrier::Id3v2 { art: 0, art_first: false }, t, 50_000, 1);
    // Every folder in every one: 6^14 ways down.
    for &from in &round {
        for &to in &round {
            let (index, name) = (900 + to as u32, format!("round {to}"));
            let e = MEntry { name, index, hidden: false, mtime: 1, child: Some(to), file: None };
            card.dirs[from].entries.push(e);
        }
    }
    let mut store = MemStore::new();
    let l = build(&mut store, &mut card, cfg());
    assert!(l.tracks() >= 1);
    assert!(card.dir_entries < 2_000_000, "{} entries", card.dir_entries);
    assert!(store.peak_total < 64 << 20, "{} bytes", store.peak_total);
}

/// Wrong data read back once from the build's own files
/// (a failing card): the sort of the names took lengths from it, and the
/// firmware stopped. The build ends, and what it leaves can be opened.
#[test]
fn a_damaged_sort_file_ends_the_build_at_most() {
    let card = small(150);
    let mut base = MemStore::new();
    build(&mut base, &mut card.clone(), cfg());
    let new = grown(&card);
    let mut ended = [0; 2];
    for start in [&base, &MemStore::new()] {
        let run = |s: &mut MemStore, k| build_with(s, &mut new.clone(), cfg(), 8192, 32, 1, &mut Rng(k));
        let mut s = start.clone();
        s.reads = 0;
        run(&mut s, 1).unwrap();
        for k in 1..=s.reads {
            for how in [k % 6, (k / 6 + 3) % 6].map(|h| h as u8) {
                let mut store = start.clone();
                (store.reads, store.garble) = (0, Some((k, how)));
                let res = run(&mut store, 1);
                ended[usize::from(res.is_ok())] += 1;
                assert!(!matches!(res, Err(Error::Io(_))), "read {k}, {how}");
                store.garble = None;
                if let Some(l) = Library::open(&mut store).unwrap() {
                    l.verify(&mut store, &mut [0; 700]).unwrap();
                }
                run(&mut store, 2).unwrap_or_else(|e| panic!("after read {k}, {how}: {e:?}"));
            }
        }
    }
    assert!(ended[0] > 100 && ended[1] > 100, "{ended:?}");
}

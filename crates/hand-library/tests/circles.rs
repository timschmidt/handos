//! Folders that contain themselves, as on a damaged card: the walk ends, and every song is found once.

mod common;

use common::*;
use hand_library::{Config, Library, List, ScanStats};

fn song(card: &mut Card, dir: usize, title: &str) {
    let tags = Tags { title: title.into(), ..empty_tags() };
    card.add_file(dir, &format!("{title}.flac"), Carrier::Flac { art: 0 }, tags, 9000, 1000);
}

/// The entry `name` in `dir` leads to the folder `to`, wherever that is.
fn lead(card: &mut Card, dir: usize, name: &str, to: usize) {
    card.dir(dir, name, false);
    card.dirs[dir].entries.iter_mut().find(|e| e.name == name).unwrap().child = Some(to);
}

fn run(store: &mut MemStore, card: &mut Card, cfg: Config, pauses: u64) -> (Library, ScanStats) {
    card.dir_entries = 0;
    let (l, _, stats) = build_with(store, card, cfg, 12 * 1024, 8, pauses, &mut Rng(5)).unwrap();
    (l, stats)
}

fn songs(l: &Library, store: &mut MemStore) -> u32 {
    l.len(store, List::Songs).unwrap()
}

/// Three folders in a row with a song each.
fn row() -> (Card, [usize; 3]) {
    let mut card = Card::new();
    let a = card.path_dir(&["A"]);
    let b = card.path_dir(&["A", "B"]);
    let c = card.path_dir(&["A", "B", "C"]);
    for (dir, title) in [(0, "Zero"), (a, "One"), (b, "Two"), (c, "Three")] {
        song(&mut card, dir, title);
    }
    (card, [a, b, c])
}

#[test]
fn a_circle_is_walked_once() {
    for pauses in [0, 30] {
        // Each of these alone, then all: with eight ways back at every level the walk would take 8^16 folders.
        for ways in [1, 8] {
            for target in 0..4 {
                let (mut card, [a, b, c]) = row();
                let to = [0, a, b, c][target];
                (0..ways).for_each(|i| lead(&mut card, c, &format!("Back {i}"), to));
                let mut store = MemStore::new();
                let (l, stats) = run(&mut store, &mut card, Config::default(), pauses);
                assert_eq!((songs(&l, &mut store), stats.dirs, stats.cut), (4, 4, false), "{ways} to {target}");
                // Again, with nothing changed: no tags are read, and nothing seems new.
                let (l, stats) = run(&mut store, &mut card, Config::default(), pauses);
                assert_eq!((songs(&l, &mut store), stats.read, stats.tracks), (4, 0, 4));
            }
        }
    }
}

/// Two entries for one folder at each of many levels are no circle, but as many ways as grains of sand.
#[test]
fn many_ways_to_one_folder_end_too() {
    let mut card = Card::new();
    let mut dir = 0;
    for level in 0..16 {
        song(&mut card, dir, &format!("Song {level}"));
        let below = card.dir(dir, "Left", false);
        for name in ["Right", "Up", "Down"] {
            lead(&mut card, dir, name, below);
        }
        dir = below;
    }
    let cfg = Config { max_folders: 500, ..Config::default() };
    let mut store = MemStore::new();
    let (first, stats) = run(&mut store, &mut card, cfg, 0);
    assert!(stats.cut && stats.dirs == 500 && songs(&first, &mut store) == 500);
    // The same card ends at the same place, whatever is known of it and however often the walk was interrupted.
    for pauses in [0, 30] {
        let (l, again) = run(&mut store, &mut card, cfg, pauses);
        assert_eq!((again.read, again.tracks, again.cut), (0, stats.tracks, true));
        assert_eq!(songs(&l, &mut store), 500);
    }
}

#[test]
fn a_limit_keeps_what_was_found() {
    let mut card = Card::new();
    for i in 0..100 {
        let d = card.dir(0, &format!("Folder {i}"), false);
        (0..10).for_each(|k| song(&mut card, d, &format!("Song {i} {k}")));
    }
    let found = |max_folders, max_entries| {
        let cfg = Config { max_folders, max_entries, ..Config::default() };
        let mut store = MemStore::new();
        let (l, stats) = run(&mut store, &mut card.clone(), cfg, 10);
        (songs(&l, &mut store), stats.cut)
    };
    assert_eq!(found(101, 1100), (1000, false));
    assert_eq!(found(100, 1100), (990, true));
    // The root has 100 entries. The folder in which the limit is reached is still read to its end.
    assert_eq!(found(101, 145), (50, true));
    let normal = Config::default();
    assert!(normal.max_folders >= 100_000 && normal.max_entries >= 1_000_000);
}

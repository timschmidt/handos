//! Four services read their lists in one place, which a code may take away.

mod device;

use device::{Parts, System, VERSION, build};
use hand_apps::Id;
use hand_apps::services::{Files, Listing, Maps, Pictures, Recorder};
use hand_apps::strings::EN;
use hand_fs::host::{SparseDisk, blank, block_on, plays_again};
use hand_fs::{CacheSlot, FsKind, MountOptions, OpenMode, Volume};
use hand_system::listing::Slot;
use hand_system::{Bare, Work};

type Vol<'c> = Volume<'c, SparseDisk>;

const FOLDERS: [&str; 4] = ["/Files", "/Pictures", "/Recordings", "/Tracks"];

async fn add(v: &mut Vol<'_>, k: usize, i: usize) {
    let end = ["txt", "bmp", "wav", "gpx"][k];
    let f = v.open(&format!("{}/{i:03}.{end}", FOLDERS[k]), OpenMode::CreateNew).await.unwrap();
    v.close(f).await.unwrap();
}

/// A card with so many files of each kind.
fn card(files: usize, cache: &mut [CacheSlot]) -> Vol<'_> {
    block_on(async {
        let mut v = Volume::mount(blank(FsKind::ExFat, 8, 64 << 11), cache, MountOptions::default()).await.unwrap();
        for (k, folder) in FOLDERS.iter().enumerate() {
            v.create_dir(folder).await.unwrap();
            for i in 0..files {
                add(&mut v, k, i).await;
            }
        }
        v
    })
}

/// With all four lists made, and the folder of files open.
fn ready(v: &mut Vol<'_>) -> System {
    let mut sys = build(&Parts::new(), Bare::new(&EN, VERSION));
    sys.set_card(true);
    rest(&mut sys, v);
    let row = (0..sys.files()).find(|i| sys.file(*i).unwrap().name == "Files").unwrap();
    sys.enter_folder(row);
    sys.look_for_pictures();
    sys.look_for_takes();
    sys.look_for_tracks();
    rest(&mut sys, v);
    sys
}

fn step(sys: &mut System, v: &mut Vol<'_>) -> bool {
    block_on(sys.card_step(v)) != Work::Idle
}

fn rest(sys: &mut System, v: &mut Vol<'_>) {
    assert!((0..20_000).any(|_| !step(sys, v)), "it never comes to rest");
}

/// The numbers in the names of each list, in order.
fn lists(sys: &System) -> [Vec<usize>; 4] {
    let n = |name: &str| name.split('.').next().unwrap().parse().unwrap();
    let mut all = [
        (0..sys.files()).map(|i| n(&sys.file(i).unwrap().name)).collect::<Vec<_>>(),
        (0..sys.pictures()).map(|i| n(&sys.picture(i).unwrap().name)).collect(),
        (0..sys.takes()).map(|i| n(&sys.take(i).unwrap().name)).collect(),
        (0..).map_while(|i| sys.track_file(i)).map(|t| n(&t.name)).collect(),
    ];
    all.iter_mut().for_each(|l| l.sort_unstable());
    all
}

fn read_again(sys: &mut System) {
    sys.look_in_folder();
    sys.files_changed();
}

#[test]
fn a_code_in_between_leaves_no_half_list() {
    const OLD: usize = 60;
    let mut cache = vec![CacheSlot::EMPTY; 16];
    let mut v = card(OLD, &mut cache);
    let mut sys = ready(&mut v);
    let whole = |n: usize| (0..n).collect::<Vec<_>>();
    assert_eq!(lists(&sys), [(); 4].map(|()| whole(OLD)));
    let (mut files, mut cut) = (OLD, 0);
    for steps in (0..).step_by(7) {
        for k in 0..4 {
            block_on(add(&mut v, k, files));
        }
        files += 1;
        read_again(&mut sys);
        let ended = (0..steps).any(|_| !step(&mut sys, &mut v));
        let before = lists(&sys);
        // What the code leaves there is no list, whatever it looks like.
        let slots = sys.next_list.take_slots().unwrap();
        slots.fill(Slot::NEW);
        assert!(sys.next_list.take_slots().is_none());
        // Without the memory nothing breaks and nothing changes.
        rest(&mut sys, &mut v);
        assert_eq!(lists(&sys), before);
        sys.next_list.set_slots(slots);
        for l in before {
            assert!(l == whole(files - 1) || l == whole(files), "after {steps} steps: {l:?}");
        }
        loop {
            let more = step(&mut sys, &mut v);
            for l in lists(&sys) {
                assert!(l == whole(files - 1) || l == whole(files), "after {steps} steps and a code: {l:?}");
            }
            if !more {
                break;
            }
        }
        assert_eq!(lists(&sys), [(); 4].map(|()| whole(files)), "after {steps} steps");
        cut += 1;
        // The list of tracks has room for no more.
        if ended || (plays_again() && files == 100) {
            break;
        }
    }
    assert!(cut > 20, "{cut}");
}

#[test]
fn whoever_is_looked_at_does_not_wait_for_the_others() {
    let mut cache = vec![CacheSlot::EMPTY; 16];
    let mut v = card(90, &mut cache);
    let fresh = |v: &mut Vol<'_>| {
        let mut sys = ready(v);
        // As after a new card, but with the folder open.
        sys.gallery.set_card(true);
        sys.dictaphone.set_card(true);
        sys.look_for_takes();
        // The recordings have the place, and are not done for long.
        for _ in 0..30 {
            assert!(step(&mut sys, v));
        }
        assert_eq!(sys.takes(), 0);
        sys.look_for_pictures();
        sys
    };
    let until = |sys: &mut System, v: &mut Vol<'_>| {
        let n = (0..5000).position(|_| {
            assert!(step(sys, v));
            sys.picture_list() == Listing::Ready
        });
        n.unwrap()
    };
    let mut sys = fresh(&mut v);
    sys.look_at(Id::Launcher);
    let waited = until(&mut sys, &mut v);
    assert_eq!(sys.takes(), 90, "they were not disturbed");
    let mut sys = fresh(&mut v);
    sys.look_at(Id::Pictures);
    let first = until(&mut sys, &mut v);
    assert_eq!((sys.pictures(), sys.takes()), (90, 0));
    let less = if plays_again() { 2 } else { 3 };
    assert!(first * less < waited, "{first} steps, and {waited} in the background");
    // The others begin anew then.
    rest(&mut sys, &mut v);
    assert_eq!(lists(&sys), [(); 4].map(|()| (0..90).collect::<Vec<_>>()));
}

/// Regression: a file that came while Files was reading its folder stayed away
/// from the list until something else changed there. Here it takes the place of
/// one that has gone, which the reading may have come by already.
#[test]
fn a_file_that_comes_while_the_lists_are_read() {
    const ENDS: [&str; 4] = ["txt", "bmp", "wav", "gpx"];
    let mut cache = vec![CacheSlot::EMPTY; 16];
    let mut v = card(100, &mut cache);
    let mut sys = ready(&mut v);
    let mut there: Vec<usize> = (0..100).collect();
    let mut late = Vec::new();
    for old in 0..60 {
        let (steps, new) = (4 * old, 100 + old);
        for (folder, end) in FOLDERS.iter().zip(ENDS) {
            block_on(v.remove(&format!("{folder}/{old:03}.{end}"))).unwrap();
        }
        there.retain(|i| *i != old);
        read_again(&mut sys);
        for _ in 0..steps {
            step(&mut sys, &mut v);
        }
        for k in 0..4 {
            block_on(add(&mut v, k, new));
        }
        there.push(new);
        sys.files_changed();
        rest(&mut sys, &mut v);
        late.extend(lists(&sys).iter().zip(FOLDERS).filter(|(l, _)| **l != there).map(|(_, f)| (steps, f)));
    }
    assert_eq!(late, []);
}

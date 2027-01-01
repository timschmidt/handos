//! The pictures of a map that came from the network, kept in one file on the
//! card: power cuts at every write, a damaged file, and its limit.

use hand_fs::host::{FaultyDisk, SparseDisk, blank, block_on};
use hand_fs::{BlockDevice, CacheSlot, FsKind, MountOptions, OpenMode, Volume};
use hand_map::draw::Bitmap;
use hand_system::map::Place;
use hand_system::tiles::{FILE, FILE_MAX, find, forget, keep};

const ROOM: usize = 48 * 1024;
const KINDS: [(FsKind, u32); 2] = [(FsKind::ExFat, 8), (FsKind::Fat32, 1)];
const UNTIL: u32 = 1_800_000_000;

fn place(i: u32) -> Place {
    Place { zoom: 15, x: 17_000 + i % 50, y: 11_000 + i / 50, large: false }
}

/// Each another picture.
fn picture(i: u32) -> Box<Bitmap> {
    let mut b = Box::new(Bitmap::WHITE);
    for (n, w) in b.0.iter_mut().enumerate() {
        *w = (n as u32 ^ i).wrapping_mul(0x9E37_79B1);
    }
    b
}

fn with<D: BlockDevice, T>(disk: D, f: impl AsyncFnOnce(&mut Volume<'_, D>) -> T) -> (T, D)
where
    D::Error: core::fmt::Debug,
{
    let mut cache = vec![CacheSlot::EMPTY; 16];
    let mut v = block_on(Volume::mount(disk, &mut cache, MountOptions::default())).unwrap();
    let t = block_on(f(&mut v));
    (t, v.into_device())
}

async fn look<D: BlockDevice>(v: &mut Volume<'_, D>, i: u32) -> Option<(u32, Box<Bitmap>)>
where
    D::Error: core::fmt::Debug,
{
    let (mut room, mut out) = (vec![0; ROOM], Box::new(Bitmap::WHITE));
    find(v, place(i), &mut room, &mut out).await.unwrap().map(|t| (t, out))
}

async fn store<D: BlockDevice>(v: &mut Volume<'_, D>, i: u32, look: u32) -> bool {
    keep(v, place(i), UNTIL + look, &mut vec![0; ROOM], &picture(look)).await.is_ok()
}

#[test]
fn a_picture_comes_back_and_a_newer_one_takes_its_place() {
    for (kind, cluster) in KINDS {
        let ((), disk) = with(blank(kind, cluster, 64 << 11), async |v| {
            assert!(look(v, 1).await.is_none());
            forget(v).await.unwrap();
            for i in 0..40 {
                assert!(store(v, i, i).await);
            }
            let size = v.open(FILE, OpenMode::Read).await.unwrap().size();
            assert!(store(v, 7, 99).await);
            assert_eq!(v.open(FILE, OpenMode::Read).await.unwrap().size(), size);
        });
        let ((), _) = with(disk, async |v| {
            for i in 0..40 {
                let want = if i == 7 { 99 } else { i };
                let (until, b) = look(v, i).await.unwrap();
                assert!(until == UNTIL + want && b.0 == picture(want).0, "{i}");
            }
            assert!(look(v, 40).await.is_none());
            forget(v).await.unwrap();
            assert!(!v.exists(FILE).await.unwrap() && look(v, 1).await.is_none());
        });
    }
}

/// Wherever the power goes, each picture is there as it was or as it is now, or
/// is missing; and the next one can be kept.
#[test]
fn the_power_may_fail_at_any_write() {
    for (kind, cluster) in KINDS {
        let empty = blank(kind, cluster, 64 << 11);
        let (_, some) = with(empty.clone(), async |v| {
            for i in 0..3 {
                assert!(store(v, i, i).await);
            }
        });
        // The first of all, one more, and a newer one.
        for (before, i, looks) in [(&empty, 0, 0), (&some, 3, 3), (&some, 1, 50)] {
            let run = |writes| {
                let (ok, d) = with(FaultyDisk::new(before.clone(), writes), async |v| store(v, i, looks).await);
                (ok, d.inner, d.writes_done)
            };
            let (ok, _, all) = run(None);
            assert!(ok);
            let (mut old, mut new) = (0, 0);
            for n in 0..=all {
                let (ok, disk, _) = run(Some(n));
                with(disk, async |v| {
                    for k in 0..4 {
                        let Some((until, b)) = look(v, k).await else {
                            assert!(!ok || k != i, "{kind:?} {i}: told and gone after {n}");
                            old += u32::from(k == i);
                            continue;
                        };
                        let now = until - UNTIL;
                        assert!(b.0 == picture(now).0 && (now == k || k == i && now == looks), "{kind:?} {k} {n}");
                        new += u32::from(k == i && now == looks);
                    }
                    assert!(store(v, 9, 9).await, "{kind:?} {i}: nothing more after {n}");
                    assert!(look(v, 9).await.is_some());
                });
            }
            assert!(old > 3 && new > 0, "{kind:?} {i}: {old} {new}");
        }
    }
}

/// Whatever the file says, no picture is taken for another, and it mends
/// itself.
#[test]
fn a_damaged_file_does_no_harm() {
    let (size, disk) = with(blank(FsKind::ExFat, 8, 64 << 11), async |v| {
        for i in 0..6 {
            assert!(store(v, i, i).await);
        }
        v.open(FILE, OpenMode::Read).await.unwrap().size() as u32
    });
    let mut missing = 0;
    let change = |at: u32, with_: Vec<u8>| {
        let (_, d) = with(disk.clone(), async |v| {
            let mut f = v.open(FILE, OpenMode::ReadWrite).await.unwrap();
            f.set_position(at.into());
            v.write(&mut f, &with_).await.unwrap();
            v.close(f).await.unwrap();
        });
        d
    };
    let mut check = |d: SparseDisk, what: String| {
        with(d, async |v| {
            for i in 0..6 {
                match look(v, i).await {
                    Some((until, b)) => assert!(until == UNTIL + i && b.0 == picture(i).0, "{what}: {i}"),
                    None => missing += 1,
                }
            }
            assert!(store(v, 2, 2).await && look(v, 2).await.is_some(), "{what}");
        });
    };
    for at in (0..24).chain((512..size).step_by(379)) {
        check(change(at, vec![0xA5]), format!("byte {at}"));
    }
    for at in (0..size).step_by(512) {
        check(change(at, vec![0; 512]), format!("sector {at}"));
    }
    for len in [0, 1, 24, 512, 40_000, 66_048, 66_049, size - 1] {
        let (_, d) = with(disk.clone(), async |v| {
            let mut f = v.open(FILE, OpenMode::ReadWrite).await.unwrap();
            v.set_len(&mut f, len.into()).await.unwrap();
            v.close(f).await.unwrap();
        });
        check(d, format!("cut to {len}"));
    }
    assert!(missing > 50, "{missing}");
}

/// The file stays within its limit, and has always the newest. So does a card
/// without room: what was there before stays.
#[test]
fn the_oldest_give_way() {
    let ((), _) = with(blank(FsKind::ExFat, 8, 64 << 11), async |v| {
        for i in 0..2_500 {
            assert!(store(v, i, i).await);
        }
        let size = v.open(FILE, OpenMode::Read).await.unwrap().size();
        assert_eq!(size, u64::from(FILE_MAX));
        let mut there = 0;
        for i in 0..2_500 {
            let Some((until, b)) = look(v, i).await else {
                // Of the newest thousand not one is missing.
                assert!(i < 1_500, "{i}");
                continue;
            };
            assert!(i >= 452 && until == UNTIL + i && b.0 == picture(i).0, "{i}");
            there += 1;
        }
        assert!(there > 1_700, "{there}");
    });
    let ((), _) = with(blank(FsKind::ExFat, 1, 4_000), async |v| {
        let n = (0..400).take_while(|i| block_on(store(v, *i, *i))).count() as u32;
        assert!(n > 50 && n < 400, "{n}");
        for i in 0..n {
            assert!(look(v, i).await.is_some_and(|f| f.1.0 == picture(i).0), "{i}");
        }
    });
}

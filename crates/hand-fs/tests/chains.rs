//! Chains of clusters that go in circles or are very long. What they cost is counted in links and sectors, not in time.

use hand_fs::crafted::{self, Crafted, END, Link, craft};
use hand_fs::host::block_on;
use hand_fs::{CacheSlot, DirEntry, Error, FsKind, MountOptions, OpenMode, Volume};

type Vol<'c> = Volume<'c, Crafted>;

/// 512 bytes, 4 KB and 32 KB a cluster; 32 GB to 512 GB.
const CARDS: [(FsKind, u32, u32); 5] = [
    (FsKind::Fat32, 1, 1 << 26),
    (FsKind::Fat32, 64, 1 << 30),
    (FsKind::ExFat, 1, 1 << 25),
    (FsKind::ExFat, 8, 1 << 28),
    (FsKind::ExFat, 64, 1 << 30),
];
const BIG: u64 = 0xFFFF_FFFF;
/// Behind the bitmap.
const FIRST: u32 = 20_000;

/// `tail` clusters that lead to a circle of `round`, one after the other or each in another sector of the table.
fn circle(tail: u32, round: u32, far: u32) -> Link {
    Box::new(move |c| {
        let k = c.checked_sub(FIRST).filter(|k| k % far == 0)? / far;
        (k < tail + round).then(|| FIRST + far * if k + 1 == tail + round { tail } else { k + 1 })
    })
}

fn on<T>(card: Crafted, f: impl AsyncFnOnce(&mut Vol<'_>) -> T) -> T {
    let mut slots = vec![CacheSlot::EMPTY; 16];
    let mut vol = block_on(Volume::mount(card, &mut slots, MountOptions::default())).unwrap();
    block_on(f(&mut vol))
}

/// Links that may be looked at until a circle is found.
fn most(tail: u32, round: u32) -> u64 {
    4 * u64::from(tail + round) + 200
}

fn circles(mut f: impl FnMut(FsKind, u32, u32, u32, u32, u32)) {
    for (kind, cluster, sectors) in CARDS {
        for (tail, round) in [(0, 1), (0, 2), (1, 1), (3, 5), (0, 129), (700, 1), (1, 3000), (5000, 77)] {
            for far in [1, 130] {
                f(kind, cluster, sectors, tail, round, far);
            }
        }
    }
}

#[test]
fn a_file_in_a_circle_is_damaged() {
    circles(|kind, cluster, sectors, tail, round, far| {
        let card = craft(kind, cluster, sectors, FIRST, BIG, circle(tail, round, far));
        on(card, async |vol| {
            let mut f = vol.open("/LONG.BIN", OpenMode::Read).await.unwrap();
            let mut b = [0; 100];
            // The end, the middle, and all of it from the start on.
            for at in [BIG - 100, BIG / 2] {
                let before = vol.link_steps();
                f.set_position(at);
                assert_eq!(vol.read(&mut f, &mut b).await, Err(Error::Corrupt), "{kind:?} {tail} {round} {far}");
                let links = vol.link_steps() - before;
                assert!(links <= most(tail, round), "{kind:?} {tail}+{round}: {links} links");
            }
            f.set_position(0);
            let mut n = 0;
            let end = loop {
                match vol.read(&mut f, &mut b).await {
                    Ok(_) => f.set_position(f.position() - 100 + u64::from(cluster) * 512),
                    Err(e) => break e,
                }
                n += 1;
                assert!(n <= most(tail, round), "{kind:?} {tail}+{round}: read again and again");
            };
            assert_eq!((end, n >= u64::from(tail + round)), (Error::Corrupt, true));
            let mut runs = vol.extents(&f);
            let before = vol.link_steps();
            while vol.next_extent(&mut runs).await.is_ok_and(|x| x.is_some()) {}
            assert!(vol.link_steps() - before <= most(tail, round));
        });
    });
}

#[test]
fn a_folder_in_a_circle_is_damaged() {
    circles(|kind, cluster, sectors, tail, round, far| {
        if u64::from((tail + round) * cluster) * 512 > 1 << 20 {
            return;
        }
        let mut card = craft(kind, cluster, sectors, FIRST, 1 << 28, circle(tail, round, far));
        let data = first_sector(&card);
        // A cluster of deleted entries, and a song at the end of each.
        for k in 0..tail + round {
            for s in 0..cluster {
                let mut b = [if kind == FsKind::ExFat { 5 } else { 0xE5 }; 512];
                if kind == FsKind::Fat32 && s + 1 == cluster {
                    b[448..460].copy_from_slice(b"SONG    MP3 ");
                    b[460..480].fill(0);
                }
                card.disk.set_sector(data + (FIRST - 2 + k * far) * cluster + s, &b);
            }
        }
        on(card, async |vol| {
            let mut e = DirEntry::new();
            let (slots, before) = (u64::from(cluster) * 16, vol.dir_steps());
            let mut at = vol.open_dir("/LONG").await.unwrap();
            let mut songs = 0;
            let end = loop {
                match vol.read_dir(&mut at, &mut e).await {
                    Ok(true) => songs += 1,
                    end => break end,
                }
            };
            assert_eq!(end, Err(Error::Corrupt), "{kind:?} {tail} {round} {far}");
            assert!(songs <= most(tail, round));
            // It is said once, then there is nothing more.
            assert_eq!(vol.read_dir(&mut at, &mut e).await, Ok(false));
            assert_eq!(vol.open("/LONG/x", OpenMode::Read).await.err(), Some(Error::Corrupt));
            assert!(vol.open("/LONG/x", OpenMode::Create).await.is_err());
            let mut at = vol.open_dir("/LONG").await.unwrap();
            let links = vol.link_steps();
            let far = if kind == FsKind::ExFat { (1 << 23) - 1 } else { 65535 };
            assert_eq!(vol.seek_dir(&mut at, far).await, Err(Error::Corrupt));
            assert!(vol.link_steps() - links <= most(tail, round));
            let steps = u64::from(vol.dir_steps() - before);
            assert!(steps <= 4 * slots * most(tail, round) + 20_000, "{kind:?} {tail}+{round}: {steps} entries");
        });
    });
}

/// Of the first cluster.
fn first_sector(card: &Crafted) -> u32 {
    let head = card.disk.sector(0);
    let at = |o: usize| u32::from_le_bytes(head[o..o + 4].try_into().unwrap());
    if &head[3..8] == b"EXFAT" { at(88) } else { u32::from(u16::from_le_bytes([head[14], head[15]])) + 2 * at(36) }
}

#[test]
fn what_is_in_a_circle_can_be_removed() {
    circles(|kind, cluster, sectors, tail, round, far| {
        let card = craft(kind, cluster, sectors, FIRST, BIG, circle(tail, round, far));
        on(card, async |vol| {
            let before = vol.link_steps();
            let _ = vol.remove("/LONG.BIN").await;
            let links = vol.link_steps() - before;
            assert!(links <= 2 * most(tail, round) + 1000, "{kind:?} {tail}+{round}: {links} links");
            assert_eq!(vol.open("/LONG.BIN", OpenMode::Read).await.err(), Some(Error::NotFound));
        });
    });
}

/// 4 GB in one piece, but by a chain, on the smallest clusters.
fn long(kind: FsKind) -> Crafted {
    let n = u32::try_from((BIG + 1) / 512).unwrap();
    let link = move |c: u32| (FIRST..FIRST + n).contains(&c).then(|| if c + 1 == FIRST + n { END } else { c + 1 });
    craft(kind, 1, 1 << 26, FIRST, BIG, Box::new(link))
}

#[test]
fn a_long_way_is_gone_once() {
    for kind in [FsKind::Fat32, FsKind::ExFat] {
        on(long(kind), async |vol| {
            let mut b = [0; 100];
            let mut read = async |vol: &mut Vol<'_>, at: u64| {
                // By another handle each time, as somebody would who opens the file for each piece.
                let mut f = vol.open("/LONG.BIN", OpenMode::Read).await.unwrap();
                f.set_position(at);
                let before = vol.device().reads;
                assert_eq!(vol.read(&mut f, &mut b).await, Ok(100), "{kind:?} {at}");
                vol.device().reads - before
            };
            // Whoever reads the start waits for the start only.
            assert!(read(vol, 0).await <= 3);
            let first = read(vol, BIG - 100).await;
            assert!((65_000..67_000).contains(&first), "{first}");
            // From the end back, and to the start in between, as tags and archives are read.
            for k in 0..200 {
                let cost = read(vol, BIG - 100 - 512 * k).await + read(vol, 512 * k).await;
                assert!(cost <= 12, "{cost} sectors at {k}");
            }
        });
    }
}

#[test]
fn chains_that_lead_anywhere_end() {
    let mut seed = 7u64;
    let mut next = || {
        seed = seed.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(0x1405_7B7E_F767_814F);
        (seed >> 40) as u32
    };
    for i in 0..1000 {
        let n = [3, 20, 250][next() as usize % 3];
        // Mostly in order, or they would all be short.
        let wrong = [2, 10, 100][next() as usize % 3];
        let link = |k| if next() % wrong == 0 { (next() % (n + 5)) as u8 } else { k as u8 + 1 };
        let links: Vec<u8> = (0..n).map(link).collect();
        crafted::run(&[&[i as u8], &links[..]].concat());
    }
}

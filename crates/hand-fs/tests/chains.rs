//! Chains of clusters that go in circles or are very long. What they cost is counted in links and sectors, not in time.

use hand_fs::crafted::{self, Crafted, END, Link, craft};
use hand_fs::host::{HostError, SparseDisk, block_on, plays_again};
use hand_fs::{CacheSlot, DirEntry, Error, FsKind, Locator, MountOptions, OpenMode, Volume};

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

/// What a call may cost: sectors, and links that are in the cache.
const STEP: (u64, u64) = (63, 8000);

/// Asks until there is an answer. No call may cost more than a step, and there may be no more of them than `most`.
async fn in_steps<T>(
    vol: &mut Vol<'_>,
    most: u32,
    mut ask: impl AsyncFnMut(&mut Vol<'_>) -> Result<T, Error<HostError>>,
) -> Result<T, Error<HostError>> {
    let mut steps = 0;
    let most = if plays_again() { 3 * most + 30 } else { most };
    loop {
        let before = (vol.device().reads, vol.link_steps());
        let done = ask(vol).await;
        let (sectors, links) = (vol.device().reads - before.0, vol.link_steps() - before.1);
        assert!(sectors <= STEP.0 && links <= STEP.1, "{sectors} sectors and {links} links in a step");
        steps += 1;
        if !matches!(done, Err(Error::Again)) {
            assert!(steps <= most, "{steps} steps");
            return done;
        }
    }
}

#[test]
fn a_long_way_is_gone_in_steps() {
    for kind in [FsKind::Fat32, FsKind::ExFat] {
        on(long(kind), async |vol| {
            let mut b = [0; 100];
            for (at, most) in [(BIG - 100, 2400), (BIG - 70_000, 3), (BIG / 2, 1200), (BIG - 100, 3), (0, 3)] {
                // Somebody who opens the file anew each time gets there as well. Opening it costs a little, too.
                let mut open = vol.open("/LONG.BIN", OpenMode::Read).await.unwrap();
                open.set_position(at);
                let mut anew = async |vol: &mut Vol<'_>| vol.read_step(&mut open.clone(), &mut b).await;
                assert_eq!(in_steps(vol, most, &mut anew).await, Ok(100), "{kind:?} {at}");
            }
        });
        // A file that was open before something was removed gets there too, on its own.
        on(long(kind), async |vol| {
            let (mut f, b) = (vol.open("/LONG.BIN", OpenMode::Read).await.unwrap(), [0; 100]);
            let mut x = vol.open("/x", OpenMode::Create).await.unwrap();
            vol.write(&mut x, &b).await.unwrap();
            vol.close(x).await.unwrap();
            vol.remove("/x").await.unwrap();
            f.set_position(BIG - 100);
            assert_eq!(in_steps(vol, 2400, async |vol| vol.reach(&mut f).await).await, Ok(()));
        });
        // Three files by turns, one of which begins inside another.
        on(long(kind), async |vol| {
            let f = vol.open("/LONG.BIN", OpenMode::Read).await.unwrap();
            let mut all = vec![f.clone(), f.clone(), f];
            for (f, at) in all.iter_mut().zip([BIG - 5, BIG / 3, BIG / 5]) {
                f.set_position(at);
            }
            let mut rounds = 0;
            while !all.is_empty() {
                let mut left = Vec::new();
                for mut f in all {
                    match vol.reach(&mut f).await {
                        Err(Error::Again) => left.push(f),
                        done => assert_eq!(done, Ok(())),
                    }
                }
                all = left;
                rounds += 1;
                assert!(rounds < if plays_again() { 7200 } else { 2400 });
            }
        });
    }
}

#[test]
fn a_file_in_a_million_pieces_ends() {
    // Each link in another sector of the table; without a circle, and with one that is too far away to be found.
    let n = 1 << 20;
    let link = move |c: u32| {
        let k = c.checked_sub(FIRST).filter(|k| k % 128 == 0)? / 128;
        (k < n).then(|| FIRST + (k + 1) % n * 128)
    };
    let card = craft(FsKind::ExFat, 8, 1 << 30, FIRST, BIG, Box::new(link));
    on(card, async |vol| {
        let mut b = [0; 100];
        let mut f = vol.open("/LONG.BIN", OpenMode::Read).await.unwrap();
        // What is near can be read.
        f.set_position(4096 * 1000);
        assert_eq!(in_steps(vol, 30, async |vol| vol.read_step(&mut f, &mut b).await).await, Ok(100));
        for _ in 0..3 {
            f.set_position(BIG - 100);
            let far = in_steps(vol, 2400, async |vol| vol.read_step(&mut f, &mut b).await).await;
            assert_eq!(far, Err(Error::Corrupt));
        }
    });
}

#[test]
fn a_million_deleted_entries_are_passed_in_steps() {
    for (kind, slots) in [(FsKind::Fat32, 65_536), (FsKind::ExFat, 1 << 20)] {
        let end = slots / 64;
        let link =
            move |c: u32| (FIRST..FIRST + end).contains(&c).then(|| if c + 1 == FIRST + end { END } else { c + 1 });
        let mut card = craft(kind, 4, 1 << 26, FIRST, u64::from(slots) * 32, Box::new(link));
        let data = first_sector(&card);
        for s in 0..slots / 16 {
            card.disk.set_sector(data + (FIRST - 2) * 4 + s, &[if kind == FsKind::ExFat { 5 } else { 0xE5 }; 512]);
        }
        on(card, async |vol| {
            let mut e = DirEntry::new();
            let mut at = vol.open_dir("/LONG").await.unwrap();
            let steps = slots / 960 + 10;
            let mut read = async |vol: &mut Vol<'_>| vol.read_dir_step(&mut at, &mut e).await;
            assert_eq!(in_steps(vol, 2 * steps, &mut read).await, Ok(false));
            // Who does not ask for steps gets all of it.
            let mut at = vol.open_dir("/LONG").await.unwrap();
            assert_eq!(vol.read_dir(&mut at, &mut e).await, Ok(false));
        });
    }
}

#[test]
fn a_place_in_a_folder_is_there_or_not() {
    // A place comes from the card, too: the last song names its own.
    let slots = 1 << 20;
    let end = slots / 128;
    for (kind, sign) in [(FsKind::Fat32, [0x42, 0x0F]), (FsKind::ExFat, [0x85, 0])] {
        let link =
            move |c: u32| (FIRST..FIRST + end).contains(&c).then(|| if c + 1 == FIRST + end { END } else { c + 1 });
        let mut card = craft(kind, 8, 1 << 27, FIRST, u64::from(slots) * 32, Box::new(link));
        let data = first_sector(&card);
        for s in 0..slots / 16 {
            let mut b = [if kind == FsKind::ExFat { 5 } else { 0xE5 }; 512];
            if s == 0 {
                // A name begins and nothing follows.
                (b[0], b[11]) = (sign[0], sign[1]);
            }
            card.disk.set_sector(data + (FIRST - 2) * 8 + s, &b);
        }
        on(card, async |vol| {
            let (mut e, before) = (DirEntry::new(), vol.device().reads);
            let at = Locator { dir: FIRST, index: 0 };
            assert_eq!(vol.open_locator(at, &mut e).await, Err(Error::NotFound));
            let sectors = vol.device().reads - before;
            assert!(sectors <= STEP.0, "{kind:?}: {sectors} sectors");
        });
    }
    // The largest folder of a FAT card, scattered over the table, is not too far. A larger one on exFAT is.
    for (kind, cluster, sectors, index, far) in
        [(FsKind::Fat32, 1, 1 << 26, 65_535, false), (FsKind::ExFat, 8, 1 << 30, 1 << 20, true)]
    {
        let link = |c: u32| c.checked_sub(FIRST).filter(|k| k % 128 == 0 && k / 128 < 1 << 17).map(|_| c + 128);
        on(craft(kind, cluster, sectors, FIRST, 1 << 28, Box::new(link)), async |vol| {
            let mut at = vol.open_dir("/LONG").await.unwrap();
            let before = vol.device().reads;
            let there = vol.seek_dir(&mut at, index).await;
            assert_eq!(there, if far { Err(Error::Corrupt) } else { Ok(()) }, "{kind:?}");
            assert!(vol.device().reads - before <= 4300);
        });
    }
}

#[test]
fn the_room_is_counted_in_steps() {
    for kind in [FsKind::Fat32, FsKind::ExFat] {
        let mut disk = hand_fs::host::blank(kind, 8, 1 << 27);
        if kind == FsKind::Fat32 {
            // The free clusters are not known.
            let mut s = disk.sector(1);
            s[488..496].fill(0xFF);
            disk.set_sector(1, &s);
        }
        let mut slots = vec![CacheSlot::EMPTY; 16];
        let mut vol = block_on(Volume::mount(disk, &mut slots, MountOptions::default())).unwrap();
        let counted = block_on(async {
            let b = [0; 4096];
            let all = u64::from(vol.cluster_count()) * 4096;
            let free = async |vol: &mut Volume<'_, SparseDisk>, change: bool| {
                let mut n = 0;
                loop {
                    let before = vol.device().reads;
                    let done = vol.free_bytes_step().await;
                    assert!(vol.device().reads - before <= STEP.0);
                    if let Ok(free) = done {
                        return free;
                    }
                    assert_eq!(done, Err(Error::Again));
                    n += 1;
                    // Somebody writes and removes meanwhile.
                    if change && n % 50 == 0 {
                        let name = format!("/{n}");
                        let mut f = vol.open(&name, OpenMode::Create).await.unwrap();
                        vol.write(&mut f, &b).await.unwrap();
                        vol.close(f).await.unwrap();
                        if n % 100 == 0 {
                            vol.remove(&name).await.unwrap();
                        }
                    }
                }
            };
            let counted = free(&mut vol, true).await;
            let again = vol.free_bytes().await.unwrap();
            assert_eq!(counted, again);
            assert!(counted < all && all - counted < 20 << 20);
            counted
        });
        // Counted whole on the same card.
        let (mut disk, done) = block_on(vol.unmount());
        done.unwrap();
        if kind == FsKind::Fat32 {
            let mut s = disk.sector(1);
            s[488..496].fill(0xFF);
            disk.set_sector(1, &s);
        }
        let mut slots = vec![CacheSlot::EMPTY; 16];
        let mut vol = block_on(Volume::mount(disk, &mut slots, MountOptions::default())).unwrap();
        block_on(async {
            assert_eq!(vol.free_bytes().await.unwrap(), counted);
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

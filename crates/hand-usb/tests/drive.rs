//! What a computer can do with the card, and what it finds after trouble.

mod room;

use hand_fs::host::{FaultyDisk, RamDisk, SparseDisk, blank, block_on};
use hand_fs::{BlockDevice, CacheSlot, FsKind, MountOptions, OpenMode, Sector, Volume};
use hand_usb::End;
use hand_usb::fake::{Trouble, rest};
use hand_usb::scsi::Unit;
use room::lent;
use std::cell::Cell;

const SECTORS: u32 = 512;

/// A card whose sectors say where they are.
fn numbered() -> RamDisk {
    let mut card = RamDisk::new(SECTORS);
    for i in 0..SECTORS {
        block_on(card.write(i, &[marked(i, 0)])).unwrap();
    }
    card
}

fn marked(lba: u32, round: u8) -> Sector {
    std::array::from_fn(|i| (lba as u8) ^ (lba >> 8) as u8 ^ (i as u8).wrapping_mul(round.wrapping_add(3)))
}

fn read(lba: u32, n: u16) -> [u8; 10] {
    place(0x28, lba, n)
}

fn write(lba: u32, n: u16) -> [u8; 10] {
    place(0x2A, lba, n)
}

fn place(op: u8, lba: u32, n: u16) -> [u8; 10] {
    let ([a, b, c, d], [n, m]) = (lba.to_be_bytes(), n.to_be_bytes());
    [op, 0, a, b, c, d, 0, n, m, 0]
}

#[test]
fn a_computer_finds_a_drive() {
    let (summary, ()) = lent(numbered(), Unit::new(SECTORS, false), 8, async |pc, _| {
        let (config, texts) = pc.attach().await.unwrap();
        assert_eq!(texts, ["HandOS", "HandOS card", "0123456789AB"]);
        assert_eq!(config.len(), usize::from(config[2]));
        assert_eq!(config[14..17], [8, 6, 0x50], "mass storage, SCSI, Bulk-Only");
        assert_eq!((config[20], config[27]), (0x81, 0x01));
        assert_eq!(pc.control(0xA1, 0xFE, 0, 0, 1).await.unwrap(), [0], "one drive");
        // What a computer asks a device that knows more than we do.
        for (kind, number, value, len) in
            [(0x80, 6, 0x600, 10), (0x80, 6, 0x3EE, 18), (0xC0, 1, 0, 16), (0x21, 9, 0, 4)]
        {
            assert_eq!(pc.control(kind, number, value, 0, len).await, Err(Trouble::Stall));
        }
        assert_eq!(pc.drive().await.unwrap().sector_count(), SECTORS);
    });
    assert_eq!(summary.end, End::Asked);
    assert_eq!((summary.progress.read, summary.progress.written), (0, 0));
}

fn volume<D: BlockDevice>(d: D, cache: &mut [CacheSlot]) -> Volume<'_, D> {
    block_on(Volume::mount(d, cache, MountOptions::default())).unwrap_or_else(|_| panic!("no file system"))
}

/// The computer's file system over the cable, then ours on the card.
#[test]
fn files_go_both_ways() {
    for (kind, cluster) in [(FsKind::ExFat, 8), (FsKind::Fat32, 1)] {
        let mut card: SparseDisk = blank(kind, cluster, 64 << 11);
        let song: Vec<u8> = (0..300_000u32).map(|i| ((i * 7) >> 3) as u8).collect();
        {
            let mut cache = [CacheSlot::EMPTY; 8];
            let mut v = volume(&mut card, &mut cache);
            let mut f = block_on(v.open("/from the device.bin", OpenMode::CreateNew)).unwrap();
            block_on(v.write(&mut f, &song)).unwrap();
            block_on(v.close(f)).unwrap();
            block_on(v.unmount()).1.unwrap();
        }
        let unit = Unit::new(card.sector_count(), false);
        let (summary, ()) = lent(&mut card, unit, 8, async |pc, _| {
            pc.attach().await.unwrap();
            let mut cache = [CacheSlot::EMPTY; 8];
            let drive = pc.drive().await.unwrap();
            let Ok(mut v) = Volume::mount(drive, &mut cache, MountOptions::default()).await else {
                panic!("no volume")
            };
            let mut f = v.open("/from the device.bin", OpenMode::Read).await.unwrap();
            let mut got = vec![0; song.len()];
            assert_eq!(v.read_exact_or_eof(&mut f, &mut got).await.unwrap(), song.len());
            assert!(got == song);
            let mut f = v.open("/from the computer.bin", OpenMode::CreateNew).await.unwrap();
            v.write(&mut f, &song[1000..]).await.unwrap();
            v.close(f).await.unwrap();
            v.remove("/from the device.bin").await.unwrap();
            v.unmount().await.1.unwrap();
            pc.eject().await.unwrap();
        });
        assert_eq!(summary.end, End::Ejected);
        assert!(summary.progress.written >= 299_000 && summary.progress.read >= 300_000, "{summary:?}");
        let mut cache = [CacheSlot::EMPTY; 8];
        let mut v = volume(&mut card, &mut cache);
        let mut f = block_on(v.open("/from the computer.bin", OpenMode::Read)).unwrap();
        let mut got = vec![0; song.len()];
        let n = block_on(v.read_exact_or_eof(&mut f, &mut got)).unwrap();
        assert!(got[..n] == song[1000..]);
        assert!(block_on(v.open("/from the device.bin", OpenMode::Read)).is_err());
    }
}

/// Any order of places and lengths, with buffers of any size: what is read
/// ahead must never be older than what was written.
#[test]
fn reading_and_writing_in_any_order() {
    for half in [1, 3, 8] {
        let mut model: Vec<Sector> = (0..SECTORS).map(|i| marked(i, 0)).collect();
        let mut card = numbered();
        let (_, ()) = lent(&mut card, Unit::new(SECTORS, false), half, async |pc, _| {
            pc.attach().await.unwrap();
            let (mut dice, mut at) = (0x9E37_79B9_7F4A_7C15u64, 0);
            for round in 0..600u32 {
                dice ^= dice << 13;
                dice ^= dice >> 7;
                dice ^= dice << 17;
                let n = 1 + (dice >> 20) as u32 % 40;
                // Mostly where the last one stopped, as files are read.
                at = if dice & 3 == 0 || at + n > SECTORS { (dice >> 32) as u32 % (SECTORS - n) } else { at };
                let range = at as usize..(at + n) as usize;
                if dice & 0x30 == 0 {
                    let new: Vec<Sector> = range.clone().map(|i| marked(i as u32, round as u8)).collect();
                    let a = pc.give(&write(at, n as u16), new.as_flattened()).await.unwrap();
                    assert_eq!((a.status, a.missing), (0, 0));
                    model[range].copy_from_slice(&new);
                } else {
                    let (data, a) = pc.ask(&read(at, n as u16), n * 512).await.unwrap();
                    assert_eq!((a.status, a.missing), (0, 0));
                    assert!(data == model[range].as_flattened(), "round {round}: {at}+{n}");
                }
                at += if dice & 0x40 == 0 { n } else { 0 };
            }
        });
        let mut all = vec![[0; 512]; SECTORS as usize];
        block_on(card.read(0, &mut all)).unwrap();
        assert!(all == model);
    }
}

/// The thirteen cases of the standard, 6.7: the computer and the drive agree
/// on the data, or not. Afterwards the next command works.
#[test]
fn the_thirteen_cases() {
    const QUIET: [u8; 10] = [0; 10];
    let (r, w) = (read(8, 2), write(8, 2));
    // What the computer says: bytes, and whether it wants to get them. Then the
    // status and the bytes that are missing.
    let cases: [(&[u8; 10], u32, bool, u8, u32); 15] = [
        (&QUIET, 0, true, 0, 0),
        (&r, 0, true, 2, 0),
        (&w, 0, false, 2, 0),
        (&QUIET, 1024, true, 0, 1024),
        (&QUIET, 100, true, 0, 100),
        (&r, 2048, true, 0, 1024),
        (&r, 1024, true, 0, 0),
        (&r, 512, true, 2, 512),
        (&w, 1024, true, 2, 1024),
        (&QUIET, 1024, false, 0, 1024),
        (&QUIET, 100, false, 0, 100),
        (&r, 1024, false, 2, 1024),
        (&w, 2048, false, 0, 1024),
        (&w, 1024, false, 0, 0),
        (&w, 512, false, 2, 512),
    ];
    for (i, (block, len, is_in, status, missing)) in cases.into_iter().enumerate() {
        let mut card = numbered();
        lent(&mut card, Unit::new(SECTORS, false), 4, async |pc, _| {
            pc.attach().await.unwrap();
            let new = vec![0xA5; len as usize];
            let a = if is_in {
                let (data, a) = pc.ask(block, len).await.unwrap();
                assert_eq!(data.len(), len as usize, "case {i}: it is filled up");
                a
            } else {
                pc.give(block, &new).await.unwrap()
            };
            assert_eq!((a.status, a.missing), (status, missing), "case {i}");
            if status == 2 {
                pc.start_anew().await.unwrap();
            }
            let (data, a) = pc.ask(&read(100, 1), 512).await.unwrap();
            assert!(a.status == 0 && data == marked(100, 0), "case {i}");
        });
        let mut all = [[0; 512]; 12];
        block_on(card.read(0, &mut all)).unwrap();
        for (lba, s) in (0..).zip(&all) {
            let is_new = (12..14).contains(&i) && (8..10).contains(&lba);
            assert!(*s == if is_new { [0xA5; 512] } else { marked(lba, 0) }, "case {i}: sector {lba}");
        }
    }
}

#[test]
fn nonsense_closes_the_drive_until_it_is_started_anew() {
    let good = |pc: &mut hand_usb::fake::Computer| pc.wrap(&[0; 6], 0, false);
    lent(numbered(), Unit::new(SECTORS, false), 4, async |pc, _| {
        pc.attach().await.unwrap();
        for what in 0..8 {
            let mut c = good(pc);
            match what {
                0 => c[0] = b'X',
                1 => _ = c.pop(),
                2 => c.push(0),
                3 => c.resize(64, 0),
                4 => c[14] = 0,
                5 => c[14] = 17,
                6 => c[12] = 1,
                _ => c.clear(),
            }
            if c.is_empty() {
                // Data of a command that nobody knows any more.
                c = vec![0; 512];
                _ = pc.send(&c).await;
            } else {
                pc.send(&c).await.unwrap();
            }
            assert_eq!(pc.answer().await, Err(Trouble::Stall), "{what}");
            // Only opening it is not enough, since the next packet could be data.
            for way in [0x81, 1] {
                pc.control(2, 1, 0, way, 0).await.unwrap();
                assert_eq!(pc.control(0x82, 0, 0, way, 2).await.unwrap(), [1, 0]);
            }
            assert_eq!(pc.order(&[0; 6]).await, Err(Trouble::Stall));
            pc.start_anew().await.unwrap();
            pc.order(&[0; 6]).await.unwrap();
        }
        // A unit that there is not.
        let mut c = good(pc);
        c[13] = 3;
        pc.send(&c).await.unwrap();
        assert_eq!(pc.answer().await.unwrap().status, 1);
        assert_eq!(pc.sense().await.unwrap(), [5, 0x25, 0]);
    });
}

/// The computer loses patience at any moment of a command, by a reset of the
/// bus or by one of the class. Then everything works, and only the sectors of
/// the command may have changed.
#[test]
fn starting_anew_in_the_middle() {
    for is_bus in [true, false] {
        for is_in in [true, false] {
            for after in 0..90 {
                let mut card = numbered();
                lent(&mut card, Unit::new(SECTORS, false), 2, async |pc, _| {
                    pc.attach().await.unwrap();
                    let block = if is_in { read(40, 10) } else { write(40, 10) };
                    let c = pc.wrap(&block, 5120, is_in);
                    pc.send(&c).await.unwrap();
                    // So many packets, and then no more.
                    if is_in {
                        pc.get(after * 64 / 2).await.ok();
                    } else {
                        pc.send(&[0xA5; 5120][..(after * 64).min(5120)]).await.unwrap();
                    }
                    rest(after as u32 % 5).await;
                    if is_bus {
                        pc.attach().await.unwrap();
                    } else {
                        pc.start_anew().await.unwrap();
                    }
                    let (data, a) = pc.ask(&read(100, 3), 1536).await.unwrap();
                    assert!(a.status == 0 && data[..512] == marked(100, 0), "{is_bus} {is_in} {after}");
                });
                let mut all = vec![[0; 512]; SECTORS as usize];
                block_on(card.read(0, &mut all)).unwrap();
                for (lba, s) in (0..).zip(&all) {
                    let is_new = !is_in && (40..50).contains(&lba) && *s == [0xA5; 512];
                    assert!(is_new || *s == marked(lba, 0), "{is_bus} {after}: sector {lba}");
                }
            }
        }
    }
}

/// Some sectors cannot be read, and after some writes nothing is stored.
struct Worn<'a>(&'a mut RamDisk, std::ops::Range<u32>);

impl BlockDevice for Worn<'_> {
    type Error = ();
    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), ()> {
        if (lba..lba + buf.len() as u32).any(|i| self.1.contains(&i)) {
            return Err(());
        }
        self.0.read(lba, buf).await.map_err(drop)
    }
    async fn write(&mut self, lba: u32, buf: &[Sector]) -> Result<(), ()> {
        if (lba..lba + buf.len() as u32).any(|i| self.1.contains(&i)) {
            return Err(());
        }
        self.0.write(lba, buf).await.map_err(drop)
    }
    fn sector_count(&self) -> u32 {
        SECTORS
    }
}

#[test]
fn a_card_that_fails_is_told() {
    let mut card = numbered();
    let (summary, ()) = lent(Worn(&mut card, 50..51), Unit::new(SECTORS, false), 4, async |pc, _| {
        pc.attach().await.unwrap();
        // The bad one is in the third piece of four sectors.
        let (data, a) = pc.ask(&read(40, 16), 8192).await.unwrap();
        assert_eq!((a.status, a.missing), (1, 4096));
        assert_eq!(pc.sense().await.unwrap(), [3, 0x11, 0]);
        assert!(data[512 * 7..4096] == marked(47, 0));
        // All of the data is taken, also behind the one that failed.
        let a = pc.give(&write(40, 16), &[0xA5; 8192]).await.unwrap();
        assert_eq!((a.status, a.missing), (1, 4096));
        assert_eq!(pc.sense().await.unwrap(), [3, 0x0C, 0]);
        assert_eq!(pc.ask(&read(60, 4), 2048).await.unwrap().1.status, 0);
        // Reading up to it is fine, though what follows cannot be read ahead.
        for lba in [44, 46, 48] {
            assert_eq!(pc.ask(&read(lba, 2), 1024).await.unwrap().1.status, 0, "{lba}");
        }
        assert_eq!(pc.ask(&read(50, 2), 1024).await.unwrap().1.status, 1);
    });
    assert!(summary.progress.errors >= 3);
}

#[test]
fn a_locked_card_stays_as_it_is() {
    let mut card = FaultyDisk::new(numbered(), None);
    lent(&mut card, Unit::new(SECTORS, true), 4, async |pc, _| {
        pc.attach().await.unwrap();
        let a = pc.give(&write(0, 8), &[1; 4096]).await.unwrap();
        assert_eq!((a.status, a.missing), (1, 4096));
        assert_eq!(pc.sense().await.unwrap(), [7, 0x27, 0]);
        assert_eq!(pc.ask(&read(0, 8), 4096).await.unwrap().1.status, 0);
    });
    assert_eq!(card.writes_done, 0);
}

/// It is there, but there is nothing in it. This is how the bench begins.
#[test]
fn a_drive_without_a_card() {
    let (_, ()) = lent(numbered(), Unit { present: false, ..Unit::new(0, true) }, 4, async |pc, _| {
        pc.attach().await.unwrap();
        assert_eq!(pc.order(&[0; 6]).await, Err(Trouble::Failed([2, 0x3A, 0])));
        assert_eq!(pc.ask(&read(0, 1), 512).await.unwrap().1.status, 1);
    });
}

/// The owner ends it at any moment while the computer writes. A command that
/// has come to its end is on the card, and none is cut in the middle as long
/// as the computer goes on with it.
#[test]
fn ending_waits_for_the_command() {
    for after in 0..120 {
        let mut card = numbered();
        let sure = Cell::new(0);
        let (summary, ()) = lent(&mut card, Unit::new(SECTORS, false), 2, async |pc, hand| {
            pc.attach().await.unwrap();
            rest(after).await;
            hand.end.set(Some(End::Locked));
            for i in 0..100 {
                let a = pc.give(&write(i * 4, 4), &[0xA5; 2048]).await;
                match a {
                    Ok(a) => assert_eq!(a.status, 0),
                    Err(e) => {
                        assert_eq!(e, Trouble::Gone);
                        return;
                    }
                }
                sure.set(i + 1);
            }
            panic!("it did not end");
        });
        assert_eq!(summary.end, End::Locked);
        let mut all = vec![[0; 512]; SECTORS as usize];
        block_on(card.read(0, &mut all)).unwrap();
        let new = all.iter().take_while(|s| **s == [0xA5; 512]).count() as u32;
        assert!(new >= sure.get() * 4, "{after}: {new} of {}", sure.get() * 4);
        assert_eq!(new % 4, 0, "{after}: a command was cut");
    }
}

/// The computer stops in the middle of a command and is never heard again.
#[test]
fn a_computer_that_hangs_holds_nobody_up() {
    for is_in in [true, false] {
        let (summary, ()) = lent(numbered(), Unit::new(SECTORS, false), 2, async |pc, hand| {
            pc.attach().await.unwrap();
            let c = pc.wrap(&if is_in { read(0, 64) } else { write(0, 64) }, 32768, is_in);
            pc.send(&c).await.unwrap();
            rest(100).await;
            hand.end.set(Some(End::Asked));
        });
        assert_eq!(summary.end, End::Asked);
    }
}

#[test]
fn it_ends_by_itself() {
    let unit = Unit::new(SECTORS, false);
    let wait = async |pc: &mut hand_usb::fake::Computer| {
        while pc.sees() {
            rest(10).await;
        }
    };
    // Only a charger.
    assert_eq!(lent(numbered(), unit, 2, async |pc, _| wait(pc).await).0.end, End::Nobody);
    let pulled = lent(numbered(), unit, 2, async |pc, hand| {
        pc.attach().await.unwrap();
        let c = pc.wrap(&write(0, 64), 32768, false);
        pc.send(&c).await.unwrap();
        pc.send(&[1; 1024]).await.unwrap();
        hand.has_power.set(false);
        wait(pc).await;
    });
    assert_eq!(pulled.0.end, End::Unplugged);
    let asleep = lent(numbered(), unit, 2, async |pc, _| {
        pc.attach().await.unwrap();
        rest(100).await;
        pc.sleep(true);
        wait(pc).await;
    });
    assert_eq!(asleep.0.end, End::Silent);
    // One that only naps finds everything as it was.
    let naps = lent(numbered(), unit, 2, async |pc, _| {
        pc.attach().await.unwrap();
        pc.sleep(true);
        rest(4_000).await;
        pc.sleep(false);
        pc.order(&[0; 6]).await.unwrap();
        pc.eject().await.unwrap();
        wait(pc).await;
    });
    assert_eq!(naps.0.end, End::Ejected);
}

/// The page shows it while it happens.
#[test]
fn the_device_hears_how_far_it_is() {
    lent(numbered(), Unit::new(SECTORS, false), 2, async |pc, hand| {
        pc.attach().await.unwrap();
        for i in 0..40 {
            pc.ask(&read(i, 8), 4096).await.unwrap();
        }
        rest(100).await;
        let seen = hand.seen.borrow();
        assert!(!seen[0].is_used && seen.last().unwrap().is_used && seen.len() > 4, "{seen:?}");
        assert!(seen.windows(2).all(|w| w[0].read <= w[1].read));
        assert_eq!(seen.last().unwrap().read, 40 * 4096);
    });
}

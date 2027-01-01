//! Backups on a card, and going back to one, with the power going at every
//! step. The stores here are a few sectors, so that every step is tried. What
//! the owner sees of it is in `hand-sim`, `tests/backup.rs`.

mod disk;

use disk::{KINDS, Vol, on};
use embedded_storage_async::nor_flash::{NorFlash, ReadNorFlash};
use hand_apps::services::{BackupFit, BackupKind, Day, Moment, day_number};
use hand_fs::OpenMode;
use hand_fs::host::{SparseDisk, blank, block_on};
use hand_sim::flash::Flash;
use hand_system::backup::restore::{self, After, Resumed, Way};
use hand_system::backup::{self, About, FOLDER, Failed, Head, List, Memory, Part, SECTOR, id};
use hand_system::put::Held;
use hand_vault::kdf::Cost;
use hand_vault::keys::Keys;
use hand_vault::lock::{Lock, NewCode, PARTITION, Style};
use hand_vault::stamp::Stamp;
use std::cell::Cell;

/// Empty cards.
fn cards() -> Vec<SparseDisk> {
    KINDS.map(|(kind, cluster, mib)| blank(kind, cluster, mib << 11).freeze()).into()
}

struct Dice(u8);
impl hand_vault::Random for Dice {
    fn fill(&mut self, out: &mut [u8]) -> Result<(), hand_vault::NoRandom> {
        for b in out {
            self.0 = self.0.wrapping_mul(141).wrapping_add(31);
            *b = self.0;
        }
        Ok(())
    }
}

/// The stamp of a lock that is its own for each number, and the lock.
fn lock(n: u8) -> (Stamp, Flash) {
    let (flash, mut keys) = (Flash::new(PARTITION as usize), Keys::new());
    let mut code = NewCode::new(Style::Off, Cost::UNLOCK, &mut Dice(n)).unwrap();
    block_on(Lock::create(flash.clone(), &mut code, &mut Dice(n), 0, &mut keys)).unwrap();
    (Stamp::of(&keys).unwrap(), flash)
}

/// A store of so many sectors, all but the last one written.
fn store(sectors: usize, seed: u8) -> Flash {
    let mut f = Flash::new(sectors * SECTOR);
    for s in 0..sectors - 1 {
        let bytes: Vec<u8> = (0..SECTOR).map(|i| (i as u8).wrapping_mul(7) ^ seed ^ (i >> 8) as u8 ^ s as u8).collect();
        block_on(f.write((s * SECTOR) as u32, &bytes)).unwrap();
    }
    f
}

fn stores(seed: u8) -> Vec<Part<Flash>> {
    let all = [(id::RECORDS, 4), (id::MESSAGES, 3), (id::SETTINGS, 2)];
    all.map(|(id, n)| Part { id, flash: store(n, seed ^ id as u8) }).into()
}

fn bytes(parts: &[Part<Flash>]) -> Vec<u8> {
    parts.iter().flat_map(|p| p.flash.bytes()).collect()
}

const DAY: Day = day_number(2026, 12, 24);

fn about(kind: BackupKind, day: Day, minute: u16) -> About {
    About { kind, at: Moment { day, minute }, version: "0.1.0".into(), counts: [1, 2, 3, 4], recovery: None }
}

fn make(v: &mut Vol<'_>, parts: &mut [Part<Flash>], a: &About, stamp: &Stamp) -> Result<backup::Name, Failed> {
    block_on(backup::make(&mut Held(v), parts, a, stamp, &mut Memory::new().room(), |_| (), || false))
}

fn look(v: &mut Vol<'_>, stamp: &Stamp) -> List {
    let mut m = Memory::new();
    let room = &mut m.room();
    block_on(backup::look(&mut Held(v), Some(stamp), room)).unwrap();
    room.list.with(|l| *l)
}

fn names(v: &mut Vol<'_>, stamp: &Stamp) -> Vec<String> {
    look(v, stamp).iter().map(|f| f.name.as_str().to_owned()).collect()
}

fn check(v: &mut Vol<'_>, name: &str, stamp: &Stamp) -> Result<Head, Failed> {
    block_on(backup::check(&mut Held(v), name, Some(stamp), &mut Memory::new().room(), |_| ()))
}

fn read(v: &mut Vol<'_>, name: &str) -> Vec<u8> {
    block_on(async {
        let mut f = v.open(&format!("{FOLDER}/{name}"), OpenMode::Read).await.unwrap();
        let mut b = vec![0; f.size() as usize];
        v.read_exact_or_eof(&mut f, &mut b).await.unwrap();
        b
    })
}

fn write(v: &mut Vol<'_>, name: &str, bytes: &[u8]) {
    block_on(async {
        let mut f = v.open(&format!("{FOLDER}/{name}"), OpenMode::Truncate).await.unwrap();
        let mut done = 0;
        while done < bytes.len() {
            done += v.write(&mut f, &bytes[done..]).await.unwrap();
        }
        v.close(f).await.unwrap();
    });
}

#[test]
fn a_backup_has_every_byte_and_says_what_it_is() {
    let (stamp, _) = lock(1);
    for card in cards() {
        let mut parts = stores(9);
        on(&card, None, async |v| {
            let a = about(BackupKind::ByHand, DAY, 641);
            let name = make(v, &mut parts, &a, &stamp).unwrap();
            assert_eq!(name.as_str(), "2026-12-24 10.41.hbk");
            assert_eq!(read(v, &name)[SECTOR..], bytes(&parts));
            let head = check(v, &name, &stamp).unwrap();
            assert_eq!((head.at, head.counts, head.version.as_str()), (a.at, [1, 2, 3, 4], "0.1.0"));
            // The same minute again, and one without a clock.
            assert_eq!(make(v, &mut parts, &a, &stamp).unwrap().as_str(), "2026-12-24 10.41 2.hbk");
            let never = about(BackupKind::ByHand, 0, 0);
            assert_eq!(make(v, &mut parts, &never, &stamp).unwrap().as_str(), "No date.hbk");
            assert_eq!(names(v, &stamp), ["2026-12-24 10.41 2.hbk", "2026-12-24 10.41.hbk", "No date.hbk"]);
            let other = lock(2).0;
            assert!(look(v, &stamp).iter().all(|f| f.row.own == Some(true)));
            assert!(look(v, &other).iter().all(|f| f.row.own == Some(false)));
        });
    }
}

/// The owner writes while it is made, in a store that was copied already and in
/// one that was not.
#[test]
fn a_backup_is_of_one_moment() {
    let (stamp, _) = lock(1);
    let mut parts = stores(9);
    let (first, last) = (parts[0].flash.clone(), parts[2].flash.clone());
    let calls = Cell::new(0u32);
    // What the flash was after each of the writes.
    let mut moments = vec![bytes(&parts)];
    on(&cards()[0], None, async |v| {
        let snapshot = stores_of(&parts);
        let tell = |_| {
            calls.set(calls.get() + 1);
            let n = calls.get();
            if (3..20).contains(&n) {
                // First the one, then the other, as a store and its list.
                let mut f = if n.is_multiple_of(2) { last.clone() } else { first.clone() };
                let end = f.capacity() - SECTOR;
                block_on(f.write((end + 16 * n as usize) as u32, &[n as u8; 16])).unwrap();
                moments.push(snapshot.iter().flat_map(Flash::bytes).collect());
            }
        };
        let a = about(BackupKind::ByHand, DAY, 641);
        let name = backup::make(&mut Held(v), &mut parts, &a, &stamp, &mut Memory::new().room(), tell, || false)
            .await
            .unwrap();
        let file = read(v, &name);
        assert!(moments.iter().any(|m| m[..] == file[SECTOR..]), "a mixture of several moments");
        check(v, &name, &stamp).unwrap();
    });
    assert!(moments.len() > 10);
}

fn stores_of(parts: &[Part<Flash>]) -> Vec<Flash> {
    parts.iter().map(|p| p.flash.clone()).collect()
}

/// It never ends while the flash never rests, and leaves nothing behind.
#[test]
fn a_restless_flash_and_a_stop_leave_what_was_there() {
    let (stamp, _) = lock(1);
    let mut parts = stores(9);
    on(&cards()[0], None, async |v| {
        let a = about(BackupKind::ByHand, DAY, 1);
        make(v, &mut parts, &a, &stamp).unwrap();
        let mut f = parts[0].flash.clone();
        let mut n = 0u32;
        let tell = |_| {
            n += 1;
            let at = 3 * SECTOR as u32;
            block_on(f.erase(at, at + SECTOR as u32)).unwrap();
            block_on(f.write(at, &n.to_le_bytes())).unwrap();
        };
        let a = about(BackupKind::ByHand, DAY, 2);
        let done = backup::make(&mut Held(v), &mut parts, &a, &stamp, &mut Memory::new().room(), tell, || false).await;
        assert_eq!(done, Err(Failed::Busy));
        let left = Cell::new(7);
        let stop = || left.replace(left.get() - 1) == 1;
        let done = backup::make(&mut Held(v), &mut parts, &a, &stamp, &mut Memory::new().room(), |_| (), stop).await;
        assert_eq!(done, Err(Failed::Stopped));
        assert_eq!(names(v, &stamp), ["2026-12-24 00.01.hbk"]);
        assert!(!v.exists(&format!("{FOLDER}/new.part")).await.unwrap());
    });
}

/// The power goes after every single sector that is written to the card.
#[test]
fn a_cut_leaves_the_backups_before() {
    let (stamp, _) = lock(1);
    for card in cards() {
        let mut parts = stores(9);
        let days: Vec<Day> = (DAY - 9..DAY).collect();
        // So many that the new one pushes an old one out.
        let (_, disk) = on(&card, None, async |v| {
            for d in &days {
                make(v, &mut parts, &about(BackupKind::Night, *d, 180), &stamp).unwrap();
            }
        });
        let before = disk.inner.freeze();
        let (old, _) = on(&before, None, async |v| names(v, &stamp));
        let mut cut = 0;
        loop {
            let (done, disk) =
                on(&before, Some(cut), async |v| make(v, &mut parts, &about(BackupKind::Night, DAY, 180), &stamp));
            on(&disk.inner.freeze(), None, async |v| {
                let all = names(v, &stamp);
                let new = "2026-12-24 03.00.hbk";
                // An old one goes only once the new one is there.
                if !all.iter().any(|n| n == new) {
                    assert_eq!(all, old, "cut after {cut}");
                }
                for n in &all {
                    check(v, n, &stamp).unwrap_or_else(|e| panic!("{n} cut after {cut}: {e:?}"));
                }
                // And the next one works.
                make(v, &mut parts, &about(BackupKind::Night, DAY + 1, 180), &stamp).unwrap();
                assert!(!v.exists(&format!("{FOLDER}/new.part")).await.unwrap());
            });
            if done.is_ok() && cut > 60 {
                break;
            }
            cut += 1;
        }
    }
}

#[test]
fn a_full_card_loses_nothing() {
    let (stamp, _) = lock(1);
    let mut parts = stores(9);
    on(&cards()[0], None, async |v| {
        make(v, &mut parts, &about(BackupKind::Night, DAY, 180), &stamp).unwrap();
        // All but some sectors of it.
        let mut f = v.open("/fill", OpenMode::CreateNew).await.unwrap();
        let free = v.free_bytes().await.unwrap() - 20_000;
        v.set_len(&mut f, free).await.unwrap();
        v.close(f).await.unwrap();
        assert_eq!(make(v, &mut parts, &about(BackupKind::Night, DAY + 1, 180), &stamp), Err(Failed::Full));
        assert_eq!(names(v, &stamp), ["2026-12-24 03.00.hbk"]);
        check(v, "2026-12-24 03.00.hbk", &stamp).unwrap();
    });
}

/// Seven days and four weeks, and by hand the last four. Strangers stay.
#[test]
fn old_ones_go() {
    let (stamp, _) = lock(1);
    let other = lock(2).0;
    let mut parts = stores(9);
    on(&cards()[0], None, async |v| {
        make(v, &mut parts, &about(BackupKind::Night, DAY - 300, 180), &other).unwrap();
        make(v, &mut parts, &about(BackupKind::Night, DAY - 299, 180), &other).unwrap();
        // The clock was wrong once.
        make(v, &mut parts, &about(BackupKind::Night, DAY + 4000, 180), &stamp).unwrap();
        for i in 0..6 {
            make(v, &mut parts, &about(BackupKind::ByHand, DAY - 200 + i, 600), &stamp).unwrap();
            make(v, &mut parts, &about(BackupKind::Before, DAY - 200 + i, 700), &stamp).unwrap();
        }
        write(v, "holiday.hbk", b"something of the owner's");
        for d in DAY - 60..=DAY {
            make(v, &mut parts, &about(BackupKind::Night, d, 180), &stamp).unwrap();
        }
        let all = look(v, &stamp);
        let days = |kind, own| -> Vec<Day> {
            let good = all.iter().filter(|f| f.row.fit == BackupFit::Good && f.row.kind == kind);
            good.filter(|f| f.row.own == Some(own)).map(|f| f.row.at.day - DAY).collect()
        };
        // Christmas Eve of 2026 is a Thursday: the Sundays before are 4, 11 and 18 days earlier.
        assert_eq!(days(BackupKind::Night, true), [4000, 0, -1, -2, -3, -4, -5, -6, -11, -18]);
        assert_eq!(days(BackupKind::ByHand, true), [-195, -196, -197, -198]);
        assert_eq!(days(BackupKind::Before, true), [-195, -196]);
        assert_eq!(days(BackupKind::Night, false), [-299, -300]);
        assert!(v.exists(&format!("{FOLDER}/holiday.hbk")).await.unwrap());
    });
}

/// Every byte of the head, and some of the rest; and files that end early.
#[test]
fn a_damaged_file_is_refused() {
    let (stamp, _) = lock(1);
    let mut parts = stores(9);
    on(&cards()[0], None, async |v| {
        let name = make(v, &mut parts, &about(BackupKind::ByHand, DAY, 641), &stamp).unwrap();
        let good = read(v, &name);
        let places = (0..300).chain((300..good.len()).step_by(997)).chain([good.len() - 1]);
        for at in places {
            let mut bad = good.clone();
            bad[at] ^= 0x10;
            write(v, "bad.hbk", &bad);
            assert!(check(v, "bad.hbk", &stamp).is_err(), "byte {at}");
        }
        for len in [0, 1, 100, SECTOR - 1, SECTOR, SECTOR + 1, good.len() - SECTOR, good.len() - 1] {
            write(v, "bad.hbk", &good[..len]);
            assert_eq!(check(v, "bad.hbk", &stamp), Err(Failed::Damaged), "{len} bytes");
            let list = look(v, &stamp);
            let row = list.iter().find(|f| f.name.as_str() == "bad.hbk").unwrap().row;
            assert_eq!(row.fit, BackupFit::Damaged);
        }
        let mut long = good.clone();
        long.extend([0; SECTOR]);
        write(v, "bad.hbk", &long);
        assert_eq!(check(v, "bad.hbk", &stamp), Err(Failed::Damaged));
        // Somebody who can count check sums changes what is not sealed.
        use sha2::{Digest, Sha256};
        let mut forged = good.clone();
        forged[24] ^= 1;
        let sum = Sha256::digest(&forged[..SECTOR - 32]);
        forged[SECTOR - 32..SECTOR].copy_from_slice(&sum);
        write(v, "bad.hbk", &forged);
        assert_eq!(check(v, "bad.hbk", &stamp), Err(Failed::Damaged));
        assert!(check(v, "bad.hbk", &lock(2).0).is_ok(), "nobody else can tell");
        // A later form.
        let mut later = good.clone();
        later[8] = 2;
        let sum = Sha256::digest(&later[..SECTOR - 32]);
        later[SECTOR - 32..SECTOR].copy_from_slice(&sum);
        write(v, "bad.hbk", &later);
        assert_eq!(check(v, "bad.hbk", &stamp), Err(Failed::Newer));
        assert!(check(v, &name, &stamp).is_ok());
    });
}

/// A device with other contents than the backup, and the slot of its other
/// firmware, in which something lies.
struct Device {
    parts: Vec<Part<Flash>>,
    lock: Flash,
    slot: Flash,
}

impl Device {
    fn new() -> Self {
        let slot = store(14, 0x77);
        Self { parts: stores(0x41), lock: lock(1).1, slot }
    }

    /// The same bytes in other chips.
    fn copy(&self) -> Self {
        let copy = |f: &Flash| {
            let b = f.bytes();
            let new = Flash::new(b.len());
            assert!(new.restore(0, &b));
            new
        };
        let parts = self.parts.iter().map(|p| Part { id: p.id, flash: copy(&p.flash) }).collect();
        Self { parts, lock: copy(&self.lock), slot: copy(&self.slot) }
    }

    fn all(&self) -> Vec<Flash> {
        let parts = self.parts.iter().map(|p| p.flash.clone());
        parts.chain([self.lock.clone(), self.slot.clone()]).collect()
    }

    /// What a start does before anything is opened.
    fn start(&mut self) -> Result<Resumed, Failed> {
        let Self { parts, lock, slot } = self;
        block_on(restore::resume(slot, parts, lock, &mut Memory::new().room(), |_| ()))
    }

    /// And to its end.
    fn finish(&mut self) -> Option<After> {
        let first = self.start().unwrap();
        let Resumed::Tidy(after) = first else {
            if first == Resumed::Sweep {
                block_on(restore::sweep(&mut self.slot, &mut Memory::new().room())).unwrap();
            }
            return None;
        };
        // Nothing was said to be done yet.
        assert_eq!(self.start(), Ok(first));
        block_on(restore::tidied(&mut self.slot)).unwrap();
        assert_eq!(self.start(), Ok(Resumed::Sweep));
        block_on(restore::sweep(&mut self.slot, &mut Memory::new().room())).unwrap();
        Some(after)
    }
}

/// Runs `f` on copies of the device with the power going after every step in
/// one of its chips: between two steps, or in the middle of one, which is then
/// half done. At the start after it the power may go once more.
fn cut_everywhere(before: &Device, mut f: impl FnMut(&mut Device) -> bool, mut then: impl FnMut(&mut Device, &str)) {
    let cut =
        |chip: &Flash, torn: bool, step: u32| if torn { chip.tear_after(step) } else { chip.cut_after(Some(step)) };
    for (chip, torn) in (0..before.all().len()).flat_map(|c| [(c, false), (c, true)]) {
        let mut step = 0;
        loop {
            let mut d = before.copy();
            cut(&d.all()[chip], torn, step);
            let done = f(&mut d);
            d.all()[chip].cut_after(None);
            if step % 2 == 1 {
                d.all().iter().for_each(|c| cut(c, torn, step / 2));
                _ = d.start();
                d.all().iter().for_each(|c| c.cut_after(None));
            }
            then(&mut d, &format!("chip {chip}, cut after {step}, torn: {torn}"));
            if done {
                break;
            }
            // Each erased sector, and some of the 256 pieces of each written one.
            step += 3;
        }
    }
}

fn order(v: &mut Vol<'_>, name: &str, head: &Head, way: &Way, d: &mut Device) -> Result<(), Failed> {
    let known: Vec<_> = d.parts.iter().map(|p| (p.id, p.flash.capacity() as u32)).collect();
    let mut memory = Memory::new();
    let mut room = memory.room();
    block_on(async {
        let laid = restore::lay(&mut Held(v), (name, head), (way, 2), &known, &mut d.slot, &mut room, |_| ()).await?;
        laid.order(&mut d.slot, &mut room).await
    })
}

/// Nothing of the owner's is in the slot. Where the backup had nothing, there
/// is still what was there before.
fn is_swept(slot: &Flash, backup: &[u8]) -> bool {
    let slot = slot.bytes();
    let mut pairs = slot.chunks(SECTOR).zip(backup.chunks(SECTOR));
    pairs.all(|(s, b)| b.iter().all(|b| *b == 0xff) || s.iter().all(|b| *b == 0xff))
}

/// The heart of it: wherever the power goes, the device has either all of the
/// old or all of the new.
#[test]
fn going_back_survives_every_cut() {
    let (stamp, _) = lock(1);
    let mut saved = stores(9);
    let want = bytes(&saved);
    on(&cards()[0], None, async |v| {
        let name = make(v, &mut saved, &about(BackupKind::ByHand, DAY, 641), &stamp).unwrap();
        let head = check(v, &name, &stamp).unwrap();
        let fresh = Device::new();
        let (old, lock) = (bytes(&fresh.parts), fresh.lock.bytes());
        assert_ne!(old, want);

        // While it is laid ready.
        let cut = |d: &mut Device| order(v, &name, &head, &Way::Whole, d).is_ok();
        let (mut olds, mut news) = (0, 0);
        cut_everywhere(&fresh, cut, |d, when| {
            assert_eq!(bytes(&d.parts), old, "{when}: touched too early");
            match d.finish() {
                None => olds += usize::from(bytes(&d.parts) == old),
                Some(a) => {
                    assert_eq!(a, After { at: head.at, drop_sealed: false, model: 2 });
                    news += usize::from(bytes(&d.parts) == want);
                }
            }
            assert!(bytes(&d.parts) == old || bytes(&d.parts) == want, "{when}");
        });
        assert!(olds > 10 && news > 0, "{olds} {news}");

        // While it is put in place, and while what is left is erased.
        let mut ready = fresh.copy();
        order(v, &name, &head, &Way::Whole, &mut ready).unwrap();
        cut_everywhere(
            &ready,
            |d| d.start().is_ok(),
            |d, when| {
                assert!(d.finish().is_some(), "{when}: forgotten");
                assert_eq!(bytes(&d.parts), want, "{when}");
                assert_eq!(d.lock.bytes(), lock, "{when}");
                assert!(is_swept(&d.slot, &want), "{when}: something is left");
                assert_eq!(d.start(), Ok(Resumed::Nothing), "{when}");
            },
        );
        ready.start().unwrap();
        block_on(restore::tidied(&mut ready.slot)).unwrap();
        cut_everywhere(
            &ready,
            |d| block_on(restore::sweep(&mut d.slot, &mut Memory::new().room())).is_ok(),
            |d, when| {
                assert_eq!(d.finish(), None, "{when}");
                assert_eq!(bytes(&d.parts), want, "{when}");
                assert!(is_swept(&d.slot, &want), "{when}: something is left");
            },
        );
    });
}

/// The same with the sheet of another lock, which takes the place of this one.
#[test]
fn the_other_lock_comes_along_at_every_cut() {
    let (stamp, _) = lock(2);
    let mut saved = stores(9);
    on(&cards()[0], None, async |v| {
        let name = make(v, &mut saved, &about(BackupKind::ByHand, DAY, 641), &stamp).unwrap();
        let head = check(v, &name, &stamp).unwrap();
        let sheet = *lock(2).1.bytes().first_chunk().unwrap();
        let mut whole = Device::new();
        order(v, &name, &head, &Way::Sheet(sheet), &mut whole).unwrap();
        let ready = whole.copy();
        whole.finish().unwrap();
        assert_ne!(whole.lock.bytes(), ready.lock.bytes());
        cut_everywhere(
            &ready,
            |d| d.start().is_ok(),
            |d, when| {
                assert!(d.finish().is_some(), "{when}: forgotten");
                assert_eq!(bytes(&d.parts), bytes(&whole.parts), "{when}");
                assert_eq!(d.lock.bytes(), whole.lock.bytes(), "{when}");
            },
        );
    });
}

/// What is sealed stays out if nobody can open it, and so does the lock.
#[test]
fn what_another_lock_has_sealed_stays_out() {
    let (stamp, _) = lock(2);
    let mut saved = stores(9);
    on(&cards()[0], None, async |v| {
        let name = make(v, &mut saved, &about(BackupKind::ByHand, DAY, 641), &stamp).unwrap();
        let head = check(v, &name, &stamp).unwrap();
        let mut d = Device::new();
        let (own, lock) = (d.parts[1].flash.bytes(), d.lock.bytes());
        order(v, &name, &head, &Way::Open, &mut d).unwrap();
        assert!(d.finish().unwrap().drop_sealed);
        assert_eq!(d.parts[0].flash.bytes(), saved[0].flash.bytes());
        assert_eq!(d.parts[1].flash.bytes(), own, "the messages are those of this device");
        assert_eq!(d.parts[2].flash.bytes(), saved[2].flash.bytes());
        assert_eq!(d.lock.bytes(), lock);
    });
}

/// A store of another size, a file that changed after the question, and a slot
/// that is too small: nothing happens.
#[test]
fn what_does_not_fit_is_left_alone() {
    let (stamp, _) = lock(1);
    let mut saved = stores(9);
    on(&cards()[0], None, async |v| {
        let name = make(v, &mut saved, &about(BackupKind::ByHand, DAY, 641), &stamp).unwrap();
        let head = check(v, &name, &stamp).unwrap();
        let mut d = Device::new();
        d.parts[2].flash = store(3, 1);
        assert_eq!(order(v, &name, &head, &Way::Whole, &mut d), Err(Failed::Newer));
        assert_eq!(d.start(), Ok(Resumed::Nothing));

        let mut d = Device::new();
        d.slot = store(8, 1);
        assert_eq!(order(v, &name, &head, &Way::Whole, &mut d), Err(Failed::Flash));
        assert_eq!(d.start(), Ok(Resumed::Nothing));

        let good = read(v, &name);
        let mut other = good.clone();
        other[SECTOR + 5] ^= 1;
        write(v, &name, &other);
        let mut d = Device::new();
        assert_eq!(order(v, &name, &head, &Way::Whole, &mut d), Err(Failed::Damaged));
        assert_eq!(d.start(), Ok(Resumed::Nothing));
        // The slot loses a bit between the order and the start.
        write(v, &name, &good);
        let mut d = Device::new();
        let old = bytes(&d.parts);
        order(v, &name, &head, &Way::Whole, &mut d).unwrap();
        block_on(d.slot.write(0, &[0; 4])).unwrap();
        assert_eq!(d.start(), Ok(Resumed::Nothing));
        assert_eq!(bytes(&d.parts), old);
    });
}

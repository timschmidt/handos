use super::*;
use crate::keys::State;
use crate::testing::{Broken, Flash, Shared, TEARS, TestRandom, Xorshift, run};

const FAST: Cost = Cost { kib: 8, passes: 1 };
const DEVICE: &[u8] = b"";

fn memory() -> [Block; 8] {
    [Block::new(); 8]
}

fn code(text: &str) -> NewCode {
    code_on(text, DEVICE)
}

fn code_on(text: &str, device: &[u8]) -> NewCode {
    let style = if text.is_empty() { Style::Off } else { Style::Pin };
    let mut c = NewCode::new(style, FAST, &mut TestRandom(Xorshift(text.len() as u64 + 5))).unwrap();
    c.derive(text.as_bytes(), device, &mut memory()).unwrap();
    c
}

/// A lock with this PIN, and the key for private records that belongs to it.
fn new_lock(pin: &str) -> (Lock<Flash>, [u8; 32]) {
    let mut keys = Keys::new();
    let lock = run(Lock::create(Flash::new(4), &mut code(pin), &mut TestRandom::new(), 0, &mut keys)).unwrap();
    let key = *keys.records().unwrap();
    (lock, key)
}

fn attempt(lock: &mut Lock<Flash>, pin: &str, now: u64) -> Result<Attempt, Error> {
    let mut a = run(lock.begin(now))?;
    a.derive(pin.as_bytes(), DEVICE, &mut memory())?;
    Ok(a)
}

fn unlock(lock: &mut Lock<Flash>, pin: &str, now: u64) -> Result<[u8; 32], Error> {
    let mut a = attempt(lock, pin, now)?;
    let mut keys = Keys::new();
    let r = run(lock.unlock(&mut a, now, &mut keys));
    assert_eq!(keys.state() == State::Open, r.is_ok());
    r.map(|()| *keys.records().unwrap())
}

const LATE: u64 = 1 << 40;

#[test]
fn a_life() {
    let mut random = TestRandom::new();
    let (mut lock, key) = new_lock("2580");
    assert_eq!((lock.style(), lock.cost(), lock.has_recovery(), lock.failures()), (Style::Pin, FAST, false, 0));
    assert_eq!(unlock(&mut lock, "2580", 1), Ok(key));
    assert_eq!(unlock(&mut lock, "2581", 1), Err(Error::Wrong(0)));
    assert_eq!(unlock(&mut lock, "", 1), Err(Error::Wrong(0)), "too short to be right, but counted");
    assert_eq!(lock.failures(), 2);

    // Another PIN: same keys.
    let mut a = attempt(&mut lock, "2580", 1).unwrap();
    run(lock.change(&mut a, &mut code("a longer phrase"), &mut random, 1)).unwrap();
    assert_eq!(unlock(&mut lock, "2580", 1), Err(Error::Wrong(0)));
    assert_eq!(unlock(&mut lock, "a longer phrase", 1), Ok(key));
    // A change needs the present PIN.
    let mut a = attempt(&mut lock, "2580", 1).unwrap();
    assert_eq!(run(lock.change(&mut a, &mut code("9999"), &mut random, 1)), Err(Error::Wrong(0)));

    // A recovery code, written down and typed again.
    let mut a = attempt(&mut lock, "a longer phrase", 1).unwrap();
    let mut recovery = RecoveryCode::new();
    run(lock.add_recovery(&mut a, &mut recovery, &mut random, 1)).unwrap();
    // An attempt works once, right or wrong.
    assert_eq!(a.derive(b"2580", DEVICE, &mut memory()), Err(Error::Locked));
    assert_eq!(run(lock.unlock(&mut a, 1, &mut Keys::new())), Err(Error::Locked));
    let mut b = [0; 34];
    let written = recovery.write(&mut b).to_string();
    assert_eq!((written.len(), written.split('-').count()), (34, 7));
    let mut typed = RecoveryCode::new();
    typed.read(&written.to_lowercase().replace('-', " ")).unwrap();
    let mut keys = Keys::new();
    run(lock.recover(&typed, &mut code("1111"), &mut random, 1, &mut keys)).unwrap();
    assert_eq!(keys.records(), Ok(&key));
    let mut lock = run(Lock::mount(lock.release(), 0)).unwrap();
    assert_eq!(unlock(&mut lock, "1111", 1), Ok(key));

    // Its backup opens on another device, with the code only.
    let backup = lock.backup().unwrap();
    let mut keys = Keys::new();
    let restore = |code_: &RecoveryCode, keys: &mut Keys| {
        run(Lock::restore(Flash::new(4), &backup, code_, &mut code("3333"), &mut TestRandom::new(), 0, keys))
            .map(|_| ())
    };
    restore(&typed, &mut keys).unwrap();
    assert_eq!(keys.records(), Ok(&key));
    assert_eq!(restore(&RecoveryCode(Secret([1; 16])), &mut Keys::new()), Err(Error::Wrong(0)));

    let mut a = attempt(&mut lock, "1111", 1).unwrap();
    run(lock.remove_recovery(&mut a, 1)).unwrap();
    assert!(!lock.has_recovery() && lock.backup().is_none());
    assert_eq!(run(lock.recover(&typed, &mut code("1112"), &mut random, 1, &mut Keys::new())), Err(Error::NotSetUp));

    // Off, and on again.
    let mut a = attempt(&mut lock, "1111", 1).unwrap();
    run(lock.change(&mut a, &mut code(""), &mut random, 1)).unwrap();
    assert_eq!(lock.style(), Style::Off);
    assert_eq!(unlock(&mut lock, "", 1), Ok(key));
    let mut a = attempt(&mut lock, "", 1).unwrap();
    run(lock.change(&mut a, &mut code("4444"), &mut random, 1)).unwrap();
    assert_eq!(unlock(&mut lock, "", 1), Err(Error::Wrong(0)));
    assert_eq!(unlock(&mut lock, "4444", 1), Ok(key));

    let flash = run(lock.destroy()).unwrap();
    assert_eq!(run(Lock::mount(flash, 0)).err(), Some(Error::NotSetUp));
}

#[test]
fn slips_in_a_recovery_code_are_noticed() {
    let code = RecoveryCode(Secret(core::array::from_fn(|i| i as u8 * 17)));
    let mut b = [0; 34];
    let good = code.write(&mut b).to_string();
    let read = |typed: &str| {
        let mut c = RecoveryCode::new();
        c.read(typed).map(|()| c.0.0)
    };
    assert_eq!(read(&good), Ok(code.0.0));
    let mut missed = 0;
    for (i, _) in good.char_indices().filter(|(_, c)| *c != '-') {
        for c in "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".chars() {
            let mut typed = good.clone();
            typed.replace_range(i..=i, &c.to_string());
            missed += u32::from(typed != good && read(&typed).is_ok());
        }
    }
    // 868 slips, of which 12 bits let one in 4096 pass.
    assert!(missed <= 2, "{missed}");
    for typed in ["", "AAAA", &good[..33], &format!("{good}A"), "????-", "0000-0000-0000-0000-0000-0000-0000"] {
        assert_eq!(read(typed), Err(Error::Malformed));
    }
}

#[test]
fn tied_to_a_device() {
    let mut keys = Keys::new();
    let flash = Flash::new(4);
    let mut lock =
        run(Lock::create(flash, &mut code_on("2580", b"chip A"), &mut TestRandom::new(), 0, &mut keys)).unwrap();
    let mut try_on = |device: &[u8]| {
        let mut a = run(lock.begin(LATE)).unwrap();
        a.derive(b"2580", device, &mut memory())?;
        run(lock.unlock(&mut a, LATE, &mut Keys::new()))
    };
    assert_eq!(try_on(b"chip B"), Err(Error::OtherDevice));
    assert_eq!(try_on(b""), Err(Error::OtherDevice));
    assert_eq!(try_on(b"chip A"), Ok(()));
}

#[test]
fn waits_survive_restarts() {
    let (mut lock, key) = new_lock("2580");
    for n in 1..=3 {
        assert_eq!(unlock(&mut lock, "0000", 1000), Err(Error::Wrong(0)));
        assert_eq!(lock.failures(), n);
    }
    assert_eq!(unlock(&mut lock, "0000", 1000), Err(Error::Wrong(30_000)));
    // Even the right one has to wait now, and asking does not count.
    assert_eq!(unlock(&mut lock, "2580", 30_999), Err(Error::Wait(1)));
    assert_eq!(lock.failures(), 4);
    // After a restart the clock begins at zero, and so does the wait.
    let mut lock = run(Lock::mount(lock.release(), 0)).unwrap();
    assert_eq!((lock.failures(), lock.wait(0)), (4, 30_000));
    assert_eq!(unlock(&mut lock, "2580", 29_999), Err(Error::Wait(1)));
    let mut now = 30_000;
    for wait in [60_000, 300_000, 900_000, 3_600_000, 3_600_000, 3_600_000] {
        assert_eq!(unlock(&mut lock, "0000", now), Err(Error::Wrong(wait)));
        now += wait;
    }
    assert_eq!(unlock(&mut lock, "2580", now), Ok(key));
    assert_eq!((lock.failures(), lock.wait(now)), (0, 0));
}

/// Switching off right after typing, before the answer: every try counts.
#[test]
fn pulling_the_battery_saves_no_try() {
    let (lock, _) = new_lock("2580");
    let mut flash = lock.release();
    for n in 1..300 {
        let mut lock = run(Lock::mount(flash, 0)).unwrap();
        let now = lock.wait(0);
        assert_eq!(now, delay(n - 1));
        let a = attempt(&mut lock, "2580", now).unwrap();
        drop(a);
        assert_eq!((lock.failures(), lock.wait(now)), (n, delay(n)));
        flash = lock.release();
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Do {
    Wrong,
    Right,
    Change,
    AddRecovery,
    Settle,
    RemoveRecovery,
    Recover,
    Destroy,
}

/// Every operation, cut at every step in every way. Afterwards the owner
/// gets in with the old or the new PIN, never with both, never with none.
#[test]
fn cuts() {
    let (mut lock, key) = new_lock("2580");
    let mut a = attempt(&mut lock, "2580", 0).unwrap();
    let mut recovery = RecoveryCode::new();
    run(lock.add_recovery(&mut a, &mut recovery, &mut TestRandom::new(), 0)).unwrap();
    let start = lock.release();
    let mut seeds = Xorshift(3);
    let mut count = 0;
    for what in
        [Do::Wrong, Do::Right, Do::Change, Do::AddRecovery, Do::Settle, Do::RemoveRecovery, Do::Recover, Do::Destroy]
    {
        for tear in TEARS {
            for step in 1.. {
                let mut cut = false;
                for _ in 0..8 {
                    let mut flash = start.clone();
                    flash.random = Xorshift(seeds.next() | 1);
                    flash.cut = Some((flash.steps + step, tear));
                    let mut lock = run(Lock::mount(flash, 0)).unwrap();
                    let old = lock.sheet;
                    let mut random = TestRandom(Xorshift(seeds.next() | 1));
                    let pin = if what == Do::Wrong { "0000" } else { "2580" };
                    let mut added = RecoveryCode::new();
                    let mut is_added = false;
                    let mut fresh_keys = Keys::new();
                    if what == Do::Recover {
                        let _ = run(lock.recover(&recovery, &mut code("1111"), &mut random, 0, &mut fresh_keys));
                    } else if what == Do::Destroy {
                        let _ = run(lock.flash.erase(0, 2 * SECTOR));
                    } else if let Ok(mut a) = attempt(&mut lock, pin, 0) {
                        let _ = match what {
                            Do::Change => run(lock.change(&mut a, &mut code("1111"), &mut random, 0)),
                            Do::AddRecovery => {
                                run(lock.add_recovery(&mut a, &mut added, &mut random, 0)).map(|()| is_added = true)
                            }
                            Do::Settle => run(lock.draft(&mut a, Some(&mut code("1111")), &mut added, &mut random, 0))
                                .and_then(|d| run(lock.settle(&d)))
                                .map(|()| is_added = true),
                            Do::RemoveRecovery => run(lock.remove_recovery(&mut a, 0)),
                            _ => run(lock.unlock(&mut a, 0, &mut fresh_keys)),
                        };
                    }
                    let mut flash = lock.release();
                    cut = flash.off;
                    flash.power_on();
                    let mut lock = match run(Lock::mount(flash, 0)) {
                        Ok(l) => l,
                        Err(e) => {
                            assert_eq!(what, Do::Destroy, "{e:?}");
                            continue;
                        }
                    };
                    assert!(lock.failures() <= 2);
                    let works = ["2580", "1111"].map(|pin| unlock(&mut lock, pin, LATE) == Ok(key));
                    let may_change = matches!(what, Do::Change | Do::Settle | Do::Recover);
                    assert!(works == [true, false] || may_change && works == [false, true], "{what:?} {works:?}");
                    if !cut {
                        assert_eq!(works[1], may_change);
                    }
                    assert_eq!(lock.good, [true; 2], "mended");
                    let now = lock.sheet;
                    if is_added {
                        let mut keys = Keys::new();
                        run(lock.recover(&added, &mut code("7777"), &mut random, LATE, &mut keys)).unwrap();
                        assert_eq!(keys.records(), Ok(&key));
                    }
                    // What the old PIN could open is gone from the flash.
                    if now.generation != old.generation && now.by_code != old.by_code {
                        let f = lock.release();
                        assert!(!f.data.windows(24).any(|w| w == &old.by_code[1..25]), "old wrapping left");
                    }
                    count += 1;
                }
                if !cut {
                    break;
                }
            }
        }
    }
    assert!(count > 500, "{count}");
}

/// A draft changes nothing by itself, and one that was made before the PIN
/// changed brings back no old one.
#[test]
fn a_draft_counts_once_it_is_settled() {
    let (mut lock, key) = new_lock("2580");
    let mut random = TestRandom::new();
    let mut papers = [RecoveryCode::new(), RecoveryCode::new()];
    let mut a = attempt(&mut lock, "2580", 0).unwrap();
    run(lock.add_recovery(&mut a, &mut papers[0], &mut random, 0)).unwrap();
    let mut a = attempt(&mut lock, "2580", 0).unwrap();
    let draft = run(lock.draft(&mut a, None, &mut papers[1], &mut random, 0)).unwrap();
    let opens = |lock: &mut Lock<Flash>, paper: &RecoveryCode, pin: &str| {
        let mut keys = Keys::new();
        let done = run(lock.recover(paper, &mut code(pin), &mut TestRandom::new(), 0, &mut keys));
        done.is_ok() && keys.records() == Ok(&key)
    };
    assert!(!opens(&mut lock, &papers[1], "3691") && opens(&mut lock, &papers[0], "3691"));
    run(lock.settle(&draft)).unwrap();
    assert_eq!(unlock(&mut lock, "3691", LATE), Ok(key));
    assert!(!opens(&mut lock, &papers[0], "1111") && opens(&mut lock, &papers[1], "1111"));
}

/// The first set-up, cut anywhere: a whole lock or none, never a damaged one.
#[test]
fn set_up_cut() {
    for tear in TEARS {
        for step in 1.. {
            let mut flash = Flash::new(4);
            flash.cut = Some((step, tear));
            // The flash is lost with the error, so the test keeps its own.
            let shared = Shared::new(flash);
            let done =
                run(Lock::create(shared.clone(), &mut code("2580"), &mut TestRandom::new(), 0, &mut Keys::new()))
                    .is_ok();
            let mut flash = shared.0.borrow().clone();
            let cut = flash.off;
            flash.power_on();
            match run(Lock::mount(flash, 0)) {
                Ok(mut l) => assert!(unlock(&mut l, "2580", LATE).is_ok()),
                Err(e) => assert!(e == Error::NotSetUp && !done, "{e:?}"),
            }
            if !cut {
                assert!(done);
                break;
            }
        }
    }
}

#[test]
fn damage_to_one_copy_is_mended() {
    let (lock, key) = new_lock("2580");
    let start = lock.release();
    for sector in 0..2 {
        for at in 0..SHEET {
            let mut flash = start.clone();
            flash.damaged = true;
            flash.data[sector * 4096 + at] ^= 1 << (at % 8);
            let mut lock = run(Lock::mount(flash, 0)).unwrap();
            assert_eq!(lock.good, [true; 2]);
            assert_eq!(unlock(&mut lock, "2580", 0), Ok(key));
            let flash = lock.release();
            assert_eq!(flash.data[..SHEET], flash.data[4096..4096 + SHEET]);
        }
    }
}

#[test]
fn damage_to_both_never_opens_wrongly() {
    let (lock, key) = new_lock("2580");
    let start = lock.release();
    let mut random = Xorshift(8);
    for round in 0..3000 {
        let mut flash = start.clone();
        flash.damaged = true;
        for sector in 0..2 {
            for _ in 0..1 + round % 5 {
                flash.data[sector * 4096 + random.below(SHEET)] = random.next() as u8;
            }
        }
        if round % 10 == 0 {
            flash.data.fill_with(|| random.next() as u8);
        }
        match run(Lock::mount(flash, 0)) {
            Ok(mut l) => assert_eq!(unlock(&mut l, "2580", LATE), Ok(key)),
            Err(e) => assert_eq!(e, Error::Damaged),
        }
    }
    // Damage that fits its checksum, as only a person could make it.
    for at in 0..CHECK {
        let mut b: [u8; SHEET] = *start.data.first_chunk().unwrap();
        b[at] ^= 0x41;
        let hash = Sha256::digest(&b[..CHECK]);
        b[CHECK..].copy_from_slice(&hash[..8]);
        let Some(sheet) = Sheet::decode(&b) else { continue };
        let mut lock = run(Lock::mount(start.clone(), 0)).unwrap();
        lock.sheet = sheet;
        let mut m = memory();
        let mut a = run(lock.begin(0)).unwrap();
        if a.derive(b"2580", DEVICE, &mut m).is_ok() {
            let mut keys = Keys::new();
            if run(lock.unlock(&mut a, 0, &mut keys)).is_ok() {
                assert_eq!(keys.records(), Ok(&key));
            }
        }
    }
}

#[test]
fn a_dead_sector() {
    let (lock, key) = new_lock("2580");
    let mut flash = lock.release();
    flash.damaged = true;
    flash.data[0] = 0;
    // Mending fails, the owner gets in all the same.
    flash.bad_write = Some(0);
    let mut lock = run(Lock::mount(flash, 0)).unwrap();
    assert_eq!(lock.good, [false, true]);
    assert_eq!(unlock(&mut lock, "2580", 0), Ok(key));
    // A change goes to the bad copy first. If that fails, the old PIN stays.
    let mut a = attempt(&mut lock, "2580", 0).unwrap();
    // The next write is the counter's, the one after it the sheet.
    lock.flash.bad_write = Some(1);
    assert!(run(lock.change(&mut a, &mut code("1111"), &mut TestRandom::new(), 0)).is_err());
    let mut flash = lock.release();
    flash.bad_write = None;
    let mut lock = run(Lock::mount(flash, 0)).unwrap();
    assert_eq!(unlock(&mut lock, "2580", 0), Ok(key));
}

#[test]
fn a_try_that_cannot_be_counted_is_none() {
    let (mut lock, _) = new_lock("2580");
    (lock.flash.bad_write, lock.flash.worse) = (Some(0), true);
    assert!(matches!(run(lock.begin(0)), Err(Error::Flash(_))));
}

#[test]
fn a_broken_generator_makes_no_keys() {
    let r = run(Lock::create(Flash::new(4), &mut code("2580"), &mut Broken, 0, &mut Keys::new()));
    assert_eq!(r.err(), Some(Error::NoRandom));
    struct Zeros;
    impl Random for Zeros {
        fn fill(&mut self, _: &mut [u8]) -> Result<(), crate::NoRandom> {
            Ok(())
        }
    }
    let r = run(Lock::create(Flash::new(4), &mut code("2580"), &mut Zeros, 0, &mut Keys::new()));
    assert_eq!(r.err(), Some(Error::NoRandom));
}

#[test]
fn lengths() {
    let mut c = NewCode::new(Style::Pin, FAST, &mut TestRandom::new()).unwrap();
    assert_eq!(c.derive(b"123", b"", &mut memory()), Err(Error::Length));
    assert_eq!(c.derive(&[b'1'; 129], b"", &mut memory()), Err(Error::Length));
    // Never derived: refused.
    let r = run(Lock::create(Flash::new(4), &mut c, &mut TestRandom::new(), 0, &mut Keys::new()));
    assert_eq!(r.err(), Some(Error::Length));
    let r = run(Lock::create(Flash::new(3), &mut code("2580"), &mut TestRandom::new(), 0, &mut Keys::new()));
    assert_eq!(r.err(), Some(Error::NoSpace));
    assert_eq!(run(Lock::mount(Flash::new(4), 0)).err(), Some(Error::NotSetUp));
}

/// The form in flash is fixed: this sheet was written by the first version.
#[test]
fn sheet_form() {
    let sheet = Sheet {
        generation: 7,
        terms: Terms {
            style: Style::Passphrase,
            cost: Cost { kib: 2048, passes: 2 },
            device: [1, 2, 3, 4],
            salt: [5; 16],
        },
        by_code: [6; WRAPPED],
        by_recovery: Some([7; WRAPPED]),
    };
    let b = sheet.encode();
    let mut want = b"HVK1\x07\0\0\0\x02\0\0\0\0\x08\0\0\x02\0\0\0\x01\x02\x03\x04".to_vec();
    want.extend([5; 16]);
    want.extend([6; 73]);
    want.extend([7; 73]);
    want.push(1);
    want.resize(248, 0);
    assert_eq!(b[..248], want);
    assert_eq!(Sheet::decode(&b), Some(sheet));
}

/// A lock with a PIN and a recovery code, its backup, and its key for private records.
fn with_recovery(pin: &str) -> (Lock<Flash>, RecoveryCode, [u8; BACKUP], [u8; 32]) {
    let (mut lock, key) = new_lock(pin);
    let mut a = attempt(&mut lock, pin, 1).unwrap();
    let mut recovery = RecoveryCode::new();
    run(lock.add_recovery(&mut a, &mut recovery, &mut TestRandom(Xorshift(77)), 1)).unwrap();
    let backup = lock.backup().unwrap();
    (lock, recovery, backup, key)
}

#[test]
fn a_lock_takes_over_what_another_one_has_sealed() {
    let (_, recovery, backup, old_key) = with_recovery("2580");
    // Another device, with another master key.
    let mut keys = Keys::new();
    let mut random = TestRandom(Xorshift(99));
    let mut lock = run(Lock::create(Flash::new(4), &mut code("1111"), &mut random, 0, &mut keys)).unwrap();
    assert_ne!(*keys.records().unwrap(), old_key);

    let adopt = |lock: &mut Lock<Flash>, pin: &str, backup: &[u8; BACKUP], code_: &RecoveryCode, keys: &mut Keys| {
        let mut a = attempt(lock, pin, LATE)?;
        run(lock.adopt(&mut a, (backup, code_), &mut code("1111"), &mut TestRandom::new(), LATE, keys))
    };
    let mut none = Keys::new();
    let wrong = RecoveryCode(Secret([1; 16]));
    assert_eq!(adopt(&mut lock, "1112", &backup, &recovery, &mut none), Err(Error::Wrong(0)), "another PIN");
    assert_eq!(adopt(&mut lock, "1111", &backup, &wrong, &mut none), Err(Error::Wrong(0)), "another code");
    assert_eq!(adopt(&mut lock, "1111", &[0; BACKUP], &recovery, &mut none), Err(Error::Malformed));
    assert_eq!(none.state(), State::Empty);
    let mut theirs = Keys::new();
    let sheet = adopt(&mut lock, "1111", &backup, &recovery, &mut theirs).unwrap();
    assert_eq!(*theirs.records().unwrap(), old_key);
    // So far it was only a sheet of paper.
    assert_eq!(unlock(&mut lock, "1111", LATE), Ok(*keys.records().unwrap()));

    // Cut anywhere, it is done again and ends the same.
    let before = lock.release();
    for tear in TEARS {
        for step in 1.. {
            let mut flash = before.clone();
            (flash.steps, flash.cut) = (0, Some((step, tear)));
            let done = run(Lock::place(&mut flash, &sheet));
            flash.power_on();
            run(Lock::place(&mut flash, &sheet)).unwrap();
            let mut lock = run(Lock::mount(flash, 0)).unwrap();
            assert_eq!((lock.failures(), lock.backup()), (0, Some(backup)), "cut at step {step}");
            assert_eq!(unlock(&mut lock, "1111", LATE), Ok(old_key), "cut at step {step}");
            if done.is_ok() {
                assert!(step > 5, "{step}");
                break;
            }
        }
    }

    // Over a partition that holds no lock, or a broken one.
    for fill in [0xff, 0, 0x5a] {
        let mut flash = Flash::new(4);
        flash.data.fill(fill);
        run(Lock::place(&mut flash, &sheet)).unwrap();
        assert_eq!(unlock(&mut run(Lock::mount(flash, 0)).unwrap(), "1111", LATE), Ok(old_key));
    }
    let mut damaged = sheet;
    damaged[60] ^= 1;
    assert_eq!(run(Lock::place(&mut Flash::new(4), &damaged)), Err(Error::Malformed));
}

#[test]
fn a_stamp_belongs_to_one_lock() {
    use crate::stamp::Stamp;
    let stamp = |lock: &mut Lock<Flash>, pin: &str| {
        let mut keys = Keys::new();
        let mut a = attempt(lock, pin, LATE).unwrap();
        run(lock.unlock(&mut a, LATE, &mut keys)).unwrap();
        // Nobody has to open the vault for a backup at night.
        keys.lock();
        Stamp::of(&keys).unwrap()
    };
    assert_eq!(Stamp::of(&Keys::new()).err(), Some(Error::Locked));
    let (mut lock, ..) = with_recovery("2580");
    let one = stamp(&mut lock, "2580");
    let tag = one.tag(b"what").unwrap();
    // Another PIN changes nothing about it.
    let mut a = attempt(&mut lock, "2580", LATE).unwrap();
    run(lock.change(&mut a, &mut code("31415"), &mut TestRandom::new(), LATE)).unwrap();
    let same = stamp(&mut lock, "31415");
    assert_eq!(same.id, one.id);
    assert!(same.fits(b"what", &tag) && !same.fits(b"That", &tag));
    let mut random = TestRandom(Xorshift(99));
    let mut theirs = run(Lock::create(Flash::new(4), &mut code("2580"), &mut random, 0, &mut Keys::new())).unwrap();
    let other = stamp(&mut theirs, "2580");
    assert!(other.id != one.id && !other.fits(b"what", &tag));
}

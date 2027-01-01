//! The card as a USB drive, through the page Card reader, with a computer that
//! speaks the real protocol.

use hand_apps::Id;
use hand_apps::services::*;
use hand_apps::strings::EN;
use hand_fs::host::{SparseDisk, blank};
use hand_fs::{CacheSlot, FsKind, MountOptions, OpenMode, Volume};
use hand_sim::card::{Card, put};
use hand_sim::machine::{Disk, Real, Sim, audio_model, start, start_unit};
use hand_sim::script;
use hand_sim::usb::{User, nobody};
use hand_usb::fake::{Computer, rest};
use std::cell::Cell;
use std::rc::Rc;

/// By the row of the page Storage.
const PAGE: &str = "notice usbgone; notice usb; key back; open settingspage 6; wait 300; tap 120 275; wait 300";
/// The one button of the page: Start, or End.
const BUTTON: &str = "tap 30 303; wait 300";
/// The question's button that says yes. Enter alone says no.
const YES: &str = "key right; key enter; wait 600";

fn boot(card: Card) -> Sim<Real> {
    let mut all = start(Disk::new(), Vec::new()).unwrap();
    all.1.insert(&mut all.0, Some(card)).unwrap();
    let mut s = Sim::new(all);
    s.started();
    s
}

fn play(s: &mut Sim<Real>, script: &str) -> Lent {
    script::run(s, script, 1).unwrap();
    s.stage.sys.lent()
}

fn cards() -> [Card; 2] {
    let all = [blank(FsKind::ExFat, 8, 64 << 11), blank(FsKind::Fat32, 1, 64 << 11)];
    all.map(|disk: SparseDisk| {
        let mut card = Card::Memory(disk);
        put(&mut card, "/Books/a.txt", b"words").unwrap();
        card
    })
}

fn fsck(card: Card) {
    if cfg!(feature = "tools") {
        let Card::Memory(disk) = &card else { unreachable!() };
        let exfat = &disk.sector(0)[3..8] == b"EXFAT";
        hand_testkit::tools::fsck(exfat, |path| disk.save(path).unwrap());
    }
}

fn song(len: u32) -> Vec<u8> {
    (0..len).map(|i| ((i * 31) >> 4) as u8).collect()
}

/// Plugs itself in, puts a file of this length on the card, and does the rest
/// then. `wrote` counts up after each 4 KB.
fn copies(len: u32, wrote: Rc<Cell<u32>>, then: impl AsyncFnOnce(Computer) + 'static) -> User {
    slowly(len, wrote, Rc::new(Cell::new(u32::MAX)), then)
}

/// The same, but no more of these pieces than it `may`.
fn slowly(len: u32, wrote: Rc<Cell<u32>>, may: Rc<Cell<u32>>, then: impl AsyncFnOnce(Computer) + 'static) -> User {
    Box::new(move |mut pc| {
        Box::pin(async move {
            pc.attach().await.unwrap();
            let mut cache = [CacheSlot::EMPTY; 8];
            let Ok(drive) = pc.drive().await else { return };
            let Ok(mut v) = Volume::mount(drive, &mut cache, MountOptions::default()).await else { return };
            let copy = async {
                _ = v.create_dir("/Music").await;
                let mut f = v.open("/Music/new.mp3", OpenMode::CreateNew).await?;
                for piece in song(len).chunks(4096) {
                    while wrote.get() >= may.get() {
                        rest(1).await;
                    }
                    v.write(&mut f, piece).await?;
                    wrote.set(wrote.get() + 1);
                }
                v.close(f).await
            };
            if copy.await.is_err() {
                return;
            }
            _ = v.unmount().await;
            then(pc).await;
        })
    })
}

async fn ejects(mut pc: Computer) {
    pc.eject().await.unwrap();
}

/// It stays there and does nothing.
async fn stays(pc: Computer) {
    while pc.sees() {
        rest(1).await;
    }
}

fn until(s: &mut Sim<Real>, what: impl Fn(Lent) -> bool) -> Lent {
    for _ in 0..3000 {
        if what(s.stage.sys.lent()) {
            return s.stage.sys.lent();
        }
        s.wait(100);
    }
    panic!("{:?}", s.stage.sys.lent());
}

fn is_over(l: Lent) -> bool {
    matches!(l, Lent::Over(..))
}

#[test]
fn a_file_comes_over_the_cable() {
    for card in cards() {
        for by_keys in [false, true] {
            let Card::Memory(disk) = &card else { unreachable!() };
            let mut s = boot(Card::Memory(disk.clone()));
            s.helpers.computer = Some(copies(200_000, Rc::default(), ejects));
            if by_keys {
                // The question that comes with the cable.
                play(&mut s, "notice usbgone; notice usb; key down; key down; key enter; wait 300");
                assert_eq!(s.stage.shell.screen(), Id::CardReader);
                play(&mut s, "key enter; wait 300");
            } else {
                play(&mut s, PAGE);
                play(&mut s, BUTTON);
            }
            assert_ne!(s.stage.sys.lent(), Lent::Rest);
            // Nothing of ours has the card meanwhile.
            assert_eq!((s.stage.sys.card_use(), s.stage.sys.has(Part::Card)), (CardUse::Lent, false));
            assert!(s.helpers.card().is_none());
            let seen = until(&mut s, |l| is_over(l) || matches!(l, Lent::Used { written, .. } if written > 100));
            assert!(!is_over(seen), "the page never showed how far it is");
            assert_eq!(until(&mut s, is_over), Lent::Over(Back::Ejected, Health::Fine));
            assert_eq!((s.stage.sys.card_use(), s.stage.sys.has(Part::Card)), (CardUse::Rest, true));
            assert!(s.helpers.contents("/Music/new.mp3").unwrap() == song(200_000));
            assert_eq!(s.helpers.names("/Books"), ["a.txt"]);
            // Again, as often as one likes.
            s.helpers.computer = Some(nobody());
            assert_eq!(play(&mut s, BUTTON), Lent::Waiting);
            play(&mut s, BUTTON);
            assert_eq!(until(&mut s, is_over), Lent::Over(Back::Asked, Health::Same));
            fsck(s.helpers.eject(&mut s.stage.sys).unwrap());
        }
    }
}

#[test]
fn ending_it_here_asks_first_if_something_was_written() {
    let mut s = boot(Card::sample());
    play(&mut s, PAGE);
    // One that only looks.
    play(&mut s, BUTTON);
    until(&mut s, |l| matches!(l, Lent::Used { read, .. } if read > 0));
    play(&mut s, BUTTON);
    assert_eq!(until(&mut s, is_over), Lent::Over(Back::Asked, Health::Same));
    s.helpers.computer = Some(copies(50_000, Rc::default(), stays));
    play(&mut s, BUTTON);
    until(&mut s, |l| matches!(l, Lent::Used { written, quiet: 2.., .. } if written >= 50));
    assert!(matches!(play(&mut s, BUTTON), Lent::Used { .. }), "asks first");
    assert!(matches!(play(&mut s, "key enter; wait 300"), Lent::Used { .. }), "Enter alone says no");
    play(&mut s, BUTTON);
    play(&mut s, YES);
    // The computer had let go of its file system, and only the drive was still there.
    assert_eq!(until(&mut s, is_over), Lent::Over(Back::Asked, Health::Fine));
    assert!(s.helpers.contents("/Music/new.mp3").unwrap() == song(50_000));
}

/// The cable is pulled at any time while the computer writes. The card is never
/// called fine then, what was on it is there, and HandOS goes on with it.
#[test]
fn a_cable_that_is_pulled_while_the_computer_writes() {
    for card in cards() {
        for pieces in (0..40).step_by(3) {
            let Card::Memory(disk) = &card else { unreachable!() };
            let mut s = boot(Card::Memory(disk.clone()));
            let wrote = Rc::new(Cell::new(0));
            s.helpers.computer = Some(copies(40 * 4096, wrote.clone(), stays));
            play(&mut s, PAGE);
            play(&mut s, "key enter");
            while wrote.get() < pieces {
                s.wait(1);
            }
            play(&mut s, "notice usbgone");
            let Lent::Over(why, health) = until(&mut s, is_over) else { unreachable!() };
            assert_eq!(why, Back::Unplugged);
            if wrote.get() < 40 {
                let bad = matches!(health, Health::Unfinished | Health::Faults);
                assert!(bad || health == Health::Same && s.helpers.names("/Music").is_empty(), "{pieces}: {health:?}");
            }
            assert!(s.stage.sys.has(Part::Card));
            assert_eq!(s.helpers.contents("/Books/a.txt").unwrap(), b"words");
            assert!(s.helpers.lay("/Books/b.txt", b"more"));
        }
    }
}

#[test]
fn nobody_comes() {
    let mut s = boot(Card::sample());
    play(&mut s, PAGE);
    s.helpers.computer = Some(nobody());
    assert_eq!(play(&mut s, BUTTON), Lent::Waiting);
    s.wait(55_000);
    assert_eq!(s.stage.sys.lent(), Lent::Waiting);
    s.wait(10_000);
    assert_eq!(s.stage.sys.lent(), Lent::Over(Back::Nobody, Health::Same));
    assert!(s.stage.sys.has(Part::Card));
}

/// A card that we cannot read, a computer may, and it can repair it.
#[test]
fn a_card_without_a_file_system() {
    let mut s = boot(Card::sample());
    assert!(s.helpers.insert(&mut s.stage.sys, Some(Card::Memory(SparseDisk::new(64 << 11)))).is_err());
    play(&mut s, PAGE);
    assert!(matches!(play(&mut s, BUTTON), Lent::Waiting | Lent::Used { .. }));
    play(&mut s, BUTTON);
    assert_eq!(until(&mut s, is_over), Lent::Over(Back::Asked, Health::Missing));
    assert_eq!(s.stage.sys.card_use(), CardUse::Unreadable);
}

#[test]
fn what_would_be_lost_holds_the_card() {
    let mut s = boot(Card::sample());
    s.stage.sys.record();
    s.wait(3000);
    play(&mut s, PAGE);
    assert_eq!(play(&mut s, BUTTON), Lent::Rest);
    // Also if it began while the page was open.
    s.stage.sys.request(Request::CardToUsb);
    s.wait(500);
    assert_eq!((s.stage.sys.lent(), s.stage.sys.has(Part::Card)), (Lent::Rest, true));
    s.stage.sys.stop_recording();
    s.wait(1000);
    // A computer that presses the keys does not get the card.
    s.stage.sys.care.is_typed = true;
    assert_eq!(play(&mut s, BUTTON), Lent::Rest);
    s.stage.sys.care.is_typed = false;
    assert_ne!(play(&mut s, BUTTON), Lent::Rest);
    // A drive needs a cable.
    play(&mut s, BUTTON);
    until(&mut s, is_over);
    play(&mut s, "notice usbgone; wait 300");
    assert!(is_over(play(&mut s, BUTTON)));
}

/// Locking by hand ends it at once. By itself the device does not lock while the
/// computer is at work, but it does soon after that.
#[test]
fn a_lock_takes_the_card_back() {
    let mut s = boot(Card::sample());
    s.stage.sys.set_pref(Pref::LockAfter, 0);
    let (wrote, may) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    s.helpers.computer = Some(slowly(60 * 4096, wrote.clone(), may.clone(), stays));
    play(&mut s, PAGE);
    play(&mut s, BUTTON);
    // For ten minutes, where a minute is enough otherwise.
    for i in 1..=60 {
        may.set(i);
        s.wait(10_000);
        assert!(!s.stage.shell.is_locked(&s.stage.sys), "locked in the middle of a copy");
    }
    assert_eq!(wrote.get(), 60);
    s.wait(4 * 60_000);
    assert!(!s.stage.shell.is_locked(&s.stage.sys));
    s.wait(2 * 60_000);
    assert!(s.stage.shell.is_locked(&s.stage.sys));
    assert_eq!(until(&mut s, is_over), Lent::Over(Back::Locked, Health::Fine));
    // Nothing on the lock leads to the card.
    let screen = s.stage.shell.screen();
    play(&mut s, "notice usbgone; notice usb; wait 300; open cardreader; wait 300");
    assert_eq!((s.stage.shell.screen(), s.stage.shell.sheet()), (screen, None));

    let mut s = boot(Card::sample());
    let wrote = Rc::new(Cell::new(0));
    s.helpers.computer = Some(copies(10 << 20, wrote.clone(), stays));
    play(&mut s, PAGE);
    play(&mut s, BUTTON);
    while wrote.get() < 100 {
        s.wait(100);
    }
    play(&mut s, "key lock; wait 2000");
    let Lent::Over(Back::Locked, health) = s.stage.sys.lent() else { panic!("{:?}", s.stage.sys.lent()) };
    assert!(matches!(health, Health::Unfinished | Health::Faults), "{health:?}");
}

/// The usual firmware cannot do it, and shows nothing of it.
#[test]
fn without_it_nothing_is_shown() {
    for has in [false, true] {
        let ready = |b: &mut _| {
            audio_model(b);
            b.card_reader = has;
        };
        let mut s = Sim::new(start_unit(Disk::new(), Vec::new(), ready).unwrap());
        s.started();
        script::run(&mut s, "notice usb; wait 300", 1).unwrap();
        assert_eq!(s.stage.shell.sheet(), has.then_some(Id::Usb));
        script::run(&mut s, "key back; open settingspage 6; wait 300; tap 120 275; wait 300", 1).unwrap();
        assert_eq!(s.stage.shell.screen() == Id::CardReader, has);
    }
    assert_eq!(EN.usb_uses[2].0, EN.card_reader);
}

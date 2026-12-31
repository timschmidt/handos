//! Making the card empty, through the page Storage.

use hand_apps::services::*;
use hand_fs::host::{SparseDisk, blank, block_on};
use hand_fs::{BlockDevice, CacheSlot, FsKind, MountOptions, OpenMode, Volume};
use hand_sim::card::{Card, bitmap, put};
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::script;

const STORAGE: &str = "open settingspage 6; wait 300";
/// Beside Eject; alone if the card cannot be read.
const FORMAT: &str = "tap 90 303; wait 300";
const ALONE: &str = "tap 30 303; wait 300";
/// The question's button that says yes. Enter alone says no.
const YES: &str = "key right; key enter; wait 600";

fn boot(card: Card) -> Sim<Real> {
    let mut all = start(Disk::new(), Vec::new()).unwrap();
    _ = all.1.insert(&mut all.0, Some(card));
    let mut s = Sim::new(all);
    s.started();
    s
}

fn play(s: &mut Sim<Real>, script: &str) -> CardUse {
    script::run(s, script, 1).unwrap();
    s.stage.sys.card_use()
}

fn full(kind: FsKind) -> Card {
    let mut card = Card::Memory(blank(kind, if kind == FsKind::ExFat { 8 } else { 1 }, 64 << 11));
    put(&mut card, "/Books/a.txt", &b"words ".repeat(5000)).unwrap();
    card
}

fn check(card: Card) -> SparseDisk {
    let Card::Memory(disk) = card else { unreachable!() };
    if cfg!(feature = "tools") {
        let exfat = &disk.sector(0)[3..8] == b"EXFAT";
        hand_testkit::tools::fsck(exfat, |path| disk.save(path).unwrap());
    }
    disk
}

#[test]
fn only_the_second_yes_makes_it_empty() {
    for kind in [FsKind::ExFat, FsKind::Fat32] {
        let mut s = boot(full(kind));
        // A book is open, and it is what the card has to be let go of for.
        play(&mut s, "open books; wait 400; key enter; wait 3000");
        play(&mut s, STORAGE);
        play(&mut s, FORMAT);
        play(&mut s, YES);
        assert_eq!(s.helpers.names("/Books"), ["a.txt"], "one question is not enough");
        assert!(!matches!(play(&mut s, "wait 3000"), CardUse::Formatting));
        play(&mut s, YES);
        assert_eq!(play(&mut s, "wait 1000"), CardUse::Rest);
        assert!(s.stage.sys.has(Part::Card));
        assert!(s.helpers.names("/Books").is_empty());
        // It is used again at once.
        assert!(s.helpers.lay("/Books/b.txt", b"new"));
        play(&mut s, "open books; wait 1000");
        check(s.helpers.eject(&mut s.stage.sys).unwrap());
    }
}

#[test]
fn no_is_no_at_both_questions() {
    for yes in 0..2 {
        let mut s = boot(full(FsKind::ExFat));
        play(&mut s, STORAGE);
        play(&mut s, FORMAT);
        for _ in 0..yes {
            play(&mut s, YES);
        }
        play(&mut s, "key enter; wait 1000");
        assert_eq!(s.helpers.names("/Books"), ["a.txt"], "{yes}");
    }
}

/// A file that was open before means other clusters now, or none.
#[test]
fn nothing_goes_on_with_a_file_from_before() {
    let long: Vec<u8> = (0..200_000).flat_map(|i: u32| format!("word{i} ").into_bytes()).collect();
    let shot = bitmap(200, 160, |x, y| x * y);
    for kind in [FsKind::ExFat, FsKind::Fat32] {
        for ms in [1, 101, 301, 901, 2001] {
            let mut card = full(kind);
            put(&mut card, "/Books/long.txt", &long).unwrap();
            for i in 0..30 {
                put(&mut card, &format!("/Pictures/p{i:02}.bmp"), &shot).unwrap();
            }
            let mut s = boot(card);
            let book = "open books; wait 400; key down; key enter";
            play(&mut s, &format!("{book}; wait {ms}; open pictures; wait 100; {STORAGE}; {FORMAT}; {YES}; {YES}"));
            assert_eq!(play(&mut s, "wait 1000"), CardUse::Rest, "after {ms} ms");
            assert!(s.helpers.names("/Books").is_empty() && s.helpers.names("/Pictures").is_empty());
            // Others lie where the old ones were.
            assert!(s.helpers.lay("/Books/b.txt", &long));
            play(&mut s, "open pictures; wait 3000; open books; wait 1000; key enter; wait 20000");
            assert_eq!(s.stage.sys.book_state(), BookState::Ready, "after {ms} ms");
            check(s.helpers.eject(&mut s.stage.sys).unwrap());
        }
    }
    let mut s = boot(Card::sample());
    play(&mut s, "open library; wait 3000");
    s.stage.sys.play_shelf(Shelf::Albums, 0, false);
    s.wait(4000);
    assert!(s.stage.sys.track().is_some_and(|t| !t.paused && t.at > 0), "it plays");
    play(&mut s, &format!("{STORAGE}; {FORMAT}; {YES}; {YES}"));
    assert_eq!(play(&mut s, "wait 5000"), CardUse::Rest);
    assert!(s.stage.sys.track().is_none());
    play(&mut s, "open library; wait 3000");
    check(s.helpers.eject(&mut s.stage.sys).unwrap());
}

/// What asks Eject to wait does so here, and a computer cannot do it at all.
#[test]
fn what_would_be_lost_and_a_computer_are_refused() {
    let mut s = boot(full(FsKind::ExFat));
    s.stage.sys.care.takes_a_file = true;
    s.stage.sys.request(Request::FormatCard);
    s.wait(1000);
    assert_eq!(s.helpers.names("/Books"), ["a.txt"]);
    let mut s = boot(full(FsKind::ExFat));
    s.stage.sys.care.is_typed = true;
    s.stage.sys.request(Request::FormatCard);
    s.wait(1000);
    assert_eq!(s.helpers.names("/Books"), ["a.txt"]);
    // To let go of it is no harm.
    s.stage.sys.request(Request::EjectCard);
    s.wait(1000);
    assert_eq!(s.stage.sys.card_use(), CardUse::Out);
}

/// As it is after the card was pulled out while it was formatted.
#[test]
fn a_card_that_cannot_be_read_gets_a_file_system() {
    let mut s = boot(Card::Memory(SparseDisk::new(64 << 11)));
    assert_eq!(play(&mut s, STORAGE), CardUse::Unreadable);
    assert!(!s.stage.sys.has(Part::Card));
    // If it had to wait, it is still the same card.
    s.stage.sys.card_stays(false);
    assert_eq!((s.stage.sys.card_use(), s.stage.sys.has(Part::Card)), (CardUse::Unreadable, false));
    play(&mut s, ALONE);
    play(&mut s, YES);
    play(&mut s, YES);
    assert_eq!(play(&mut s, "wait 1000"), CardUse::Rest);
    assert!(s.stage.sys.has(Part::Card));
    assert!(s.helpers.lay("/a.txt", b"new"));
    check(s.helpers.eject(&mut s.stage.sys).unwrap());
}

/// A partition table of a kind that we do not know belongs to somebody.
#[test]
fn an_unknown_layout_is_left_alone() {
    let mut disk = SparseDisk::new(64 << 11);
    let mut table = [0; 512];
    (table[446 + 4], table[446 + 8], table[446 + 12]) = (0xEE, 1, 0xFF);
    table[510..].copy_from_slice(&[0x55, 0xAA]);
    disk.set_sector(0, &table);
    let mut s = boot(Card::Memory(disk));
    assert_eq!(play(&mut s, STORAGE), CardUse::Unreadable);
    play(&mut s, ALONE);
    play(&mut s, YES);
    play(&mut s, YES);
    assert_eq!(play(&mut s, "wait 1000"), CardUse::Unreadable);
    let Some(Card::Memory(disk)) = s.helpers.take_unreadable() else { unreachable!() };
    assert_eq!((disk.sector(0), disk.writes), (table, 0));
}

/// The device starts with whatever a format that broke off has left.
#[test]
fn a_device_starts_with_a_card_that_was_pulled_out() {
    let Card::Memory(old) = full(FsKind::Fat32) else { unreachable!() };
    let mut whole = old.clone();
    whole.writes = 0;
    block_on(hand_system::care::format(&mut whole, 1, &mut [[0; 512]; 16])).unwrap();
    for cut in [1, 2, 9, whole.writes / 2, whole.writes - 1] {
        let mut d = hand_fs::host::FaultyDisk::new(old.clone(), Some(cut));
        let done = block_on(hand_system::care::format(&mut d, 1, &mut [[0; 512]; 16]));
        assert_eq!(done, Err(hand_system::care::NotFormatted::Card));
        let mut s = boot(Card::Memory(d.inner));
        assert_eq!(play(&mut s, STORAGE), CardUse::Unreadable, "{cut}");
        play(&mut s, ALONE);
        play(&mut s, YES);
        play(&mut s, YES);
        play(&mut s, "wait 1000");
        let mut disk = check(s.helpers.eject(&mut s.stage.sys).unwrap());
        assert_eq!(disk.sector_count(), 64 << 11);
        let mut cache = [CacheSlot::EMPTY; 4];
        let mut v = block_on(Volume::mount(&mut disk, &mut cache, MountOptions::default())).unwrap();
        assert!(block_on(v.open("/Books/a.txt", OpenMode::Read)).is_err());
    }
}

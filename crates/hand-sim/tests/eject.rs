//! Letting go of the card, through the page Storage.

use hand_apps::services::*;
use hand_fs::FsKind;
use hand_fs::host::{SparseDisk, blank, block_on};
use hand_fs::{CacheSlot, MountOptions, OpenMode, Volume};
use hand_sim::card::{Card, bitmap, put};
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::script;

const STORAGE: &str = "open settingspage 6; wait 300";
const LEFT_BUTTON: &str = "tap 30 303; wait 300";
/// The question's button that says yes. Enter alone says no.
const YES: &str = "key right; key enter; wait 600";

fn boot(card: Card) -> Sim<Real> {
    let mut all = start(Disk::new(), Vec::new()).unwrap();
    all.1.insert(&mut all.0, Some(card)).unwrap();
    let mut s = Sim::new(all);
    s.started();
    s
}

fn play(s: &mut Sim<Real>, script: &str) {
    script::run(s, script, 1).unwrap();
}

fn cards() -> [SparseDisk; 2] {
    [blank(FsKind::ExFat, 8, 64 << 11), blank(FsKind::Fat32, 1, 64 << 11)]
}

/// Whole: nothing is lost on it, and nothing is left open.
fn check(card: Card) -> Card {
    if cfg!(feature = "tools") {
        let Card::Memory(disk) = &card else { unreachable!() };
        let exfat = &disk.sector(0)[3..8] == b"EXFAT";
        hand_testkit::tools::fsck(exfat, |path| disk.save(path).unwrap());
    }
    card
}

fn read(card: Card, path: &str) -> Option<Vec<u8>> {
    let mut cache = vec![CacheSlot::EMPTY; 8];
    block_on(async {
        let mut v = Volume::mount(card, &mut cache, MountOptions::default()).await.unwrap();
        let mut f = v.open(path, OpenMode::Read).await.ok()?;
        let mut bytes = vec![0; f.size() as usize];
        v.read_exact_or_eof(&mut f, &mut bytes).await.unwrap();
        Some(bytes)
    })
}

#[test]
fn a_card_that_rests_goes_at_once_and_stays_out() {
    for disk in cards() {
        let mut card = Card::Memory(disk);
        put(&mut card, "/Books/a.txt", b"words").unwrap();
        let mut s = boot(card);
        play(&mut s, STORAGE);
        assert_eq!(s.stage.sys.card_use(), CardUse::Rest);
        play(&mut s, LEFT_BUTTON);
        assert_eq!((s.stage.sys.card_use(), s.stage.sys.has(Part::Card)), (CardUse::Out, false));
        // Nothing mounts it again by itself, whatever the owner looks at.
        play(&mut s, "open files; wait 5000; open pictures; wait 5000; open books; wait 5000");
        assert_eq!(s.stage.sys.card_use(), CardUse::Out);
        assert!(s.helpers.names("/").is_empty());
        // Until the owner wants it.
        play(&mut s, &format!("{STORAGE}; {LEFT_BUTTON}"));
        assert_eq!((s.stage.sys.card_use(), s.stage.sys.has(Part::Card)), (CardUse::Rest, true));
        assert_eq!(s.helpers.names("/Books"), ["a.txt"]);
        play(&mut s, LEFT_BUTTON);
        check(s.helpers.take_ejected().unwrap());
        // Another one is put in.
        s.helpers.insert(&mut s.stage.sys, Some(Card::sample())).unwrap();
        s.wait(300);
        assert_eq!(s.stage.sys.card_use(), CardUse::Rest);
    }
}

/// A long book is made ready behind its page, a list is read, and small
/// pictures are made: none of them is a reason to wait.
#[test]
fn what_can_be_made_again_is_ended() {
    let long: Vec<u8> = (0..200_000).flat_map(|i: u32| format!("word{i} ").into_bytes()).collect();
    let shot = bitmap(200, 160, |x, y| x * y);
    for disk in cards() {
        for ms in [0, 100, 300, 900, 2000] {
            let mut card = Card::Memory(disk.clone());
            put(&mut card, "/Books/long.txt", &long).unwrap();
            for i in 0..30 {
                put(&mut card, &format!("/Pictures/p{i:02}.bmp"), &shot).unwrap();
            }
            let mut s = boot(card);
            play(&mut s, &format!("open books; wait 400; key enter; wait {}; open pictures; wait 100", ms + 1));
            // The book is still open behind the pictures.
            play(&mut s, STORAGE);
            let was = s.stage.sys.card_use();
            play(&mut s, LEFT_BUTTON);
            if was == CardUse::Open {
                assert_ne!(s.stage.sys.card_use(), CardUse::Out, "asks first");
                play(&mut s, YES);
            }
            assert_eq!(s.stage.sys.card_use(), CardUse::Out, "after {ms} ms, {was:?}");
            let card = check(s.helpers.take_ejected().unwrap());
            // What was left goes on with the card.
            let mut s = boot(card);
            play(&mut s, "open books; wait 400; key enter; wait 20000");
            assert_eq!(s.stage.sys.book_state(), BookState::Ready);
            check(s.helpers.eject(&mut s.stage.sys).unwrap());
        }
    }
}

#[test]
fn music_is_asked_about_and_its_place_is_kept() {
    let mut s = boot(Card::sample());
    play(&mut s, "open library; wait 3000");
    s.stage.sys.play_shelf(Shelf::Albums, 0, false);
    s.wait(4000);
    assert!(s.stage.sys.track().is_some_and(|t| !t.paused && t.at > 0), "it plays");
    play(&mut s, &format!("{STORAGE}; {LEFT_BUTTON}"));
    assert_eq!(s.stage.sys.card_use(), CardUse::Open, "asks first");
    let name = s.stage.sys.track().unwrap().title;
    play(&mut s, YES);
    assert_eq!((s.stage.sys.card_use(), s.stage.sys.track()), (CardUse::Out, None));
    let card = check(s.helpers.take_ejected().unwrap());
    let mut s = boot(card);
    play(&mut s, "open music; wait 1000");
    let t = s.stage.sys.track().unwrap();
    assert_eq!(t.title, name);
    assert!(t.at > 0, "{t:?}");
}

#[test]
fn what_would_be_lost_holds_the_card() {
    let mut s = boot(Card::sample());
    // A recording.
    s.stage.sys.record();
    s.wait(3000);
    assert!(matches!(s.stage.sys.card_use(), CardUse::Held(_)), "{:?}", s.stage.sys.card_use());
    play(&mut s, &format!("{STORAGE}; {LEFT_BUTTON}"));
    assert!(matches!(s.stage.sys.card_use(), CardUse::Held(_)));
    s.stage.sys.request(Request::EjectCard);
    s.wait(500);
    assert!(s.stage.sys.has(Part::Card));
    s.stage.sys.stop_recording();
    s.wait(1000);
    assert_eq!(s.stage.sys.card_use(), CardUse::Rest);
    // A track.
    s.stage.sys.trip_key(TripKey::Start);
    s.wait(3000);
    let why = s.stage.sys.card_use();
    assert!(matches!(why, CardUse::Held(_)));
    s.stage.sys.request(Request::EjectCard);
    s.wait(500);
    assert_eq!(s.stage.sys.card_use(), why);
    s.stage.sys.trip_key(TripKey::Finish);
    // It is written before the card goes, though nobody waited for that.
    s.stage.sys.request(Request::EjectCard);
    s.wait(1000);
    assert_eq!(s.stage.sys.card_use(), CardUse::Out);
    let card = check(s.helpers.take_ejected().unwrap());
    let mut s = boot(card);
    let track = s.helpers.names("/Tracks").into_iter().rev().find(|n| n.starts_with("2026")).unwrap();
    let text = read(s.helpers.eject(&mut s.stage.sys).unwrap(), &format!("/Tracks/{track}")).unwrap();
    assert!(text.trim_ascii_end().ends_with(b"</gpx>"));
}

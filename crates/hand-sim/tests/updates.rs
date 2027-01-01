//! Updates from a file on the card and from a server, through the page of the
//! settings, with a key that exists in this test only.

mod web;

use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::services::*;
use hand_fs::host::{SparseDisk, blank, block_on};
use hand_fs::{DirEntry, FsKind};
use hand_sim::card::{Card, put};
use hand_sim::flash::Flash;
use hand_sim::machine::{Chip, Disk, Real, Sim, start};
use hand_sim::script;
use hand_system::updates::{self, Failed, Found, Room, Wish};
use hand_testkit::updates::Maker;
use hand_trial::Begin;
use hand_update::{
    Ask, Device, Done, Error, HEADER_LEN, Header, Layout, Part, PublicKey, ROOM, SECTOR, SIGNED_LEN, Slot, Stamp,
};
use sha2::{Digest, Sha256};
use std::sync::LazyLock;
use std::sync::atomic::Ordering::SeqCst;
use std::time::Duration;
use web::{NEVER, Server};

const S: u32 = SECTOR as u32;
const BOARD: u32 = 7;
const LAYOUT: Layout = Layout {
    otadata: S,
    slots: [Slot { start: 4 * S, len: 4 * S }, Slot { start: 8 * S, len: 4 * S }],
    rune: Slot { start: 13 * S, len: 7 * S },
};
const V3: u32 = 3 << 16;
const V4: u32 = 4 << 16;
const PAGE: &str = "open settingspage 10; wait 300";
const RIGHT_BUTTON: &str = "tap 180 303; wait 600";
/// The screen is off after a while.
const WAKE: &str = "press side; wait 600; press enter; wait 600";
const LEFT_BUTTON: &str = "tap 30 303; wait 600";
/// Install, on the page.
const ENTER: &str = "key enter; wait 600";
/// The question's button that says yes. Enter alone says no.
const YES: &str = "key right; key enter; wait 600";

static KEY: LazyLock<Maker> = LazyLock::new(|| Maker::new(42));
static KEYS: LazyLock<[PublicKey; 1]> = LazyLock::new(|| [KEY.public]);

fn sealed(mut b: Vec<u8>) -> Vec<u8> {
    let hash = Sha256::digest(&b);
    b.extend(hash);
    b
}

/// An image as Espressif's tools make it: a header, and one segment that
/// begins with the version.
fn firmware(build: u32, interface: u32) -> Vec<u8> {
    let mut segment = vec![0; 256];
    segment[..4].copy_from_slice(&0xABCD_5432u32.to_le_bytes());
    let version = format!("0.{build}.0");
    segment[16..16 + version.len()].copy_from_slice(version.as_bytes());
    segment.extend(Stamp { build, interface }.to_bytes());
    segment.extend((0..9_400u32).map(|i| ((i * i) >> 6) as u8 ^ build as u8));
    let mut b = vec![0; 28];
    (b[0], b[1], b[23]) = (0xE9, 1, 1);
    b.extend((segment.len() as u32).to_le_bytes());
    b.extend(segment);
    b.resize((b.len() + 1).next_multiple_of(16), 0);
    sealed(b)
}

fn rune(build: u32, interface: u32) -> Vec<u8> {
    let len = 11_000u32;
    let mut b = b"HRim".to_vec();
    for v in [interface, 4096, 4096, 0x4381_0100, len, 64] {
        b.extend(v.to_le_bytes());
    }
    b.extend((b.len() as u32..len).map(|i| ((i * 7) >> 2) as u8 ^ build as u8));
    sealed(b)
}

fn part(image: &[u8], interface: u32) -> Part {
    Part { len: image.len() as u32, interface, sha256: Sha256::digest(image).into() }
}

/// An update file with both parts, signed with `key`.
fn signed(build: u32, interface: u32, key: &Maker) -> Vec<u8> {
    let (f, r) = (firmware(build, interface), rune(build, interface));
    let version = format!("0.{build}.0");
    let h = Header::of(BOARD, build, &version, Some(part(&f, interface)), Some(part(&r, interface))).unwrap();
    [&key.seal(&h)[..], &f, &r].concat()
}

fn file(build: u32, interface: u32) -> Vec<u8> {
    signed(build, interface, &KEY)
}

fn device(keys: &'static [PublicKey], running: u32, stamp: Stamp) -> Device<'static> {
    Device { board: BOARD, keys, stamp, running, layout: LAYOUT }
}

/// Build 5 runs from the first slot, without a Rune image.
fn chip() -> Chip {
    let stamp = Stamp { build: 5, interface: V3 };
    let mut flash = Flash::new(21 * SECTOR);
    let mut image = firmware(5, V3);
    image.resize(image.len().next_multiple_of(4), 0xFF);
    block_on(flash.write(LAYOUT.slots[0].start, &image)).unwrap();
    Chip { flash, device: device(&*KEYS, 0, stamp), rune_stays: false, from: "" }
}

fn at(flash: &Flash, slot: Slot) -> Vec<u8> {
    flash.bytes()[slot.start as usize..][..slot.len as usize].to_vec()
}

/// The device restarts into build `build` in the second slot, and it is well.
fn restarted(mut chip: Chip, build: u32, interface: u32) -> Chip {
    assert!(at(&chip.flash, LAYOUT.slots[1]).starts_with(&firmware(build, interface)));
    let begun = block_on(hand_trial::begin(&mut chip.flash, LAYOUT.otadata, 1));
    assert!(matches!(begun, Ok(Begin::Trial { .. })), "{begun:?}");
    chip.device = device(&*KEYS, 1, Stamp { build, interface });
    // Until the trial is over nothing else is installed, and nothing missed.
    let mut room = Room::NEW;
    assert_eq!(block_on(updates::waiting(&mut chip.flash, &chip.device, &mut room)), None);
    block_on(hand_trial::healthy(&mut chip.flash, LAYOUT.otadata, 1)).unwrap();
    chip
}

/// The Rune image that the device would start.
fn starts(chip: &mut Chip) -> Option<Vec<u8>> {
    let mut room = [0; ROOM];
    block_on(chip.device.read_known(&mut chip.flash, &mut room)).ok()?;
    let part = block_on(chip.device.rune_start(&mut chip.flash, chip.device.known(&room))).ok()??;
    let image = at(&chip.flash, LAYOUT.rune)[..part.len as usize].to_vec();
    (Sha256::digest(&image)[..] == part.sha256).then_some(image)
}

fn disks() -> [SparseDisk; 2] {
    [blank(FsKind::ExFat, 8, 64 << 11), blank(FsKind::Fat32, 1, 64 << 11)]
}

fn card(files: &[(&str, &[u8])]) -> Card {
    let mut card = Card::Memory(disks()[0].clone());
    files.iter().for_each(|(path, b)| put(&mut card, path, b).unwrap());
    card
}

fn boot(card: Card, chip: Chip) -> Sim<Real> {
    let mut all = start(Disk::new(), Vec::new()).unwrap();
    all.1.insert(&mut all.0, Some(card)).unwrap();
    all.1.use_chip(&mut all.0, chip);
    let mut s = Sim::new(all);
    s.started();
    s
}

fn play(s: &mut Sim<Real>, script: &str) -> UpdateState {
    script::run(s, script, 1).unwrap();
    s.stage.sys.update_state()
}

fn offer(state: UpdateState) -> Offer {
    let UpdateState::Found(o) = state else { panic!("{state:?}") };
    o
}

#[test]
fn a_build_without_a_key_says_so_and_does_nothing() {
    let mut c = chip();
    c.device.keys = &[];
    let before = c.flash.bytes();
    let mut s = boot(card(&[("/Updates/a.hup", &file(6, V3))]), c);
    for what in [PAGE, LEFT_BUTTON, ENTER, "tap 210 303; wait 600", ENTER] {
        assert_eq!(play(&mut s, what), UpdateState::NoKey, "{what}");
    }
    s.stage.sys.request(Request::LookForUpdate);
    s.stage.sys.request(Request::InstallUpdate(6));
    assert_eq!(play(&mut s, "wait 5000"), UpdateState::NoKey);
    assert_eq!(s.helpers.take_chip().unwrap().flash.bytes(), before);
}

#[test]
fn both_parts_come_from_one_file_with_a_restart_between() {
    for disk in disks() {
        for path in ["/Updates/handos-0.6.0.hup", "/Handos.HUP"] {
            let mut c = Card::Memory(disk.clone());
            put(&mut c, path, &file(6, V3)).unwrap();
            let mut s = boot(c, chip());
            assert_eq!(play(&mut s, PAGE), UpdateState::Rest);
            let o = offer(play(&mut s, LEFT_BUTTON));
            let want = Offer { version: "0.6.0".into(), build: 6, kb: 10, ..Offer::default() };
            assert_eq!(o, Offer { shows: Shows::Both, ..want });
            // The first Enter only asks.
            assert_eq!(play(&mut s, ENTER), UpdateState::Found(o));
            assert_eq!(play(&mut s, YES), UpdateState::Restart("0.6.0".into()));
            // The version that runs was not touched.
            let c = s.helpers.take_chip().unwrap();
            assert!(at(&c.flash, LAYOUT.slots[0]).starts_with(&firmware(5, V3)));
            let card = s.helpers.eject(&mut s.stage.sys).unwrap();

            let mut s = boot(card, restarted(c, 6, V3));
            // It reminds by itself, and the file is still there.
            assert_eq!(play(&mut s, PAGE), UpdateState::AppsWait("0.6.0".into()));
            let o = offer(play(&mut s, LEFT_BUTTON));
            assert_eq!(o, Offer { shows: Shows::Apps, kb: 12, ..want });
            play(&mut s, ENTER);
            assert_eq!(play(&mut s, YES), UpdateState::Done("0.6.0".into()));
            let mut c = s.helpers.take_chip().unwrap();
            assert_eq!(starts(&mut c), Some(rune(6, V3)));
        }
    }
}

/// The firmware is new, and its part for apps breaks off at each step.
#[test]
fn a_part_for_apps_that_fails_is_told_and_can_be_repeated() {
    let new = file(6, V4);
    let wish = Wish { path: "/a.hup", ask: Ask::Newer, only: Some(6) };
    let mut c = chip();
    let mut room = Box::new(Room::NEW);
    let mut v = card(&[("/a.hup", &new)]).mount().unwrap();
    let done = block_on(updates::install(&mut v, &mut c.flash, &c.device, wish, &mut room, async || Some(()), |_| {}));
    assert_eq!(done, Ok(Done::Restart));
    let c = restarted(c, 6, V4);
    let (image, dev) = (c.flash.bytes(), c.device);
    let again = || {
        let mut flash = Flash::new(image.len());
        for (i, b) in image.chunks(SECTOR).enumerate() {
            block_on(flash.write((i * SECTOR) as u32, b)).unwrap();
        }
        Chip { flash, device: dev, rune_stays: false, from: "" }
    };
    let mut whole = again();
    let before = whole.flash.steps();
    let put = |c: &mut Chip, v: &mut _, room: &mut Room| {
        block_on(updates::install(v, &mut c.flash, &c.device, wish, room, async || Some(()), |_| {}))
    };
    assert_eq!(put(&mut whole, &mut v, &mut room), Ok(Done::Rune));
    let steps = whole.flash.steps() - before;
    assert!(steps > 40, "{steps}");
    for cut in 0..steps {
        let mut c = again();
        c.flash.cut_after(Some(cut));
        let done = put(&mut c, &mut v, &mut room);
        c.flash.cut_after(None);
        // At the very end it is in place, though not all was tidied up.
        let waits = starts(&mut c).is_none();
        assert!(waits || cut + 4 > steps, "cut {cut} of {steps}");
        assert_eq!(done, Err((Error::Flash.into(), waits)), "cut {cut}");
        // HandOS is whole, and nothing that is half there would start.
        assert!(at(&c.flash, LAYOUT.slots[1]).starts_with(&firmware(6, V4)));
        assert!(starts(&mut c).is_none_or(|r| r == rune(6, V4)), "cut {cut}");
        let again = put(&mut c, &mut v, &mut room);
        assert_eq!(again, if waits { Ok(Done::Rune) } else { Err((Error::Nothing.into(), false)) }, "cut {cut}");
        assert_eq!(starts(&mut c), Some(rune(6, V4)), "cut {cut}");
    }

    // The same on the page: what the owner has then, and the way on.
    let c = again();
    c.flash.cut_after(Some(20));
    let mut s = boot(card(&[("/a.hup", &new)]), c);
    play(&mut s, PAGE);
    offer(play(&mut s, LEFT_BUTTON));
    play(&mut s, ENTER);
    let state = play(&mut s, YES);
    assert!(matches!(state, UpdateState::Failed(_, true)), "{state:?}");
    let c = s.helpers.take_chip().unwrap();
    c.flash.cut_after(None);
    s.helpers.use_chip(&mut s.stage.sys, Chip { rune_stays: true, ..c });
    play(&mut s, "wait 600");
    offer(play(&mut s, LEFT_BUTTON));
    play(&mut s, ENTER);
    // An app that does not end is a reason to wait, not to overwrite it.
    let state = play(&mut s, YES);
    assert!(matches!(state, UpdateState::Failed(_, true)), "{state:?}");
    let c = s.helpers.take_chip().unwrap();
    s.helpers.use_chip(&mut s.stage.sys, Chip { rune_stays: false, ..c });
    play(&mut s, "wait 600");
    offer(play(&mut s, LEFT_BUTTON));
    play(&mut s, ENTER);
    assert_eq!(play(&mut s, YES), UpdateState::Done("0.6.0".into()));
}

/// The power goes at each step of the firmware: the old one is there, and the
/// next try works.
#[test]
fn a_cut_leaves_the_version_that_runs() {
    let mut v = card(&[("/a.hup", &file(6, V3))]).mount().unwrap();
    let wish = Wish { path: "/a.hup", ask: Ask::Newer, only: Some(6) };
    let mut room = Box::new(Room::NEW);
    let mut put = |c: &mut Chip| {
        block_on(updates::install(&mut v, &mut c.flash, &c.device, wish, &mut room, async || Some(()), |_| {}))
    };
    let mut whole = chip();
    let before = whole.flash.steps();
    assert_eq!(put(&mut whole), Ok(Done::Restart));
    for cut in 0..whole.flash.steps() - before {
        let mut c = chip();
        c.flash.cut_after(Some(cut));
        assert_eq!(put(&mut c), Err((Error::Flash.into(), false)), "cut {cut}");
        c.flash.cut_after(None);
        assert!(at(&c.flash, LAYOUT.slots[0]).starts_with(&firmware(5, V3)));
        assert_eq!(put(&mut c), Ok(Done::Restart), "cut {cut}");
        restarted(c, 6, V3);
    }
}

#[test]
fn an_older_version_is_asked_about_and_no_other_is_taken_for_it() {
    let mut s = boot(card(&[("/Updates/old.hup", &file(4, V3))]), chip());
    play(&mut s, PAGE);
    let o = offer(play(&mut s, LEFT_BUTTON));
    assert_eq!((o.build, o.age), (4, Age::Older));
    // Another file under the same name, though it is newer and signed too.
    assert!(s.helpers.lay("/Updates/old.hup", &file(9, V3)));
    let before = s.helpers.take_chip().unwrap();
    let bytes = before.flash.bytes();
    let mut c = Chip { flash: before.flash, ..chip() };
    let mut v = s.helpers.eject(&mut s.stage.sys).unwrap().mount().unwrap();
    let mut room = Box::new(Room::NEW);
    for ask in [Ask::Newer, Ask::OwnerAgreed(4)] {
        let wish = Wish { path: "/Updates/old.hup", ask, only: Some(4) };
        let r = block_on(updates::install(&mut v, &mut c.flash, &c.device, wish, &mut room, async || Some(()), |_| {}));
        assert!(r.is_err(), "{ask:?}");
        assert_eq!(c.flash.bytes(), bytes);
    }
    // And the old one after the second question.
    let mut s = boot(card(&[("/Updates/old.hup", &file(4, V3))]), chip());
    play(&mut s, PAGE);
    play(&mut s, LEFT_BUTTON);
    play(&mut s, ENTER);
    assert_eq!(play(&mut s, YES), UpdateState::Restart("0.4.0".into()));
}

#[test]
fn the_card_stays_while_an_update_waits_for_it() {
    let mut s = boot(card(&[("/a.hup", &file(6, V3))]), chip());
    play(&mut s, PAGE);
    offer(play(&mut s, LEFT_BUTTON));
    s.stage.sys.request(Request::InstallUpdate(6));
    assert!(matches!(s.stage.sys.card_use(), CardUse::Held(_)), "{:?}", s.stage.sys.card_use());
    // What the owner would lose by the restart comes first.
    let mut s = boot(card(&[("/a.hup", &file(6, V3))]), chip());
    play(&mut s, PAGE);
    let o = offer(play(&mut s, LEFT_BUTTON));
    s.stage.sys.record();
    s.wait(3000);
    s.stage.sys.request(Request::InstallUpdate(6));
    assert_eq!(play(&mut s, "wait 3000"), UpdateState::Found(o));
    s.stage.sys.stop_recording();
    s.wait(1000);
    s.stage.sys.request(Request::InstallUpdate(6));
    assert_eq!(play(&mut s, "wait 3000"), UpdateState::Restart("0.6.0".into()));
    // Another card: the offer was that of the last one.
    let mut s = boot(card(&[("/a.hup", &file(6, V3))]), chip());
    play(&mut s, PAGE);
    offer(play(&mut s, LEFT_BUTTON));
    s.helpers.insert(&mut s.stage.sys, Some(card(&[]))).unwrap();
    assert_eq!(play(&mut s, "wait 300"), UpdateState::Rest);
    assert_eq!(play(&mut s, LEFT_BUTTON), UpdateState::Nothing);
}

/// Damaged anywhere, longer, shorter, or signed by somebody else: nothing is
/// written.
#[test]
fn a_damaged_or_forged_file_changes_nothing() {
    let good = file(6, V3);
    let mut r = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = |n: usize| {
        r ^= r << 13;
        r ^= r >> 7;
        r ^= r << 17;
        (r >> 11) as usize % n
    };
    let good_ed25519 = [&good[..SIGNED_LEN + 64], &[0; HEADER_LEN - SIGNED_LEN - 64], &good[HEADER_LEN..]].concat();
    let mut good_slh_dsa = good.clone();
    good_slh_dsa[SIGNED_LEN..SIGNED_LEN + 64].fill(0);
    let mut files = vec![signed(6, V3, &Maker::new(43)), Vec::new(), good[..HEADER_LEN].to_vec()];
    files.push([&good[..], b"x"].concat());
    // One of the two signatures alone is none.
    files.extend([good_ed25519, good_slh_dsa]);
    for i in 0..500 {
        let mut b = good.clone();
        // Half of them in the header and its signatures.
        let at = next(if i % 2 == 0 { HEADER_LEN } else { b.len() });
        match i % 5 {
            0 => b.truncate(at),
            1 => b[at..].fill(0xFF),
            _ => b[at] ^= 1 << next(8),
        }
        if b != good {
            files.push(b);
        }
    }
    let (mut room, mut e) = (Box::new(Room::NEW), DirEntry::new());
    let mut c = chip();
    let before = c.flash.bytes();
    for (i, b) in files.iter().enumerate() {
        let mut v = card(&[("/a.hup", b)]).mount().unwrap();
        let found = block_on(updates::look(&mut v, &mut c.flash, &c.device, &mut e, &mut room)).unwrap();
        // One whose header is right is offered, and found out when it is read.
        let head = b.get(..HEADER_LEN) == Some(&good[..HEADER_LEN]) && b.len() == good.len();
        assert_eq!(matches!(found, Found::File(..)), head, "{i}: {found:?}");
        for ask in [Ask::Newer, Ask::OwnerAgreed(6)] {
            let wish = Wish { path: "/a.hup", ask, only: None };
            let done =
                block_on(updates::install(&mut v, &mut c.flash, &c.device, wish, &mut room, async || Some(()), |_| {}));
            assert!(matches!(done, Err((Failed::Update(_), false))), "{i}: {done:?}");
        }
        assert!(c.flash.bytes() == before, "{i}");
    }
}

/// The newest of those that count, whatever else lies there.
#[test]
fn a_folder_full_of_other_things_is_no_trouble() {
    let (bad, long) = (vec![0xA5; 300], format!("/Updates/{}.hup", "n".repeat(200)));
    let mut files: Vec<(String, Vec<u8>)> = vec![
        ("/Updates/folder.hup/a.txt".into(), bad.clone()),
        ("/Updates/.hidden.hup".into(), file(30, V3)),
        ("/Updates/ä.hup".into(), bad.clone()),
        (long, file(31, V3)),
        ("/Updates/.hup".into(), bad.clone()),
        ("/Updates/eight.hup".into(), file(8, V3)),
        ("/Updates/seven.hup".into(), file(7, V3)),
    ];
    // More than are looked at, beside the folder that comes first.
    files.extend((0..40).map(|i| (format!("/{i}.hup"), bad.clone())));
    let files: Vec<_> = files.iter().map(|(p, b)| (p.as_str(), b.as_slice())).collect();
    let mut s = boot(card(&files), chip());
    play(&mut s, PAGE);
    assert_eq!(offer(play(&mut s, LEFT_BUTTON)).build, 8);
}

// -- from the network ---------------------------------------------------------

const NOTES: &str = "Maps come twice as fast.\nAn alarm also rings after a restart.";

/// What the site has for a release: the file, and what announces it.
fn publish(server: &Server, name: &str, build: u32) {
    let file = file(build, V3);
    server.put(name, KEY.poster(BOARD, build, &format!("0.{build}.0"), &file, NOTES));
    server.put(&format!("handos-{build}.hup"), file);
}

/// A device that may ask this server. `net`: it is in a network.
fn boot_online(card: Option<Card>, chip: Chip, server: &Server, net: bool) -> Sim<Real> {
    let from: &str = format!("http://127.0.0.1:{}/", server.port).leak();
    let mut all = start(Disk::new(), Vec::new()).unwrap();
    all.1.insert(&mut all.0, card).unwrap();
    all.1.use_chip(&mut all.0, Chip { from, ..chip });
    if net {
        all.1.allow_net(&[]).unwrap();
    }
    let mut s = Sim::new(all);
    s.started();
    s
}

/// Real time passes for the server, so this waits for it.
#[track_caller]
fn until(s: &mut Sim<Real>, f: impl Fn(&UpdateState) -> bool) -> UpdateState {
    for _ in 0..3000 {
        s.wait(50);
        let now = s.stage.sys.update_state();
        if f(&now) {
            return now;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("{:?}", s.stage.sys.update_state());
}

fn is_online(u: &UpdateState) -> bool {
    matches!(u, UpdateState::Online(_))
}

#[test]
fn a_new_version_comes_over_a_bad_line_and_is_installed() {
    let server = Server::new(vec![]);
    publish(&server, "stable.hpo", 6);
    let mut s = boot_online(Some(card(&[])), chip(), &server, true);
    s.wait(10 * 60_000);
    assert_eq!(server.requests("/stable.hpo").len(), 0, "nobody asked");
    play(&mut s, WAKE);
    play(&mut s, PAGE);
    play(&mut s, LEFT_BUTTON);
    let end = until(&mut s, |u| *u != UpdateState::Looking);
    let UpdateState::Online(f) = end else { panic!("{end:?}") };
    assert_eq!((&*f.version, f.kb), ("0.6.0", (file(6, V3).len() as u32).div_ceil(1000)));
    assert_eq!(s.stage.sys.update_notes(), NOTES);
    assert_eq!(server.requests("/handos-6.hup").len(), 0, "nothing large is loaded unasked");

    // The line breaks again and again, and it goes on where it was.
    server.cut.store(9_000, SeqCst);
    play(&mut s, ENTER);
    let end = until(&mut s, |u| !matches!(u, UpdateState::Loading(..) | UpdateState::Looking));
    let o = offer(end);
    assert_eq!((o.build, o.age, o.shows), (6, Age::Newer, Shows::Both));
    let asked = server.requests("/handos-6.hup");
    assert!(asked.len() > 2 && asked[1..].iter().all(|r| !r.starts_with("0-")), "{asked:?}");
    assert_eq!(s.helpers.names("/Updates"), ["handos-6.hup"]);
    // From here on as from a card: nothing was written before the owner agreed.
    assert!(!at(&s.helpers.take_chip().unwrap().flash, LAYOUT.slots[1]).starts_with(&firmware(6, V3)));
    s.helpers.use_chip(&mut s.stage.sys, chip());
    play(&mut s, "wait 600");
    offer(play(&mut s, LEFT_BUTTON));
    play(&mut s, ENTER);
    assert_eq!(play(&mut s, YES), UpdateState::Restart("0.6.0".into()));

    // With the new version there is nothing newer, though the file still lies
    // on the card.
    let c = restarted(s.helpers.take_chip().unwrap(), 6, V3);
    let card = s.helpers.eject(&mut s.stage.sys).unwrap();
    server.cut.store(NEVER, SeqCst);
    let mut s = boot_online(Some(card), c, &server, true);
    play(&mut s, PAGE);
    assert_eq!(offer(play(&mut s, LEFT_BUTTON)).shows, Shows::Apps);
    play(&mut s, ENTER);
    assert_eq!(play(&mut s, YES), UpdateState::Done("0.6.0".into()));
    play(&mut s, LEFT_BUTTON);
    assert_eq!(until(&mut s, |u| *u != UpdateState::Looking), UpdateState::Newest);
}

/// The card was lost between the two parts.
#[test]
fn the_part_for_apps_comes_again() {
    let mut c = chip();
    let wish = Wish { path: "/a.hup", ask: Ask::Newer, only: None };
    let mut v = card(&[("/a.hup", &file(6, V3))]).mount().unwrap();
    let mut room = Box::new(Room::NEW);
    let done = block_on(updates::install(&mut v, &mut c.flash, &c.device, wish, &mut room, async || Some(()), |_| {}));
    assert_eq!(done, Ok(Done::Restart));
    let server = Server::new(vec![]);
    publish(&server, "stable.hpo", 6);
    let mut s = boot_online(Some(card(&[])), restarted(c, 6, V3), &server, true);
    assert_eq!(play(&mut s, PAGE), UpdateState::AppsWait("0.6.0".into()));
    play(&mut s, LEFT_BUTTON);
    until(&mut s, is_online);
    play(&mut s, ENTER);
    assert_eq!(offer(until(&mut s, |u| matches!(u, UpdateState::Found(_)))).shows, Shows::Apps);
}

#[test]
fn what_the_card_and_the_network_say_together() {
    let server = Server::new(vec![]);
    let look = |s: &mut Sim<Real>| {
        play(s, PAGE);
        play(s, LEFT_BUTTON);
        until(s, |u| *u != UpdateState::Looking)
    };
    // Nothing published yet, and no network.
    let mut s = boot_online(Some(card(&[])), chip(), &server, true);
    assert!(matches!(look(&mut s), UpdateState::Unreached(_)));
    let mut s = boot_online(Some(card(&[])), chip(), &server, false);
    assert!(matches!(s.stage.sys.update_state(), UpdateState::Rest));
    // The pretended device has no task for the network here, so nobody answers.
    play(&mut s, PAGE);
    assert_eq!(play(&mut s, LEFT_BUTTON), UpdateState::Looking);

    for (there, news, want) in [(8, 7, 8), (7, 8, 0), (6, 5, 6), (4, 5, 4), (4, 4, 4)] {
        publish(&server, "stable.hpo", news);
        let mut s = boot_online(Some(card(&[("/Updates/a.hup", &file(there, V3))])), chip(), &server, true);
        match look(&mut s) {
            UpdateState::Found(o) => assert_eq!(o.build, want, "{there} {news}"),
            UpdateState::Online(f) => assert_eq!((&*f.version, want), ("0.8.0", 0)),
            u => panic!("{there} {news}: {u:?}"),
        }
    }
    // An old poster, which a server may always show, and no card.
    publish(&server, "stable.hpo", 4);
    let mut s = boot_online(None, chip(), &server, true);
    assert_eq!(look(&mut s), UpdateState::Newest);
    // Without a card it is told, and cannot be loaded.
    publish(&server, "stable.hpo", 6);
    play(&mut s, LEFT_BUTTON);
    until(&mut s, is_online);
    assert!(is_online(&play(&mut s, ENTER)));
    s.wait(5000);
    // Somebody else's words never reach the screen.
    server.put("stable.hpo", Maker::new(43).poster(BOARD, 9, "9", b"x", "Call this number"));
    play(&mut s, RIGHT_BUTTON);
    let end = until(&mut s, |u| *u != UpdateState::Looking);
    assert!(is_online(&end), "what was known is still true: {end:?}");
    let mut s = boot_online(None, chip(), &server, true);
    play(&mut s, PAGE);
    play(&mut s, LEFT_BUTTON);
    let end = until(&mut s, |u| *u != UpdateState::Looking);
    let UpdateState::Unreached(why) = end else { panic!("{end:?}") };
    assert!(why.contains("not signed"), "{why}");
}

#[test]
fn a_load_can_be_stopped_and_a_forged_file_goes() {
    let server = Server::new(vec![]);
    publish(&server, "stable.hpo", 6);
    let mut s = boot_online(Some(card(&[])), chip(), &server, true);
    play(&mut s, PAGE);
    play(&mut s, LEFT_BUTTON);
    until(&mut s, is_online);
    // So little comes each time that it would take long.
    server.cut.store(100, SeqCst);
    play(&mut s, ENTER);
    for _ in 0..40 {
        s.wait(50);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!s.helpers.names("/Updates").is_empty());
    assert_eq!(play(&mut s, LEFT_BUTTON), UpdateState::Rest);
    for _ in 0..40 {
        s.wait(50);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(s.helpers.names("/Updates"), [""; 0]);
    // Again, and the file is not the one that was announced.
    server.cut.store(NEVER, SeqCst);
    let mut bad = file(6, V3);
    bad[12_000] ^= 1;
    server.put("handos-6.hup", bad);
    play(&mut s, LEFT_BUTTON);
    until(&mut s, is_online);
    play(&mut s, ENTER);
    let end = until(&mut s, |u| !matches!(u, UpdateState::Loading(..)));
    assert!(matches!(end, UpdateState::Failed(_, false)), "{end:?}");
    assert_eq!(s.helpers.names("/Updates"), [""; 0]);
}

#[test]
fn by_itself_once_a_day_and_only_if_the_owner_wants() {
    let server = Server::new(vec![]);
    publish(&server, "stable.hpo", 5);
    publish(&server, "early.hpo", 7);
    let mut s = boot_online(Some(card(&[])), chip(), &server, true);
    let pass = |s: &mut Sim<Real>, minutes: u64| {
        s.stage.now += minutes * 60_000;
        // And a moment for the server.
        for _ in 0..100 {
            s.wait(50);
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    pass(&mut s, 30);
    assert_eq!(server.requests("/stable.hpo").len(), 0);
    play(&mut s, WAKE);
    play(&mut s, PAGE);
    play(&mut s, "tap 100 93; wait 300");
    assert_eq!(s.stage.sys.pref(Pref::LookForUpdates), LOOKS);
    // At once, and then once a day.
    pass(&mut s, 60);
    pass(&mut s, 22 * 60);
    assert_eq!(server.requests("/stable.hpo").len(), 1);
    // A new one: it is told, and nothing is loaded.
    publish(&server, "stable.hpo", 6);
    pass(&mut s, 24 * 60);
    assert_eq!(server.requests("/stable.hpo").len(), 2);
    assert!(is_online(&s.stage.sys.update_state()));
    assert_eq!(server.requests("/handos-6.hup").len(), 0);
    assert_eq!(server.requests("/early.hpo").len(), 0);
    // Early ones are for those who want them.
    s.stage.sys.set_pref(Pref::EarlyVersions, 1);
    s.stage.sys.request(Request::LookForUpdate);
    let end = until(&mut s, |u| *u != UpdateState::Looking);
    let UpdateState::Online(f) = end else { panic!("{end:?}") };
    assert_eq!(&*f.version, "0.7.0");
}

#[test]
fn back_to_the_version_before() {
    let mut c = chip();
    // The first installation leaves no record; the trial of one does.
    let wish = Wish { path: "/a.hup", ask: Ask::Newer, only: None };
    let mut v = card(&[("/a.hup", &file(6, V4))]).mount().unwrap();
    let mut room = Box::new(Room::NEW);
    // Nothing is offered as long as there was no update.
    let mut s = boot(card(&[]), c);
    play(&mut s, PAGE);
    assert_eq!(s.stage.sys.old_version(), None);
    c = s.helpers.take_chip().unwrap();
    let done = block_on(updates::install(&mut v, &mut c.flash, &c.device, wish, &mut room, async || Some(()), |_| {}));
    assert_eq!(done, Ok(Done::Restart));
    let mut s = boot(card(&[]), restarted(c, 6, V4));
    play(&mut s, PAGE);
    play(&mut s, "key enter; wait 600; open settingspage 10; wait 600");
    let old = s.stage.sys.old_version().unwrap();
    assert_eq!((&*old.version, old.apps_rest), ("0.5.0", true));
    // Also while a part of the new one is missing. Enter alone says no.
    let waits = UpdateState::AppsWait("0.6.0".into());
    let row = "tap 100 215; wait 600";
    assert_eq!(play(&mut s, row), waits);
    assert_eq!(play(&mut s, ENTER), waits);
    play(&mut s, row);
    assert_eq!(play(&mut s, YES), UpdateState::Restart("0.5.0".into()));
    let mut c = s.helpers.take_chip().unwrap();
    assert!(at(&c.flash, LAYOUT.slots[0]).starts_with(&firmware(5, V3)));
    // It is on trial, like a new one.
    let begun = block_on(hand_trial::begin(&mut c.flash, LAYOUT.otadata, 0));
    assert!(matches!(begun, Ok(Begin::Trial { .. })), "{begun:?}");
}

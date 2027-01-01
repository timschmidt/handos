//! Whole installations on a simulated ESP32-S3: what is on it afterwards, and what is left when something goes wrong.
#![cfg(feature = "sim")]
use std::process::Command;
use std::sync::LazyLock;

use embassy_futures::block_on;
use embedded_storage_async::nor_flash::{ErrorType, MultiwriteNorFlash, NorFlash, NorFlashErrorKind, ReadNorFlash};
use hand_install::look::Found;
use hand_install::map::{self, FLASH, OTADATA, RUNE, SLOTS, STORES};
use hand_install::rules::{self, Model};
use hand_install::session::{Choice, Report, Way};
use hand_install::sim::{Faults, Sim, image, starts};
use hand_install::{Session, Stop, Task, Yes};
use hand_testkit::updates::Maker;
use hand_update::{BOARD_T_DECK_PRO, Device, HEADER_LEN, Header, Layout, Part, ROOM, SECTOR, Slot, Stamp};
use sha2::{Digest, Sha256};

const ABI: u32 = 0x0003_0003;
const SALT: [u8; 16] = *b"salt for a test.";
static LOADER: &[u8] = include_bytes!("../../../site/install/loader.bin");
static MAKER: LazyLock<Maker> = LazyLock::new(|| Maker::new(7));

// -- files and devices --------------------------------------------------------

fn firmware_with(build: u32, version: &str, constants: &[&[u8]], len: usize) -> Vec<u8> {
    let stamp = Stamp { build, interface: ABI }.to_bytes();
    image("handos-fw", version, &[&[&stamp[..]], constants].concat(), len)
}

/// As the bench builds it.
fn firmware(build: u32, version: &str) -> Vec<u8> {
    firmware_with(build, version, &[rules::GUARD, rules::TRIAL], 150_000)
}

fn part(image: &[u8]) -> Part {
    Part { len: image.len() as u32, interface: ABI, sha256: Sha256::digest(image).into() }
}

fn rune(build: u32) -> Vec<u8> {
    (0..70_000u32).map(|i| ((i * 7) >> 2) as u8 ^ build as u8).collect()
}

/// A release. It says nothing on a console, so it has neither of the two texts.
fn release_of(build: u32, firmware: &[u8], rune: Option<&[u8]>) -> Vec<u8> {
    let h = Header::of(BOARD_T_DECK_PRO, build, "0.9", Some(part(firmware)), rune.map(part)).unwrap();
    [&MAKER.seal(&h)[..], firmware, rune.unwrap_or_default()].concat()
}

fn release(build: u32) -> Vec<u8> {
    release_of(build, &firmware_with(build, "0.9", &[], 180_000), Some(&rune(build)))
}

fn put(flash: &mut [u8], at: u32, data: &[u8]) {
    flash[at as usize..][..data.len()].copy_from_slice(data);
}

fn entry(kind: u8, sub: u8, at: u32, len: u32) -> Vec<u8> {
    let mut e = vec![0xAA, 0x50, kind, sub];
    e.extend(at.to_le_bytes());
    e.extend(len.to_le_bytes());
    e.resize(32, 0);
    e
}

/// A device with another firmware, in a memory that is divided in another way.
fn from_the_maker() -> Vec<u8> {
    let mut f = vec![0xFF; FLASH as usize];
    put(&mut f, 0, LOADER);
    let table = [entry(1, 2, 0x9000, 0x5000), entry(1, 0, 0xE000, 0x2000), entry(0, 0x10, 0x1_0000, 0x64_0000)];
    put(&mut f, 0x8000, &table.concat());
    put(&mut f, 0x9000, b"the maker's settings");
    put(&mut f, 0x1_0000, &image("factory_test", "1.1", &[], 200_000));
    // Among what HandOS will use for the stores and for Rune.
    put(&mut f, 0xC9_0000, b"something of the maker's");
    put(&mut f, 0xFF_F000, b"the very end");
    f
}

/// A device with HandOS in the first slot, and an owner's entries.
fn with_handos(build: u32) -> Vec<u8> {
    let mut f = vec![0xFF; FLASH as usize];
    put(&mut f, 0, LOADER);
    put(&mut f, 0x8000, &map::table());
    put(&mut f, OTADATA.at, &rules::FIRST_RECORD);
    put(&mut f, map::LOCK.at, b"how the store is locked");
    put(&mut f, SLOTS[0].at, &firmware(build, "0.8"));
    put(&mut f, STORES.at, b"the owner's entries");
    f
}

struct Bench {
    page: Session,
    sim: Sim,
}

impl Bench {
    fn new(flash: Vec<u8>) -> Self {
        let mut page = Session::new(&[MAKER.public]);
        page.set_loader(LOADER.to_vec()).unwrap();
        Self { page, sim: Sim::new(flash) }
    }

    fn run(&mut self, way: Way, task: Task) -> Result<Report, Stop> {
        let sim = &mut self.sim;
        self.page.run(way, task, |ask| (sim.answer(ask), sim.now))
    }

    fn look(&mut self) -> Found {
        self.run(Way::Lines, Task::Look).unwrap().look.unwrap().found
    }

    /// And the file is chosen again.
    fn save(&mut self) {
        self.run(Way::Same, Task::Save { salt: SALT }).unwrap();
        let file = self.page.copy().unwrap().to_vec();
        self.page.check_saved(&file).unwrap();
    }
}

fn choice(yes: &[Yes]) -> Choice {
    let yes = yes.iter().fold(Yes(0), |a, b| a | *b);
    Choice { own: yes.has(Yes::OWN), model: Model::V11Audio, yes }
}

fn first() -> Task {
    Task::First(choice(&[Yes::REPLACE]))
}

fn update() -> Task {
    Task::Update(choice(&[]))
}

// -- the device's own code, on the same flash ---------------------------------

struct Mem<'a>(&'a mut Vec<u8>);

impl ErrorType for Mem<'_> {
    type Error = NorFlashErrorKind;
}
impl ReadNorFlash for Mem<'_> {
    const READ_SIZE: usize = 4;
    async fn read(&mut self, at: u32, b: &mut [u8]) -> Result<(), Self::Error> {
        b.copy_from_slice(&self.0[at as usize..][..b.len()]);
        Ok(())
    }
    fn capacity(&self) -> usize {
        self.0.len()
    }
}
impl NorFlash for Mem<'_> {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = SECTOR;
    async fn erase(&mut self, from: u32, to: u32) -> Result<(), Self::Error> {
        self.0[from as usize..to as usize].fill(0xFF);
        Ok(())
    }
    async fn write(&mut self, at: u32, b: &[u8]) -> Result<(), Self::Error> {
        self.0[at as usize..].iter_mut().zip(b).for_each(|(f, b)| *f &= b);
        Ok(())
    }
}
impl MultiwriteNorFlash for Mem<'_> {}

static KEYS: LazyLock<[hand_update::PublicKey; 1]> = LazyLock::new(|| [MAKER.public]);

fn device(build: u32, running: u32) -> Device<'static> {
    let place = |a: map::Area| Slot { start: a.at, len: a.len };
    let layout = Layout { otadata: OTADATA.at, slots: SLOTS.map(place), rune: place(RUNE) };
    Device { board: BOARD_T_DECK_PRO, keys: &*KEYS, stamp: Stamp { build, interface: ABI }, running, layout }
}

/// The device installs the first part of this file by itself, as from its card.
fn device_installs(d: &Device, flash: &mut Vec<u8>, file: &[u8]) {
    let (mut flash, mut room, mut buf) = (Mem(flash), [0; ROOM], [0; SECTOR]);
    block_on(async {
        let h = Header::open(file, d.keys, d.board).unwrap();
        let plan = d.plan(&mut flash, &h, Some(file.len() as u64), hand_update::Ask::Newer, &mut room).await.unwrap();
        let mut i = d.installer(&mut flash, &plan, &mut buf).await.unwrap();
        i.write(&mut flash, 0, &file[HEADER_LEN..]).await.unwrap();
        let done = loop {
            if let Some(v) = i.verify(&mut flash).await.unwrap() {
                break v;
            }
        };
        if plan.rune_follows() {
            d.note(&mut flash, &plan, file).await.unwrap();
        }
        _ = d.finish(&mut flash, &done, &mut room).await.unwrap();
    });
}

fn is_waiting(d: &Device, flash: &mut Vec<u8>) -> bool {
    block_on(d.waiting(&mut Mem(flash), &mut [0; ROOM])).unwrap().is_some()
}

/// Which file the Rune image in place is from, if the device would start it.
fn rune_build(d: &Device, flash: &mut Vec<u8>) -> Option<u32> {
    let (mut flash, mut room) = (Mem(flash), [0; ROOM]);
    block_on(d.read_known(&mut flash, &mut room)).unwrap();
    block_on(d.rune(&mut flash, d.known(&room))).unwrap().map(|h| h.build)
}

/// The new version runs for the first time, and finds that it works.
fn trial_passes(flash: &mut Vec<u8>, slot: u32) {
    let begun = block_on(hand_trial::begin(&mut Mem(flash), OTADATA.at, slot)).unwrap();
    assert_eq!(begun, hand_trial::Begin::Trial { start: 1 });
    block_on(hand_trial::healthy(&mut Mem(flash), OTADATA.at, slot)).unwrap();
}

fn python(script: &str, args: &[&std::path::Path]) -> Vec<u8> {
    let tools = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tools");
    let out = Command::new("python3").args(["-B", "-c", script]).args(args).env("PYTHONPATH", tools).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

// -- what is where ------------------------------------------------------------

#[test]
fn the_map_is_that_of_the_firmware() {
    let csv = include_str!("../../../fw/partitions.csv");
    let number = |s: &str| u32::from_str_radix(s.trim().trim_start_matches("0x"), 16).unwrap();
    let lines: Vec<Vec<&str>> = csv
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| l.split(',').map(str::trim).collect())
        .collect();
    assert_eq!(lines.len(), map::PARTITIONS.len());
    for (l, (name, _, _, at, len)) in lines.iter().zip(map::PARTITIONS) {
        assert_eq!((l[0], number(l[3]), number(l[4])), (name, at, len));
    }
    let table = map::table();
    // As espflash 4.3.0 wrote it from that file.
    assert_eq!(table[..19], *b"\xaa\x50\x01\x00\x00\x90\x00\x00\x00\x20\x00\x00otadata");
    let sum = [0xa8, 0x85, 0xc6, 0xc1, 0xab, 0x32, 0x86, 0x21, 0xa4, 0x96, 0x7e, 0x56, 0x56, 0xff, 0xfc, 0x38];
    assert_eq!(table[9 * 32 + 16..10 * 32], sum);
    assert_eq!(map::apps(&table), SLOTS);
}

#[test]
fn the_loader_is_the_one_that_is_named() {
    assert_eq!(LOADER.len(), map::LOADER_LEN);
    assert_eq!(Sha256::digest(LOADER)[..], map::LOADER_SHA256);
    assert!(rules::is_whole_image(LOADER));
}

/// tools/install.py for the same firmware on the same device, and the boot loader of tools/relayout.py.
#[test]
fn the_same_bytes_as_install_py() {
    let mut b = Bench::new(with_handos(4));
    let new = firmware(5, "0.9");
    b.page.set_own(new.clone()).unwrap();
    b.look();
    b.run(Way::Same, Task::Update(choice(&[Yes::OWN]))).unwrap();
    let boot = python("import sys, install; sys.stdout.buffer.write(install.boot_data())", &[]);
    assert_eq!(b.sim.flash[OTADATA.at as usize..][..OTADATA.len as usize], boot);
    let mut theirs = with_handos(4);
    put(&mut theirs, SLOTS[1].at, &new);
    put(&mut theirs, OTADATA.at, &boot);
    assert!(b.sim.flash == theirs);

    let dir = hand_testkit::Scratch::new("install");
    let path = dir.join("flash.bin");
    for flash in [theirs, with_handos(4)] {
        std::fs::write(&path, &flash).unwrap();
        let script = "import sys, relayout; print(relayout.starts(open(sys.argv[1], 'rb').read()))";
        let said = String::from_utf8(python(script, &[&path])).unwrap();
        assert_eq!(said.trim().parse().ok(), starts(&flash));
    }
}

// -- the ways that go well ----------------------------------------------------

#[test]
fn a_first_installation_and_back() {
    let before = from_the_maker();
    let mut b = Bench::new(before.clone());
    let found = b.look();
    assert!(matches!(&found, Found::Other(i) if i.name == "factory_test" && i.version == "1.1"), "{found:?}");
    let changes = b.sim.changes;
    b.save();
    assert_eq!(b.sim.changes, changes, "a copy changes nothing");
    let copy = b.page.copy().unwrap().to_vec();
    assert_eq!(copy[..FLASH as usize], before);
    assert!(!copy.windows(4).any(|w| w == &b.sim.mac[2..]), "the chip's address is in the copy");
    b.page.check_saved(&copy).unwrap();
    assert_eq!(b.page.check_saved(&copy[1..]), Err(Stop::BackupDamaged));

    b.page.set_release(release(5)).unwrap();
    let report = b.run(Way::Same, first()).unwrap();
    assert_eq!(report.look.unwrap().found, Found::HandOs { running: 0 });
    assert_eq!(starts(&b.sim.flash), Some(SLOTS[0].at as usize));
    let f = &mut b.sim.flash;
    assert!(f[STORES.at as usize..].iter().all(|b| *b == 0xFF));
    assert!(f[map::LOCK.at as usize..][..map::LOCK.len as usize].iter().all(|b| *b == 0xFF));
    // The device agrees: its own code finds the Rune image of this release, and nothing left to do.
    assert_eq!(rune_build(&device(5, 0), f), Some(5));
    assert!(!is_waiting(&device(5, 0), f));
    assert_eq!(block_on(hand_trial::begin(&mut Mem(f), OTADATA.at, 0)), Ok(hand_trial::Begin::Settled));

    b.run(Way::Same, Task::Leave).unwrap();
    assert!(!b.sim.is_in_loader());

    // On another day, in a page that knows nothing.
    let mut b = Bench::new(std::mem::take(&mut b.sim.flash));
    assert_eq!(b.page.set_file(copy.clone()), Err(Stop::Order));
    b.look();
    assert_eq!(b.page.set_file(copy).unwrap(), hand_install::backup::From::ThisDevice);
    assert_eq!(b.run(Way::Same, Task::BringBack { yes: Yes(0) }), Err(Stop::Replace));
    b.run(Way::Same, Task::BringBack { yes: Yes::REPLACE }).unwrap();
    assert!(b.sim.flash == before);
}

/// The device installs the same file by itself, and both flashes are the same: from each slot, twice.
#[test]
fn an_update_as_the_device_does_it() {
    let mut b = Bench::new(with_handos(4));
    let mut own = with_handos(4);
    for (build, slot) in [(5, 1), (6, 0), (7, 1)] {
        let file = release(build);
        b.page.set_release(file.clone()).unwrap();
        assert_eq!(b.look(), Found::HandOs { running: 1 - slot });
        let report = b.run(Way::Same, update()).unwrap();
        assert_eq!(report.look.unwrap().found, Found::Trial { running: slot });
        device_installs(&device(build - 1, 1 - slot as u32), &mut own, &file);
        assert!(b.sim.flash == own, "build {build}");
        assert_eq!(starts(&own), Some(SLOTS[slot].at as usize));

        // Not before it has shown that it works.
        assert_eq!(b.run(Way::Same, update()), Err(Stop::Trial));
        assert_eq!(b.run(Way::Same, Task::Second), Err(Stop::NoSecond));
        let d = device(build, slot as u32);
        trial_passes(&mut b.sim.flash, slot as u32);
        assert!(is_waiting(&d, &mut b.sim.flash));
        assert!(b.run(Way::Same, Task::Look).unwrap().second);
        b.run(Way::Same, Task::Second).unwrap();
        assert!(!is_waiting(&d, &mut b.sim.flash));
        assert_eq!(rune_build(&d, &mut b.sim.flash), Some(build));
        assert!(!b.run(Way::Same, Task::Look).unwrap().second);
        own.clone_from(&b.sim.flash);
        assert_eq!(own[STORES.at as usize..][..19], *b"the owner's entries");
        assert_eq!(own[map::LOCK.at as usize..][..23], *b"how the store is locked");
    }
}

/// Somebody held the key BOOT: then only a watchdog brings the device out again.
#[test]
fn by_hand() {
    let mut b = Bench::new(with_handos(4));
    b.sim.firmware_has_port = false;
    assert_eq!(b.run(Way::Lines, Task::Look), Err(Stop::Lost));
    b.sim.reset_with_boot_key();
    let report = b.run(Way::Hand, Task::Look).unwrap();
    assert_eq!(report.look.unwrap().found, Found::HandOs { running: 0 });
    b.run(Way::Same, Task::Leave).unwrap();
    b.sim.answer(&hand_install::io::Ask::Sleep { ms: 1000 });
    assert!(!b.sim.is_in_loader());
}

// -- what is refused ----------------------------------------------------------

/// Nothing at all is changed on a device that is not the right one.
#[test]
fn other_chips_are_left_alone() {
    type Change = fn(&mut Sim);
    let cases: [(Change, Stop); 7] = [
        (|s| s.chip = 0, Stop::NotS3),
        (|s| s.chip = 5, Stop::NotS3),
        (|s| s.flash_id = 0x17, Stop::FlashSize),
        (|s| s.flash_id = 0xFF, Stop::FlashSize),
        (|s| s.security = [1, 0, 0, 0, 0], Stop::Protected),
        (|s| s.security = [4, 0, 0, 0, 0], Stop::Protected),
        (|s| s.security = [0, 0, 0, 0, 1], Stop::Protected),
    ];
    for (change, why) in cases {
        let mut b = Bench::new(from_the_maker());
        change(&mut b.sim);
        assert_eq!(b.run(Way::Lines, Task::Look), Err(why));
        assert_eq!(b.sim.changes, 0);
    }
}

#[test]
fn what_needs_a_word_waits_for_it() {
    let mut b = Bench::new(from_the_maker());
    b.page.set_release(release(5)).unwrap();
    assert_eq!(b.run(Way::Lines, first()), Err(Stop::Order), "nobody has looked");
    b.look();
    assert_eq!(b.run(Way::Same, update()), Err(Stop::Table));
    assert_eq!(b.run(Way::Same, first()), Err(Stop::NoBackup));
    // The browser may have stored the file, or not: only the file itself tells.
    b.run(Way::Same, Task::Save { salt: SALT }).unwrap();
    assert_eq!(b.run(Way::Same, first()), Err(Stop::NotSaved));
    let file = b.page.copy().unwrap().to_vec();
    assert_eq!(b.page.check_saved(&file[..file.len() - 1]), Err(Stop::BackupDamaged));
    assert_eq!(b.run(Way::Same, first()), Err(Stop::NotSaved));
    b.page.check_saved(&file).unwrap();
    assert_eq!(b.run(Way::Same, Task::First(choice(&[]))), Err(Stop::Replace));
    assert_eq!(Stop::Replace.needs(), Yes::REPLACE);
    // Another copy is another file.
    b.run(Way::Same, Task::Save { salt: SALT }).unwrap();
    assert_eq!(b.run(Way::Same, first()), Err(Stop::NotSaved));
    b.page.check_saved(&file).unwrap();
    for model in [Model::Unknown, Model::V11Cellular, Model::V10Audio, Model::V10Cellular] {
        let c = Choice { model, ..choice(&[Yes::REPLACE]) };
        assert_eq!(b.run(Way::Same, Task::First(c)), Err(Stop::Model));
    }
    // The device has run in between, and has stored something.
    b.sim.flash[0x9100] = 0;
    assert_eq!(b.run(Way::Same, first()), Err(Stop::Changed));
    // Somebody took another device.
    b.sim.mac[5] ^= 1;
    assert_eq!(b.run(Way::Same, first()), Err(Stop::OtherDevice));
    b.look();
    assert_eq!(b.run(Way::Same, first()), Err(Stop::NoBackup), "that was the copy of the other one");
    b.page.set_loader(b"another loader".to_vec()).unwrap();
    assert_eq!(b.run(Way::Same, first()), Err(Stop::Loader));
    assert_eq!(b.sim.changes, 0);
}

#[test]
fn an_older_version_needs_a_word() {
    let mut b = Bench::new(with_handos(5));
    b.look();
    for build in [4, 5] {
        b.page.set_release(release(build)).unwrap();
        assert_eq!(b.run(Way::Same, update()), Err(Stop::Older));
    }
    assert_eq!(b.sim.changes, 0);
    b.run(Way::Same, Task::Update(choice(&[Yes::OLDER]))).unwrap();
}

/// If the records do not say which slot runs, nobody guesses.
#[test]
fn an_unknown_slot_is_not_guessed() {
    for damage in [vec![0xFF; 0x2000], vec![0; 0x2000]] {
        let mut f = with_handos(4);
        put(&mut f, OTADATA.at, &damage);
        let mut b = Bench::new(f);
        b.page.set_release(release(5)).unwrap();
        assert_eq!(b.look(), Found::Unsure);
        assert_eq!(b.run(Way::Same, update()), Err(Stop::Unsure));
        assert_eq!(b.sim.changes, 0);
    }
}

#[test]
fn files_that_are_refused() {
    let mut page = Session::new(&[MAKER.public]);
    let good = release(5);
    let refused = |page: &mut Session, f: &[u8]| page.set_release(f.to_vec()).unwrap_err();
    assert_eq!(refused(&mut Session::new(&[]), &good), Stop::NoRelease);
    assert_eq!(refused(&mut Session::new(&[Maker::new(8).public]), &good), Stop::Signature);
    assert_eq!(refused(&mut page, b"<!DOCTYPE html>"), Stop::Format);
    for at in [20, 300, HEADER_LEN - 1] {
        let mut f = good.clone();
        f[at] ^= 1;
        assert_eq!(refused(&mut page, &f), Stop::Signature, "{at}");
    }
    for at in [HEADER_LEN, HEADER_LEN + 9_000, good.len() - 1] {
        let mut f = good.clone();
        f[at] ^= 1;
        assert_eq!(refused(&mut page, &f), Stop::Damaged, "{at}");
    }
    assert_eq!(refused(&mut page, &good[..good.len() - 1]), Stop::Damaged);
    // Signed, but with a firmware that says another number; and one for checks only.
    assert_eq!(refused(&mut page, &release_of(6, &firmware(5, "x"), None)), Stop::Damaged);
    let checks = firmware_with(5, "x", &[rules::CHECK_ONLY], 90_000);
    assert_eq!(refused(&mut page, &release_of(5, &checks, None)), Stop::ChecksOnly);
    assert!(page.release().is_none());

    let own = |f: Vec<u8>| Session::new(&[]).set_own(f);
    assert_eq!(own(firmware(0, "mine")), Ok(()));
    assert_eq!(own(firmware_with(0, "x", &[rules::TRIAL], 9_000)), Err(Stop::NoGuard));
    assert_eq!(own(firmware_with(0, "x", &[rules::GUARD], 9_000)), Err(Stop::NoTrial));
    assert_eq!(own(checks), Err(Stop::ChecksOnly));
    assert_eq!(own(firmware_with(0, "x", &[], 0x4F_0000)), Err(Stop::TooLarge));
    assert_eq!(own(b"\x7fELF".to_vec()), Err(Stop::Format));
    let mut other_chip = firmware(0, "x");
    other_chip[12] = 0;
    assert_eq!(own(other_chip), Err(Stop::Damaged));
    let mut torn = firmware(0, "x");
    torn.pop();
    assert_eq!(own(torn), Err(Stop::Damaged));
}

#[test]
fn copies_that_are_refused() {
    let mut b = Bench::new(from_the_maker());
    b.look();
    b.save();
    let good = b.page.copy().unwrap().to_vec();
    let raw = good[..FLASH as usize].to_vec();
    let mut set = |f: Vec<u8>| b.page.set_file(f);
    use hand_install::backup::From;
    assert_eq!(set(good[..good.len() - 1].to_vec()), Err(Stop::BackupLength));
    assert_eq!(set(Vec::new()), Err(Stop::BackupLength));
    for at in [0, 0x77_7777, FLASH as usize, FLASH as usize + 70, FLASH as usize + 100, good.len() - 1] {
        let mut f = good.clone();
        f[at] ^= 1;
        assert_eq!(set(f), Err(Stop::BackupDamaged), "{at:#x}");
    }
    // From another program: it does not say from where.
    assert_eq!(set(raw.clone()), Ok(From::Unknown));
    assert_eq!(set(vec![0xFF; FLASH as usize]), Err(Stop::BackupEmpty));
    let mut no_firmware = raw;
    no_firmware[0x1_0000] = 0;
    assert_eq!(set(no_firmware), Err(Stop::BackupEmpty));

    // The same file at another device.
    let mut c = Bench::new(vec![0xFF; FLASH as usize]);
    c.sim.mac[4] ^= 0x10;
    c.look();
    assert_eq!(c.page.set_copy(good.clone()), Err(Stop::OtherDevice));
    assert_eq!(c.page.set_file(good), Ok(From::AnotherDevice));
    assert_eq!(c.run(Way::Same, Task::BringBack { yes: Yes::REPLACE }), Err(Stop::Foreign));
    assert_eq!(c.sim.changes, 0);
    c.run(Way::Same, Task::BringBack { yes: Yes::REPLACE | Yes::FOREIGN }).unwrap();
    assert!(c.sim.flash == from_the_maker());
}

// -- the cable ----------------------------------------------------------------

/// Cuts a task at every change of the flash (or at some 60 of them) and looks at what is left with `check`. Then the
/// cable is put in again, and `again` brings the device to its end.
fn cut_everywhere(
    start: &Bench,
    make: impl Fn() -> Bench,
    task: Task,
    check: impl Fn(&Sim),
    again: impl Fn(&mut Bench),
) {
    let mut whole = make();
    whole.run(Way::Same, task).unwrap();
    let all = whole.sim.changes;
    assert_eq!(start.sim.changes, 0);
    let step = (all / 60).max(1);
    // The last ones all: there it is decided what starts.
    for n in (0..all).filter(|n| n % step == 0 || *n < 6 || n + 8 >= all) {
        let mut b = make();
        b.sim.faults.cut_after_changes = Some(n);
        assert_eq!(b.run(Way::Same, task), Err(Stop::Lost), "{n} of {all}");
        check(&b.sim);
        b.sim.plug_in();
        again(&mut b);
        assert!(b.sim.flash == whole.sim.flash, "{n} of {all}");
    }
}

#[test]
fn an_update_that_is_cut_leaves_the_old_version() {
    let make = || {
        let mut b = Bench::new(with_handos(4));
        b.page.set_release(release(5)).unwrap();
        b.look();
        b
    };
    let old = with_handos(4);
    let whole = |sim: &Sim| starts(&sim.flash).unwrap() as u32;
    cut_everywhere(
        &make(),
        make,
        update(),
        |sim| {
            // The record of the new one may be there already; then the new one is whole.
            assert!(
                whole(sim) == SLOTS[0].at
                    || sim.flash[SLOTS[1].at as usize..][..180_000 - 9].iter().any(|b| *b != 0xFF)
            );
            assert!(sim.flash[..OTADATA.at as usize + SECTOR] == old[..OTADATA.at as usize + SECTOR]);
            assert!(
                sim.flash[map::LOCK.at as usize..SLOTS[1].at as usize]
                    == old[map::LOCK.at as usize..SLOTS[1].at as usize]
            );
            assert!(sim.flash[STORES.at as usize..] == old[STORES.at as usize..]);
        },
        |b| {
            if b.look() != (Found::Trial { running: 1 }) {
                b.run(Way::Same, update()).unwrap();
            }
        },
    );
}

#[test]
fn a_first_installation_that_is_cut_goes_on() {
    let ready = |file: &[u8]| {
        let mut b = Bench::new(from_the_maker());
        b.page.set_release(file.to_vec()).unwrap();
        b.look();
        b.save();
        b
    };
    let file = release(5);
    let whole_firmware = firmware_with(5, "0.9", &[], 180_000);
    let check = |sim: &Sim| {
        // Either nothing starts, or all of it is there. Never something between.
        if let Some(at) = starts(&sim.flash) {
            let maker = sim.flash[0x1_0000..].starts_with(&image("factory_test", "1.1", &[], 200_000));
            assert!(maker || (at as u32 == SLOTS[0].at && sim.flash[at..].starts_with(&whole_firmware)));
        }
    };
    let make = || ready(&file);
    cut_everywhere(&make(), make, first(), check, |b| {
        if !matches!(b.look(), Found::HandOs { .. }) {
            b.run(Way::Same, first()).unwrap();
        }
    });
    // The page was closed meanwhile. All that is left is the file.
    cut_everywhere(&make(), make, first(), check, |b| {
        let copy = b.page.copy().unwrap().to_vec();
        let flash = std::mem::take(&mut b.sim.flash);
        *b = Bench::new(flash);
        b.page.set_release(file.clone()).unwrap();
        let found = b.look();
        if !matches!(found, Found::HandOs { .. }) {
            b.page.set_copy(copy.clone()).unwrap();
            b.run(Way::Same, first()).unwrap();
        }
    });
}

/// Another version the second time, and another device.
#[test]
fn after_a_cut_somebody_changes_their_mind() {
    let mut b = Bench::new(from_the_maker());
    b.page.set_release(release(5)).unwrap();
    b.look();
    b.save();
    let copy = b.page.copy().unwrap().to_vec();
    b.sim.faults.cut_after_changes = Some(150);
    assert_eq!(b.run(Way::Same, first()), Err(Stop::Lost));
    b.sim.plug_in();

    // A second device, untouched: it needs a copy of its own.
    let half = std::mem::replace(&mut b.sim.flash, from_the_maker());
    b.sim.mac[5] ^= 1;
    b.look();
    let changes = b.sim.changes;
    assert_eq!(b.run(Way::Same, first()), Err(Stop::NoBackup));
    assert_eq!(b.sim.changes, changes);

    // The first one again, with another version.
    b.sim.flash = half;
    b.sim.mac[5] ^= 1;
    b.page.set_release(release(6)).unwrap();
    b.look();
    b.run(Way::Same, first()).unwrap();
    let mut whole = Bench::new(from_the_maker());
    whole.page.set_release(release(6)).unwrap();
    whole.look();
    whole.save();
    whole.run(Way::Same, first()).unwrap();
    assert!(b.sim.flash == whole.sim.flash);

    // Once HandOS runs there, the old copy is no reason any more to clear the device.
    b.sim.flash[STORES.at as usize] = 1;
    assert_eq!(b.run(Way::Same, first()), Err(Stop::Changed));
    b.page.set_copy(copy).unwrap();
    assert_eq!(b.run(Way::Same, first()), Err(Stop::Changed));
}

#[test]
fn a_copy_that_is_cut_goes_on_and_is_of_one_time() {
    let mut b = Bench::new(from_the_maker());
    b.look();
    let sent = b.sim.bytes;
    let mut cuts = 0;
    for n in 1..50 {
        b.sim.faults.cut_after_bytes = Some(b.sim.bytes + 40_000 + n);
        match b.run(if n == 1 { Way::Same } else { Way::Lines }, Task::Save { salt: SALT }) {
            Ok(_) => break,
            Err(e) => assert_eq!(e, Stop::Lost),
        }
        assert!(b.page.copy().is_none());
        cuts += 1;
        b.sim.plug_in();
        // It ran meanwhile, and counted its starts in a place that was read already.
        b.sim.flash[0x9040 + n as usize] = 0;
    }
    assert!(cuts > 2, "{cuts}, {}", b.sim.bytes - sent);
    assert_eq!(b.page.copy().unwrap()[..FLASH as usize], b.sim.flash);
}

#[test]
fn a_copy_that_is_brought_back_and_cut() {
    let mut b = Bench::new(from_the_maker());
    b.look();
    b.save();
    let copy = b.page.copy().unwrap().to_vec();
    let make = || {
        let mut b = Bench::new(with_handos(4));
        b.look();
        b.page.set_file(copy.clone()).unwrap();
        b
    };
    let task = Task::BringBack { yes: Yes::REPLACE };
    let check = |sim: &Sim| {
        // Before the first change it is still the old one.
        let at = starts(&sim.flash);
        let old = sim.flash[0x1_0000..].starts_with(&firmware(4, "0.8"));
        // What starts of the new contents finds all the rest of it.
        assert!(at.is_none() || old || sim.flash[0x1_0000..] == copy[0x1_0000..FLASH as usize]);
        assert!(at.is_none() || old || sim.flash[0x1_0000..].starts_with(&image("factory_test", "1.1", &[], 200_000)));
    };
    cut_everywhere(&make(), make, task, check, |b| {
        b.look();
        b.run(Way::Same, task).unwrap();
    });
}

/// Lost and changed bytes in both directions: it takes longer, or it ends with a sentence, but what is said to be
/// there is there.
#[test]
fn a_bad_cable() {
    let mut good = 0;
    for (n, one_in) in [(0, 200_000), (1, 60_000), (2, 20_000), (3, 5_000), (4, 500), (5, 40)] {
        let mut b = Bench::new(from_the_maker());
        b.page.set_release(release(5)).unwrap();
        b.sim.faults = Faults { noise: Some(one_in), loss_out: Some(one_in + n), ..Faults::default() };
        let all = |b: &mut Bench| {
            b.run(Way::Lines, Task::Look)?;
            b.run(Way::Same, Task::Save { salt: SALT })?;
            let before = b.sim.changes;
            assert_eq!(before, 0);
            let file = b.page.copy().unwrap().to_vec();
            assert!(file[..FLASH as usize] == from_the_maker());
            b.page.check_saved(&file)?;
            b.run(Way::Same, first())
        };
        match all(&mut b) {
            Ok(_) => {
                good += 1;
                assert_eq!(starts(&b.sim.flash), Some(SLOTS[0].at as usize));
                assert_eq!(rune_build(&device(5, 0), &mut b.sim.flash), Some(5));
            }
            Err(e) => {
                assert!(matches!(e, Stop::Silent | Stop::Garbled | Stop::Refused | Stop::Memory | Stop::NotS3), "{e:?}")
            }
        }
    }
    assert!(good >= 2, "{good}");
}

/// A block that was good when it was written and is not any more: the last look before the switch finds it.
#[test]
fn what_is_lost_later_is_noticed() {
    let mut b = Bench::new(with_handos(4));
    b.page.set_release(release(5)).unwrap();
    b.look();
    b.sim.faults.spoils = Some((150, SLOTS[1].at as usize + 100));
    assert_eq!(b.run(Way::Same, update()), Err(Stop::Memory));
    assert!(b.sim.changes >= 150);
    assert!(b.sim.log.iter().all(|at| !(OTADATA.at..OTADATA.at + OTADATA.len).contains(&(*at as u32))));
    assert_eq!(starts(&b.sim.flash), Some(SLOTS[0].at as usize));
}

/// A flash that is worn or lies: the boot record is not touched, so the old version starts.
#[test]
fn what_is_not_kept_is_noticed() {
    let faults = [
        Faults { worn: Some(SLOTS[1].at as usize + 0x1_2345), ..Faults::default() },
        Faults { lies: true, ..Faults::default() },
        Faults { refuse_every: Some(2), ..Faults::default() },
        Faults { is_dumb: true, ..Faults::default() },
    ];
    for f in faults {
        let mut b = Bench::new(with_handos(4));
        b.page.set_release(release(5)).unwrap();
        b.look();
        b.sim.faults = f.clone();
        let e = b.run(Way::Same, update()).unwrap_err();
        assert!(matches!(e, Stop::Memory | Stop::Silent | Stop::Refused | Stop::NotS3), "{f:?} {e:?}");
        assert_eq!(starts(&b.sim.flash), Some(SLOTS[0].at as usize));
        assert!(b.sim.log.iter().all(|at| !(OTADATA.at..OTADATA.at + OTADATA.len).contains(&(*at as u32))));
    }
}

// -- outside data -------------------------------------------------------------

/// Whatever lies in the flash or in a file, there is an answer and no panic.
#[test]
fn damaged_at_random() {
    let (mut dice, table) = (0x9E37_79B9u32, map::table());
    let mut roll = |n: usize| {
        dice ^= dice << 13;
        dice ^= dice >> 17;
        dice ^= dice << 5;
        dice as usize % n
    };
    let own = firmware(5, "0.9");
    let head = own[..512].to_vec();
    for _ in 0..20_000 {
        let mut t = table.clone();
        let mut h = head.clone();
        for _ in 0..=roll(4) {
            t[roll(400)] = roll(256) as u8;
            h[roll(512)] = roll(256) as u8;
        }
        for a in map::apps(&t) {
            assert!(a.at + a.len <= FLASH);
        }
        _ = hand_install::look::describe(&h[..roll(513)]);
        _ = rules::image_len(&h);
        let mut boot = [[0xFF; 32]; 2];
        boot[0] = rules::FIRST_RECORD;
        boot[1].fill_with(|| roll(256) as u8);
        boot[roll(2)][roll(32)] ^= 1 << roll(8);
        assert!(hand_install::look::running(&boot).is_none_or(|(slot, _)| slot < 2));
    }
    for _ in 0..200 {
        let mut f = own.clone();
        f[roll(300)] ^= 1 << roll(8);
        assert!(Session::new(&[]).set_own(f).is_err());
    }
}

/// How long it takes, reckoned with the numbers in `Sim::spend`: `cargo test … -- --nocapture reckoned`.
#[test]
fn reckoned_times() {
    let mut full = from_the_maker();
    let mut dice = 1u32;
    for b in full[0x5_0000..].iter_mut() {
        dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *b = (dice >> 24) as u8;
    }
    let fw = firmware_with(5, "0.9", &[], 0x4A_0000);
    let (mut b, rune) = (Bench::new(full), rune(5).repeat(20));
    b.page.set_release(release_of(5, &fw, Some(&rune))).unwrap();
    b.look();
    let mut minutes = Vec::new();
    for task in [Task::Save { salt: SALT }, first()] {
        let from = b.sim.now;
        b.run(Way::Same, task).unwrap();
        minutes.push((b.sim.now - from) / 60_000.0);
        let file = b.page.copy().unwrap().to_vec();
        b.page.check_saved(&file).unwrap();
    }
    println!("a full flash of 16 MB saved: {:.1} min; first installation: {:.1} min", minutes[0], minutes[1]);
    assert!(minutes[0] < 20.0 && minutes[1] < 5.0, "{minutes:?}");
}

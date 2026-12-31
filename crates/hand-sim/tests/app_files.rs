//! Apps as files on the card: how they come in and what a file cannot do, and
//! how one of the owner's goes out. Only the last test needs the real Rune.

use hand_apps::Id;
use hand_apps::services::*;
use hand_fs::host::{HostError, SparseDisk, blank, block_on};
use hand_fs::{BlockDevice, CacheSlot, FsKind, MountOptions, Sector, Volume};
use hand_rune_abi::calls::Permissions;
use hand_rune_abi::package::{self, FILE_MAX, FIRST_LINE, HEAD_MAX, Manifest, Package};
use hand_sim::card::{Card, put};
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::rune::built;
use hand_sim::script;
use hand_ui::Key;

const CODE: &str = "pub fn start() { 0 }\npub fn view(s) { ui::page(\"Tides\", []) }\n";

fn file(id: &str, name: &str, uses: Permissions, source: &str) -> Vec<u8> {
    let manifest = Manifest { id: id.into(), name: name.into(), category: "Media".into(), version: 1, uses };
    let mut out = String::new();
    Package { manifest, icon: Some([0x5a; 128]), source }.write(&mut out).unwrap();
    out.into_bytes()
}

fn tides() -> Vec<u8> {
    let mut uses = Permissions::default();
    uses.set(Permission::Http, true);
    uses.set(Permission::Gps, true);
    file("tides", "Tides", uses, CODE)
}

fn boot(disk: &Disk, card: Card) -> Sim<Real> {
    let mut all = start(disk.clone(), Vec::new()).unwrap();
    all.1.insert(&mut all.0, Some(card)).unwrap();
    let mut s = Sim::new(all);
    s.started();
    s
}

fn play(s: &mut Sim<Real>, script: &str) {
    script::run(s, script, 1).unwrap();
}

/// A card with one file, and Files with that opened.
fn open(disk: &Disk, bytes: &[u8]) -> Sim<Real> {
    let mut card = Card::Memory(blank(FsKind::Fat32, 1, 64 << 11));
    put(&mut card, "/a.rn", bytes).unwrap();
    let mut s = boot(disk, card);
    play(&mut s, "open files; wait 300; key enter; wait 600");
    assert_eq!(s.stage.shell.screen(), Id::Received);
    s
}

#[track_caller]
fn nothing_is_left(s: &Sim<Real>) {
    let sys = &s.stage.sys;
    assert_eq!((sys.programs(), sys.parcel(), sys.thrown()), (0, None, 0));
    assert!((1..200).all(|id| sys.program_by(id).is_none()));
}

const LEFT: &str = "tap 30 303; wait 300";
const MIDDLE: &str = "tap 105 303; wait 300";
const RIGHT: &str = "tap 215 303; wait 300";

#[test]
fn a_file_is_shown_then_kept_and_never_started() {
    for kind in [(FsKind::ExFat, 8), (FsKind::Fat32, 1)] {
        let disk = Disk::new();
        let mut card = Card::Memory(blank(kind.0, kind.1, 64 << 11));
        put(&mut card, "/Apps/Tides.rn", &tides()).unwrap();
        let mut s = boot(&disk, card);
        play(&mut s, "open files; wait 300; key enter; wait 300; key enter; wait 600");
        assert_eq!(s.stage.shell.screen(), Id::Received);
        for says in ["New app", "Tides", "From the", "Know where you are", "Use the network", "Nobody has checked"] {
            assert!(s.stage.says(says), "{says}");
        }
        let p = s.stage.sys.parcel().unwrap();
        assert_eq!((&*p.from, &*p.way, p.file, p.bytes, p.former), ("", "the card", true, CODE.len() as u32, None));
        assert_eq!(s.stage.sys.programs(), 0, "it is not among the owner's apps");
        // Its text can be read, but it does not run and nobody owns it.
        play(&mut s, LEFT);
        assert_eq!(s.stage.shell.screen(), Id::Code);
        s.stage.keys(&[Key::Char('x'), Key::Command('V'), Key::Enter, Key::Command('R')]);
        s.wait(300);
        let mut text = String::new();
        s.stage.sys.workshop(&mut |w| w.ed.text().parts(0..w.ed.text().len()).iter().for_each(|p| text += p));
        assert_eq!(text, CODE, "it can only be read");
        assert_eq!((s.stage.shell.screen(), s.stage.sys.progress().1), (Id::Code, RunState::Nothing));
        assert!(!s.stage.sys.run_program(p.id, false) && !s.stage.sys.run_program(p.id, true));
        s.stage.sys.adopt_program(p.id);
        assert!(s.stage.sys.program_by(p.id).unwrap().foreign);
        // Kept, and still nothing starts, not after a restart either.
        play(&mut s, "key back; wait 300");
        assert_eq!(s.stage.shell.screen(), Id::Received);
        play(&mut s, MIDDLE);
        let kept = s.stage.sys.program(0).unwrap();
        assert_eq!((&*kept.name, kept.foreign, kept.in_launcher, kept.category), ("Tides", true, false, 4));
        assert_eq!((kept.icon, s.stage.sys.programs()), (Some([0x5a; 128]), 1));
        assert!((0..2).all(|i| s.stage.sys.access(kept.id, i).unwrap().allowed.is_none()));
        play(&mut s, "wait 5000");
        assert_eq!(s.stage.sys.progress().1, RunState::Nothing);
        let mut s = boot(&disk, Card::empty());
        play(&mut s, "wait 5000");
        assert_eq!((s.stage.sys.programs(), s.stage.sys.progress().1), (1, RunState::Nothing));
        let came = s.stage.sys.came(kept.id).unwrap();
        assert_eq!((&*came.from, &*came.way, came.changed), ("", "the card", false));
    }
}

#[test]
fn whoever_does_not_keep_it_has_nothing_of_it() {
    let ways: [(&str, &str); 4] = [
        ("Cancel", RIGHT),
        ("back", "key back; wait 300"),
        ("another page", "open notes; wait 300"),
        ("read, and then another page", "key enter; wait 300; open launcher; wait 300"),
    ];
    for (name, way) in ways {
        let disk = Disk::new();
        let mut s = open(&disk, &tides());
        assert!(s.stage.sys.parcel().is_some(), "{name}");
        play(&mut s, way);
        nothing_is_left(&s);
        nothing_is_left(&boot(&disk, Card::empty()));
    }
    // The power goes while the page is open.
    let disk = Disk::new();
    let s = open(&disk, &tides());
    assert!(s.stage.sys.parcel().is_some());
    drop(s);
    nothing_is_left(&boot(&disk, Card::empty()));
    // The card goes, but the page has all that it needs.
    let mut s = open(&Disk::new(), &tides());
    s.helpers.eject(&mut s.stage.sys).unwrap();
    play(&mut s, &format!("wait 300; {MIDDLE}"));
    assert_eq!(s.stage.sys.programs(), 1);
}

#[test]
fn a_file_that_is_not_right_is_refused() {
    let good = tides();
    let text = String::from_utf8(good.clone()).unwrap();
    let with = |a: &str, b: &str| {
        assert!(text.contains(a));
        text.replacen(a, b, 1).into_bytes()
    };
    let named = |name: &str| file("tides", name, Permissions::default(), CODE);
    let coded = |code: &str| file("tides", "Tides", Permissions::default(), code);
    let s = &hand_apps::strings::EN;
    let bad = s.bad_app;
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("empty", Vec::new(), bad[0]),
        ("only code", CODE.into(), bad[0]),
        ("binary", vec![0xff; 4096], bad[0]),
        ("a later format", with("app 1", "app 2"), bad[1]),
        ("a permission that does not exist", with("uses:", "uses: everything"), bad[1]),
        ("a byte too much", [&good[..], &vec![b' '; FILE_MAX + 1 - good.len()]].concat(), bad[2]),
        ("a megabyte", [&good[..], &vec![b'\n'; 1 << 20]].concat(), bad[2]),
        ("a head without an end", format!("{FIRST_LINE}\n{}", "// x: y\n".repeat(HEAD_MAX / 4)).into(), bad[2]),
        ("the end is missing", good[..good.len() - 9].to_vec(), bad[3]),
        ("one letter changed", with("view(s)", "view(t)"), bad[3]),
        ("not text", [&good[..], &[0xc3, 0x28]].concat(), bad[3]),
        ("no name", with("// name: Tides\n", ""), bad[4]),
        ("a name of two lines", with("name: Tides", "name: Ti\u{2028}des"), bad[4]),
        ("half a picture", with("5a5a", "5a"), bad[4]),
        ("a path as its id", with("id: tides", "id: ../tides"), bad[4]),
        ("text that turns around", coded("// \u{202e}}; if safe {\npub fn main() {}\n"), bad[5]),
        ("text that nobody sees", coded("pub fn main() { let a\u{200b} = 1; }\n"), bad[5]),
        ("a name of ours", named("Settings"), s.name_is_ours),
        ("nearly a name of ours", named("Sett\u{456}ngs"), s.name_is_strange),
    ];
    for (name, bytes, why) in cases {
        let disk = Disk::new();
        let mut s = open(&disk, &bytes);
        assert_eq!(s.stage.sys.arriving(), Arriving::Refused(why), "{name}");
        assert!(s.stage.says("Not taken"), "{name}");
        nothing_is_left(&s);
        play(&mut s, "key enter; wait 300");
        assert_eq!((s.stage.shell.screen(), s.stage.sys.arriving()), (Id::Files, Arriving::Nothing), "{name}");
    }
    // Lines may end as on Windows, which changes nothing.
    let s = open(&Disk::new(), text.replace('\n', "\r\n").as_bytes());
    assert_eq!(s.stage.sys.parcel().unwrap().bytes, CODE.len() as u32);
    // The largest file that there can be.
    let most = "// 4567890123456789012345678901\n".repeat(1024);
    let s = open(&Disk::new(), &file("tides", "Tides", Permissions::default(), &most));
    assert_eq!(s.stage.sys.parcel().unwrap().bytes, 32 << 10);
}

/// A card that is taken out after so many sectors were read.
struct Leaves(SparseDisk, u64);

impl BlockDevice for Leaves {
    type Error = HostError;
    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), HostError> {
        self.1 = self.1.checked_sub(buf.len() as u64).ok_or(HostError::PowerCut)?;
        self.0.read(lba, buf).await
    }
    async fn write(&mut self, _: u32, _: &[Sector]) -> Result<(), HostError> {
        Err(HostError::PowerCut)
    }
    async fn sync(&mut self) -> Result<(), HostError> {
        Ok(())
    }
    fn sector_count(&self) -> u32 {
        self.0.sector_count()
    }
}

#[test]
fn a_card_that_is_pulled_out_leaves_nothing() {
    let most = "// 4567890123456789012345678901\n".repeat(700);
    let mut card = Card::Memory(blank(FsKind::Fat32, 1, 64 << 11));
    put(&mut card, "/a.rn", &file("tides", "Tides", Permissions::default(), &most)).unwrap();
    let Card::Memory(disk) = &card else { unreachable!() };
    let copy = disk.clone();
    let mut s = boot(&Disk::new(), card);
    play(&mut s, "open files; wait 300");
    s.stage.open(Id::Received, 0);
    let (mut refused, mut sectors) = (0, 0);
    let done = loop {
        let sys = &mut s.stage.sys;
        assert!(sys.open_app_file(0));
        assert_eq!(sys.arriving(), Arriving::Reading);
        let mut cache = vec![CacheSlot::EMPTY; 8];
        let options = MountOptions::default();
        let device = Leaves(copy.clone(), u64::MAX);
        let mut v = block_on(Volume::mount(device, &mut cache, options)).unwrap();
        v.device().1 = sectors;
        _ = block_on(sys.card_step(&mut v));
        match sys.arriving() {
            Arriving::Refused(_) => {
                assert!(sys.parcel().is_none() && sys.programs() == 0, "{sectors}");
                refused += 1;
            }
            state => break state,
        }
        sectors += 1;
    };
    assert_eq!((done, s.stage.sys.parcel().unwrap().bytes as usize), (Arriving::Nothing, most.len()));
    assert!(refused > 40, "{refused}");
    // Before it was even read.
    assert!(s.stage.sys.open_app_file(0));
    s.stage.sys.set_card(false);
    assert!(matches!(s.stage.sys.arriving(), Arriving::Refused(_)) && s.stage.sys.parcel().is_none());
    assert!(!s.stage.sys.open_app_file(0));
}

#[test]
fn a_file_takes_the_place_of_nothing_without_a_question() {
    let disk = Disk::new();
    let mut s = open(&disk, &tides());
    // The owner's own, of the same name and even once of the same file.
    let mine = s.stage.sys.create_program("Tides", "// mine\n").unwrap();
    play(&mut s, "wait 100");
    assert!(s.stage.says("You have an app of this name"));
    assert_eq!(s.stage.sys.parcel().unwrap().former, None);
    play(&mut s, MIDDLE);
    assert_eq!((s.stage.sys.programs(), s.stage.sys.program_by(mine).unwrap().foreign), (2, false));
    let theirs = (0..2).map(|i| s.stage.sys.program(i).unwrap().id).find(|id| *id != mine).unwrap();
    // The owner allows something, and gets another file that says it is the
    // same app and wants more.
    s.stage.sys.set_access(theirs, 0, true);
    let mut card = Card::Memory(blank(FsKind::Fat32, 1, 64 << 11));
    let mut uses = Permissions::default();
    for p in [Permission::Http, Permission::Gps, Permission::Mic] {
        uses.set(p, true);
    }
    put(&mut card, "/b.rn", &file("tides", "Sunny", uses, "// other\n")).unwrap();
    drop(s);
    let mut s = boot(&disk, card);
    play(&mut s, "open files; wait 300; key enter; wait 600");
    let id = s.stage.sys.parcel().unwrap().id;
    assert_eq!(s.stage.sys.parcel().unwrap().former, Some(Former { id: theirs, proven: false }));
    play(&mut s, MIDDLE);
    for says in ["“Tides” goes, and this one gets its data.", "Nothing proves", "allowed nothing"] {
        assert!(s.stage.says(says), "{says}");
    }
    // Enter says no.
    play(&mut s, "key enter; wait 300");
    assert!(s.stage.sys.parcel().is_some() && s.stage.sys.program_by(theirs).is_some());
    play(&mut s, &format!("{MIDDLE}; key right; key enter; wait 600"));
    let sys = &s.stage.sys;
    assert_eq!((sys.programs(), sys.parcel(), sys.program_by(id).is_some()), (2, None, false));
    assert_eq!((&*sys.program_by(theirs).unwrap().name, sys.progress().1), ("Tides", RunState::Nothing));
    let asked: Vec<_> = (0..).map_while(|i| sys.access(theirs, i)).map(|a| a.allowed).collect();
    assert_eq!(asked, [None; 3]);
    assert_eq!(&*sys.program_by(mine).unwrap().name, "Tides");
}

#[test]
fn an_app_of_the_owner_goes_to_the_card_without_its_data() {
    let Some(engine) = built() else {
        eprintln!("skipped: target/rune/hand-rune is not built");
        return;
    };
    let mut s = boot(&Disk::new(), Card::Memory(blank(FsKind::Fat32, 1, 64 << 11)));
    s.use_rune(&engine).unwrap();
    let source = "pub fn start() { #{ word: \"hedge\" + \"hog7\" } }\n\
                  pub fn view(s) { ui::page(\"Tea\", []).button(\"Go\", go) }\n\
                  async fn go(s) { s.word = http::get(\"http://a.example/\").await?.text; }\n";
    let id = s.stage.sys.create_program("Tea: or not?", source).unwrap();
    s.stage.open(Id::AppPage, id);
    s.stage.keys(&[Key::Command('S')]);
    s.wait(300);
    assert!(s.helpers.names("/Apps").is_empty(), "nobody knows yet what it asks for");
    s.stage.open(Id::RuneApp, id);
    for _ in 0..200 {
        s.wait(100);
    }
    let sys = &mut s.stage.sys;
    assert_eq!(sys.progress(), (id, RunState::Open), "{:?}", sys.report().unwrap().flaws());
    let saved = sys.needs(id).saved;
    assert!(saved > 0);
    sys.set_access(id, 0, true);
    s.stage.open(Id::AppPage, id);
    for name in ["Tea- or not-.rn", "Tea- or not- 2.rn"] {
        s.stage.keys(&[Key::Command('S')]);
        s.wait(600);
        assert!(s.helpers.names("/Apps").contains(&name.to_owned()), "{:?}", s.helpers.names("/Apps"));
    }
    assert_eq!(s.stage.sys.needs(id).saved, saved);
    let bytes = s.helpers.contents("/Apps/Tea- or not-.rn").unwrap();
    let text = core::str::from_utf8(&bytes).unwrap();
    let p = package::read(&bytes).unwrap();
    assert_eq!((&*p.manifest.id, &*p.manifest.name, p.source), ("tea-or-not", "Tea: or not?", source));
    assert!(p.manifest.uses.has(Permission::Http));
    // The head has these lines and no others, and what it saved is not in it.
    let head = text.split("\n\n").next().unwrap();
    let keys: Vec<_> = head.lines().skip(1).map(|l| l.split(':').next().unwrap()).collect();
    assert_eq!(keys, ["// id", "// name", "// category", "// version", "// uses", "// check"]);
    assert!(!text.contains("hedgehog7"));
    // Back again it is an app of somebody: a file cannot say more.
    play(&mut s, "open files; wait 300; key enter; wait 300; key enter; wait 600");
    let parcel = s.stage.sys.parcel().unwrap();
    assert!(parcel.former.is_none() && s.stage.sys.program_by(parcel.id).unwrap().foreign);
    // One of others stays where it is.
    play(&mut s, MIDDLE);
    s.stage.open(Id::AppPage, parcel.id);
    s.stage.keys(&[Key::Command('S')]);
    s.wait(600);
    assert_eq!(s.helpers.names("/Apps").len(), 2);
}

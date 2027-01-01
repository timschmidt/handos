//! Another language for the screens, as its owner meets it.

use hand_apps::Id;
use hand_apps::services::*;
use hand_apps::strings::{EN, Strings};
use hand_sim::languages::words;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_system::tongue;
use hand_ui::{Key, Surface, Told};
use std::collections::{BTreeSet, HashSet};

const DE: usize = 1;

fn boot(disk: &Disk) -> Sim<Real> {
    let mut s = Sim::new(start(disk.clone(), Vec::new()).unwrap());
    s.started();
    s
}

fn keys(s: &mut Sim<Real>, keys: &[Key]) {
    for k in keys {
        s.stage.keys(&[*k]);
        s.wait(200);
    }
}

/// The page Language & region, whose first row is the language. The list opens
/// at the one that is chosen.
fn choose(s: &mut Sim<Real>, step: Key) {
    s.stage.open(Id::SettingsPage, 8);
    s.wait(200);
    keys(s, &[Key::Enter]);
    keys(s, &[step, Key::Enter]);
}

#[test]
fn the_choice_changes_all_pages_at_once_and_stays() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    let de = words(DE);
    assert_ne!(de.calendar, EN.calendar);
    choose(&mut s, Key::Down);
    assert_eq!(s.stage.sys.pref(Pref::Language), DE as i32);
    assert!(s.stage.says(de.language[1].name), "the page that is open stays English");
    s.stage.open(Id::Calendar, 0);
    assert!(s.stage.says("Dez"));
    // What services say by themselves.
    let untitled = s.stage.sys.add(Record::Note, Moment::default());
    assert_ne!(untitled, 0);
    s.switch_off().unwrap();
    drop(s);

    let mut s = boot(&disk);
    s.stage.open(Id::Calendar, 0);
    assert!(s.stage.says("Dez"), "after a restart");
    choose(&mut s, Key::Up);
    assert!(!s.stage.says(de.language[1].name));
    assert!(s.stage.says(EN.language[1].name));
}

#[test]
fn apps_and_settings_are_found_by_the_words_of_the_language() {
    let mut s = boot(&Disk::new());
    s.stage.sys.set_pref(Pref::Language, DE as i32);
    s.wait(200);
    for (typed, shows) in [("kalen", "Kalender"), ("zeitz", "Zeitzone"), ("gross", "Großer")] {
        s.stage.home();
        keys(&mut s, &[Key::Command('F')]);
        s.stage.type_text(typed);
        s.wait(500);
        let found = texts(&mut s);
        assert!(found.iter().any(|t| t.contains(shows)), "{typed}: {found:?}");
        // It would still be there the next time.
        keys(&mut s, &vec![Key::Backspace; typed.len()]);
    }
}

/// A package names its category in English, whoever reads it.
#[test]
fn an_app_keeps_its_category_in_another_language() {
    let category = |language: usize| {
        let mut s = boot(&Disk::new());
        s.stage.sys.set_pref(Pref::Language, language as i32);
        s.wait(200);
        let all: Vec<_> = (0..5).map(|i| s.stage.sys.take_sample(i).unwrap()).collect();
        all.into_iter().map(|id| s.stage.sys.program_by(id).unwrap().category).collect::<Vec<_>>()
    };
    assert!(category(0).iter().any(|c| *c != 3), "what has no category is a tool, so these say nothing");
    assert_eq!(category(0), category(DE));
}

/// It knows only how English is said, so German words would be a riddle.
#[test]
fn the_screen_reader_switches_to_english_and_back() {
    let mut s = boot(&Disk::new());
    s.stage.sys.set_pref(Pref::Language, DE as i32);
    s.wait(200);
    assert!(std::ptr::eq(s.stage.sys.words(), words(DE)));
    s.stage.sys.set_pref(Pref::Speech, 1);
    s.wait(200);
    assert!(std::ptr::eq(s.stage.sys.words(), &raw const EN));
    s.stage.sys.set_pref(Pref::Speech, 0);
    s.wait(200);
    assert!(std::ptr::eq(s.stage.sys.words(), words(DE)));
}

/// Only listens.
#[derive(Default)]
struct Ear(Vec<String>);

impl Surface for Ear {
    fn size(&self) -> (i32, i32) {
        (240, 320)
    }
    fn write(&mut self, _: i32, _: i32, _: u32, _: u32) {}
    fn read(&self, _: i32, _: i32) -> u32 {
        0
    }
    fn tell(&mut self, what: Told<'_>) {
        if let Told::Text { text, .. } = what {
            self.0.push(text.into());
        }
    }
}

/// All that is on the page.
fn texts(s: &mut Sim<Real>) -> Vec<String> {
    let mut ear = Ear::default();
    s.stage.shell.draw(&mut s.stage.sys, &mut ear, s.stage.now);
    ear.0
}

fn parts(t: &str) -> impl Iterator<Item = &str> {
    t.split(|c: char| !c.is_alphabetic()).filter(|w| w.chars().count() > 2)
}

/// Pages that show what is English in every language, or books and files with
/// English names.
const ENGLISH: [Id; 12] = [
    Id::Licences,
    Id::Licence,
    Id::Crash,
    Id::Reference,
    Id::RefModule,
    Id::RefPage,
    Id::Books,
    Id::Contents,
    Id::Page,
    Id::Library,
    Id::Shelf,
    Id::Files,
];

/// What the stand-ins of this computer say for the radios and the battery, and
/// names.
const STANDS_IN: [&str; 21] = [
    "Off",
    "Off · last fix 09:12",
    "14 near",
    "MeshCore · 869.6 MHz · 14 nodes",
    "Not fitted (audio model)",
    "30 fps, normal",
    "72 %, 5 days left",
    "SD 21 GB free",
    "Volume 60 %",
    "from GPS, 2 h ago",
    "Donnerstag, 24. Dezember · from GPS",
    "At rest",
    "Messages",
    "Terminal, Messages",
    "Connected",
    "Saved",
    "ridge-hut",
    "Public",
    "New York",
    "Water the plants",
    "Australia",
];

/// A word that is only in the English list, on a page in German: somebody has
/// written it into the program, or asked `EN` for it. With the real services,
/// as most of it would be theirs.
#[test]
fn no_page_says_english_words_in_german() {
    let mut s = boot(&Disk::new());
    s.stage.sys.set_pref(Pref::Language, DE as i32);
    s.wait(200);
    let known: HashSet<&str> = hand_words::texts(words(DE)).iter().flat_map(|t| parts(t)).collect();
    let english: HashSet<&str> = hand_words::texts(&EN).iter().flat_map(|t| parts(t)).collect();
    let mut bad = BTreeSet::new();
    for id in Id::ALL.iter().filter(|id| !ENGLISH.contains(id)) {
        let args = if matches!(id, Id::SettingsPage | Id::HardwareStep) { 0..15 } else { 0..2 };
        for arg in args {
            s.stage.home();
            s.stage.open(*id, arg);
            s.wait(200);
            for t in &texts(&mut s) {
                if !STANDS_IN.contains(&&**t) && parts(t).any(|w| english.contains(w) && !known.contains(w)) {
                    bad.insert(format!("{id:?} {arg}: {t}"));
                }
            }
        }
    }
    let list: Vec<_> = bad.into_iter().collect();
    assert!(list.is_empty(), "{}", list.join("\n"));
}

/// On the device the place for one is fixed: fw/src/rune.rs.
#[test]
fn each_language_has_room_on_the_device() {
    for (code, table) in hand_languages::TABLES {
        let form = hand_words::Table::open(table).unwrap();
        // A reference to a text is half as long there.
        let needs = hand_words::needs::<Strings>(&form) - size_of::<Strings>() / 2;
        assert!(needs + 4096 <= tongue::ROOM, "{code}: {needs} bytes of {}", tongue::ROOM);
    }
}

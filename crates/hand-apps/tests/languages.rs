//! Every screen of the packet in every language: nothing is cut off, covered
//! or out of the picture that is whole in English.
//!
//! `HAND_PICTURES=DIR cargo test -p hand-apps --test languages pictures` draws
//! them all, to be looked at, and with `HAND_SIZE=1` in large text.
mod paper;

use hand_apps::Id;
use hand_apps::scenes::{SCENES, Stage};
use hand_apps::services::*;
use hand_apps::strings::{EN, Strings};
use hand_languages::make;
use hand_ui::font;
use paper::{Paper, faults, stage};
use std::collections::BTreeSet;
use std::sync::LazyLock;

/// The words of a table, unpacked as on the device.
fn load(table: &[u8]) -> &'static Strings {
    let form = hand_words::Table::open(table).unwrap();
    let room = vec![0; hand_words::needs::<Strings>(&form)].leak();
    hand_words::load(table, &EN, room, &mut vec![0; hand_words::SCRATCH]).unwrap()
}

type Scene = (&'static str, fn(&mut Stage));

fn languages() -> [(&'static str, &'static Strings); 2] {
    static ALL: LazyLock<[(&str, &Strings); 2]> =
        LazyLock::new(|| hand_languages::TABLES.map(|(code, table)| (code, load(table))));
    *ALL
}

/// `size`: of the text, 0 or 1.
fn draw(name: &str, scene: fn(&mut Stage), words: &'static Strings, size: i32) -> Paper {
    let mut s = stage(name);
    s.sys.words = words;
    let place = languages().iter().position(|(_, w)| std::ptr::eq(words, *w));
    s.sys.set_pref(Pref::Language, place.map_or(0, |i| i as i32 + 1));
    scene(&mut s);
    if size > 0 {
        s.sys.set_pref(Pref::RowSize, size);
        s.settle();
    }
    Paper::of(&mut s)
}

fn parts(t: &str) -> impl Iterator<Item = &str> {
    t.split(|c: char| !c.is_alphabetic()).filter(|w| !w.is_empty())
}

/// What a text in memory of a fixed size may have lost: its last word is none,
/// but begins one that the language has.
fn is_short(t: &str, known: &BTreeSet<&str>) -> bool {
    let Some(last) = parts(t).last().filter(|w| t.ends_with(w) && w.chars().count() > 1) else { return false };
    let next = known.range(last..).next();
    next.is_some_and(|w| *w != last && w.starts_with(last))
}

/// Known, and good as it is: the scene, the language or "", and how the fault
/// begins.
const KNOWN: [(&str, &str, &str); 6] = [
    // What the game says lies over its numbers in English too.
    ("74g", "", "over another: "),
    // The name that it was given by itself is as long as in English.
    ("27c", "", "cut: "),
    ("74g", "", "covered: "),
    // Only the tail of the q above it touches the é.
    ("74a", "fr", "on ink: Gardé"),
    // A dialog that is as high as the screen covers the line of HandOS.
    ("64f", "", "covered: HandOS"),
    ("64f", "", "over another: "),
];

/// What is wrong with a scene in a language and not in English.
fn worse(name: &str, scene: fn(&mut Stage), size: i32, code: &str, words: &'static Strings) -> Vec<String> {
    let wide = name.contains("wide") || name.contains("sideways");
    let (ours, theirs) = (draw(name, scene, &EN, size), draw(name, scene, words, size));
    let (old, all) = (faults(&ours, wide), faults(&theirs, wide));
    let mut new: Vec<_> = all.difference(&old).cloned().collect();
    // Some of what lies over each other is meant so, or is there in English too.
    let kind = |f: &str| f.split(": ").next().unwrap_or("").to_string();
    let many = |of: &BTreeSet<String>, k: &str| of.iter().filter(|f| kind(f) == k).count();
    new.retain(|f| {
        matches!(kind(f).as_str(), "cut" | "outside" | "not filled in") || many(&all, &kind(f)) > many(&old, &kind(f))
    });
    let texts = hand_words::texts(words).iter().copied().chain(ours.texts.iter().map(|t| t.text.as_str()));
    let known: BTreeSet<&str> = texts.flat_map(parts).collect();
    new.extend(theirs.texts.iter().filter(|t| is_short(&t.text, &known)).map(|t| format!("short: {}", t.text)));
    new.retain(|f| !KNOWN.iter().any(|k| name.starts_with(k.0) && code.starts_with(k.1) && f.starts_with(k.2)));
    // How much there is of it, for whoever looks for a shorter word.
    let room = |f: &str| {
        let cut = theirs.texts.iter().find(|t| t.cut && f.strip_prefix("cut: ") == Some(&t.text))?;
        let face = paper::FACES.iter().find(|face| face.cap == cut.at.h)?;
        Some(format!(" ({} of {} px)", cut.at.w, face.width(&cut.text)))
    };
    let large = if size > 0 { ", large" } else { "" };
    new.iter().map(|f| format!("{code} {name}{large}: {f}{}", room(f).unwrap_or_default())).collect()
}

/// Pages that the packet has no picture of, with the choice of the language.
const MORE: [Scene; 2] = [
    ("setup-clock", |s| s.open(Id::Setup, 0)),
    ("setup-languages", |s| {
        s.open(Id::Setup, 0);
        s.tap(30, 306);
        s.settle();
    }),
];

#[test]
fn every_language_fits_every_screen() {
    let all: Vec<_> = SCENES.into_iter().chain(MORE).flat_map(|s| [(s, 0), (s, 1)]).collect();
    let bad = std::thread::scope(|s| {
        let check = |some: &[(Scene, i32)]| {
            let mut bad = vec![];
            for ((name, scene), size) in some {
                languages().iter().for_each(|(code, words)| bad.extend(worse(name, *scene, *size, code, words)));
            }
            bad
        };
        let runs: Vec<_> = all.chunks(all.len().div_ceil(8)).map(|some| s.spawn(move || check(some))).collect();
        runs.into_iter().flat_map(|r| r.join().unwrap()).collect::<BTreeSet<_>>()
    });
    let list: String = bad.iter().map(|f| format!("{f}\n")).collect();
    assert!(bad.is_empty(), "{} faults\n{list}", bad.len());
}

/// The test above is worth something only if it finds what is too long.
#[test]
fn a_text_that_is_too_long_is_found() {
    let words = make::english(include_str!("../src/strings.rs")).unwrap();
    let long = make::Entry {
        key: words.iter().find(|w| w.text == "Display").unwrap().key(),
        english: "Display".into(),
        text: "Bildschirmeinstellungen und mehr davon".into(),
        is_old: false,
    };
    let long = load(&make::table("xx", &words, &make::Po { entries: vec![long], ..make::Po::default() }));
    let (name, scene) = SCENES.into_iter().find(|s| s.0.starts_with("09-")).unwrap();
    let p = draw(name, scene, long, 0);
    let old = faults(&draw(name, scene, &EN, 0), false);
    let new: Vec<_> = faults(&p, false).difference(&old).cloned().collect();
    assert!(new.iter().any(|f| f.contains("Bildschirmeinst")), "{new:?}");
    let known = BTreeSet::from(["Einstellungen", "Ein"]);
    assert!(is_short("Die Einstellu", &known) && !is_short("Die Einstellungen", &known) && !is_short("Ein", &known));
}

/// Each letter has a picture in each face that may show it.
#[test]
fn every_letter_can_be_drawn() {
    let faces = [&font::UI, &font::UI_BOLD, &font::SMALL, &font::SMALL_BOLD, &font::HEAD, &font::LARGE];
    for (code, words) in languages() {
        for t in hand_words::texts(words) {
            for c in t.chars().filter(|c| !c.is_control()) {
                assert!(faces.iter().all(|f| f.has(c)), "{code}: {c:?} in {t:?}");
            }
        }
        // The shell of the device speaks in a terminal.
        let inside = [words.inside_name, words.inside_detail, words.inside_open];
        for c in inside.iter().flat_map(|t| t.chars()).chain(words.inside_status.iter().flat_map(|t| t.chars())) {
            assert!(c.is_control() || font::TERM6.has(c), "{code}: {c:?} in a terminal");
        }
    }
}

#[test]
fn pictures() {
    let Ok(to) = std::env::var("HAND_PICTURES") else { return };
    for (code, words) in languages() {
        let dir = std::path::Path::new(&to).join(code);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, scene) in SCENES.into_iter().chain(MORE) {
            let size = std::env::var("HAND_SIZE").map_or(0, |s| s.parse().unwrap());
            let p = draw(name, scene, words, size);
            let file = std::fs::File::create(dir.join(format!("{name}.png"))).unwrap();
            let mut e = png::Encoder::new(file, 240, 320);
            e.set_color(png::ColorType::Grayscale);
            e.set_depth(png::BitDepth::Eight);
            let px: Vec<u8> = (0..240 * 320).map(|i| if p.px[i] { 0 } else { 255 }).collect();
            e.write_header().unwrap().write_image_data(&px).unwrap();
        }
    }
}

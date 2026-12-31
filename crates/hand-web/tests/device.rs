//! The device of the page without a page: what it keeps, what it shows, and
//! that nothing of an earlier visit is in the way.

use hand_apps::Id;
use hand_apps::services::{Device as _, Feature, Pref, Settings as _};
use hand_sim::script;
use hand_ui::{Key, Point, Switch};
use hand_web::device::{Device, Saved, Wish};

/// Monday, 15 June 2026, 9:41 in London.
const UNIX: i64 = 1_781_512_860;

struct Visit {
    d: Device,
    ms: u64,
    said: String,
    pieces: Vec<(usize, u32, Vec<u8>)>,
}

impl Visit {
    fn new(old: &[(usize, u32, Vec<u8>)]) -> Self {
        let mut saved = Saved::default();
        for (part, piece, bytes) in old {
            assert!(saved.put(*part, *piece, bytes), "{part} {piece}");
        }
        let d = Device::start(saved, 0, UNIX, "Europe/Oslo").unwrap();
        let mut v = Self { d, ms: 0, said: String::new(), pieces: old.to_vec() };
        v.go(1500);
        v
    }

    fn go(&mut self, ms: u64) {
        for _ in 0..ms.div_ceil(16) {
            self.ms += 16;
            self.d.run(self.ms);
            self.said = self.d.take_said().unwrap_or(std::mem::take(&mut self.said));
        }
        // As the store of the page: the newest piece counts.
        self.pieces.extend(self.d.take_changes());
    }

    fn cap(&mut self, k: Switch) {
        self.d.key(self.ms, k, true);
        self.go(30);
        self.d.key(self.ms, k, false);
        self.go(30);
    }

    fn words(&mut self, text: &str) {
        for c in text.bytes() {
            self.cap(if c == b' ' { Switch::Space } else { Switch::Letter(c) });
        }
    }

    fn script(&mut self, text: &str) {
        script::run(self.d.sim(), text, 1).unwrap();
        self.go(1000);
    }
}

#[test]
fn a_second_visit_finds_what_the_first_one_left() {
    let mut v = Visit::new(&[]);
    assert_eq!(v.d.screen(), "Launcher");
    let zone = v.d.sim().stage.sys.pref(Pref::Zone);
    assert_eq!(Some(zone), hand_apps::zones::by_name("Europe/Oslo"));
    v.script("open notes");
    v.cap(Switch::Sym);
    v.cap(Switch::Letter(b'n'));
    v.words("kept here");
    assert!(v.d.put_file("/Books/own.txt", b"mine"));
    v.go(6000);

    let mut w = Visit::new(&v.pieces);
    assert_eq!(w.d.screen(), "Launcher");
    assert_eq!(w.d.sim().stage.sys.pref(Pref::Zone), zone);
    w.script("open notes");
    assert!(w.said.contains("ept here"), "{}", w.said);
    assert_eq!(w.d.file("/Books/own.txt").as_deref(), Some(&b"mine"[..]));
    assert!(w.d.files().iter().any(|f| f.0 == "/Books/The Fog Bell.md"));
}

/// The page is closed right after the first screen, and after a last word.
#[test]
fn a_visit_that_ends_at_once_is_kept_too() {
    let mut v = Visit::new(&[]);
    v.script("open notes");
    v.cap(Switch::Sym);
    v.cap(Switch::Letter(b'n'));
    v.words("last words");
    v.d.hurry();
    v.pieces.extend(v.d.take_changes());
    let mut w = Visit::new(&v.pieces);
    assert_eq!(w.d.screen(), "Launcher");
    w.script("open notes");
    assert!(w.said.contains("ast words"), "{}", w.said);
}

#[test]
fn what_a_browser_cannot_do_is_not_offered() {
    let mut v = Visit::new(&[]);
    for (page, words) in [("home", &["Messages", "Nodes", "Channel", "Recorder", "Phone"][..]), ("settings", &["LoRa"])]
    {
        v.script(if page == "home" { "key home" } else { "open settings" });
        assert!(v.said.contains(if page == "home" { "Calendar" } else { "Display" }), "{}", v.said);
        for w in words {
            assert!(!v.said.contains(w), "{page} offers {w}: {}", v.said);
        }
    }
    // Nor by a file on the card: a `.conf` is only a text here.
    for id in [Id::Vpn, Id::VpnEdit, Id::VpnOpened] {
        assert!(!v.d.sim().stage.sys.built(Feature::App(id)), "{id:?}");
    }
}

#[test]
fn the_shell_reaches_the_card() {
    let mut v = Visit::new(&[]);
    v.script("open hosts");
    v.cap(Switch::Enter);
    v.go(1000);
    v.words("ls books");
    v.cap(Switch::Enter);
    v.go(1000);
    assert!(v.said.contains("The Fog Bell.md"), "{}", v.said);
    v.words("exit");
    v.cap(Switch::Enter);
    v.go(1000);
}

#[test]
fn a_map_that_comes_later_is_found() {
    let map = include_bytes!("../card/Maps/Liechtenstein.hmap");
    let mut v = Visit::new(&[]);
    assert!(v.d.put_file("/Maps/Liechtenstein.hmap", map));
    v.script("open maps");
    v.script("tap 51 304");
    v.words("vaduz");
    v.go(1500);
    v.cap(Switch::Enter);
    v.go(1500);
    assert_eq!(v.d.screen(), "Maps");
    assert!(v.said.contains("© OpenStreetMap contributors"), "{}", v.said);
}

#[test]
fn fingers_and_a_swipe() {
    let mut v = Visit::new(&[]);
    v.script("open calendar");
    let today = v.said.clone();
    for i in 0..10 {
        v.d.fingers(v.ms, vec![Point::new(200 - 15 * i, 180)]);
        v.go(16);
    }
    v.d.fingers(v.ms, Vec::new());
    v.go(1500);
    assert!(today.starts_with("Mon 15 Jun") && v.said.starts_with("Tue 16 Jun"), "{today} / {}", v.said);
    v.d.press(v.ms, Key::Home);
    v.go(1000);
    assert_eq!(v.d.screen(), "Launcher");
}

/// A panel at rest shows what the interface has drawn, dot for dot, and has
/// gone through many pictures by then.
#[test]
fn the_glass_ends_at_the_picture() {
    let mut v = Visit::new(&[]);
    for page in ["contacts", "maps", "settings", "calendar"] {
        script::run(v.d.sim(), &format!("open {page}"), 1).unwrap();
        v.go(200);
    }
    v.go(4000);
    assert!(v.d.is_calm());
    let mut seen = vec![0; 240 * 320 * 4];
    v.d.paint(&mut seen);
    let drawn = v.d.drawn();
    let white: Vec<bool> = hand_sim::pixels(&drawn).collect();
    assert!(seen.chunks(4).zip(white).all(|(p, w)| (p[0] > 132) == w));
}

#[test]
fn a_long_pause_costs_nothing() {
    let mut v = Visit::new(&[]);
    v.d.slept(3 * 3600);
    v.go(1000);
    v.d.run(v.ms + 3_600_000);
}

#[test]
fn restart_and_off_are_for_the_page_to_do() {
    use hand_apps::services::{Action, Device as _};
    for (a, wish) in [(Action::Restart, Wish::Restart), (Action::SwitchOff, Wish::Off)] {
        let mut v = Visit::new(&[]);
        v.d.sim().stage.sys.act(a);
        v.d.run(v.ms + 16);
        assert_eq!(v.d.take_wish(), Some(wish));
    }
}

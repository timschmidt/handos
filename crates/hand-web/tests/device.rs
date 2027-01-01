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
        Self::at(old, UNIX)
    }

    fn at(old: &[(usize, u32, Vec<u8>)], unix: i64) -> Self {
        let mut saved = Saved::default();
        for (part, piece, bytes) in old {
            assert!(saved.put(*part, *piece, bytes), "{part} {piece}");
        }
        let d = Device::start(saved, 0, unix, "Europe/Oslo").unwrap();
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
    for (page, words) in
        [("home", &["Messages", "Nodes", "Channel", "Recorder", "Phone"][..]), ("settings", &["LoRa", "VPN"])]
    {
        v.script(if page == "home" { "key home" } else { "open settings" });
        assert!(v.said.contains(if page == "home" { "Calendar" } else { "Display" }), "{}", v.said);
        for w in words {
            assert!(!v.said.contains(w), "{page} offers {w}: {}", v.said);
        }
    }
    for p in [Pref::OnlineMap, Pref::LookForUpdates] {
        assert!(!v.d.sim().stage.sys.built(Feature::Pref(p)), "{p:?}");
    }
    // Nor by a file on the card: a `.conf` is only a text here.
    for id in [Id::Vpn, Id::VpnEdit, Id::VpnFiles, Id::VpnOpened] {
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

/// Switched off, no old picture shines through, not even while much moves, and
/// what one sees is always a picture that the interface has drawn.
#[test]
fn ghosts_are_for_those_who_want_them() {
    let colours = |v: &Visit| {
        let mut seen = vec![0; 240 * 320 * 4];
        v.d.paint(&mut seen);
        seen.as_chunks::<4>().0.iter().copied().collect::<std::collections::BTreeSet<_>>()
    };
    let mut v = Visit::new(&[]);
    let (mut most, mut clean) = (0, true);
    for on in [true, false] {
        v.d.set_ghosts(on);
        assert!(v.d.run(v.ms + 1) || on, "the page has to paint anew");
        for page in ["tasks", "contacts", "maps", "settings", "calendar"] {
            script::run(v.d.sim(), &format!("open {page}"), 1).unwrap();
            // A script is ahead of the page, which shows its picture only then.
            for _ in 0..40 {
                v.go(48);
                let n = colours(&v).len();
                if on { most = most.max(n) } else { clean &= n == 2 }
            }
        }
    }
    assert!(most > 2 && clean, "{most} {clean}");
    v.go(4000);
    let (mut seen, drawn) = (vec![0; 240 * 320 * 4], v.d.drawn());
    v.d.paint(&mut seen);
    assert!(seen.chunks(4).zip(hand_sim::pixels(&drawn)).all(|(p, w)| (p[0] > 132) == w));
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

/// Thursday, 31 December 2026, 10:40 in Oslo, half an hour before a reminder.
const LAST_DAY: i64 = 1_798_710_000;

/// The reminders of the made-up owner fell due while the page was closed. Days
/// before and after those of the simulator's story behaved differently once.
#[test]
fn whoever_comes_hours_later_is_in_home_at_once() {
    for first in [UNIX, LAST_DAY - 8 * 86_400, LAST_DAY, LAST_DAY + 8 * 3600, LAST_DAY + 200 * 86_400] {
        let mut v = Visit::at(&[], first);
        v.go(4000);
        assert_eq!(v.d.screen(), "Launcher", "{first}: a first visit");
        v.d.hurry();
        v.go(100);
        for minutes in (0..26 * 60).step_by(97).chain([3 * 1440, 40 * 1440]) {
            let w = Visit::at(&v.pieces, first + minutes * 60);
            assert_eq!(w.d.screen(), "Launcher", "{first}, {minutes} minutes later");
        }
    }
}

/// While the page is open they do come, in any year.
#[test]
fn a_reminder_rings_and_leads_back() {
    // In summer an hour earlier by the sun.
    for first in [UNIX, LAST_DAY, LAST_DAY + 200 * 86_400 - 3600] {
        let mut v = Visit::at(&[], first);
        let mut minutes = 0;
        while v.d.screen() != "Alarm" {
            v.d.slept(60);
            v.go(200);
            minutes += 1;
            assert!(minutes < 24 * 60, "{first}: nothing rings on a whole day");
        }
        v.go(1200);
        v.cap(Switch::Letter(b's'));
        v.go(500);
        assert!(["Launcher", "Lock"].contains(&&*v.d.screen()), "{first}: {}", v.d.screen());
    }
}

/// Without Rune's apps Home has no more rows than fit, so this is a list; Home
/// itself is tried in page.mjs.
#[test]
fn the_wheel_moves_a_list_both_ways() {
    let mut v = Visit::new(&[]);
    v.script("open settings");
    let at = Point::new(120, 200);
    let shown = |v: &mut Visit| {
        v.go(1500);
        v.d.drawn()
    };
    let notch = |v: &mut Visit, down: f64| {
        v.d.wheel(v.ms, at, 0., down);
        v.go(32);
    };
    // The frame of the keys goes with the first one.
    notch(&mut v, 66.);
    notch(&mut v, -66.);
    let first = shown(&mut v);
    notch(&mut v, 66.);
    let second = shown(&mut v);
    assert!(first != second, "one notch moves it");
    (0..12).for_each(|_| notch(&mut v, 66.));
    let end = shown(&mut v);
    assert!(end != second);
    notch(&mut v, 66.);
    assert!(end == shown(&mut v), "there it ends");
    // A pad gives many small steps.
    (0..400).for_each(|_| notch(&mut v, -4.));
    assert!(first == shown(&mut v));
    assert_eq!(v.d.screen(), "Settings");
}

/// Nothing is opened, moved or closed by it that was not meant.
#[test]
fn the_wheel_does_no_harm_anywhere() {
    let mut v = Visit::new(&[]);
    for page in ["settings", "contacts", "notes", "files", "maps", "calendar", "books", "games", "clock", "code"] {
        v.script(&format!("open {page}"));
        let at = v.d.screen();
        for (i, y) in [40, 160, 300, 5].into_iter().enumerate() {
            for _ in 0..5 {
                v.d.wheel(v.ms, Point::new(120, y), 0., if i % 2 == 0 { 66. } else { -40. });
                v.go(16);
            }
            v.go(600);
        }
        assert_eq!(v.d.screen(), at, "{page}");
    }
}

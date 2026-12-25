//! The templates and the sample apps, each used as an owner would. With
//! `HAND_RUNE_PICTURES=folder` the screens are kept there.

use hand_rune::Setup;
use hand_rune::pc::{Stage, run};
use hand_rune::sample::{Hand, NOW};
use hand_rune_abi::calls::{Permission, Permissions};
use hand_rune_abi::host::{Asked, Origin, usual};
use hand_rune_abi::msg::{Act, Purpose};
use hand_rune_abi::package::{self, FILE_MAX};
use hand_ui::Key;
use std::path::{Path, PathBuf};

fn here(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(path)
}

fn picture(s: &mut Stage<'_>, name: &str) {
    s.settle();
    s.work();
    if let Some(dir) = std::env::var_os("HAND_RUNE_PICTURES") {
        s.save_png(2, &PathBuf::from(dir).join(format!("{name}.png"))).unwrap();
    }
}

fn close(s: &mut Stage<'_>) {
    let now = s.now();
    s.session.close(now);
    assert!(s.until(|s| s.is_over()));
    assert_eq!(s.hand.problems, []);
}

/// Opens a sample app from its folder, and also as one file.
fn app(id: &str, hand: Hand, f: impl FnOnce(&mut Stage<'_>)) {
    let read = |n: &str| std::fs::read(here(&format!("apps/{id}/{n}"))).unwrap();
    let (txt, icon, source) = (read("app.txt"), read("icon.bin"), read("main.rn"));
    let p = package::read_folder(&txt, Some(&icon), &source).unwrap();
    assert_eq!(p.manifest.id.as_str(), id);
    let mut one = String::new();
    p.write(&mut one).unwrap();
    assert!(one.len() <= FILE_MAX);
    assert_eq!(package::read(one.as_bytes()).unwrap(), p);
    run(Setup::default(), hand, |s| {
        s.name = p.manifest.name.as_str().into();
        s.start_as(&usual(Purpose::Open), p.source, p.manifest.uses, Origin::Own).unwrap();
        assert!(s.until(|s| s.session.page().is_some()), "{:?}", s.hand.problems);
        // The file names just what the program uses.
        assert_eq!(s.hand.compiled.unwrap().uses, p.manifest.uses.0);
        f(s);
        close(s);
    });
}

fn template(name: &str, f: impl FnOnce(&mut Stage<'_>)) {
    let source = std::fs::read_to_string(here(&format!("templates/{name}.rn"))).unwrap();
    // Lines fit the editor of the device.
    assert!(source.lines().all(|l| l.chars().count() <= 40), "{name}");
    run(Setup::default(), Hand::trusting(), |s| {
        s.start(&source).unwrap();
        assert!(s.until(|s| s.session.page().is_some()), "{:?}", s.hand.problems);
        f(s);
        close(s);
    });
}

fn enter(s: &mut Stage<'_>, text: &str) {
    assert!(s.until(|s| matches!(s.session.question().map(|q| q.what), Some(Asked::Input { .. }))));
    s.settle();
    s.keys(text);
    s.key(Key::Enter);
    s.settle();
}

#[test]
fn list() {
    template("list", |s| {
        s.key(Key::Enter);
        s.settle();
        s.session.enter(Some("Bread"));
        s.settle();
        s.session.event(Act::Button(0));
        enter(s, "Tea");
        s.session.event(Act::Tick(0, 1));
        assert!(s.until(|s| s.text() == "= List\n[ ] Bread\n[x] Tea\n[Add]\n"), "{}", s.text());
        picture(s, "template-list");
        s.session.event(Act::RowMenu(0, 0, 0));
        assert!(s.until(|s| s.text() == "= List\n[x] Tea\n[Add]\n"), "{}", s.text());
    });
}

#[test]
fn form() {
    template("form", |s| {
        s.session.event(Act::Text(0, "5"));
        s.session.event(Act::Switch(1, true));
        assert!(s.until(|s| s.text().contains("16.1 km")), "{}", s.text());
        picture(s, "template-form");
    });
}

#[test]
fn canvas() {
    template("canvas", |s| {
        s.tap(60, 100);
        assert!(s.until(|s| s.text().contains("canvas 3 steps")));
        picture(s, "template-canvas");
    });
}

#[test]
fn timer() {
    template("timer", |s| {
        s.key(Key::Enter);
        assert!(s.until(|s| s.text().contains("[Stop]")));
        s.pass(90);
        assert!(s.until(|s| s.text().contains("2:30\nprogress 375")), "{}", s.text());
        picture(s, "template-timer");
        assert!(s.hand.log.contains(&"alarm 240 Time is up".to_owned()), "{:?}", s.hand.log);
        s.pass(200);
        assert!(s.until(|s| s.text().contains("[Start]")));
    });
}

#[test]
fn map() {
    template("map", |s| {
        s.key(Key::Enter);
        enter(s, "Gate");
        assert!(s.until(|s| s.text().contains("map 1 pins")), "{}", s.text());
        picture(s, "template-map");
    });
}

#[test]
fn tip() {
    app("tip", Hand::default(), |s| {
        assert!(s.text().contains("\n26.40\n"), "{}", s.text());
        // By hand: the first field, then the slider.
        s.key(Key::Down);
        s.settle();
        picture(s, "tip");
        s.session.event(Act::Text(0, "61.50"));
        s.session.event(Act::Slider(1, 15));
        s.session.event(Act::Text(2, "3"));
        // 61.50 * 1.15 / 3 = 23.575
        assert!(s.until(|s| s.text().contains("\n23.5") && s.text().contains("70.7")), "{}", s.text());
        s.session.event(Act::Switch(3, true));
        assert!(s.until(|s| s.text().contains("\n24.00\n") && s.text().contains("72.00 in all")), "{}", s.text());
        s.session.event(Act::Text(2, "0"));
        assert!(s.until(|s| s.text().contains("for each of 1")), "{}", s.text());
        picture(s, "tip-round");
    });
}

#[test]
fn habits() {
    app("habits", Hand::default(), |s| {
        picture(s, "habits-empty");
        for name in ["Walk", "Read a page", "Stretch"] {
            s.session.event(Act::Button(0));
            enter(s, name);
        }
        for day in 0..4 {
            s.session.event(Act::Tick(0, 0));
            if day != 1 {
                s.session.event(Act::Tick(0, 1));
            }
            s.settle();
            if day < 3 {
                s.pass(86_400);
            }
        }
        let want = "= Habits 2/3\n[x] Walk / 4 days in a row\n[x] Read a page / 2 days in a row\n[ ] Stretch / Not yet\n[Add]\n";
        assert!(s.until(|s| s.text() == want), "{}", s.text());
        picture(s, "habits");
        s.session.event(Act::Open(0, 1));
        assert!(s.until(|s| s.text().contains("= Read a page\n3 days\ncanvas")), "{}", s.text());
        picture(s, "habits-one");
        s.key(Key::Backspace);
        assert!(s.until(|s| s.text().contains("= Habits 2/3")));
        s.session.event(Act::RowMenu(0, 2, 1));
        assert!(s.until(|s| s.session.question().is_some()));
        picture(s, "habits-delete");
        s.session.agree(&mut s.hand, true);
        assert!(s.until(|s| s.text().contains("= Habits 2/2")));
    });
}

#[test]
fn weather() {
    let mut hand = Hand::default();
    hand.decided.insert((hand_rune_abi::calls::Permission::Gps as u8, String::new()), true);
    app("weather", hand, |s| {
        s.key(Key::Enter);
        assert!(s.until(|s| matches!(s.session.question().map(|q| q.what), Some(Asked::Permit { .. }))));
        picture(s, "weather-asks");
        s.session.agree(&mut s.hand, true);
        assert!(s.until(|s| s.text().contains("Rain, wind 13 km/h")), "{} {:?}", s.text(), s.toast);
        let text = s.text();
        assert!(text.contains("\n5 °C\n") && text.contains("Fri 25 Dec / Cloudy = -1 to 4 °C"), "{text}");
        // Not where exactly.
        assert!(s.hand.log.iter().any(|l| l.contains("latitude=38.9&longitude=-77.0&")), "{:?}", s.hand.log);
        picture(s, "weather");
        s.hand.web.clear();
        s.session.event(Act::Button(0));
        assert!(s.until(|s| s.toast.as_deref() == Some("The server answered with 404")), "{:?}", s.toast);
    });
}

/// An invented walk: north for ten steps of about 111 m, up and down again.
fn gpx() -> String {
    let mut s = String::from("<?xml version=\"1.0\"?><gpx><trk><trkseg>\n");
    for i in 0..=40 {
        let (lat, ele) = (38.9 + f64::from(i) * 0.001, 100.0 + 60.0 * (f64::from(i) * 0.157).sin());
        let (m, sec) = (i * 80 / 60, i * 80 % 60);
        s += &format!(
            "<trkpt lat=\"{lat:.6}\" lon=\"-77.030000\"><ele>{ele:.1}</ele><time>2026-12-24T09:{m:02}:{sec:02}Z</time></trkpt>\n"
        );
    }
    s + "</trkseg></trk></gpx>"
}

#[test]
fn track() {
    app("track", Hand::default(), |s| {
        s.key(Key::Enter);
        s.settle();
        // The invented picker gives a file without a track.
        assert_eq!(s.toast.as_deref(), Some("There is no track in this file"));
        s.hand.file = ("Ridge walk.gpx".into(), gpx());
        s.key(Key::Enter);
        assert!(s.until(|s| s.text().contains("= Ridge walk")), "{} {:?}", s.text(), s.toast);
        let text = s.text();
        // 0.04 degrees of latitude at 38.9 degrees north are 4440 m.
        assert!(text.contains("Length = 4.44 km") && text.contains("Time = 53:20"), "{text}");
        assert!(text.contains("Speed = 5.0 km/h") && text.contains("Highest = 160 m"), "{text}");
        picture(s, "track");
        s.session.event(Act::Tab(1));
        assert!(s.until(|s| s.text().contains("canvas")));
        picture(s, "track-profile");
        s.session.event(Act::Tab(2));
        assert!(s.until(|s| s.text().contains("map 1 pins 41 points")), "{}", s.text());
        picture(s, "track-map");
    });
}

#[test]
fn snake() {
    app("snake", Hand::default(), |s| {
        picture(s, "snake-start");
        s.key(Key::Enter);
        // Four steps to the right lies the first bite.
        assert!(s.until(|s| s.text().contains("= Snake 1")), "{}", s.text());
        s.key(Key::Char('s'));
        s.wait(500);
        picture(s, "snake");
        assert!(s.until(|s| s.text().contains("[Again]")), "{}", s.text());
        assert!(s.hand.log.iter().any(|l| l == "buzz [80, 60, 80]"), "{:?}", s.hand.log);
        picture(s, "snake-over");
        s.key(Key::Enter);
        assert!(s.until(|s| s.text().contains("= Snake 0") && s.text().contains("[Pause]")));
    });
}

/// The day of the invented device is what this file believes.
#[test]
fn the_day() {
    assert_eq!(NOW / 86_400, 20_811);
}

/// What the owner is asked about an app from someone else.
#[test]
fn questions_of_foreign_apps() {
    let long = format!("https://{}.example.org/", "tree-weather".repeat(4));
    for (name, call) in [
        ("foreign-gps", "gps::here().await".to_owned()),
        ("foreign-notes", "notes::all()".to_owned()),
        ("foreign-http", format!("http::get(\"{long}\").await")),
    ] {
        let source =
            format!("pub fn view(s) {{ ui::page(\"Trees\", []).button(\"Go\", go) }}\nasync fn go(s) {{ {call}; }}");
        for (origin, foreign) in [(Origin::Own, false), (Origin::Foreign, true)] {
            run(Setup::default(), Hand::default(), |s| {
                s.name = "Tree finder".into();
                let uses = Permissions(0).with(Permission::Gps).with(Permission::NotesRead);
                let uses = if name == "foreign-http" { uses.with(Permission::Http) } else { uses };
                s.start_as(&usual(Purpose::Open), &source, uses, origin).unwrap();
                assert!(s.until(|s| s.session.page().is_some()), "{:?}", s.hand.problems);
                s.session.event(Act::Button(0));
                assert!(s.until(|s| s.session.question().is_some()), "{name}");
                picture(s, if foreign { name } else { "own" });
                // The owner says no with the way back.
                s.key(Key::Backspace);
                assert!(s.until(|s| s.session.question().is_none()));
                close(s);
            });
        }
    }
}

//! The templates and the sample apps, each used as an owner would. With
//! `HAND_RUNE_PICTURES=folder` the screens are kept there.

use hand_rune::Setup;
use hand_rune::pc::{Stage, run};
use hand_rune::sample::{Hand, NOW};
use hand_rune_abi::calls::{Permission, Permissions};
use hand_rune_abi::host::{Asked, Origin, usual};
use hand_rune_abi::msg::{Act, Purpose};
use hand_rune_abi::package::{self, FILE_MAX};
use hand_rune_abi::page::{Part, Stroke};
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

/// Opens a sample app of the repository from its folder, and also as one file.
/// `hand-sim` uses the same ones as an owner would, with everything around.
fn app(id: &str, hand: Hand, f: impl FnOnce(&mut Stage<'_>)) {
    let read = |n: &str| std::fs::read(here(&format!("../../apps/{id}/{n}"))).unwrap();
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

/// What New project offers, by the names of the files: read from the page
/// itself, so that no other text is tested than the one the owner gets.
fn templates() -> Vec<(String, String)> {
    let page = std::fs::read_to_string(here("../hand-apps/src/screens/rune.rs")).unwrap();
    let list = &page[page.find("static TEMPLATES").unwrap()..];
    let list = &list[..list.find("];").unwrap()];
    let files = list.split("include_str!(\"").skip(1).map(|p| p.split_once('"').unwrap().0);
    files
        .map(|p| {
            let path = here("../hand-apps/src/screens").join(p);
            let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
            (name, std::fs::read_to_string(&path).unwrap())
        })
        .collect()
}

fn template(name: &str, f: impl FnOnce(&mut Stage<'_>)) {
    let (_, source) = templates().into_iter().find(|t| t.0 == name).unwrap();
    run(Setup::default(), Hand::trusting(), |s| {
        s.start(&source).unwrap();
        assert!(s.until(|s| s.session.page().is_some()), "{name}: {:?}", s.hand.problems);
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

/// None is forgotten here: each has a test of its own below.
#[test]
fn every_template_starts() {
    let all = templates();
    let names: Vec<_> = all.iter().map(|t| t.0.as_str()).collect();
    assert_eq!(names, ["habits", "tip", "dice", "tea", "places", "empty"]);
    for name in names {
        template(name, |_| {});
    }
}

#[test]
fn template_habits() {
    template("habits", |s| {
        assert!(s.text().contains("None yet. Press Add."), "{}", s.text());
        s.session.event(Act::Button(0));
        enter(s, "Walk");
        s.session.event(Act::Tick(0, 0));
        assert!(s.until(|s| s.text().contains("[x] Walk / 1 days")), "{}", s.text());
        picture(s, "template-habits");
        s.session.event(Act::RowMenu(0, 0, 0));
        assert!(s.until(|s| s.text().contains("None yet.")), "{}", s.text());
    });
}

#[test]
fn template_tip() {
    template("tip", |s| {
        assert!(s.text().contains("26.40"), "{}", s.text());
        s.session.event(Act::Slider(1, 20));
        s.session.event(Act::Text(2, "3"));
        // 48 * 1.2 / 3
        assert!(s.until(|s| s.text().contains("19.20")), "{}", s.text());
        picture(s, "template-tip");
    });
}

#[test]
fn template_dice() {
    template("dice", |s| {
        // Five dots and the frame, and then whatever comes.
        assert!(s.text().contains("canvas 6 steps"), "{}", s.text());
        s.tap(120, 130);
        assert!(s.until(|s| s.hand.log.iter().any(|l| l.starts_with("buzz"))), "{:?}", s.hand.log);
        picture(s, "template-dice");
    });
}

#[test]
fn template_tea() {
    template("tea", |s| {
        s.key(Key::Enter);
        assert!(s.until(|s| s.text().contains("[Stop]")), "{}", s.text());
        s.pass(90);
        assert!(s.until(|s| s.text().contains("2:30\nprogress 375")), "{}", s.text());
        picture(s, "template-tea");
        assert!(s.hand.log.contains(&"alarm 240 Tea is ready".to_owned()), "{:?}", s.hand.log);
        s.pass(200);
        assert!(s.until(|s| s.text().contains("[Start]")), "{}", s.text());
    });
}

#[test]
fn template_places() {
    template("places", |s| {
        s.key(Key::Enter);
        enter(s, "Gate");
        assert!(s.until(|s| s.text().contains("map 1 pins")), "{}", s.text());
        picture(s, "template-places");
    });
}

#[test]
fn template_empty() {
    template("empty", |s| {
        assert_eq!(s.text(), "= App\nHello\n");
        picture(s, "template-empty");
    });
}

#[test]
fn tip() {
    app("tip", Hand::default(), |s| {
        assert!(s.text().contains("Type the amount of the bill."), "{}", s.text());
        s.settle();
        s.keys("61.5");
        s.settle();
        // 61.50 and 10 % are 67.65.
        assert!(s.text().contains("\n33.83\nfor each of 2\n67.66 in all, with 6.16 tip"), "{}", s.text());
        picture(s, "tip");
        s.session.event(Act::Slider(1, 15));
        s.session.event(Act::Text(2, "3"));
        s.session.event(Act::Choice(2));
        // 61.50 * 1.15 / 3 = 23.575
        assert!(s.until(|s| s.text().contains("\n24.00\nfor each of 3\n72.00 in all")), "{}", s.text());
        s.session.event(Act::Text(2, "0"));
        assert!(s.until(|s| s.text().contains("Somebody has to pay")), "{}", s.text());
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
                // The page is about the new day at once.
                assert!(s.until_worked(3000, |s| s.text().contains("= Habits 0/3")), "{}", s.text());
            }
        }
        // The first day was a Thursday.
        let want = "= Habits 2/3\n[x] Walk / 4 of 7 this week, 4 days in a row\n\
                    [x] Read a page / 3 of 7 this week, 2 days in a row\n[ ] Stretch / 0 of 7 this week\n[Add]\n";
        assert!(s.until(|s| s.text() == want), "{}", s.text());
        picture(s, "habits");
        s.session.event(Act::Open(0, 1));
        assert!(s.until(|s| s.text().contains("= Read a page\ncanvas")), "{}", s.text());
        picture(s, "habits-one");
        s.key(Key::Backspace);
        assert!(s.until(|s| s.text().contains("= Habits 2/3")));
        s.session.event(Act::RowMenu(0, 2, 3));
        assert!(s.until(|s| s.session.question().is_some()));
        picture(s, "habits-delete");
        s.session.agree(&mut s.hand, true);
        assert!(s.until(|s| s.text().contains("= Habits 2/2")));
    });
}

#[test]
fn weather() {
    app("weather", Hand::default(), |s| {
        // It brings no server, and asks nobody without one.
        assert!(s.text().contains("No server yet"), "{}", s.text());
        s.session.event(Act::Button(0));
        assert!(s.until(|s| s.text().contains("= Set up")));
        s.session.event(Act::Text(0, "weather.example.org"));
        // Not where exactly.
        s.session.event(Act::Button(1));
        assert!(s.until(|s| matches!(s.session.question().map(|q| q.what), Some(Asked::Permit { .. }))));
        picture(s, "weather-asks");
        s.session.agree(&mut s.hand, true);
        assert!(s.until(|s| s.text().contains("North: 38.9\nEast: -77")), "{} {:?}", s.text(), s.toast);
        s.session.event(Act::Button(0));
        assert!(s.until(|s| s.text().contains("Press Update to ask the server.")), "{}", s.text());
        s.session.event(Act::Button(0));
        assert!(s.until(|s| s.session.question().is_some()));
        s.session.agree(&mut s.hand, true);
        assert!(s.until(|s| s.text().contains("Rain, wind 13 km/h")), "{} {:?}", s.text(), s.toast);
        let text = s.text();
        assert!(text.contains("\n5 °C\n") && text.contains("Fri 25 Dec / Cloudy = -1 to 4 °C"), "{text}");
        assert!(s.hand.log.iter().any(|l| l.contains("latitude=38.9&longitude=-77.0&")), "{:?}", s.hand.log);
        picture(s, "weather");
        s.hand.web.clear();
        s.session.event(Act::Button(0));
        assert!(s.until(|s| s.text().contains("No new weather. The server answered with 404.")), "{}", s.text());
    });
}

/// An invented walk: north for forty steps of about 111 m, up and down again.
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
        s.session.event(Act::Button(1));
        allow(s, Permission::Files);
        // The invented picker gives a file without a track.
        assert!(s.until(|s| s.toast.as_deref() == Some("There is no track in it")), "{:?}", s.toast);
        s.hand.file = ("Ridge walk.gpx".into(), gpx());
        s.session.event(Act::Button(1));
        // 0.04 degrees of latitude at 38.9 degrees north are 4440 m.
        assert!(s.until(|s| s.text().contains("Ridge walk / Thu 24 Dec, 53:20 = 4.44 km")), "{}", s.text());
        s.session.event(Act::Open(0, 0));
        assert!(s.until(|s| s.text().contains("= Ridge walk\n")));
        let text = s.text();
        assert!(text.contains("Speed = 5.0 km/h") && text.contains("Highest = 160 m"), "{text}");
        picture(s, "track");
        s.session.event(Act::Tab(1));
        assert!(s.until(|s| s.text().contains("map 1 pins 41 points")), "{}", s.text());
        picture(s, "track-map");
        s.session.event(Act::Back);
        assert!(s.until(|s| s.text().contains("= Track")));
        // It measures by itself, as far as it is allowed to.
        s.session.event(Act::Button(0));
        assert!(s.until(|s| matches!(s.session.question().map(|q| q.what), Some(Asked::Permit { .. }))));
        s.session.agree(&mut s.hand, true);
        assert!(s.until(|s| s.text().contains("= On the way\n0.00 km")), "{}", s.text());
        s.settle();
        s.session.event(Act::Button(0));
        assert!(s.until(|s| s.toast.as_deref() == Some("Too short to keep")), "{:?}", s.toast);
    });
}

/// The owner allows what the app asks for.
fn allow(s: &mut Stage<'_>, p: Permission) {
    let asked = |s: &Stage<'_>| {
        s.session.question().is_some_and(|q| matches!(q.what, Asked::Permit { permission, .. } if permission == p))
    };
    assert!(s.until(|s| asked(s)), "{} {:?} {:?}", s.text(), s.hand.problems, s.toast);
    s.session.agree(&mut s.hand, true);
}

#[test]
fn tables() {
    let sheet = "Name;Height;Where\r\n\"Ash; old\";4;\"by \"\"the\"\" gate\"\r\n\r\nBirch;\r\n\"Two\nlines\";1;;x\r\n";
    app("tables", Hand::default(), |s| {
        s.hand.file = ("trees.csv".into(), sheet.into());
        s.session.event(Act::Button(0));
        allow(s, Permission::Files);
        assert!(s.until(|s| s.text().contains("= trees.csv\n3 rows\n")), "{}", s.text());
        let text = s.text();
        assert!(text.contains("Ash; old / 4 = by \"the\" gate") && text.contains("\nBirch\n"), "{text}");
        picture(s, "tables");
        // Each cell with the name of its column; the last one has none.
        s.session.event(Act::Open(1, 2));
        assert!(s.until(|s| s.text().contains("= Two lines")), "{}", s.text());
        s.session.event(Act::Back);
        assert!(s.until(|s| s.text().contains("3 rows")));
        s.session.event(Act::Open(1, 0));
        assert!(s.until(|s| s.text().contains("by \"the\" gate / Where")), "{}", s.text());
        picture(s, "tables-row");
        s.session.event(Act::Button(0));
        allow(s, Permission::Messages);
        // The sheet shows it, for the owner to choose who gets it. This one
        // does not want to, and then the app says nothing.
        let text = format!("{:?}", "Name: Ash; old, Height: 4, Where: by \"the\" gate");
        assert!(s.until(|s| s.hand.log.iter().any(|l| l.contains(&text))), "{:?}", s.hand.log);
        s.settle();
        assert_eq!(s.toast, None);
        s.session.event(Act::Back);
        assert!(s.until(|s| s.text().contains("3 rows")));
        // What is no table changes nothing.
        s.hand.file = ("a.csv".into(), "only one line".into());
        s.session.event(Act::Button(1));
        assert!(
            s.until(|s| s.toast.as_deref() == Some("There is no table in it")),
            "{:?} {} {:?}",
            s.toast,
            s.text(),
            s.hand.problems
        );
        // A folder, and a file in it: as long as one can be.
        let long: String = (0..).map(|i| format!("{i},Tree {i},{}\n", i * 7)).take(1700).collect();
        assert!(long.len() <= 32 << 10, "{}", long.len());
        s.hand.file = ("long.CSV".into(), format!("No,Name,Height\n{long}"));
        s.session.event(Act::Button(2));
        assert!(s.until(|s| s.text().contains("= Folder\nlong.CSV")), "{}", s.text());
        s.session.event(Act::Open(0, 0));
        assert!(s.until(|s| s.text().contains("= long.CSV\nThe first 200 rows")), "{}", s.text());
        assert!(s.text().contains("1 / Tree 1 = 7"));
        // Nothing but short cells costs the most, and it still fits.
        s.hand.file = ("short.csv".into(), "a,b,c,d,e,f,g,h\n".repeat(2000));
        s.session.event(Act::Button(1));
        assert!(s.until(|s| s.text().contains("= short.csv\nThe first 200 rows")), "{}", s.text());
    });
}

#[test]
fn mines() {
    let words = |s: &Stage<'_>| -> String {
        let parts = s.session.page().map(|p| p.0.parts).unwrap_or_default();
        let texts = parts.flat_map(|p| match p {
            Part::Canvas { strokes, .. } => strokes.collect::<Vec<_>>(),
            _ => Vec::new(),
        });
        texts.filter_map(|s| if let Stroke::Text(_, t) = s { Some(format!("{t} ")) } else { None }).collect()
    };
    app("mines", Hand::default(), |s| {
        assert!(words(s).contains("Mines 8, flags 0"), "{}", words(s));
        // Enter digs, and around the first field there is no mine.
        s.key(Key::Enter);
        s.settle();
        assert!(s.text().contains("[Dig] [Flag]"), "{}", s.text());
        // E S D F choose, for a device without arrow keys.
        s.keys("ess ");
        s.settle();
        picture(s, "mines");
        // Every field in turn: a finger chooses, and then digs.
        for i in 0..49 {
            for _ in 0..2 {
                s.session.event(Act::Tap(0, 17 + i % 7 * 34, 43 + i / 7 * 34));
            }
            s.settle();
            if s.text().contains("[New game]") {
                break;
            }
        }
        assert!(words(s).contains("A mine. Won: 0 of 1 games"), "{}", words(s));
        assert!(s.hand.log.iter().any(|l| l == "buzz [80, 60, 80]"), "{:?}", s.hand.log);
        picture(s, "mines-over");
        s.key(Key::Enter);
        assert!(s.until(|s| words(s).contains("Mines 8, flags 0") && s.text().contains("[Dig]")));
    });
}

/// Backspace deletes in the field; `sym` with it says no.
#[test]
fn a_question_for_a_word_is_left_by_keys() {
    template("habits", |s| {
        s.session.event(Act::Button(0));
        assert!(s.until(|s| s.session.question().is_some()));
        s.settle();
        s.keys("Wa");
        s.key(Key::Backspace);
        assert!(s.session.question().is_some());
        s.key(Key::Leave);
        assert!(s.until(|s| s.session.question().is_none()));
        assert!(s.text().contains("None yet."), "{}", s.text());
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

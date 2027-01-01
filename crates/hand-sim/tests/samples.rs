//! The sample apps in `apps/`, used as their owner uses them: by keys, fingers
//! and letters in a script, with the real Rune and the services that keep
//! everything. Rune is built apart, with `cargo build --profile rune` in
//! `crates/hand-rune`; without it these tests say so and do nothing.
//!
//! With `HAND_SIM_PICTURES=folder` the pages are kept there as pictures.

use hand_apps::Id;
use hand_apps::services::{Device as _, Flag, Programs as _, Radio, Radios as _, RunState};
use hand_fs::FsKind;
use hand_fs::host::blank;
use hand_rune_abi::calls::Permissions;
use hand_rune_abi::host::Asked;
use hand_rune_abi::page::Part;
use hand_sim::card::{Card, put};
use hand_sim::machine::{Disk, Machine as _, Real, Sim, start};
use hand_sim::rune::{built, install};
use hand_sim::script;
use hand_system::rune::Arrival;
use hand_ui::Key;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Owner {
    s: Sim<Real>,
    disk: Disk,
    /// Name of the app, and what pictures begin with.
    app: &'static str,
    id: u32,
    pictures: Option<PathBuf>,
}

impl Owner {
    /// A device with one of the apps, which is open. `None` without Rune.
    fn new(app: &'static str) -> Option<Self> {
        Self::with(app, |_| ())
    }

    fn with(app: &'static str, more: impl FnOnce(&mut Sim<Real>)) -> Option<Self> {
        let disk = Disk::new();
        let mut s = boot(&disk)?;
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps").join(app);
        let id = install(&mut s.stage.sys, &folder, false).unwrap();
        more(&mut s);
        let pictures = std::env::var_os("HAND_SIM_PICTURES").map(PathBuf::from);
        let mut o = Self { s, disk, app, id, pictures };
        o.open();
        Some(o)
    }

    /// From the launcher, by the first letters of its name.
    fn open(&mut self) {
        self.play(&format!("key home; type {}; key enter", self.app));
        self.until("the app", |o| o.state() == RunState::Open && !o.text().is_empty());
        assert_eq!(self.s.stage.shell.screen(), Id::RuneApp);
    }

    fn state(&self) -> RunState {
        self.s.stage.sys.progress().1
    }

    /// The device is switched off and on; the app is opened again.
    fn restart(&mut self) {
        self.restart_after(0);
    }

    /// The same so many minutes after the usual time: each start begins there.
    fn restart_after(&mut self, minutes: u32) {
        self.s.wait(1500);
        self.s.switch_off().unwrap();
        self.s = boot(&self.disk).unwrap();
        self.s.forward(minutes);
        self.s.wait(100);
        self.open();
    }

    /// Commands of [`script`], with a moment after each for Rune.
    #[track_caller]
    fn play(&mut self, text: &str) {
        for line in text.split(';') {
            script::run(&mut self.s, line, 1).unwrap();
            self.s.wait(100);
        }
    }

    /// Answers a question for a text.
    #[track_caller]
    fn answers(&mut self, question: &str, text: &str) {
        self.sees(&format!("? {question}"));
        // What stands there goes first.
        self.s.wait(300);
        self.play(&format!("press sym a; type {text}; key enter"));
    }

    #[track_caller]
    fn until(&mut self, what: &str, done: impl Fn(&mut Self) -> bool) {
        for _ in 0..200 {
            if done(self) {
                return;
            }
            self.s.wait(50);
        }
        let text = self.text();
        let r = self.s.stage.sys.report().unwrap();
        panic!("no {what}: {:?}, {:?}, {:?}\n{text}", self.s.stage.sys.progress(), r.flaws(), r.failure);
    }

    /// Waits until the page or the question says this.
    #[track_caller]
    fn sees(&mut self, words: &str) {
        self.until(words, |o| o.text().contains(words));
    }

    /// The page as text, one line for each part or row, and what lies over it.
    fn text(&mut self) -> String {
        let mut out = String::new();
        self.s.stage.sys.stage(&mut |session, _, _, _| {
            let Some((page, _)) = session.page() else { return };
            out = format!("= {}\n", page.head.title);
            for p in page.parts {
                out += &match p {
                    Part::Text { text, .. } => format!("{text}\n"),
                    Part::Field { label, text } | Part::Number { label, text, .. } => format!("{label}: {text}\n"),
                    Part::Slider { label, value, .. } => format!("{label}: {value}\n"),
                    Part::List(l) if l.rows.is_empty() => format!("({})\n", l.empty),
                    Part::List(l) => l
                        .rows
                        .map(|r| {
                            let tick = r.ticked.map_or("", |on| if on { "[x] " } else { "[ ] " });
                            format!("{tick}{} / {} = {}\n", r.text, r.sub, r.value)
                        })
                        .collect(),
                    Part::Map(m) => format!("map {} pins {} points\n", m.pins().count(), m.track().count()),
                    Part::Canvas { strokes, .. } => format!(
                        "{}\n",
                        strokes
                            .filter_map(|s| match s {
                                hand_rune_abi::page::Stroke::Text(_, t) => Some(t),
                                _ => None,
                            })
                            .collect::<Vec<_>>()
                            .join(" ")
                    ),
                    _ => String::new(),
                };
            }
            out += &page.buttons.map(|b| format!("[{b}]")).collect::<String>();
            if let Some(q) = session.question() {
                out += &match &q.what {
                    Asked::Confirm { text, verb } => format!("\n? {text} [{verb}]"),
                    Asked::Input { label, text } => format!("\n? {label}: {text}"),
                    Asked::Permit { permission, what } => format!("\n? {} {what}", permission.name()),
                };
            }
        });
        out
    }

    /// Answers the question for a permission with keys. "Not now" has the
    /// focus, and Allow is right of it.
    #[track_caller]
    fn allow(&mut self, what: &str, yes: bool) {
        self.sees(&format!("? {what}"));
        self.s.wait(300);
        if yes {
            // After a touch the first key only shows the focus.
            self.s.stage.keys(&[hand_ui::Key::Right, hand_ui::Key::Right]);
        }
        self.s.stage.keys(&[hand_ui::Key::Enter]);
        self.until("answer", |o| !o.text().contains(&format!("? {what}")));
    }

    /// Puts in a card with only these files.
    fn card(&mut self, files: &[(&str, &str)]) {
        let mut card = Card::Memory(blank(FsKind::Fat32, 1, 64 << 11));
        for (path, text) in files {
            put(&mut card, path, text.as_bytes()).unwrap();
        }
        self.s.helpers.insert(&mut self.s.stage.sys, Some(card)).unwrap();
        self.s.wait(300);
    }

    /// Waits for the sheet of HandOS's own, and until it listens.
    #[track_caller]
    fn sheet(&mut self) {
        self.until("the sheet", |o| o.s.stage.shell.sheet() == Some(Id::AppAsks));
        self.s.wait(600);
    }

    fn picture(&mut self, name: &str) {
        let Some(dir) = &self.pictures else { return };
        self.s.wait(400);
        std::fs::create_dir_all(dir).unwrap();
        for (night, end) in [(true, "-night"), (false, "")] {
            self.s.stage.sys.set_flag(Flag::Night, night);
            self.s.wait(200);
            let path = dir.join(format!("{}-{name}{end}.png", self.app));
            hand_sim::save_png(self.s.stage.frame(), 1, &path).unwrap();
        }
    }
}

fn boot(disk: &Disk) -> Option<Sim<Real>> {
    let Some(engine) = built() else {
        eprintln!("skipped: target/rune/hand-rune is not built");
        return None;
    };
    let mut s = Sim::new(start(disk.clone(), Vec::new()).unwrap());
    s.use_rune(&engine).unwrap();
    s.started();
    Some(s)
}

fn tip() {
    let Some(mut o) = Owner::new("tip") else { return };
    o.sees("Type the amount of the bill.");
    o.picture("empty");
    // 48.60 and 10 % are 53.46; keys only.
    o.play("type 48.6");
    o.sees("26.73\nfor each of 2\n53.46 in all, with 4.86 tip");
    // Another tip with the slider, a tenth of it for a key.
    o.play("key down; key right");
    o.sees("Tip, %: 13");
    o.play("key left; key down; press backspace");
    o.sees("Somebody has to pay");
    o.play("type 7");
    // 53.46 / 7 is 7.637…: the one who pays is not left with the rest.
    o.sees("7.64\nfor each of 7\n53.48 in all, with 4.88 tip");
    o.picture("cents");
    // By finger: the pop-up, and its last line.
    o.play("tap 200 303; wait 300; tap 180 277");
    o.sees("8.00\nfor each of 7\n56.00 in all, with 7.40 tip");
    o.picture("round");

    // Everything is there after a restart.
    o.restart();
    o.sees("Bill: 48.6");
    o.sees("8.00\nfor each of 7");

    // Nonsense: the field takes no letters, and keeps what is a number.
    o.play("key down; key up; press backspace; press backspace; press backspace; press backspace; type abc");
    o.sees("Type the amount of the bill.");
    o.play("type -5");
    o.sees("A bill cannot be under 0.");
    o.play("press backspace; press backspace; type 99999999999999999999");
    o.sees("This bill is too large.");
    o.picture("large");
    o.play("tap 40 303");
    o.sees("Type the amount of the bill.");
    o.play("type 1; tap 160 120; press backspace; type 5000");
    o.sees("These are too many people.");
    assert_eq!(o.state(), RunState::Open);
}

fn add(o: &mut Owner, name: &str) {
    o.play("press sym d");
    o.answers("Name of the habit", name);
    o.until("end of the question", |o| !o.text().contains('?'));
}

fn habits() {
    let Some(mut o) = Owner::new("habits") else { return };
    o.sees("(No habits yet. Press Add.)");
    o.picture("empty");
    // Without a name, with too long a one, and then well. Enter is Add while
    // there is nothing else to press.
    o.play("key enter; wait 300; key enter");
    o.sees("? It needs a name");
    o.play("type a walk to the station and back again");
    o.play("key enter");
    o.sees("? At most 30 letters: a walk to the station");
    o.picture("long");
    o.answers("At most", "Walk to the station and back");
    o.sees("= Habits 0/1\n[ ] Walk to the station and back / 0 of 7 this week");
    add(&mut o, "Tea");
    o.play("press sym d");
    o.answers("Name", "Tea");
    o.sees("? You have this one: Tea");
    o.play("wait 300; tap 118 148");
    o.sees("= Habits 0/2");

    // Space ticks the row in focus, a finger its box.
    o.play("press space");
    o.sees("= Habits 1/2\n[x] Walk to the station and back / 1 of 7 this week");
    o.play("tap 15 75");
    o.sees("= Habits 2/2");
    // The day before, which was forgotten.
    o.play("tap 200 303; wait 300; tap 180 277");
    o.sees("= Habits 0/2");
    o.play("tap 15 43");
    o.sees("[x] Walk to the station and back / 2 of 7 this week, 2 days in a row");
    // How often: not nine times a week.
    o.play("key down; key up; press sym h");
    o.answers("Days a week, 1 to 7", "9");
    o.answers("A number from 1 to 7", "3");
    o.sees("2 of 3 this week, 2 days in a row");
    o.picture("list");

    o.restart();
    o.sees("2 of 3 this week, 2 days in a row");
    // The next day: the page is still about yesterday, which is the first day
    // here, and today is open.
    o.restart_after(1440);
    o.sees("= Habits 2/2");
    o.play("tap 200 303; wait 300; tap 180 253");
    o.sees("= Habits 0/2\n[ ] Walk to the station and back / 2 of 3 this week, 2 days in a row");
    // Its weeks, and back.
    o.play("tap 120 43");
    o.sees("= Walk to the station and back\n2 of 3 this week, 2 days in a row");
    o.sees("7 weeks ago");
    o.picture("weeks");
    o.play("key back");
    o.sees("= Habits 0/2");

    // The order, and away with one; Cancel has the focus.
    o.play("key down; press sym m");
    o.sees("= Habits 0/2\n[ ] Tea");
    o.play("key up; press sym l");
    o.sees("? Delete");
    o.picture("delete");
    o.play("key enter");
    o.sees("= Habits 0/2");
    o.play("press sym l");
    o.sees("? Delete");
    o.play("wait 300; key right; key enter");
    o.sees("= Habits 0/1");

    // As many as there may be, and one more.
    for i in 1..30 {
        add(&mut o, &format!("Number {i}"));
    }
    o.sees("= Habits 0/30");
    o.play("press sym d; wait 500");
    assert!(!o.text().contains('?'));
    o.picture("many");
    o.restart();
    o.sees("Number 29");
}

/// A server for the weather, with a certificate of our own for the name
/// `web.localhost`, and the certificate that stands behind it. What it was
/// asked goes to `log`; the first part of the path says how it answers.
fn weather_server(log: Arc<Mutex<Vec<String>>>) -> (u16, Vec<u8>) {
    use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
    let mut ca = CertificateParams::new([]).unwrap();
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let root = CertifiedIssuer::self_signed(ca, KeyPair::generate().unwrap()).unwrap();
    let key = KeyPair::generate().unwrap();
    let leaf = CertificateParams::new(["web.localhost".to_owned()]).unwrap().signed_by(&key, &root).unwrap();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(provider()));
    let config = config.with_safe_default_protocol_versions().unwrap().with_no_client_auth();
    let config = Arc::new(config.with_single_cert(vec![leaf.der().clone()], key).unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            let (config, log) = (config.clone(), log.clone());
            std::thread::spawn(move || {
                let tls = rustls::ServerConnection::new(config).unwrap();
                forecast(rustls::StreamOwned::new(tls, s), &log)
            });
        }
    });
    (port, root.der().to_vec())
}

/// The provider has no key exchange against quantum computers, which is no
/// concern of the tests.
#[allow(deprecated)]
fn provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// Thursday 24 December 2026 and six days more, in the form of Open-Meteo.
const WEATHER: &str = r#"{"latitude":38.9,"longitude":-77.0,"timezone":"America/New_York",
"current":{"time":"2026-12-24T10:30","interval":900,"temperature_2m":5.2,"weather_code":61,"wind_speed_10m":13.4},
"daily":{"time":["2026-12-24","2026-12-25","2026-12-26","2026-12-27","2026-12-28","2026-12-29","2026-12-30"],
"weather_code":[61,3,95,0,45,73,2],"temperature_2m_max":[6.4,4,3.6,-0.4,1.2,0.8,5.5],
"temperature_2m_min":[1.1,-1.4,-3.0,-12.6,-4,-2.2,0]}}"#;

fn forecast(s: impl std::io::Read + Write, log: &Mutex<Vec<String>>) -> Option<()> {
    let mut s = BufReader::new(s);
    loop {
        let mut first = String::new();
        s.read_line(&mut first).ok().filter(|n| *n > 0)?;
        loop {
            let mut line = String::new();
            s.read_line(&mut line).ok()?;
            if line == "\r\n" {
                break;
            }
        }
        let path = first.split(' ').nth(1)?.to_owned();
        log.lock().unwrap().push(path.clone());
        let (status, text) = match path.split('/').nth(1)? {
            "v1" => (200, WEATHER.to_owned()),
            "busy" => (503, "Come back later".into()),
            "page" => (200, "<html>Welcome</html>".into()),
            "other" => (200, r#"{"current":{"temperature_2m":"warm"},"daily":[1]}"#.into()),
            // As when a station is silent.
            "null" => (200, WEATHER.replace("6.4,", "null,")),
            "short" => (200, WEATHER.replace(",0]", "]")),
            _ => (404, String::new()),
        };
        write!(s.get_mut(), "HTTP/1.1 {status} X\r\nContent-Length: {}\r\n\r\n{text}", text.len()).ok()?;
        s.get_mut().flush().ok()?;
    }
}

fn weather() {
    let log: Arc<Mutex<Vec<String>>> = Arc::default();
    let (port, root) = weather_server(log.clone());
    let Some(mut o) = Owner::with("weather", |s| s.stage.sys.set_radio(Radio::Gps, true)) else { return };
    // Without a server nobody is asked anything.
    o.sees("No server yet");
    o.picture("empty");
    o.play("key enter");
    o.sees("= Set up");
    o.play("type web.localhost:9; wait 200; tap 40 303");
    o.sees("Press Update to ask the server.");
    // Without a place neither. The owner does not tell it by GPS.
    o.play("tap 40 303");
    o.sees("Which place?");
    o.play("tap 110 303");
    o.sees("= Set up");
    o.play("tap 105 303");
    o.allow("gps", false);
    o.sees("This is not allowed for the app");
    o.picture("refused");
    o.play("tap 160 100; key back; type 38.94; tap 160 133; key back; type -77.03; tap 40 303");
    o.sees("[Update][Set up]");
    // No network, and the owner has said yes.
    o.play("tap 40 303");
    o.allow("http", true);
    o.sees("No new weather. There is no network.");
    o.picture("no-network");
    assert_eq!(log.lock().unwrap().len(), 0);

    // With a network, which begins with the next start here.
    o.restart();
    o.s.helpers.allow_net(&[&root]).unwrap();
    let asks = |o: &mut Owner, path: &str| {
        o.play("tap 110 303");
        o.sees("= Set up");
        o.play(&format!("press sym a; type web.localhost:{port}{path}; wait 200; tap 40 303"));
        o.sees("[Update]");
        o.play("tap 40 303");
    };
    asks(&mut o, "/busy");
    o.sees("No new weather. The server answered with 503.");
    asks(&mut o, "");
    o.sees("5 °C\nRain, wind 13 km/h\nFrom 10:4");
    o.sees("Today / Rain = 1 to 6 °C\nFri 25 Dec / Cloudy = -1 to 4 °C\nSat 26 Dec / Thunderstorm = -3 to 4 °C");
    o.sees("Sun 27 Dec / Clear = -13 to 0 °C\nMon 28 Dec / Fog = -4 to 1 °C\nTue 29 Dec / Snow");
    o.picture("weather");
    // The place only to a tenth of a degree, and the owner's key last.
    let seen = log.lock().unwrap().last().unwrap().clone();
    assert!(seen.starts_with("/v1/forecast?latitude=38.9&longitude=-77.0&current="), "{seen}");
    asks(&mut o, "/v1/forecast?apikey=abc");
    o.until("key", |_| log.lock().unwrap().last().unwrap().ends_with("&timezone=auto&apikey=abc"));

    // Servers that are something else. The old weather stays.
    for (path, why) in [
        ("/page", "No new weather. The answer is not JSON, at byte 0."),
        ("/other", "This server does not answer like Open-Meteo."),
        ("/null", "This server does not answer like Open-Meteo."),
        ("/short", "This server does not answer like Open-Meteo."),
        ("/gone", "No new weather. The server answered with 404."),
    ] {
        asks(&mut o, path);
        o.sees(why);
        o.sees("5 °C\nRain, wind 13 km/h");
    }
    o.picture("trouble");

    // Three days later without a network: what is over is gone, and the page
    // says how old the rest is.
    o.restart_after(4320);
    o.sees("From Thu 24 Dec, 10:4");
    o.sees("Today / Clear = -13 to 0 °C");
    assert!(!o.text().contains("Cloudy"));
    o.picture("old");
    o.restart_after(10_080);
    o.sees("(These days are over.)");
}

/// An invented walk: north for forty steps of about 111 m, up and down again,
/// with a rest of ten minutes in the middle.
fn gpx() -> String {
    let mut s = String::from("<?xml version=\\\"1.0\\\"?><gpx><trk><trkseg>");
    let mut time = 0;
    for i in 0..=40 {
        let (lat, up) = (38.9 + f64::from(i) * 0.001, 100.0 + 60.0 * (f64::from(i) * 0.157).sin());
        time += if i == 20 { 680 } else { 80 };
        let (h, m, sec) = (9 + time / 3600, time / 60 % 60, time % 60);
        s += &format!(
            "<trkpt lat=\\\"{lat:.6}\\\" lon=\\\"-77.03\\\"><ele>{up:.1}</ele><time>2026-12-24T{h:02}:{m:02}:{sec:02}Z</time></trkpt>"
        );
    }
    s + "</trkseg></trk></gpx>"
}

fn track() {
    let Some(mut o) = Owner::with("track", |s| s.stage.sys.set_radio(Radio::Gps, true)) else { return };
    o.sees("(No tracks yet. Press Start.)");
    o.picture("empty");
    // The owner says no: the page says why, and Stop ends it.
    o.play("key enter");
    o.allow("gps", false);
    o.sees("This is not allowed for the app");
    o.picture("refused");
    o.play("key enter");
    o.sees("(No tracks yet. Press Start.)");
    // Allowed after all, on the app's page.
    o.play("press sym i; wait 200; key enter; wait 200");
    o.picture("access");
    o.play("key back; wait 200; tap 40 303");
    o.sees("0.00 km\n0:00\n0.0 km/h");
    for _ in 0..3 {
        o.play("forward 1; wait 5000");
    }
    // 4.1 km/h for three minutes and a little; the clock jumps between a
    // position and its time, so the speed is not exact here.
    o.until("way", |o| o.text().contains("\n0.2"));
    let speed = o.text().lines().nth(3).unwrap().split(' ').next().unwrap().parse::<f64>().unwrap();
    assert!((3.0..7.0).contains(&speed), "{speed}");
    o.picture("measuring");
    // It goes on after a restart, too.
    o.restart();
    o.sees("= On the way\n0.2");
    o.play("tap 40 303");
    o.sees("Walk at 10:4");
    o.sees("= 0.2");
    o.play("tap 120 70; wait 300");
    o.sees(&format!("Speed /  = {speed:.1} km/h"));
    o.play("tap 180 38");
    o.sees("map 1 pins");
    o.picture("map");
    o.play("key back; key down; key up; press sym r");
    o.answers("Name", "Along Station Road and then up to the old mill");
    o.sees("= Track\nAlong Station Road and then up to the old mill");
    o.play("tap 180 38");
    o.sees("Tracks /  = 1");
    o.picture("totals");
    // One from a file of the card: what Maps and others save.
    o.card(&[("/ridge walk.gpx", &gpx().replace('\\', ""))]);
    o.play("tap 110 303");
    o.allow("files", true);
    o.sheet();
    o.picture("file");
    o.play("key enter");
    o.sees("Tracks /  = 2");
    o.play("tap 60 38; wait 200");
    o.sees("ridge walk");
    o.play("key down; key up; press sym d");
    o.sees("? Delete");
    o.play("wait 300; key right; key enter; wait 300; press sym d");
    o.sees("? Delete");
    o.picture("list");
    o.play("wait 300; key right; key enter");
    o.sees("(No tracks yet. Press Start.)");
}

/// As many tracks as it keeps, each from a long walk: a button of the test's
/// own puts them there.
fn track_is_full() {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/track/main.rn");
    let app = std::fs::read_to_string(app).unwrap();
    let source = app.replace("\"Open file\", open_file", "\"Fill\", fill")
        + "
fn fill(s) {
    while s.tracks.len() < MOST {
        let t = empty();
        t.start = clock::now() - 86400 * s.next;
        let points = [];
        for i in 0..300 {
            let lat = 38.9 + i as f64 * 0.0003;
            points.push(#{ lat, lon: -77.03, time: t.start + i * 60 });
        }
        t.far = 10000.0;
        keep(s, `A long name for the walk number ${s.next}`, t, points);
    }
}
";
    let Some(mut s) = boot(&Disk::new()) else { return };
    let app = Arrival { name: "Full", source: &source, category: 3, uses: Permissions(u32::MAX), ..Arrival::default() };
    let id = s.stage.sys.install(&app).unwrap();
    let mut o = Owner { s, disk: Disk::new(), app: "Full", id, pictures: None };
    o.open();
    o.play("tap 82 303");
    o.until("thirty", |o| o.text().contains("number 30"));
    o.sees("number 1 ");
    o.play("tap 40 303; wait 300; tap 180 38");
    o.sees("Tracks /  = 30\nLength of all /  = 300.00 km");
    assert_eq!(o.state(), RunState::Open);
}

/// The part of Track that reads files, as a script of its own.
fn track_reads_gpx() {
    let Some(mut s) = boot(&Disk::new()) else { return };
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/track/main.rn");
    let app = std::fs::read_to_string(app).unwrap().replace("pub fn view(", "fn view(");
    let source = format!(
        "{app}\npub fn main() {{\n    let t = empty();\n    for p in read_gpx(\"{}\") {{ add(t, p); }}\n    \
         println!(\"{{}} {{}} {{}} {{}}\", km(t.far), length(t.time), length(t.moving), kmh(speed(t)));\n    \
         println!(\"{{}} {{}} {{}} {{}}\", meters(t.up), meters(t.down), meters(t.low), meters(t.high));\n    \
         for bad in [\"\", \"Ash,4\", \"<trkpt lat=\\\"x\\\" lon=\\\"1\\\">\", \"<trkpt lat=\\\"1\"] {{\n        \
         println!(\"{{}}\", read_gpx(bad).len());\n    }}\n}}\n",
        gpx()
    );
    let id = s.stage.sys.create_program("Gpx", &source).unwrap();
    s.stage.open(Id::Code, id);
    s.stage.keys(&[hand_ui::Key::Command('R')]);
    for _ in 0..200 {
        s.wait(50);
        if s.stage.sys.progress().1 == RunState::Ended {
            break;
        }
    }
    let r = s.stage.sys.report().unwrap();
    let lines: Vec<String> = (0..r.lines()).map(|i| r.line(i).unwrap().text.to_string()).collect();
    // 0.04 degrees of latitude at 38.9 degrees north are 4440 m. The rest is
    // not moving: 39 times 80 seconds are.
    let far = "4.44 km 1:03:20 52:00 5.1 km/h";
    assert_eq!(lines[0], far, "{:?} {:?}", r.failure, r.flaws());
    let heights: Vec<f64> = lines[1].split(" m").filter_map(|n| n.trim().parse().ok()).collect();
    // From 100 to 160, to 40 and back. Steps under 5 m are not counted yet.
    for (n, (want, slack)) in heights.iter().zip([(120.0, 12.0), (120.0, 12.0), (40.0, 1.0), (160.0, 1.0)]) {
        assert!((n - want).abs() <= slack, "{lines:?}");
    }
    assert_eq!(lines[2..], ["0", "0", "0", "0"]);
}

fn tables() {
    let Some(mut o) = Owner::new("tables") else { return };
    o.sees("Open a CSV file from the card.");
    o.picture("empty");
    let huts = "Hut;Beds;Phone\nOrrin;12;555 0100\n\"Glass; old\";4\nRidge;8;555 0102\n";
    o.card(&[("/Lists/huts.csv", huts), ("/Lists/notes.txt", "one line")]);
    // By keys: into the folder, and the file.
    o.play("key enter");
    o.allow("files", true);
    o.sheet();
    o.play("key enter; wait 300; key enter");
    o.sees("= huts.csv\n3 rows\nOrrin / 12 = 555 0100\nGlass; old / 4 = ");
    o.picture("table");
    o.play("press sym f");
    o.answers("Find", "0102");
    o.sees("1 with \"0102\"\nRidge / 8");
    // The row goes out as a message, which the owner sends.
    o.play("key down; key up; key enter");
    o.sees("= Ridge\nRidge / Hut = \n8 / Beds");
    o.picture("row");
    o.play("tap 40 303");
    o.allow("messages", true);
    o.sheet();
    assert!(o.s.stage.says("Hut: Ridge, Beds: 8,"));
    o.picture("message");
    o.play("tap 118 250; wait 300");
    o.sees("= Ridge");
    o.play("key back");
    o.sees("1 with");
    // What was open is there after a restart, and the folder is not.
    o.restart();
    o.sees("= huts.csv\n1 with \"0102\"");
    o.card(&[("/Lists/huts.csv", huts), ("/Lists/notes.txt", "one line")]);
    o.play("tap 160 303");
    o.sheet();
    o.play("key enter; wait 300");
    o.picture("folder");
    o.play("tap 188 267");
    o.sees("= Folder\nhuts.csv");
    assert!(!o.text().contains("notes"));
    o.play("key enter");
    o.sees("= huts.csv\n3 rows");
    assert_eq!(o.state(), RunState::Open);
}

fn mines() {
    let Some(mut o) = Owner::new("mines") else { return };
    o.sees("Mines 8, flags 0");
    o.picture("new");
    // A flag protects a field from Enter.
    o.play("press space");
    o.sees("flags 1");
    o.play("key enter; wait 200");
    o.sees("flags 1");
    o.play("press space");
    o.sees("flags 0");
    // The first one opens more than itself. Both ways to walk lead to the edge
    // and no further.
    o.play("key enter");
    o.until("open fields", |o| o.text().lines().nth(1).unwrap().split(' ').count() > 4);
    let after = o.text();
    o.play("press e e e e e s s s s s; press space; wait 200");
    o.sees("flags");
    o.play("tap 20 45; tap 235 12");
    o.restart();
    let open = |t: &str| t.lines().nth(1).unwrap().split("flags ").nth(1).unwrap()[1..].to_owned();
    assert_eq!(open(&o.text()), open(&after));
    o.picture("game");

    // Where the mines lie, asked in the console as any owner can.
    // Back does not leave an app that listens to keys itself.
    o.play("key home");
    o.s.stage.sys.close_program();
    o.until("end", |o| o.state() == RunState::Ended);
    o.s.stage.open(Id::Console, o.id);
    let ask = "s.fields.iter().map(|f| if f.mine { 'x' } else { '.' }).collect::<String>()";
    o.s.stage.type_text(ask);
    o.s.stage.keys(&[hand_ui::Key::Enter]);
    o.until("answer", |o| !o.s.stage.sys.report().unwrap().talks().is_empty());
    let field = o.s.stage.sys.report().unwrap().talks()[0].answer.to_string();
    let field = field.trim_matches('"').to_owned();
    assert_eq!((field.len(), field.matches('x').count()), (49, 8), "{field}");

    // All others opened by finger: won.
    o.open();
    let place = |i: usize| (17 + 34 * (i % 7), 22 + 26 + 17 + 34 * (i / 7));
    let tap = |o: &mut Owner, i: usize| {
        let (x, y) = place(i);
        // The flag in the corner goes, if there is one, with the first field.
        o.play(&format!("tap {x} {y}; tap {x} {y}"));
    };
    if o.text().contains("flags 1") {
        o.play("tap 17 65; press space");
        o.sees("flags 0");
    }
    for i in (0..49).filter(|i| field.as_bytes()[*i] == b'.') {
        if o.text().contains("Won") {
            break;
        }
        tap(&mut o, i);
    }
    o.sees("Won: 1 of 1 games");
    o.picture("won");
    // A new one, and into a mine: sooner or later.
    o.play("key enter");
    o.sees("Mines 8, flags 0");
    for i in 0..49 {
        if o.text().contains("A mine.") {
            break;
        }
        tap(&mut o, i);
    }
    o.sees("A mine. Won: 1 of 2 games");
    o.picture("lost");
    o.restart();
    o.sees("A mine. Won: 1 of 2 games");
    o.play("tap 45 303");
    o.sees("Mines 8, flags 0");
}

/// Built for tests, a whole device goes over the stack several times, which is
/// more than threads of tests have.
mod on_a_large_stack {
    macro_rules! tests {
        ($($name:ident)*) => { $(#[test] fn $name() {
            let run = std::thread::Builder::new().stack_size(8 << 20).spawn(super::$name);
            run.unwrap().join().unwrap();
        })* };
    }
    tests!(tip habits weather tables track track_is_full track_reads_gpx mines);
}

/// The way of an owner without a computer: the app Rune has them under New, and
/// each copy is the owner's own.
#[test]
fn the_firmware_brings_them() {
    let disk = Disk::new();
    let mut s = Sim::new(start(disk.clone(), Vec::new()).unwrap());
    s.started();
    let engine = built();
    if let Some(engine) = &engine {
        s.use_rune(engine).unwrap();
    }
    s.stage.open(Id::Projects, 0);
    // From the empty list by key, and from the page New by finger.
    s.stage.keys(&[Key::Command('S')]);
    assert_eq!(s.stage.shell.screen(), Id::Samples);
    s.stage.keys(&[Key::Backspace, Key::Command('N')]);
    script::run(&mut s, "tap 110 303; wait 100", 1).unwrap();
    assert_eq!(s.stage.shell.screen(), Id::Samples);
    for i in 0..6 {
        if i > 0 {
            s.stage.keys(&[Key::Down]);
        }
        s.stage.keys(&[Key::Enter]);
        s.stage.settle();
        assert!(s.stage.says("is in Home now"), "{i}");
        assert_eq!(s.stage.sys.programs(), i + 1);
    }
    for (i, sample) in hand_samples::SAMPLES.iter().enumerate() {
        let p = s.stage.sys.program_by(s.stage.sys.program(5 - i).unwrap().id).unwrap();
        assert_eq!((&*p.name, p.foreign, p.in_launcher), (sample.says("name"), false, true));
        assert_eq!(p.icon.as_ref(), Some(sample.icon));
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps").join(sample.says("id"));
        let text = std::fs::read_to_string(folder.join("main.rn")).unwrap();
        s.stage.open(Id::Code, p.id);
        let mut is = String::new();
        s.stage.sys.workshop(&mut |w| w.ed.text().parts(0..w.ed.text().len()).iter().for_each(|p| is += p));
        assert!(is == text, "{}", p.name);
    }
    // One more by touch, with a name of its own. Then there is no room some day.
    s.stage.open(Id::Samples, 0);
    script::run(&mut s, "tap 120 50; wait 100; tap 30 303; wait 100", 1).unwrap();
    let names: Vec<_> = (0..s.stage.sys.programs()).map(|i| s.stage.sys.program(i).unwrap().name).collect();
    assert!(names.iter().any(|n| &**n == "Tip 2"), "{names:?}");
    while s.stage.sys.take_sample(5).is_some() {}
    s.stage.keys(&[Key::Enter]);
    s.stage.settle();
    assert!(s.stage.says("No room for one more, or"));
    if engine.is_none() {
        return;
    }
    // It is there after a restart, and runs.
    s.wait(1500);
    s.switch_off().unwrap();
    let mut s = boot(&disk).unwrap();
    script::run(&mut s, "key home; type mines; key enter; wait 3000", 1).unwrap();
    assert_eq!((s.stage.shell.screen(), s.stage.sys.progress().1), (Id::RuneApp, RunState::Open));
}

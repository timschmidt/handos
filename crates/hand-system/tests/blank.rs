//! A new device shows nothing that its owner did not put there.
//!
//! The sample data of the packet's pictures is read off the screens of a
//! system that has it. A device over empty stores then takes the same tour,
//! and none of those texts may appear.

mod device;

use device::{Parts, Unit, VERSION};
use hand_apps::fake::Fake;
use hand_apps::scenes::{SCENES, Stage};
use hand_apps::services::*;
use hand_apps::strings::EN;
use hand_apps::workshop::shipped;
use hand_apps::{Id, Notice};
use hand_rune_abi::calls::{Permission, Permissions};
use hand_system::rune::Arrival;
use hand_ui::font::{self, Font};
use hand_ui::{Key, Point, Surface};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::LazyLock;

/// Keeps what is drawn, to read the texts from it.
struct Paper(Vec<(i32, i32, u32, bool)>);

impl Surface for Paper {
    fn size(&self) -> (i32, i32) {
        (hand_ui::tokens::screen::WIDTH, hand_ui::tokens::screen::HEIGHT)
    }
    fn write(&mut self, x: i32, y: i32, mask: u32, black: u32) {
        self.0.push((x, y, mask, black & mask != 0));
    }
    fn read(&self, _: i32, _: i32) -> u32 {
        0
    }
}

struct Letter {
    char: char,
    /// Row and pixels of every write, from the capitals' top and the pen.
    rows: Vec<(i32, i32, u32)>,
    advance: i32,
}

struct Reader(Vec<(HashMap<u32, Vec<Letter>>, i32)>);

impl Reader {
    fn new() -> Self {
        let faces: [&Font; 16] = [
            &font::UI,
            &font::UI_BOLD,
            &font::SMALL,
            &font::SMALL_BOLD,
            &font::HEAD,
            &font::LARGE,
            font::LITERATA.of(false, false),
            font::LITERATA.of(true, false),
            font::LITERATA.of(false, true),
            font::LITERATA.of(true, true),
            &font::NUM26,
            &font::NUM56,
            &font::NUM84,
            &font::TERM5,
            &font::TERM6,
            &font::TERM8,
        ];
        Self(faces.map(|f| (Self::letters(f), f.advance(' '))).into())
    }

    fn letters(f: &Font) -> HashMap<u32, Vec<Letter>> {
        let mut out: HashMap<u32, Vec<Letter>> = HashMap::new();
        for char in ('!'..='\u{2fff}').filter(|c| f.has(*c)) {
            let g = f.glyph(char);
            let rows: Vec<_> = (0..g.h)
                .flat_map(|j| (0..g.w).step_by(32).map(move |i| (i, j)))
                .map(|(i, j)| (g.dx + i, g.dy + j, g.row(i, j)))
                .filter(|r| r.2 != 0)
                .collect();
            if let Some(first) = rows.first() {
                out.entry(first.2).or_default().push(Letter { char, rows, advance: g.advance });
            }
        }
        // The one with the most rows is meant: "i" begins like ".".
        out.values_mut().for_each(|l| l.sort_by_key(|l| std::cmp::Reverse(l.rows.len())));
        out
    }

    /// Every line of text. The faces look alike in part: where two of them
    /// find something, the longer one is right.
    fn read(&self, p: &Paper) -> BTreeSet<String> {
        let mut lines = Vec::new();
        for (letters, space) in &self.0 {
            let (mut line, mut from, mut pen, mut at) = (String::new(), 0, (0, 0), 0);
            while let Some(&(x, y, mask, black)) = p.0.get(at) {
                let fits = |l: &Letter| {
                    let zero = (x - l.rows[0].0, y - l.rows[0].1);
                    let part = p.0.get(at..at + l.rows.len())?;
                    let same = part.iter().zip(&l.rows).all(|(w, r)| *w == (zero.0 + r.0, zero.1 + r.1, r.2, black));
                    same.then_some(zero)
                };
                let spaces = |zero: (i32, i32)| {
                    let gap = zero.0 - pen.0;
                    (zero.1 == pen.1 && gap % space == 0).then_some(gap / space).filter(|n| (0..4).contains(n))
                };
                let all = || letters.get(&mask).into_iter().flatten().filter_map(|l| Some((l, fits(l)?)));
                // A comma is an apostrophe further down.
                let found = all().find(|f| spaces(f.1).is_some()).or_else(|| all().next());
                let spaces = found.and_then(|f| spaces(f.1));
                match spaces.filter(|_| !line.is_empty()) {
                    Some(n) => (0..n).for_each(|_| line.push(' ')),
                    None => {
                        lines.push((from..at, std::mem::take(&mut line)));
                        from = at;
                    }
                }
                let Some((l, zero)) = found else {
                    (at, from) = (at + 1, at + 1);
                    continue;
                };
                line.push(l.char);
                pen = (zero.0 + l.advance, zero.1);
                at += l.rows.len();
            }
            lines.push((from..at, line));
        }
        lines.sort_by_key(|l| std::cmp::Reverse(l.0.len()));
        let mut taken = vec![false; p.0.len()];
        lines.retain(|(at, line)| {
            let free = !line.is_empty() && !taken[at.clone()].contains(&true);
            if free {
                taken[at.clone()].fill(true);
            }
            free
        });
        lines.into_iter().map(|l| l.1).collect()
    }
}

/// The texts of the present picture.
fn look<S: System>(s: &mut Stage<S>, reader: &Reader) -> BTreeSet<String> {
    let mut paper = Paper(Vec::new());
    s.shell.draw(&mut s.sys, &mut paper, s.now);
    reader.read(&paper)
}

/// What was seen, and where first.
type Seen = BTreeMap<String, String>;

/// Every screen with every argument that means something, down to its end,
/// with its menu and its tabs. Nothing here writes anything.
fn tour<S: System>(s: &mut Stage<S>, reader: &Reader) -> Seen {
    let mut seen = Seen::new();
    let mut note = |s: &mut Stage<S>, place: String| {
        for t in look(s, reader) {
            seen.entry(t).or_insert_with(|| place.clone());
        }
    };
    for id in Id::ALL.iter().filter(|i| !is_book(**i)) {
        let mut shown = Vec::new();
        for arg in 0..24 {
            s.open(*id, arg);
            // Most screens take no argument, or show nothing for this one.
            let now = look(s, reader);
            if shown.contains(&now) {
                continue;
            }
            shown.push(now);
            note(s, format!("{id:?} {arg}"));
            for down in 1..4 {
                s.swipe(Point::new(120, 250), Point::new(120, 90));
                note(s, format!("{id:?} {arg}, {down} down"));
            }
            if shown.len() > 6 {
                continue;
            }
            s.open(*id, arg);
            s.keys(&[Key::Menu]);
            note(s, format!("{id:?} {arg}, menu"));
            s.open(*id, arg);
            for x in [30, 90, 150, 210] {
                s.tap(x, 303);
                note(s, format!("{id:?} {arg}, bar at {x}"));
                s.open(*id, arg);
            }
        }
    }
    for n in [Notice::Alarm, Notice::Crashed, Notice::UsbConnected] {
        s.home();
        s.shell.notify(&mut s.sys, n, s.now);
        s.settle();
        note(s, "a notice".into());
    }
    s.open(Id::Find, 0);
    for c in ["a", "e", "i"] {
        s.type_text(c);
        s.settle();
        note(s, format!("Find {c}"));
        s.open(Id::Find, 0);
    }
    seen
}

/// The language reference comes with the firmware.
fn is_book(i: Id) -> bool {
    matches!(i, Id::Reference | Id::RefModule | Id::RefPage)
}

/// Small l and capital I look the same in these faces.
fn plain(s: &str) -> String {
    s.replace('I', "l")
}

/// The words of a line, without those that were cut off.
fn words(s: &str) -> impl Iterator<Item = &str> {
    s.split_inclusive(|c: char| !c.is_alphabetic())
        .filter(|w| !w.ends_with('…'))
        .map(|w| w.trim_end_matches(|c: char| !c.is_alphabetic()))
        .filter(|w| w.chars().count() > 2)
}

/// What the firmware says by itself: its words, the programs to begin with,
/// and the apps that come with it.
fn own_words() -> BTreeSet<String> {
    let mut all = plain(&format!("{EN:?}").replace("\\n", " "));
    for f in std::fs::read_dir("../../design/rune").unwrap() {
        all.push_str(&plain(&std::fs::read_to_string(f.unwrap().path()).unwrap()));
    }
    for e in shipped().entries() {
        all.push_str(&plain(&format!(" {} {} {}", e.name, e.args, e.words)));
    }
    for app in hand_samples::SAMPLES {
        all.push_str(&plain(&format!(" {} ", app.says("name"))));
    }
    // Keys of the calculator, the model, and the channel that everybody has.
    all.push_str(" sin cos tan log deg T-Deck Pro Public");
    words(&all).map(Into::into).collect()
}

/// Lines that are nothing but a time are no samples where the owner chooses
/// one, or where they are something else: a place in a program.
fn has_times(place: &str) -> bool {
    ["PickTime", "Calendar", "Clock", "Code"].iter().any(|p| place.starts_with(p))
}

/// The list and the texts are part of every firmware.
const LICENCES: &str = "Licence";

/// What only the sample data can have: words, and lines with a time or a
/// measurement.
#[derive(Debug)]
struct Samples {
    /// Everything that the firmware says by itself.
    own: String,
    words: BTreeSet<String>,
    lines: BTreeSet<String>,
}

impl Samples {
    fn new(reader: &Reader) -> Self {
        let seen = tour(&mut Stage::new(), reader).into_iter().filter(|(_, place)| !place.starts_with(LICENCES));
        let mut all: BTreeSet<String> = seen.map(|s| s.0).collect();
        for (name, _) in SCENES.iter().filter(|s| !s.0.contains("reference") && !s.0.contains("licence")) {
            let mut s = Stage::new();
            s.play(name);
            all.extend(look(&mut s, reader));
        }
        let own_words = own_words();
        let lines: BTreeSet<_> = all.iter().map(|t| plain(t)).collect();
        let strange = lines.iter().flat_map(|l| words(l)).filter(|w| !own_words.contains(*w));
        let own = plain(&format!("{EN:?}"));
        Self {
            own,
            words: strange.map(Into::into).collect(),
            lines: lines.iter().filter(|l| measures(l)).cloned().collect(),
        }
    }

    /// What `seen` has of them, and where.
    fn found(&self, seen: &Seen) -> Vec<String> {
        let mut out = Vec::new();
        for (t, place) in seen {
            let line = plain(t);
            let is_time = !line.contains(char::is_alphabetic) && line.contains(':');
            // The places of the world are the same for everybody.
            if place.starts_with("Zone") || place.starts_with(LICENCES) {
                continue;
            }
            let own = is_time && has_times(place) || self.own.contains(line.trim_end_matches('…'));
            if !own && self.lines.contains(&line) || words(&line).any(|w| self.words.contains(w)) {
                out.push(format!("{place}: {t:?}"));
            }
        }
        out
    }
}

/// Whether a line has a time of day or a number with a unit.
fn measures(line: &str) -> bool {
    let c: Vec<char> = line.chars().collect();
    c.windows(3).any(|w| w[0].is_ascii_digit() && w[1] == ':' && w[2].is_ascii_digit())
        || c.windows(2).any(|w| w[0].is_ascii_digit() && matches!(w[1], '%' | '°'))
        || line.split(' ').zip(line.split(' ').skip(1)).any(|(n, unit)| {
            n.ends_with(|c: char| c.is_ascii_digit())
                && ["%", "V", "mA", "dBm", "kB", "MB", "GB", "km", "m", "°C", "lx"].contains(&unit)
        })
}

/// Values that no sample has, so that nothing is the same by chance.
const NOW: i64 = 1_921_234_567;

fn unit(clock: Option<i64>) -> Unit {
    let mut u = Unit::start(&Parts::new(), clock);
    u.wait(5000);
    u.stage.sys.rest.battery = Battery { percent: 37, millivolts: 3711, ..Battery::default() };
    u
}

static READER: LazyLock<Reader> = LazyLock::new(Reader::new);
static SAMPLES: LazyLock<Samples> = LazyLock::new(|| Samples::new(&READER));

fn nothing_invented(clock: Option<i64>) {
    let seen = tour(&mut unit(clock).stage, &READER);
    assert!(seen.keys().any(|t| t.contains(VERSION)), "the tour does not see the version");
    let hits = SAMPLES.found(&seen);
    assert!(hits.is_empty(), "{} of them\n{}", hits.len(), hits.join("\n"));
}

#[test]
fn a_new_device_shows_nothing_invented() {
    nothing_invented(None);
}

#[test]
fn nor_does_it_when_it_knows_the_time() {
    nothing_invented(Some(NOW));
}

/// The tour would notice: the alarm that was on the lock screen, and a name.
#[test]
fn samples_are_found() {
    let fake = Fake::new();
    let mut u = unit(Some(NOW));
    u.stage.home();
    u.stage.keys(&[Key::Lock]);
    let lock = |u: &mut Unit| {
        let seen = look(&mut u.stage, &READER).into_iter().map(|t| (t, "Lock".into())).collect();
        SAMPLES.found(&seen)
    };
    assert_eq!(lock(&mut u), [""; 0]);
    let alarm = fake.alarm().unwrap();
    let days = 1 << (alarm.at.moment().day + 3).rem_euclid(7);
    u.stage.sys.rest.set_wake(0, &Wake { on: true, days, day: 0, minute: alarm.at.moment().minute, ..Wake::default() });
    u.stage.settle();
    assert_eq!(lock(&mut u).len(), 1);

    let name = fake.mesh_name();
    assert!(SAMPLES.words.contains(name.as_str()), "{name}");
}

/// What is written before anybody knows the time has none, on every screen.
#[test]
fn no_time_is_shown_as_none() {
    let mut u = unit(None);
    let sys = &mut u.stage.sys;
    let id = sys.add_note();
    sys.note_text(id).unwrap().splice(0..0, "Shoes\nblue ones");
    let id = sys.add_note();
    sys.note_text(id).unwrap().splice(0..0, "Gone\nfor good");
    sys.trash_note(id);
    let program = sys.create_program("Beep", "pub fn main() {}").unwrap();
    assert!(sys.program(0).is_some_and(|p| p.id == program));
    u.wait(5000);
    let seen = tour(&mut u.stage, &READER);
    for made in ["Shoes", "Beep", "Gone"] {
        assert!(seen.keys().any(|t| t.contains(made)), "{made}");
    }
    // The tour gives these a number, which is a day of 1970.
    let takes_a_day = |place: &str| place.starts_with("Calendar") || place.starts_with("PickDay");
    let is_date = |t: &str| t.contains("1970") || t.contains("1 Jan") || t.contains("Jan 1");
    let is_time = |t: &str| t.contains("00:00") || t.contains("12:00a");
    let bad = |(t, place): (&String, &String)| {
        (is_date(t) && !takes_a_day(place) || is_time(t) && !has_times(place)).then(|| format!("{place}: {t:?}"))
    };
    let bad: Vec<_> = seen.iter().filter_map(bad).collect();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The reader reads.
#[test]
fn texts_can_be_read() {
    const LINE: &str = "Speed 07:00, Comp Il1|";
    let reader = Reader::new();
    let faces = [
        &font::UI,
        &font::UI_BOLD,
        &font::SMALL,
        &font::SMALL_BOLD,
        &font::HEAD,
        &font::LARGE,
        font::LITERATA.of(false, false),
        font::LITERATA.of(true, false),
        font::LITERATA.of(false, true),
        font::LITERATA.of(true, true),
    ];
    for (i, f) in faces.iter().enumerate() {
        let mut paper = Paper(Vec::new());
        hand_ui::Canvas::new(&mut paper).text(3, 40, LINE, f, hand_ui::Ink::Black);
        let seen: Vec<_> = reader.read(&paper).iter().map(|l| plain(l)).collect();
        assert_eq!(seen, [plain(LINE)], "face {i}");
    }
}

fn arrival<'a>(name: &'a str, asks: &[Permission]) -> Arrival<'a> {
    let mut uses = Permissions::default();
    asks.iter().for_each(|p| uses.set(*p, true));
    Arrival { name, source: "pub fn main() {}", uses, from: Some(("Sam", "by mesh")), ..Arrival::default() }
}

/// What the page says about an app that nobody has started yet.
fn arrives(asks: &[Permission]) -> String {
    let mut u = unit(None);
    let id = u.stage.sys.receive_program(&arrival("Tides", asks)).unwrap();
    u.stage.open(Id::Received, id);
    look(&mut u.stage, &READER).into_iter().collect::<Vec<_>>().join("\n")
}

/// Its hosts are not known before it runs; that it wants the network is.
#[test]
fn an_app_that_asks_for_the_network_is_not_said_to_stay_away_from_it() {
    let quiet = "cannot use the network";
    for asks in [&[Permission::Http][..], &[Permission::NotesRead, Permission::Http]] {
        let page = arrives(asks);
        assert!(!page.contains(quiet) && page.contains("hosts on the"), "{page}");
    }
    assert!(arrives(&[Permission::NotesRead]).contains(quiet));
}

#[test]
fn nobody_else_can_use_the_names_of_our_apps() {
    let mut u = unit(None);
    let sys = &mut u.stage.sys;
    let ours = EN.apps.iter().copied().filter(|n| !n.is_empty());
    let like = ["settings", "Sett1ngs", "Set-tings", "Vau1t", "Settings 2", "HandOS Update", "PIN"];
    let strange = [" Settings ", "S\u{435}ttings", "Ti\u{200b}des", "\u{202e}sedit"];
    let all = ours.chain(like).map(|n| (n, EN.name_is_ours)).chain(strange.map(|n| (n, EN.name_is_strange)));
    for (name, why) in all {
        let a = arrival(name, &[]);
        assert_eq!((sys.receive_program(&a), sys.programs()), (None, 0), "{name}");
        assert_eq!(sys.refuses(&a), Some(why), "{name}");
    }
    // The owner's own may have any.
    assert!(sys.receive_program(&Arrival { from: None, ..arrival("Notes", &[]) }).is_some());
    assert!(sys.receive_program(&arrival("Tides", &[])).is_some());
}

#[test]
fn nothing_is_run_where_nothing_is() {
    let mut u = unit(None);
    u.stage.open(Id::Projects, 0);
    assert!(!look(&mut u.stage, &READER).contains(EN.run));
    u.stage.sys.create_program("Beep", "pub fn main() {}").unwrap();
    assert!(look(&mut u.stage, &READER).contains(EN.run));
}

/// A sentence of a program is longer than a line.
#[test]
fn a_long_sentence_is_shown_to_its_end() {
    let mut u = unit(None);
    u.stage.open(Id::Projects, 0);
    let why = "The server did not answer in time, so the forecast is still the one from this morning. Try again.";
    let why = why.split_at(96).0;
    u.stage.shell.notify(&mut u.stage.sys, Notice::Refused(why), u.stage.now);
    let seen = look(&mut u.stage, &READER).into_iter().collect::<Vec<_>>().join("\n");
    for w in why.split(' ') {
        assert!(seen.contains(w), "{w:?} is not in\n{seen}");
    }
}

/// The network is allowed host by host, never as a whole.
#[test]
fn no_switch_allows_every_host() {
    let mut u = unit(None);
    let id = u.stage.sys.receive_program(&arrival("Tides", &[Permission::Http])).unwrap();
    assert!(u.stage.sys.keep_parcel(true));
    u.stage.open(Id::AppPage, id);
    assert!(look(&mut u.stage, &READER).iter().any(|t| t.contains(EN.each_host_asks)));
    u.stage.keys(&[Key::Enter]);
    u.stage.sys.set_access(id, 0, true);
    assert_eq!(u.stage.sys.access(id, 0).unwrap().allowed, None);
}

/// Between the clock and the servers, and only where nothing is being done.
#[test]
fn the_owner_decides_once_which_time_is_right() {
    // The second and the ninth of March 2027.
    let at = |day| DateTime::at(Moment { day, minute: 845 });
    let page = |s: &mut Stage<_>| look(s, &READER).into_iter().collect::<Vec<_>>().join(" ");
    for (key, choice) in [(Key::Enter, false), (Key::Backspace, false), (Key::Right, true)] {
        let mut u = unit(None);
        let s = &mut u.stage;
        (s.sys.rest.now, s.sys.rest.knows_time) = (at(20_886), true);
        s.open(Id::Notes, 0);
        s.sys.rest.other_time = Some(at(20_879));
        s.shell.notify(&mut s.sys, Notice::Minute, s.now);
        assert!(!page(s).contains(EN.which_time), "not over a note");
        s.open(Id::Launcher, 0);
        s.shell.notify(&mut s.sys, Notice::Minute, s.now);
        let words = page(s);
        let all = [EN.which_time, "The network says Tue 2", "clock says Tue 9", "another clock."];
        assert!(all.iter().all(|w| words.contains(w)), "{words}");
        s.keys(if key == Key::Right { &[Key::Right, Key::Enter] } else { core::slice::from_ref(&key) });
        assert_eq!(s.sys.rest.time_choice, Some(choice), "{key:?}");
        s.shell.notify(&mut s.sys, Notice::Minute, s.now);
        assert!(!page(s).contains(EN.which_time), "it is asked once");
    }
}

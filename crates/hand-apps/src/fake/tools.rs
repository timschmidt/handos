//! Settings, PIN, vault, clock, files, sensors.

use super::Fake;
use crate::services::*;
use hand_ui::{Str, text};

const TODAY: Day = 20_811;

pub struct Tools {
    pub prefs: [i32; Pref::COUNT],
    pub mesh_name: Str<32>,
    pub crash: Option<Crash>,
    /// The last request of a settings page.
    pub request: Option<Request>,
    pub pin: Str<8>,
    pub open: [bool; 3],
    pub tries: Tries,
    /// Too many wrong tries have erased the vault.
    pub erased: bool,
    pub beat: u32,
    wakes: [Option<Wake>; 8],
    pub timer: Timer,
    pub watch: Stopwatch,
    laps: [(u32, u32); 20],
    /// The folder as an index into [`FOLDERS`].
    folder: usize,
    on_card: bool,
    trashed: Option<(usize, usize)>,
    held: bool,
    calc: CalcState,
    /// The last line first.
    tape: [Option<(Str<64>, f64)>; 8],
}

type Folder = (&'static str, &'static [(&'static str, u64)]);

/// Folders and their files; a size of 0 is a folder.
const FOLDERS: [Folder; 5] = [
    ("", &[("Books", 0), ("Maps", 0), ("Music", 0), ("Pictures", 0), ("readme.txt", 512)]),
    (
        "Maps",
        &[
            ("areas", 0),
            ("tracks", 0),
            ("ferrow.hmap", 8_400_000),
            ("north-coast.hmap", 61_000_000),
            ("ridge walk.gpx", 212_000),
            ("places.csv", 4_000),
            ("style.toml", 2_000),
        ],
    ),
    ("Pictures", &[("ridge.jpg", 1_900_000), ("hut.jpg", 2_100_000)]),
    ("Books", &[("the-glass-ferry.epub", 1_200_000), ("knots.txt", 88_000)]),
    ("Music", &[("Lowlands", 0)]),
];
/// The store inside.
const INNER: [(&str, u64); 3] = [("organiser.db", 1_400_000), ("vault.db", 64_000), ("notes.db", 210_000)];

const CODES: [(&str, &str, &str); 4] = [
    ("Forge", "me@example.org", "408 278"),
    ("Mail", "me@example.org", "775 825"),
    ("Bank", "Card reader", "228 460"),
    ("Attic", "root", "330 510"),
];
const LOGINS: [(&str, &str); 6] = [
    ("Attic", "root"),
    ("Bank", "7741 0098"),
    ("Forge", "me@example.org"),
    ("Hut booking", "heron"),
    ("Mail", "me@example.org"),
    ("Wi-Fi at the café", "Harbour Guest"),
];
const KEYS: [(&str, &str); 2] = [("handos", "ED25519 · used by attic, build"), ("old laptop", "RSA 3072 · not used")];
const CITIES: [(&str, i16); 4] = [("Oslo", 60), ("New York", -300), ("Tokyo", 540), ("Auckland", 780)];
const CHIPS: [&str; 7] =
    ["UC8253, 240 × 320", "TCA8418, CST328", "SX1262", "MIA-M10Q", "PCM5102A", "BHI260AP", "A7682E"];

impl Tools {
    pub fn new() -> Self {
        let mut prefs = [0; Pref::COUNT];
        for (p, v) in [
            (Pref::LightTime, 1),
            (Pref::Vibrate, 1),
            (Pref::Recordings, 1),
            (Pref::HoldTime, 1),
            (Pref::RepeatTime, 1),
            (Pref::KeyLight, 1),
            (Pref::LockAfter, 1),
            (Pref::LockNews, 1),
            (Pref::Hours24, 1),
            (Pref::SpeechRate, 40),
            (Pref::LookForUpdates, 1),
        ] {
            prefs[p as usize] = v;
        }
        let wake = |minute, name: &str, days, day, on| Some(Wake { minute, name: name.into(), days, day, on });
        let mut wakes = [None; 8];
        wakes[0] = wake(420, "Ridge walk", 0, TODAY + 2, true);
        wakes[1] = wake(405, "Work", 0b1_1111, 0, false);
        wakes[2] = wake(510, "Water the plants", 0b100_0000, 0, false);
        let mut laps = [(0, 0); 20];
        laps[..3].copy_from_slice(&[(694, 694), (712, 1406), (668, 2074)]);
        Self {
            prefs,
            mesh_name: "Heron".into(),
            crash: None,
            request: None,
            pin: "270924".into(),
            open: [true, false, false],
            tries: Tries::default(),
            erased: false,
            beat: 0,
            wakes,
            timer: Timer { all: 300, left: 252, running: true },
            watch: Stopwatch { tenths: 2074, running: false, laps: 3 },
            laps,
            folder: 1,
            on_card: true,
            trashed: None,
            held: false,
            calc: CalcState { memory: 0.0, radians: false, places: 1 },
            tape: [None; 8],
        }
    }
}

impl Settings for Fake {
    fn pref(&self, p: Pref) -> i32 {
        self.tools.prefs[p as usize]
    }
    fn set_pref(&mut self, p: Pref, v: i32) {
        self.tools.prefs[p as usize] = v;
    }
    fn info(&self, i: Info) -> Str<48> {
        match i {
            Info::ClockSet => "Last 09:12, 0.2 s off",
            Info::UpdateState => "Up to date · asked Wed 21:14",
            Info::OldVersion => "0.0.9",
            Info::Model if self.modem => "T-Deck Pro 1.1, 4G model",
            Info::Model => "T-Deck Pro 1.1, audio model",
        }
        .into()
    }
    fn set_clock(&mut self, t: DateTime) {
        self.now = t;
    }
    fn mesh_name(&self) -> Str<32> {
        self.tools.mesh_name
    }
    fn set_mesh_name(&mut self, name: &str) {
        self.tools.mesh_name = name.into();
    }
    fn card_space(&self) -> Option<Space> {
        self.card.then_some(Space { free: 21_000_000, all: 32_000_000 })
    }
    fn inner_space(&self) -> Space {
        Space { free: 3_400, all: 5_000 }
    }
    fn used(&self, what: usize) -> u32 {
        [7_100_000, 2_400_000, 310_000, 69_000, 820_000].get(what).copied().unwrap_or(0)
    }
    fn part(&self, i: usize) -> Option<PartRow> {
        let found = match i {
            4 => !self.modem,
            6 => self.modem,
            _ => true,
        };
        CHIPS.get(i).map(|c| PartRow { chip: (*c).into(), found })
    }
    fn request(&mut self, r: Request) {
        self.tools.request = Some(r);
    }
    fn crash(&self) -> Option<Crash> {
        self.tools.crash
    }
}

impl Vault for Fake {
    fn is_open(&self, l: Lock) -> bool {
        self.tools.open[l as usize] || !self.has_pin()
    }
    fn close(&mut self, l: Lock) {
        self.tools.open[l as usize] = false;
    }
    fn has_pin(&self) -> bool {
        !self.tools.pin.is_empty()
    }
    fn set_pin(&mut self, pin: &str) {
        self.tools.pin = pin.into();
    }
    fn try_pin(&mut self, l: Lock, pin: &str) -> bool {
        let erase = self.pref(Pref::EraseVault) != 0;
        let t = &mut self.tools;
        if t.tries.wait > 0 {
            return false;
        }
        if t.pin == pin {
            (t.tries, t.open[l as usize]) = (Tries::default(), true);
            return true;
        }
        t.tries.wrong += 1;
        // As in hand-vault: the first three are free.
        t.tries.wait = match t.tries.wrong {
            0..=3 => 0,
            4 => 30,
            5 => 60,
            6 => 5 * 60,
            7 => 15 * 60,
            _ => 60 * 60,
        };
        t.erased |= erase && t.tries.wrong >= ERASE_AFTER;
        false
    }
    fn tries(&self) -> Tries {
        self.tools.tries
    }
    fn code(&self, i: usize) -> Option<Code> {
        let (title, sub, digits) = *CODES.get(i).filter(|_| self.is_open(Lock::Vault) && !self.tools.erased)?;
        Some(Code { title: title.into(), sub: sub.into(), digits: digits.into(), left: 21, period: 30 })
    }
    fn login(&self, i: usize) -> Option<Secret> {
        let (title, sub) = *LOGINS.get(i).filter(|_| self.is_open(Lock::Vault) && !self.tools.erased)?;
        Some(Secret { title: title.into(), sub: sub.into() })
    }
    fn key(&self, i: usize) -> Option<Secret> {
        let (title, sub) = *KEYS.get(i).filter(|_| self.is_open(Lock::Vault) && !self.tools.erased)?;
        Some(Secret { title: title.into(), sub: sub.into() })
    }
    fn reveal(&mut self, key: bool, i: usize) -> Str<256> {
        if key { text!("ssh-ed25519 AAAAexample{i}") } else { text!("not-a-real-password-{i}") }
    }
}

impl Clocks for Fake {
    fn city(&self, i: usize) -> Option<City> {
        CITIES.get(i).map(|(name, ahead)| City { name: (*name).into(), ahead: *ahead })
    }
    fn wake(&self, i: usize) -> Option<Wake> {
        self.tools.wakes.get(i).copied().flatten()
    }
    fn set_wake(&mut self, i: usize, w: &Wake) {
        let n = self.tools.wakes.iter().flatten().count();
        if let Some(slot) = self.tools.wakes.get_mut(i.min(n)) {
            *slot = Some(*w);
        }
    }
    fn timer(&self) -> Timer {
        self.tools.timer
    }
    fn start_timer(&mut self, seconds: u32) {
        self.tools.timer = Timer { all: seconds, left: seconds, running: seconds > 0 };
    }
    fn pause_timer(&mut self, pause: bool) {
        self.tools.timer.running = !pause;
    }
    fn stopwatch(&self) -> Stopwatch {
        self.tools.watch
    }
    fn lap(&self, i: usize) -> (u32, u32) {
        self.tools.laps.get(i).copied().unwrap_or_default()
    }
    fn run_stopwatch(&mut self, run: bool) {
        self.tools.watch.running = run;
    }
    fn add_lap(&mut self) {
        let t = &mut self.tools;
        let last = t.watch.laps.checked_sub(1).and_then(|i| t.laps.get(i)).map_or(0, |l| l.1);
        if let Some(l) = t.laps.get_mut(t.watch.laps) {
            *l = (t.watch.tenths - last, t.watch.tenths);
            t.watch.laps += 1;
        }
    }
    fn reset_stopwatch(&mut self) {
        self.tools.watch = Stopwatch::default();
    }
}

impl Fake {
    fn listing(&self) -> &'static [(&'static str, u64)] {
        if self.tools.on_card { FOLDERS[self.tools.folder].1 } else { &INNER }
    }

    /// Where file `i` of the list lies in the folder: the deleted one is not
    /// listed.
    fn file_place(&self, i: usize) -> usize {
        match self.tools.trashed {
            Some((folder, k)) if folder == self.tools.folder && i >= k => i + 1,
            _ => i,
        }
    }
}

impl Files for Fake {
    fn folder(&self) -> Str<96> {
        if self.tools.on_card { FOLDERS[self.tools.folder].0.into() } else { Str::new() }
    }
    fn on_card(&self) -> bool {
        self.tools.on_card
    }
    fn use_card(&mut self, card: bool) {
        (self.tools.on_card, self.tools.folder, self.tools.trashed) = (card, 0, None);
    }
    fn files(&self) -> usize {
        (0..).take_while(|i| self.file(*i).is_some()).count()
    }
    fn file(&self, i: usize) -> Option<FileRow> {
        let (name, bytes) = *self.listing().get(self.file_place(i))?;
        Some(FileRow { name: name.into(), folder: bytes == 0, bytes })
    }
    fn enter_folder(&mut self, i: usize) {
        let name = self.file(i).map(|f| f.name).unwrap_or_default();
        if let Some(k) = FOLDERS.iter().position(|f| f.0 == name.as_str()) {
            (self.tools.folder, self.tools.trashed) = (k, None);
        }
    }
    fn leave_folder(&mut self) -> bool {
        let below = self.tools.on_card && self.tools.folder != 0;
        self.tools.folder = 0;
        below
    }
    fn trash_file(&mut self, i: usize) {
        self.tools.trashed = Some((self.tools.folder, i));
    }
    fn restore_file(&mut self) {
        self.tools.trashed = None;
    }
}

/// A triangle wave, as in the packet.
pub(super) fn wave(i: i32, period: i32, height: i32) -> i32 {
    let p = i.rem_euclid(period);
    height * (2 * p.min(period - p)) / period
}

impl Sensors for Fake {
    fn reading(&self, s: Sense) -> [Option<i32>; 3] {
        match s {
            Sense::Motion => [Some(12), Some(-31), Some(94)],
            Sense::Steps => [Some(4218), None, None],
            Sense::Light => [Some(340), Some(12), None],
            Sense::Radio => [Some(-97), Some(-112), None],
        }
    }
    fn chart(&self, s: Sense, k: usize, out: &mut [i8; CHART]) -> bool {
        let line = |i: i32| match (s, k) {
            (Sense::Motion, 0) => 15 + wave(i, 23, 14) - wave(i, 61, 22),
            (Sense::Motion, 1) => -40 + wave(i + 9, 35, 18) - wave(i, 17, 8),
            (Sense::Motion, _) => 120 - wave(i, 41, 12),
            (Sense::Steps, 0) => -120 + i * 200 / CHART as i32,
            (Sense::Light, 0) => wave(i, 90, 60),
            (Sense::Light, 1) => -90 + wave(i, 31, 12),
            (Sense::Radio, 0) => 10 + wave(i, 37, 30),
            (Sense::Radio, 1) => -60 + wave(i, 19, 9),
            _ => i32::MIN,
        };
        for (i, v) in out.iter_mut().enumerate() {
            *v = line(i as i32).clamp(-128, 127) as i8;
        }
        line(0) != i32::MIN
    }
    fn hold_sensors(&mut self, on: bool) {
        self.tools.held = on;
    }
    fn sensors_held(&self) -> bool {
        self.tools.held
    }
}

impl Tape for Fake {
    fn calc(&self) -> CalcState {
        self.tools.calc
    }
    fn set_calc(&mut self, c: CalcState) {
        self.tools.calc = c;
    }
    fn tape(&self, back: usize) -> Option<(Str<64>, f64)> {
        self.tools.tape.get(back).copied().flatten()
    }
    fn add_tape(&mut self, what: &str, result: f64) {
        self.tools.tape.rotate_right(1);
        self.tools.tape[0] = Some((what.into(), result));
    }
    fn clear_tape(&mut self) {
        self.tools.tape = [None; 8];
    }
}

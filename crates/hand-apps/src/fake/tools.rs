//! Settings, clock, files, sensors.

use super::Fake;
use crate::services::*;
use hand_ui::Str;

const TODAY: Day = 20_811;

pub struct Tools {
    pub prefs: [i32; Pref::COUNT],
    pub mesh_name: Str<32>,
    pub crash: Option<Crash>,
    /// The last request of a settings page.
    pub request: Option<Request>,
    pub card_use: CardUse,
    pub lent: Lent,
    pub update: UpdateState,
    /// Of the version on the network.
    pub notes: &'static str,
    pub beat: u32,
    wakes: Wakes,
    cities: Cities,
    pub timer: Timer,
    pub watch: Stopwatch,
    laps: [(u32, u32); 20],
    /// The folder as an index into [`FOLDERS`].
    folder: usize,
    on_card: bool,
    filed: [Filed; 24],
    held: Option<(usize, Carried)>,
    still: bool,
    /// In hundredths of g.
    pub gravity: [i32; 3],
    /// What the card did not do.
    pub fault: Option<CardFault>,
    pub deleting: bool,
    pub tested: Tested,
    /// The test that runs, and what its part says.
    pub testing: Option<Test>,
    pub finding: Finding,
    calc: CalcState,
    lines: [Str<64>; 3],
    cleared: [Option<(Str<64>, f64)>; 8],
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
/// A file in one of the folders. Without a name it is a free place.
#[derive(Clone, Copy, Default)]
struct Filed {
    folder: usize,
    name: Str<64>,
    bytes: u64,
    gone: bool,
}

fn filed() -> [Filed; 24] {
    let mut all = [Filed::default(); 24];
    let files = FOLDERS.iter().enumerate().flat_map(|(folder, f)| f.1.iter().map(move |f| (folder, f)));
    for (slot, (folder, (name, bytes))) in all.iter_mut().zip(files) {
        *slot = Filed { folder, name: (*name).into(), bytes: *bytes, gone: false };
    }
    all
}

/// The store inside.
const INNER: [(&str, u64); 3] = [("organiser.db", 1_400_000), ("vault.db", 64_000), ("notes.db", 210_000)];

const CITIES: [&str; 4] = ["Europe/Oslo", "America/New_York", "Asia/Tokyo", "Pacific/Auckland"];
const CHIPS: [&str; 7] =
    ["UC8253, 240 × 320", "TCA8418, CST328", "SX1262", "MIA-M10Q", "PCM5102A", "BHI260AP", "A7682E"];

impl Tools {
    pub fn new() -> Self {
        let (mut wakes, mut cities) = (Wakes::default(), Cities::default());
        for (minute, name, days, day, on) in [
            (420, "Ridge walk", 0, TODAY + 2, true),
            (405, "Work", 0b1_1111, 0, false),
            (510, "Water the plants", 0b100_0000, 0, false),
        ] {
            wakes.add(&Wake { minute, name: name.into(), days, day, on, ..Wake::default() });
        }
        for zone in CITIES.iter().filter_map(|c| crate::zones::by_name(c)) {
            cities.add(zone);
        }
        let mut laps = [(0, 0); 20];
        laps[..3].copy_from_slice(&[(694, 694), (712, 1406), (668, 2074)]);
        let mut prefs = Pref::FIRST;
        prefs[Pref::Zone as usize] = crate::zones::by_name("Europe/London").unwrap_or(0);
        prefs[Pref::Model as usize] = crate::services::MODEL_AUDIO;
        prefs[Pref::MeshPreset as usize] = 1;
        Self {
            prefs,
            mesh_name: "Heron".into(),
            crash: None,
            request: None,
            card_use: CardUse::Rest,
            lent: Lent::Rest,
            update: UpdateState::Rest,
            notes: "Maps come twice as fast.\nAn alarm also rings after a restart.\nNotes: a word is found in all of them at once.",
            beat: 0,
            wakes,
            cities,
            timer: Timer { all: 300, left: 252, running: true },
            watch: Stopwatch { tenths: 2074, running: false, laps: 3 },
            laps,
            folder: 1,
            on_card: true,
            filed: filed(),
            held: None,
            still: false,
            gravity: [12, -31, 94],
            fault: None,
            deleting: false,
            tested: Tested::default(),
            testing: None,
            finding: Finding::default(),
            calc: CalcState::START,
            lines: [Str::new(); 3],
            cleared: [None; 8],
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
            Info::ClockSet => "from GPS, 2 h ago",
            Info::ClockFrom => "from GPS",
            Info::Model if self.modem => "T-Deck Pro 1.1, 4G model",
            Info::Lock if self.vault.pin.len() == 6 => "Six digits",
            Info::Lock => "",
            Info::Model => "T-Deck Pro 1.1, audio model",
        }
        .into()
    }
    fn set_clock(&mut self, t: DateTime) {
        (self.now, self.knows_time) = (t, true);
    }
    fn mesh_name(&self) -> Str<32> {
        self.tools.mesh_name
    }
    fn set_mesh_name(&mut self, name: &str) {
        self.tools.mesh_name = name.into();
    }
    fn card_space(&self) -> Option<Space> {
        self.card.then_some(self.card_space)
    }
    fn update_state(&self) -> UpdateState {
        self.tools.update
    }
    fn update_notes(&self) -> &str {
        self.tools.notes
    }
    fn old_version(&self) -> Option<OldVersion> {
        Some(OldVersion { version: "0.0.9".into(), apps_rest: false })
    }
    fn card_use(&self) -> CardUse {
        self.tools.card_use
    }
    fn lent(&self) -> Lent {
        self.tools.lent
    }
    fn inner_space(&self) -> Space {
        Space { free: 3_400, all: 5_000 }
    }
    fn used(&self, what: usize) -> Option<u32> {
        [7_100_000, 2_400_000, 310_000, 69_000, 820_000].get(what).copied().filter(|_| self.card)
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

impl Clocks for Fake {
    fn city(&self, i: usize) -> Option<City> {
        // The packet's clock is London's, in winter.
        let m = self.now.moment();
        let utc = i64::from(m.day) * 86_400 + i64::from(m.minute) * 60;
        self.tools.cities.get(i, self.pref(Pref::Zone), utc)
    }
    fn add_city(&mut self, zone: i32) -> bool {
        self.tools.cities.add(zone)
    }
    fn swap_cities(&mut self, a: usize, b: usize) {
        self.tools.cities.swap(a, b);
    }
    fn trash_city(&mut self, i: usize) {
        self.tools.cities.trash(i);
    }
    fn restore_city(&mut self) {
        self.tools.cities.restore();
    }
    fn wake(&self, i: usize) -> Option<Wake> {
        self.tools.wakes.get(i)
    }
    fn set_wake(&mut self, i: usize, w: &Wake) {
        self.tools.wakes.set(i, w);
    }
    fn add_wake(&mut self, w: &Wake) -> Option<u32> {
        self.tools.wakes.add(w)
    }
    fn trash_wake(&mut self, i: usize) {
        self.tools.wakes.trash(i);
    }
    fn restore_wake(&mut self) {
        self.tools.wakes.restore();
    }
    fn rings_at(&self, i: usize) -> Option<Moment> {
        let w = self.wake(i).filter(|w| w.on && self.knows_time)?;
        Some(w.next(self.now.moment()))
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
    /// Where file `i` of the list lies in the table.
    fn file_place(&self, i: usize) -> Option<usize> {
        let t = &self.tools;
        let here = |f: &Filed| f.folder == t.folder && !f.gone && !f.name.is_empty();
        t.filed.iter().enumerate().filter(|(_, f)| here(f)).nth(i).map(|(k, _)| k)
    }

    fn name_fits(&self, name: &str) -> Result<(), NameFault> {
        match () {
            () if name.contains('/') => Err(NameFault::Bad),
            () if (0..).map_while(|i| self.file(i)).any(|f| f.name.eq_ignore_ascii_case(name)) => Err(NameFault::Taken),
            () => Ok(()),
        }
    }

    fn put_file(&mut self, new: Filed) -> bool {
        let free = self.tools.filed.iter_mut().find(|f| f.name.is_empty());
        free.map(|f| *f = new).is_some()
    }

    /// A copy that takes a while, for a picture of it.
    #[doc(hidden)]
    pub fn copy_slowly(&mut self, name: &str, done: u64) {
        self.tools.held = Some((0, Carried { name: name.into(), copy: true, done: Some(done) }));
    }
}

impl Files for Fake {
    fn look_in_folder(&mut self) {}
    fn folder_state(&self) -> FolderState {
        FolderState::Ready
    }
    fn folder_opened(&self) -> (u32, usize) {
        (1 + 2 * self.tools.folder as u32 + u32::from(self.tools.on_card), 0)
    }
    fn more_files(&self) -> bool {
        false
    }
    fn folder(&self) -> Str<96> {
        if self.tools.on_card { FOLDERS[self.tools.folder].0.into() } else { Str::new() }
    }
    fn on_card(&self) -> bool {
        self.tools.on_card
    }
    fn use_card(&mut self, card: bool) {
        (self.tools.on_card, self.tools.folder) = (card, 0);
    }
    fn files(&self) -> usize {
        (0..).take_while(|i| self.file(*i).is_some()).count()
    }
    fn file(&self, i: usize) -> Option<FileRow> {
        if !self.tools.on_card {
            let (name, bytes) = *INNER.get(i)?;
            return Some(FileRow { name: name.into(), folder: false, bytes });
        }
        let f = &self.tools.filed[self.file_place(i)?];
        Some(FileRow { name: f.name, folder: f.bytes == 0, bytes: f.bytes })
    }
    fn enter_folder(&mut self, i: usize) {
        let name = self.file(i).map(|f| f.name).unwrap_or_default();
        if let Some(k) = FOLDERS.iter().position(|f| f.0 == name.as_str()) {
            self.tools.folder = k;
        }
    }
    fn leave_folder(&mut self) -> bool {
        let below = self.tools.on_card && self.tools.folder != 0;
        self.tools.folder = 0;
        below
    }
    fn trash_file(&mut self, i: usize) -> Option<u32> {
        let k = self.file_place(i).filter(|_| self.tools.on_card)?;
        self.tools.filed[k].gone = true;
        Some(k as u32)
    }
    fn card_fault(&mut self) -> Option<CardFault> {
        self.tools.fault
    }
    fn is_deleting(&self) -> bool {
        self.tools.deleting
    }
    fn delete_for_good(&mut self) -> bool {
        self.tools.fault.take().is_some()
    }
    fn restore_file(&mut self, id: u32) -> bool {
        if let Some(f) = self.tools.filed.get_mut(id as usize) {
            f.gone = false;
        }
        self.restore_media();
        true
    }
    fn pick_up(&mut self, i: usize, copy: bool) -> bool {
        let Some(k) = self.file_place(i).filter(|_| self.tools.on_card) else { return false };
        let name = self.tools.filed[k].name.as_str().into();
        self.tools.held = Some((k, Carried { name, copy, done: None }));
        true
    }
    fn carried(&self) -> Option<Carried> {
        self.tools.held.map(|h| h.1)
    }
    fn fits_here(&self) -> bool {
        let into = FOLDERS[self.tools.folder].0;
        self.tools.on_card && self.tools.held.is_some_and(|h| h.1.copy || into.is_empty() || h.1.name != into)
    }
    fn put_down(&mut self) -> bool {
        let Some((k, h)) = self.tools.held.filter(|h| h.1.done.is_none()) else { return false };
        self.tools.held = None;
        let file = Filed { folder: self.tools.folder, ..self.tools.filed[k] };
        if h.copy {
            return self.put_file(file);
        }
        self.tools.filed[k] = file;
        true
    }
    fn let_go(&mut self) {
        self.tools.held = None;
    }
    fn rename_file(&mut self, i: usize, name: &str) -> Result<(), NameFault> {
        let k = self.file_place(i).ok_or(NameFault::Busy)?;
        if !self.tools.filed[k].name.eq_ignore_ascii_case(name) {
            self.name_fits(name)?;
        }
        self.tools.filed[k].name = name.into();
        Ok(())
    }
    fn make_folder(&mut self, name: &str) -> Result<(), NameFault> {
        self.name_fits(name)?;
        let new = Filed { folder: self.tools.folder, name: name.into(), ..Filed::default() };
        if self.put_file(new) { Ok(()) } else { Err(NameFault::Busy) }
    }
}

/// A triangle wave, as in the packet.
pub(super) fn wave(i: i32, period: i32, height: i32) -> i32 {
    let p = i.rem_euclid(period);
    height * (2 * p.min(period - p)) / period
}

impl Bench for Fake {
    fn finding(&self, t: Test) -> Option<Finding> {
        (t != Test::Microphone || !self.modem).then_some(self.tools.finding)
    }
    fn run_test(&mut self, t: Option<Test>) {
        self.tools.testing = t;
    }
    fn tested(&self) -> Tested {
        self.tools.tested
    }
    fn set_tested(&mut self, t: Tested) {
        self.tools.tested = t;
    }
}

impl Sensors for Fake {
    fn reading(&self, s: Sense) -> [Option<i32>; 3] {
        match s {
            Sense::Motion => self.tools.gravity.map(Some),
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
        self.tools.still = on;
    }
    fn sensors_held(&self) -> bool {
        self.tools.still
    }
}

impl Tape for Fake {
    fn calc(&self) -> CalcState {
        self.tools.calc
    }
    fn set_calc(&mut self, c: CalcState) {
        self.tools.calc = c;
    }
    fn calc_line(&self, page: u8) -> Str<64> {
        self.tools.lines.get(usize::from(page)).copied().unwrap_or_default()
    }
    fn set_calc_line(&mut self, page: u8, line: &str) {
        if let Some(l) = self.tools.lines.get_mut(usize::from(page)) {
            *l = line.into();
        }
    }
    fn tape(&self, back: usize) -> Option<(Str<64>, f64)> {
        self.tools.tape.get(back).copied().flatten()
    }
    fn add_tape(&mut self, what: &str, result: f64) {
        self.tools.tape.rotate_right(1);
        self.tools.tape[0] = Some((what.into(), result));
    }
    fn clear_tape(&mut self) {
        self.tools.cleared = core::mem::take(&mut self.tools.tape);
    }
    fn restore_tape(&mut self) {
        let t = &mut self.tools;
        let free = t.tape.iter_mut().filter(|l| l.is_none());
        free.zip(core::mem::take(&mut t.cleared)).for_each(|(to, l)| *to = l);
    }
}

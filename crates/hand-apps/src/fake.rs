//! A system that exists only in memory, with the invented data of the
//! design packet. For the simulator, the tests, and a first look on the
//! device before the real services exist.

mod backup;
mod comms;
pub(crate) mod exchange;
mod far;
pub(crate) mod games;
mod media;
mod nav;
mod pim;
pub mod rune;
mod sync;
mod tools;
mod vault;

use crate::services::*;
use crate::strings::{EN, Strings};
use hand_ui::font::{TERM5, TERM6, TERM8};
use hand_ui::{Canvas, Ink, Key, Rect, Str, TextBuf, text};

/// A note and what the list needs to know about it.
#[derive(Clone, Copy)]
struct Note {
    text: Str<512>,
    changed: Moment,
    category: Option<u8>,
    private: bool,
    trashed: Option<Moment>,
}

const NOTES: usize = 12;

/// See the [module's](self) description. Fields are public so that a test
/// can put the system into any state.
pub struct Fake {
    pub words: &'static Strings,
    pub now: DateTime,
    /// If not, no screen shows `now`.
    pub knows_time: bool,
    pub started: u8,
    pub battery: Battery,
    /// Something is in the USB port, also if the battery is not charging.
    pub plugged: bool,
    pub modem: bool,
    pub card: bool,
    pub card_space: Space,
    /// Only what is built, as on a device; the pictures show all of it.
    pub bare: bool,
    pub wifi: bool,
    /// Networks around, and whether the first list is in.
    pub around: (usize, bool),
    /// The network that is joined has a page to sign in at.
    pub portal: bool,
    pub bluetooth: bool,
    /// Those of Bluetooth.
    pub outer: Outer,
    pub mesh: bool,
    /// Nothing works that radio yet.
    pub no_mesh: bool,
    pub gps: bool,
    pub flags: [bool; 4],
    /// Not on every model; the keys shine alone then.
    pub screen_light: bool,
    pub light: i32,
    pub volume: i32,
    pub usb: UsbUse,
    /// What a program wants to tell the owner next, with the program's id.
    pub banner: Option<(u32, Str<64>)>,
    /// The last thing the system was asked to do.
    pub action: Option<Action>,
    /// The next alarm.
    pub alarm: DateTime,
    /// The network in use, and the password it was joined with.
    pub joined: (usize, Str<64>),
    /// Networks that were deleted.
    pub forgotten: [bool; 5],
    pub snoozed: u16,
    /// What was typed into the terminal's last line.
    pub typed: Str<96>,
    pub link: Link,
    host: Str<24>,
    session: usize,
    /// The other session.
    beside: Option<(SessionRow, Link)>,
    wide: bool,
    large: bool,
    /// Without gaps.
    snippets: [Option<Snippet>; SNIPPETS],
    trashed_snippet: Option<(usize, Snippet)>,
    /// Rows that the terminal was scrolled back.
    pub scrolled: i32,
    /// Where the terminal's mark begins and ends.
    pub marked: Option<((i32, i32), (i32, i32))>,
    /// Hosts that were changed or added.
    pub hosts: [Option<HostForm>; 8],
    trashed_host: Option<usize>,
    pub far: far::Far,
    notes: [Option<Note>; NOTES],
    pub pim: pim::Pim,
    pub comms: comms::Comms,
    pub tools: tools::Tools,
    pub media: media::Media,
    pub games: hand_games::Shelf,
    pub vault: vault::Safe,
    pub nav: nav::Nav,
    pub rune: rune::Rune,
    pub sync: sync::Sync,
    pub copies: backup::Copies,
    pub exchange: ExchangeState,
}

/// Title and text, day of December and minute, category, private.
const TEXTS: [(&str, (i32, u16), &str, bool); 7] = [
    (
        "Antenna lengths\n\nQuarter wave, in air:\n  433 MHz   173 mm\n  868 MHz    86 mm\n  915 MHz    82 mm\n\n\
         Cut 3 % short, then trim.\nThe case detunes it: measure\nwith the lid on.\n\nAsk Sam for the analyser",
        (24, 612),
        "Workshop",
        false,
    ),
    ("Shopping\nRice, limes, AA cells, solder", (23, 600), "", false),
    ("Codes\nThe gate opens with the year", (22, 600), "", true),
    ("Hut rules\nBoots off, last out closes gas", (21, 600), "", false),
    ("Ideas\nWeather log over mesh?", (19, 600), "", false),
    ("Bike sizes\nTyre 40-622, chain 11 sp", (12, 600), "", false),
    ("Reading list\nThe map that came to life", (4, 600), "", false),
];

const NETWORKS: [(&str, &str, u8, bool); 5] = [
    ("Attic", "Saved", 4, true),
    ("Harbour Guest", "Open", 3, false),
    ("lindqvist-5", "Saved", 2, true),
    ("Printer 4F", "WPA2", 2, true),
    ("ridge-hut", "WPA3", 1, true),
];

const CONSOLE: [&str; 18] = [
    "pi@attic:~$ uptime",
    " 10:41:07 up 12 days, 3:18, 1 user,",
    "  load average: 0.08, 0.05, 0.01",
    "pi@attic:~$ ls -l logs",
    "total 48",
    "-rw-r--r-- 1 pi pi 18231 Dec 24 mesh.lo",
    "g",
    "-rw-r--r-- 1 pi pi  9042 Dec 23 wx.csv",
    "pi@attic:~$ tail -4 logs/wx.csv",
    "10:10,1.8,71,1013.2",
    "10:20,1.9,70,1013.2",
    "10:30,2.0,70,1013.1",
    "10:40,2.0,69,1013.1",
    "pi@attic:~$ git -C site status -sb",
    "## main...origin/main",
    " M map/style.toml",
    "?? notes/ridge.md",
    "pi@attic:~$ ",
];

/// The charge so many hours ago. Between two of these it goes evenly.
#[rustfmt::skip]
const CHARGE: [(usize, i32); 34] = [
    (168, 81), (150, 74), (130, 66), (112, 52), (96, 41), (94, 45), (90, 97), (72, 88), (60, 66),
    (48, 38), (46, 34), (44, 30), (42, 28), (40, 27), (38, 26), (36, 24), (34, 22), (32, 40), (30, 62),
    (28, 84), (26, 98), (24, 97), (22, 95), (20, 94), (18, 93), (16, 90), (14, 88), (12, 86), (10, 85),
    (8, 84), (6, 82), (4, 78), (2, 74), (0, 72),
];

/// From and to so many hours ago.
#[rustfmt::skip]
const WAS: [(Was, usize, usize); 24] = [
    (Was::Used, 165, 158), (Was::Used, 142, 134), (Was::Used, 118, 110), (Was::Used, 93, 86), (Was::Used, 70, 60),
    (Was::Used, 46, 38), (Was::Used, 20, 12), (Was::Used, 3, 0),
    (Was::Wifi, 168, 150), (Was::Wifi, 118, 100), (Was::Wifi, 94, 84), (Was::Wifi, 72, 58), (Was::Wifi, 32, 0),
    (Was::Mesh, 140, 96), (Was::Mesh, 60, 0),
    (Was::Gps, 117, 113), (Was::Gps, 69, 61), (Was::Gps, 8, 6),
    (Was::Sound, 141, 138), (Was::Sound, 64, 62), (Was::Sound, 16, 14), (Was::Sound, 2, 2),
    (Was::Usb, 95, 90), (Was::Usb, 33, 26),
];

const PAGES: [&str; 15] = [
    "",
    "30 fps, normal",
    "",
    "English",
    "",
    "PIN, 5 min",
    "SD 21 GB free",
    "From GPS",
    "English, 24 h, km",
    "Normal text",
    "Up to date",
    "HandOS 0.1.0",
    "2 paired",
    "",
    "Every night",
];

impl Default for Fake {
    fn default() -> Self {
        Self::new()
    }
}

impl Fake {
    /// Lets time pass for all that runs: timer, stopwatch, music, recording,
    /// call, and the wait after wrong PINs.
    pub fn pass(&mut self, tenths: u32) {
        let t = &mut self.tools;
        let seconds = (t.beat + tenths) / 10;
        t.beat = (t.beat + tenths) % 10;
        if t.watch.running {
            t.watch.tenths += tenths;
        }
        if t.timer.running {
            t.timer.left = t.timer.left.saturating_sub(seconds);
            t.timer.running = t.timer.left > 0;
        }
        self.vault.tries.wait = self.vault.tries.wait.saturating_sub(seconds);
        if let Some(t) = self.nav.trip.as_mut().filter(|t| !t.paused) {
            t.seconds += seconds;
        }
        if let Some(track) = self.media.track.as_mut().filter(|t| !t.paused) {
            track.at = (track.at + seconds).min(track.length);
        }
        if let Some(r) = self.media.recording.as_mut().filter(|r| !r.paused) {
            r.seconds += seconds;
        }
        if let Some(c) = &mut self.comms.call {
            c.seconds = Some(c.seconds.unwrap_or(0) + seconds);
        }
    }

    /// The map stops working, for [`Notice::Crashed`](crate::Notice::Crashed).
    pub fn fail(&mut self) {
        self.tools.crash = Some(Crash {
            damage: Damage::Closed,
            app: 7,
            saved: "Your track was saved up to 10:40.".into(),
            lines: [
                "map/tile.rs:214",
                "arena full: 1,572,864 B",
                "tile 14/8514/5504",
                "build 0.1.0+3f2a91c",
                "task maps  core 1",
                "saved as crash-0007",
            ]
            .map(Into::into),
        });
    }

    #[must_use]
    pub fn new() -> Self {
        let mut notes = [None; NOTES];
        for (slot, (text, changed, category, private)) in notes.iter_mut().zip(TEXTS) {
            let changed = Moment { day: 20_811 - 24 + changed.0, minute: changed.1 };
            // Its place among those of `pim`.
            let category = (category == "Workshop").then_some(1);
            *slot = Some(Note { text: text.into(), changed, category, private, trashed: None });
        }
        // At the end, as in the lists of `pim`.
        for (slot, (text, day, private)) in
            notes.iter_mut().rev().zip([("Old shopping list\nTape, eggs", 23, false), ("Draft of the letter", 9, true)])
        {
            let changed = Moment { day: 20_811 - 24 + day, minute: 1100 };
            let (text, category, trashed) = (text.into(), None, Some(changed));
            *slot = Some(Note { text, changed, category, private, trashed });
        }
        Self {
            words: &EN,
            now: DateTime { year: 2026, month: 12, day: 24, weekday: 3, hour: 10, minute: 41 },
            knows_time: true,
            started: 40,
            battery: Battery {
                percent: 72,
                charging: false,
                millivolts: 3910,
                milliamps: -8,
                hours_left: 124,
                measured: 24,
                left_mah: 1008,
                full_mah: 1400,
            },
            plugged: false,
            modem: false,
            card: true,
            card_space: Space { free: 21_000_000, all: 32_000_000 },
            bare: false,
            wifi: true,
            around: (NETWORKS.len(), true),
            portal: false,
            bluetooth: false,
            outer: Outer::START,
            mesh: true,
            no_mesh: false,
            gps: false,
            flags: [false, false, false, true],
            screen_light: true,
            light: 35,
            volume: 60,
            usb: UsbUse::default(),
            banner: None,
            action: None,
            alarm: DateTime { year: 2026, month: 12, day: 26, weekday: 5, hour: 7, minute: 0 },
            joined: (0, Str::new()),
            forgotten: [false; 5],
            snoozed: 0,
            typed: Str::new(),
            link: Link::Open,
            host: Str::new(),
            session: 0,
            beside: None,
            wide: false,
            snippets: core::array::from_fn(|i| {
                let all = ["tmux new -A -s main", "df -h", "tail -f logs/mesh.log", "sudo systemctl restart wx"];
                all.get(i).map(|l| (*l).into())
            }),
            trashed_snippet: None,
            large: false,
            scrolled: 0,
            marked: None,
            hosts: HOSTS.map(|h| h.map(form)),
            trashed_host: None,
            far: far::Far::new(),
            notes,
            pim: pim::Pim::new(),
            comms: comms::Comms::new(),
            tools: tools::Tools::new(),
            media: media::Media::new(),
            games: games::new(),
            vault: vault::Safe::new(),
            nav: nav::Nav::new(),
            rune: rune::Rune::new(),
            sync: sync::Sync::new(),
            copies: backup::Copies::new(),
            exchange: ExchangeState::Rest,
        }
    }

    /// The note's text, for tests.
    #[must_use]
    pub fn text_of(&self, id: u32) -> &str {
        self.notes.get(id as usize).and_then(Option::as_ref).map_or("", |n| n.text.as_str())
    }

    fn shown(&self) -> impl Iterator<Item = (usize, &Note)> {
        let shown = self.shown_category(Record::Note);
        let all = self.notes.iter().enumerate().filter_map(|(i, n)| Some((i, n.as_ref()?)));
        all.filter(move |(_, n)| n.trashed.is_none() && shown.is_none_or(|c| n.category == Some(c)))
    }

    fn note_mut(&mut self, id: u32) -> Option<&mut Note> {
        self.notes.get_mut(id as usize)?.as_mut()
    }

    /// Stores a note in a free place; when all are taken, over the last one.
    fn put(&mut self, n: Note) -> u32 {
        let i = self.notes.iter().position(Option::is_none).unwrap_or(NOTES - 1);
        self.notes[i] = Some(n);
        i as u32
    }
}

impl Device for Fake {
    fn words(&self) -> &'static Strings {
        self.words
    }
    fn set_words(&mut self, words: &'static Strings) {
        self.words = words;
    }
    fn now(&self) -> DateTime {
        self.now
    }
    fn knows_time(&self) -> bool {
        self.knows_time
    }
    fn version(&self) -> &str {
        "0.1.0"
    }
    fn build(&self) -> u32 {
        12
    }
    fn minutes_up(&self) -> u32 {
        3 * 1440 + 252
    }
    fn started(&self) -> u8 {
        self.started
    }
    fn built(&self, f: Feature) -> bool {
        !(self.bare || self.no_mesh && f == Feature::Pref(Pref::Region))
    }
    fn has(&self, p: Part) -> bool {
        match p {
            Part::Modem => self.modem,
            Part::Audio => !self.modem,
            Part::Music => !self.modem,
            Part::ScreenLight => self.screen_light,
            Part::KeyLight | Part::Motion => true,
            Part::Card => self.card,
        }
    }
    fn flag(&self, f: Flag) -> bool {
        self.flags[f as usize]
    }
    fn set_flag(&mut self, f: Flag, on: bool) {
        self.flags[f as usize] = on;
    }
    fn level(&self, l: Level) -> i32 {
        match l {
            Level::ScreenLight => self.light,
            Level::Volume => self.volume,
        }
    }
    fn set_level(&mut self, l: Level, v: i32) {
        match l {
            Level::ScreenLight => self.light = v,
            Level::Volume => self.volume = v,
        }
    }
    fn setting(&self, page: usize) -> Str<32> {
        match page {
            0 => match (self.wifi, self.mesh) {
                (true, true) => "Wi-Fi, mesh on".into(),
                (true, false) => "Wi-Fi on".into(),
                (false, true) => "Mesh on".into(),
                (false, false) => "Off".into(),
            },
            2 => text!("Volume {} %", self.volume),
            4 if self.on_usb() => text!("{} %, on USB", self.battery.percent),
            4 => text!("{} %, {} days left", self.battery.percent, self.battery.hours_left / 24),
            13 => match self.comms.vpn {
                Some(v) => self.words.vpn_ways[v.way as usize].into(),
                None => "Not set".into(),
            },
            i => PAGES.get(i).copied().unwrap_or("").into(),
        }
    }
    fn act(&mut self, a: Action) {
        self.action = Some(a);
    }
    fn set_usb(&mut self, u: UsbUse) {
        self.usb = u;
    }
    fn on_usb(&self) -> bool {
        self.plugged || self.battery.charging
    }
}

impl Power for Fake {
    fn battery(&self) -> Battery {
        self.battery
    }
    fn holding(&self, l: Load) -> Option<Holding> {
        let (on, by) = match l {
            Load::Processor => (true, "Wi-Fi"),
            Load::Wifi => (true, "Terminal, Messages"),
            Load::Mesh => (true, "Messages"),
            Load::Cellular if !self.modem => return None,
            Load::Cellular => (self.comms.modem != Modem::Off, "On by its switch alone"),
            Load::Bluetooth | Load::Gps | Load::Sound | Load::Card => (false, "At rest"),
        };
        Some(Holding { on, by: by.into() })
    }
    fn hour(&self, ago: usize) -> Option<Hour> {
        let i = CHARGE.iter().position(|c| c.0 <= ago).filter(|_| ago < Hour::MOST)?;
        let ((a, va), (b, vb)) = (CHARGE[i.saturating_sub(1)], CHARGE[i]);
        let (way, all) = ((ago - b) as i32, (a - b).max(1) as i32);
        let percent = (vb + ((va - vb) * way).div_euclid(all)) as u8;
        let on = WAS.iter().filter(|w| (w.2..=w.1).contains(&ago)).fold(0, |on, w| on | 1 << w.0 as u8);
        Some(Hour { percent, on })
    }
}

impl Radios for Fake {
    fn radio(&self, r: Radio) -> RadioState {
        let (name, on) = (NETWORKS.get(self.joined.0).map_or("On", |n| n.0), !self.flag(Flag::Aeroplane));
        let (on, short, detail) = match r {
            Radio::Mesh if self.no_mesh => return RadioState::default(),
            Radio::Wifi => (on && self.wifi, name, text!("{name} · 192.168.4.23")),
            Radio::Bluetooth => {
                let with = self.outer.list.iter().flatten().find(|k| k.connected);
                (on && self.bluetooth, "On", with.map_or("No keyboard paired", |k| &k.name).into())
            }
            Radio::Mesh => (on && self.mesh, "14 near", "MeshCore · 869.6 MHz · 14 nodes".into()),
            Radio::Gps => (on && self.gps, "On", "Fix, 9 satellites".into()),
            Radio::Cellular if !self.modem => {
                return RadioState { detail: "Not fitted (audio model)".into(), ..RadioState::default() };
            }
            Radio::Cellular => (on && self.comms.modem != Modem::Off, "LTE", "LTE · data off".into()),
        };
        let off = if r == Radio::Gps { "Off · last fix 09:12" } else { "Off" };
        RadioState {
            on: Some(on),
            short: if on { short } else { "Off" }.into(),
            detail: if on { detail } else { off.into() },
        }
    }
    fn set_radio(&mut self, r: Radio, on: bool) {
        match r {
            Radio::Wifi => self.wifi = on,
            Radio::Bluetooth => self.bluetooth = on,
            Radio::Mesh => self.mesh = on,
            Radio::Gps => self.gps = on,
            Radio::Cellular => self.comms.modem = if on { Modem::Ready } else { Modem::Off },
        }
    }
    fn networks(&self) -> usize {
        self.around.0
    }
    fn networks_known(&self) -> bool {
        self.around.1
    }
    fn network(&self, i: usize) -> Option<Network> {
        let (name, state, bars, locked) = *NETWORKS.get(i)?;
        let connected = i == self.joined.0;
        let saved = connected || state == "Saved" && !self.forgotten[i];
        let wants_sign_in = connected && self.portal;
        let state = match state {
            _ if wants_sign_in => "Wants a sign-in",
            _ if connected => "Connected",
            "Saved" if !saved => "WPA2",
            state => state,
        };
        Some(Network { name: name.into(), state: state.into(), bars, locked, connected, saved, wants_sign_in })
    }
    fn wifi_address(&self) -> Str<17> {
        "00:11:22:33:44:55".into()
    }
    fn join(&mut self, i: usize, password: &str) {
        self.joined = (i, password.into());
    }
    fn forget(&mut self, i: usize) {
        self.forgotten[i] = true;
        if self.joined.0 == i {
            self.joined = (usize::MAX, Str::new());
        }
    }
    fn keyboards(&self) -> usize {
        self.outer.list.iter().flatten().count()
    }
    fn keyboard(&self, i: usize) -> Option<Keyboard> {
        self.outer.list.iter().flatten().nth(i).copied()
    }
    fn keyboard_search(&self) -> Search {
        self.outer.search
    }
    fn look_for_keyboards(&mut self) {
        self.outer.search = Search::Looks;
        self.outer.found();
    }
    fn pair_keyboard(&mut self, id: u64) {
        let k = self.outer.list.iter().flatten().find(|k| k.id == id);
        self.outer.step = k.map(|k| (k.name, KeyboardStep::Calls));
        self.outer.search = Search::Done;
    }
    fn keyboard_step(&self) -> Option<(Str<32>, KeyboardStep)> {
        self.outer.step
    }
    fn trust_keyboard(&mut self) {
        self.outer.step.iter_mut().for_each(|s| s.1 = KeyboardStep::Calls);
        self.outer.trusted = true;
    }
    fn end_keyboard_step(&mut self) {
        self.outer.step = None;
    }
    fn forget_keyboard(&mut self, id: u64) {
        for k in &mut self.outer.list {
            k.take_if(|k| k.id == id);
        }
    }
}

/// Keyboards of the scenes.
pub struct Outer {
    pub list: [Option<Keyboard>; 4],
    pub search: Search,
    pub step: Option<(Str<32>, KeyboardStep)>,
    /// The owner said yes to one that cannot type a number.
    pub trusted: bool,
}

impl Outer {
    const START: Self = Self { list: [None; 4], search: Search::Never, step: None, trusted: false };

    fn add(&mut self, id: u64, name: &str, state: &str, bars: u8) {
        let paired = bars == 0;
        let again = false;
        let k = Keyboard {
            id,
            name: name.into(),
            state: state.into(),
            paired,
            again,
            connected: state == "Connected",
            bars,
        };
        if let Some(free) = self.list.iter_mut().find(|k| k.is_none()) {
            *free = Some(k);
        }
    }

    /// What is around.
    pub fn found(&mut self) {
        self.add(3, "Travel keys", "Not paired", 4);
        self.add(4, "Keyboard without a name", "Not paired", 2);
    }

    /// What was paired before.
    pub fn paired(&mut self) {
        (self.search, self.trusted) = (Search::Cannot, false);
        self.add(1, "Desk keyboard", "Connected", 0);
        self.add(2, "Folding keyboard", "Pair it again", 0);
    }
}

impl Notes for Fake {
    fn notes(&self) -> usize {
        self.shown().count()
    }
    fn note(&self, i: usize) -> Option<NoteHead> {
        self.note_head(self.shown().nth(i)?.0 as u32)
    }
    fn note_head(&self, id: u32) -> Option<NoteHead> {
        let n = self.notes.get(id as usize)?.as_ref()?;
        let (title, rest) = n.text.split_once('\n').unwrap_or((n.text.as_str(), ""));
        let mut preview = Str::new();
        for word in rest.split_whitespace() {
            preview.push_str(if preview.is_empty() { "" } else { " " });
            preview.push_str(word);
        }
        let hidden = n.private && !self.is_open(Lock::Notes);
        let title = if hidden { "" } else { title };
        Some(NoteHead {
            id,
            title: title.into(),
            preview: if hidden { Str::new() } else { preview },
            changed: n.changed,
            private: n.private,
            category: n.category.and_then(|i| self.category(Record::Note, i.into())).unwrap_or_default(),
        })
    }
    fn set_note_category(&mut self, id: u32, i: Option<u8>) {
        if let Some(n) = self.note_mut(id) {
            n.category = i;
        }
    }
    fn note_text(&mut self, id: u32) -> Option<&mut dyn TextBuf> {
        self.note_mut(id).map(|n| &mut n.text as &mut dyn TextBuf)
    }
    fn add_note(&mut self) -> u32 {
        let (text, category) = (Str::new(), self.shown_category(Record::Note));
        self.put(Note { text, changed: self.now.moment(), category, private: false, trashed: None })
    }
    fn copy_note(&mut self, id: u32) -> Option<u32> {
        let n = *self.note_mut(id)?;
        Some(self.put(n))
    }
    fn trash_note(&mut self, id: u32) {
        let now = self.now.moment();
        if let Some(n) = self.note_mut(id) {
            n.trashed = Some(now);
        }
    }
    fn restore_note(&mut self, id: u32) {
        if let Some(n) = self.note_mut(id) {
            n.trashed = None;
        }
    }
}

impl Finder for Fake {
    fn find(&self, what: &str, hit: &mut dyn FnMut(Hit)) {
        const ALL: [(Kind, u32, &str, &str); 7] = [
            (Kind::Contact, 7, "Ridge Repeater", "Mesh node · 4.2 km"),
            (Kind::Contact, 1, "Sam Bright", "Mesh · heard 2 min ago"),
            (Kind::Message, 0, "Ridge group", "Sam: on the ridge by noon"),
            (Kind::Event, 11, "Ridge walk", "Sat 26 Dec, 09:00"),
            (Kind::Event, 9, "Lunch with Priya", "Thu 24 Dec, 11:30"),
            (Kind::Place, 0, "Ridge Road", "1.1 km north-east"),
            (Kind::Place, 1, "Harbour", "2.0 km south"),
        ];
        for (kind, id, title, detail) in ALL.iter().filter(|h| !what.is_empty() && pim::starts(h.2, what)) {
            hit(Hit { kind: *kind, id: *id, title: (*title).into(), detail: (*detail).into() });
        }
    }
}

/// The picture of `51-terminal-wide`.
const HTOP: [&str; 14] = [
    "  CPU[||||||||                 21.4%]  Tasks: 48, 91 thr; 1 run",
    "  Mem[|||||||||||||||     312M/924M]  Load average: 0.08 0.05",
    "  Swp[|                    2M/100M]  Uptime: 12 days, 03:18:44",
    "",
    "  PID USER   PRI  NI  VIRT   RES S CPU% MEM%   TIME+  Command",
    " 1893 pi      20   0 41200 18024 S  6.0  1.9  1:04.12 meshlog",
    "  612 root    20   0 14220  6100 S  2.0  0.6  9:41.80 wpa_suppl",
    " 2207 pi      20   0  8120  3204 R  1.3  0.3  0:00.41 htop",
    "  701 root    20   0 28110  9020 S  0.7  1.0  4:12.03 python3 w",
    "  398 root    20   0 18330  7224 S  0.0  0.8  0:21.55 systemd-j",
    "  645 avahi   20   0  6110  2901 S  0.0  0.3  0:58.17 avahi-dae",
    "  731 root    20   0 12004  5510 S  0.0  0.6  0:01.92 sshd",
    " 2188 pi      20   0 12330  4412 S  0.0  0.5  0:00.08 sshd: pi@",
    "    1 root    20   0 33020  8100 S  0.0  0.9  0:14.36 init",
];
const HTOP_KEYS: [&str; 9] = ["Help", "Setup", "Search", "Filter", "Tree", "Sort", "Nice-", "Nice+", "Kill"];

fn draw_htop(c: &mut Canvas<'_>, y: i32) {
    for (i, line) in HTOP.iter().enumerate() {
        let y = y + 10 * i as i32;
        let end = line.len().min(64);
        c.text(0, y, &line[..end], &TERM5, Ink::Black);
        if i == 4 || i == 5 {
            c.invert(Rect::new(0, y - 1, 320, 10));
        }
    }
    let mut x = 0;
    for (i, word) in HTOP_KEYS.iter().enumerate() {
        x = c.text(x, 228, &text!("F{}", i + 1) as &Str<4>, &TERM5, Ink::Black);
        let w = 5 * word.len() as i32;
        c.fill(Rect::new(x, 226, w, 12), Ink::Black);
        x = c.text(x, 228, word, &TERM5, Ink::White);
    }
}

/// The packet's hosts: name, user, address, port, and how one logs in.
type Known = (&'static str, &'static str, &'static str, u16, &'static str);
const HOSTS: [Option<Known>; 8] = [
    Some(("attic", "pi", "192.168.4.10", 22, " · key “handos”")),
    Some(("build", "me", "build.example.org", 2222, "")),
    Some(("nas", "admin", "192.168.4.2", 22, " · password")),
    Some(("ridge-gw", "root", "10.8.0.5", 22, " · via attic")),
    None,
    None,
    None,
    None,
];

fn form((name, user, address, port, _): Known) -> HostForm {
    let key = (name == "attic").then_some(vault::FIRST_KEY);
    let command = Str::new();
    let via = (name == "ridge-gw").then_some(0);
    let (name, address, user) = (name.into(), address.into(), user.into());
    HostForm { name, address, port, user, key, command, old_is_fine: false, via, telnet: false }
}

impl Fake {
    /// Where host `i` of the list lies in `hosts`; the deleted one is not
    /// listed.
    fn host_place(&self, i: usize) -> usize {
        self.trashed_host.map_or(i, |t| i + usize::from(i >= t))
    }
}

impl Console for Fake {
    fn host(&self, i: usize) -> Option<Host> {
        if let Some(h) = self.host_form(i) {
            let at = self.host_place(i);
            let port: Str<8> = if h.port == 22 { Str::new() } else { text!(":{}", h.port) };
            let login = HOSTS.get(at).copied().flatten().map_or("", |h| h.4);
            let state = if h.name == "ridge-gw" { HostState::New } else { HostState::Known };
            return Some(Host { name: h.name, detail: text!("{}@{}{port}{login}", h.user, h.address), state });
        }
        let count = (0..).take_while(|i| self.host_form(*i).is_some()).count();
        let (name, detail) =
            *[("USB serial", "115200 8N1"), ("This device", "HandOS shell")].get(i.wrapping_sub(count))?;
        Some(Host { name: name.into(), detail: detail.into(), state: HostState::Plain })
    }
    fn host_form(&self, i: usize) -> Option<HostForm> {
        self.hosts.get(self.host_place(i)).copied().flatten()
    }
    fn host_id(&self, i: usize) -> Option<u8> {
        self.host_form(i).map(|_| self.host_place(i) as u8)
    }
    fn host_exchange(&self, i: usize) -> Option<Exchange> {
        match self.host_form(i)?.name.as_str() {
            "attic" => Some(Exchange::MlKem),
            "build" => Some(Exchange::X25519),
            "nas" => Some(Exchange::Sntrup),
            _ => None,
        }
    }
    fn set_host(&mut self, i: usize, h: &HostForm) -> bool {
        let at = self.host_place(i);
        self.hosts.get_mut(at).map(|to| *to = Some(*h)).is_some()
    }
    fn trash_host(&mut self, i: usize) {
        self.trashed_host = Some(i);
    }
    fn restore_host(&mut self) {
        self.trashed_host = None;
    }
    fn host_in_use(&self) -> Option<usize> {
        (0..8).find(|i| self.host_form(*i).is_some_and(|h| h.name == self.host))
    }
    fn reconnect(&mut self) {
        self.link = Link::Open;
    }
    fn mark_console(&mut self, x: i32, y: i32, begin: bool) {
        let start = self.marked.filter(|_| !begin).map_or((x, y), |m| m.0);
        self.marked = Some((start, (x, y)));
    }
    fn unmark_console(&mut self) {
        self.marked = None;
    }
    fn copy_console(&self, out: &mut dyn core::fmt::Write) {
        _ = out.write_str(if self.marked.is_some() { "marked" } else { "all" });
    }
    fn session(&self, k: usize) -> Option<SessionRow> {
        if k != self.session {
            return self.beside.map(|b| b.0);
        }
        let (host, is_live) = (self.host_in_use()?, !matches!(self.link, Link::Closed(_)));
        Some(SessionRow { host, name: self.host, files: self.is_for_files(), is_live })
    }
    fn session_in_use(&self) -> usize {
        self.session
    }
    fn use_session(&mut self, k: usize) {
        if k != self.session && k < SESSIONS {
            let beside = self.session(self.session).map(|r| (r, self.link));
            (self.host, self.link, self.far.for_files) = match core::mem::replace(&mut self.beside, beside) {
                Some((row, link)) => (row.name, link, row.files),
                None => (Str::new(), Link::Closed(Str::new()), false),
            };
            self.session = k;
        }
    }
    fn connect(&mut self, i: usize) -> bool {
        let Some(h) = self.host(i) else { return false };
        if self.session(self.session).is_some_and(|s| s.is_live) {
            if self.beside.is_some_and(|b| b.0.is_live) {
                return false;
            }
            self.use_session(1 - self.session);
        }
        self.host = h.name;
        self.far.is_shell();
        self.link = match h.state {
            HostState::New => {
                Link::NewKey { kind: "ED25519".into(), print: "q7Yw2mXc0PZ5tB9dLkVhR1sGf8uNa3JeTi6WoQx4EbK".into() }
            }
            _ if h.name == "build" && !self.host_form(i).is_some_and(|f| f.old_is_fine) => Link::OldExchange,
            _ if h.name == "nas" => Link::Password { again: false },
            _ => Link::Open,
        };
        true
    }
    fn link(&self) -> Link {
        self.link
    }
    fn trust_key(&mut self) {
        self.link = Link::Open;
    }
    fn replace_key(&mut self, typed: &str) -> bool {
        let same = matches!(&self.link, Link::ChangedKey { print, .. } if typed.len() == 6 && print.ends_with(typed));
        if same {
            self.link = Link::Open;
        }
        same
    }
    fn connect_anyway(&mut self, always: bool) {
        if always && let Some((i, h)) = self.host_in_use().and_then(|i| Some((i, self.host_form(i)?))) {
            self.set_host(i, &HostForm { old_is_fine: true, ..h });
        }
        self.link = Link::Open;
    }
    fn answer_host(&mut self, _: &str) {
        self.link = Link::Open;
    }
    fn disconnect(&mut self) {
        self.link = Link::Closed(Str::new());
    }
    fn name(&self) -> Str<32> {
        match self.link {
            Link::Open if self.wide => "pi@attic: htop".into(),
            Link::Open => "pi@attic".into(),
            _ => self.host.as_str().into(),
        }
    }
    fn set_wide(&mut self, wide: bool, large: bool) {
        (self.wide, self.large) = (wide, large);
    }
    fn set_columns(&mut self, i: usize) {
        self.set_pref(Pref::TermColumns, i as i32);
    }
    fn console_size(&self) -> (usize, usize) {
        match (self.wide, self.large, self.pref(Pref::TermColumns)) {
            (true, false, _) => (64, 27),
            (true, true, _) => (53, 18),
            (false, true, 0) => (30, 15),
            (false, _, i) => [(40, 21), (30, 15), (48, 31)][i as usize],
        }
    }
    fn snippet(&self, i: usize) -> Option<Snippet> {
        *self.snippets.get(i)?
    }
    fn set_snippet(&mut self, i: usize, line: &str) -> bool {
        self.snippets.get_mut(i).map(|to| *to = Some(line.into())).is_some()
    }
    fn trash_snippet(&mut self, i: usize) {
        self.trashed_snippet = self.snippets[i].take().map(|s| (i, s));
        self.snippets[i..].rotate_left(1);
    }
    fn restore_snippet(&mut self) {
        if let Some((i, s)) = self.trashed_snippet.take() {
            self.snippets[i..].rotate_right(1);
            self.snippets[i] = Some(s);
        }
    }
    fn draw_console(&self, c: &mut Canvas<'_>, y: i32) {
        if self.wide {
            return draw_htop(c, y + 2);
        }
        // With large letters the end of it, and no more than fits of a line.
        let (font, w, h, rows) = if self.large { (&TERM8, 8, 16, 15) } else { (&TERM6, 6, 12, CONSOLE.len()) };
        let hidden = CONSOLE.len().saturating_sub(rows);
        for (i, line) in CONSOLE.iter().enumerate().skip(hidden) {
            let y = y - h * hidden as i32;
            let cut = line.char_indices().nth(self.console_size().0).map_or(line.len(), |c| c.0);
            let end = c.quiet_text(0, y + h * i as i32, &line[..cut], font, Ink::Black);
            let last = i + 1 == CONSOLE.len();
            let text: Str<160> = hand_ui::text!("{line}{}", if last { self.typed.as_str() } else { "" });
            c.tell_line(Rect::new(0, y + h * i as i32, 240, h), &text, i as u64, last);
            if last {
                let end = c.quiet_text(end, y + h * i as i32, &self.typed, font, Ink::Black);
                c.fill(Rect::new(end, y + h * i as i32, w, h), Ink::Black);
            }
        }
    }
    fn paste_console(&mut self, text: &str) -> bool {
        self.typed.push_str(text);
        true
    }
    fn scroll_console(&mut self, rows: i32) {
        self.scrolled += rows;
    }
    fn type_key(&mut self, k: Key) {
        match k {
            Key::Char(c) => self.typed.push(c),
            Key::Backspace => {
                let end = self.typed.char_indices().next_back().map_or(0, |(i, _)| i);
                self.typed.splice(end..self.typed.len(), "");
            }
            Key::Enter => self.typed.clear(),
            _ => {}
        }
    }
}

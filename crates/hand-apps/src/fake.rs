//! A system that exists only in memory, with the invented data of the
//! design packet. For the simulator, the tests, and a first look on the
//! device before the real services exist.

use crate::services::*;
use hand_ui::{Key, Str, TextBuf, text};

/// A note and what the list needs to know about it.
#[derive(Clone, Copy)]
struct Note {
    text: Str<512>,
    changed: Str<12>,
    category: Str<24>,
    private: bool,
    trashed: bool,
}

const NOTES: usize = 12;

/// See the [module's](self) description. Fields are public so that a test
/// can put the system into any state.
pub struct Fake {
    pub now: DateTime,
    pub started: u8,
    pub battery: Battery,
    pub modem: bool,
    pub card: bool,
    pub unread: u32,
    pub wifi: bool,
    pub bluetooth: bool,
    pub mesh: bool,
    pub gps: bool,
    pub flags: [bool; 4],
    pub light: i32,
    pub volume: i32,
    pub usb: UsbUse,
    /// The last thing the system was asked to do.
    pub action: Option<Action>,
    /// The next alarm.
    pub alarm: DateTime,
    /// The network in use, and the password it was joined with.
    pub joined: (usize, Str<64>),
    pub snoozed: u16,
    /// What was typed into the terminal's last line.
    pub typed: Str<96>,
    notes: [Option<Note>; NOTES],
}

/// Title and text, time, category, private.
const TEXTS: [(&str, &str, &str, bool); 7] = [
    (
        "Antenna lengths\n\nQuarter wave, in air:\n  433 MHz   173 mm\n  868 MHz    86 mm\n  915 MHz    82 mm\n\n\
         Cut 3 % short, then trim.\nThe case detunes it: measure\nwith the lid on.\n\nAsk Sam for the analyser",
        "10:12",
        "Workshop",
        false,
    ),
    ("Shopping\nRice, limes, AA cells, solder", "Wed", "", false),
    ("Codes\nNot shown", "Tue", "", true),
    ("Hut rules\nBoots off, last out closes gas", "Mon", "", false),
    ("Ideas\nWeather log over mesh?", "19 Dec", "", false),
    ("Bike sizes\nTyre 40-622, chain 11 sp", "12 Dec", "", false),
    ("Reading list\nThe map that came to life", "4 Dec", "", false),
];

const NETWORKS: [(&str, &str, u8, bool); 5] = [
    ("Attic", "Saved", 4, true),
    ("Harbour Guest", "Open", 3, false),
    ("lindqvist-5", "Saved", 2, true),
    ("Printer 4F", "WPA2", 2, true),
    ("ridge-hut", "WPA3", 1, true),
];

/// Day from today, from, to, title, place, note.
const EVENTS: [(i32, u16, u16, &str, &str, &str); 6] = [
    (-2, 600, 660, "Dentist", "", ""),
    (0, 570, 630, "Stand-up call", "", ""),
    (0, 690, 780, "Lunch with Priya", "Café Lindqvist", "2 km"),
    (0, 840, 930, "Fix the gate antenna", "", "Bring the 868 MHz whip"),
    (2, 540, 900, "Ridge walk", "", "Meet at the pier"),
    (9, 600, 660, "Boiler service", "", ""),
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

/// The charge every two hours.
const HISTORY: [u8; 25] =
    [38, 34, 30, 28, 27, 26, 24, 22, 40, 62, 84, 98, 97, 95, 94, 93, 90, 88, 86, 85, 84, 82, 78, 74, 72];

const PAGES: [&str; 12] = [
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
];

impl Default for Fake {
    fn default() -> Self {
        Self::new()
    }
}

impl Fake {
    #[must_use]
    pub fn new() -> Self {
        let mut notes = [None; NOTES];
        for (slot, (text, changed, category, private)) in notes.iter_mut().zip(TEXTS) {
            let (changed, category) = (changed.into(), category.into());
            *slot = Some(Note { text: text.into(), changed, category, private, trashed: false });
        }
        Self {
            now: DateTime { year: 2026, month: 12, day: 24, weekday: 3, hour: 10, minute: 41 },
            started: 40,
            battery: Battery { percent: 72, charging: false, millivolts: 3910, milliamps: -8, hours_left: 124 },
            modem: false,
            card: false,
            unread: 3,
            wifi: true,
            bluetooth: false,
            mesh: true,
            gps: false,
            flags: [false, false, false, true],
            light: 35,
            volume: 60,
            usb: UsbUse::default(),
            action: None,
            alarm: DateTime { year: 2026, month: 12, day: 25, weekday: 4, hour: 7, minute: 0 },
            joined: (0, Str::new()),
            snoozed: 0,
            typed: Str::new(),
            notes,
        }
    }

    /// The note's text, for tests.
    #[must_use]
    pub fn text_of(&self, id: u32) -> &str {
        self.notes.get(id as usize).and_then(Option::as_ref).map_or("", |n| n.text.as_str())
    }

    fn shown(&self) -> impl Iterator<Item = (usize, &Note)> {
        self.notes.iter().enumerate().filter_map(|(i, n)| Some((i, n.as_ref()?))).filter(|(_, n)| !n.trashed)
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
    fn now(&self) -> DateTime {
        self.now
    }
    fn version(&self) -> &str {
        "0.1.0"
    }
    fn started(&self) -> u8 {
        self.started
    }
    fn has(&self, p: Part) -> bool {
        match p {
            Part::Modem => self.modem,
            Part::Audio => !self.modem,
            Part::ScreenLight => true,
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
            4 => text!("{} %, {} days left", self.battery.percent, self.battery.hours_left / 24),
            i => PAGES.get(i).copied().unwrap_or("").into(),
        }
    }
    fn act(&mut self, a: Action) {
        self.action = Some(a);
    }
    fn set_usb(&mut self, u: UsbUse) {
        self.usb = u;
    }
}

impl Power for Fake {
    fn battery(&self) -> Battery {
        self.battery
    }
    fn history(&self, out: &mut [u8]) -> usize {
        out.iter_mut().zip(HISTORY).map(|(o, v)| *o = v).count()
    }
}

impl Radios for Fake {
    fn radio(&self, r: Radio) -> RadioState {
        let (name, on) = (NETWORKS[self.joined.0.min(4)].0, !self.flag(Flag::Aeroplane));
        let (on, short, detail, share) = match r {
            Radio::Wifi => (on && self.wifi, name, text!("{name} · 192.168.4.23"), 31),
            Radio::Bluetooth => (on && self.bluetooth, "On", "On".into(), 0),
            Radio::Mesh => (on && self.mesh, "14 near", "MeshCore · 869.6 MHz · 14 nodes".into(), 52),
            Radio::Gps => (on && self.gps, "On", "Fix, 9 satellites".into(), 12),
            Radio::Cellular if !self.modem => {
                return RadioState { detail: "Not fitted (audio model)".into(), ..RadioState::default() };
            }
            Radio::Cellular => (on, "LTE", "LTE · data off".into(), 0),
        };
        let off = if r == Radio::Gps { "Off · last fix 09:12" } else { "Off" };
        RadioState {
            on: Some(on),
            short: if on { short } else { "Off" }.into(),
            detail: if on { detail } else { off.into() },
            share,
        }
    }
    fn set_radio(&mut self, r: Radio, on: bool) {
        match r {
            Radio::Wifi => self.wifi = on,
            Radio::Bluetooth => self.bluetooth = on,
            Radio::Mesh => self.mesh = on,
            Radio::Gps => self.gps = on,
            Radio::Cellular => {}
        }
    }
    fn networks(&self) -> usize {
        NETWORKS.len()
    }
    fn network(&self, i: usize) -> Option<Network> {
        let (name, state, bars, locked) = *NETWORKS.get(i)?;
        let connected = i == self.joined.0;
        let state = if connected { "Connected" } else { state };
        Some(Network { name: name.into(), state: state.into(), bars, locked, connected, saved: state == "Saved" })
    }
    fn join(&mut self, i: usize, password: &str) {
        self.joined = (i, password.into());
    }
}

impl Agenda for Fake {
    fn event(&self, days: i32, i: usize) -> Option<Event> {
        let (_, from, to, title, place, note) = *EVENTS.iter().filter(|e| e.0 == days).nth(i)?;
        Some(Event { title: title.into(), place: place.into(), note: note.into(), from, to })
    }
    fn alarm(&self) -> Option<Alarm> {
        Some(Alarm {
            at: self.alarm,
            title: "Ridge walk".into(),
            note: "Meet at the pier".into(),
            more: text!("{} %  ·  2 °C at the hut, 06:40", self.battery.percent),
        })
    }
    fn snooze(&mut self, minutes: u16) {
        self.snoozed = minutes;
    }
    fn stop_alarm(&mut self) {
        self.snoozed = 0;
    }
}

impl Inbox for Fake {
    fn unread(&self) -> u32 {
        self.unread
    }
    fn unread_from(&self) -> Str<48> {
        "Ridge group, Sam".into()
    }
}

impl Notes for Fake {
    fn notes(&self) -> usize {
        self.shown().count()
    }
    fn note(&self, i: usize) -> Option<NoteHead> {
        let (id, n) = self.shown().nth(i)?;
        let mut lines = n.text.lines().filter(|l| !l.is_empty());
        let title = if n.private { "" } else { lines.next().unwrap_or("") };
        // The packet's preview of the first note is its second paragraph in
        // short; a real one is the start of the text.
        let preview = if id == 0 { "Quarter wave at 868: 86 mm" } else { lines.next().unwrap_or("") };
        Some(NoteHead {
            id: id as u32,
            title: title.into(),
            preview: if n.private { "".into() } else { preview.into() },
            changed: n.changed,
            private: n.private,
            category: n.category,
        })
    }
    fn note_text(&mut self, id: u32) -> Option<&mut dyn TextBuf> {
        self.note_mut(id).map(|n| &mut n.text as &mut dyn TextBuf)
    }
    fn add_note(&mut self) -> u32 {
        let (text, category) = (Str::new(), Str::new());
        self.put(Note { text, changed: "now".into(), category, private: false, trashed: false })
    }
    fn copy_note(&mut self, id: u32) -> Option<u32> {
        let n = *self.note_mut(id)?;
        Some(self.put(n))
    }
    fn trash_note(&mut self, id: u32) {
        if let Some(n) = self.note_mut(id) {
            n.trashed = true;
        }
    }
    fn restore_note(&mut self, id: u32) {
        if let Some(n) = self.note_mut(id) {
            n.trashed = false;
        }
    }
}

impl Finder for Fake {
    fn find(&self, what: &str, hit: &mut dyn FnMut(Hit)) {
        const ALL: [(Kind, &str, &str); 7] = [
            (Kind::Contact, "Ridge Repeater", "Mesh node · 4.2 km"),
            (Kind::Contact, "Sam Bright", "Mesh · heard 2 min ago"),
            (Kind::Message, "Ridge group", "Sam: on the ridge by noon"),
            (Kind::Event, "Ridge walk", "Sat 26 Dec, 09:00"),
            (Kind::Event, "Lunch with Priya", "Thu 24 Dec, 11:30"),
            (Kind::Place, "Ridge Road", "1.1 km north-east"),
            (Kind::Place, "Harbour", "2.0 km south"),
        ];
        let begins = |title: &str| {
            title.split(' ').any(|w| {
                let mut w = w.chars().flat_map(char::to_lowercase);
                what.chars().flat_map(char::to_lowercase).all(|c| w.next() == Some(c))
            })
        };
        for (kind, title, detail) in ALL.iter().filter(|h| !what.is_empty() && begins(h.1)) {
            hit(Hit { kind: *kind, title: (*title).into(), detail: (*detail).into() });
        }
    }
}

impl Console for Fake {
    fn name(&self) -> Str<32> {
        "pi@attic".into()
    }
    fn line(&self, i: usize) -> Str<96> {
        let mut s: Str<96> = CONSOLE.get(i).copied().unwrap_or("").into();
        if i + 1 == CONSOLE.len() {
            s.push_str(&self.typed);
        }
        s
    }
    fn cursor(&self) -> (usize, usize) {
        (12 + self.typed.chars().count(), CONSOLE.len() - 1)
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

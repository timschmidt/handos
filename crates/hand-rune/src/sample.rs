//! An invented HandOS for tests and for the PC program: a few records, a
//! place, some addresses that answer. Nothing here is real, and nothing leaves
//! the PC.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::{format, vec::Vec};
use hand_rune_abi::bytes::Text;
use hand_rune_abi::calls::{Call, Permission, Permissions};
use hand_rune_abi::host::{Answer, Kind, Later, Origin, Pick, Record, Sentence, Services};
use hand_rune_abi::msg::{Compiled, Trouble};
use hand_rune_abi::page::Place;

/// 24 December 2026, 10:41, a Thursday.
pub const NOW: i64 = 1_798_108_860;
const DAY: i64 = 86_400;

/// A record that owns its texts, in the order of [`Record`]'s fields.
#[derive(Clone, Debug, Default)]
struct Owned {
    id: i64,
    texts: Vec<String>,
    /// Start and end, or due and priority.
    numbers: [i64; 2],
    done: bool,
}

impl Owned {
    fn of(r: &Record<'_>) -> Self {
        let own = |t: &[&str]| t.iter().map(|s| String::from(*s)).collect();
        match *r {
            Record::Event { id, title, start, end, place, note } => {
                Self { id, texts: own(&[title, place, note]), numbers: [start, end], done: false }
            }
            Record::Contact { id, name, phone, email, mesh, note } => {
                Self { id, texts: own(&[name, phone, email, mesh, note]), numbers: [0; 2], done: false }
            }
            Record::Task { id, title, done, due, priority, note } => {
                Self { id, texts: own(&[title, note]), numbers: [due.unwrap_or(0), priority], done }
            }
            Record::Note { id, title, text } => Self { id, texts: own(&[title, text]), numbers: [0; 2], done: false },
        }
    }

    fn record(&self, kind: Kind) -> Record<'_> {
        let (id, t, [a, b]) = (self.id, |i: usize| self.texts[i].as_str(), self.numbers);
        match kind {
            Kind::Event => Record::Event { id, title: t(0), start: a, end: b, place: t(1), note: t(2) },
            Kind::Contact => Record::Contact { id, name: t(0), phone: t(1), email: t(2), mesh: t(3), note: t(4) },
            Kind::Task => Record::Task {
                id,
                title: t(0),
                done: self.done,
                due: Some(a).filter(|d| *d != 0),
                priority: b,
                note: t(1),
            },
            Kind::Note => Record::Note { id, title: t(0), text: t(1) },
        }
    }
}

/// What a program reported.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Report {
    pub trouble: Trouble,
    pub line: u32,
    pub column: u32,
    pub length: u32,
    pub file: String,
    pub text: String,
    pub trace: String,
}

/// An answer on its way.
#[derive(Clone, Debug)]
enum Reply {
    Cancelled,
    Done,
    File,
    Folder,
    Read,
    Here,
    Recorded,
    Fetched(u16, String),
    Failed(&'static str),
}

/// The invented HandOS.
#[derive(Clone, Debug)]
pub struct Hand {
    records: [Vec<Owned>; 4],
    pub files: BTreeMap<String, Vec<u8>>,
    /// Decisions of the owner, by permission and host.
    pub decided: BTreeMap<(u8, String), bool>,
    replies: Vec<(u32, Reply)>,
    /// What this HandOS does not have.
    pub cannot: Vec<Call>,
    /// Answers wait until this is true.
    pub answers: bool,
    /// Everything that the app did to the outside, one line each.
    pub log: Vec<String>,
    pub printed: String,
    /// Which lines of the program printed the lines of it.
    pub print_lines: Vec<u32>,
    pub problems: Vec<Report>,
    pub compiled: Option<Compiled>,
    pub state: Vec<u8>,
    pub place: Option<Place>,
    /// Addresses and what they answer.
    pub web: BTreeMap<String, String>,
    /// What the owner chooses when an app opens a file.
    pub file: (String, String),
    clip: Option<String>,
}

fn list(kind: Kind) -> usize {
    match kind {
        Kind::Event => 0,
        Kind::Contact => 1,
        Kind::Task => 2,
        Kind::Note => 3,
    }
}

impl Default for Hand {
    fn default() -> Self {
        let today = NOW - NOW % DAY;
        let records: [&[Record<'_>]; 4] = [
            &[
                Record::Event {
                    id: 1,
                    title: "Tree walk",
                    start: today + 14 * 3600,
                    end: today + 16 * 3600,
                    place: "North gate",
                    note: "",
                },
                Record::Event {
                    id: 2,
                    title: "Dinner",
                    start: today + DAY + 18 * 3600,
                    end: today + DAY + 21 * 3600,
                    place: "",
                    note: "Bring bread",
                },
            ],
            &[
                Record::Contact {
                    id: 1,
                    name: "Ash Example",
                    phone: "+1 202 555 0101",
                    email: "ash@example.org",
                    mesh: "",
                    note: "",
                },
                Record::Contact {
                    id: 2,
                    name: "Birch Sample",
                    phone: "+1 202 555 0102",
                    email: "",
                    mesh: "birch",
                    note: "Trees",
                },
            ],
            &[
                Record::Task { id: 1, title: "Buy tea", done: false, due: Some(today / DAY), priority: 2, note: "" },
                Record::Task { id: 2, title: "Water plants", done: true, due: None, priority: 0, note: "" },
            ],
            &[
                Record::Note { id: 1, title: "Tea", text: "Four minutes, not five." },
                // Private.
                Record::Note { id: 2, title: "Secret", text: "The gift is in the shed." },
            ],
        ];
        let web = [
            ("https://example.org/hello.txt", "hello"),
            ("https://example.org/tree", r#"{"name":"Ash","height":12.5}"#),
            ("https://example.org/log", ""),
            ("https://example.org/list.json", r#"[1,2,3]"#),
            (
                "https://weather.example.org/v1/forecast",
                r#"{"current":{"temperature_2m":4.6,"weather_code":61,"wind_speed_10m":13.0},"daily":{
                "time":["2026-12-24","2026-12-25","2026-12-26","2026-12-27"],
                "weather_code":[61,3,71,0],"temperature_2m_max":[6.1,4.0,0.4,2.2],
                "temperature_2m_min":[1.2,-0.6,-4.8,-6.0]}}"#,
            ),
        ];
        Self {
            records: records.map(|r| r.iter().map(Owned::of).collect()),
            files: BTreeMap::new(),
            decided: BTreeMap::new(),
            replies: Vec::new(),
            cannot: Vec::new(),
            answers: true,
            log: Vec::new(),
            printed: String::new(),
            print_lines: Vec::new(),
            problems: Vec::new(),
            compiled: None,
            state: Vec::new(),
            place: Place::from_degrees(38.8895, -77.0353),
            web: web.map(|(a, b)| (a.into(), b.into())).into(),
            file: ("list.txt".into(), "Ash\nBirch\n".into()),
            clip: Some("Copied text".into()),
        }
    }
}

impl Hand {
    /// With every permission given.
    #[must_use]
    pub fn trusting() -> Self {
        let mut h = Self::default();
        for p in Permission::ALL.into_iter().filter(|p| *p != Permission::Private) {
            h.decided.insert((p as u8, String::new()), true);
        }
        for host in ["example.org", "api.open-meteo.com"] {
            h.decided.insert((Permission::Http as u8, host.into()), true);
        }
        h
    }

    /// Gives an answer that is due to `send`, which says whether it took it.
    pub fn deliver(&mut self, mut send: impl FnMut(u32, Answer<'_>) -> bool) -> bool {
        if !self.answers || self.replies.is_empty() {
            return false;
        }
        let (number, reply) = self.replies[0].clone();
        let answer = match &reply {
            Reply::Cancelled => Answer::Cancelled,
            Reply::Done => Answer::Done,
            Reply::File => Answer::File { name: &self.file.0, text: &self.file.1 },
            Reply::Folder => Answer::Folder { name: "Trees", files: &self.file.0 },
            Reply::Read => Answer::Text(&self.file.1),
            Reply::Here => match self.place {
                Some(p) => Answer::Place(p),
                None => Answer::Failed("No satellites are in sight"),
            },
            Reply::Recorded => Answer::Text("rec-1.wav"),
            Reply::Fetched(status, text) => Answer::Fetched { status: *status, text },
            Reply::Failed(why) => Answer::Failed(why),
        };
        let sent = send(number, answer);
        if sent {
            self.replies.remove(0);
        }
        sent
    }

    /// All permissions: what an app may ask for if its file does not say.
    #[must_use]
    pub fn all() -> Permissions {
        Permission::ALL.into_iter().fold(Permissions::default(), Permissions::with)
    }
}

const FULL: usize = 256 * 1024;

impl Services for Hand {
    fn can(&self, call: Call) -> bool {
        !self.cannot.contains(&call)
    }

    fn begins(&mut self, origin: Origin) {
        self.log.push(format!("begins {origin:?}"));
        if origin == Origin::Foreign {
            self.clip = None;
        }
    }

    fn ended(&mut self, origin: Origin) {
        self.log.push(format!("ended {origin:?}"));
        if origin == Origin::Foreign {
            self.clip = None;
        }
    }

    fn allowed(&self, p: Permission, what: &str) -> Option<bool> {
        self.decided.get(&(p as u8, what.into())).copied()
    }

    fn allow(&mut self, p: Permission, what: &str, yes: bool) {
        self.decided.insert((p as u8, what.into()), yes);
    }

    fn records(
        &self,
        kind: Kind,
        pick: Pick<'_>,
        private: bool,
        from: usize,
        put: &mut dyn FnMut(&Record<'_>) -> bool,
    ) {
        let fits = |r: &&Owned| match pick {
            Pick::All => true,
            Pick::Id(id) => r.id == id,
            Pick::Find(t) => r.texts.iter().any(|s| s.to_lowercase().contains(&t.to_lowercase())),
            Pick::Day(d) => r.numbers[0].div_euclid(DAY) <= d && d <= r.numbers[1].div_euclid(DAY),
        };
        let open = |r: &&Owned| private || !r.texts[0].starts_with("Secret");
        for r in self.records[list(kind)].iter().filter(open).filter(fits).skip(from) {
            if !put(&r.record(kind)) {
                break;
            }
        }
    }

    fn add(&mut self, r: &Record<'_>) -> Result<i64, Sentence> {
        let kind = kind_of(r);
        let mut new = Owned::of(r);
        if new.texts[0].is_empty() {
            return Err("A record needs a title or a name".into());
        }
        let all = &mut self.records[list(kind)];
        new.id = all.iter().map(|r| r.id).max().unwrap_or(0) + 1;
        let id = new.id;
        self.log.push(format!("add {kind:?} {}", new.texts[0]));
        all.push(new);
        Ok(id)
    }

    fn change(&mut self, r: &Record<'_>) -> Result<(), Sentence> {
        let new = Owned::of(r);
        let old = self.records[list(kind_of(r))].iter_mut().find(|o| o.id == new.id);
        *old.ok_or("There is no such record")? = new;
        self.log.push(format!("change {:?}", kind_of(r)));
        Ok(())
    }

    fn remove(&mut self, kind: Kind, id: i64) -> Result<(), Sentence> {
        let all = &mut self.records[list(kind)];
        let i = all.iter().position(|r| r.id == id).ok_or("There is no such record")?;
        all.remove(i);
        self.log.push(format!("remove {kind:?} {id}"));
        Ok(())
    }

    fn load(&self, name: &str, put: &mut dyn FnMut(&[u8])) {
        if let Some(f) = self.files.get(name) {
            put(f);
        }
    }

    fn store(&mut self, name: &str, data: &[u8]) -> Result<(), Sentence> {
        let rest: usize = self.files.iter().filter(|f| f.0 != name).map(|f| f.1.len()).sum();
        if rest + data.len() > FULL {
            return Err("The folder of this app is full".into());
        }
        self.files.insert(name.into(), data.into());
        Ok(())
    }

    fn forget(&mut self, name: &str) {
        self.files.remove(name);
    }

    fn names(&self, put: &mut dyn FnMut(&str)) {
        self.files.keys().for_each(|n| put(n));
    }

    fn date(&self, day: i64) -> Text<32> {
        let (_, month, d) = crate::api::date(day);
        let week = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][(day + 3).rem_euclid(7) as usize];
        let months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        format!("{week} {d} {}", months[(month - 1) as usize]).as_str().into()
    }

    fn alarm(&mut self, time: i64, text: &str) -> Result<(), Sentence> {
        self.log.push(format!("alarm {} {text}", time - NOW));
        Ok(())
    }

    fn cancel_alarms(&mut self) {
        self.log.push("cancel".into());
    }

    fn wake(&mut self, time: i64) -> Result<(), Sentence> {
        self.log.push(format!("wake {}", time - NOW));
        Ok(())
    }

    fn last_place(&self) -> Option<Place> {
        self.place
    }

    fn show_place(&mut self, p: Place, text: &str) {
        self.log.push(format!("show {:?} {text}", p.degrees()));
    }

    fn motion(&self) -> Option<[i32; 3]> {
        Some([2, -1, 100])
    }

    fn steps(&self) -> i64 {
        4021
    }

    fn battery(&self) -> i64 {
        82
    }

    fn has(&self, part: &str) -> Option<bool> {
        match part {
            "gps" | "motion" | "lora" => Some(true),
            "sound" | "modem" => Some(false),
            _ => None,
        }
    }

    fn buzz(&mut self, times: &[u16]) {
        self.log.push(format!("buzz {times:?}"));
    }

    fn beep(&mut self, hertz: u16, ms: u16) {
        self.log.push(format!("beep {hertz} {ms}"));
    }

    fn play(&mut self, name: &str) -> Result<(), Sentence> {
        self.log.push(format!("play {name}"));
        Ok(())
    }

    fn clip(&self, put: &mut dyn FnMut(&str)) {
        if let Some(c) = &self.clip {
            put(c);
        }
    }

    fn set_clip(&mut self, text: &str) {
        self.clip = Some(text.into());
    }

    fn banner(&mut self, text: &str) {
        self.log.push(format!("banner {text}"));
    }

    fn badge(&mut self, n: u16) {
        self.log.push(format!("badge {n}"));
    }

    fn open_app(&mut self, name: &str) -> bool {
        self.log.push(format!("open {name}"));
        !name.is_empty() && name != "Nowhere"
    }

    fn begin(&mut self, number: u32, what: Later<'_>) {
        self.log.push(format!("begin {what:?}"));
        let reply = match what {
            Later::OpenFile => Reply::File,
            Later::OpenFolder => Reply::Folder,
            Later::ReadFile { name } if name == self.file.0 => Reply::Read,
            Later::ReadFile { .. } => Reply::Failed("There is no such file in the folder"),
            Later::SaveFile { .. } => Reply::Done,
            Later::Position => Reply::Here,
            Later::Record { .. } => Reply::Recorded,
            Later::Fetch { url, .. } => {
                let address = url.split('?').next().unwrap_or(url);
                if address.contains("offline") {
                    Reply::Failed("There is no network")
                } else {
                    match self.web.get(address) {
                        Some(text) => Reply::Fetched(200, text.clone()),
                        None => Reply::Fetched(404, "not here".into()),
                    }
                }
            }
            Later::WriteMessage { to, .. } => {
                if to.is_empty() {
                    Reply::Cancelled
                } else {
                    Reply::Done
                }
            }
        };
        self.replies.push((number, reply));
    }

    fn printed(&mut self, line: u32, text: &str) {
        self.print_lines.push(line);
        self.printed.push_str(text);
        self.printed.push('\n');
    }

    fn problem(&mut self, p: &hand_rune_abi::msg::Problem<'_>) {
        self.problems.push(Report {
            trouble: p.trouble,
            line: p.line,
            column: p.column,
            length: p.length,
            file: p.file.into(),
            text: p.text.into(),
            trace: p.trace.into(),
        });
    }

    fn compiled(&mut self, c: &Compiled) {
        self.compiled = Some(*c);
    }

    fn keep(&mut self, state: &[u8]) {
        self.state = state.into();
    }
}

fn kind_of(r: &Record<'_>) -> Kind {
    match r {
        Record::Event { .. } => Kind::Event,
        Record::Contact { .. } => Kind::Contact,
        Record::Task { .. } => Kind::Task,
        Record::Note { .. } => Kind::Note,
    }
}

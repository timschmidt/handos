//! Calendar, contacts and tasks, after `design/tools/story.py`.

use super::Fake;
use crate::services::*;
use hand_ui::{Str, TextBuf, text};

/// 24 December 2026.
const TODAY: Day = 20_811;
const EVENTS: usize = 20;
const CONTACTS: usize = 16;
const TASKS: usize = 14;

#[derive(Clone, Copy, Default)]
struct EventRecord {
    title: Str<48>,
    place: Str<48>,
    notes: Str<256>,
    times: Times,
    category: Option<u8>,
    trashed: Option<Moment>,
    /// Days without it, and how many.
    except: [Day; 4],
    left_out: usize,
    private: bool,
}

impl EventRecord {
    fn is_on(&self, day: Day) -> bool {
        let first = self.times.day;
        let gone = day - first;
        if gone < 0 {
            return false;
        }
        if self.except[..self.left_out].contains(&day) {
            return false;
        }
        match self.times.repeat.cycle() {
            None => gone == 0,
            Some(c) => match c.until {
                Until::Never => fits(&c, first, day),
                Until::Day(last) => day <= last && fits(&c, first, day),
                Until::Times(n) => {
                    fits(&c, first, day) && (first..day).filter(|d| fits(&c, first, *d)).count() < n.into()
                }
            },
        }
    }
}

/// Whether what began on `first` is on `day`, if it never ends.
fn fits(c: &Cycle, first: Day, day: Day) -> bool {
    let at = |d| DateTime::at(Moment { day: d, minute: 0 });
    let (a, b) = (at(first), at(day));
    let months = (i32::from(b.year) - i32::from(a.year)) * 12 + i32::from(b.month) - i32::from(a.month);
    let monday = |d: Day| d - Day::from(weekday(d));
    let (units, on) = match c.unit {
        Unit::Day => (day - first, true),
        Unit::Week => ((monday(day) - monday(first)) / 7, c.on(first) >> weekday(day) & 1 != 0),
        Unit::Month | Unit::Year => {
            let (n, last) = place_in_month(day);
            let on = match c.spot {
                Spot::Date => a.day == b.day,
                Spot::Nth => weekday(first) == weekday(day) && n == place_in_month(first).0,
                Spot::Last => weekday(first) == weekday(day) && last,
            };
            if c.unit == Unit::Month { (months, on) } else { (months / 12, on && a.month == b.month) }
        }
    };
    on && units % Day::from(c.every.max(1)) == 0
}

#[derive(Clone, Copy, Default)]
struct ContactRecord {
    given: Str<32>,
    family: Str<32>,
    company: Str<48>,
    mobile: Str<24>,
    email: Str<48>,
    mesh: Str<32>,
    notes: Str<128>,
    more: Contact,
    trashed: Option<Moment>,
    private: bool,
}

impl ContactRecord {
    fn sort_name(&self) -> Str<48> {
        match (self.family.is_empty(), self.given.is_empty()) {
            (true, true) => self.company,
            (true, false) => self.given.as_str().into(),
            (false, true) => self.family.as_str().into(),
            (false, false) => text!("{}, {}", self.family, self.given),
        }
    }
}

#[derive(Clone, Copy, Default)]
struct TaskRecord {
    title: Str<64>,
    notes: Str<256>,
    task: Task,
    trashed: Option<Moment>,
}

pub struct Pim {
    events: [Option<EventRecord>; EVENTS],
    contacts: [Option<ContactRecord>; CONTACTS],
    tasks: [Option<TaskRecord>; TASKS],
    look_up: Str<32>,
    names: [[Str<24>; CATEGORIES]; 4],
    shown: [Option<u8>; 4],
    show_done: bool,
    /// Something in the trash that comes back only while the private notes are
    /// open.
    pub sealed: Option<u32>,
    code: [u8; hand_qr::ROOM],
    pub no_card: bool,
}

/// Day in December, from, to, title, place, notes, repeat.
const STORY: [(i32, u16, u16, &str, &str, &str, Repeat); 13] = [
    (3, 570, 630, "Stand-up call", "", "", Repeat::Weekly),
    (2, 840, 900, "Pick up the parcel", "Station", "", Repeat::Never),
    (4, 1110, 1200, "Climbing hall", "", "", Repeat::Fortnightly),
    (7, 720, 780, "Team lunch", "", "", Repeat::Never),
    (9, 540, 570, "Eye test", "", "", Repeat::Never),
    (10, 1170, 1320, "Concert", "Harbour hall", "", Repeat::Never),
    (14, 480, 750, "Boiler service", "", "", Repeat::Never),
    (16, 780, 810, "Call the bank", "", "", Repeat::Never),
    (22, 600, 660, "Dentist", "", "", Repeat::Never),
    (
        24,
        690,
        780,
        "Lunch with Priya",
        "Café Lindqvist",
        "Has the spare battery. Ask about the hut key.",
        Repeat::Never,
    ),
    (24, 840, 930, "Fix the gate antenna", "", "Bring the 868 MHz whip", Repeat::Never),
    (26, 540, 900, "Ridge walk", "", "Meet at the pier", Repeat::Never),
    (29, 900, 960, "Return the rope", "", "", Repeat::Never),
];

/// Given, family, company, mobile, email, mesh, notes, chat, heard.
type Person = (&'static str, &'static str, &'static str, &'static str, &'static str, &'static str, &'static str);
type Known = (Person, Option<u32>, Option<(u32, u8)>);
const PEOPLE: [Known; 12] = [
    (("Jonas", "Amsel", "", "+49 555 0142", "", "", ""), None, None),
    (("Sam", "Bright", "", "+44 555 0127", "", "5c70 1e88 d2a4", ""), Some(1), Some((2, 2))),
    (("", "", "Café Lindqvist", "+46 555 0118", "", "", ""), None, None),
    (("Marina", "Costa", "", "", "marina@example.org", "", ""), Some(5), None),
    (
        (
            "Priya",
            "Devi",
            "Lindqvist Instruments",
            "+44 555 0163",
            "priya@example.org",
            "a41f 09c2 77be",
            "Has the spare 18650s.",
        ),
        Some(2),
        Some((6, 2)),
    ),
    (("Hut warden", "", "", "+47 555 0177", "", "", ""), None, None),
    (("Chidi", "Okafor", "", "+44 555 0190", "", "", ""), Some(4), None),
    (("Ridge Repeater", "", "4.2 km", "", "", "", ""), None, Some((1, 0))),
    (("Yui", "Tanaka", "", "", "yui@example.net", "", ""), None, None),
    (("Ada", "Verne", "", "+33 555 0111", "", "", ""), None, None),
    (("Workshop", "", "", "+44 555 0104", "", "", ""), None, None),
    (("Leo", "Young", "", "", "leo@example.org", "", ""), None, None),
];

/// Title, day in December, priority, done.
const TO_DO: [(&str, i32, u8, bool); 8] = [
    ("Charge the head torch", 24, 1, false),
    ("Reply to Marina", 24, 2, false),
    ("Order SMA adapters", 23, 2, true),
    ("Renew library card", 21, 1, false),
    ("Update repeater firmware", 28, 2, false),
    ("Map: download the ridge", 28, 3, false),
    ("Clean the bike chain", 0, 3, false),
    ("Back up the card", 23, 3, true),
];

const FIRST: [&[&str]; 4] =
    [&["Home", "Work"], &["Friends", "Family", "Work"], &["Home", "Workshop"], &["Home", "Workshop"]];

impl Pim {
    pub fn new() -> Self {
        let mut p = Self {
            events: [None; EVENTS],
            contacts: [None; CONTACTS],
            tasks: [None; TASKS],
            look_up: Str::new(),
            names: FIRST.map(|n| core::array::from_fn(|i| n.get(i).copied().unwrap_or("").into())),
            shown: [None; 4],
            show_done: true,
            sealed: None,
            code: [0; hand_qr::ROOM],
            no_card: false,
        };
        for (slot, (day, from, to, title, place, notes, repeat)) in p.events.iter_mut().zip(STORY) {
            let alarms = (title == "Lunch with Priya").then_some(15).into_iter().collect();
            let times = Times { day: TODAY - 24 + day, from, to, all_day: false, repeat, alarms };
            let (title, place, notes) = (title.into(), place.into(), notes.into());
            *slot = Some(EventRecord { title, place, notes, times, ..EventRecord::default() });
        }
        for (slot, (n, chat, heard)) in p.contacts.iter_mut().zip(PEOPLE) {
            let friend = n.1 == "Devi" || n.1 == "Bright";
            let birthday = (n.1 == "Devi").then_some((3, 3));
            *slot = Some(ContactRecord {
                given: n.0.into(),
                family: n.1.into(),
                company: n.2.into(),
                mobile: n.3.into(),
                email: n.4.into(),
                mesh: n.5.into(),
                notes: n.6.into(),
                more: Contact {
                    chat,
                    heard,
                    birthday,
                    star: friend,
                    category: friend.then_some(0),
                    ..Contact::default()
                },
                trashed: None,
                private: false,
            });
        }
        for (slot, (title, day, priority, done)) in p.tasks.iter_mut().zip(TO_DO) {
            let due = (day > 0).then_some(TODAY - 24 + day);
            let reply = title == "Reply to Marina";
            let notes = if reply { "Say yes to the photos, and ask for the big ones." } else { "" };
            let category = reply.then_some(0);
            let task = Task { due, priority, done, category, ..Task::default() };
            *slot = Some(TaskRecord { title: title.into(), notes: notes.into(), task, trashed: None });
        }
        // At the end, so that what is new gets the numbers it always had.
        let thrown = |day, minute| Some(Moment { day: TODAY - 24 + day, minute });
        p.events[EVENTS - 1] = Some(EventRecord {
            title: "Team photo".into(),
            times: Times { day: TODAY - 9, from: 600, to: 660, ..Times::default() },
            trashed: thrown(14, 545),
            ..EventRecord::default()
        });
        p.contacts[CONTACTS - 1] =
            Some(ContactRecord { given: "Van rental".into(), trashed: thrown(21, 1010), ..ContactRecord::default() });
        p.tasks[TASKS - 1] =
            Some(TaskRecord { title: "Return the drill".into(), trashed: thrown(1, 1190), ..TaskRecord::default() });
        p
    }

    fn event_mut(&mut self, id: u32) -> Option<&mut EventRecord> {
        self.events.get_mut(id as usize)?.as_mut()
    }
    fn contact_mut(&mut self, id: u32) -> Option<&mut ContactRecord> {
        self.contacts.get_mut(id as usize)?.as_mut()
    }
    fn task_mut(&mut self, id: u32) -> Option<&mut TaskRecord> {
        self.tasks.get_mut(id as usize)?.as_mut()
    }

    /// `open`: with those that are private.
    fn on(&self, day: Day, open: bool) -> impl Iterator<Item = (usize, &EventRecord)> {
        let all = self.events.iter().enumerate().filter_map(|(i, e)| Some((i, e.as_ref()?)));
        let shown = self.shown[Record::Event as usize];
        let fits = move |e: &EventRecord| shown.is_none_or(|k| e.category == Some(k));
        all.filter(move |(_, e)| e.trashed.is_none() && (open || !e.private) && e.is_on(day) && fits(e))
    }

    /// The `i`th by name of those that fit the look-up.
    fn nth_contact(&self, i: usize) -> Option<(usize, &ContactRecord)> {
        let fits = |c: &&ContactRecord| {
            let shown = self.shown[Record::Contact as usize];
            c.trashed.is_none()
                && shown.is_none_or(|k| c.more.category == Some(k))
                && starts(&c.sort_name(), &self.look_up)
        };
        let all = || self.contacts.iter().enumerate().filter_map(|(i, c)| Some((i, c.as_ref().filter(fits)?)));
        let rank = |(k, c): (usize, &ContactRecord)| {
            all().filter(|(j, d)| (d.sort_name().as_str(), *j) < (c.sort_name().as_str(), k)).count()
        };
        all().find(|c| rank(*c) == i)
    }

    fn shown_tasks(&self) -> impl Iterator<Item = (usize, &TaskRecord)> {
        let shown = self.shown[Record::Task as usize];
        let all = self.tasks.iter().enumerate().filter_map(|(i, t)| Some((i, t.as_ref()?)));
        all.filter(move |(_, t)| {
            t.trashed.is_none() && (self.show_done || !t.task.done) && shown.is_none_or(|k| t.task.category == Some(k))
        })
    }
}

/// Whether a word of `text` starts with `what`, without regard to case.
pub(super) fn starts(text: &str, what: &str) -> bool {
    what.is_empty()
        || text.split([' ', ',']).any(|w| {
            let mut w = w.chars().flat_map(char::to_lowercase);
            what.chars().flat_map(char::to_lowercase).all(|c| w.next() == Some(c))
        })
}

fn free<T>(all: &mut [Option<T>], new: T) -> u32 {
    let i = all.iter().position(Option::is_none).unwrap_or(all.len() - 1);
    all[i] = Some(new);
    i as u32
}

impl Records for Fake {
    fn add(&mut self, what: Record, at: Moment) -> u32 {
        let p = &mut self.pim;
        match what {
            Record::Event => {
                let times = Times { day: at.day, from: at.minute, to: at.minute + 60, ..Times::default() };
                let category = p.shown[what as usize];
                free(&mut p.events, EventRecord { times, category, ..EventRecord::default() })
            }
            Record::Contact => free(&mut p.contacts, ContactRecord::default()),
            Record::Task => {
                let category = p.shown[Record::Task as usize];
                free(&mut p.tasks, TaskRecord { task: Task { category, ..Task::default() }, ..TaskRecord::default() })
            }
            Record::Note => self.add_note(),
        }
    }
    fn trash(&mut self, what: Record, id: u32) {
        match what {
            Record::Note => self.trash_note(id),
            _ => self.pim.set_trashed(what, id, Some(self.now.moment())),
        }
    }
    fn restore(&mut self, what: Record, id: u32) -> bool {
        if self.pim.sealed == Some(id) && !self.is_open(Lock::Notes) {
            return false;
        }
        match what {
            Record::Note => self.restore_note(id),
            _ => self.pim.set_trashed(what, id, None),
        }
        true
    }
    /// Only the real store has too few places for them.
    fn drop_blank(&mut self, _: u32) -> bool {
        false
    }
    fn text(&mut self, f: Field, id: u32) -> Option<&mut dyn TextBuf> {
        if self.is_shut(kind_of(f), id) {
            return None;
        }
        let p = &mut self.pim;
        Some(match f {
            Field::EventTitle => &mut p.event_mut(id)?.title,
            Field::EventPlace => &mut p.event_mut(id)?.place,
            Field::EventNotes => &mut p.event_mut(id)?.notes,
            Field::TaskTitle => &mut p.task_mut(id)?.title,
            Field::TaskNotes => &mut p.task_mut(id)?.notes,
            Field::Given => &mut p.contact_mut(id)?.given,
            Field::Family => &mut p.contact_mut(id)?.family,
            Field::Company => &mut p.contact_mut(id)?.company,
            Field::Mobile => &mut p.contact_mut(id)?.mobile,
            Field::Email => &mut p.contact_mut(id)?.email,
            Field::Mesh => &mut p.contact_mut(id)?.mesh,
            Field::ContactNotes => &mut p.contact_mut(id)?.notes,
        })
    }
    fn category(&self, what: Record, i: usize) -> Option<Str<24>> {
        self.pim.names[what as usize].get(i).copied().filter(|n| !n.is_empty())
    }
    fn make_category(&mut self, what: Record, name: &str) -> Option<u8> {
        let i = (0..CATEGORIES).find(|i| self.category(what, *i).is_none())? as u8;
        for id in 0..32 {
            if self.stored_category(what, id) == Some(i) {
                self.set_category(what, id, None);
            }
        }
        self.name_category(what, i, name).then_some(i)
    }
    fn name_category(&mut self, what: Record, i: u8, name: &str) -> bool {
        self.pim.names[what as usize].get_mut(usize::from(i)).map(|n| *n = name.into()).is_some()
    }
    fn category_of(&self, what: Record, id: u32) -> Option<u8> {
        self.stored_category(what, id).filter(|i| self.category(what, (*i).into()).is_some())
    }
    fn set_category(&mut self, what: Record, id: u32, i: Option<u8>) {
        let p = &mut self.pim;
        let to = match what {
            Record::Event => p.event_mut(id).map(|e| &mut e.category),
            Record::Contact => p.contact_mut(id).map(|c| &mut c.more.category),
            Record::Task => p.task_mut(id).map(|t| &mut t.task.category),
            Record::Note => return self.set_note_category(id, i),
        };
        if let Some(to) = to {
            *to = i;
        }
    }
    fn is_private(&self, what: Record, id: u32) -> Option<bool> {
        let (p, i) = (&self.pim, id as usize);
        let (private, trashed) = match what {
            Record::Event => p.events.get(i)?.as_ref().map(|e| (e.private, e.trashed))?,
            Record::Contact => p.contacts.get(i)?.as_ref().map(|c| (c.private, c.trashed))?,
            Record::Task => p.tasks.get(i)?.as_ref().map(|t| (t.task.private, t.trashed))?,
            Record::Note => self.notes.get(i)?.as_ref().map(|n| (n.private, n.trashed))?,
        };
        trashed.is_none().then_some(private)
    }
    fn set_private(&mut self, what: Record, id: u32, on: bool) -> bool {
        let may = self.vault.style != LockStyle::Off && self.is_open(Lock::Notes);
        let p = &mut self.pim;
        let private = match what {
            Record::Event => p.event_mut(id).map(|e| &mut e.private),
            Record::Contact => p.contact_mut(id).map(|c| &mut c.private),
            Record::Task => p.task_mut(id).map(|t| &mut t.task.private),
            Record::Note => self.note_mut(id).map(|n| &mut n.private),
        };
        if let Some(private) = private.filter(|_| may) {
            *private = on;
        }
        may
    }
    fn hides(&self, what: Record) -> bool {
        let events = || self.pim.events.iter().flatten().any(|e| e.private && e.trashed.is_none());
        what == Record::Event && !self.is_open(Lock::Notes) && events()
    }
    fn show_category(&mut self, what: Record, i: Option<u8>) {
        self.pim.shown[what as usize] = i;
    }
    fn shown_category(&self, what: Record) -> Option<u8> {
        self.pim.shown[what as usize]
    }
}

/// The kind of record that has this text.
fn kind_of(f: Field) -> Record {
    match f {
        Field::EventTitle | Field::EventPlace | Field::EventNotes => Record::Event,
        Field::TaskTitle | Field::TaskNotes => Record::Task,
        _ => Record::Contact,
    }
}

impl Fake {
    fn is_shut(&self, what: Record, id: u32) -> bool {
        !self.is_open(Lock::Notes) && self.is_private(what, id) == Some(true)
    }

    /// The name of something in the trash, if it may be read.
    fn named<const N: usize>(&self, private: bool, name: &str) -> Str<N> {
        if private && !self.is_open(Lock::Notes) { Str::new() } else { name.into() }
    }

    fn stored_category(&self, what: Record, id: u32) -> Option<u8> {
        let (p, i) = (&self.pim, id as usize);
        match what {
            Record::Event => p.events.get(i)?.as_ref()?.category,
            Record::Contact => p.contacts.get(i)?.as_ref()?.more.category,
            Record::Task => p.tasks.get(i)?.as_ref()?.task.category,
            Record::Note => self.notes.get(i)?.as_ref()?.category,
        }
    }

    fn all_thrown(&self) -> impl Iterator<Item = (Moment, Thrown)> {
        let p = &self.pim;
        fn ids<T>(all: &[Option<T>]) -> impl Iterator<Item = (u32, &T)> {
            all.iter().enumerate().filter_map(|(i, r)| Some((i as u32, r.as_ref()?)))
        }
        let events =
            ids(&p.events).map(|(id, e)| (Waste::Event, id, self.named(e.private, &e.title), e.private, e.trashed));
        let contacts = ids(&p.contacts)
            .map(|(id, c)| (Waste::Contact, id, self.named(c.private, &c.sort_name()), c.private, c.trashed));
        let tasks = ids(&p.tasks)
            .map(|(id, t)| (Waste::Task, id, self.named(t.task.private, &t.title), t.task.private, t.trashed));
        let notes = ids(&self.notes).map(|(id, n)| {
            let title = self.note_head(id).map(|h| h.title).unwrap_or_default();
            (Waste::Note, id, title, n.private, n.trashed)
        });
        let today = self.now.moment().day;
        let now = self.now.moment();
        let program = self
            .rune
            .thrown()
            .into_iter()
            .map(move |p| (Waste::Program, p.id, p.name.as_str().into(), false, Some(now)));
        events.chain(program).chain(contacts).chain(tasks).chain(notes).filter_map(
            move |(what, id, title, private, since)| {
                let since = since?;
                let left = u8::try_from(30 - (today - since.day)).ok()?;
                Some((since, Thrown { what, id, title, private, since: Some((since, left)) }))
            },
        )
    }
}

impl Trash for Fake {
    fn thrown(&self) -> usize {
        self.all_thrown().count()
    }
    fn thrown_at(&self, i: usize) -> Option<Thrown> {
        let key = |(at, t): &(Moment, Thrown)| (at.day, at.minute, t.what as u8, t.id);
        let later = |k| self.all_thrown().filter(|t| key(t) > k).count();
        self.all_thrown().find(|t| later(key(t)) == i).map(|t| t.1)
    }
    fn bring_back(&mut self, what: Waste, id: u32) -> bool {
        let what = match what {
            Waste::Event => Record::Event,
            Waste::Contact => Record::Contact,
            Waste::Task => Record::Task,
            Waste::Note => Record::Note,
            Waste::Program => return self.restore_program(id),
            _ => return self.restore_file(id),
        };
        self.restore(what, id)
    }
    fn drop_thrown(&mut self, what: Waste, id: u32) {
        match what {
            Waste::Event => self.pim.events[id as usize] = None,
            Waste::Contact => self.pim.contacts[id as usize] = None,
            Waste::Task => self.pim.tasks[id as usize] = None,
            Waste::Note => self.notes[id as usize] = None,
            Waste::Program => self.rune.forget_thrown(),
            _ => {}
        }
    }
    fn empty_trash(&mut self) {
        while let Some(t) = self.thrown_at(0) {
            self.drop_thrown(t.what, t.id);
        }
    }
    fn trash_on_card(&self) -> u64 {
        0
    }
}

impl Pim {
    fn set_trashed(&mut self, what: Record, id: u32, since: Option<Moment>) {
        let place = match what {
            Record::Event => self.event_mut(id).map(|e| {
                // Undo after leaving a day out.
                if since.is_none() && e.trashed.is_none() {
                    e.left_out = e.left_out.saturating_sub(1);
                }
                &mut e.trashed
            }),
            Record::Contact => self.contact_mut(id).map(|c| &mut c.trashed),
            Record::Task => self.task_mut(id).map(|t| &mut t.trashed),
            Record::Note => None,
        };
        if let Some(t) = place {
            *t = since;
        }
    }
}

impl Agenda for Fake {
    fn event(&self, day: Day, i: usize) -> Option<Event> {
        let from = |(k, e): &(usize, &EventRecord)| (e.times.from, *k);
        let open = self.is_open(Lock::Notes);
        let rank = |x: &(usize, &EventRecord)| self.pim.on(day, open).filter(|y| from(y) < from(x)).count();
        let (id, e) = self.pim.on(day, open).find(|x| rank(x) == i)?;
        Some(Event {
            id: id as u32,
            title: e.title,
            place: e.place.as_str().into(),
            note: e.notes.as_str().into(),
            from: if e.times.all_day { 0 } else { e.times.from },
            to: if e.times.all_day { 1440 } else { e.times.to },
            all_day: e.times.all_day,
            repeats: e.times.repeat != Repeat::Never,
            private: e.private,
        })
    }
    fn parts(&self, day: Day) -> u8 {
        let open = self.is_open(Lock::Notes);
        let taken = |a: u16, b: u16| self.pim.on(day, open).any(|(_, e)| e.times.from < b && e.times.to > a);
        u8::from(taken(0, 720)) | u8::from(taken(720, 1020)) << 1 | u8::from(taken(1020, 1440)) << 2
    }
    fn next_busy(&self, day: Day) -> Option<Day> {
        (day..day.saturating_add(400)).find(|d| self.pim.on(*d, self.is_open(Lock::Notes)).next().is_some())
    }
    fn last_busy(&self, day: Day) -> Option<Day> {
        (1..366).map(|n| day - n).find(|d| self.pim.on(*d, self.is_open(Lock::Notes)).next().is_some())
    }
    fn times(&self, id: u32) -> Option<Times> {
        let e = self.pim.events.get(id as usize)?.as_ref()?;
        (e.trashed.is_none() && !self.is_shut(Record::Event, id)).then_some(e.times)
    }
    fn set_times(&mut self, id: u32, t: Times) {
        if let Some(e) = self.pim.event_mut(id) {
            e.times = t;
        }
    }
    fn take_out(&mut self, id: u32, day: Day) -> Option<u32> {
        let one = self.pim.event_mut(id).filter(|e| e.is_on(day))?;
        let mut new = EventRecord { except: [0; 4], left_out: 0, ..*one };
        (new.times.day, new.times.repeat) = (day, Repeat::Never);
        self.leave_out(id, day);
        Some(free(&mut self.pim.events, new))
    }
    fn split(&mut self, id: u32, day: Day) -> Option<u32> {
        let all = self.pim.event_mut(id).filter(|e| e.is_on(day))?;
        let mut c = all.times.repeat.cycle()?;
        let first = all.times.day;
        if day == first {
            return Some(id);
        }
        let mut new = EventRecord { except: [0; 4], left_out: 0, ..*all };
        new.times.day = day;
        if let Until::Times(n) = c.until {
            c.until = Until::Times(n - (first..day).filter(|d| fits(&c, first, *d)).count() as u16);
            new.times.repeat = c.repeat(day);
        }
        c.until = Until::Day(day - 1);
        all.times.repeat = c.repeat(first);
        Some(free(&mut self.pim.events, new))
    }
    fn leave_out(&mut self, id: u32, day: Day) {
        if let Some(e) = self.pim.event_mut(id)
            && let Some(slot) = e.except.get_mut(e.left_out)
        {
            (*slot, e.left_out) = (day, e.left_out + 1);
        }
    }
    fn alarm(&self) -> Option<Alarm> {
        Some(Alarm {
            at: self.alarm,
            title: "Ridge walk".into(),
            note: "Meet at the pier".into(),
            more: text!("{} %  ·  −1 °C at the hut, 06:40", self.battery.percent),
        })
    }
    fn snooze(&mut self, minutes: u16) {
        self.snoozed = minutes;
    }
    fn stop_alarm(&mut self) {
        self.snoozed = 0;
    }
}

impl Contacts for Fake {
    fn look_up(&mut self, what: &str) {
        self.pim.look_up = what.into();
    }
    fn contacts(&self) -> usize {
        (0..CONTACTS).take_while(|i| self.pim.nth_contact(*i).is_some()).count()
    }
    fn contact_row(&self, i: usize) -> Option<ContactRow> {
        let (id, c) = self.pim.nth_contact(i)?;
        if self.is_shut(Record::Contact, id as u32) {
            return Some(ContactRow { id: id as u32, private: true, ..ContactRow::default() });
        }
        let reach = [c.mobile.as_str(), c.email.as_str(), if c.more.heard.is_some() { c.company.as_str() } else { "" }];
        let reach = if c.mesh.is_empty() { reach.into_iter().find(|r| !r.is_empty()).unwrap_or("–") } else { "" };
        Some(ContactRow {
            id: id as u32,
            name: c.sort_name(),
            reach: reach.into(),
            star: c.more.star,
            private: c.private,
        })
    }
    fn contact(&self, id: u32) -> Option<Contact> {
        let c = self.pim.contacts.get(id as usize)?.as_ref().filter(|c| c.trashed.is_none())?;
        if self.is_shut(Record::Contact, id) {
            return None;
        }
        let name = match (c.given.is_empty(), c.family.is_empty()) {
            (false, false) => text!("{} {}", c.given, c.family),
            _ => c.sort_name(),
        };
        Some(Contact { name, ..c.more })
    }
    fn set_contact(&mut self, id: u32, new: &Contact) {
        if let Some(c) = self.pim.contact_mut(id) {
            c.more = *new;
        }
    }
    fn contact_code(&mut self, id: u32) -> Option<ContactCode<'_>> {
        use hand_pim::record::{self, Label, Reach, ReachKind, Reaches};
        self.contact(id)?;
        let c = self.pim.contacts.get(id as usize)?.as_ref()?;
        let reach = |kind, label, value| Reach { kind, label, value };
        let all = [
            reach(ReachKind::Phone, Label::Mobile, &c.mobile[..]),
            reach(ReachKind::Email, Label::None, &c.email),
            reach(ReachKind::Mesh, Label::None, &c.mesh),
        ];
        let person = record::Contact {
            given: &c.given,
            family: &c.family,
            company: &c.company,
            notes: &c.notes,
            birthday: c.more.birthday.map(|(month, day)| record::Birthday { year: 0, month, day }),
            reach: Reaches::List(&all[usize::from(c.mobile.is_empty())..]),
            ..record::Contact::default()
        };
        let mut text = Str::<600>::new();
        hand_pim::vcard::write_short(&mut text, &person, true).ok()?;
        let with_note = (!c.notes.is_empty()).then_some(true);
        let code = hand_qr::encode(text.as_bytes(), &mut [0; hand_qr::WORK], &mut self.pim.code)?;
        Some(ContactCode { code, with_note })
    }
    fn save_contact(&mut self, id: u32) -> bool {
        self.contact(id).is_some() && !self.pim.no_card
    }
}

impl Tasks for Fake {
    fn tasks(&self) -> usize {
        self.pim.shown_tasks().count()
    }
    fn task_row(&self, i: usize) -> Option<Task> {
        let id = self.pim.shown_tasks().nth(i)?.0 as u32;
        self.task(id).or(Some(Task { id, private: true, ..Task::default() }))
    }
    fn task(&self, id: u32) -> Option<Task> {
        let t = self.pim.tasks.get(id as usize)?.as_ref().filter(|t| t.trashed.is_none())?;
        if self.is_shut(Record::Task, id) {
            return None;
        }
        Some(Task { id, title: t.title.as_str().into(), ..t.task })
    }
    fn set_task(&mut self, id: u32, new: &Task) {
        if let Some(t) = self.pim.task_mut(id) {
            t.task = *new;
        }
    }
    fn show_done(&mut self, show: bool) {
        self.pim.show_done = show;
    }
    fn shows_done(&self) -> bool {
        self.pim.show_done
    }
}

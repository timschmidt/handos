//! Between the entries of files and the records of the device.
//!
//! An entry is always compared in the form it has after reading, never as
//! text: another program may write the same thing in another way.

use crate::doc::Form;
use hand_pim::ics::{self, IcsWriter, Item, Replaces};
use hand_pim::record::{Contact, Event, Exception, Exceptions, Kind, Note, Origin, Task};
use hand_pim::store::{Class, MAX_CONTENT, Meta};
use hand_pim::sync::Digest;
use hand_pim::time::Date;
use hand_pim::zone::ZoneRule;
use hand_pim::{notes, vcard};

/// A record as the device has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rec {
    pub id: u32,
    pub class: Class,
    /// The device's counter.
    pub change: u32,
    pub modified: u32,
    pub content: Vec<u8>,
}

impl Rec {
    pub fn digest(&self) -> u64 {
        Digest::of(self.class, &self.content)
    }

    /// What a person would call it.
    pub fn title(&self) -> String {
        title(self.class.kind, &self.content)
    }
}

pub fn title(kind: Kind, content: &[u8]) -> String {
    let named = |s: &str| if s.trim().is_empty() { "(no title)".to_owned() } else { clean(s) };
    let title = match kind {
        Kind::EVENT => Event::decode(content).map(|e| {
            let d = Date::from_number(e.start.day);
            format!("{} ({:04}-{:02}-{:02})", named(e.title), d.year, d.month, d.day)
        }),
        Kind::CONTACT => Contact::decode(content).map(|c| {
            let name = format!("{} {}", c.given, c.family);
            named(if name.trim().is_empty() { c.company } else { name.trim() })
        }),
        Kind::TASK => Task::decode(content).map(|t| named(t.title)),
        _ => Note::decode(content).map(|n| named(n.title())),
    };
    title.unwrap_or_else(|_| "?".into())
}

/// One short line without control characters, for a terminal.
pub fn clean(s: &str) -> String {
    // Also what turns the direction of text around.
    let odd = |c: char| {
        c.is_control() || matches!(c, '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    let mut t: String = s.chars().map(|c| if odd(c) { ' ' } else { c }).take(60).collect();
    if s.chars().count() > 60 {
        t.push('…');
    }
    t
}

/// An entry of a file.
#[derive(Clone, Debug)]
pub struct Read {
    pub kind: Kind,
    /// Its name in the file; empty for notes.
    pub uid: String,
    /// It stands for one day of the event with the same name.
    pub replaces: Option<Replaces>,
    pub category: String,
    pub private: bool,
    /// The file says that it is not private; saying nothing is not enough.
    pub public: bool,
    pub cancelled: bool,
    /// 0 if the file does not say.
    pub modified: u32,
    /// As a record without a name, and without anything about other records.
    pub content: Vec<u8>,
    /// Something in it is more than a record can hold.
    pub shortened: bool,
}

impl Read {
    /// Changes with anything that a record holds.
    pub fn digest(&self) -> u64 {
        let mut d = Digest::new(Class { kind: self.kind, category: 0, private: self.private });
        d.add(self.category.as_bytes());
        d.add(&[0, self.cancelled.into()]);
        d.add(&self.content);
        d.finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bad {
    Unreadable,
    TooLong,
}

fn encoded(f: impl FnOnce(&mut [u8]) -> Option<usize>) -> Result<Vec<u8>, Bad> {
    let mut b = vec![0; MAX_CONTENT];
    let n = f(&mut b).ok_or(Bad::TooLong)?;
    Ok(b[..n].to_vec())
}

/// Days that stand apart from the rule of an event: number, and whether
/// another record holds a changed occurrence.
pub type Days = Vec<(i32, bool)>;

pub fn exceptions(content: &[u8]) -> Days {
    Event::decode(content).map(|e| e.except.iter().map(|x| (x.day, x.changed)).collect()).unwrap_or_default()
}

/// The event with other exceptions.
pub fn with_exceptions(content: &[u8], days: &[(i32, bool)]) -> Result<Vec<u8>, Bad> {
    let e = Event::decode(content).map_err(|_| Bad::Unreadable)?;
    // A changed occurrence counts more than a missing one.
    let all: std::collections::BTreeMap<i32, bool> = {
        let mut days = days.to_vec();
        days.sort_unstable();
        days.into_iter().collect()
    };
    let (mut a, mut b) = (vec![0; MAX_CONTENT], vec![0; MAX_CONTENT]);
    let mut n = 0;
    for (day, changed) in all {
        let list = Exceptions::from_stored(&a[..n]);
        n = list.with(Exception { day, changed }, &mut b).map_err(|_| Bad::TooLong)?.stored().len();
        std::mem::swap(&mut a, &mut b);
    }
    encoded(|b| Event { except: Exceptions::from_stored(&a[..n]), ..e }.encode(b).ok().map(<[u8]>::len))
}

pub fn origin(content: &[u8]) -> Option<Origin> {
    Event::decode(content).ok()?.origin
}

/// The record's own name from another program. Empty too if a file could not
/// give it back as it is: then the entry is named after its number.
pub fn uid(kind: Kind, content: &[u8]) -> String {
    let uid = match kind {
        Kind::EVENT => Event::decode(content).map(|e| e.uid.to_owned()).unwrap_or_default(),
        Kind::CONTACT => Contact::decode(content).map(|c| c.uid.to_owned()).unwrap_or_default(),
        Kind::TASK => Task::decode(content).map(|t| t.uid.to_owned()).unwrap_or_default(),
        _ => String::new(),
    };
    if uid.chars().any(char::is_control) || uid.trim() != uid { String::new() } else { uid }
}

/// The contents with this name and place in a repeating event.
pub fn named(kind: Kind, content: &[u8], uid: &str, origin: Option<Origin>) -> Result<Vec<u8>, Bad> {
    encoded(|b| {
        match kind {
            Kind::EVENT => Event { uid, origin, ..Event::decode(content).ok()? }.encode(b),
            Kind::CONTACT => Contact { uid, ..Contact::decode(content).ok()? }.encode(b),
            Kind::TASK => Task { uid, ..Task::decode(content).ok()? }.encode(b),
            _ => Note { uid, ..Note::decode(content).ok()? }.encode(b),
        }
        .ok()
        .map(<[u8]>::len)
    })
}

/// The name of a record that has none from elsewhere.
pub fn own_uid(id: u32) -> String {
    format!("{id:08x}@handos")
}

pub fn id_of(uid: &str) -> Option<u32> {
    let id = u32::from_str_radix(uid.strip_suffix("@handos")?, 16).ok()?;
    (own_uid(id) == uid).then_some(id)
}

/// Holds the buffers of the readers.
pub struct Converter {
    lines: Vec<u8>,
    texts: Vec<u8>,
    pub here: ZoneRule,
}

const BUFFER: usize = 48 * 1024;

fn feed(r: &mut ics::Reader, mut text: &[u8]) {
    while !text.is_empty() {
        let n = r.push(text);
        text = &text[n..];
        if !text.is_empty() {
            // Takes in a time zone.
            _ = r.item();
        }
    }
}

impl Converter {
    /// `here` is the owner's time zone.
    pub fn new(here: ZoneRule) -> Self {
        Converter { lines: vec![0; BUFFER], texts: vec![0; BUFFER], here }
    }

    /// `zones` are the time zones of the same file.
    pub fn read(&mut self, form: Form, zones: &[u8], entry: &[u8]) -> Result<Read, Bad> {
        match form {
            Form::Contacts => self.contact(entry),
            Form::Calendar => self.calendar(zones, entry),
        }
    }

    fn calendar(&mut self, zones: &[u8], entry: &[u8]) -> Result<Read, Bad> {
        let mut r = ics::Reader::new(&mut self.lines, &mut self.texts, self.here);
        feed(&mut r, zones);
        feed(&mut r, entry);
        r.end();
        let mut read = match r.item().ok_or(Bad::Unreadable)? {
            Item::Event(e) => Read {
                kind: Kind::EVENT,
                uid: e.event.uid.into(),
                replaces: e.replaces,
                category: e.category.into(),
                private: e.private,
                public: e.public,
                cancelled: e.cancelled,
                modified: e.modified.unwrap_or(0),
                content: encoded(|b| Event { uid: "", ..e.event }.encode(b).ok().map(<[u8]>::len))?,
                shortened: false,
            },
            Item::Task(t) => Read {
                kind: Kind::TASK,
                uid: t.task.uid.into(),
                replaces: None,
                category: t.category.into(),
                private: t.private,
                public: t.public,
                cancelled: false,
                modified: t.modified.unwrap_or(0),
                content: encoded(|b| Task { uid: "", ..t.task }.encode(b).ok().map(<[u8]>::len))?,
                shortened: false,
            },
        };
        read.shortened = r.problems.changed > 0;
        Ok(read)
    }

    fn contact(&mut self, entry: &[u8]) -> Result<Read, Bad> {
        let mut r = vcard::Reader::new(&mut self.lines, &mut self.texts);
        r.push(entry);
        r.end();
        let c = r.item().ok_or(Bad::Unreadable)?;
        let mut read = Read {
            kind: Kind::CONTACT,
            uid: c.contact.uid.into(),
            replaces: None,
            category: c.category.into(),
            private: c.private,
            public: c.public,
            cancelled: false,
            modified: c.modified.unwrap_or(0),
            content: encoded(|b| Contact { uid: "", ..c.contact }.encode(b).ok().map(<[u8]>::len))?,
            shortened: false,
        };
        read.shortened = r.problems.changed > 0;
        Ok(read)
    }

    pub fn note(&mut self, text: &[u8]) -> Result<Read, Bad> {
        // Twice as long when it was Latin-1, and the reader uses half of it:
        // with less, a note would come in pieces, and only the first is read.
        let mut buf = vec![0; 4 * text.len() + 64];
        let mut r = notes::Reader::new(&mut buf, usize::MAX);
        r.push(text);
        r.end();
        let n = r.item().unwrap_or_default();
        Ok(Read {
            kind: Kind::NOTE,
            uid: String::new(),
            replaces: None,
            category: n.category.into(),
            private: n.private,
            public: n.public,
            cancelled: false,
            modified: 0,
            content: encoded(|b| Note { text: n.text, uid: "" }.encode(b).ok().map(<[u8]>::len))?,
            shortened: false,
        })
    }

    /// The text of a file with this record alone. `series` is the repeating
    /// event of a changed occurrence, with its name in the file. `old` is the
    /// entry that it replaces. `None` for contents of a later version of HandOS.
    pub fn write(
        &self,
        r: &Rec,
        uid: &str,
        category: &str,
        series: Option<(&Rec, &str)>,
        old: Option<&[u8]>,
    ) -> Option<Vec<u8>> {
        let meta = Meta {
            id: r.id,
            kind: r.class.kind,
            category: r.class.category,
            private: r.class.private,
            deleted: false,
            trashed: None,
            was_open: false,
            change: r.change,
            modified: r.modified,
        };
        let mut out = String::new();
        match r.class.kind {
            Kind::EVENT => {
                let e = Event { uid, ..Event::decode(&r.content).ok()? };
                let s = series.and_then(|(s, uid)| Some((Event { uid, ..Event::decode(&s.content).ok()? }, s.id)));
                let mut w = IcsWriter::begin(&mut out, self.here).ok()?;
                w.event(&mut out, &meta, &e, category, s.as_ref().map(|(s, id)| (s, *id))).ok()?;
                w.end(&mut out).ok()?;
            }
            Kind::TASK => {
                let t = Task { uid, ..Task::decode(&r.content).ok()? };
                let mut w = IcsWriter::begin(&mut out, self.here).ok()?;
                w.task(&mut out, &meta, &t, category).ok()?;
                w.end(&mut out).ok()?;
            }
            Kind::CONTACT => {
                let v4 = old.and_then(|o| crate::doc::property(o, "VERSION")) == Some(b"4.0");
                let version = if v4 { vcard::Version::V4 } else { vcard::Version::V3 };
                let c = Contact { uid, ..Contact::decode(&r.content).ok()? };
                vcard::write(&mut out, version, &meta, &c, category).ok()?;
            }
            Kind::NOTE => notes::write(&mut out, &meta, Note::decode(&r.content).ok()?.text, category, "").ok()?,
            _ => return None,
        }
        Some(out.into_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Of two lines that contradict each other, the one that keeps an entry
    /// closed counts, whichever comes first.
    #[test]
    fn private_wins() {
        let mut c = Converter::new(ZoneRule::UTC);
        for private_first in [false, true] {
            let two = |a: &str, b: &str| if private_first { format!("{a}{b}") } else { format!("{b}{a}") };
            let class = two("CLASS:PRIVATE\r\n", "CLASS:PUBLIC\r\n");
            let mut all = vec![
                c.contact(format!("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ada\r\n{class}END:VCARD\r\n").as_bytes()),
                c.note(format!("---\n{}---\nText", two("private: true\n", "private: false\n")).as_bytes()),
            ];
            for kind in ["VEVENT", "VTODO"] {
                let start = "DTSTART:20270105T090000\r\n";
                let entry = format!("BEGIN:{kind}\r\n{start}SUMMARY:x\r\n{class}END:{kind}\r\n");
                all.push(c.calendar(b"", entry.as_bytes()));
            }
            for r in all {
                let r = r.unwrap();
                assert_eq!((r.private, r.public), (true, false), "{:?} {private_first}", r.kind);
            }
        }
    }

    /// A note in an old encoding comes whole.
    #[test]
    fn latin_1_notes_are_not_cut() {
        for n in [1, 50, 3000] {
            let r = Converter::new(ZoneRule::UTC).note(&b"\xe9\xe8\n".repeat(n)).unwrap();
            assert_eq!(Note::decode(&r.content).unwrap().text, "éè\n".repeat(n));
        }
    }
}

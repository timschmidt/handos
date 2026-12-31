//! The owner's folder: `*.ics` and `*.vcf` in it, and `Notes/**/*.md`.
//! Hidden files are not looked at. Links are refused, wherever they point.

use crate::convert::{Bad, Converter, Read, clean, origin, title};
use crate::disk;
use crate::doc::{Doc, Form, property};
use crate::state::Key;
use crate::trouble::Trouble;
use crate::work::Work;
use embedded_io_async as io;
use hand_pim::record::{Event, Kind};
use hand_pim::sync::Digest;
use hand_pim::zone::ZoneRule;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

pub const NOTES: &str = "Notes";
/// Before the mark that stands in a [`Key`] for a name.
pub const NAMELESS: char = '\u{1}';

/// The files as they are, or as they are to become.
#[derive(Clone, Default)]
pub struct Files {
    pub docs: BTreeMap<String, Doc>,
    /// Each file's bytes when it was read, notes too.
    pub raw: BTreeMap<String, Vec<u8>>,
}

/// An entry of the folder.
#[derive(Debug)]
pub struct Found {
    pub key: Key,
    pub file: String,
    /// Its place in a calendar or address file.
    pub at: Option<usize>,
    pub read: Read,
    /// Changes with all that a sync looks at: also with the days of a
    /// repeating event that have entries of their own.
    pub seen: u64,
    /// These days.
    pub days: Vec<i32>,
    /// Its repeating event, if it stands for one day of it.
    pub series: Option<usize>,
}

impl Found {
    pub fn kind(&self) -> Kind {
        Kind(self.key.kind)
    }

    pub fn title(&self) -> String {
        title(self.kind(), &self.read.content)
    }
}

/// Something that stays as it is on both sides, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub kind: Kind,
    /// Its name or path.
    pub uid: String,
    pub file: String,
    pub why: &'static str,
}

#[derive(Default)]
pub struct Scan {
    pub found: Vec<Found>,
    pub held: Vec<Held>,
    /// Entries with the name of another in front of them: only the first counts.
    pub doubles: Vec<Held>,
}

pub fn form(file: &str) -> Option<Form> {
    match Path::new(file).extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "ics" => Some(Form::Calendar),
        "vcf" => Some(Form::Contacts),
        _ => None,
    }
}

impl Files {
    pub async fn read<S: io::Read + io::Write>(root: &Path, work: &mut Work<'_, '_, S>) -> Result<Self, Trouble> {
        let mut f = Files::default();
        let list = |dir: &Path| -> Result<Vec<(String, std::fs::DirEntry)>, Trouble> {
            let mut all = Vec::new();
            for e in std::fs::read_dir(dir).map_err(|e| Trouble::file(dir, &e))? {
                let e = e.map_err(|e| Trouble::file(dir, &e))?;
                // Names that are no text belong to nobody we know.
                match e.file_name().into_string() {
                    Ok(name) if !name.starts_with('.') => all.push((name, e)),
                    _ => {}
                }
            }
            Ok(all)
        };
        let look = |path: &Path| disk::look(path).map_err(|e| Trouble::file(path, &e));
        let read = |path: &Path| disk::read(path).map_err(|e| Trouble::file(path, &e));
        look(root)?;
        for (name, e) in list(root)? {
            let Some(form) = form(&name) else { continue };
            let Some(raw) = read(&e.path())? else { continue };
            // An empty file is what some programs make at first.
            let doc = if raw.trim_ascii().is_empty() { Ok(Doc::new(form)) } else { Doc::read(form, &raw) };
            f.docs.insert(name.clone(), doc.map_err(|d| Trouble::File(e.path().display().to_string(), d.to_string()))?);
            f.raw.insert(name, raw);
            work.step().await;
        }
        let mut dirs = vec![NOTES.to_owned()];
        while let Some(dir) = dirs.pop() {
            if !look(&root.join(&dir))?.is_some_and(|m| m.is_dir()) {
                continue;
            }
            for (name, e) in list(&root.join(&dir))? {
                let path = format!("{dir}/{name}");
                let Some(kind) = look(&e.path())? else { continue };
                if kind.is_dir() {
                    dirs.push(path);
                } else if kind.is_file()
                    && name.to_ascii_lowercase().ends_with(".md")
                    && let Some(raw) = read(&e.path())?
                {
                    f.raw.insert(path, raw);
                    work.step().await;
                }
            }
        }
        Ok(f)
    }

    /// Bytes of a calendar or address file as it is now.
    pub fn text(&self, file: &str) -> Option<Vec<u8>> {
        self.docs.get(file).map(Doc::text)
    }

    /// All entries. `here` is the owner's time zone.
    pub fn scan(&self, here: ZoneRule) -> Scan {
        let mut c = Converter::new(here);
        let mut s = Scan::default();
        let mut keys = HashSet::new();
        for (file, doc) in &self.docs {
            let zones: Vec<u8> = doc.zones().flatten().copied().collect();
            for (at, entry) in doc.entries() {
                let kind = match form(file) {
                    Some(Form::Contacts) => Kind::CONTACT,
                    _ if entry.get(..12).is_some_and(|b| b.eq_ignore_ascii_case(b"BEGIN:VEVENT")) => Kind::EVENT,
                    _ => Kind::TASK,
                };
                let held = |why| {
                    let uid = plain(&String::from_utf8_lossy(property(entry, "UID").unwrap_or(&[])));
                    Held { kind, uid, file: file.clone(), why }
                };
                let read = match c.read(doc.form(), &zones, entry) {
                    Ok(r) if r.cancelled => {
                        s.held.push(held("cancelled; the device has no such thing"));
                        continue;
                    }
                    Ok(r) => r,
                    Err(why) => {
                        s.held.push(held(match why {
                            Bad::Unreadable => "cannot be read",
                            Bad::TooLong => "is too long for the device",
                        }));
                        continue;
                    }
                };
                s.found.push(Found {
                    key: Key { kind: read.kind.0, uid: read.uid.clone(), day: read.replaces.map(|r| r.day) },
                    file: file.clone(),
                    at: Some(at),
                    seen: 0,
                    days: Vec::new(),
                    series: None,
                    read,
                });
            }
        }
        for (file, raw) in self.raw.iter().filter(|f| !self.docs.contains_key(f.0)) {
            let held = |why| Held { kind: Kind::NOTE, uid: file.clone(), file: file.clone(), why };
            let read = match c.note(raw) {
                Ok(r) if title(Kind::NOTE, &r.content) == title(Kind::NOTE, &[]) && raw.trim_ascii().is_empty() => {
                    s.held.push(held("is empty"));
                    continue;
                }
                Ok(r) => r,
                Err(_) => {
                    s.held.push(held("is too long for the device"));
                    continue;
                }
            };
            let key = Key { kind: Kind::NOTE.0, uid: file.clone(), day: None };
            s.found.push(Found { key, file: file.clone(), at: None, seen: 0, days: Vec::new(), series: None, read });
        }
        s.link(&here, &mut keys);
        s
    }
}

/// A name without the backslashes and line breaks that it has in a file.
fn plain(text: &str) -> String {
    let text = text.replace('\r', "").replace("\n ", "").replace("\n\t", "");
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (c, if c == '\\' { chars.next() } else { None }) {
            (_, Some('n' | 'N')) => out.push('\n'),
            (_, Some(c)) => out.push(c),
            ('\\', None) => {}
            (c, None) => out.push(c),
        }
    }
    out
}

impl Scan {
    /// Bring repeating events and their changed days together.
    fn link(&mut self, here: &ZoneRule, keys: &mut HashSet<Key>) {
        let mut series = HashMap::new();
        for (i, f) in self.found.iter().enumerate() {
            if f.key.kind == Kind::EVENT.0 && f.key.day.is_none() && !f.key.uid.is_empty() {
                series.entry(f.key.uid.clone()).or_insert(i);
            }
        }
        for i in 0..self.found.len() {
            let Some(replaces) = self.found[i].read.replaces else { continue };
            let Some(s) = series.get(&self.found[i].key.uid).copied() else { continue };
            if let Ok(e) = Event::decode(&self.found[s].read.content) {
                self.found[i].key.day = Some(replaces.day_of(&e, here));
            }
            self.found[i].series = Some(s);
        }
        let mut stays = Vec::new();
        for f in &mut self.found {
            f.seen = f.read.digest();
            if f.key.uid.is_empty() {
                f.key.uid = format!("{NAMELESS}{:016x}", f.seen);
            }
            stays.push(keys.insert(f.key.clone()));
        }
        for (i, stays) in stays.iter().enumerate() {
            if let (Some(s), Some(day), true) = (self.found[i].series, self.found[i].key.day, *stays) {
                self.found[s].days.push(day);
            }
        }
        for (f, stays) in self.found.iter_mut().zip(&stays) {
            f.days.sort_unstable();
            f.seen = with_days(f.seen, &f.days);
            if !stays {
                let why = "has the name of another entry before it";
                let what = clean(&f.title());
                self.doubles.push(Held { kind: f.kind(), uid: what, file: f.file.clone(), why });
            }
        }
        if stays.contains(&false) {
            // The places in the list change; those of series too.
            let mut place = Vec::new();
            let mut n = 0;
            for s in &stays {
                place.push(n);
                n += usize::from(*s);
            }
            let mut i = 0;
            self.found.retain(|_| {
                i += 1;
                stays[i - 1]
            });
            self.found.iter_mut().for_each(|f| f.series = f.series.map(|s| place[s]));
        }
        debug_assert!(self.found.iter().all(|f| origin(&f.read.content).is_none()));
    }
}

/// The digest of an entry, with the days that have entries of their own.
pub fn with_days(seen: u64, days: &[i32]) -> u64 {
    if days.is_empty() {
        return seen;
    }
    let mut d = Digest::new(hand_pim::store::Class::new(Kind::EVENT));
    d.add(&seen.to_le_bytes());
    days.iter().for_each(|day| d.add(&day.to_le_bytes()));
    d.finish()
}

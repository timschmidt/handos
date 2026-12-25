//! A calendar or address file as pieces of text. Only the entries that
//! change are written anew; everything else stays byte for byte, and of a
//! changed entry the lines that HandOS does not know, like pictures.

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Calendar,
    Contacts,
}

/// Why a file cannot be taken for complete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Damaged {
    pub line: usize,
    pub what: &'static str,
}

impl fmt::Display for Damaged {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.what)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    /// Lines around the entries.
    Other(Vec<u8>),
    /// A time zone, which entries refer to by its name.
    Zone(Vec<u8>),
    Entry(Vec<u8>),
    /// Behind the last entry of a calendar; new ones go in front of it.
    End(Vec<u8>),
}

impl Part {
    fn text(&self) -> &[u8] {
        match self {
            Part::Other(t) | Part::Zone(t) | Part::Entry(t) | Part::End(t) => t,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Doc {
    form: Form,
    parts: Vec<Part>,
    /// Zones that came with new entries. They go behind the head of the file,
    /// and are kept apart so that the places of the entries stay.
    zones: Vec<Vec<u8>>,
}

/// The line without its end, if it is `key:name`, whatever the case.
fn is(line: &[u8], key: &str, name: &str) -> bool {
    let line = line.trim_ascii_end();
    line.len() == key.len() + 1 + name.len()
        && line[..key.len()].eq_ignore_ascii_case(key.as_bytes())
        && line[key.len()] == b':'
        && line[key.len() + 1..].eq_ignore_ascii_case(name.as_bytes())
}

impl Doc {
    pub fn new(form: Form) -> Self {
        let mut parts = Vec::new();
        if form == Form::Calendar {
            parts.push(Part::Other(b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//HandOS//handsync//EN\r\n".to_vec()));
            parts.push(Part::End(b"END:VCALENDAR\r\n".to_vec()));
        }
        Doc { form, parts, zones: Vec::new() }
    }

    /// A file that was cut off must not look like one in which entries were
    /// deleted, so anything unfinished is an error.
    pub fn read(form: Form, text: &[u8]) -> Result<Self, Damaged> {
        let names: &[&str] = if form == Form::Calendar { &["VEVENT", "VTODO", "VTIMEZONE"] } else { &["VCARD"] };
        let mut parts = Vec::new();
        let mut other = Vec::new();
        let mut inside: Option<(&str, usize, Vec<u8>)> = None;
        let (mut open, mut calendars) = (None, 0);
        for (i, line) in text.split_inclusive(|b| *b == b'\n').enumerate() {
            let line = if i == 0 { line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line) } else { line };
            let damaged = |what| Damaged { line: i + 1, what };
            if let Some((name, _, body)) = &mut inside {
                if names.iter().any(|n| is(line, "BEGIN", n)) || is(line, "END", "VCALENDAR") {
                    return Err(damaged("an entry begins before the one above it has ended"));
                }
                body.extend(line);
                if is(line, "END", name) {
                    if !line.ends_with(b"\n") {
                        body.extend(b"\r\n");
                    }
                    let body = std::mem::take(body);
                    parts.push(if *name == "VTIMEZONE" { Part::Zone(body) } else { Part::Entry(body) });
                    inside = None;
                }
                continue;
            }
            if let Some(name) = names.iter().find(|n| is(line, "BEGIN", n)) {
                if !other.is_empty() {
                    parts.push(Part::Other(std::mem::take(&mut other)));
                }
                if form == Form::Calendar && open.is_none() {
                    return Err(damaged("an entry outside of any calendar"));
                }
                inside = Some((name, i + 1, line.to_vec()));
                continue;
            }
            if form == Form::Calendar {
                if is(line, "BEGIN", "VCALENDAR") {
                    if open.replace(i + 1).is_some() {
                        return Err(damaged("a calendar begins inside another"));
                    }
                    calendars += 1;
                } else if is(line, "END", "VCALENDAR") {
                    if open.take().is_none() {
                        return Err(damaged("a calendar ends that has not begun"));
                    }
                    if !other.is_empty() {
                        parts.push(Part::Other(std::mem::take(&mut other)));
                    }
                    let mut end = line.to_vec();
                    if !end.ends_with(b"\n") {
                        end.extend(b"\r\n");
                    }
                    parts.push(Part::End(end));
                    continue;
                }
            }
            if form == Form::Contacts && !line.trim_ascii().is_empty() {
                return Err(damaged("neither a contact nor an empty line"));
            }
            other.extend(line);
        }
        if let Some((_, line, _)) = inside {
            return Err(Damaged { line, what: "this entry has no end" });
        }
        if let Some(line) = open {
            return Err(Damaged { line, what: "this calendar has no end" });
        }
        if form == Form::Calendar && calendars == 0 {
            return Err(Damaged { line: 1, what: "no calendar in it" });
        }
        if !other.is_empty() {
            if form == Form::Contacts && !other.ends_with(b"\n") {
                other.push(b'\n');
            }
            parts.push(Part::Other(other));
        }
        Ok(Doc { form, parts, zones: Vec::new() })
    }

    pub fn form(&self) -> Form {
        self.form
    }

    pub fn text(&self) -> Vec<u8> {
        let (head, rest) = self.parts.split_at(self.parts.len().min(1));
        let texts = head.iter().map(Part::text).chain(self.zones.iter().map(Vec::as_slice));
        texts.chain(rest.iter().map(Part::text)).flatten().copied().collect()
    }

    /// Place and text of each entry.
    pub fn entries(&self) -> impl Iterator<Item = (usize, &[u8])> {
        self.parts.iter().enumerate().filter_map(|(i, p)| match p {
            Part::Entry(t) => Some((i, &t[..])),
            _ => None,
        })
    }

    pub fn entry(&self, at: usize) -> Option<&[u8]> {
        match self.parts.get(at) {
            Some(Part::Entry(t)) => Some(t),
            _ => None,
        }
    }

    pub fn zones(&self) -> impl Iterator<Item = &[u8]> {
        let new = self.zones.iter().map(Vec::as_slice);
        new.chain(self.parts.iter().filter_map(|p| match p {
            Part::Zone(t) => Some(&t[..]),
            _ => None,
        }))
    }

    /// Take in what the writer gave for one entry, in place of the entry
    /// `at`, or as a new one.
    pub fn put(&mut self, at: Option<usize>, written: &[u8]) {
        for p in Doc::read(self.form, written).map(|d| d.parts).unwrap_or_default() {
            match (p, at.and_then(|a| self.parts.get_mut(a))) {
                (Part::Entry(new), Some(Part::Entry(old))) => *old = merged(self.form, old, &new),
                (Part::Entry(new), _) => {
                    let end = self.parts.iter().rposition(|p| matches!(p, Part::End(_)));
                    self.parts.insert(end.unwrap_or(self.parts.len()), Part::Entry(new));
                }
                (Part::Zone(t), _) => {
                    let name = property(&t, "TZID");
                    if !self.zones().any(|z| property(z, "TZID") == name) {
                        self.zones.push(t);
                    }
                }
                _ => {}
            }
        }
    }

    /// Leaves an empty piece, so that the places of the others stay.
    pub fn remove(&mut self, at: usize) {
        if let Some(p) = self.parts.get_mut(at) {
            *p = Part::Other(Vec::new());
        }
    }
}

/// A line of an entry with its continuations.
struct Property<'a> {
    name: String,
    text: &'a [u8],
}

fn properties(entry: &[u8]) -> Vec<Property<'_>> {
    let mut starts = Vec::new();
    let mut at = 0;
    for line in entry.split_inclusive(|b| *b == b'\n') {
        if !matches!(line[0], b' ' | b'\t') {
            starts.push(at);
        }
        at += line.len();
    }
    let ends = starts.iter().skip(1).copied().chain([entry.len()]);
    let one = |(from, to): (&usize, usize)| {
        let text = &entry[*from..to];
        let head = text.split(|b| matches!(b, b':' | b';')).next().unwrap_or(&[]);
        // `item1.TEL`: a group in front.
        let name = head.rsplit(|b| *b == b'.').next().unwrap_or(head).trim_ascii();
        Property { name: String::from_utf8_lossy(name).to_ascii_uppercase(), text }
    };
    starts.iter().zip(ends).map(one).collect()
}

fn value(text: &[u8]) -> &[u8] {
    text.splitn(2, |b| *b == b':').nth(1).unwrap_or(&[]).trim_ascii()
}

/// The first line of this name, without its parameters.
pub fn property<'a>(entry: &'a [u8], name: &str) -> Option<&'a [u8]> {
    properties(entry).iter().find(|p| p.name == name).map(|p| value(p.text))
}

/// What the writers write, and what goes with it. All else is kept as it is.
const EVENT: &[&str] = &[
    "BEGIN",
    "END",
    "UID",
    "DTSTAMP",
    "LAST-MODIFIED",
    "RECURRENCE-ID",
    "DTSTART",
    "DTEND",
    "DURATION",
    "RRULE",
    "EXDATE",
    "RDATE",
    "SUMMARY",
    "LOCATION",
    "DESCRIPTION",
    "CATEGORIES",
    "CLASS",
    "TRANSP",
];
const TASK: &[&str] = &[
    "BEGIN",
    "END",
    "UID",
    "DTSTAMP",
    "LAST-MODIFIED",
    "DTSTART",
    "DUE",
    "RRULE",
    "SUMMARY",
    "DESCRIPTION",
    "CATEGORIES",
    "CLASS",
    "PRIORITY",
    "STATUS",
    "COMPLETED",
    "PERCENT-COMPLETE",
];
const CONTACT: &[&str] = &[
    "BEGIN",
    "END",
    "VERSION",
    "PRODID",
    "UID",
    "REV",
    "FN",
    "N",
    "NICKNAME",
    "ORG",
    "TITLE",
    "BDAY",
    "TEL",
    "EMAIL",
    "ADR",
    "URL",
    "X-HANDOS-MESH",
    "IMPP",
    "NOTE",
    "CATEGORIES",
    "X-HANDOS-STAR",
    "CLASS",
    "X-HANDOS-PRIVATE",
];

/// `new`, with the lines of `old` that HandOS does not know.
fn merged(form: Form, old: &[u8], new: &[u8]) -> Vec<u8> {
    let task = new.len() > 11 && is(new.split_inclusive(|b| *b == b'\n').next().unwrap_or(&[]), "BEGIN", "VTODO");
    let known = match form {
        Form::Contacts => CONTACT,
        Form::Calendar if task => TASK,
        Form::Calendar => EVENT,
    };
    let first = |t: &[u8]| value(t).split(|b| *b == b',').next().unwrap_or(&[]).to_vec();
    let mut kept = Vec::new();
    let mut categories = None;
    // Inside another component: whether it is kept. Alarms are not.
    let mut depth = 0;
    let mut keep_all = false;
    let all = properties(old);
    let inner = all.get(1..all.len().saturating_sub(1)).unwrap_or(&[]);
    for p in inner {
        if p.name == "BEGIN" {
            if depth == 0 {
                keep_all = !is(p.text, "BEGIN", "VALARM");
            }
            depth += 1;
        }
        if depth > 0 {
            if keep_all {
                kept.extend(p.text);
            }
            depth -= usize::from(p.name == "END");
            continue;
        }
        if p.name == "CATEGORIES" && categories.is_none() {
            categories = Some(p.text);
        }
        if !known.contains(&p.name.as_str()) {
            kept.extend(p.text);
        }
    }
    let new = properties(new);
    let mut out = Vec::new();
    for (i, p) in new.iter().enumerate() {
        if i + 1 == new.len() {
            out.extend(&kept);
        }
        match categories.filter(|c| p.name == "CATEGORIES" && first(c) == first(p.text)) {
            // It may have named more than one.
            Some(c) => out.extend(c),
            None => out.extend(p.text),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "BEGIN:VCALENDAR\nVERSION:2.0\nX-WR-CALNAME:Mine\nBEGIN:VTIMEZONE\nTZID:Europe/Berlin\n\
        END:VTIMEZONE\nBEGIN:VEVENT\nUID:1\nSUMMARY:One\nATTENDEE;CN=A:mailto:a@example.org\nBEGIN:VALARM\n\
        TRIGGER:-PT5M\nX-A:1\nEND:VALARM\nBEGIN:X-PART\nSUMMARY:inner\nEND:X-PART\nCATEGORIES:Work,Big\nX-LONG:a\n b\n\
        END:VEVENT\n\
        begin:vtodo\r\nUID:2\r\nend:vtodo\r\nEND:VCALENDAR\n";

    #[test]
    fn all_else_stays() {
        let mut d = Doc::read(Form::Calendar, FILE.as_bytes()).unwrap();
        assert_eq!(d.text(), FILE.as_bytes());
        assert_eq!((d.entries().count(), d.zones().count()), (2, 1));
        let new = "BEGIN:VCALENDAR\r\nBEGIN:VTIMEZONE\r\nTZID:Europe/Berlin\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\n\
            UID:1\r\nSUMMARY:Eins\r\nCATEGORIES:Work\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let at = d.entries().next().unwrap().0;
        d.put(Some(at), new.as_bytes());
        let want = "BEGIN:VEVENT\r\nUID:1\r\nSUMMARY:Eins\r\nCATEGORIES:Work,Big\nATTENDEE;CN=A:mailto:a@example.org\n\
            BEGIN:X-PART\nSUMMARY:inner\nEND:X-PART\nX-LONG:a\n b\nEND:VEVENT\r\n";
        let text = String::from_utf8(d.text()).unwrap();
        assert!(text.contains(want), "{text}");
        assert_eq!(text.matches("BEGIN:VTIMEZONE").count(), 1);
        // A new entry in a zone that is not there yet.
        let new = new.replace("Berlin", "Paris").replace("UID:1", "UID:3");
        d.put(None, new.as_bytes());
        let text = String::from_utf8(d.text()).unwrap();
        assert!(text.ends_with("END:VEVENT\r\nEND:VCALENDAR\n") && text.matches("BEGIN:VTIMEZONE").count() == 2);
        let again = Doc::read(Form::Calendar, &d.text()).unwrap();
        assert_eq!((again.entries().count(), again.text()), (3, d.text()));
        let at = again.entries().nth(1).unwrap().0;
        d = again;
        d.remove(at);
        assert!(!String::from_utf8(d.text()).unwrap().contains("vtodo"));
    }

    /// Cut anywhere, a calendar is damaged, never just shorter.
    #[test]
    fn cut_files_are_noticed() {
        let whole = FILE.trim_end().len();
        for n in 0..whole {
            assert!(Doc::read(Form::Calendar, &FILE.as_bytes()[..n]).is_err(), "{n}");
        }
        let card = "BEGIN:VCARD\nFN:A\nEND:VCARD\nBEGIN:VCARD\nFN:B\nEND:VCARD\n";
        let count = |n: usize| Doc::read(Form::Contacts, &card.as_bytes()[..n]).map(|d| d.entries().count());
        for n in 0..card.len() - 1 {
            // Between two contacts nothing can tell.
            let fine = [0, card.len() / 2, card.len() / 2 - 1].contains(&n);
            assert_eq!(count(n).is_ok(), fine, "{n}");
        }
        assert_eq!(count(card.len()), Ok(2));
    }

    #[test]
    fn any_bytes_come_back() {
        let mut n = 0x1234_5678_9abc_def1u64;
        let words =
            ["BEGIN:VCALENDAR", "END:VCALENDAR", "BEGIN:VEVENT", "END:VEVENT", "\n", "\r\n", " x", "UID:1", "\u{feff}"];
        for _ in 0..50_000 {
            let mut t = String::new();
            for _ in 0..n % 12 {
                n = n.wrapping_mul(0x5851_f42d_4c95_7f2d).rotate_left(17) ^ 5;
                t += words[(n >> 40) as usize % words.len()];
                t += if n & 1 == 0 { "\n" } else { "" };
            }
            n = n.wrapping_mul(0x5851_f42d_4c95_7f2d).rotate_left(17) ^ 5;
            for form in [Form::Calendar, Form::Contacts] {
                if let Ok(d) = Doc::read(form, t.as_bytes()) {
                    let mut want = t.strip_prefix('\u{feff}').unwrap_or(&t).trim_end().to_owned();
                    want.retain(|c| c != '\r');
                    let got = String::from_utf8(d.text()).unwrap().replace('\r', "");
                    assert_eq!(got.trim_end(), want);
                }
            }
        }
    }
}

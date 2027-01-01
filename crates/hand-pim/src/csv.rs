//! Tasks as a table (RFC 4180): one line a task, the first line names the
//! columns. The reader takes commas, semicolons and tabs, finds the columns
//! by their names in any order, and reads a file without names as a plain
//! list of titles.

use crate::ics::ReadTask;
use crate::lines::{Problems, Texts, Uid, UtcStamp, Writer, repair, utc_stamp};
use crate::record::Task;
use crate::rule::Rule;
use crate::store::Meta;
use crate::time::{Date, Local, Stamp, parse_stamp};
use core::fmt::{self, Write};

const HEAD: &str = "title,done,priority,due,remind,repeat,category,private,notes,uid,modified\r\n";

/// Names of columns, each with those other programs use.
const COLUMNS: [&[&str]; 11] = [
    &["title", "summary", "task", "name", "subject", "content", "todo"],
    &["done", "completed", "complete", "status", "finished"],
    &["priority", "importance"],
    &["due", "due date", "date", "deadline"],
    &["remind", "reminder", "alarm"],
    &["repeat", "recurrence", "rrule"],
    &["category", "list", "project", "folder", "tag", "tags"],
    &["private"],
    &["notes", "note", "description", "details"],
    &["uid", "id"],
    &["modified", "last modified", "updated"],
];
const MAX_COLUMNS: usize = 32;
const NONE: u8 = 0xff;

/// Used like [`crate::ics::Reader`].
pub struct Reader<'b> {
    line: &'b mut [u8],
    len: usize,
    texts: &'b mut [u8],
    quoted: bool,
    ready: bool,
    cut: bool,
    separator: u8,
    /// What each column of the file is, by place in `COLUMNS`.
    columns: Option<[u8; MAX_COLUMNS]>,
    pub problems: Problems,
}

impl<'b> Reader<'b> {
    /// Two buffers of the same size, as long as the longest line.
    pub fn new(line: &'b mut [u8], texts: &'b mut [u8]) -> Self {
        Reader {
            line,
            len: 0,
            texts,
            quoted: false,
            ready: false,
            cut: false,
            separator: b',',
            columns: None,
            problems: Problems::default(),
        }
    }

    /// As [`crate::ics::Reader::with`].
    pub fn with<'c>(self, line: &'c mut [u8], texts: &'c mut [u8]) -> Reader<'c> {
        let Self { len, quoted, ready, cut, separator, columns, problems, .. } = self;
        Reader { line, len, texts, quoted, ready, cut, separator, columns, problems }
    }

    /// Returns how many bytes were taken. Fewer than given: an item is ready.
    pub fn push(&mut self, input: &[u8]) -> usize {
        for (i, &b) in input.iter().enumerate() {
            if self.ready {
                return i;
            }
            match b {
                0 => continue,
                b'"' => self.quoted ^= true,
                b'\n' if !self.quoted => {
                    self.ready = true;
                    continue;
                }
                _ => {}
            }
            match self.line.get_mut(self.len) {
                Some(to) => {
                    *to = b;
                    self.len += 1;
                }
                None => self.cut = true,
            }
        }
        input.len()
    }

    pub fn end(&mut self) {
        self.ready = true;
    }

    pub fn item(&mut self) -> Option<ReadTask<'_>> {
        if !core::mem::take(&mut self.ready) {
            return None;
        }
        self.quoted = false;
        let len = repair(self.line, 0, core::mem::take(&mut self.len));
        let mut changed = core::mem::take(&mut self.cut);
        let text = crate::wire::text(&self.line[..len]);
        let text = text.strip_suffix('\r').unwrap_or(text);
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        if text.trim().is_empty() {
            return None;
        }
        let columns = match self.columns {
            Some(c) => c,
            None => {
                let count = |s: &u8| text.bytes().filter(|b| b == s).count();
                self.separator = *b",;\t".iter().max_by_key(|s| (count(s), **s == b',')).unwrap_or(&b',');
                let (columns, named) = head(text, self.separator);
                self.columns = Some(columns);
                if named {
                    return None;
                }
                columns
            }
        };
        let r = read(text, self.separator, &columns, self.texts, &mut changed);
        self.problems.changed += u32::from(changed && r.is_some());
        self.problems.skipped += u32::from(r.is_none());
        r
    }
}

/// The raw fields of a line, still with their quotes.
fn split(text: &str, separator: u8) -> impl Iterator<Item = &str> {
    let mut quoted = false;
    text.split(move |c: char| {
        quoted ^= c == '"';
        c == char::from(separator) && !quoted
    })
}

fn unquote(field: &str, w: &mut Writer) {
    let f = field.trim();
    let Some(inner) = f.strip_prefix('"') else { return f.chars().for_each(|c| w.char(c)) };
    let inner = inner.strip_suffix('"').unwrap_or(inner);
    let mut last = false;
    for c in inner.chars() {
        // Two quotes stand for one.
        if c == '"' && !last {
            last = true;
            continue;
        }
        last = false;
        if c != '\r' {
            w.char(c);
        }
    }
}

/// What the columns are, and whether the line named them.
fn head(text: &str, separator: u8) -> ([u8; MAX_COLUMNS], bool) {
    let mut columns = [NONE; MAX_COLUMNS];
    for (c, field) in columns.iter_mut().zip(split(text, separator)) {
        let name = field.trim().trim_matches('"').trim();
        if let Some(i) = COLUMNS.iter().position(|names| names.iter().any(|n| n.eq_ignore_ascii_case(name))) {
            *c = i as u8;
        }
    }
    if columns.contains(&0) {
        return (columns, true);
    }
    columns = [NONE; MAX_COLUMNS];
    columns[0] = 0;
    (columns, false)
}

fn read<'a>(
    text: &str,
    separator: u8,
    columns: &[u8; MAX_COLUMNS],
    texts: &'a mut [u8],
    changed: &mut bool,
) -> Option<ReadTask<'a>> {
    let mut texts = Texts::new(texts);
    let mut r = ReadTask::default();
    let t = &mut r.task;
    for (column, field) in columns.iter().zip(split(text, separator)) {
        if *column == NONE || field.trim().is_empty() {
            continue;
        }
        let v = texts.make(|w| unquote(field, w));
        let is = |names: &[&str]| names.iter().any(|n| n.eq_ignore_ascii_case(v));
        // `false` when a value says nothing we understand.
        let known = match column {
            0 => {
                t.title = v;
                true
            }
            1 => {
                let yes = is(&["1", "x", "yes", "true", "done", "completed", "complete", "finished"]);
                t.done = utc_stamp(v).or(yes.then_some(0));
                yes || t.done.is_some() || is(&["", "0", "no", "false", "open", "todo", "to do", "needs-action"])
            }
            2 => {
                t.priority = match v.as_bytes().first().map(u8::to_ascii_lowercase) {
                    Some(b'1' | b'h' | b'a') => 1,
                    Some(b'2' | b'm' | b'b') => 2,
                    Some(b'3'..=b'9' | b'l' | b'c') => 3,
                    _ => 0,
                };
                t.priority != 0 || is(&["", "0", "none"])
            }
            3 => {
                t.due = parse_day(v);
                t.due.is_some() || v.is_empty()
            }
            4 => {
                t.remind = parse_stamp(v).and_then(|(s, _)| Some(Local { day: s.day, secs: s.secs? }));
                t.remind.is_some() || v.is_empty()
            }
            5 => {
                t.rule = Rule::parse(v);
                t.rule.is_some() || v.is_empty()
            }
            6 => {
                r.category = v;
                true
            }
            7 => {
                r.private = is(&["1", "x", "yes", "true"]);
                r.public = is(&["0", "no", "false"]);
                r.private || r.public || v.is_empty()
            }
            8 => {
                t.notes = v;
                true
            }
            9 => {
                t.uid = v;
                true
            }
            _ => {
                r.modified = utc_stamp(v);
                true
            }
        };
        *changed |= !known;
    }
    *changed |= texts.cut;
    (!r.task.title.is_empty() || !r.task.notes.is_empty()).then_some(r)
}

/// `2026-12-24` with or without a time, `2026/12/24`, `24.12.2026`. A date
/// like 3/4/2026 is not read: nobody can know which is the month.
fn parse_day(v: &str) -> Option<i32> {
    if let Some((s, _)) = parse_stamp(v) {
        return Some(s.day);
    }
    let cut = |sep: char| {
        let mut p = v.split(sep).map(|p| p.trim().parse::<i32>().ok());
        let three = (p.next()??, p.next()??, p.next()??);
        p.next().is_none().then_some(three)
    };
    let (y, m, d) = match (cut('/'), cut('.')) {
        (Some(ymd), _) => ymd,
        (_, Some((d, m, y))) => (y, m, d),
        _ => return None,
    };
    Date::new(y, m.try_into().ok()?, d.try_into().ok()?).map(Date::number)
}

pub fn write_head<W: Write>(out: &mut W) -> fmt::Result {
    out.write_str(HEAD)
}

pub fn write<W: Write>(out: &mut W, meta: &Meta, t: &Task, category: &str) -> fmt::Result {
    quote(out, t.title)?;
    out.write_char(',')?;
    match t.done {
        None => {}
        Some(0) => out.write_str("yes")?,
        Some(t) => write!(out, "{}", UtcStamp(t.into()))?,
    }
    out.write_char(',')?;
    if t.priority != 0 {
        write!(out, "{}", t.priority)?;
    }
    out.write_char(',')?;
    let dashed = |out: &mut W, day: i32| {
        let d = Date::from_number(day);
        write!(out, "{:04}-{:02}-{:02}", d.year, d.month, d.day)
    };
    if let Some(d) = t.due {
        dashed(out, d)?;
    }
    out.write_char(',')?;
    if let Some(r) = t.remind {
        write!(out, "{}", Stamp { day: r.day, secs: Some(r.secs) })?;
    }
    out.write_char(',')?;
    if let Some(r) = &t.rule {
        write!(out, "\"{r}\"")?;
    }
    out.write_char(',')?;
    quote(out, category)?;
    write!(out, ",{},", if meta.private { "yes" } else { "" })?;
    quote(out, t.notes)?;
    out.write_char(',')?;
    if t.uid.is_empty() {
        write!(out, "\"{}\"", Uid("", meta.id))?;
    } else {
        quote(out, t.uid)?;
    }
    write!(out, ",{}\r\n", UtcStamp(meta.modified.into()))
}

fn quote<W: Write>(out: &mut W, s: &str) -> fmt::Result {
    if s.is_empty() {
        return Ok(());
    }
    out.write_char('"')?;
    for (i, part) in s.split('"').enumerate() {
        if i > 0 {
            out.write_str("\"\"")?;
        }
        // A line of a table may go on in the next one; nothing else may be in it.
        part.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).try_for_each(|c| out.write_char(c))?;
    }
    out.write_char('"')
}

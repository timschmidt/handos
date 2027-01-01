//! vCard 3.0 (RFC 2426) and 4.0 (RFC 6350): contacts, in and out. The reader
//! also takes the 2.1 that older phones write.

use crate::lines::{
    Collector, Escaped, Folder, Line, Problems, Texts, Uid, UtcStamp, Writer, lines, parts, quoted_printable, utc_stamp,
};
use crate::record::{Address, Birthday, Contact, Label, Reach, ReachKind, Reaches};
use crate::store::Meta;
use crate::time::{Date, parse_stamp};
use crate::wire::Out;
use core::fmt::{self, Write};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReadContact<'a> {
    pub contact: Contact<'a>,
    pub category: &'a str,
    pub private: bool,
    /// The file says in so many words that it is not private. If it says
    /// nothing, that may be another program that has dropped the line.
    pub public: bool,
    /// When it was last changed, in seconds since 1970, if the file says.
    pub modified: Option<u32>,
}

/// What a phone wants to know of somebody, as short as possible: for a QR code.
/// Without the note if the owner wants that, or it is too long.
pub fn write_short<W: Write>(out: &mut W, c: &Contact, note: bool) -> fmt::Result {
    let mut f = Folder::whole(out);
    f.line(format_args!("BEGIN:VCARD"))?;
    f.line(format_args!("VERSION:3.0"))?;
    person(&mut f, false, c, false)?;
    if note {
        f.text("NOTE", c.notes)?;
    }
    f.line(format_args!("END:VCARD"))
}

/// Used like [`crate::ics::Reader`].
pub struct Reader<'b> {
    lines: Collector<'b>,
    texts: &'b mut [u8],
    pub problems: Problems,
}

impl<'b> Reader<'b> {
    /// Two buffers of the same size; 40 KB each take the longest record.
    pub fn new(lines: &'b mut [u8], texts: &'b mut [u8]) -> Self {
        Reader { lines: Collector::new(lines, &["VCARD"]), texts, problems: Problems::default() }
    }

    /// As [`crate::ics::Reader::with`].
    pub fn with<'c>(self, lines: &'c mut [u8], texts: &'c mut [u8]) -> Reader<'c> {
        Reader { lines: self.lines.with(lines), texts, problems: self.problems }
    }

    /// Returns how many bytes were taken. Fewer than given: an item is ready.
    pub fn push(&mut self, input: &[u8]) -> usize {
        self.lines.push(input)
    }

    pub fn end(&mut self) {
        self.lines.end();
    }

    pub fn item(&mut self) -> Option<ReadContact<'_>> {
        let mut changed = self.lines.cut;
        let (_, text) = self.lines.take()?;
        let c = read(core::str::from_utf8(text).unwrap_or(""), self.texts, &mut changed);
        self.problems.changed += u32::from(changed && c.is_some());
        self.problems.skipped += u32::from(c.is_none());
        c
    }
}

fn put(l: &Line, value: &str, w: &mut Writer) {
    let quoted = l.param("ENCODING").is_some_and(|e| e.eq_ignore_ascii_case("QUOTED-PRINTABLE"))
        || l.has_type("QUOTED-PRINTABLE");
    if quoted { quoted_printable(value, w) } else { w.unescape(value) }
}

fn preferred(l: &Line) -> bool {
    l.has_type("PREF") || l.param("PREF") == Some("1")
}

fn read<'a>(text: &str, texts: &'a mut [u8], changed: &mut bool) -> Option<ReadContact<'a>> {
    let mut texts = Texts::new(texts);
    let mut c = Contact::default();
    let mut r = ReadContact { contact: c, category: "", private: false, public: false, modified: None };
    let mut full = "";
    for l in lines(text) {
        if l.is("N") {
            let mut p = parts(l.value, ';');
            let mut next = || p.next().unwrap_or("").trim();
            let (family, given, more, prefix, suffix) = (next(), next(), next(), next(), next());
            c.family = texts.make(|w| put(&l, family, w));
            c.given = texts.make(|w| {
                put(&l, given, w);
                if !given.is_empty() && !more.is_empty() {
                    w.char(' ');
                }
                put(&l, more, w);
            });
            c.prefix = texts.make(|w| put(&l, prefix, w));
            c.suffix = texts.make(|w| put(&l, suffix, w));
        } else if l.is("FN") {
            full = texts.make(|w| put(&l, l.value.trim(), w));
        } else if l.is("ORG") {
            c.company = texts.make(|w| {
                for p in parts(l.value, ';').map(str::trim).filter(|p| !p.is_empty()) {
                    if !w.is_empty() {
                        w.char(',');
                        w.char(' ');
                    }
                    put(&l, p, w);
                }
            });
        } else if l.is("NICKNAME") {
            c.nick = texts.make(|w| put(&l, l.value, w));
        } else if l.is("TITLE") {
            c.job = texts.make(|w| put(&l, l.value, w));
        } else if l.is("NOTE") {
            c.notes = texts.make(|w| put(&l, l.value, w));
        } else if l.is("UID") {
            c.uid = texts.plain(l.value);
        } else if l.is("CATEGORIES") {
            r.category = texts.plain(parts(l.value, ',').next().unwrap_or("").trim());
        } else if l.is("CLASS") {
            r.public |= l.value.trim().eq_ignore_ascii_case("PUBLIC");
            r.private |= !l.value.trim().eq_ignore_ascii_case("PUBLIC");
        } else if l.is("X-HANDOS-PRIVATE") {
            r.public |= l.value.trim() == "0";
            r.private |= l.value.trim() == "1";
        } else if l.is("X-HANDOS-STAR") {
            c.star = l.value.trim() == "1";
        } else if l.is("REV") {
            r.modified = utc_stamp(l.value.trim());
        } else if l.is("BDAY") {
            c.birthday = birthday(&l);
            *changed |= c.birthday.is_none();
        }
    }
    if c.family.is_empty() && c.given.is_empty() && full != c.company {
        // Only a full name: its last word is taken for the family name.
        (c.given, c.family) = full.rsplit_once(' ').map_or((full, ""), |(g, f)| (g.trim(), f));
    }
    // What is preferred comes first.
    *changed |= texts.cut;
    let mut o = Out::new(texts.left());
    for first in [true, false] {
        for l in lines(text).filter(|l| preferred(l) == first) {
            *changed |= !put_reach(&l, &mut o);
        }
    }
    let stored = o.finish();
    c.reach = Reaches::Stored(stored);
    let empty = [c.family, c.given, c.company, c.nick, c.notes].iter().all(|s| s.is_empty()) && stored.is_empty();
    r.contact = c;
    r.public &= !r.private;
    (!empty).then_some(r)
}

/// Add a way to reach someone, if the line is one. `false` if it did not fit.
fn put_reach(l: &Line, o: &mut Out) -> bool {
    use ReachKind::*;
    let kinds =
        [("TEL", Phone), ("EMAIL", Email), ("ADR", Address), ("URL", Web), ("IMPP", Other), ("X-HANDOS-MESH", Mesh)];
    let Some(kind) = kinds.iter().find(|k| l.is(k.0)).map(|k| k.1) else { return true };
    let label = if l.has_type("FAX") {
        Label::Fax
    } else if l.has_type("CELL") || l.has_type("MOBILE") {
        Label::Mobile
    } else if l.has_type("PAGER") {
        Label::Pager
    } else if l.has_type("WORK") {
        Label::Work
    } else if l.has_type("HOME") {
        Label::Home
    } else if l.has_type("MAIN") {
        Label::Main
    } else {
        Label::None
    };
    let mut b = [0; 512];
    let mut t = Texts::new(&mut b);
    let value = t.make(|w| match kind {
        Address => {
            // Box, extra, street, city, region, code, country; see `record::Address`.
            let mut gaps = 0;
            for i in [2, 3, 4, 5, 6, 0, 1] {
                let p = parts(l.value, ';').nth(i).unwrap_or("").trim();
                if !p.is_empty() {
                    (0..gaps).for_each(|_| w.char(crate::record::Address::SEPARATOR));
                    gaps = 0;
                    put(l, p, w);
                }
                gaps += 1;
            }
        }
        // 4.0 may write numbers as addresses.
        Phone => put(l, l.value.trim().trim_start_matches("tel:"), w),
        _ => put(l, l.value.trim(), w),
    });
    let fits = !t.cut;
    value.is_empty() || (Reach { kind, label, value }.write(o).is_ok() && fits)
}

/// Also without a year: `--0303`, or Apple's year 1604.
fn birthday(l: &Line) -> Option<Birthday> {
    let v = l.value.trim();
    if let Some(d) = v.strip_prefix("--") {
        let digits =
            |i: usize| d.bytes().filter(|b| *b != b'-').nth(i).map(|b| b.wrapping_sub(b'0')).filter(|d| *d < 10);
        let (month, day) = (digits(0)? * 10 + digits(1)?, digits(2)? * 10 + digits(3)?);
        return Date::new(2000, month, day).map(|_| Birthday { year: 0, month, day });
    }
    let d = Date::from_number(parse_stamp(v)?.0.day);
    let year = if l.param("X-APPLE-OMIT-YEAR").is_some() || d.year == 1604 { 0 } else { d.year };
    Some(Birthday { year, month: d.month, day: d.day })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version {
    V3,
    V4,
}

/// Write one contact. A file is any number of them.
pub fn write<W: Write>(out: &mut W, version: Version, meta: &Meta, c: &Contact, category: &str) -> fmt::Result {
    let v4 = version == Version::V4;
    let mut f = Folder::new(out);
    f.line(format_args!("BEGIN:VCARD"))?;
    f.line(format_args!("VERSION:{}", if v4 { "4.0" } else { "3.0" }))?;
    f.line(format_args!("PRODID:-//HandOS//Organiser//EN"))?;
    f.line(format_args!("UID:{}", Uid(c.uid, meta.id)))?;
    f.line(format_args!("REV:{}", UtcStamp(meta.modified.into())))?;
    person(&mut f, v4, c, true)?;
    f.text("NOTE", c.notes)?;
    f.text("CATEGORIES", category)?;
    if c.star {
        f.line(format_args!("X-HANDOS-STAR:1"))?;
    }
    if meta.private {
        // 4.0 has dropped CLASS.
        f.line(format_args!("{}", if v4 { "X-HANDOS-PRIVATE:1" } else { "CLASS:PRIVATE" }))?;
    }
    f.line(format_args!("END:VCARD"))
}

/// Names, birthday and the ways to reach them; `all` of them, or those that
/// other programs know.
fn person<W: Write>(f: &mut Folder<'_, W>, v4: bool, c: &Contact, all: bool) -> fmt::Result {
    let space = if c.given.is_empty() || c.family.is_empty() { "" } else { " " };
    // FN must not be empty.
    let or = [c.company, c.nick].into_iter().chain(c.reach.iter().map(|r| r.value)).find(|s| !s.is_empty());
    let fallback = if c.given.is_empty() && c.family.is_empty() { or.unwrap_or("?") } else { "" };
    let (before, after) = (if c.prefix.is_empty() { "" } else { " " }, if c.suffix.is_empty() { "" } else { " " });
    f.line(format_args!(
        "FN:{}{before}{}{space}{}{}{after}{}",
        Escaped(c.prefix),
        Escaped(c.given),
        Escaped(c.family),
        Escaped(fallback),
        Escaped(c.suffix)
    ))?;
    f.line(format_args!("N:{};{};;{};{}", Escaped(c.family), Escaped(c.given), Escaped(c.prefix), Escaped(c.suffix)))?;
    f.text("NICKNAME", c.nick)?;
    f.text("ORG", c.company)?;
    f.text("TITLE", c.job)?;
    if let Some(b) = c.birthday {
        match (b.year, v4) {
            (0, true) => f.line(format_args!("BDAY:--{:02}{:02}", b.month, b.day))?,
            (0, false) => f.line(format_args!("BDAY;X-APPLE-OMIT-YEAR=1604:1604-{:02}-{:02}", b.month, b.day))?,
            (y, true) => f.line(format_args!("BDAY:{y:04}{:02}{:02}", b.month, b.day))?,
            (y, false) => f.line(format_args!("BDAY:{y:04}-{:02}-{:02}", b.month, b.day))?,
        }
    }
    for r in c.reach.iter() {
        let kind = match r.label {
            Label::None => "",
            Label::Mobile => ";TYPE=cell",
            Label::Home => ";TYPE=home",
            Label::Work => ";TYPE=work",
            Label::Main => ";TYPE=main",
            Label::Fax => ";TYPE=fax",
            Label::Pager => ";TYPE=pager",
        };
        let value = Escaped(r.value);
        match r.kind {
            ReachKind::Phone if v4 => f.line(format_args!("TEL;VALUE=text{kind}:{value}"))?,
            ReachKind::Phone => f.line(format_args!("TEL{kind}:{value}"))?,
            ReachKind::Email => f.line(format_args!("EMAIL{kind}:{value}"))?,
            ReachKind::Address => {
                let a = Address::parse(r.value);
                let [post_box, extra, street] = [a.post_box, a.extra, a.street].map(Escaped);
                let [city, region, code, country] = [a.city, a.region, a.code, a.country].map(Escaped);
                f.line(format_args!("ADR{kind}:{post_box};{extra};{street};{city};{region};{code};{country}"))?
            }
            ReachKind::Web => f.line(format_args!("URL{kind}:{value}"))?,
            ReachKind::Mesh if !all => {}
            ReachKind::Mesh => f.line(format_args!("X-HANDOS-MESH{kind}:{value}"))?,
            ReachKind::Other => f.line(format_args!("IMPP{kind}:{value}"))?,
        }
    }
    Ok(())
}

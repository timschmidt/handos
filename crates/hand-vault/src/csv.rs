//! Reads the CSV files that other password managers write.
//!
//! The first line names the columns; every known program is told by those
//! names, so none has to be chosen. A column that is not known becomes a
//! field of its own, and one that does not fit is reported: nothing is
//! dropped in silence. The names come from the programs' public
//! documentation, not from files that they wrote.
//!
//! The file itself holds all passwords in the clear. Overwriting it on a
//! memory card does not reliably remove it, and the owner should be told.
//!
//! No input here: the caller feeds bytes.

use crate::entry::{Entry, Field, Head, Kind, MAX_TITLE, Role};
use crate::{Error, cut};
use zeroize::Zeroize;

pub const MAX_COLUMNS: usize = 48;
/// Enough for the names of all columns.
pub const HEADER: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Column {
    Title,
    User,
    Password,
    Url,
    Notes,
    Otp,
    Favourite,
    /// Of no use elsewhere: internal numbers, times.
    Skip,
    /// Kept under the name it has.
    Other,
}

/// Names in lower case, without spaces, hyphens and underscores.
const NAMES: &[(&str, Column)] = &[
    // Bitwarden: folder, favorite, type, name, notes, fields, reprompt, login_uri, ...
    ("name", Column::Title),
    ("notes", Column::Notes),
    ("loginuri", Column::Url),
    ("loginusername", Column::User),
    ("loginpassword", Column::Password),
    ("logintotp", Column::Otp),
    ("favorite", Column::Favourite),
    ("reprompt", Column::Skip),
    ("type", Column::Skip),
    // 1Password, Apple, KeePassXC: Title, Url, Username, Password, OTPAuth, Notes, TOTP
    ("title", Column::Title),
    ("url", Column::Url),
    ("urls", Column::Url),
    ("username", Column::User),
    ("password", Column::Password),
    ("otpauth", Column::Otp),
    ("totp", Column::Otp),
    ("icon", Column::Skip),
    ("lastmodified", Column::Skip),
    ("created", Column::Skip),
    ("archived", Column::Skip),
    // KeePass: Account, Login Name, Password, Web Site, Comments
    ("account", Column::Title),
    ("loginname", Column::User),
    ("website", Column::Url),
    ("comments", Column::Notes),
    // LastPass: url, username, password, totp, extra, name, grouping, fav
    ("extra", Column::Notes),
    ("fav", Column::Favourite),
    // Chrome and Edge: name, url, username, password, note
    ("note", Column::Notes),
    // Firefox: url, username, password, httpRealm, formActionOrigin, guid, time...
    ("formactionorigin", Column::Skip),
    ("guid", Column::Skip),
    ("timecreated", Column::Skip),
    ("timelastused", Column::Skip),
    ("timepasswordchanged", Column::Skip),
    // Dashlane: username, username2, username3, title, password, note, url, category, otpSecret / otpUrl
    ("otpsecret", Column::Otp),
    ("otpurl", Column::Otp),
    // Proton Pass: type, name, url, email, username, password, note, totp, createTime, modifyTime, vault
    ("createtime", Column::Skip),
    ("modifytime", Column::Skip),
];

fn column(name: &str) -> Column {
    let letters = |s: &str| {
        let mut b = [0u8; 24];
        let mut n = 0;
        for c in s.bytes().filter(|c| !matches!(c, b' ' | b'-' | b'_')) {
            *b.get_mut(n)? = c.to_ascii_lowercase();
            n += 1;
        }
        Some((b, n))
    };
    let Some((b, n)) = letters(name) else { return Column::Other };
    NAMES.iter().find(|(known, _)| known.as_bytes() == &b[..n]).map_or(Column::Other, |(_, c)| *c)
}

/// What [`Csv::feed`] came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// All bytes are taken; more are needed.
    More,
    /// A line is complete: call [`Csv::entry`], then feed the rest.
    Row,
    /// A line was longer than the buffer or had too many columns; it is left out.
    TooLong,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// At the start of a cell.
    Start,
    Plain,
    Quoted,
    /// After a quote inside a quoted cell: the end, or half of a double one.
    Quote,
    /// After a backslash, in files that use it.
    Escape,
}

/// `row` holds one line at a time; it is wiped when dropped.
pub struct Csv<'b> {
    row: &'b mut [u8],
    len: usize,
    ends: [u32; MAX_COLUMNS],
    cells: usize,
    state: State,
    too_long: bool,
    header: [u8; HEADER],
    header_ends: [u16; MAX_COLUMNS],
    columns: [Column; MAX_COLUMNS],
    count: usize,
    /// KeePass writes \" and \\ where others write "".
    backslash: bool,
    /// A line is ready and has not been taken.
    ready: bool,
    line: u32,
}

impl Drop for Csv<'_> {
    fn drop(&mut self) {
        self.row.zeroize();
    }
}

impl<'b> Csv<'b> {
    /// 36 KB hold any line that fits into an entry.
    pub fn new(row: &'b mut [u8]) -> Self {
        Csv {
            row,
            len: 0,
            ends: [0; MAX_COLUMNS],
            cells: 0,
            state: State::Start,
            too_long: false,
            header: [0; HEADER],
            header_ends: [0; MAX_COLUMNS],
            columns: [Column::Other; MAX_COLUMNS],
            count: 0,
            backslash: false,
            ready: false,
            line: 0,
        }
    }

    /// Lines read so far, the one with the names included.
    pub fn line(&self) -> u32 {
        self.line
    }

    /// Reads on, and says how many bytes it took.
    /// [`Error::Malformed`]: the first line names no password, code or note.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<(usize, Step), Error> {
        if self.ready {
            self.clear();
        }
        for (i, &b) in bytes.iter().enumerate() {
            if self.byte(b)
                && let Some(step) = self.row_done()?
            {
                return Ok((i + 1, step));
            }
        }
        Ok((bytes.len(), Step::More))
    }

    /// At the end of the file: the last line may have no line end.
    pub fn finish(&mut self) -> Result<Step, Error> {
        if self.ready {
            self.clear();
        }
        if self.len == 0 && self.cells == 0 && self.state == State::Start && !self.too_long {
            return Ok(Step::More);
        }
        self.end_cell();
        Ok(self.row_done()?.unwrap_or(Step::More))
    }

    fn clear(&mut self) {
        if let Some(b) = self.row.get_mut(..self.len) {
            b.zeroize();
        }
        (self.len, self.cells, self.state) = (0, 0, State::Start);
        (self.too_long, self.ready) = (false, false);
    }

    fn put(&mut self, b: u8) {
        match self.row.get_mut(self.len) {
            Some(to) => {
                *to = b;
                self.len += 1;
            }
            None => self.too_long = true,
        }
    }

    fn end_cell(&mut self) {
        self.state = State::Start;
        match self.ends.get_mut(self.cells) {
            Some(end) => {
                *end = self.len as u32;
                self.cells += 1;
            }
            None => self.too_long = true,
        }
    }

    /// Whether this byte ended a line.
    fn byte(&mut self, b: u8) -> bool {
        match (self.state, b) {
            (State::Start | State::Plain | State::Quote, b',') => self.end_cell(),
            (State::Start | State::Plain | State::Quote, b'\n') => {
                // An empty line is no line.
                if self.cells == 0 && self.len == 0 && self.state == State::Start {
                    return false;
                }
                // A line end of two bytes left its first in an unquoted cell.
                if self.state == State::Plain && self.row[..self.len].last() == Some(&b'\r') {
                    self.len -= 1;
                }
                self.end_cell();
                return true;
            }
            // Only as part of a line end.
            (State::Start | State::Quote, b'\r') => {}
            (State::Start, b'"') => self.state = State::Quoted,
            (State::Quoted, b'\\') if self.backslash => self.state = State::Escape,
            (State::Quoted, b'"') => self.state = State::Quote,
            (State::Quote, b'"') => {
                self.put(b'"');
                self.state = State::Quoted;
            }
            (State::Escape | State::Quoted, _) => {
                self.put(b);
                self.state = State::Quoted;
            }
            // Some text after a closing quote is a mistake of the writer; keep it.
            (State::Start | State::Plain | State::Quote, _) => {
                self.put(b);
                self.state = State::Plain;
            }
        }
        false
    }

    fn row_done(&mut self) -> Result<Option<Step>, Error> {
        self.line += 1;
        if self.count == 0 {
            self.names()?;
            self.clear();
            return Ok(None);
        }
        if self.too_long {
            self.clear();
            return Ok(Some(Step::TooLong));
        }
        self.ready = true;
        Ok(Some(Step::Row))
    }

    fn cell(&self, i: usize) -> &[u8] {
        if i >= self.cells {
            return &[];
        }
        let from = i.checked_sub(1).map_or(0, |i| self.ends[i] as usize);
        self.row.get(from..self.ends[i] as usize).unwrap_or(&[])
    }

    fn name(&self, i: usize) -> &str {
        let from = i.checked_sub(1).map_or(0, |i| usize::from(self.header_ends[i]));
        core::str::from_utf8(self.header.get(from..self.header_ends[i].into()).unwrap_or(&[])).unwrap_or("")
    }

    fn names(&mut self) -> Result<(), Error> {
        // Some programs mark the file as UTF-8.
        let mark = if self.row.starts_with(b"\xef\xbb\xbf") { 3 } else { 0 };
        // The mark stands before the first quote and so ends up outside it.
        let len = self.len.checked_sub(mark).filter(|n| *n <= HEADER && !self.too_long).ok_or(Error::Malformed)?;
        self.header[..len].copy_from_slice(&self.row[mark..self.len]);
        let trim = |s: &str| s.trim_matches('"').len();
        for i in 0..self.cells {
            self.header_ends[i] = (self.ends[i] as usize).saturating_sub(mark) as u16;
        }
        self.count = self.cells;
        if mark > 0 && self.header.first() == Some(&b'"') {
            // A quoted first name after the mark was read as it stands.
            let first = usize::from(self.header_ends[0]);
            let inner = trim(core::str::from_utf8(&self.header[..first]).unwrap_or(""));
            self.header.copy_within(1..1 + inner, 0);
            self.header.copy_within(first..len, inner);
            let gone = (first - inner) as u16;
            self.header_ends[..self.cells].iter_mut().for_each(|e| *e -= gone);
        }
        for i in 0..self.count {
            self.columns[i] = column(self.name(i));
        }
        let keepass = ["Account", "Login Name", "Password", "Web Site", "Comments"];
        self.backslash = self.count == keepass.len() && (0..self.count).all(|i| self.name(i) == keepass[i]);
        let known = |c: &Column| matches!(c, Column::Password | Column::Otp | Column::Notes);
        if self.columns[..self.count].iter().any(known) { Ok(()) } else { Err(Error::Malformed) }
    }

    /// The cells of one kind that are not empty.
    fn cells(&self, column: Column) -> impl Iterator<Item = (usize, &str)> {
        (0..self.count).filter(move |i| self.columns[*i] == column).filter_map(|i| {
            let text = core::str::from_utf8(self.cell(i)).ok()?;
            (!text.is_empty()).then_some((i, text))
        })
    }

    /// The entry of the line that is complete, in `buf`. `None` for a line
    /// without contents. [`Error::Malformed`] if it is not UTF-8.
    pub fn entry<'e>(&self, buf: &'e mut [u8]) -> Result<Option<Entry<'e>>, Error> {
        if !self.ready {
            return Ok(None);
        }
        if (0..self.cells).any(|i| core::str::from_utf8(self.cell(i)).is_err()) {
            return Err(Error::Malformed);
        }
        if (0..self.cells).all(|i| self.cell(i).is_empty()) {
            return Ok(None);
        }
        let first = |c| self.cells(c).next().map_or("", |(_, text)| text);
        // LastPass gives this address to its notes.
        let urls = || self.cells(Column::Url).filter(|(_, u)| *u != "http://sn");
        let url = urls().next().map_or("", |(_, u)| u);
        let (user, password, otp) = (first(Column::User), first(Column::Password), first(Column::Otp));
        let title = Some(first(Column::Title)).filter(|t| !t.is_empty()).unwrap_or(host(url));
        let title = if title.is_empty() { user } else { title };
        let kind = match (user.is_empty() && password.is_empty() && url.is_empty(), otp.is_empty()) {
            (true, true) => Kind::NOTE,
            (true, false) => Kind::CODE,
            _ => Kind::LOGIN,
        };
        let favourite = matches!(first(Column::Favourite), "1" | "true" | "True" | "TRUE");
        let mut e = Entry::new(buf, &Head { favourite, ..Head::new(kind, title, user) })?;
        if title.len() > MAX_TITLE {
            e.push(&Field::custom("Title", title, false))?;
        }
        for (_, v) in self.cells(Column::User) {
            e.push(&Field::new(Role::USER, v))?;
        }
        for (_, v) in self.cells(Column::Password) {
            e.push(&Field::new(Role::PASSWORD, v))?;
        }
        for (_, v) in urls() {
            e.push(&Field::new(Role::URL, v))?;
        }
        for (i, v) in self.cells(Column::Otp) {
            match e.push_otp(v) {
                // For example Steam's own form: keep what cannot be used.
                Err(Error::Malformed) => e.push(&Field::custom(self.name(i), v, true))?,
                r => r?,
            }
        }
        for (i, v) in self.cells(Column::Other) {
            e.push(&Field::custom(self.name(i), v, false))?;
        }
        // Cells without a column.
        for i in self.count..self.cells {
            let v = core::str::from_utf8(self.cell(i)).unwrap_or("");
            if !v.is_empty() {
                e.push(&Field::custom("", v, true))?;
            }
        }
        for (_, v) in self.cells(Column::Notes) {
            e.push(&Field::new(Role::NOTES, v))?;
        }
        Ok(Some(e))
    }
}

/// `https://www.example.org/login` gives `example.org`.
fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    cut(host.strip_prefix("www.").unwrap_or(host), MAX_TITLE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Xorshift, hex};

    type Found = (Kind, bool, String, String, Vec<(Role, String, String)>);

    fn found(e: &Entry) -> Found {
        let h = e.head().unwrap();
        let fields = e.fields().map(|f| {
            let v = if f.role == Role::OTP { e.code(59).unwrap().0.as_str().into() } else { f.text().unwrap().into() };
            (f.role, f.label.into(), v)
        });
        (h.kind, h.favourite, h.title.into(), h.subtitle.into(), fields.collect())
    }

    /// Feeds pieces of the given size.
    fn read(file: &[u8], size: usize, row: usize) -> Result<(Vec<Found>, usize), Error> {
        let (mut row, mut buf) = (vec![0; row], vec![0; 40_000]);
        let mut csv = Csv::new(&mut row);
        let (mut all, mut lost) = (vec![], 0);
        let mut take = |csv: &Csv, step| match step {
            Step::Row => all.extend(csv.entry(&mut buf).ok().flatten().map(|e| found(&e))),
            Step::TooLong => lost += 1,
            Step::More => {}
        };
        for mut piece in file.chunks(size) {
            while !piece.is_empty() {
                let (n, step) = csv.feed(piece)?;
                piece = &piece[n..];
                take(&csv, step);
            }
        }
        let step = csv.finish()?;
        take(&csv, step);
        drop(csv);
        assert!(row.iter().all(|b| *b == 0), "not wiped");
        Ok((all, lost))
    }

    fn one(file: &str) -> Found {
        let (mut all, lost) = read(file.as_bytes(), 7, 1000).unwrap();
        assert_eq!((all.len(), lost), (1, 0), "{file}");
        all.remove(0)
    }

    /// Lines in the form each program documents. "JBSWY3DPEHPK3PXP" gives 996554 at second 59.
    #[test]
    fn known_programs() {
        let login = |fields: Vec<(Role, &str, &str)>| -> Found {
            let fields = fields.iter().map(|(r, l, v)| (*r, l.to_string(), v.to_string())).collect();
            (Kind::LOGIN, false, "Forge".into(), "me".into(), fields)
        };
        let (user, password) = ((Role::USER, "", "me"), (Role::PASSWORD, "", "p,\"w"));
        let (url, otp) = ((Role::URL, "", "https://forge.example.org/"), (Role::OTP, "", "996554"));
        let note = (Role::NOTES, "", "a\nb");
        assert_eq!(
            one(
                "folder,favorite,type,name,notes,fields,reprompt,login_uri,login_username,login_password,login_totp\r\n\
                 Work,,login,Forge,\"a\nb\",,0,https://forge.example.org/,me,\"p,\"\"w\",JBSW Y3DP EHPK 3PXP\r\n"
            ),
            login(vec![user, password, url, otp, (Role::CUSTOM, "folder", "Work"), note])
        );
        assert_eq!(
            one("Title,Url,Username,Password,OTPAuth,Favorite,Archived,Tags,Notes\n\
                 Forge,https://forge.example.org/,me,\"p,\"\"w\",otpauth://totp/F:me?secret=JBSWY3DPEHPK3PXP,false,false,,\"a\nb\""),
            login(vec![user, password, url, otp, note])
        );
        assert_eq!(
            one(
                "\"Group\",\"Title\",\"Username\",\"Password\",\"URL\",\"Notes\",\"TOTP\",\"Icon\",\"Last Modified\",\"Created\"\n\
                 \"Root\",\"Forge\",\"me\",\"p,\"\"w\",\"https://forge.example.org/\",\"a\nb\",\"\",\"0\",\"2026\",\"2025\"\n"
            ),
            login(vec![user, password, url, (Role::CUSTOM, "Group", "Root"), note])
        );
        assert_eq!(
            one("\"Account\",\"Login Name\",\"Password\",\"Web Site\",\"Comments\"\r\n\
                 \"Forge\",\"me\",\"p,\\\"w\",\"https://forge.example.org/\",\"a\nb\"\r\n"),
            login(vec![user, password, url, note])
        );
        assert_eq!(
            one("url,username,password,totp,extra,name,grouping,fav\n\
                 https://forge.example.org/,me,\"p,\"\"w\",JBSWY3DPEHPK3PXP,\"a\nb\",Forge,,0\n"),
            login(vec![user, password, url, otp, note])
        );
        assert_eq!(
            one("name,url,username,password,note\nForge,https://forge.example.org/,me,\"p,\"\"w\",\"a\nb\"\n"),
            login(vec![user, password, url, note])
        );
        // Firefox has no titles: the address gives one.
        let f = one("\"url\",\"username\",\"password\",\"httpRealm\",\"formActionOrigin\",\"guid\",\"timeCreated\"\n\
                     \"https://www.example.org\",\"me\",\"pw\",,\"https://example.org\",\"{1}\",\"17\"\n");
        assert_eq!((f.2.as_str(), f.4.len()), ("example.org", 3));
    }

    #[test]
    fn kinds_and_leftovers() {
        let h = "url,username,password,totp,extra,name,grouping,fav\n";
        let (kind, favourite, title, _, fields) = one(&format!("{h}http://sn,,,,secret text,Alarm,,1\n"));
        assert_eq!((kind, favourite, title.as_str(), fields.len()), (Kind::NOTE, true, "Alarm", 1));
        assert_eq!(one(&format!("{h},,,GEZDGNBV,,Mail,,\n")).0, Kind::CODE);
        // A code of a form not known here is kept as it is, and hidden.
        let f = one(&format!("{h},me,pw,steam://ABC,,Games,,\n"));
        assert!(f.4.contains(&(Role::CUSTOM, "totp".into(), "steam://ABC".into())));
        // More cells than names; no cells at all; empty lines.
        let f = one(&format!("\n{h}\n\n,,,,,,,\n,me,pw,,,Shop,,,surplus\n\n"));
        assert_eq!(f.4.last().unwrap().2, "surplus");
        // A title too long for the list is kept whole.
        let long = "é".repeat(100);
        let f = one(&format!("{h},me,pw,,,{long},,\n"));
        assert_eq!((f.2.len(), &f.4[0].2), (MAX_TITLE, &long));
        // With the mark for UTF-8, and a quoted first name.
        for first in ["name", "\"name\""] {
            assert_eq!(one(&format!("\u{feff}{first},\"password\"\r\nShop,pw")).2, "Shop");
        }
        assert_eq!(one("name,password\nShop,\"pw\r\"\r\n").4[0].2, "pw\r", "a quoted line end stays");
        for bad in ["", "a,b,c\n1,2,3\n", "\0\0\0\n"] {
            assert!(read(bad.as_bytes(), 9, 100).map_or(true, |(all, _)| all.is_empty()), "{bad}");
        }
        assert_eq!(read(b"first,second\n1,2\n", 9, 100).err(), Some(Error::Malformed));
    }

    #[test]
    fn a_line_too_long_is_reported() {
        let file = format!("name,password\nA,1\nB,{}\nC,3\n", "x".repeat(100));
        let (all, lost) = read(file.as_bytes(), 10, 60).unwrap();
        assert_eq!((all.len(), lost), (2, 1));
        let (all, lost) = read(format!("name,password\nA,1{}\nC,3\n", ",".repeat(60)).as_bytes(), 10, 100).unwrap();
        assert_eq!((all.len(), lost), (1, 1));
    }

    /// 300 lines of awkward text, written by Python's csv module.
    #[test]
    fn against_python() {
        let file = include_bytes!("../tests/data/random.csv");
        let want: Vec<Vec<String>> = include_str!("../tests/data/random-csv.txt")
            .lines()
            .map(|l| l.split(' ').map(|c| String::from_utf8(hex(c)).unwrap()).collect())
            .collect();
        for size in [1, 13, file.len()] {
            let (all, lost) = read(file, size, 2000).unwrap();
            assert_eq!((all.len(), lost), (want.len(), 0));
            for (f, w) in all.iter().zip(&want) {
                let get = |role, label: &str| {
                    let hit = f.4.iter().find(|(r, l, _)| *r == role && l == label);
                    hit.map_or(String::new(), |(_, _, v)| v.clone())
                };
                let got = [
                    get(Role::CUSTOM, "Group"),
                    f.2.clone(),
                    get(Role::USER, ""),
                    get(Role::PASSWORD, ""),
                    get(Role::URL, ""),
                    get(Role::NOTES, ""),
                    get(Role::CUSTOM, "Odd one"),
                ];
                assert_eq!(got[..], w[..]);
            }
        }
    }

    #[test]
    fn random_bytes() {
        let mut x = Xorshift(12);
        let start = include_bytes!("../tests/data/random.csv");
        for round in 0..3000 {
            let mut f = start[..x.below(3000)].to_vec();
            for _ in 0..x.below(20) {
                let at = x.below(f.len());
                if let Some(b) = f.get_mut(at) {
                    *b = if round % 2 == 0 { x.next() as u8 } else { b"\",\n\r\\"[x.below(5)] };
                }
            }
            let _ = read(&f, 1 + x.below(100), 200 * (round % 3));
        }
    }
}

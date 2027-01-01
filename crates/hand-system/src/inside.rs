//! The small shell of the device itself: what is on the card, how the device
//! is, and whether something in the network answers.
//!
//! It reads, and changes nothing, so nothing in it has to ask. What is on the
//! card is read by [`Inside::step`], a piece at a time and whenever the card
//! is free; what goes over the network takes the way of an SSH connection, as
//! [`Probe`].

use crate::ssh::Probe;
use crate::{Work, hosts};
use core::fmt::Write;
use hand_apps::strings::Strings;
use hand_fs::{BlockDevice, DirCursor, DirEntry, Error, File, OpenMode, Volume};
use hand_ui::{Str, text};

/// Lines that the arrows bring back.
const PAST: usize = 4;
/// Bytes of a file at once.
const PIECE: usize = 512;
/// Names of a folder at once.
const NAMES: usize = 8;

type Typed = Str<120>;
type Path = Str<250>;

/// What is being done on the card.
enum Job {
    /// The folder is there, and becomes the present one.
    Enter,
    List(Option<DirCursor>),
    Show(Option<File>),
}

/// What is known where the radios, the battery and the last crash are.
#[derive(Clone, Copy)]
pub(crate) enum Tell {
    Status,
    Radios,
    /// What has failed.
    Faults,
}

/// What somebody else has to say or do.
pub(crate) enum Ask {
    Tell(Tell),
    Probe(Probe, hosts::Place, Str<64>),
    /// What was asked about is not wanted any more.
    Stop,
}

/// What the keys have led to.
pub(crate) enum Next {
    Nothing,
    Ask(Ask),
    /// It ends.
    Exit,
}

/// See the [module's](self) description. 4 KB, for PSRAM.
pub(crate) struct Inside {
    line: Typed,
    past: [Typed; PAST],
    /// How many lines back the arrows are.
    back: usize,
    /// Letters of the line that are to be seen, and in a row of the terminal.
    drawn: usize,
    pub(crate) columns: usize,
    /// The beginning of a letter, or of what an arrow sends.
    rest: Str<8>,
    letters: Letters,
    folder: Path,
    job: Option<Job>,
    /// What `job` is about.
    path: Path,
    /// The network has been asked.
    pub(crate) waits: bool,
    entry: DirEntry,
    piece: [u8; PIECE],
}

/// Puts letters together from single bytes.
struct Letters {
    bytes: [u8; 4],
    len: usize,
}

impl Letters {
    const NEW: Self = Self { bytes: [0; 4], len: 0 };

    /// The letter that ends with this byte. What is no UTF-8 is U+FFFD.
    fn add(&mut self, b: u8) -> Option<char> {
        if !(0x80..0xc0).contains(&b) {
            self.len = 0;
        }
        self.bytes[self.len] = b;
        self.len += 1;
        let c = match core::str::from_utf8(&self.bytes[..self.len]) {
            Ok(s) => s.chars().next(),
            // None has more than four, so there is always room for the next.
            Err(e) if e.error_len().is_none() => return None,
            Err(_) => Some(char::REPLACEMENT_CHARACTER),
        };
        self.len = 0;
        c
    }
}

/// Takes `\n` for a whole new line, which the terminal does not.
pub(crate) struct Lines<F: FnMut(&[u8])>(pub F);

impl<F: FnMut(&[u8])> Write for Lines<F> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for (i, line) in s.split('\n').enumerate() {
            if i > 0 {
                self.0(b"\r\n");
            }
            self.0(line.as_bytes());
        }
        Ok(())
    }
}

/// The folder or file that `name` is, seen from `folder`. Without `/` at the
/// end, but for the root. None if it is too long.
fn path(folder: &str, name: &str) -> Option<Path> {
    let mut out = Path::new();
    out.push('/');
    let from = if name.starts_with('/') { "" } else { folder };
    for part in from.split('/').chain(name.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                let end = out.trim_end_matches('/').rfind('/').unwrap_or(0);
                out = out[..=end].into();
            }
            p => {
                if out.len() + p.len() + 1 >= 250 {
                    return None;
                }
                out.push_str(p);
                out.push('/');
            }
        }
    }
    if out.len() > 1 {
        let end = out.len() - 1;
        out = out[..end].into();
    }
    Some(out)
}

/// An address as people write or copy it: `example.org`, `example.org:8080`,
/// `http://example.org/page`.
fn address(of: &str, port: u16) -> Option<(hosts::Place, &str)> {
    let of = of.strip_prefix("http://").unwrap_or(of);
    let (host, page) = of.split_at(of.find('/').unwrap_or(of.len()));
    let (host, port) = match host.split_once(':') {
        Some((h, p)) => (h, p.parse().ok().filter(|p| *p != 0)?),
        None => (host, port),
    };
    let fits = !host.is_empty() && host.len() <= 64 && page.len() <= 64;
    let plain = |s: &str| s.bytes().all(|b| b.is_ascii_graphic());
    (fits && plain(host) && plain(page)).then(|| (hosts::Place { address: host.into(), port, via: None }, page))
}

impl Inside {
    pub(crate) const fn new() -> Self {
        Self {
            line: Str::new(),
            past: [const { Str::new() }; PAST],
            back: 0,
            drawn: 0,
            columns: 40,
            rest: Str::new(),
            letters: Letters::NEW,
            folder: Str::new(),
            job: None,
            path: Str::new(),
            waits: false,
            entry: DirEntry::new(),
            piece: [0; PIECE],
        }
    }

    /// Begins anew, and forgets what was typed.
    pub(crate) fn begin(&mut self, out: &mut impl Write, s: &Strings) {
        self.forget();
        _ = out.write_str(s.inside_hello);
        self.prompt(out);
    }

    pub(crate) fn forget(&mut self) {
        self.line.wipe();
        self.past.iter_mut().for_each(Str::wipe);
        self.piece.fill(0);
        (self.back, self.letters, self.job, self.waits) = (0, Letters::NEW, None, false);
        self.rest.wipe();
        self.folder = "/".into();
    }

    /// The name of the folder, which stands in front of the line.
    fn place(&self) -> &str {
        self.folder.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("/")
    }

    fn prompt(&mut self, out: &mut impl Write) {
        self.drawn = 0;
        _ = write!(out, "\x1b[1m{}\x1b[0m $ ", self.place());
    }

    /// The network has answered, or it will not. `why`: what went wrong.
    pub(crate) fn answered(&mut self, why: &str, out: &mut impl Write) {
        if core::mem::take(&mut self.waits) {
            self.end(why, out);
        }
    }

    fn end(&mut self, why: &str, out: &mut impl Write) {
        self.job = None;
        if !why.is_empty() {
            _ = writeln!(out, "{why}");
        }
        self.prompt(out);
    }

    /// Ends what runs. True if the network was asked.
    pub(crate) fn stop(&mut self, out: &mut impl Write) -> bool {
        let waits = core::mem::take(&mut self.waits);
        if waits || self.job.is_some() {
            self.end("", out);
        }
        waits
    }

    /// The card is gone, and with it where we were on it.
    pub(crate) fn card_is_out(&mut self, out: &mut impl Write, s: &Strings) {
        if self.job.is_some() {
            self.end(s.inside_no_card, out);
        }
    }

    /// Takes what was typed, until something is to be done. Returns how many
    /// of the bytes.
    pub(crate) fn typed(&mut self, bytes: &[u8], card: bool, out: &mut impl Write, s: &Strings) -> (usize, Next) {
        for (i, b) in bytes.iter().enumerate() {
            if self.job.is_some() || self.waits {
                // Whatever is typed meanwhile is lost, but for Ctrl-C.
                if *b == 3 {
                    _ = out.write_str("^C\n");
                    if self.stop(out) {
                        return (i + 1, Next::Ask(Ask::Stop));
                    }
                }
                continue;
            }
            let Some(c) = self.letter(*b) else { continue };
            match self.key(c, card, out, s) {
                Next::Nothing => {}
                next => return (i + 1, next),
            }
        }
        (bytes.len(), Next::Nothing)
    }

    /// Puts the bytes of a letter together. The arrows up and down come as
    /// U+2191 and U+2193, and whatever else begins with Escape does not come.
    fn letter(&mut self, b: u8) -> Option<char> {
        if !self.rest.is_empty() {
            // ESC [ A or, in another mode, ESC O A.
            let first = self.rest.len() == 1;
            if first && matches!(b, b'[' | b'O') {
                self.rest.push(b.into());
                return None;
            }
            if !first && !(0x40..0x7f).contains(&b) && b >= 0x20 && self.rest.len() < 8 {
                self.rest.push('.');
                return None;
            }
            self.rest.clear();
            return match b {
                b'A' if !first => Some('↑'),
                b'B' if !first => Some('↓'),
                _ => None,
            };
        }
        if b == 0x1b {
            self.rest.push('.');
            return None;
        }
        self.letters.add(b)
    }

    /// Draws the line anew that has changed elsewhere than at its end. It may
    /// have taken several rows, and the screen may have moved up for them.
    fn show(&mut self, out: &mut impl Write) {
        // Behind a full row the cursor still stands in it.
        let before = (self.place().chars().count() + 3 + self.drawn).saturating_sub(1);
        let up = before / self.columns.max(1);
        if up > 0 {
            _ = write!(out, "\x1b[{up}A");
        }
        _ = out.write_str("\r\x1b[J");
        self.prompt(out);
        _ = out.write_str(&self.line);
        self.drawn = self.line.chars().count();
    }

    fn key(&mut self, c: char, card: bool, out: &mut impl Write, s: &Strings) -> Next {
        match c {
            '\r' | '\n' => {
                _ = out.write_str("\n");
                let line = core::mem::take(&mut self.line);
                self.back = 0;
                if !line.trim().is_empty() && self.past[0] != line {
                    self.past.rotate_right(1);
                    self.past[0] = line;
                }
                return match self.run(line.trim(), card, out, s) {
                    Ok(Some(next)) => next,
                    // It says more once it knows.
                    Ok(None) if self.job.is_some() => Next::Nothing,
                    Ok(None) => {
                        self.prompt(out);
                        Next::Nothing
                    }
                    Err(why) => {
                        self.end(why, out);
                        Next::Nothing
                    }
                };
            }
            '\x7f' | '\x08' => {
                if let Some((last, _)) = self.line.char_indices().next_back() {
                    self.line = self.line[..last].into();
                    self.show(out);
                }
            }
            '\x03' => {
                self.line.clear();
                _ = out.write_str("^C\n");
                self.prompt(out);
            }
            '\x0c' => {
                _ = out.write_str("\x1b[H\x1b[2J");
                self.drawn = 0;
                self.show(out);
            }
            '\x15' => {
                self.line.clear();
                self.show(out);
            }
            '\x04' if self.line.is_empty() => return Next::Exit,
            '↑' | '↓' => {
                let most = self.past.iter().take_while(|l| !l.is_empty()).count();
                self.back = if c == '↑' { (self.back + 1).min(most) } else { self.back.saturating_sub(1) };
                self.line = self.back.checked_sub(1).map_or(Str::new(), |b| self.past[b]);
                self.show(out);
            }
            c if !c.is_control() && self.line.len() + c.len_utf8() <= 120 => {
                self.line.push(c);
                self.drawn += 1;
                _ = out.write_str(c.encode_utf8(&mut [0; 4]));
            }
            _ => {}
        }
        Next::Nothing
    }

    /// `Ok(None)`: it has said all, unless there is a job now.
    fn run(&mut self, line: &str, card: bool, out: &mut impl Write, s: &Strings) -> Result<Option<Next>, &'static str> {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        let rest = rest.trim();
        let probe = |p: Probe, port: u16| {
            let (at, page) = address(rest, port).ok_or(s.inside_what_address)?;
            Ok::<_, &'static str>((p, at, page.into()))
        };
        let (probe, at, page) = match word {
            "" => return Ok(None),
            "help" | "?" => {
                _ = out.write_str(s.inside_help);
                return Ok(None);
            }
            "pwd" => {
                _ = writeln!(out, "{}", self.folder);
                return Ok(None);
            }
            "clear" => {
                _ = out.write_str("\x1b[H\x1b[2J");
                return Ok(None);
            }
            "exit" => return Ok(Some(Next::Exit)),
            "status" | "radio" | "log" => {
                self.waits = true;
                return Ok(Some(Next::Ask(Ask::Tell(match word {
                    "status" => Tell::Status,
                    "radio" => Tell::Radios,
                    _ => Tell::Faults,
                }))));
            }
            "ls" | "cd" | "cat" => {
                if !card {
                    return Err(s.inside_no_card);
                }
                let name = if word == "cd" && rest.is_empty() { "/" } else { rest };
                if word == "cat" && rest.is_empty() {
                    return Err(s.inside_no_file);
                }
                self.path = path(&self.folder, name).ok_or(s.inside_no_folder)?;
                self.letters = Letters::NEW;
                self.job = Some(match word {
                    "ls" => Job::List(None),
                    "cd" => Job::Enter,
                    _ => Job::Show(None),
                });
                return Ok(None);
            }
            "dns" => probe(Probe::Name, 1)?,
            "http" => probe(Probe::Page, 80)?,
            // With a blank before the port, or a colon.
            "tcp" => match rest.split_once(' ') {
                Some((host, port)) => {
                    let port = port.trim().parse().ok().filter(|p| *p != 0).ok_or(s.inside_what_address)?;
                    let (at, _) = address(host, port).ok_or(s.inside_what_address)?;
                    (Probe::Port, at, Str::new())
                }
                None if rest.contains(':') => probe(Probe::Port, 0)?,
                None => return Err(s.inside_what_address),
            },
            _ => return Err(s.inside_what),
        };
        self.waits = true;
        Ok(Some(Next::Ask(Ask::Probe(probe, at, page))))
    }

    /// Does one piece of the work on the card.
    pub(crate) async fn step<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        out: &mut impl Write,
        s: &Strings,
    ) -> Work {
        let Some(job) = self.job.take() else { return Work::Idle };
        let no = match job {
            Job::Show(_) => s.inside_no_file,
            _ => s.inside_no_folder,
        };
        match self.piece(job, card, out, s).await {
            Ok(Some(job)) => self.job = Some(job),
            Ok(None) => self.end("", out),
            Err(why) => self.end(why.unwrap_or(no), out),
        }
        Work::Changed
    }

    /// What is left of the job. `Err(None)`: there is no such thing.
    async fn piece<D: BlockDevice>(
        &mut self,
        job: Job,
        card: &mut Volume<'_, D>,
        out: &mut impl Write,
        s: &Strings,
    ) -> Result<Option<Job>, Option<&'static str>> {
        let fault = |e: Error<D::Error>| match e {
            Error::NotFound | Error::NotADirectory | Error::IsADirectory | Error::InvalidName => None,
            _ => Some(s.inside_card_silent),
        };
        match job {
            Job::Enter => {
                card.open_dir(&self.path).await.map_err(fault)?;
                self.folder = self.path;
                Ok(None)
            }
            Job::List(None) => Ok(Some(Job::List(Some(card.open_dir(&self.path).await.map_err(fault)?)))),
            Job::List(Some(mut at)) => {
                for _ in 0..NAMES {
                    match card.read_dir_step(&mut at, &mut self.entry).await {
                        Ok(true) => {}
                        Ok(false) => return Ok(None),
                        Err(Error::Again) => break,
                        Err(e) => return Err(fault(e)),
                    }
                    let e = &self.entry;
                    if e.name().starts_with('.') {
                        continue;
                    }
                    // A control character in a name is not for the terminal.
                    let bold = if e.is_dir() { "\x1b[1m" } else { "" };
                    _ = out.write_str(bold);
                    e.name().chars().filter(|c| !c.is_control()).for_each(|c| _ = out.write_char(c));
                    _ = if e.is_dir() {
                        out.write_str("/\x1b[0m\n")
                    } else {
                        writeln!(out, "  \x1b[2m{}\x1b[0m", size(e.size()))
                    };
                }
                Ok(Some(Job::List(Some(at))))
            }
            Job::Show(None) => Ok(Some(Job::Show(Some(card.open(&self.path, OpenMode::Read).await.map_err(fault)?)))),
            Job::Show(Some(mut f)) => {
                let Self { piece, letters, .. } = self;
                let first = f.position() == 0;
                let n = match card.read_step(&mut f, piece).await {
                    Ok(n) => n,
                    Err(Error::Again) => return Ok(Some(Job::Show(Some(f)))),
                    Err(e) => return Err(fault(e)),
                };
                if first && piece[..n].contains(&0) {
                    return Err(Some(s.inside_no_text));
                }
                // Nothing in a file may move the cursor, name the window or ask
                // the terminal something.
                for c in piece[..n].iter().filter_map(|b| letters.add(*b)) {
                    if !c.is_control() || matches!(c, '\n' | '\t') {
                        _ = out.write_char(c);
                    }
                }
                if n < PIECE {
                    // So that the prompt has a row of its own.
                    _ = out.write_str(if n > 0 && piece[n - 1] != b'\n' { "\n" } else { "" });
                    return Ok(None);
                }
                Ok(Some(Job::Show(Some(f))))
            }
        }
    }
}

/// A size in at most five letters.
pub(crate) fn size(bytes: u64) -> Str<12> {
    match bytes {
        0..1000 => text!("{bytes} B"),
        1000..1_000_000 => text!("{} kB", bytes / 1000),
        1_000_000..1_000_000_000 => text!("{} MB", bytes / 1_000_000),
        _ => text!("{}.{} GB", bytes / 1_000_000_000, bytes / 100_000_000 % 10),
    }
}

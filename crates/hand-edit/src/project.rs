//! Files of a project on a card or in flash: saving with older versions kept,
//! and unsaved changes that survive a power cut.
//!
//! For a file `main.rn` there can be
//!
//! - `main.rn~12`: the version that a later save replaced, the highest number
//!   being the newest;
//! - `main.rn~log`: the changes since the last save, see [`Project::flush`];
//! - `main.rn~new` and `main.rn~tmp`: a save or a new log under way.
//!
//! A log begins with `HEL1`, length and CRC-32 of the saved file that it
//! belongs to, and the CRC of these 12 bytes. Then come frames: length, CRC,
//! and changes as in `log.rs`. The CRC of a frame includes that of
//! the one before, so nothing that an older log left behind can pass.

use core::fmt::{self, Write};

use crate::edit::{Editor, Kind};
use crate::log::{HEAD, number};
use crate::text::{Full, TEXT_MAX};

/// Longest file name without what is added to it.
pub const NAME_MAX: usize = 48;
/// A log this long is replaced by the whole text.
pub const LOG_MAX: usize = 64 * 1024;
const MAGIC: [u8; 4] = *b"HEL1";
const HEADER: usize = 16;
const FRAME: usize = 8;
const CHUNK: usize = 512;

/// The folder of a project, on whatever holds it.
// The futures stay on one executor, so they need not be `Send`.
#[allow(async_fn_in_trait)]
pub trait Files {
    type Error;

    /// Reads from a place in the file; less than asked for only at its end.
    /// `None` if there is no such file.
    async fn read(&mut self, name: &str, at: u32, buf: &mut [u8]) -> Result<Option<usize>, Self::Error>;

    /// Writes at a place that exists or at the end. At 0 the file is made, and
    /// what was in it is gone.
    async fn write(&mut self, name: &str, at: u32, data: &[u8]) -> Result<(), Self::Error>;

    /// Returns when all that was written survives a power cut.
    async fn sync(&mut self, name: &str) -> Result<(), Self::Error>;

    /// Gives a file another name, which no file has. After a power cut it has
    /// one of the two.
    async fn rename(&mut self, from: &str, to: &str) -> Result<(), Self::Error>;

    /// No error if there is no such file.
    async fn remove(&mut self, name: &str) -> Result<(), Self::Error>;

    /// The name of the file with this number, counted from 0 in any order that
    /// stays the same while nothing changes. `None` behind the last.
    async fn list(&mut self, index: usize, name: &mut Name) -> Result<bool, Self::Error>;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error<E> {
    Files(E),
    /// No such file.
    Missing,
    /// A file with this name is there already.
    Exists,
    /// Too long, or with characters that mean something here.
    BadName,
    /// More text or lines than the editor has memory for.
    TooLarge,
    /// Not UTF-8.
    NotText,
    /// No file is open.
    Closed,
}

impl<E> From<E> for Error<E> {
    fn from(e: E) -> Self {
        Error::Files(e)
    }
}

/// A file name.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Name {
    buf: Buf,
    len: usize,
}

type Buf = [[u8; 32]; 2];

impl Name {
    /// The first 64 bytes of `s`, up to a whole character.
    pub fn new(s: &str) -> Name {
        let mut n = Name::default();
        _ = n.write_str(&s[..s.floor_char_boundary(size_of::<Buf>())]);
        n
    }

    pub fn as_str(&self) -> &str {
        str::from_utf8(&self.buf.as_flattened()[..self.len]).unwrap_or("")
    }

    /// The name of the source file and what follows the `~`.
    fn parts(&self) -> (&str, &str) {
        self.as_str().split_once('~').unwrap_or((self.as_str(), ""))
    }

    /// A source file, not something that belongs to one.
    pub fn is_source(&self) -> bool {
        check(self.as_str())
    }

    /// The source file whose unsaved changes this holds.
    pub fn draft_of(&self) -> Option<&str> {
        let (name, rest) = self.parts();
        (rest == "log").then_some(name)
    }
}

impl Write for Name {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let to = self.buf.as_flattened_mut().get_mut(self.len..self.len + s.len()).ok_or(fmt::Error)?;
        to.copy_from_slice(s.as_bytes());
        self.len += s.len();
        Ok(())
    }
}

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_str().fmt(f)
    }
}

/// A name that a source file can have.
fn check(name: &str) -> bool {
    let bad = |c: char| c.is_control() || matches!(c, '~' | '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|');
    name.len() <= NAME_MAX
        && name.len() > 3
        && name.ends_with(".rn")
        && !name.starts_with(['.', ' '])
        && !name.contains(bad)
}

fn with(name: &Name, what: fmt::Arguments<'_>) -> Name {
    let mut n = *name;
    // There is room behind the longest name.
    _ = n.write_fmt(what);
    n
}

/// What [`Project::open`] found.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Opened {
    Saved,
    /// Changes that had not been saved are back. Undo removes them, if the
    /// memory for undo is large enough.
    Recovered,
}

pub struct Project<F> {
    files: F,
    /// The open file; empty if none is.
    name: Name,
    /// Length and CRC of the file as it was saved.
    base: (u32, u32),
    /// End of the log, 0 without one, and the CRC of its last frame.
    log: (u32, u32),
    /// Older versions that are kept.
    pub keep: usize,
}

impl<F: Files> Project<F> {
    pub fn new(files: F) -> Self {
        Project { files, name: Name::default(), base: (0, 0), log: (0, 0), keep: 10 }
    }

    pub fn files(&mut self) -> &mut F {
        &mut self.files
    }

    pub fn into_files(self) -> F {
        self.files
    }

    /// The open file.
    pub fn name(&self) -> &str {
        self.name.as_str()
    }

    fn side(&self, what: &str) -> Name {
        with(&self.name, format_args!("~{what}"))
    }

    async fn exists(&mut self, name: &Name) -> Result<bool, F::Error> {
        Ok(self.files.read(name.as_str(), 0, &mut [0]).await?.is_some())
    }

    /// Makes a file, for example from a template. It is not opened.
    pub async fn create(&mut self, name: &str, text: &str) -> Result<(), Error<F::Error>> {
        if !check(name) {
            return Err(Error::BadName);
        }
        let name = Name::new(name);
        if self.exists(&name).await? {
            return Err(Error::Exists);
        }
        // Under its name only when it is complete.
        let new = with(&name, format_args!("~new"));
        self.files.write(new.as_str(), 0, text.as_bytes()).await?;
        self.files.sync(new.as_str()).await?;
        self.files.rename(new.as_str(), name.as_str()).await?;
        Ok(())
    }

    /// Loads a file into the editor, with changes that were not saved. What
    /// the editor held is gone: [`flush`](Self::flush) or [`save`](Self::save)
    /// it first.
    pub async fn open(&mut self, name: &str, ed: &mut Editor<'_>) -> Result<Opened, Error<F::Error>> {
        if !check(name) {
            return Err(Error::BadName);
        }
        ed.clear();
        self.name = Name::new(name);
        let done = self.load(ed).await;
        if done.is_err() {
            ed.clear();
            self.name = Name::default();
        }
        done
    }

    async fn load(&mut self, ed: &mut Editor<'_>) -> Result<Opened, Error<F::Error>> {
        // A save that was cut off: the new text is complete once the old one
        // has gone from its place.
        let (name, new) = (self.name, self.side("new"));
        if self.exists(&name).await? {
            self.files.remove(new.as_str()).await?;
        } else if self.exists(&new).await? {
            self.files.rename(new.as_str(), name.as_str()).await?;
        } else {
            return Err(Error::Missing);
        }

        let mut crc = Crc::new();
        let mut at = 0;
        let mut text = Utf8::default();
        let mut buf = [0; CHUNK];
        loop {
            let n = self.files.read(name.as_str(), at, &mut buf).await?.unwrap_or(0);
            crc.add(&buf[..n]);
            at += n as u32;
            text.feed(&buf[..n], |s| ed.load(s)).map_err(Bad::error)?;
            if n < CHUNK {
                break;
            }
        }
        text.end().map_err(Bad::error)?;
        ed.reset_history(true);
        self.base = (at, crc.value());
        self.log = (0, 0);

        // The newer log counts if it is complete.
        let (log, tmp) = (self.side("log"), self.side("tmp"));
        if self.check_log(&tmp, true).await?.is_some() {
            self.files.remove(log.as_str()).await?;
            self.files.rename(tmp.as_str(), log.as_str()).await?;
        } else {
            self.files.remove(tmp.as_str()).await?;
        }
        if !self.exists(&log).await?
            && let Some(lost) = self.find_lost_log().await?
        {
            self.files.rename(lost.as_str(), log.as_str()).await?;
        }
        match self.check_log(&log, false).await? {
            None => {
                self.files.remove(log.as_str()).await?;
                Ok(Opened::Saved)
            }
            Some(end) => {
                self.replay(&log, end.0, ed).await?;
                self.log = end;
                Ok(Opened::Recovered)
            }
        }
    }

    /// The log of this file under a name without a file: the power went while
    /// it was being renamed.
    async fn find_lost_log(&mut self) -> Result<Option<Name>, F::Error> {
        let (mut i, mut name) = (0, Name::default());
        while self.files.list(i, &mut name).await? {
            if let Some(of) = name.draft_of()
                && !self.exists(&Name::new(of)).await?
                && self.check_log(&name, false).await?.is_some()
            {
                return Ok(Some(name));
            }
            i += 1;
        }
        Ok(None)
    }

    /// The end of the good part of a log and the CRC there, if it belongs to
    /// the saved file and holds anything. `whole`: only without a bad end.
    async fn check_log(&mut self, name: &Name, whole: bool) -> Result<Option<(u32, u32)>, F::Error> {
        let mut head = [0; HEADER];
        let n = self.files.read(name.as_str(), 0, &mut head).await?;
        if n != Some(HEADER) || head != self.header() {
            return Ok(None);
        }
        let mut end = HEADER as u32;
        let mut last = word(&head[12..]);
        loop {
            let mut frame = [0; FRAME];
            let n = self.files.read(name.as_str(), end, &mut frame).await?.unwrap_or(0);
            let len = word(&frame);
            let good = n == FRAME && len as usize <= TEXT_MAX + HEAD && {
                let mut crc = Crc::new();
                crc.add(&last.to_le_bytes());
                crc.add(&frame[..4]);
                let mut buf = [0; CHUNK];
                let mut at = 0;
                while at < len {
                    let most = CHUNK.min((len - at) as usize);
                    let from = end + FRAME as u32 + at;
                    match self.files.read(name.as_str(), from, &mut buf[..most]).await? {
                        Some(n) if n == most => crc.add(&buf[..n]),
                        _ => break,
                    }
                    at += most as u32;
                }
                at == len && crc.value() == word(&frame[4..])
            };
            if !good {
                let ok = end > HEADER as u32 && !(whole && n > 0);
                return Ok(ok.then_some((end, last)));
            }
            end += FRAME as u32 + len;
            last = word(&frame[4..]);
        }
    }

    /// Makes the changes of a log that was checked, as one step to undo.
    async fn replay(&mut self, name: &Name, end: u32, ed: &mut Editor<'_>) -> Result<(), Error<F::Error>> {
        ed.begin(Kind::Other);
        let mut at = HEADER as u32;
        let mut buf = [0; CHUNK];
        while at < end {
            _ = self.files.read(name.as_str(), at, &mut buf[..4]).await?;
            let stop = at + FRAME as u32 + word(&buf);
            at += FRAME as u32;
            while at < stop {
                self.files.read(name.as_str(), at, &mut buf[..HEAD]).await?;
                at += HEAD as u32;
                let (from, old, mut new) = (number(&buf), number(&buf[3..]), number(&buf[6..]));
                ed.apply(from..from + old, "").map_err(|_| Error::TooLarge)?;
                let mut to = from;
                let mut text = Utf8::default();
                while new > 0 {
                    let n = new.min(CHUNK);
                    self.files.read(name.as_str(), at, &mut buf[..n]).await?;
                    text.feed(&buf[..n], |s| {
                        ed.apply(to..to, s)?;
                        to += s.len();
                        Ok(())
                    })
                    .map_err(Bad::error)?;
                    at += n as u32;
                    new -= n;
                }
                text.end().map_err(Bad::error)?;
                ed.set_caret(to);
            }
        }
        ed.go_to(ed.caret(), false);
        ed.finish();
        ed.part();
        ed.core.log.clear();
        Ok(())
    }

    fn header(&self) -> [u8; HEADER] {
        let mut h = [0; HEADER];
        h[..4].copy_from_slice(&MAGIC);
        h[4..8].copy_from_slice(&self.base.0.to_le_bytes());
        h[8..12].copy_from_slice(&self.base.1.to_le_bytes());
        let mut crc = Crc::new();
        crc.add(&h[..12]);
        h[12..].copy_from_slice(&crc.value().to_le_bytes());
        h
    }

    /// Writes down what changed since the last time, so that a power cut
    /// loses nothing. For a pause in typing, and before another file is
    /// opened. Mostly some 50 bytes; the whole text when much has changed.
    pub async fn flush(&mut self, ed: &mut Editor<'_>) -> Result<(), Error<F::Error>> {
        if self.name.len == 0 {
            return Err(Error::Closed);
        }
        let name = self.side("log");
        if !ed.is_modified() {
            // Undone: the saved file has it all.
            if self.log.0 > 0 {
                self.files.remove(name.as_str()).await?;
                self.log = (0, 0);
            }
            ed.core.log.clear();
            return Ok(());
        }
        let size = ed.core.log.bytes().len();
        if ed.core.log.lost || self.log.0 as usize + size > LOG_MAX {
            return self.write_all(ed).await;
        }
        if size == 0 {
            return Ok(());
        }
        if self.log.0 == 0 {
            let head = self.header();
            self.files.write(name.as_str(), 0, &head).await?;
            self.log = (HEADER as u32, word(&head[12..]));
        }
        let parts = [ed.core.log.bytes(), &[], &[]];
        let end = self.frame(&name, self.log, parts).await?;
        self.files.sync(name.as_str()).await?;
        self.log = end;
        ed.core.log.clear();
        Ok(())
    }

    /// Writes one frame and returns where the next one goes.
    async fn frame(&mut self, name: &Name, (at, last): (u32, u32), parts: [&[u8]; 3]) -> Result<(u32, u32), F::Error> {
        let len = parts.iter().map(|p| p.len()).sum::<usize>() as u32;
        let mut crc = Crc::new();
        crc.add(&last.to_le_bytes());
        crc.add(&len.to_le_bytes());
        parts.iter().for_each(|p| crc.add(p));
        let mut head = [0; FRAME];
        head[..4].copy_from_slice(&len.to_le_bytes());
        head[4..].copy_from_slice(&crc.value().to_le_bytes());
        self.files.write(name.as_str(), at, &head).await?;
        let mut to = at + FRAME as u32;
        for part in parts.into_iter().filter(|p| !p.is_empty()) {
            self.files.write(name.as_str(), to, part).await?;
            to += part.len() as u32;
        }
        Ok((to, crc.value()))
    }

    /// Begins a new log with the whole text in it.
    async fn write_all(&mut self, ed: &mut Editor<'_>) -> Result<(), Error<F::Error>> {
        let (log, tmp) = (self.side("log"), self.side("tmp"));
        let head = self.header();
        self.files.write(tmp.as_str(), 0, &head).await?;
        let len = ed.text().len();
        // One change that replaces all there is.
        let mut change = [0xff; HEAD];
        change[..3].fill(0);
        change[6..].copy_from_slice(&(len as u32).to_le_bytes()[..3]);
        let [a, b] = ed.text().bytes(0..len);
        let end = self.frame(&tmp, (HEADER as u32, word(&head[12..])), [&change, a, b]).await?;
        self.files.sync(tmp.as_str()).await?;
        self.files.remove(log.as_str()).await?;
        self.files.rename(tmp.as_str(), log.as_str()).await?;
        self.log = end;
        ed.core.log.clear();
        Ok(())
    }

    /// Saves the open file. The text it replaces becomes a version.
    pub async fn save(&mut self, ed: &mut Editor<'_>) -> Result<(), Error<F::Error>> {
        if self.name.len == 0 {
            return Err(Error::Closed);
        }
        let len = ed.text().len();
        let mut crc = Crc::new();
        ed.text().bytes(0..len).iter().for_each(|p| crc.add(p));
        let base = (len as u32, crc.value());
        if base != self.base {
            let new = self.side("new");
            let mut at = 0;
            // An empty text makes an empty file.
            for (i, part) in ed.text().bytes(0..len).into_iter().enumerate() {
                if i == 0 || !part.is_empty() {
                    // The first part may be empty and the second not.
                    self.files.write(new.as_str(), at, part).await?;
                    at += part.len() as u32;
                }
            }
            self.files.sync(new.as_str()).await?;
            let (_, _, newest) = self.scan(self.name).await?;
            let old = self.side_number(newest + 1);
            let name = self.name;
            self.files.rename(name.as_str(), old.as_str()).await?;
            self.files.rename(new.as_str(), name.as_str()).await?;
            self.base = base;
        }
        // From here on it is saved, whatever happens to the rest.
        ed.set_saved();
        ed.core.log.clear();
        self.log = (0, 0);
        let log = self.side("log");
        self.files.remove(log.as_str()).await?;
        loop {
            let (count, oldest, _) = self.scan(self.name).await?;
            if count <= self.keep {
                return Ok(());
            }
            let old = self.side_number(oldest);
            self.files.remove(old.as_str()).await?;
        }
    }

    fn side_number(&self, n: u32) -> Name {
        with(&self.name, format_args!("~{n}"))
    }

    /// Number of versions, the oldest and the newest.
    async fn scan(&mut self, of: Name) -> Result<(usize, u32, u32), F::Error> {
        let (mut count, mut oldest, mut newest) = (0, u32::MAX, 0);
        let (mut i, mut name) = (0, Name::default());
        while self.files.list(i, &mut name).await? {
            if let (n, v) = name.parts()
                && n == of.as_str()
                && let Ok(v) = v.parse::<u32>()
            {
                count += 1;
                oldest = oldest.min(v);
                newest = newest.max(v);
            }
            i += 1;
        }
        Ok((count, oldest, newest))
    }

    /// Older versions of the open file, the newest first. Returns how many
    /// were put into `out`.
    pub async fn versions(&mut self, out: &mut [u32]) -> Result<usize, F::Error> {
        let of = self.name;
        let (mut count, mut i, mut name) = (0, 0, Name::default());
        while self.files.list(i, &mut name).await? {
            if let (n, v) = name.parts()
                && n == of.as_str()
                && let Ok(v) = v.parse::<u32>()
            {
                let at = out[..count].partition_point(|&x| x > v);
                if at < out.len() {
                    let end = count.min(out.len() - 1);
                    out.copy_within(at..end, at + 1);
                    out[at] = v;
                    count = end + 1;
                }
            }
            i += 1;
        }
        Ok(count)
    }

    /// Puts an older version in place of the text, as an unsaved change. Save
    /// first, or what was not saved can only be undone.
    pub async fn restore(&mut self, version: u32, ed: &mut Editor<'_>) -> Result<(), Error<F::Error>> {
        let name = self.side_number(version);
        // Look first: afterwards there is no way back.
        let mut buf = [0; CHUNK];
        let (mut at, mut lines, mut text) = (0, 1, Utf8::default());
        loop {
            let n = self.files.read(name.as_str(), at, &mut buf).await?.ok_or(Error::Missing)?;
            text.feed(&buf[..n], |_| Ok(())).map_err(Bad::error)?;
            lines += buf[..n].iter().filter(|&&b| b == b'\n').count();
            at += n as u32;
            if n < CHUNK {
                break;
            }
        }
        text.end().map_err(Bad::error)?;
        let (bytes, more) = ed.text().room();
        if at as usize > bytes + ed.text().len() || lines > more + ed.text().lines() {
            return Err(Error::TooLarge);
        }
        ed.begin(Kind::Other);
        ed.apply(0..ed.text().len(), "").map_err(|_| Error::TooLarge)?;
        let (mut at, mut text) = (0, Utf8::default());
        let done = loop {
            let n = match self.files.read(name.as_str(), at, &mut buf).await {
                Ok(n) => n.unwrap_or(0),
                Err(e) => break Err(Error::Files(e)),
            };
            let put = text.feed(&buf[..n], |s| {
                for s in s.split('\r') {
                    let end = ed.text().len();
                    ed.apply(end..end, s)?;
                }
                Ok(())
            });
            if let Err(e) = put {
                break Err(e.error());
            }
            at += n as u32;
            if n < CHUNK {
                break Ok(());
            }
        };
        ed.set_caret(0);
        ed.finish();
        ed.part();
        if done.is_err() {
            ed.undo();
        }
        done
    }

    /// Gives a file, its versions and unsaved changes another name.
    pub async fn rename(&mut self, from: &str, to: &str) -> Result<(), Error<F::Error>> {
        if !check(to) || !check(from) {
            return Err(Error::BadName);
        }
        let (from, to) = (Name::new(from), Name::new(to));
        if self.exists(&to).await? {
            return Err(Error::Exists);
        }
        if !self.exists(&from).await? {
            return Err(Error::Missing);
        }
        // What an older file of that name left behind.
        self.remove_all(&to, false).await?;
        // The file last. If the power goes before that, `load` finds the log.
        while let Some(old) = self.find_side(&from).await? {
            let new = with(&to, format_args!("~{}", old.parts().1));
            self.files.rename(old.as_str(), new.as_str()).await?;
        }
        self.files.rename(from.as_str(), to.as_str()).await?;
        if self.name == from {
            self.name = to;
        }
        Ok(())
    }

    /// Removes a file with its versions and unsaved changes.
    pub async fn remove(&mut self, name: &str) -> Result<(), Error<F::Error>> {
        if !check(name) {
            return Err(Error::BadName);
        }
        let name = Name::new(name);
        self.remove_all(&name, true).await?;
        if self.name == name {
            self.name = Name::default();
        }
        Ok(())
    }

    async fn remove_all(&mut self, name: &Name, itself: bool) -> Result<(), F::Error> {
        // `~new` would come back as the file if that went first.
        while let Some(side) = self.find_side(name).await? {
            self.files.remove(side.as_str()).await?;
        }
        if itself {
            self.files.remove(name.as_str()).await?;
        }
        Ok(())
    }

    /// Any file that belongs to this one.
    async fn find_side(&mut self, of: &Name) -> Result<Option<Name>, F::Error> {
        let (mut i, mut name) = (0, Name::default());
        while self.files.list(i, &mut name).await? {
            if name.parts().0 == of.as_str() && name != *of {
                return Ok(Some(name));
            }
            i += 1;
        }
        Ok(None)
    }
}

fn word(b: &[u8]) -> u32 {
    b.first_chunk().map_or(0, |b| u32::from_le_bytes(*b))
}

enum Bad {
    Text,
    Full,
}

impl Bad {
    fn error<E>(self) -> Error<E> {
        match self {
            Bad::Text => Error::NotText,
            Bad::Full => Error::TooLarge,
        }
    }
}

/// Puts characters together that were cut between two parts of a file.
#[derive(Default)]
struct Utf8 {
    cut: [u8; 4],
    len: usize,
}

impl Utf8 {
    fn feed(&mut self, mut part: &[u8], mut f: impl FnMut(&str) -> Result<(), Full>) -> Result<(), Bad> {
        while self.len > 0
            && let Some((&b, rest)) = part.split_first()
        {
            self.cut[self.len] = b;
            self.len += 1;
            part = rest;
            match str::from_utf8(&self.cut[..self.len]) {
                Ok(s) => {
                    f(s).map_err(|_| Bad::Full)?;
                    self.len = 0;
                }
                Err(e) if e.error_len().is_some() || self.len == 4 => return Err(Bad::Text),
                Err(_) => {}
            }
        }
        let good = match str::from_utf8(part) {
            Ok(_) => part.len(),
            Err(e) if e.error_len().is_some() => return Err(Bad::Text),
            Err(e) => e.valid_up_to(),
        };
        let (s, rest) = part.split_at(good);
        if !rest.is_empty() {
            self.cut[..rest.len()].copy_from_slice(rest);
            self.len = rest.len();
        }
        f(str::from_utf8(s).unwrap_or("")).map_err(|_| Bad::Full)
    }

    fn end(&self) -> Result<(), Bad> {
        if self.len > 0 { Err(Bad::Text) } else { Ok(()) }
    }
}

/// CRC-32 as in zip files.
struct Crc(u32);

impl Crc {
    fn new() -> Self {
        Crc(!0)
    }

    fn add(&mut self, bytes: &[u8]) {
        const TABLE: [u32; 16] = {
            let mut t = [0; 16];
            let mut i = 0;
            while i < 16 {
                let mut v = i as u32;
                let mut k = 0;
                while k < 4 {
                    v = if v & 1 != 0 { 0xedb8_8320 ^ v >> 1 } else { v >> 1 };
                    k += 1;
                }
                t[i] = v;
                i += 1;
            }
            t
        };
        for &b in bytes {
            self.0 ^= u32::from(b);
            self.0 = TABLE[(self.0 & 15) as usize] ^ self.0 >> 4;
            self.0 = TABLE[(self.0 & 15) as usize] ^ self.0 >> 4;
        }
    }

    fn value(&self) -> u32 {
        !self.0
    }
}

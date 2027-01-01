//! Appointments, contacts, tasks and notes from files of the card, and into
//! files that other programs open.
//!
//! [`Joined::exchange_step`] does it in short pieces, in the thread of the
//! interface, as the store of the records is there. It needs [`Memory`], which
//! is too large to have all the time: whoever calls it borrows that as long as
//! [`Joined::exchange_wants`] says so, and wipes it before it goes back.
//!
//! **In.** The file is read to its end once without storing anything, for the
//! counts that the owner sees. After the yes it is read again. A file may be of
//! another device, and then its names for records mean others here: see
//! [`Importer::begin`]. Nothing is deleted, and if it is stopped in the middle,
//! the next time finds what came.
//!
//! **Out.** Into a file with the day in its name, never in place of another one.
//! It is made elsewhere and moved there when it is whole: see [`Put`]. Private
//! records are left out. Anybody could read them there.
//!
//! **The vault** goes both ways in a file of its own, sealed under a password
//! that the owner types for it: see `hand_vault::export`. Its key is made where
//! codes are compared, and stays with [`crate::keeper`]; here are only the
//! sealed pieces. Nothing of it is stored before the whole file was opened.

use crate::bare::Rest;
use crate::folder::{Path, find};
use crate::keeper::{ENTRIES as SAFE, Keeper, Took};
use crate::organiser::Writer;
use crate::put::{self, Held, Old, PIECE, Put};
use crate::{Joined, Work, finish};
use core::fmt::{self, Write};
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::services::*;
use hand_fs::{BlockDevice, File, Volume};
use hand_pim::calendar::Scratch;
use hand_pim::ics::{self, IcsWriter, Item};
use hand_pim::import::{Counts, Doubt, Estimate, Importer, Known, category_for_kind, known_category, name_with_mark};
use hand_pim::record::{Contact, Event, Kind, Note, Task};
use hand_pim::store::{BODY, Class, Error, Listed, Room, Store};
use hand_pim::zone::ZoneRule;
use hand_pim::{csv, notes, vcard};
use hand_ui::{Str, text};
use hand_vault::export::HEADER;

/// Where the files go.
pub const FOLDER: &str = "/HandOS/Export";
/// Where they are made. Nobody else uses it, as it is emptied.
const MAKES: &str = "/.handos/export";

/// The store has no more records than three quarters of it.
const TABLE: usize = 48_000;
/// The longest record as text.
const LONGEST: usize = 40 << 10;
/// A record as text of a file. Each of its characters may become two, and
/// lines are folded.
const TEXT: usize = 96 << 10;
/// What is read at once.
const AT_ONCE: usize = 2048;
/// Sectors of the store that are looked through at once.
const SECTORS: usize = 16;
/// So many entries are taken at once.
const ENTRIES: usize = 4;
/// So many places of the store's list are looked at when something is written,
/// until so much text is there.
const ROWS: usize = 256;
const ENOUGH: usize = 12 << 10;
/// A longer note is cut into several.
const NOTE: usize = 32 << 10;
/// The bar moves by so much: each picture of it takes the panel a while.
const STEP: u16 = 50;

/// 700 KB, for a place that is lent.
pub struct Memory {
    table: [Known; TABLE],
    scratch: Scratch,
    lines: [u8; LONGEST],
    texts: [u8; 2 * NOTE],
    out: Text,
    /// All the rest is made of numbers, whatever they are.
    pub put: put::Memory,
}

impl Memory {
    #[allow(clippy::new_without_default, reason = "far too large to build on a stack")]
    #[must_use]
    pub const fn new() -> Self {
        Self {
            table: [(0, 0); TABLE],
            scratch: Scratch::NEW,
            lines: [0; LONGEST],
            texts: [0; 2 * NOTE],
            out: Text { bytes: [0; TEXT], len: 0 },
            put: put::Memory::new(),
        }
    }

    /// There may be something of private records in it.
    pub fn wipe(&mut self) {
        self.scratch.wipe();
        self.lines.fill(0);
        self.texts.fill(0);
        self.out.bytes.fill(0);
        self.out.len = 0;
    }
}

struct Text {
    bytes: [u8; TEXT],
    len: usize,
}

impl Write for Text {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let to = self.bytes.get_mut(self.len..self.len + s.len()).ok_or(fmt::Error)?;
        to.copy_from_slice(s.as_bytes());
        self.len += s.len();
        Ok(())
    }
}

/// Why it ended, as the place in `Strings::exchange_failed`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Failed {
    NoCard,
    Card,
    CardFull,
    Gone,
    NoText,
    Nothing,
    Full,
    Flash,
    Busy,
    Damaged,
    TooHard,
}

impl From<hand_vault::Error> for Failed {
    fn from(e: hand_vault::Error) -> Self {
        use hand_vault::Error;
        match e {
            Error::Malformed | Error::Refused => Self::Damaged,
            Error::Memory => Self::TooHard,
            Error::NoSpace => Self::Full,
            _ => Self::Flash,
        }
    }
}

impl From<put::Failed> for Failed {
    fn from(f: put::Failed) -> Self {
        match f {
            put::Failed::NoCard => Self::NoCard,
            put::Failed::Full => Self::CardFull,
            _ => Self::Card,
        }
    }
}

impl From<Error> for Failed {
    fn from(e: Error) -> Self {
        match e {
            Error::Full(_) | Error::Memory => Self::Full,
            _ => Self::Flash,
        }
    }
}

impl<E> From<hand_fs::Error<E>> for Failed {
    fn from(e: hand_fs::Error<E>) -> Self {
        match e {
            hand_fs::Error::NotFound => Self::Gone,
            _ => Self::Card,
        }
    }
}

/// One of the readers of [`hand_pim`]. Between two steps without its memory.
#[allow(clippy::large_enum_variant, reason = "there is one of them, in PSRAM")]
enum Reader<'b> {
    Ics(ics::Reader<'b>),
    Vcard(vcard::Reader<'b>),
    Csv(csv::Reader<'b>),
    Note(notes::Reader<'b>),
}

/// An entry of the file.
enum Entry<'a> {
    Event(ics::ReadEvent<'a>),
    Contact(vcard::ReadContact<'a>),
    Task(ics::ReadTask<'a>),
    Note(notes::ReadNote<'a>),
}

impl Entry<'_> {
    fn kind(&self) -> Kind {
        KINDS[self.place()]
    }

    fn place(&self) -> usize {
        match self {
            Self::Event(_) => 0,
            Self::Contact(_) => 1,
            Self::Task(_) => 2,
            Self::Note(_) => 3,
        }
    }

    fn category(&self) -> &str {
        match self {
            Self::Event(e) => e.category,
            Self::Contact(c) => c.category,
            Self::Task(t) => t.category,
            Self::Note(n) => n.category,
        }
    }
}

const KINDS: [Kind; 4] = [Kind::EVENT, Kind::CONTACT, Kind::TASK, Kind::NOTE];

impl Reader<'_> {
    fn new(name: &str, as_note: bool, here: ZoneRule) -> Reader<'static> {
        let is = |end: &str| name.rsplit_once('.').is_some_and(|n| n.1.eq_ignore_ascii_case(end));
        match () {
            () if as_note => Reader::Note(notes::Reader::waiting(NOTE)),
            () if is("ics") => Reader::Ics(ics::Reader::new(&mut [], &mut [], here)),
            () if is("csv") => Reader::Csv(csv::Reader::new(&mut [], &mut [])),
            () => Reader::Vcard(vcard::Reader::new(&mut [], &mut [])),
        }
    }

    fn with<'c>(self, lines: &'c mut [u8], texts: &'c mut [u8]) -> Reader<'c> {
        match self {
            Self::Ics(r) => Reader::Ics(r.with(lines, texts)),
            Self::Vcard(r) => Reader::Vcard(r.with(lines, texts)),
            Self::Csv(r) => Reader::Csv(r.with(lines, texts)),
            Self::Note(r) => Reader::Note(r.with(texts)),
        }
    }

    fn push(&mut self, bytes: &[u8]) -> usize {
        match self {
            Self::Ics(r) => r.push(bytes),
            Self::Vcard(r) => r.push(bytes),
            Self::Csv(r) => r.push(bytes),
            Self::Note(r) => r.push(bytes),
        }
    }

    fn end(&mut self) {
        match self {
            Self::Ics(r) => r.end(),
            Self::Vcard(r) => r.end(),
            Self::Csv(r) => r.end(),
            Self::Note(r) => r.end(),
        }
    }

    fn entry(&mut self) -> Option<Entry<'_>> {
        Some(match self {
            Self::Ics(r) => match r.item()? {
                Item::Event(e) => Entry::Event(e),
                Item::Task(t) => Entry::Task(t),
            },
            Self::Vcard(r) => Entry::Contact(r.item()?),
            Self::Csv(r) => Entry::Task(r.item()?),
            Self::Note(r) => Entry::Note(r.item()?),
        })
    }

    /// Entries that were passed over, and such of which a part is missing.
    fn problems(&self) -> (u32, u32) {
        let p = match self {
            Self::Ics(r) => r.problems,
            Self::Vcard(r) => r.problems,
            Self::Csv(r) => r.problems,
            Self::Note(_) => return (0, 0),
        };
        (p.skipped, p.changed)
    }
}

/// How often the file was read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Pass {
    Look,
    Store,
    /// Some days of repeating events came before these. Now they find them.
    Again,
}

struct Reading {
    folder: Path,
    index: u32,
    name: Str<64>,
    as_note: bool,
    /// The header of a file with a vault, once it was read.
    sealed: Option<[u8; HEADER]>,
    file: Option<File>,
    pass: Pass,
    /// Looks through the store before it reads.
    seq: Option<u32>,
    to: Option<Importer<'static>>,
    reader: Option<Reader<'static>>,
    /// So much of the file is in the memory and waits for the reader.
    piece: (usize, usize),
    estimate: Estimate,
    /// What the new entries of a vault take.
    room: Room,
    found: Intake,
}

const _: () = assert!(SHORTEST_PASSWORD == hand_vault::export::MIN_PASSPHRASE);
/// Instead of a place in [`KINDS`].
const VAULT: usize = KINDS.len();
/// The kind of its records.
const SECRETS: Kind = Kind(hand_vault::entry::RECORD_KIND);
/// The name of a file with a vault ends so.
const SEALED: &str = "hve";

struct Writing {
    what: usize,
    table: bool,
    /// The next place in the store's list, and the list's state.
    at: usize,
    moves: Option<u32>,
    /// Without a number and an ending.
    stem: Path,
    /// The file, or the folder of the notes.
    path: Path,
    put: Option<Put>,
    ics: Option<IcsWriter>,
    count: u32,
    /// Those that cannot be read.
    left: u32,
    /// Begun again so often, as the list had changed.
    again: u8,
    /// See [`name_with_mark`].
    mark: u64,
}

/// So often it begins again.
const TRIES: u8 = 5;

#[allow(clippy::large_enum_variant, reason = "there is one of them, in PSRAM")]
#[derive(Default)]
enum Job {
    #[default]
    None,
    Read(Reading),
    Write(Writing),
}

/// See the [module's](self) description.
#[derive(Default)]
pub(crate) struct Exchange {
    state: ExchangeState,
    job: Job,
    /// The owner wants no more of it.
    stops: bool,
}

impl Exchange {
    /// Another card, or none: its files are gone, open ones too.
    pub(crate) fn set_card(&mut self, words: &hand_apps::strings::Strings) {
        if !matches!(self.job, Job::None) {
            self.fail(Failed::NoCard, words);
        }
    }

    fn fail(&mut self, why: Failed, words: &hand_apps::strings::Strings) {
        (self.job, self.stops) = (Job::None, false);
        self.state = ExchangeState::Failed(words.exchange_failed[why as usize]);
    }

    /// The card is being written.
    pub(crate) fn is_writing(&self) -> bool {
        matches!(self.job, Job::Write(_))
    }
}

fn few(n: u32) -> u16 {
    n.min(u16::MAX.into()) as u16
}

fn mille(part: u64, all: u64) -> u16 {
    (part * 1000 / all.max(1)).min(1000) as u16
}

/// One entry: what would become of it, or what does.
async fn store_entry<F: NorFlash>(
    store: &mut Store<'_, F>,
    to: &mut Importer<'_>,
    e: &Entry<'_>,
    scratch: &mut Scratch,
    env: &mut Writer,
) -> Result<(), Error> {
    let category = if to.dry {
        // No record has this number, so that one with a new category is new.
        known_category(store, e.kind(), e.category()).await?.unwrap_or(u8::MAX)
    } else {
        category_for_kind(store, e.kind(), e.category(), env).await?
    };
    match e {
        Entry::Event(e) => to.event(store, e, category, scratch, env).await,
        Entry::Contact(c) => to.contact(store, c, category, scratch, env).await,
        Entry::Task(t) => to.task(store, t, category, scratch, env).await,
        Entry::Note(n) => to.note(store, n, category, scratch, env).await,
    }
    .map(|_| ())
}

impl Reading {
    fn is_vault(&self) -> bool {
        !self.as_note && self.name.rsplit_once('.').is_some_and(|n| n.1.eq_ignore_ascii_case(SEALED))
    }

    fn begin(&mut self, pass: Pass, here: ZoneRule) {
        (self.pass, self.piece) = (pass, (0, 0));
        self.reader = Some(Reader::new(&self.name, self.as_note, here));
        if let Some(f) = &mut self.file {
            f.set_position(0);
        }
        if let Some(to) = &mut self.to {
            (to.dry, to.counts) = (pass == Pass::Look, Counts::default());
        }
    }

    /// The next entries of what lies in the memory. True if there are no more.
    /// Does not wait for anybody, as the store must not be held meanwhile.
    async fn take<F: NorFlash>(
        &mut self,
        m: &mut Memory,
        store: &mut Store<'_, F>,
        env: &mut Writer,
    ) -> Result<bool, Failed> {
        let Memory { table, scratch, lines, texts, out, .. } = m;
        let (Some(to), Some(reader)) = (self.to.take(), self.reader.take()) else { return Err(Failed::Gone) };
        let (mut to, mut reader) = (to.with(table), reader.with(lines, texts));
        let (from, until) = &mut self.piece;
        // Nothing was read: the file is over.
        let (over, mut done) = (*until == 0, false);
        for _ in 0..ENTRIES {
            if over {
                reader.end();
            } else {
                *from += reader.push(&out.bytes[*from..*until]);
            }
            let Some(e) = reader.entry() else {
                done = over;
                if over || from == until {
                    break;
                }
                continue;
            };
            if self.pass == Pass::Look {
                match &e {
                    Entry::Event(e) => self.estimate.event(e, scratch),
                    Entry::Contact(c) => self.estimate.contact(c, scratch),
                    Entry::Task(t) => self.estimate.task(t, scratch),
                    Entry::Note(n) => self.estimate.note(n, scratch),
                }
                let n = &mut self.found.counts[e.place()];
                *n = n.saturating_add(1);
            }
            match store_entry(store, &mut to, &e, scratch, env).await {
                Err(Error::Locked) => self.found.locked = self.found.locked.saturating_add(1),
                // Too long for a record: as if nobody could read it.
                Err(Error::TooLong | Error::Malformed) => to.counts.skipped += 1,
                done => done?,
            }
        }
        (self.to, self.reader) = (Some(to.with(&mut [])), Some(reader.with(&mut [], &mut [])));
        Ok(done)
    }

    /// What the counts of this pass say.
    fn result(&self) -> Intake {
        let c = self.to.as_ref().map(|t| t.counts).unwrap_or_default();
        let (left, cut) = self.reader.as_ref().map_or((0, 0), Reader::problems);
        Intake {
            new: few(c.added),
            newer: few(c.updated),
            same: few(c.same),
            kept: few(c.kept),
            left: few(c.skipped + left),
            cut: few(cut),
            ..self.found
        }
    }
}

impl Writing {
    fn ending(&self) -> &'static str {
        match (self.what, self.table) {
            (1, _) => ".vcf",
            (2, true) => ".csv",
            (3, _) => "",
            (VAULT, _) => ".hve",
            _ => ".ics",
        }
    }

    /// One more record into `out`.
    async fn add<F: NorFlash>(
        &mut self,
        store: &mut Store<'_, F>,
        l: Listed,
        here: ZoneRule,
        m: &mut Memory,
    ) -> Result<(), Error> {
        let mark = self.mark;
        let Memory { scratch: Scratch { read, other, .. }, out, .. } = m;
        let (meta, content) = store.read(l.id, read).await?;
        let mut names = [0; BODY];
        let category = match meta.category {
            0 => "",
            n => match store.category_name_of(l.kind, n, &mut names).await {
                Ok(n) => n,
                Err(Error::NotFound) => "",
                Err(e) => return Err(e),
            },
        };
        let name = name_with_mark(l.id, mark);
        let begin = out.len;
        let done = match l.kind {
            Kind::EVENT => {
                let mut e = Event::decode(content)?;
                if e.uid.is_empty() {
                    e.uid = &name;
                }
                let (mut series, mut of) = (None, name_with_mark(0, mark));
                if let Some(o) = e.origin
                    && let Ok((m, content)) = store.read(o.event, other).await
                    && !m.private
                    && !m.deleted
                    && let Ok(s) = Event::decode(content)
                {
                    of = name_with_mark(o.event, mark);
                    series = Some((s, o.event));
                }
                if let Some((s, _)) = &mut series
                    && s.uid.is_empty()
                {
                    s.uid = &of;
                }
                if self.ics.is_none() {
                    self.ics = IcsWriter::begin(out, here).ok();
                }
                let series = series.as_ref().map(|(s, id)| (s, *id));
                self.ics.as_mut().map(|w| w.event(out, &meta, &e, category, series))
            }
            Kind::TASK => {
                let mut t = Task::decode(content)?;
                if t.uid.is_empty() {
                    t.uid = &name;
                }
                if self.table {
                    Some(csv::write(out, &meta, &t, category))
                } else {
                    if self.ics.is_none() {
                        self.ics = IcsWriter::begin(out, here).ok();
                    }
                    self.ics.as_mut().map(|w| w.task(out, &meta, &t, category))
                }
            }
            Kind::CONTACT => {
                let mut c = Contact::decode(content)?;
                if c.uid.is_empty() {
                    c.uid = &name;
                }
                Some(vcard::write(out, vcard::Version::V3, &meta, &c, category))
            }
            _ => {
                let n = Note::decode(content)?;
                Some(notes::write(out, &meta, n.text, category, ""))
            }
        };
        if matches!(done, Some(Ok(()))) {
            return Ok(());
        }
        out.len = begin;
        Err(Error::TooLong)
    }

    /// A name that nothing has yet.
    async fn free_name<D: BlockDevice>(card: &mut Volume<'_, D>, stem: &str, ending: &str) -> Result<Path, Failed> {
        for n in 1..1000 {
            let path: Path = if n == 1 { text!("{stem}{ending}") } else { text!("{stem} {n}{ending}") };
            if !card.exists(&path).await? {
                return Ok(path);
            }
        }
        Err(Failed::Card)
    }

    /// The next records into `out`. True if there are no more. With the title
    /// of a note, which gets a file of its own. Does not wait for anybody.
    async fn gather<F: NorFlash>(
        &mut self,
        store: &mut Store<'_, F>,
        here: ZoneRule,
        m: &mut Memory,
    ) -> Result<(bool, Str<80>), Failed> {
        for _ in 0..ROWS {
            let Some(l) = store.nth(self.at) else {
                if let Some(w) = self.ics.take() {
                    _ = w.end(&mut m.out);
                }
                return Ok((true, Str::new()));
            };
            self.at += 1;
            if !l.record || l.deleted || l.private || l.kind != KINDS[self.what] {
                continue;
            }
            match self.add(store, l, here, m).await {
                Ok(()) => self.count += 1,
                Err(e @ Error::Flash(_)) => return Err(e.into()),
                // One that nobody can read does not keep the others here.
                Err(_) => {
                    self.left += 1;
                    continue;
                }
            }
            if l.kind == Kind::NOTE {
                let (_, content) = store.read(l.id, &mut m.scratch.read).await?;
                let mut name = [0; 96];
                let name = notes::file_name(Note::decode(content).map_err(Error::from)?.title(), &mut name);
                return Ok((false, name.strip_suffix(".md").unwrap_or(name).into()));
            }
            if m.out.len >= ENOUGH {
                break;
            }
        }
        Ok((false, Str::new()))
    }

    /// The name, and the file with it unless each note has one.
    async fn begin<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, m: &mut Memory) -> Result<(), Failed> {
        self.path = Self::free_name(card, &self.stem, self.ending()).await?;
        (self.at, self.count, self.left, self.ics, m.out.len) = (0, 0, 0, None, 0);
        if self.what != 3 {
            self.put = Some(Put::begin_in(MAKES, &mut Held(card), &self.path, 0, Old::Stays, &mut m.put).await?);
        }
        if self.table {
            _ = csv::write_head(&mut m.out);
        }
        Ok(())
    }

    /// Puts down what was gathered. `title`: of a note.
    async fn put_down<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        m: &mut Memory,
        (over, title): (bool, Str<80>),
    ) -> Result<(), Failed> {
        if !title.is_empty() {
            let stem: Path = text!("{}/{title}", self.path);
            let path = Self::free_name(card, &stem, ".md").await?;
            self.put = Some(Put::begin_in(MAKES, &mut Held(card), &path, 0, Old::Stays, &mut m.put).await?);
        }
        if let Some(put) = &mut self.put {
            put.grow(m.out.len);
            for piece in m.out.bytes[..m.out.len].chunks(PIECE) {
                put.piece(&mut Held(card), piece).await?;
            }
            m.out.len = 0;
        }
        if over || !title.is_empty() { self.close(card, m).await } else { Ok(()) }
    }

    /// Nothing is left of a half file.
    async fn stop<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) {
        if let Some(put) = self.put.take() {
            put.stop(&mut Held(card)).await;
        }
    }

    async fn close<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, m: &mut Memory) -> Result<(), Failed> {
        let Some(mut put) = self.put.take() else { return Ok(()) };
        let done = put.finish(&mut Held(card), &mut 0, &mut m.put).await;
        if done.is_err() {
            put.stop(&mut Held(card)).await;
        }
        Ok(done?)
    }
}

impl<F: NorFlash, R: Rest> Joined<'_, F, R> {
    /// Somebody has to call [`Joined::exchange_step`], and lend it the memory
    /// for that. When it is over, the memory has to be wiped.
    #[must_use]
    pub fn exchange_wants(&self) -> bool {
        // The key of a vault's file is made in the same memory.
        let waits = matches!(self.exchange.state, ExchangeState::Found(_) | ExchangeState::Sealed(..));
        !matches!(self.exchange.job, Job::None) && !waits && !self.keeper.waits()
    }

    /// The memory is not there, and will not be before the next start.
    pub fn exchange_has_no_memory(&mut self) {
        self.exchange.fail(Failed::Full, self.words);
    }

    /// A number that only this device has, as its lock has made it. Without one
    /// nothing in a file counts as our own.
    fn mark(&self) -> u64 {
        let mut mark = [0; 8];
        match self.keeper.stamp() {
            Some(s) => mark = s.id,
            None => self.organiser.random()(&mut mark),
        }
        u64::from_le_bytes(mark)
    }

    /// One short piece of it.
    pub async fn exchange_step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, m: &mut Memory) -> Work {
        // The memory is wanted for comparing the code, and has to be empty by then.
        self.exchange.stops |= !self.is_open(Lock::Device);
        let mut job = core::mem::take(&mut self.exchange.job);
        let vault = match &job {
            Job::Read(r) => r.is_vault(),
            Job::Write(w) => w.what == VAULT,
            Job::None => false,
        };
        self.exchange.stops |= vault && !self.is_open(Lock::Vault);
        if core::mem::take(&mut self.exchange.stops) {
            if let Job::Write(w) = &mut job {
                w.stop(card).await;
            }
            self.keeper.end_paper();
            self.exchange.state = ExchangeState::Rest;
            return Work::Changed;
        }
        let before = self.exchange.state;
        let done = match &mut job {
            Job::None => return Work::Idle,
            Job::Read(r) => self.read_on(card, m, r).await,
            Job::Write(w) => {
                let done = self.write_on(card, m, w).await;
                if done.is_err() {
                    w.stop(card).await;
                }
                done
            }
        };
        let state = match done {
            Ok(state) => state,
            Err(why) => {
                self.keeper.end_paper();
                self.exchange.fail(why, self.words);
                return Work::Changed;
            }
        };
        use ExchangeState::{Looking, Stored, Storing, Writing, Written};
        self.exchange.state = state;
        if matches!(state, Stored(_) | Written(_)) {
            self.keeper.end_paper();
        } else {
            self.exchange.job = job;
        }
        match (before, state) {
            (Looking(a), Looking(b)) | (Storing(a), Storing(b)) | (Writing(a), Writing(b)) if a / STEP == b / STEP => {
                Work::More
            }
            _ => Work::Changed,
        }
    }

    async fn write_on<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        m: &mut Memory,
        w: &mut Writing,
    ) -> Result<ExchangeState, Failed> {
        if w.what == VAULT {
            return self.seal_on(card, m, w).await;
        }
        let Some(moves) = w.moves else {
            w.begin(card, m).await?;
            w.moves = Some(self.organiser.lend(|store, _, _| store.moves()));
            return Ok(ExchangeState::Writing(0));
        };
        let (now, all, got) = self.organiser.lend(|store, _, here| {
            let now = store.moves();
            // Somebody else has moved them, and some may have been passed over.
            (now, store.places(), if now == moves { finish(w.gather(store, here, m)) } else { Ok((false, Str::new())) })
        });
        if now != moves {
            w.stop(card).await;
            w.again += 1;
            w.moves = None;
            // Notes that are there already stay. The next ones get another folder.
            return if w.again > TRIES { Err(Failed::Busy) } else { Ok(ExchangeState::Writing(0)) };
        }
        let got = got?;
        w.put_down(card, m, got).await?;
        if !got.0 {
            return Ok(ExchangeState::Writing(mille(w.at as u64, all as u64).min(999)));
        }
        self.files_changed();
        let path = w.path.trim_start_matches('/').into();
        Ok(ExchangeState::Written(Handed { path, count: few(w.count), left: few(w.left) }))
    }

    fn write_out(&mut self, what: usize, table: bool, name: &str) {
        let day = if self.rest.knows_time() {
            let d = self.rest.now();
            text!(" {:04}-{:02}-{:02}", d.year, d.month, d.day)
        } else {
            Str::<16>::new()
        };
        self.exchange.job = Job::Write(Writing {
            what,
            table,
            at: 0,
            moves: None,
            stem: text!("{FOLDER}/{name}{day}"),
            path: Path::new(),
            put: None,
            ics: None,
            count: 0,
            left: 0,
            again: 0,
            mark: self.mark(),
        });
        (self.exchange.state, self.exchange.stops) = (ExchangeState::Writing(0), false);
    }

    /// The next piece of the vault's file.
    async fn seal_on<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        m: &mut Memory,
        w: &mut Writing,
    ) -> Result<ExchangeState, Failed> {
        // So many pieces beside the entries: the header and the end.
        let all = self.keeper.entries() + 2;
        if !self.keeper.has_paper() {
            return Err(Failed::TooHard);
        }
        if w.moves.is_none() {
            w.begin(card, m).await?;
            w.moves = Some(all as u32);
        }
        // Nobody changes the vault while its page is not there.
        if w.moves != Some(all as u32) {
            return Err(Failed::Busy);
        }
        m.out.len = match self.keeper.write_paper(&self.organiser, w.at, &mut m.out.bytes) {
            Ok(len) => len.unwrap_or(0),
            Err(_) => return Err(Failed::Flash),
        };
        w.at += 1;
        let over = w.at == all;
        w.put_down(card, m, (over, Str::new())).await?;
        if !over {
            return Ok(ExchangeState::Writing(mille(w.at as u64, all as u64).min(999)));
        }
        self.files_changed();
        let path = w.path.trim_start_matches('/').into();
        Ok(ExchangeState::Written(Handed { path, count: few(all as u32 - 2), left: 0 }))
    }

    /// The same of one that comes in. First its header is read, then somebody
    /// has to type the password.
    async fn unseal_on<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        m: &mut Memory,
        r: &mut Reading,
    ) -> Result<ExchangeState, Failed> {
        let Some(file) = &mut r.file else { return Err(Failed::Gone) };
        if r.sealed.is_none() {
            let mut header = [0; HEADER];
            if card.read_exact_or_eof(file, &mut header).await? < HEADER {
                return Err(Failed::Nothing);
            }
            match Keeper::<F>::can_read(&header) {
                Err(hand_vault::Error::Malformed) => return Err(Failed::Nothing),
                can => _ = can?,
            }
            r.sealed = Some(header);
            return Ok(ExchangeState::Sealed(r.name, false));
        }
        if !self.keeper.has_paper() {
            return Err(Failed::TooHard);
        }
        let stores = r.pass == Pass::Store;
        for _ in 0..ENTRIES {
            let mut front = [0; 4];
            if card.read_exact_or_eof(file, &mut front).await? < front.len() {
                return Err(Failed::Damaged);
            }
            let size = self.keeper.piece_of_paper(front)?;
            let piece = m.out.bytes.get_mut(..size).ok_or(Failed::Damaged)?;
            if card.read_exact_or_eof(file, piece).await? < size {
                return Err(Failed::Damaged);
            }
            let first = self.keeper.is_paper_new();
            let x = &mut r.found;
            match self.keeper.read_paper(&mut self.organiser, front, &mut m.out.bytes, stores) {
                Err(hand_vault::Error::Refused) if first => {
                    self.keeper.end_paper();
                    return Ok(ExchangeState::Sealed(r.name, true));
                }
                Ok(Took::Same) => x.same += 1,
                Ok(Took::New(bytes)) => {
                    x.new += 1;
                    // Only how long it is matters for that.
                    let one = Room::of(Class::new(SECRETS), m.out.bytes.get(..bytes).unwrap_or(&[]));
                    (r.room.bytes, r.room.records) = (r.room.bytes + one.bytes, r.room.records + one.records);
                }
                // Something after the end: two files in one, or worse.
                Ok(Took::End) if file.position() != file.size() => return Err(Failed::Damaged),
                Ok(Took::End) if stores => return Ok(ExchangeState::Stored(r.found)),
                Ok(Took::End) => {
                    x.sealed = x.new + x.same;
                    let fits = self.organiser.lend(|store, _, _| store.fits(r.room));
                    if self.keeper.entries() + usize::from(x.new) > SAFE {
                        return Err(Failed::Full);
                    }
                    fits?;
                    return Ok(ExchangeState::Found(r.found));
                }
                Err(e) => return Err(e.into()),
            }
        }
        let at = mille(file.position(), file.size()).min(999);
        Ok(if stores { ExchangeState::Storing(at) } else { ExchangeState::Looking(at) })
    }

    /// The state after the next piece.
    async fn read_on<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        m: &mut Memory,
        r: &mut Reading,
    ) -> Result<ExchangeState, Failed> {
        if r.file.is_none() {
            let e = self.folder.scratch();
            find(card, &r.folder, r.index, &r.name, e).await?;
            r.file = Some(card.open_entry(e)?);
        }
        if r.is_vault() {
            return self.unseal_on(card, m, r).await;
        }
        let seq = match (r.seq, &r.to) {
            (_, None) => Some(0),
            (seq, _) => seq,
        };
        if let Some(mut seq) = seq {
            if self.organiser.is_visited() {
                return Err(Failed::Busy);
            }
            let mark = self.mark();
            let table = &mut m.table;
            self.organiser.lend(|store, _, here| {
                let mut to = match r.to.take() {
                    Some(to) => to.with(table),
                    None => Importer::begin(table, here, Doubt::KeepBoth, mark),
                };
                let mut more = true;
                for _ in 0..SECTORS {
                    more = more && finish(to.scan(store, &mut seq))?;
                }
                r.to = Some(to.with(&mut []));
                r.seq = more.then_some(seq);
                if !more {
                    r.begin(r.pass, here);
                }
                Ok::<_, Failed>(())
            })?;
            return Ok(self.exchange.state);
        }
        let Some(file) = &mut r.file else { return Err(Failed::Gone) };
        if r.piece.0 == r.piece.1 {
            let piece = &mut m.out.bytes[..AT_ONCE];
            let len = card.read_exact_or_eof(file, piece).await?;
            if r.as_note && piece[..len].contains(&0) {
                return Err(Failed::NoText);
            }
            r.piece = (0, len);
        }
        let (at, size) = (file.position(), file.size());
        let done = self.organiser.lend(|store, env, here| {
            if !finish(r.take(m, store, env))? {
                return Ok(false);
            }
            let Some(to) = r.to.take() else { return Err(Failed::Gone) };
            let to = to.with(&mut m.table);
            let brings = to.counts.added + to.counts.updated > 0;
            let fits = if r.pass == Pass::Look && brings { to.fits(store, &r.estimate) } else { Ok(()) };
            let early = to.counts.early > 0;
            r.to = Some(to.with(&mut []));
            fits?;
            if r.pass == Pass::Store && early {
                r.found = r.result();
                r.begin(Pass::Again, here);
                return Ok(false);
            }
            Ok(true)
        })?;
        Ok(match (done, r.pass) {
            (false, Pass::Look) => ExchangeState::Looking(mille(at, size).min(999)),
            (false, Pass::Store) => ExchangeState::Storing(mille(at, size).min(999)),
            (false, Pass::Again) => ExchangeState::Storing(999),
            (true, Pass::Look) => {
                let found = r.result();
                if found.counts == [0; 4] {
                    return Err(Failed::Nothing);
                }
                // The memory goes back while the owner thinks. Then everything
                // is looked up anew.
                r.to = None;
                ExchangeState::Found(found)
            }
            (true, Pass::Store) => ExchangeState::Stored(r.result()),
            (true, Pass::Again) => ExchangeState::Stored(r.found),
        })
    }
}

impl<F: NorFlash, R: Rest> CardRecords for Joined<'_, F, R> {
    fn exchange_state(&self) -> ExchangeState {
        self.exchange.state
    }
    fn look_into(&mut self, i: usize, as_note: bool) -> bool {
        let Some(row) = self.folder.file(i).filter(|r| !r.folder) else { return false };
        let Some((folder, index)) = self.folder.place(i).filter(|_| !self.exchange_wants()) else { return false };
        let (folder, name) = (folder.into(), row.name);
        self.exchange.job = Job::Read(Reading {
            folder,
            index,
            name,
            as_note,
            sealed: None,
            room: Room::default(),
            file: None,
            pass: Pass::Look,
            seq: None,
            to: None,
            reader: None,
            piece: (0, 0),
            estimate: Estimate::default(),
            found: Intake { name, ..Intake::default() },
        });
        (self.exchange.state, self.exchange.stops) = (ExchangeState::Looking(0), false);
        true
    }
    fn take_in(&mut self) {
        let Job::Read(r) = &mut self.exchange.job else { return };
        if !matches!(self.exchange.state, ExchangeState::Found(_)) {
            return;
        }
        (r.found.locked, r.pass) = (0, Pass::Store);
        if r.is_vault() {
            (r.found.new, r.found.same) = (0, 0);
            self.keeper.rewind_paper();
            if let Some(f) = &mut r.file {
                f.set_position(HEADER as u64);
            }
        }
        self.exchange.state = ExchangeState::Storing(0);
    }
    fn to_hand_out(&self, what: Record) -> (u16, u16) {
        self.organiser.open_and_private(KINDS[what as usize])
    }
    fn hand_out(&mut self, what: Record, table: bool) {
        if self.exchange_wants() {
            return;
        }
        let name = self.words.export_names[what as usize];
        self.write_out(what as usize, table, name);
    }
    fn hand_out_vault(&mut self, password: &str) {
        if self.exchange_wants() || !self.is_open(Lock::Vault) {
            return;
        }
        match self.keeper.begin_paper(None, password) {
            Ok(()) => self.write_out(VAULT, false, self.words.vault),
            Err(e) => self.exchange.fail(e.into(), self.words),
        }
    }
    fn unseal(&mut self, password: &str) {
        let Job::Read(r) = &mut self.exchange.job else { return };
        let (Some(header), ExchangeState::Sealed(..)) = (&r.sealed, self.exchange.state) else { return };
        if let Some(f) = &mut r.file {
            f.set_position(HEADER as u64);
        }
        (r.found.new, r.found.same, r.room) = (0, 0, Room::default());
        match self.keeper.begin_paper(Some(header), password) {
            Ok(()) => self.exchange.state = ExchangeState::Looking(0),
            Err(e) => self.exchange.fail(e.into(), self.words),
        }
    }
    fn end_exchange(&mut self) {
        // Only a file that is half written needs somebody to take it away.
        match self.exchange.job {
            Job::Write(_) => self.exchange.stops = true,
            _ => self.exchange.job = Job::None,
        }
        self.keeper.end_paper();
        self.exchange.state = ExchangeState::Rest;
    }
}

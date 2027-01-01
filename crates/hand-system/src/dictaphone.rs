//! Recordings.
//!
//! Two halves. [`Dictaphone`] is what the screens see: the list, how the
//! running recording goes, and the buttons as [`Order`]s. [`Tape`] records,
//! with `hand-recorder`: whoever has the microphone feeds it, whoever has the
//! card lets it write. On the device those are other tasks than the screens'.
//!
//! The marks of a recording go into a text file beside it, one time to a line,
//! since FLAC has no place for them.

use crate::Work;
use crate::joined::User;
use crate::listing::{NextList, Slot};
use core::fmt::Write as _;
use hand_apps::services::{DateTime, LEVELS, Moment, Recorder, Recording, Take};
use hand_audio::Format as Sound;
use hand_fs::{BlockDevice, DirCursor, DirEntry, Error, File, OpenMode, Volume};
use hand_recorder::chain::ChainConfig;
use hand_recorder::encoder::{BUF_SAMPLES, Format, MAX_HEADER, Params};
use hand_recorder::flac::max_frame_bytes;
use hand_recorder::meter::db;
use hand_recorder::name::{self, FOLDER, Stamp};
use hand_recorder::session::{Config, MAX_CUES, Session, State, StopReason};
use hand_tags::length::duration_ms;
use hand_ui::Str;

/// Recordings that the list has room for: the newest.
pub const ROWS: usize = 200;
/// Bytes that wait for the card: what a [`Tape`] borrows.
pub const RING: usize = 64 * 1024;
/// The preferred size of a write, and how long sound may wait for it.
const CHUNK: usize = 8 * 1024;
const WAIT_MS: u32 = 2000;
/// A bar of the level meter stands for so long.
const LEVEL_MS: u32 = 200;
/// Then a new file begins: far below the 4 GB that a WAV file can have.
const SPLIT_MS: u64 = 6 * 3_600_000;
const MARKS: usize = MAX_CUES;
/// What follows the name of a recording's file with its marks.
pub(crate) const MARKS_FILE: &str = ".marks.txt";

/// What each choice of [`Pref::Recordings`](hand_apps::services::Pref) stands
/// for.
#[must_use]
pub fn params(choice: i32) -> Params {
    let (format, rate) = match choice {
        0 => (Format::Adpcm, 16_000),
        2 => (Format::Flac, 48_000),
        3 => (Format::Wav, 48_000),
        _ => (Format::Flac, 16_000),
    };
    Params { rate, channels: 1, format, level: 0 }
}

/// A button for the [`Tape`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Order {
    Start(Params),
    Pause(bool),
    Mark,
    Stop,
}

/// How the recording goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Progress {
    pub shown: Recording,
    /// Seconds.
    pub marks: [u32; MARKS],
}

#[derive(Clone, Copy)]
struct Row {
    shown: Take,
    file: Str<48>,
    index: u32,
}

/// The list that is shown, for PSRAM: 34 KB.
pub struct Takes([Row; ROWS]);

impl Takes {
    #[must_use]
    pub fn new() -> Self {
        Self([Row { shown: Take::default(), file: Str::new(), index: 0 }; ROWS])
    }
}

impl Default for Takes {
    fn default() -> Self {
        Self::new()
    }
}

/// See the [module's](self) description.
pub struct Dictaphone<'m> {
    rows: &'m mut Takes,
    len: usize,
    has_card: bool,
    listed: bool,
    scan: bool,
    walk: Option<DirCursor>,
    entry: DirEntry,
    /// What a recording without a name of its own is called.
    word: &'static str,
    params: Params,
    orders: [Option<Order>; 4],
    now: Option<Progress>,
}

impl<'m> Dictaphone<'m> {
    /// What a recording without a name is called, in another language.
    pub(crate) fn set_word(&mut self, word: &'static str) {
        self.word = word;
    }

    #[must_use]
    pub fn new(rows: &'m mut Takes, word: &'static str) -> Self {
        Self {
            rows,
            len: 0,
            has_card: false,
            listed: false,
            scan: false,
            walk: None,
            entry: DirEntry::new(),
            word,
            params: params(1),
            orders: [None; 4],
            now: None,
        }
    }

    /// There is a card now, perhaps another one; or there is none.
    pub fn set_card(&mut self, there: bool) {
        (self.has_card, self.listed, self.scan, self.walk, self.len) = (there, false, false, None, 0);
    }

    /// See [`params`].
    pub fn set_choice(&mut self, choice: i32) {
        self.params = params(choice);
    }

    /// Files have changed.
    pub fn look_again(&mut self) {
        if self.listed || self.walk.is_some() {
            (self.scan, self.walk) = (true, None);
        }
    }

    /// The buttons in their order, for the [`Tape`].
    pub fn take_order(&mut self) -> Option<Order> {
        let first = self.orders[0].take();
        self.orders.rotate_left(1);
        first
    }

    /// Something is being recorded, or is about to.
    pub(crate) fn is_busy(&self) -> bool {
        self.now.is_some() || self.orders[0].is_some()
    }

    fn order(&mut self, o: Order) {
        if let Some(free) = self.orders.iter_mut().find(|f| f.is_none()) {
            *free = Some(o);
        }
    }

    /// How the recording goes, or that it has ended, for whatever reason.
    pub fn set_progress(&mut self, p: Option<Progress>) {
        if self.now.is_some() && p.is_none() {
            self.look_again();
        }
        self.now = p;
    }

    /// Takes a recording out of the list. Its folder, its index there and its
    /// file's name, by which it can be deleted.
    pub fn take_out(&mut self, i: usize) -> Option<(&'static str, u32, Str<48>)> {
        let rows = self.rows.0.get_mut(..self.len)?;
        let Row { file, index, .. } = *rows.get(i)?;
        rows.copy_within(i + 1.., i);
        self.len -= 1;
        Some((FOLDER, index, file))
    }

    /// The folder of recording `i`, its index there and its file's name.
    #[must_use]
    pub fn place(&self, i: usize) -> Option<(&'static str, u32, Str<48>)> {
        self.rows.0.get(..self.len)?.get(i).map(|r| (FOLDER, r.index, r.file))
    }

    /// The folder is being read, or shall be.
    pub(crate) fn is_reading(&self) -> bool {
        self.scan || self.walk.is_some()
    }

    /// One short piece of reading the folder: one recording.
    pub async fn step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, next: &mut NextList<'_>) -> Work {
        if !self.has_card {
            return Work::Idle;
        }
        if self.scan || (self.walk.is_some() && !next.is_of(User::Recordings)) {
            if !next.begin(User::Recordings) {
                return Work::Idle;
            }
            self.scan = false;
            self.walk = card.open_dir(FOLDER).await.ok();
            if self.walk.is_none() {
                // No such folder: nothing was recorded yet.
                (self.len, self.listed) = (0, true);
                return Work::Changed;
            }
            return Work::More;
        }
        let Some(at) = &mut self.walk else { return Work::Idle };
        match read_one(card, at, &mut self.entry).await {
            Ok(Some(None)) => return Work::More,
            Ok(Some(Some(s))) => {
                next.push_newer(s, ROWS, at_of);
                return Work::More;
            }
            // Of a damaged folder, what could be read.
            Ok(None) | Err(_) => {}
        }
        let list = next.all();
        // Of the same minute, the later name first.
        list.sort_unstable_by(|a, b| at_of(b).cmp(&at_of(a)).then_with(|| b.name.as_str().cmp(&a.name)));
        for (to, s) in self.rows.0.iter_mut().zip(&*list) {
            *to = row_of(s, self.word);
        }
        (self.walk, self.len, self.listed) = (None, list.len(), true);
        Work::Changed
    }
}

/// When it was made.
pub(crate) fn at_of(s: &Slot) -> Moment {
    Moment { day: s.more[0] as i32, minute: s.more[1] as u16 }
}

fn row_of(s: &Slot, word: &str) -> Row {
    let marks = (s.more[1] >> 16) as u16;
    let shown =
        Take { name: title(stem_of(&s.name), word), seconds: s.size as u32, marks, at: at_of(s), ..Take::default() };
    Row { shown, file: s.name.as_str().into(), index: s.index }
}

/// A file's name without its ending. One that is as long as the list has room
/// for may have lost it already; what is shown is shorter than either.
pub(crate) fn stem_of(name: &Str<64>) -> &str {
    if name.len() > 60 { name } else { name.rsplit_once('.').map_or(name, |n| n.0) }
}

/// The next entry of the folder: `None` at its end, `Some(None)` if it is no
/// recording.
async fn read_one<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    at: &mut DirCursor,
    e: &mut DirEntry,
) -> Result<Option<Option<Slot>>, Error<D::Error>> {
    match card.read_dir_step(at, e).await {
        Err(Error::Again) => return Ok(Some(None)),
        Ok(true) => {}
        Ok(false) => return Ok(None),
        Err(e) => return Err(e),
    }
    let (stem, kind) = e.name().rsplit_once('.').unwrap_or((e.name(), ""));
    let format = match kind {
        _ if e.is_dir() || stem.starts_with('.') => return Ok(Some(None)),
        k if k.eq_ignore_ascii_case("wav") => Sound::Wav,
        k if k.eq_ignore_ascii_case("flac") => Sound::Flac,
        _ => return Ok(Some(None)),
    };
    let mut head = [0; 256];
    let mut f = card.open_entry(e)?;
    let n = card.read_exact_or_eof(&mut f, &mut head).await?;
    let length = duration_ms(format, &head[..n], 0, e.size()).unwrap_or(0);
    let (t, name, index) = (e.modified(), Str::from(e.name()), e.index());
    let mut at =
        DateTime { year: t.year, month: t.month, day: t.day, hour: t.hour, minute: t.minute, weekday: 0 }.moment();
    // Our own files say in their name when they were begun.
    if let Some(begun) = begun(stem) {
        at = begun;
    }
    let mut marks = 0;
    let path = marks_file(stem);
    if let Ok(mut f) = card.open(&path, OpenMode::Read).await {
        let n = card.read_exact_or_eof(&mut f, &mut head).await?;
        marks = head[..n].iter().filter(|b| **b == b'\n').count() as u32;
    }
    let more = [at.day as u32, marks << 16 | u32::from(at.minute)];
    Ok(Some(Some(Slot { name, size: length.div_ceil(1000).into(), index, more, folder: 0 })))
}

fn marks_file(stem: &str) -> Str<128> {
    hand_ui::text!("{FOLDER}/{stem}{MARKS_FILE}")
}

/// When a recording with a name of ours began: "REC-20261224-104100".
fn begun(stem: &str) -> Option<Moment> {
    let digits = stem.strip_prefix("REC-")?;
    let (day, time) = digits.split_once('-')?;
    let time = time.get(..6)?;
    let number = |s: &str, at: core::ops::Range<usize>| s.get(at)?.parse::<u16>().ok();
    let (year, month, d) = (number(day, 0..4)?, number(day, 4..6)?, number(day, 6..8)?);
    let (hour, minute) = (number(time, 0..2)?, number(time, 2..4)?);
    let real = day.len() == 8 && (1..=12).contains(&month) && (1..=31).contains(&d) && hour < 24 && minute < 60;
    let t = DateTime { year, month: month as u8, day: d as u8, hour: hour as u8, minute: minute as u8, weekday: 0 };
    real.then(|| t.moment())
}

/// A name for people.
fn title(stem: &str, word: &str) -> Str<48> {
    match begun(stem) {
        Some(m) => hand_ui::text!("{word} {:02}:{:02}", m.minute / 60, m.minute % 60),
        None => stem.into(),
    }
}

impl Recorder for Dictaphone<'_> {
    fn look_for_takes(&mut self) {
        self.scan |= self.has_card && !self.listed && self.walk.is_none();
    }
    fn recording(&self) -> Option<Recording> {
        self.now.map(|n| n.shown)
    }
    fn mark(&self, i: usize) -> Option<(u32, Str<48>)> {
        let n = self.now.as_ref()?;
        n.marks.get(..n.shown.marks)?.get(i).map(|t| (*t, Str::new()))
    }
    fn record(&mut self) {
        if self.has_card && self.now.is_none() {
            self.order(Order::Start(self.params));
            // Until the first news from the tape.
            self.now = Some(Progress::new(self.word, "", self.params));
        }
    }
    fn stop_recording(&mut self) {
        self.order(Order::Stop);
    }
    fn pause_recording(&mut self, pause: bool) {
        self.order(Order::Pause(pause));
    }
    fn add_mark(&mut self) {
        self.order(Order::Mark);
    }
    /// Known to the whole system only; see [`Joined`](crate::joined::Joined).
    fn hours_left(&self) -> Option<u32> {
        None
    }
    fn takes(&self) -> usize {
        self.len
    }
    fn take(&self, i: usize) -> Option<Take> {
        self.rows.0[..self.len].get(i).map(|r| r.shown)
    }
    /// The player's work, by [`Dictaphone::place`].
    fn play_take(&mut self, _: usize) -> bool {
        false
    }
    /// The same, by its path.
    fn play_recording(&mut self, _: &str) -> bool {
        false
    }
    /// The folder's work, by [`Dictaphone::take_out`].
    fn trash_take(&mut self, _: usize) -> Option<u32> {
        None
    }
}

impl Progress {
    fn new(name: &str, file: &str, p: Params) -> Self {
        let kind = match p.format {
            Format::Wav => "WAV",
            Format::Adpcm => "ADPCM",
            Format::Flac => "FLAC",
        };
        let shown = Recording {
            name: name.into(),
            file: file.into(),
            format: hand_ui::text!("{kind} {} kHz", p.rate / 1000),
            seconds: 0,
            paused: false,
            levels: [0; LEVELS],
            marks: 0,
        };
        Self { shown, marks: [0; MARKS] }
    }
}

/// Why a recording ended that nobody had stopped.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ended {
    CardFull,
    /// It could not be begun, or the card cannot be written any more.
    CardFailed,
}

/// Samples until they make a block, and the block.
type Buffers<'m> = (&'m mut [i16], &'m mut [u8]);
/// For one channel.
const BLOCK: (usize, usize) = (BUF_SAMPLES / 2, max_frame_bytes(1));
/// Bytes for a [`Tape`]. Samples begin at an even place, so one may be lost.
pub const ROOM: usize = RING + BLOCK.1 + 1 + 2 * BLOCK.0;

struct Running<'m> {
    session: Session<&'m mut [i16], &'m mut [u8]>,
    file: File,
    stem: Str<48>,
    progress: Progress,
    /// The loudest since the last bar, and for how many frames.
    peak: (u32, u32),
}

/// Records, one recording after another. 2 KB, and [`ROOM`] bytes elsewhere, most of them for what waits for the
/// card.
pub struct Tape<'m> {
    ring: &'m mut [u8],
    /// While nothing is recorded.
    buffers: Option<Buffers<'m>>,
    running: Option<Running<'m>>,
}

impl<'m> Tape<'m> {
    /// `None` if `room` has not [`ROOM`] bytes.
    #[must_use]
    pub fn new(room: &'m mut [u8]) -> Option<Self> {
        let (ring, rest) = room.split_at_mut_checked(RING)?;
        let (block, rest) = rest.split_at_mut_checked(BLOCK.1)?;
        let samples = bytemuck::pod_align_to_mut::<u8, i16>(rest).1.get_mut(..BLOCK.0)?;
        Some(Self { ring, buffers: Some((samples, block)), running: None })
    }

    /// Ends it, and has the buffers again.
    fn end(&mut self) -> Option<(File, Str<48>, Progress)> {
        let r = self.running.take()?;
        self.buffers = Some(r.session.into_buffers());
        Some((r.file, r.stem, r.progress))
    }

    /// The card is gone, and with it the recording. The file is whole up to the last header that was written.
    pub fn forget(&mut self) {
        self.end();
    }

    /// The sound that it needs now: 16 bits, one channel, at this rate.
    #[must_use]
    pub fn rate(&self) -> Option<u32> {
        self.running.as_ref().map(|r| r.session.params().rate)
    }

    /// For [`Dictaphone::set_progress`].
    #[must_use]
    pub fn progress(&self) -> Option<Progress> {
        self.running.as_ref().map(|r| r.progress)
    }

    /// What the owner pressed. `begun` is the time now, for the file's name,
    /// `None` or a year before 1980 if nobody knows it; `ms` are milliseconds of any clock.
    ///
    /// # Errors
    /// If a recording cannot begin.
    pub async fn order<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        o: Order,
        begun: Option<Stamp>,
        ms: u64,
    ) -> Result<(), Ended> {
        let Self { ring, buffers, running } = self;
        let Some(r) = running else {
            let Order::Start(p) = o else { return Ok(()) };
            let begun = begun.filter(|b| b.year >= 1980);
            let free = card.free_bytes().await.map_err(|_| Ended::CardFailed)?;
            let (file, stem) = match create(card, p, begun).await {
                Ok(f) => f,
                Err(Error::NoSpace) => return Err(Ended::CardFull),
                Err(_) => return Err(Ended::CardFailed),
            };
            // Speech is better for both; music is kept as it is.
            let speech = p.rate == 16_000;
            let config = Config {
                params: p,
                chain: ChainConfig { lowcut: speech, agc: speech, vox_db: 0 },
                limit_ms: None,
                split_ms: Some(SPLIT_MS),
                ring_bytes: RING,
                chunk: CHUNK,
                max_wait_ms: WAIT_MS,
            };
            // They are there whenever nothing runs.
            let Some((samples, block)) = buffers.take() else { return Err(Ended::CardFailed) };
            let mut session = Session::new(config, free, ms, samples, block);
            session.begin(ms, &mut |at, b| put(ring, at, b));
            let name = self::begun(&stem).map_or(stem, |m| hand_ui::text!("{:02}:{:02}", m.minute / 60, m.minute % 60));
            let progress = Progress::new(&name, &hand_ui::text!("{stem}.{}", p.format.ext()) as &Str<40>, p);
            *running = Some(Running { session, file, stem, progress, peak: (0, 0) });
            return Ok(());
        };
        match o {
            Order::Pause(true) => r.session.pause(),
            Order::Pause(false) => r.session.resume(),
            Order::Mark => {
                let i = r.progress.shown.marks;
                if let Some(to) = r.progress.marks.get_mut(i) {
                    *to = (r.session.elapsed_ms() / 1000) as u32;
                    r.progress.shown.marks += 1;
                    r.session.mark();
                }
            }
            Order::Stop => r.session.finish(StopReason::User, ms, &mut |at, b| put(ring, at, b)),
            Order::Start(_) => {}
        }
        r.progress.shown.paused = r.session.state() == State::Paused;
        Ok(())
    }

    /// The next sound, which this changes in place.
    pub fn feed(&mut self, sound: &mut [i16], ms: u64) {
        let Self { ring, running: Some(r), .. } = self else { return };
        r.session.feed(sound, ms, &mut |at, b| put(ring, at, b));
        if let Some(why) = r.session.due_stop() {
            r.session.finish(why, ms, &mut |at, b| put(ring, at, b));
        }
        r.progress.shown.seconds = (r.session.elapsed_ms() / 1000) as u32;
        let peak = u32::from(r.session.status().levels.peak[0]);
        r.peak = (r.peak.0.max(peak), r.peak.1 + sound.len() as u32);
        if r.peak.1 >= r.session.params().rate * LEVEL_MS / 1000 {
            let l = &mut r.progress.shown.levels;
            l.rotate_left(1);
            // From -50 dB to full scale; paused, nothing is written down.
            let bar = if r.progress.shown.paused { 0 } else { db(r.peak.0) + 50 };
            l[LEVELS - 1] = bar.clamp(0, 50) as u8;
            r.peak = (0, 0);
        }
    }

    /// The sound of so many frames was lost: the microphone's task was late.
    pub fn lost(&mut self, frames: u64) {
        if let Some(r) = &mut self.running {
            r.session.lost(frames);
        }
    }

    /// One write to the card, if one is due. Call it again at once unless it
    /// answers [`Work::Idle`]; `Changed` says that the recording has ended.
    ///
    /// # Errors
    /// The reason, if the owner did not stop it. What was recorded is kept.
    pub async fn step<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        begun: Option<Stamp>,
        ms: u64,
    ) -> Result<Work, Ended> {
        let Self { ring, running: Some(r), .. } = self else { return Ok(Work::Idle) };
        if let Some(w) = r.session.next_write(ms) {
            r.file.set_position(w.file_at);
            let ok = card.write(&mut r.file, &ring[w.at..w.at + w.len]).await.is_ok();
            r.session.written(ok, ms);
            if r.session.state() == State::Done {
                self.end();
                return Err(Ended::CardFailed);
            }
            return Ok(Work::More);
        }
        let mut head = [0; MAX_HEADER];
        if r.session.header_due(ms) {
            // From here on the file is whole up to now, whatever happens.
            let n = r.session.header(&mut head, ms);
            r.file.set_position(0);
            let done = card.write(&mut r.file, &head[..n]).await.is_ok() && card.flush_file(&mut r.file).await.is_ok();
            if !done {
                r.session.finish(StopReason::CardError, ms, &mut |at, b| put(ring, at, b));
            }
            return Ok(Work::More);
        }
        if r.session.state() != State::Closing || !r.session.drained() {
            return Ok(Work::Idle);
        }
        let n = r.session.final_header(&mut head);
        let why = r.session.status().stop;
        let params = r.session.params();
        let Some((mut file, stem, progress)) = self.end() else { return Ok(Work::Idle) };
        file.set_position(0);
        let head = card.write(&mut file, &head[..n]).await;
        let closed = card.close(file).await;
        let marks = write_marks(card, &stem, &progress).await;
        if head.is_err() || closed.is_err() || marks.is_err() {
            return Err(Ended::CardFailed);
        }
        match why {
            Some(StopReason::CardFull) => Err(Ended::CardFull),
            Some(StopReason::CardError) => Err(Ended::CardFailed),
            Some(StopReason::Split) => self.order(card, Order::Start(params), begun, ms).await.map(|()| Work::Changed),
            _ => Ok(Work::Changed),
        }
    }
}

fn put(ring: &mut [u8], at: usize, bytes: &[u8]) {
    if let Some(to) = ring.get_mut(at..at + bytes.len()) {
        to.copy_from_slice(bytes);
    }
}

/// A new file and its name without the ending.
async fn create<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    p: Params,
    begun: Option<Stamp>,
) -> Result<(File, Str<48>), Error<D::Error>> {
    match card.create_dir(FOLDER).await {
        Ok(()) | Err(Error::AlreadyExists) => {}
        Err(e) => return Err(e),
    }
    for n in 1..1000 {
        // Without a clock they are numbered; with one, only within a second.
        let suffix = if begun.is_some() { n } else { 0 };
        let path = name::path(FOLDER, begun, n, suffix, p.format.ext());
        match card.open(path.as_str(), OpenMode::CreateNew).await {
            Ok(f) => {
                let stem = path.file_name().rsplit_once('.').map_or("", |n| n.0);
                return Ok((f, stem.into()));
            }
            Err(Error::AlreadyExists) => {}
            Err(e) => return Err(e),
        }
    }
    Err(Error::AlreadyExists)
}

async fn write_marks<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    stem: &str,
    p: &Progress,
) -> Result<(), Error<D::Error>> {
    if p.shown.marks == 0 {
        return Ok(());
    }
    let mut text = Str::<{ MARKS * 10 }>::new();
    for t in &p.marks[..p.shown.marks] {
        _ = writeln!(text, "{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60);
    }
    let mut f = card.open(&marks_file(stem), OpenMode::Truncate).await?;
    card.write(&mut f, text.as_bytes()).await?;
    card.close(f).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_say_when_it_was() {
        let day = DateTime { year: 2026, month: 12, day: 24, ..DateTime::default() }.moment().day;
        assert_eq!(begun("REC-20261224-104159-2"), Some(Moment { day, minute: 641 }));
        assert_eq!(title("REC-20261224-104159", "Recording"), "Recording 10:41");
        for other in ["REC-0007", "REC-20261324-104159", "REC-20261224-2561", "REC-2026é224-104159", "Choir", ""] {
            assert_eq!(begun(other), None, "{other}");
            assert_eq!(title(other, "Recording"), other);
        }
    }
}

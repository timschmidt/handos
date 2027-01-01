//! Files on a host, between the screens, the card and SFTP.
//!
//! Three sides work together, and none waits for another with a lock:
//!
//! - [`Far`] belongs to the screens. It knows the open folder and what was
//!   asked for, and it has the card.
//! - [`serve`] runs on the connection, in the thread of [`crate::ssh`].
//! - [`Line`] is between them: one order at a time goes there. Back come rows
//!   of a folder, and small pieces of work on the card, of which
//!   [`Joined::card_step`](crate::Joined::card_step) does one at a time.
//!
//! A file that comes is made in [`FOLDER`], and moved to its place when all of
//! it is there. One that goes has another name on the host until then,
//! `.NAME.handos-part`. A note on the card says which file it is, with size and
//! time: if the same one is wanted again, it goes on where it was. There is
//! one note, so the next transfer forgets the one before.

use crate::Work;
use crate::carry::trouble;
use crate::folder::{Path, below, by_name, find, short};
use crate::waste::place_for;
use core::cell::RefCell;
use core::cmp::Ordering;
use core::pin::pin;
use embassy_futures::select::{Either, select};
use embassy_sync::blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs};
use embassy_sync::mutex::Mutex as Shared;
use embassy_sync::signal::Signal;
use embedded_io_async::{Read, Write};
use hand_apps::services::{DOWNLOADS, FarKind, FarNews, FarRow, Ferry, NameFault, Trouble};
use hand_apps::strings::Strings;
use hand_fs::{BlockDevice, DirEntry, File, FsKind, OpenMode, Volume};
use hand_net::Apart;
use hand_ssh::sftp::{Attributes, Existing, Get, Put, Sftp, SftpError};
use hand_ssh::{Error, Time};
use hand_ui::{Str, TextBuf as _, text};

/// Where a file is made.
pub const FOLDER: &str = "/.handos/host";
const PART: &str = "/.handos/host/part";
const NOTE: &str = "/.handos/host/note";
/// The first line of the note.
const HEAD: &str = "HandOS transfer 1";
/// Bytes on their way at once.
const PIECE: usize = 4096;
/// So much is compared before something goes on.
const TAIL: usize = 512;
/// So much can be lost if the power fails.
const FLUSH: u64 = 256 << 10;
/// Progress is told so often, in ms: each time makes a picture.
const TELL_MS: u64 = 500;
/// Longest name of a file on the card.
const NAME: usize = 255;

/// What the screens want of the host. The paths are in [`Slip`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Order {
    /// Reads the folder `a`, or the home of the user if that is empty.
    Look,
    /// The same, if the link `a` leads to a folder.
    Follow,
    Make,
    /// From `a` to `b`.
    Rename,
    Remove {
        folder: bool,
    },
    /// Copies `a` to the card.
    Get,
    /// Copies a file of the card into the folder `a`.
    Put {
        replace: bool,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Said {
    /// All rows were handed over.
    Listed,
    /// The link leads to a file.
    IsFile,
    Done,
    Exists,
    Not(Why),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Why {
    Gone,
    Denied,
    Refused,
    Unable,
    /// The file is not what it was when it began.
    Changed,
    NoFile,
    Stopped,
    NoCard,
    Card(Trouble),
}

impl Why {
    fn text(self, order: Option<Order>, s: &Strings) -> &'static str {
        match self {
            Self::Refused if order == Some(Order::Remove { folder: true }) => s.far_not_empty,
            Self::NoCard => s.no_card,
            Self::Card(t) => s.card_troubles[t as usize],
            Self::Gone => s.far_troubles[0],
            Self::Denied => s.far_troubles[1],
            Self::Refused => s.far_troubles[2],
            Self::Unable => s.far_troubles[3],
            Self::Changed => s.far_troubles[4],
            Self::NoFile => s.far_troubles[5],
            Self::Stopped => s.far_troubles[6],
        }
    }
}

/// A piece of work for the other side.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Ask {
    Nothing,
    /// Takes the rows in the buffer. This one needs no card.
    Rows,
    /// Free bytes on the card, if a file of so many can be on it at all.
    Room(u64),
    /// Opens the file that goes to the host. Its length; in the buffer what
    /// tells it from others.
    Source,
    /// Whether the file is still the same.
    Still,
    /// Whether the note is the one in the buffer. If not, it is now, and what
    /// belonged to the other one is gone.
    Note,
    /// How much of a file is there that did not come whole.
    Len,
    /// Empties it.
    Begin,
    Read {
        at: u64,
        len: usize,
    },
    Write {
        at: u64,
        len: usize,
    },
    Flush,
    /// Moves the file to its place. Its name there is in the buffer.
    Finish,
    /// The note is not needed any more.
    Over,
}

struct Slip {
    a: Path,
    b: Path,
    /// The name that the file gets on the card.
    name: Str<NAME>,
    ask: Ask,
    serial: u32,
    /// The last one that was done, and how.
    done: (u32, Result<u64, Why>),
    len: usize,
    buf: [u8; PIECE],
}

impl Slip {
    fn answer(&mut self, done: Result<u64, Why>) {
        (self.ask, self.done) = (Ask::Nothing, (self.serial, done));
    }

    fn put_text(&mut self, s: &str) {
        self.len = s.len().min(PIECE);
        self.buf[..self.len].copy_from_slice(&s.as_bytes()[..self.len]);
    }
}

#[derive(Default)]
struct State {
    order: Option<Order>,
    said: Option<Said>,
    told: Option<(u64, u64)>,
    stop: bool,
}

/// See the [module's](self) description. 6 KB, for PSRAM.
pub struct Line {
    state: Mutex<Cs, RefCell<State>>,
    slip: Shared<Cs, Slip>,
    /// For the connection.
    poke: Signal<Cs, ()>,
    served: Signal<Cs, ()>,
}

impl Default for Line {
    fn default() -> Self {
        Self::new()
    }
}

impl Line {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(RefCell::new(State { order: None, said: None, told: None, stop: false })),
            slip: Shared::new(Slip {
                a: Str::new(),
                b: Str::new(),
                name: Str::new(),
                ask: Ask::Nothing,
                serial: 0,
                done: (0, Ok(0)),
                len: 0,
                buf: [0; PIECE],
            }),
            poke: Signal::new(),
            served: Signal::new(),
        }
    }

    fn with<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        self.state.lock(|s| f(&mut s.borrow_mut()))
    }
}

// -- the side of the connection -------------------------------------------------

enum Fail {
    /// The connection has ended.
    Over(Error),
    Not(Why),
}

impl From<Why> for Fail {
    fn from(w: Why) -> Self {
        Self::Not(w)
    }
}

impl From<SftpError> for Fail {
    fn from(e: SftpError) -> Self {
        Self::Not(match e {
            SftpError::Connection(e) => return Self::Over(e),
            SftpError::Protocol | SftpError::Unfinished => return Self::Over(Error::Protocol),
            SftpError::NoSuchFile => Why::Gone,
            SftpError::Denied => Why::Denied,
            SftpError::Failed => Why::Refused,
            SftpError::Unsupported => Why::Unable,
        })
    }
}

/// Nothing of the connection before is left.
pub(crate) async fn reset(line: &Line) {
    line.slip.lock().await.ask = Ask::Nothing;
    line.with(|s| *s = State::default());
}

/// Does what the screens want, until the connection ends. `news` wakes them,
/// and `who` is the host's name for the note.
pub(crate) async fn serve<R: Read, W: Write, T: Time>(
    line: &Line,
    sftp: &mut Sftp<'_, '_, R, W, T>,
    time: &T,
    who: &str,
    news: impl Fn(),
) -> Error {
    let mut far = Side { line, news, who, time, last: 0 };
    loop {
        let wanted = async {
            loop {
                if let Some(o) = line.with(|s| s.order.take()) {
                    break o;
                }
                line.poke.wait().await;
            }
        };
        let order = match select(sftp.idle(), wanted).await {
            Either::First(e) => return e,
            Either::Second(o) => o,
        };
        // One by one: as a pair they would lie on the stack too.
        let s = line.slip.lock().await;
        let a = s.a;
        let b = s.b;
        drop(s);
        // Any of these may find that the host wants new keys, which takes most
        // of the stack: none of them may lie there for another.
        let done = match order {
            Order::Look => Apart(pin!(far.look(sftp, &a))).await,
            Order::Follow => Apart(pin!(far.follow(sftp, &a))).await,
            Order::Make => sftp.make_dir(&a).await.map(|()| Said::Done).map_err(Fail::from),
            Order::Rename => sftp.rename(&a, &b, false).await.map(|()| Said::Done).map_err(Fail::from),
            Order::Remove { folder: true } => sftp.remove_dir(&a).await.map(|()| Said::Done).map_err(Fail::from),
            Order::Remove { folder: false } => sftp.remove(&a).await.map(|()| Said::Done).map_err(Fail::from),
            Order::Get => Apart(pin!(far.get(sftp, &a))).await,
            Order::Put { replace } => Apart(pin!(far.put(sftp, &a, replace))).await,
        };
        let said = match done {
            Ok(s) => s,
            Err(Fail::Not(w)) => Said::Not(w),
            Err(Fail::Over(e)) => return e,
        };
        line.with(|s| s.said = Some(said));
        (far.news)();
    }
}

struct Side<'l, N, T> {
    line: &'l Line,
    news: N,
    who: &'l str,
    time: &'l T,
    /// When the progress was told.
    last: u64,
}

impl<N: Fn(), T: Time> Side<'_, N, T> {
    /// Has the other side do a piece of work. What it needs is in the buffer
    /// already: nobody else writes there meanwhile.
    async fn call(&self, ask: Ask) -> Result<u64, Why> {
        let mine = {
            let mut s = self.line.slip.lock().await;
            (s.ask, s.serial) = (ask, s.serial.wrapping_add(1));
            s.serial
        };
        (self.news)();
        loop {
            {
                let s = self.line.slip.lock().await;
                if s.done.0 == mine && s.ask == Ask::Nothing {
                    return s.done.1;
                }
            }
            self.line.served.wait().await;
        }
    }

    fn is_stopped(&self) -> bool {
        self.line.with(|s| s.stop)
    }

    fn tell(&mut self, done: u64, all: u64) {
        let now = self.time.now();
        if done == 0 || done == all || now.saturating_sub(self.last) >= TELL_MS {
            self.last = now;
            self.line.with(|s| s.told = Some((done, all)));
            (self.news)();
        }
    }

    async fn look<R: Read, W: Write>(&mut self, sftp: &mut Sftp<'_, '_, R, W, T>, path: &str) -> Result<Said, Fail> {
        if path.is_empty() {
            let home = sftp.real_path::<500>(".").await?;
            self.line.slip.lock().await.a = home.as_str().into();
            self.list(sftp, &home).await
        } else {
            self.list(sftp, path).await
        }
    }

    async fn follow<R: Read, W: Write>(&mut self, sftp: &mut Sftp<'_, '_, R, W, T>, path: &str) -> Result<Said, Fail> {
        if sftp.stat(path).await?.is_dir() { self.list(sftp, path).await } else { Ok(Said::IsFile) }
    }

    async fn list<R: Read, W: Write>(&mut self, sftp: &mut Sftp<'_, '_, R, W, T>, path: &str) -> Result<Said, Fail> {
        let mut all = sftp.list(path).await?;
        self.line.slip.lock().await.len = 0;
        let done = async {
            while let Some(e) = all.next().await? {
                let a = &e.attributes;
                let kind = match () {
                    () if a.is_dir() => FarKind::Folder,
                    () if a.is_link() => FarKind::Link,
                    // Some servers do not say.
                    () if a.is_file() || a.mode.is_none() => FarKind::File,
                    () => FarKind::Other,
                };
                let mut s = self.line.slip.lock().await;
                if s.len + ROW + e.name.len() > PIECE {
                    drop(s);
                    self.call(Ask::Rows).await?;
                    s = self.line.slip.lock().await;
                    s.len = 0;
                }
                let at = s.len;
                s.len += write_row(&mut s.buf[at..], kind, e.usable, a.size.unwrap_or(0), &e.name);
            }
            Ok::<(), Fail>(())
        }
        .await;
        let closed = if matches!(done, Err(Fail::Over(_))) { Ok(()) } else { all.close().await };
        done?;
        closed?;
        self.call(Ask::Rows).await?;
        Ok(Said::Listed)
    }

    /// Writes down which file it is. True if that was there already.
    async fn note(&self, up: bool, host: &str, a: Option<&Attributes>, card: &str) -> Result<bool, Why> {
        let (size, time) = a.map_or((0, 0), |a| (a.size.unwrap_or(0), a.modified.unwrap_or(0)));
        let way = if up { "put" } else { "get" };
        let note: Str<1800> = text!("{HEAD}\n{way}\n{}\n{host}\n{size} {time}\n{card}\n", self.who);
        self.line.slip.lock().await.put_text(&note);
        Ok(self.call(Ask::Note).await? != 0)
    }

    /// The bytes of the card's file that end at `at`, at most [`TAIL`].
    async fn tail(&self, at: u64, out: &mut [u8; TAIL]) -> Result<usize, Why> {
        let n = at.min(TAIL as u64) as usize;
        self.call(Ask::Read { at: at - n as u64, len: n }).await?;
        out[..n].copy_from_slice(&self.line.slip.lock().await.buf[..n]);
        Ok(n)
    }

    async fn get<R: Read, W: Write>(&mut self, sftp: &mut Sftp<'_, '_, R, W, T>, path: &str) -> Result<Said, Fail> {
        let a = sftp.stat(path).await?;
        if a.mode.is_some() && !a.is_file() {
            return Err(Why::NoFile.into());
        }
        let all = a.size.unwrap_or(0);
        self.tell(0, all);
        let mut at = 0;
        if self.note(false, path, Some(&a), "").await? {
            at = self.call(Ask::Len).await?;
            let mut tail = [0; TAIL];
            if at > all
                || at > 0 && {
                    let n = self.tail(at, &mut tail).await?;
                    !sftp.same_tail(path, at, &tail[..n]).await?
                }
            {
                at = 0;
            }
        }
        if at == 0 {
            self.call(Ask::Begin).await?;
        }
        if self.call(Ask::Room(all)).await? < all - at {
            return Err(Why::Card(Trouble::Full).into());
        }
        let mut f = sftp.get(path, at).await?;
        let done = self.pour_in(&mut f, &mut at, all).await;
        let closed = if matches!(done, Err(Fail::Over(_))) { Ok(()) } else { f.close().await };
        done?;
        closed?;
        if at < all {
            return Err(Why::Changed.into());
        }
        self.call(Ask::Finish).await?;
        Ok(Said::Done)
    }

    async fn pour_in<R: Read, W: Write>(
        &mut self,
        f: &mut Get<'_, '_, '_, R, W, T>,
        at: &mut u64,
        all: u64,
    ) -> Result<(), Fail> {
        let mut flushed = *at;
        loop {
            if self.is_stopped() {
                return Err(Why::Stopped.into());
            }
            // Of a file that grows, such as a log, so much as there was. Some
            // of the system's own files have no size and something in them.
            let want = if all == 0 { PIECE } else { (all - *at).min(PIECE as u64) as usize };
            let mut n = 0;
            {
                let mut s = self.line.slip.lock().await;
                while n < want {
                    match f.read(&mut s.buf[n..want]).await? {
                        0 => break,
                        k => n += k,
                    }
                }
            }
            if n == 0 {
                return Ok(());
            }
            self.call(Ask::Write { at: *at, len: n }).await?;
            *at += n as u64;
            if *at - flushed >= FLUSH {
                self.call(Ask::Flush).await?;
                flushed = *at;
            }
            self.tell(*at, all.max(*at));
        }
    }

    async fn put<R: Read, W: Write>(
        &mut self,
        sftp: &mut Sftp<'_, '_, R, W, T>,
        folder: &str,
        replace: bool,
    ) -> Result<Said, Fail> {
        let all = self.call(Ask::Source).await?;
        let (source, name): (Str<900>, Str<NAME>) = {
            let s = self.line.slip.lock().await;
            (core::str::from_utf8(&s.buf[..s.len]).unwrap_or("").into(), s.name)
        };
        // Whoever looks into the folder meanwhile sees what it is.
        let begin = &name[..name.floor_char_boundary(NAME - 15)];
        let folder = if folder == "/" { "" } else { folder };
        let (to, part) = (below(folder, &name), below(folder, &text!(".{begin}.handos-part") as &Str<NAME>));
        let (to, part) = (&*to.ok_or(Why::Card(Trouble::TooLong))?, &*part.ok_or(Why::Card(Trouble::TooLong))?);
        self.tell(0, all);
        if !replace {
            match sftp.stat(to).await {
                Ok(_) => return Ok(Said::Exists),
                Err(SftpError::NoSuchFile) => {}
                Err(e) => return Err(e.into()),
            }
        }
        let mut at = 0;
        if self.note(true, to, None, &source).await? {
            at = match sftp.stat(part).await {
                Ok(a) => a.size.filter(|s| *s <= all).unwrap_or(0),
                Err(SftpError::NoSuchFile) => 0,
                Err(e) => return Err(e.into()),
            };
            let mut tail = [0; TAIL];
            if at > 0 {
                let n = self.tail(at, &mut tail).await?;
                if !sftp.same_tail(part, at, &tail[..n]).await? {
                    at = 0;
                }
            }
        }
        let mut f = sftp.put(part, if at > 0 { Existing::Continue } else { Existing::Replace }).await?;
        let done = if f.position() == at { self.pour_out(&mut f, at, all).await } else { Err(Why::Changed.into()) };
        let finished = if matches!(done, Err(Fail::Over(_))) { Ok(()) } else { f.finish().await };
        done?;
        finished?;
        // Somebody may have changed either of them meanwhile.
        if sftp.stat(part).await?.size.is_some_and(|s| s != all) || self.call(Ask::Still).await? == 0 {
            return Err(Why::Changed.into());
        }
        // Few servers cannot do both at once.
        if replace && !sftp.can_replace() {
            match sftp.remove(to).await {
                Ok(()) | Err(SftpError::NoSuchFile) => {}
                Err(e) => return Err(e.into()),
            }
        }
        sftp.rename(part, to, replace).await?;
        self.call(Ask::Over).await?;
        Ok(Said::Done)
    }

    async fn pour_out<R: Read, W: Write>(
        &mut self,
        f: &mut Put<'_, '_, '_, R, W, T>,
        mut at: u64,
        all: u64,
    ) -> Result<(), Fail> {
        while at < all {
            if self.is_stopped() {
                return Err(Why::Stopped.into());
            }
            let len = (all - at).min(PIECE as u64) as usize;
            self.call(Ask::Read { at, len }).await?;
            f.write_all(&self.line.slip.lock().await.buf[..len]).await?;
            at += len as u64;
            self.tell(f.confirmed(), all);
        }
        Ok(())
    }
}

// -- the rows of a folder -------------------------------------------------------

/// Bytes of a row besides its name: what it is, its size, and the length.
const ROW: usize = 1 + 8 + 1;
/// In the first byte: the name cannot be used.
const UNUSABLE: u8 = 0x80;

fn write_row(to: &mut [u8], kind: FarKind, usable: bool, size: u64, name: &str) -> usize {
    to[0] = kind as u8 | if usable { 0 } else { UNUSABLE };
    to[1..9].copy_from_slice(&size.to_le_bytes());
    to[9] = name.len() as u8;
    to[ROW..ROW + name.len()].copy_from_slice(name.as_bytes());
    ROW + name.len()
}

struct RowRef<'b> {
    kind: FarKind,
    usable: bool,
    size: u64,
    name: &'b str,
    /// Bytes of all this.
    len: usize,
}

fn read_row(b: &[u8]) -> Option<RowRef<'_>> {
    let (head, rest) = b.split_first_chunk::<ROW>()?;
    let name = core::str::from_utf8(rest.get(..head[9].into())?).ok()?;
    let kind = [FarKind::File, FarKind::Folder, FarKind::Link, FarKind::Other];
    let kind = *kind.get(usize::from(head[0] & !UNUSABLE))?;
    let size = u64::from_le_bytes(head[1..9].try_into().ok()?);
    Some(RowRef { kind, usable: head[0] & UNUSABLE == 0, size, name, len: ROW + name.len() })
}

/// The rows in one piece of memory: they lie at its front as they came, and
/// where each begins is at its end, in order, two bytes for each.
#[derive(Clone, Copy, Debug, Default)]
struct Rows {
    len: usize,
    used: usize,
    /// Something had no room.
    more: bool,
}

impl Rows {
    /// So much can be told apart by two bytes.
    const MOST: usize = 1 << 16;

    fn get<'b>(&self, room: &'b [u8], i: usize) -> Option<RowRef<'b>> {
        if i >= self.len {
            return None;
        }
        let at = room.len().min(Self::MOST).checked_sub(2 * (self.len - i))?;
        let begin = u16::from_le_bytes([*room.get(at)?, *room.get(at + 1)?]);
        read_row(room.get(begin.into()..self.used)?)
    }

    /// Puts it where it belongs: folders first, then as people sort.
    fn insert(&mut self, room: &mut [u8], row: &[u8]) {
        let Some(new) = read_row(row) else { return };
        let end = room.len().min(Self::MOST);
        let table = end - 2 * self.len;
        if self.used + row.len() + 2 > table {
            self.more = true;
            return;
        }
        let order = |r: &RowRef<'_>| {
            let last = |k| k != FarKind::Folder;
            let o = last(r.kind).cmp(&last(new.kind)).then_with(|| by_name(r.name, new.name));
            o.then_with(|| r.name.cmp(new.name))
        };
        let (mut low, mut high) = (0, self.len);
        while low < high {
            let middle = usize::midpoint(low, high);
            let before = self.get(room, middle).is_some_and(|r| order(&r) == Ordering::Less);
            if before { low = middle + 1 } else { high = middle }
        }
        room.copy_within(table..table + 2 * low, table - 2);
        let at = table - 2 + 2 * low;
        room[at..at + 2].copy_from_slice(&(self.used as u16).to_le_bytes());
        room[self.used..self.used + row.len()].copy_from_slice(row);
        (self.len, self.used) = (self.len + 1, self.used + row.len());
    }
}

// -- the side of the card -------------------------------------------------------

/// Something in a folder of the card: where, and how its name begins.
pub(crate) type Source = (Path, u32, Str<64>);

/// The file that stays open between two pieces.
#[derive(Default)]
struct Desk(Option<File>);

type Done<E> = Result<u64, hand_fs::Error<E>>;

impl Desk {
    async fn part<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
    ) -> Result<Option<&mut File>, hand_fs::Error<D::Error>> {
        if self.0.is_none() {
            match card.open(PART, OpenMode::ReadWrite).await {
                Ok(f) => self.0 = Some(f),
                Err(hand_fs::Error::NotFound) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(self.0.as_mut())
    }

    async fn close<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) {
        if let Some(f) = self.0.take() {
            // If that fails, less of it counts.
            _ = card.close(f).await;
        }
    }

    async fn serve<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        slip: &mut Slip,
        source: Option<&Source>,
        e: &mut DirEntry,
    ) -> Done<D::Error> {
        use hand_fs::Error as E;
        match slip.ask {
            Ask::Nothing | Ask::Rows => {}
            Ask::Room(size) => {
                if size > u64::from(u32::MAX) && card.kind() != FsKind::ExFat {
                    return Err(E::FileTooLarge);
                }
                if card.is_read_only() {
                    return Err(E::ReadOnly);
                }
                return card.free_bytes_step().await;
            }
            Ask::Source | Ask::Still => {
                let (folder, index, name) = source.ok_or(E::NotFound)?;
                find(card, folder, *index, name, e).await?;
                if e.is_dir() {
                    return Err(E::IsADirectory);
                }
                let t = e.modified();
                let id: Str<900> = text!(
                    "{folder}/{}\n{} {}-{}-{} {}:{}:{} {}",
                    e.name(),
                    e.size(),
                    t.year,
                    t.month,
                    t.day,
                    t.hour,
                    t.minute,
                    t.second,
                    e.first_cluster()
                );
                if slip.ask == Ask::Still {
                    return Ok(u64::from(card_note_ends(card, &id).await?));
                }
                self.0 = Some(card.open_entry(e)?);
                slip.put_text(&id);
                slip.name = e.name().into();
                return Ok(e.size());
            }
            Ask::Note => {
                let note = &slip.buf[..slip.len];
                if is_note(card, note).await? {
                    return Ok(1);
                }
                // What is there belongs to another one. It goes first: nobody
                // may take it for a part of this one.
                for old in [PART, NOTE] {
                    remove(card, old).await?;
                }
                card.flush().await?;
                for d in ["/.handos", FOLDER] {
                    make(card, d).await?;
                }
                let mut f = card.open(NOTE, OpenMode::Truncate).await?;
                if card.write(&mut f, note).await? != note.len() {
                    return Err(E::NoSpace);
                }
                card.close(f).await?;
            }
            Ask::Len => return Ok(self.part(card).await?.map_or(0, |f| f.size())),
            Ask::Begin => {
                self.0 = None;
                self.0 = Some(card.open(PART, OpenMode::Truncate).await?);
            }
            Ask::Read { at, len } => {
                let f = if self.0.is_some() { self.0.as_mut() } else { self.part(card).await? };
                let f = f.ok_or(E::NotFound)?;
                f.set_position(at);
                if card.read_step(f, &mut slip.buf[..len]).await? != len {
                    return Err(E::Corrupt);
                }
            }
            Ask::Write { at, len } => {
                let f = self.part(card).await?.ok_or(E::NotFound)?;
                f.set_position(at);
                if card.write(f, &slip.buf[..len]).await? != len {
                    return Err(E::NoSpace);
                }
            }
            Ask::Flush => {
                if let Some(f) = &mut self.0 {
                    card.flush_file(f).await?;
                }
            }
            Ask::Finish => {
                if let Some(f) = self.part(card).await?.cloned() {
                    self.0 = None;
                    card.close(f).await?;
                }
                make(card, DOWNLOADS).await?;
                let mut to = Path::new();
                place_for(card, DOWNLOADS, &slip.name, &mut to, false).await?;
                card.rename(PART, &to).await?;
                remove(card, NOTE).await?;
                card.flush().await?;
                slip.put_text(to.rsplit_once('/').map_or("", |p| p.1));
            }
            Ask::Over => {
                self.0 = None;
                remove(card, NOTE).await?;
                card.flush().await?;
            }
        }
        Ok(0)
    }
}

/// Whether the note on the card is this one. One that is damaged is another.
async fn is_note<D: BlockDevice>(card: &mut Volume<'_, D>, note: &[u8]) -> Result<bool, hand_fs::Error<D::Error>> {
    let mut f = match card.open(NOTE, OpenMode::Read).await {
        Err(hand_fs::Error::NotFound | hand_fs::Error::NotADirectory) => return Ok(false),
        f => f?,
    };
    let mut same = f.size() == note.len() as u64;
    let mut b = [0; 128];
    for part in note.chunks(b.len()) {
        same = same && card.read_exact_or_eof(&mut f, &mut b[..part.len()]).await? == part.len();
        same &= b[..part.len()] == *part;
    }
    Ok(same)
}

/// Whether the note is about this file of the card.
async fn card_note_ends<D: BlockDevice>(card: &mut Volume<'_, D>, id: &str) -> Result<bool, hand_fs::Error<D::Error>> {
    let mut f = card.open(NOTE, OpenMode::Read).await?;
    let Some(at) = f.size().checked_sub(id.len() as u64 + 1) else { return Ok(false) };
    f.set_position(at);
    let (mut same, mut b) = (true, [0; 128]);
    for part in id.as_bytes().chunks(b.len()) {
        let n = card.read_exact_or_eof(&mut f, &mut b[..part.len()]).await?;
        same &= b[..n] == *part;
    }
    Ok(same)
}

async fn remove<D: BlockDevice>(card: &mut Volume<'_, D>, path: &str) -> Result<(), hand_fs::Error<D::Error>> {
    match card.remove(path).await {
        Err(hand_fs::Error::NotFound | hand_fs::Error::NotADirectory) => Ok(()),
        done => done,
    }
}

async fn make<D: BlockDevice>(card: &mut Volume<'_, D>, folder: &str) -> Result<(), hand_fs::Error<D::Error>> {
    match card.create_dir(folder).await {
        Err(hand_fs::Error::AlreadyExists) => Ok(()),
        done => done,
    }
}

// -- the side of the screens ----------------------------------------------------

/// What the screens know of the files of a host, 3 KB. The rows lie in memory
/// that the terminal lends, as it has nothing to show meanwhile.
#[derive(Default)]
pub struct Far<'m> {
    line: Option<&'m Line>,
    desk: Desk,
    /// It may be closed.
    rests: bool,
    source: Option<Source>,
    entry: DirEntry,
    path: Path,
    rows: Rows,
    /// Counts how often the folder was read, for [`FarRow::id`].
    reads: u32,
    /// The rows that come begin a new list.
    fresh: bool,
    opened: (u32, usize),
    /// Where the next list begins.
    from: Str<NAME>,
    wish: Option<Order>,
    now: Option<Order>,
    a: Path,
    b: Path,
    name: Str<NAME>,
    open: bool,
    ferry: Option<Ferry>,
    news: Option<FarNews>,
}

impl<'m> Far<'m> {
    /// Before this there are no files of hosts.
    pub fn set_line(&mut self, line: &'m Line) {
        self.line = Some(line);
    }

    /// Nothing is known any more: another host, or none.
    pub(crate) fn clear(&mut self) {
        (self.rows, self.path, self.source) = (Rows::default(), Path::new(), None);
        (self.a, self.b, self.name, self.from) = (Path::new(), Path::new(), Str::new(), Str::new());
        (self.opened, self.news) = ((self.opened.0.wrapping_add(1), 0), None);
        self.end();
    }

    /// The connection is gone.
    fn end(&mut self) {
        (self.wish, self.now, self.ferry, self.open, self.rests) = (None, None, None, false, true);
    }

    pub(crate) fn set_card(&mut self) {
        self.desk.0 = None;
    }

    pub(crate) fn folder(&self) -> Str<96> {
        // The end of it says more than the beginning.
        let p = self.path.as_str();
        if p.len() <= 96 { p.into() } else { text!("…{}", &p[p.ceil_char_boundary(p.len() - 93)..]) }
    }

    pub(crate) fn opened(&self) -> (u32, usize) {
        self.opened
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.now.is_some() || self.wish.is_some()
    }

    pub(crate) fn len(&self) -> usize {
        self.rows.len
    }

    pub(crate) fn has_more(&self) -> bool {
        self.rows.more
    }

    fn id(&self, i: usize) -> u32 {
        (self.reads & 0xff) << 16 | i as u32 & 0xffff
    }

    pub(crate) fn row(&self, room: &[u8], i: usize) -> Option<FarRow> {
        let r = self.rows.get(room, i)?;
        Some(FarRow { name: short(r.name), kind: r.kind, bytes: r.size, id: self.id(i) })
    }

    /// The row with this id, if the folder was not read again since.
    fn of<'b>(&self, room: &'b [u8], id: u32) -> Option<RowRef<'b>> {
        let i = (id & 0xffff) as usize;
        self.rows.get(room, i).filter(|r| self.id(i) == id && r.usable)
    }

    fn path_of(&self, name: &str) -> Option<Path> {
        below(if self.path == "/" { "" } else { &self.path }, name)
    }

    fn can_ask(&self) -> bool {
        self.open && !self.is_busy()
    }

    pub(crate) fn enter(&mut self, room: &[u8], id: u32) -> bool {
        let Some(r) = self.of(room, id).filter(|_| self.can_ask()) else { return false };
        let Some(path) = self.path_of(r.name) else { return false };
        self.wish = Some(match r.kind {
            FarKind::Folder => Order::Look,
            FarKind::Link => Order::Follow,
            FarKind::File => Order::Get,
            FarKind::Other => return false,
        });
        (self.a, self.name, self.from) = (path, card_name(r.name), Str::new());
        if r.kind == FarKind::File {
            self.ferry = Some(Ferry { name: short(r.name).as_str().into(), up: false, done: 0, all: r.size });
        }
        true
    }

    pub(crate) fn leave(&mut self) -> bool {
        let path = self.path;
        let Some((above, name)) = path.rsplit_once('/').filter(|p| !p.1.is_empty() && self.can_ask()) else {
            return false;
        };
        self.a = if above.is_empty() { "/".into() } else { above.into() };
        (self.from, self.wish) = (name.into(), Some(Order::Look));
        true
    }

    fn check(&self, room: &[u8], name: &str) -> Result<Path, NameFault> {
        let name = name.trim();
        if name.is_empty()
            || [".", ".."].contains(&name)
            || name.contains(|c: char| c.is_control() || "/\\".contains(c))
        {
            return Err(NameFault::Bad);
        }
        if (0..self.rows.len).any(|i| self.rows.get(room, i).is_some_and(|r| r.name == name)) {
            return Err(NameFault::Taken);
        }
        self.path_of(name).filter(|_| self.can_ask()).ok_or(NameFault::Busy)
    }

    pub(crate) fn make_folder(&mut self, room: &[u8], name: &str) -> Result<(), NameFault> {
        self.a = self.check(room, name)?;
        (self.from, self.wish) = (name.trim().into(), Some(Order::Make));
        Ok(())
    }

    pub(crate) fn rename(&mut self, room: &[u8], id: u32, name: &str) -> Result<(), NameFault> {
        let r = self.of(room, id).ok_or(NameFault::Busy)?;
        // The same name again is no fault. A long one was shown cut.
        if *short(r.name) == *name.trim() {
            return Ok(());
        }
        let (new, old) = (self.check(room, name)?, self.path_of(r.name).ok_or(NameFault::Busy)?);
        (self.a, self.b, self.from, self.wish) = (old, new, name.trim().into(), Some(Order::Rename));
        Ok(())
    }

    pub(crate) fn delete(&mut self, room: &[u8], id: u32) -> bool {
        let Some(r) = self.of(room, id).filter(|_| self.can_ask()) else { return false };
        let Some(path) = self.path_of(r.name) else { return false };
        (self.a, self.from) = (path, Str::new());
        self.wish = Some(Order::Remove { folder: r.kind == FarKind::Folder });
        true
    }

    /// Copies this file of the card to the open folder. None: that of before.
    pub(crate) fn send(&mut self, source: Option<Source>, replace: bool) -> bool {
        if !self.can_ask() || self.path.is_empty() {
            return false;
        }
        self.source = source.or(self.source);
        let Some((_, _, name)) = self.source else { return false };
        self.a = self.path;
        self.ferry = Some(Ferry { name: name.as_str().into(), up: true, done: 0, all: 0 });
        self.wish = Some(Order::Put { replace });
        true
    }

    pub(crate) fn ferry(&self) -> Option<Ferry> {
        self.ferry
    }

    pub(crate) fn stop(&mut self) {
        if matches!(self.wish, Some(Order::Get | Order::Put { .. })) {
            (self.wish, self.ferry) = (None, None);
        } else if let Some(l) = self.line.filter(|_| self.ferry.is_some()) {
            l.with(|s| s.stop = true);
        }
    }

    pub(crate) fn take_news(&mut self) -> Option<FarNews> {
        self.news.take()
    }

    /// Brings everything both ways between the screens and [`serve`]. `open`:
    /// there is a connection for files. `room` is the memory for the rows. True
    /// if there is something else to see.
    pub(crate) fn exchange(&mut self, open: bool, room: &mut [u8], card: bool, words: &Strings) -> bool {
        let Some(line) = self.line else { return false };
        let mut news = open != self.open;
        if news && open {
            self.end();
            (self.a, self.wish, self.open) = (self.path, Some(Order::Look), true);
        } else if news {
            self.end();
        }
        if !open {
            return news;
        }
        if let (Some((done, all)), Some(f)) = (line.with(|s| s.told.take()), &mut self.ferry) {
            (f.done, f.all, news) = (done, all, true);
        }
        let Ok(mut slip) = line.slip.try_lock() else { return news };
        let slip = &mut *slip;
        if slip.ask == Ask::Rows {
            self.take_rows(room, &slip.buf[..slip.len]);
            slip.answer(Ok(0));
            line.served.signal(());
        } else if slip.ask != Ask::Nothing && !card {
            slip.answer(Err(Why::NoCard));
            line.served.signal(());
        }
        if let Some(said) = line.with(|s| s.said.take()) {
            self.hear(said, slip, room, words);
            news = true;
        }
        if self.now.is_none()
            && let Some(o) = self.wish.take()
        {
            (slip.a, slip.b, slip.name) = (self.a, self.b, self.name);
            line.with(|s| (s.order, s.said, s.told, s.stop) = (Some(o), None, None, false));
            line.poke.signal(());
            (self.now, self.fresh, news) = (Some(o), true, true);
        }
        news
    }

    fn take_rows(&mut self, room: &mut [u8], mut b: &[u8]) {
        if core::mem::take(&mut self.fresh) {
            self.rows = Rows::default();
            self.reads = self.reads.wrapping_add(1);
        }
        while let Some(n) = read_row(b).map(|r| r.len) {
            self.rows.insert(room, &b[..n]);
            b = &b[n..];
        }
    }

    fn hear(&mut self, said: Said, slip: &Slip, room: &[u8], s: &Strings) {
        let order = self.now.take();
        let ferry = self.ferry.take();
        self.rests = true;
        let mut say = |t: Str<96>| self.news = Some(FarNews::Said(t));
        match (said, order) {
            (Said::Listed, _) => {
                let same = self.path == slip.a.as_str();
                let row = (0..self.rows.len).find(|i| self.rows.get(room, *i).is_some_and(|r| r.name == &*self.from));
                // The screen follows the chosen row by itself.
                if !same || row.is_some() {
                    self.opened = (self.opened.0.wrapping_add(1), row.unwrap_or(0));
                }
                (self.path, self.from) = (slip.a, Str::new());
            }
            (Said::IsFile, _) => {
                let name = self.a.rsplit_once('/').map_or("", |p| p.1);
                self.ferry = Some(Ferry { name: short(name).as_str().into(), ..Ferry::default() });
                self.wish = Some(Order::Get);
            }
            (Said::Done, Some(Order::Get)) => {
                let name = core::str::from_utf8(&slip.buf[..slip.len]).unwrap_or("");
                say(text!("{} {}", s.far_got, short(name)));
            }
            (Said::Done, o) => {
                if let Some(Order::Put { .. }) = o {
                    say(text!("{} {}", s.far_sent, ferry.unwrap_or_default().name));
                    self.from = slip.name;
                }
                // What was done shows in the folder.
                (self.a, self.wish) = (self.path, Some(Order::Look));
            }
            (Said::Exists, _) => self.news = Some(FarNews::Exists(ferry.unwrap_or_default().name)),
            (Said::Not(w), o) => say(w.text(o, s).into()),
        }
    }

    /// Does one piece of the work on the card.
    pub(crate) async fn step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> Work {
        let Some(line) = self.line else { return Work::Idle };
        if core::mem::take(&mut self.rests) {
            self.desk.close(card).await;
        }
        let Ok(mut slip) = line.slip.try_lock() else { return Work::Idle };
        let slip = &mut *slip;
        if matches!(slip.ask, Ask::Nothing | Ask::Rows) {
            return Work::Idle;
        }
        let done = match self.desk.serve(card, slip, self.source.as_ref(), &mut self.entry).await {
            // The same is asked with the next piece of work.
            Err(hand_fs::Error::Again) => return Work::More,
            Err(hand_fs::Error::IsADirectory) => Err(Why::NoFile),
            Err(x) => {
                self.desk.0 = None;
                Err(if slip.ask == Ask::Still { Why::Changed } else { Why::Card(trouble(&x)) })
            }
            Ok(n) => Ok(n),
        };
        slip.answer(done);
        line.served.signal(());
        // Nobody will say when it is over.
        self.rests |= !self.open;
        Work::More
    }
}

/// A name that a card can have and that is not hidden there.
fn card_name(name: &str) -> Str<NAME> {
    let mut out = Str::new();
    for c in name.chars() {
        out.push(if c.is_control() || "\"*/:<>?\\|".contains(c) { '_' } else { c });
    }
    if out.starts_with('.') {
        _ = out.splice(0..1, "_");
    }
    while out.ends_with(['.', ' ']) {
        let end = out.len() - 1;
        _ = out.splice(end..end + 1, "_");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use hand_fs::host::{FaultyDisk, SparseDisk, blank, block_on};
    use hand_fs::{CacheSlot, MountOptions};

    type Disk = FaultyDisk<SparseDisk>;

    fn with<T>(disk: &mut Disk, f: impl AsyncFnOnce(&mut Volume<'_, &mut Disk>) -> T) -> Option<T> {
        let mut cache = [CacheSlot::EMPTY; 8];
        block_on(async {
            let mut card = Volume::mount(disk, &mut cache, MountOptions::default()).await.ok()?;
            Some(f(&mut card).await)
        })
    }

    async fn ask<D: BlockDevice>(d: &mut Desk, card: &mut Volume<'_, D>, slip: &mut Slip, ask: Ask) -> Option<u64> {
        slip.ask = ask;
        loop {
            match d.serve(card, slip, None, &mut DirEntry::new()).await {
                Err(hand_fs::Error::Again) => {}
                done => return done.ok(),
            }
        }
    }

    fn slip() -> Box<Slip> {
        let mut s = Box::new(Line::new().slip.into_inner());
        s.name = "song.bin".into();
        s
    }

    /// As `get` does it, from a host that has `data`. Where it began.
    async fn get<D: BlockDevice>(card: &mut Volume<'_, D>, data: &[u8]) -> Option<u64> {
        let (mut d, mut s) = (Desk::default(), slip());
        s.put_text("the note of this file");
        let known = ask(&mut d, card, &mut s, Ask::Note).await? != 0;
        let mut at = if known { ask(&mut d, card, &mut s, Ask::Len).await? } else { 0 };
        if at > 0 {
            let n = at.min(TAIL as u64) as usize;
            ask(&mut d, card, &mut s, Ask::Read { at: at - n as u64, len: n }).await?;
            if s.buf[..n] != data[at as usize - n..at as usize] {
                at = 0;
            }
        }
        let begun = at;
        if at == 0 {
            ask(&mut d, card, &mut s, Ask::Begin).await?;
        }
        for (i, piece) in data[at as usize..].chunks(PIECE).enumerate() {
            s.buf[..piece.len()].copy_from_slice(piece);
            ask(&mut d, card, &mut s, Ask::Write { at, len: piece.len() }).await?;
            at += piece.len() as u64;
            if i % 3 == 2 {
                ask(&mut d, card, &mut s, Ask::Flush).await?;
            }
        }
        ask(&mut d, card, &mut s, Ask::Finish).await?;
        Some(begun)
    }

    async fn contents<D: BlockDevice>(card: &mut Volume<'_, D>, path: &str) -> Option<Vec<u8>> {
        let mut f = card.open(path, OpenMode::Read).await.ok()?;
        let mut b = vec![0; f.size() as usize];
        (card.read_exact_or_eof(&mut f, &mut b).await.ok()? == b.len()).then_some(b)
    }

    /// The power goes at every single write. What is in the folder of
    /// downloads is whole, and the next try ends well.
    #[test]
    fn a_power_cut_at_any_write() {
        let data: Vec<u8> = (0..60_000u32).map(|i| (i.wrapping_mul(0x9e37_79b1) >> 23) as u8).collect();
        for kind in [FsKind::ExFat, FsKind::Fat16] {
            let fresh = blank(kind, 8, 128 << 11);
            let (mut went_on, mut cut) = (0, 0);
            loop {
                let mut disk = FaultyDisk::new(fresh.clone(), Some(cut));
                let done = with(&mut disk, async |c| get(c, &data).await.is_some());
                let whole = !disk.is_cut();
                disk.writes_left = None;
                let begun = with(&mut disk, async |c| {
                    let there = contents(c, "/Downloads/song.bin").await;
                    assert!(there.as_ref().is_none_or(|b| *b == data), "{kind:?} {cut}: half a file");
                    assert!(done != Some(true) || there.is_some(), "{kind:?} {cut}");
                    let begun = get(c, &data).await.unwrap();
                    // If it was there, this is a second one.
                    let name = if there.is_some() { "/Downloads/song (2).bin" } else { "/Downloads/song.bin" };
                    assert!(contents(c, name).await.unwrap() == data, "{kind:?} {cut}");
                    begun
                });
                went_on += usize::from(begun.unwrap() > 0);
                if whole {
                    break;
                }
                cut += 1;
            }
            assert!(went_on > 10, "{kind:?}: {went_on} of {cut}");
        }
    }

    /// What another device left on the card, or a damaged note, is no part of
    /// this file.
    #[test]
    fn a_foreign_note_counts_for_nothing() {
        let mut disk = FaultyDisk::new(blank(FsKind::ExFat, 8, 32 << 11), None);
        let data = [7; 5000];
        for note in [
            &b""[..],
            b"the note of this fil",
            b"the note of this file and more",
            b"the note of that file",
            &[0xff; 40],
        ] {
            let begun = with(&mut disk, async |c| {
                for d in ["/.handos", FOLDER] {
                    make(c, d).await.unwrap();
                }
                for (path, what) in [(NOTE, note), (PART, &[7; 600])] {
                    let mut f = c.open(path, OpenMode::Truncate).await.unwrap();
                    c.write(&mut f, what).await.unwrap();
                    c.close(f).await.unwrap();
                }
                get(c, &data).await.unwrap()
            });
            assert_eq!(begun, Some(0));
        }
    }

    #[test]
    fn rows_are_sorted_and_end_where_the_room_does() {
        let (mut room, mut rows, mut b) = (vec![0; 400], Rows::default(), [0; 300]);
        for (kind, name) in [
            (FarKind::File, "b10"),
            (FarKind::File, "b9"),
            (FarKind::Link, "A"),
            (FarKind::Folder, "z"),
            (FarKind::File, ""),
        ] {
            let n = write_row(&mut b, kind, true, 5, name);
            rows.insert(&mut room, &b[..n]);
        }
        let names =
            |r: &Rows, room: &[u8]| (0..).map_while(|i| r.get(room, i).map(|r| r.name.to_owned())).collect::<Vec<_>>();
        assert_eq!(names(&rows, &room), ["z", "", "A", "b9", "b10"]);
        for i in 0..40 {
            let n = write_row(&mut b, FarKind::File, true, i, &format!("name {i}"));
            rows.insert(&mut room, &b[..n]);
        }
        assert!(rows.more);
        assert_eq!(names(&rows, &room).len(), rows.len);
        assert!(rows.len > 10 && rows.len < 45);
        // The largest list there can be, in more room than two bytes reach.
        let (mut room, mut rows) = (vec![0; 128 << 10], Rows::default());
        for i in 0..9000u64 {
            let n = write_row(&mut b, FarKind::File, true, i, &format!("{i}"));
            rows.insert(&mut room, &b[..n]);
        }
        assert!(rows.more && (0..rows.len).all(|i| rows.get(&room, i).unwrap().size == i as u64));
    }

    /// Whatever lies in the memory: no panic.
    #[test]
    fn damaged_rows_are_none() {
        let mut seed = 3u32;
        let mut random = || {
            seed = seed.wrapping_mul(0x0019_660d).wrapping_add(0x3c6e_f35f);
            (seed >> 24) as u8
        };
        for len in 0..300 {
            let mut room: Vec<u8> = (0..len).map(|_| random()).collect();
            let rows = Rows { len: usize::from(random()), used: usize::from(random()), more: false };
            for i in 0..rows.len {
                _ = rows.get(&room, i);
            }
            _ = read_row(&room);
            let mut rows = Rows::default();
            let copy = room.clone();
            rows.insert(&mut room, &copy);
        }
    }

    #[test]
    fn names_fit_the_card() {
        for (name, want) in [
            ("a:b?.txt", "a_b_.txt"),
            (".bashrc", "_bashrc"),
            ("end. ", "end._"),
            ("ä ö", "ä ö"),
            ("a\u{7}", "a_"),
            ("..", "__"),
        ] {
            assert_eq!(card_name(name).as_str(), want);
        }
    }
}

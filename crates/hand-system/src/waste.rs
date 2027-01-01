//! What was deleted on the card. It stays on the card for thirty days.
//!
//! Each thing has a folder of its own, `/.handos/trash/12`, into which it is
//! moved with its name, and beside it `12.was`, a short text with its former
//! path and the time. The text is there before the move and goes after the
//! thing, so whenever the power fails, the thing is either where it was or in
//! here with its text. A text or a folder without a thing means nothing, and
//! [`Bin::step`] clears it away. The marks of a recording wait beside it as
//! `12.marks`.
//!
//! There is no list on the card that could be wrong: it is read anew from the
//! folders for each card. What another device or a person put in there is
//! shown if it looks like one of ours, and otherwise left alone.

use crate::Work;
use crate::dictaphone::MARKS_FILE;
use crate::folder::{Path, below};
use core::fmt::Write as _;
use hand_apps::services::{DateTime, Day, Moment, Thrown, Waste, day_number};
use hand_fs::{BlockDevice, DirCursor, DirEntry, Error, OpenMode, Removal, Volume};
use hand_ui::{Str, text};

pub const FOLDER: &str = "/.handos/trash";
/// The folders on the way to it.
const OWN: [&str; 2] = ["/.handos", FOLDER];
/// Things that the list has room for: the last ones. Older ones show up when
/// these are gone.
pub const MOST: usize = 64;
/// So long a thing stays.
const DAYS: Day = 30;
/// Orders that can wait at the same time.
const QUEUE: usize = 4;
/// The first line of each text.
const HEAD: &str = "HandOS trash 1";
/// The numbers of our folders are below this. An id has the number of the card
/// above it, so that Undo cannot reach into another card.
const LIMIT: u32 = 1 << 24;
/// Folders inside each other that are looked into for their size.
const DEEP: usize = 12;
/// Entries that one step counts, and all that are counted: a damaged card may
/// lead in circles.
const AT_ONCE: usize = 24;
const COUNTED: u32 = 50_000;
/// Steps of a deletion, each some 20 ms, before the page says that it goes on.
const LONG: u16 = 20;
/// Looks into a folder of the trash that begins with deleted entries. Each may take some 40 ms.
const LOOKS: u8 = 20;

#[derive(Clone, Copy)]
struct Item {
    n: u32,
    name: Str<48>,
    what: Waste,
    since: Option<Moment>,
    bytes: u64,
    /// A folder whose contents were not counted yet.
    uncounted: bool,
    /// It is about to go or to come back.
    leaving: bool,
}

const NOTHING: Item =
    Item { n: 0, name: Str::new(), what: Waste::File, since: None, bytes: 0, uncounted: false, leaving: false };

/// What the owner wants, one after the other.
#[derive(Clone, Copy)]
#[allow(clippy::large_enum_variant, reason = "four of them, in PSRAM")]
pub(crate) enum Order {
    /// A file or folder: the folder that it is in, its index there and the
    /// beginning of its name; and its row, if that folder is shown.
    Throw {
        n: u32,
        folder: Path,
        index: u32,
        name: Str<48>,
        row: usize,
        /// Not into the trash: that had no room for it.
        for_good: bool,
    },
    Back(u32),
    Drop(u32),
    Empty,
}

/// Reads the folder of the trash.
struct Sweep {
    at: DirCursor,
    /// Numbers with nothing in them, or for too long.
    doomed: [u32; 8],
    len: usize,
    more: bool,
    /// So often there was nothing yet in the folder that is looked at.
    looks: u8,
}

/// Adds up a folder.
#[derive(Clone, Copy)]
struct Count {
    n: u32,
    depth: usize,
    seen: u32,
    bytes: u64,
}

/// See the [module's](self) description. For PSRAM.
pub struct Bin {
    items: [Item; MOST],
    len: usize,
    /// There are older ones on the card.
    more: bool,
    orders: [Option<Order>; QUEUE],
    /// What a full card has no room for in the trash.
    refused: Option<Order>,
    /// The next number, and the card's.
    next: u32,
    card: u8,
    /// The folder is to be read.
    due: bool,
    sweep: Option<Sweep>,
    doomed: [u32; 8],
    doomed_len: usize,
    /// There were more of them.
    again: bool,
    emptying: bool,
    /// How far something is that goes for good, and the steps of the present order.
    removal: Removal,
    steps: u16,
    /// [`Bin::burn`] has begun; whether marks lie beside what goes.
    burning: Option<bool>,
    today: Option<Day>,
    /// Another one whenever the list is another.
    revision: u32,
    count: Option<Count>,
    ways: [Option<DirCursor>; DEEP],
    text: [u8; 640],
    path: [u8; 1024],
    /// From, to, and a folder: too much for a stack.
    paths: [Path; 3],
}

fn number(name: &str) -> Option<u32> {
    let n = name.parse().ok().filter(|n| (1..LIMIT).contains(n))?;
    // No "012" and no "+12": such a name is not ours.
    (text!("{n}") as Str<8> == *name).then_some(n)
}

/// Long enough for both names of a number.
type Short = Str<40>;

fn home(n: u32) -> Short {
    text!("{FOLDER}/{n}")
}

fn note(n: u32) -> Short {
    text!("{FOLDER}/{n}.was")
}

/// The marks of a recording wait here for it.
fn marks(n: u32) -> Short {
    text!("{FOLDER}/{n}.marks")
}

/// Whether marks can lie beside it. The owner may keep a recording anywhere.
pub(crate) fn may_have_marks(what: Waste) -> bool {
    matches!(what, Waste::Recording | Waste::Song)
}

/// Where they lie beside the recording.
pub(crate) fn beside(recording: &str) -> Path {
    let stem = recording.rsplit_once('.').map_or(recording, |p| p.0);
    text!("{stem}{MARKS_FILE}")
}

/// What a thing is called in the list.
pub(crate) fn kind(folder: &str, name: &str, is_folder: bool) -> Waste {
    let end = name.rsplit_once('.').map_or("", |p| p.1);
    let is = |all: &[&str]| all.iter().any(|a| a.eq_ignore_ascii_case(end));
    match () {
        () if is_folder => Waste::Folder,
        () if is(&["bmp", "png", "jpg", "jpeg", "gif"]) => Waste::Picture,
        () if !is(&["mp3", "flac", "ogg", "opus", "wav", "m4a", "aac"]) => Waste::File,
        () if folder.eq_ignore_ascii_case(hand_recorder::name::FOLDER) => Waste::Recording,
        () => Waste::Song,
    }
}

/// Whether a path out of a text may be used: whole, and nowhere that is ours.
pub(crate) fn is_sound(path: &str) -> bool {
    let mut parts = path.split('/');
    parts.next() == Some("")
        && parts.clone().next().is_some_and(|p| !p.eq_ignore_ascii_case(".handos"))
        && parts.all(|p| !p.is_empty() && p != "." && p != ".." && !p.chars().any(char::is_control))
}

/// The former path and the time out of a text. Either can be missing.
fn read_note(b: &[u8]) -> (Option<&str>, Option<Moment>) {
    let mut lines = core::str::from_utf8(b).unwrap_or("").lines();
    if lines.next() != Some(HEAD) {
        return (None, None);
    }
    // One that is cut off would be another one.
    let path = lines.next().filter(|p| p.len() < 512 && is_sound(p));
    (path, lines.next().and_then(read_time))
}

fn read_time(s: &str) -> Option<Moment> {
    let mut parts = s.split(['-', ' ', ':']).map(|p| p.parse::<u16>().ok());
    let mut next = || parts.next().flatten();
    let (year, month, day, hour, minute) = (next()?, next()?, next()?, next()?, next()?);
    // A device whose clock was never set does not write a time.
    let sound = (2020..2200).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day);
    (sound && hour < 24 && minute < 60)
        .then(|| Moment { day: day_number(year.into(), month as u8, day as u8), minute: hour * 60 + minute })
}

/// "Pier (2).bmp"
fn another(name: &str, k: u32) -> Path {
    match name.rsplit_once('.') {
        Some((stem, end)) if !stem.is_empty() => text!("{stem} ({k}).{end}"),
        _ => text!("{name} ({k})"),
    }
}

/// A free path for `name` in `folder`: with a number if it is taken. With
/// `marks`, the place beside it for the marks of a recording is free too.
pub(crate) async fn place_for<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    folder: &str,
    name: &str,
    to: &mut Path,
    marks: bool,
) -> Result<(), Error<D::Error>> {
    *to = below(folder, name).ok_or(Error::NameTooLong)?;
    let mut k = 1;
    loop {
        let mut taken = card.exists(to).await?;
        if marks && !taken {
            *to = beside(to);
            taken = card.exists(to).await?;
        }
        k += u32::from(taken);
        if k > 999 {
            return Err(Error::AlreadyExists);
        }
        *to = if k == 1 { below(folder, name) } else { below(folder, &another(name, k)) }.ok_or(Error::NameTooLong)?;
        if !taken {
            return Ok(());
        }
    }
}

/// Moves what belongs to a thing after it. Most things have nothing such, and
/// if it cannot be moved it stays where it is.
async fn follow<D: BlockDevice>(card: &mut Volume<'_, D>, from: &str, to: &str) -> Result<(), Error<D::Error>> {
    match card.rename(from, to).await {
        Ok(()) => card.flush().await,
        Err(Error::Io(x)) => Err(Error::Io(x)),
        Err(_) => Ok(()),
    }
}

/// Moves what is at `from` to `to`, which is in folder `n`, and writes its text.
async fn stow<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    from: &str,
    to: &str,
    n: u32,
    now: Option<Moment>,
    text: &mut [u8],
) -> Result<(), Error<D::Error>> {
    for d in OWN {
        match card.create_dir(d).await {
            Ok(()) | Err(Error::AlreadyExists) => {}
            Err(e) => return Err(e),
        }
    }
    // If it is there, somebody else made it.
    card.create_dir(&home(n)).await?;
    let mut done = write_note(card, from, n, now, text).await;
    if done.is_ok() {
        done = card.rename(from, to).await;
    }
    if done.is_err() {
        // Fails if the thing is in there after all.
        if card.remove(&home(n)).await.is_ok() {
            _ = card.remove(&note(n)).await;
        }
        _ = card.flush().await;
        return done;
    }
    card.flush().await
}

/// Writes the text of `n` for a thing that was at `path`.
async fn write_note<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    path: &str,
    n: u32,
    now: Option<Moment>,
    text: &mut [u8],
) -> Result<(), Error<D::Error>> {
    let mut time: Str<20> = "-".into();
    if let Some(m) = now {
        let DateTime { year, month, day, hour, minute, .. } = DateTime::at(m);
        time = text!("{year}-{month:02}-{day:02} {hour:02}:{minute:02}");
    }
    let mut f = card.open(&note(n), OpenMode::CreateNew).await?;
    let mut out = Filled { buf: text, len: 0 };
    _ = write!(out, "{HEAD}\n{path}\n{time}\n");
    let len = out.len;
    let mut done = 0;
    while done < len {
        match card.write(&mut f, &text[done..len]).await? {
            0 => return Err(Error::NoSpace),
            k => done += k,
        }
    }
    // This is on the card before the thing moves.
    card.close(f).await
}

/// Exchanges the file `old` for the one at `new`, and puts the old one into the
/// trash, all while nobody else has the card. If that cannot be done, both are
/// where they were. `next` is the number for the trash, 0 at first; what the
/// owner deletes gets numbers of its own, so that neither side need ask the
/// other.
pub(crate) async fn exchange<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    old: &str,
    new: &str,
    next: &mut u32,
    now: Option<Moment>,
    text: &mut [u8],
    e: &mut DirEntry,
) -> Result<(), Error<D::Error>> {
    if *next == 0 {
        *next = free_number(card, e).await?;
    }
    let n = *next;
    if n >= LIMIT {
        return Err(Error::DirectoryFull);
    }
    let name = old.rsplit_once('/').map_or("", |p| p.1);
    let to = below(&home(n), name).ok_or(Error::NameTooLong)?;
    stow(card, old, &to, n, now, text).await?;
    *next += 1;
    if let Err(e) = card.rename(new, old).await {
        if card.rename(&to, old).await.is_ok() && card.remove(&home(n)).await.is_ok() {
            _ = card.remove(&note(n)).await;
        }
        _ = card.flush().await;
        return Err(e);
    }
    card.flush().await
}

/// The first one of the upper half that no thing has. [`Bin`] counts in the
/// lower one.
async fn free_number<D: BlockDevice>(card: &mut Volume<'_, D>, e: &mut DirEntry) -> Result<u32, Error<D::Error>> {
    let mut free = LIMIT / 2;
    let mut at = match card.open_dir(FOLDER).await {
        Err(Error::NotFound) => return Ok(free),
        at => at?,
    };
    while card.read_dir(&mut at, e).await? {
        if let Some(n) = e.name().split('.').next().and_then(number) {
            free = free.max(n + 1);
        }
    }
    Ok(free)
}

/// A step of deleting `path` for good, with all that is in it. These are fields of [`Bin`].
async fn clear<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    e: &mut DirEntry,
    path: &str,
    (removal, buf, steps): (&mut Removal, &mut [u8], &mut u16),
) -> Result<(), Error<D::Error>> {
    *steps = steps.saturating_add(1);
    card.remove_tree_step(removal, path, buf, e).await.map(|_| ())
}

impl Bin {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            items: [NOTHING; MOST],
            len: 0,
            more: false,
            orders: [None; QUEUE],
            refused: None,
            next: 1,
            card: 0,
            due: false,
            sweep: None,
            doomed: [0; 8],
            doomed_len: 0,
            again: false,
            emptying: false,
            removal: Removal::START,
            steps: 0,
            burning: None,
            today: None,
            revision: 0,
            count: None,
            ways: [None; DEEP],
            text: [0; 640],
            path: [0; 1024],
            paths: [Path::new(); 3],
        }
    }

    /// Somebody else has put something in.
    pub(crate) fn look_again(&mut self) {
        self.due = true;
    }

    /// Another card, or none.
    pub(crate) fn set_card(&mut self, there: bool) {
        (self.len, self.more, self.orders, self.sweep, self.count) = (0, false, [None; QUEUE], None, None);
        (self.doomed_len, self.emptying, self.today, self.next) = (0, false, None, 1);
        (self.card, self.due, self.refused) = (self.card.wrapping_add(1), there, None);
        (self.removal, self.steps, self.burning) = (Removal::START, 0, None);
        self.revision += 1;
    }

    // -- for the screens ------------------------------------------------------

    fn seen(&self) -> impl Iterator<Item = &Item> {
        let shown = if self.emptying { 0 } else { self.len };
        self.items[..shown].iter().filter(|i| !i.leaving)
    }

    /// How many things are in it, as far as the list goes.
    #[must_use]
    pub fn things(&self) -> usize {
        self.seen().count()
    }

    pub(crate) fn revision(&self) -> u32 {
        self.revision
    }

    /// The last one first.
    #[must_use]
    pub fn get(&self, i: usize) -> Option<Thrown> {
        let t = self.seen().nth(i)?;
        let left = |at: Moment| (DAYS - self.today.unwrap_or(at.day).saturating_sub(at.day)).clamp(0, DAYS) as u8;
        let since = t.since.map(|at| (at, left(at)));
        Some(Thrown { what: t.what, id: self.id(t.n), title: t.name, private: false, since })
    }

    /// Something goes for good, and that takes a while.
    #[must_use]
    pub fn is_clearing(&self) -> bool {
        self.steps > LONG
    }

    /// Bytes that it takes on the card, as far as they were counted.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.items[..self.len].iter().map(|i| i.bytes).sum()
    }

    fn id(&self, n: u32) -> u32 {
        u32::from(self.card) << 24 | n
    }

    /// The number, if that is a thing of this card.
    fn own(&self, id: u32) -> Option<u32> {
        Some(id % LIMIT).filter(|n| self.id(*n) == id)
    }

    fn put(&mut self, o: Order) -> bool {
        // The last place is for Undo.
        let most = if matches!(o, Order::Back(_)) { QUEUE } else { QUEUE - 1 };
        let free = self.orders[..most].iter_mut().find(|o| o.is_none());
        let done = free.is_some();
        if let Some(slot) = free {
            *slot = Some(o);
        }
        done
    }

    /// Its id, by which it can come back. `None` if too much waits already.
    pub(crate) fn throw(&mut self, folder: &str, index: u32, name: &str, row: usize) -> Option<u32> {
        let n = self.next;
        let order = Order::Throw { n, folder: folder.into(), index, name: name.into(), row, for_good: false };
        if n >= LIMIT || !self.put(order) {
            return None;
        }
        self.next += 1;
        Some(self.id(n))
    }

    fn part(&mut self, id: u32, o: fn(u32) -> Order) -> bool {
        let Some(n) = self.own(id) else { return false };
        let on_its_way = |o: &Option<Order>| matches!(o, Some(Order::Throw { n: k, .. }) if *k == n);
        let here = self.items[..self.len].iter().any(|i| i.n == n && !i.leaving);
        if !(here || self.orders.iter().any(on_its_way)) || !self.put(o(n)) {
            return false;
        }
        if let Some(i) = self.items[..self.len].iter_mut().find(|i| i.n == n) {
            i.leaving = true;
        }
        self.revision += 1;
        true
    }

    /// After the order that is next has failed on a full card: the name of what
    /// can only be deleted for good, if it was about that.
    pub(crate) fn refuse(&mut self) -> Option<Str<48>> {
        let Some(Order::Throw { for_good: false, name, .. }) = &self.orders[0] else { return None };
        let name = *name;
        self.refused = self.orders[0];
        Some(name)
    }

    /// Deletes for good what was refused.
    pub(crate) fn drop_refused(&mut self) -> bool {
        let Some(mut o) = self.refused else { return false };
        if let Order::Throw { for_good, .. } = &mut o {
            *for_good = true;
        }
        let done = self.put(o);
        if done {
            self.refused = None;
        }
        done
    }

    /// False if there is no such thing any more.
    pub fn bring_back(&mut self, id: u32) -> bool {
        self.part(id, Order::Back)
    }

    /// The same for deleting it now.
    pub fn drop_for_good(&mut self, id: u32) -> bool {
        self.part(id, Order::Drop)
    }

    /// Deletes all of it. False if nothing is there.
    pub fn empty(&mut self) -> bool {
        self.emptying = self.len > 0 && self.put(Order::Empty);
        self.revision += 1;
        self.emptying
    }

    // -- on the card ------------------------------------------------------------

    /// The order that is next. [`Bin::done`] ends it.
    pub(crate) fn order(&self) -> Option<&Order> {
        self.orders[0].as_ref()
    }

    pub(crate) fn done(&mut self) {
        self.steps = 0;
        self.orders[0] = None;
        self.orders.rotate_left(1);
    }

    /// After an order that could not be carried out.
    pub(crate) fn undone(&mut self) {
        self.items.iter_mut().for_each(|i| i.leaving = false);
        self.emptying = false;
        self.revision += 1;
    }

    /// Puts it where its time says, the last one first and those without a time
    /// at the end. With all places taken, the last of them goes.
    fn insert(&mut self, new: Item) {
        let key = |i: &Item| (i.since.map(|m| (m.day, m.minute)), i.n);
        let at = self.items[..self.len].iter().take_while(|i| key(i) > key(&new)).count();
        self.more |= self.len == MOST;
        self.len = (self.len + 1).min(MOST);
        if at < self.len {
            self.items.copy_within(at..self.len - 1, at + 1);
            self.items[at] = new;
        }
        self.revision += 1;
    }

    fn take_out(&mut self, n: u32) {
        if let Some(i) = self.items[..self.len].iter().position(|i| i.n == n) {
            self.items.copy_within(i + 1..self.len, i);
            self.len -= 1;
            self.revision += 1;
            // Now there is room for an older one.
            self.due |= self.more;
        }
    }

    /// Looks after the trash: reads what is in it, and clears away what is there
    /// for too long. [`Work::Idle`] if there is nothing to do. A card that
    /// cannot be written stays as it is.
    pub(crate) async fn step<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        e: &mut DirEntry,
        now: Option<Moment>,
    ) -> Result<Work, Error<D::Error>> {
        let today = now.map(|m| m.day);
        if today.is_some() && today != self.today {
            (self.today, self.revision) = (today, self.revision + 1);
            let old = self.items[..self.len].iter().any(|i| self.is_old(i.since));
            self.due |= old || self.more;
        }
        if let Some(n) = self.doomed_len.checked_sub(1).map(|k| self.doomed[k]) {
            let was = self.is_clearing();
            let done = self.wipe(card, e, n).await;
            if matches!(done, Err(Error::Again)) {
                return Ok(if self.is_clearing() == was { Work::More } else { Work::Changed });
            }
            (self.doomed_len, self.steps) = (self.doomed_len - 1, 0);
            // One that cannot be deleted stays where it is, and is not tried
            // again before the next start.
            self.due |= done.is_ok() && self.again;
            return Ok(if was { Work::Changed } else { Work::More });
        }
        if core::mem::take(&mut self.due) {
            (self.len, self.more, self.count, self.again) = (0, false, None, false);
            self.revision += 1;
            self.sweep = match card.open_dir(FOLDER).await {
                Ok(at) => Some(Sweep { at, doomed: [0; 8], len: 0, more: false, looks: 0 }),
                Err(Error::Io(x)) => return Err(Error::Io(x)),
                // None yet, or something else has that name.
                Err(_) => None,
            };
            return Ok(Work::More);
        }
        let Some(mut s) = self.sweep.take() else { return Ok(Work::Idle) };
        let before = s.at;
        match card.read_dir_step(&mut s.at, e).await {
            Ok(true) => {}
            Err(Error::Again) => {
                self.sweep = Some(s);
                return Ok(Work::More);
            }
            Ok(false) => {
                if !card.is_read_only() {
                    (self.doomed, self.doomed_len, self.again) = (s.doomed, s.len, s.more);
                }
                return Ok(Work::Changed);
            }
            Err(Error::Io(x)) => return Err(Error::Io(x)),
            // Damaged: what was found up to here is shown, nothing is touched.
            Err(_) => return Ok(Work::Changed),
        }
        let mut doomed = None;
        if let Some(n) = number(e.name()) {
            self.raise(n);
            if e.is_dir() {
                match self.look(card, e, n).await {
                    Ok(Some(i)) if self.is_old(i.since) => doomed = Some(n),
                    Ok(Some(i)) => self.insert(i),
                    Ok(None) => doomed = Some(n),
                    Err(Error::Io(x)) => return Err(Error::Io(x)),
                    // What we put there is at the beginning.
                    Err(Error::Again) if s.looks < LOOKS => {
                        (s.at, s.looks) = (before, s.looks + 1);
                        self.sweep = Some(s);
                        return Ok(Work::More);
                    }
                    // A damaged one is not ours to clear away.
                    Err(_) => {}
                }
            }
        } else if let Some(n) = [".was", ".marks"].iter().find_map(|end| e.name().strip_suffix(end)).and_then(number) {
            self.raise(n);
            match card.exists(&home(n)).await {
                Ok(false) => doomed = Some(n),
                Err(Error::Io(x)) => return Err(Error::Io(x)),
                Ok(true) | Err(_) => {}
            }
        }
        s.looks = 0;
        if let Some(n) = doomed {
            match s.doomed.get_mut(s.len) {
                Some(slot) => (*slot, s.len) = (n, s.len + 1),
                None => s.more = true,
            }
        }
        self.sweep = Some(s);
        Ok(Work::More)
    }

    /// The next number is a free one. A very high one is not ours: a single
    /// folder of a stranger would use them all up.
    fn raise(&mut self, n: u32) {
        if n < LIMIT / 2 {
            self.next = self.next.max(n + 1);
        }
    }

    fn is_old(&self, since: Option<Moment>) -> bool {
        // Without a clock nothing is too old.
        since.zip(self.today).is_some_and(|(at, today)| today.saturating_sub(at.day) > DAYS)
    }

    /// What is in folder `n`; `None` if nothing is.
    async fn look<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        e: &mut DirEntry,
        n: u32,
    ) -> Result<Option<Item>, Error<D::Error>> {
        let mut at = card.open_dir(&home(n)).await?;
        if !card.read_dir_step(&mut at, e).await? {
            return Ok(None);
        }
        let len = self.read(card, n).await?;
        let (path, since) = read_note(&self.text[..len]);
        let folder = path.and_then(|p| p.rsplit_once('/')).map_or("", |p| p.0);
        let what = kind(folder, e.name(), e.is_dir());
        let bytes = if e.is_dir() { 0 } else { e.size() };
        Ok(Some(Item { n, name: e.name().into(), what, since, bytes, uncounted: e.is_dir(), leaving: false }))
    }

    /// Reads the text of `n`; nothing if there is none.
    async fn read<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, n: u32) -> Result<usize, Error<D::Error>> {
        let mut f = match card.open(&note(n), OpenMode::Read).await {
            Ok(f) => f,
            Err(Error::Io(x)) => return Err(Error::Io(x)),
            Err(_) => return Ok(0),
        };
        match card.read_exact_or_eof(&mut f, &mut self.text).await {
            Err(Error::Io(x)) => Err(Error::Io(x)),
            r => Ok(r.unwrap_or(0)),
        }
    }

    /// Moves `e`, which is in `folder` of the order that is next, into folder
    /// `n`.
    pub(crate) async fn take_in<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        e: &DirEntry,
        n: u32,
        now: Option<Moment>,
    ) -> Result<(), Error<D::Error>> {
        let Some(Order::Throw { folder, .. }) = &self.orders[0] else { return Ok(()) };
        self.paths[0] = below(folder, e.name()).ok_or(Error::NameTooLong)?;
        self.paths[1] = below(&home(n), e.name()).ok_or(Error::NameTooLong)?;
        stow(card, &self.paths[0], &self.paths[1], n, now, &mut self.text).await?;
        let folder = self.paths[0].rsplit_once('/').map_or("", |p| p.0);
        let is_folder = e.is_dir();
        let what = kind(folder, e.name(), is_folder);
        if may_have_marks(what) {
            // Only now: whenever the power fails, they lie with it or where
            // they were.
            self.paths[2] = beside(&self.paths[0]);
            follow(card, &self.paths[2], &marks(n)).await?;
        }
        self.insert(Item {
            n,
            name: e.name().into(),
            what,
            since: now,
            bytes: if is_folder { 0 } else { e.size() },
            uncounted: is_folder,
            leaving: false,
        });
        Ok(())
    }

    /// Whether [`Bin::burn`] has begun: what it deletes may not be found any more.
    pub(crate) fn is_burning(&self) -> bool {
        self.burning.is_some()
    }

    /// Deletes `e`, which is in `folder` of the order that is next, without the
    /// trash. [`Error::Again`] if there is more to do; `e` does not matter then.
    pub(crate) async fn burn<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        e: &mut DirEntry,
    ) -> Result<(), Error<D::Error>> {
        let Some(Order::Throw { folder, .. }) = &self.orders[0] else { return Ok(()) };
        let marked = match self.burning {
            Some(marked) => marked,
            None => {
                self.paths[0] = below(folder, e.name()).ok_or(Error::NameTooLong)?;
                may_have_marks(kind(folder, e.name(), e.is_dir()))
            }
        };
        self.burning = Some(marked);
        let done = clear(card, e, &self.paths[0], (&mut self.removal, &mut self.path, &mut self.steps)).await;
        if matches!(done, Err(Error::Again)) {
            return done;
        }
        self.burning = None;
        done?;
        if marked {
            match card.remove(&beside(&self.paths[0])).await {
                Ok(()) | Err(Error::NotFound) => {}
                Err(e) => return Err(e),
            }
        }
        card.flush().await
    }

    /// Moves what is in folder `n` back. Its path now.
    pub(crate) async fn give_back<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        e: &mut DirEntry,
        n: u32,
    ) -> Result<Option<&Path>, Error<D::Error>> {
        let mut at = match card.open_dir(&home(n)).await {
            Err(Error::NotFound) => {
                self.take_out(n);
                return Ok(None);
            }
            at => at?,
        };
        if !card.read_dir(&mut at, e).await? {
            self.take_out(n);
            return Ok(None);
        }
        let len = self.read(card, n).await?;
        let [from, to, folder] = &mut self.paths;
        *from = below(&home(n), e.name()).ok_or(Error::NameTooLong)?;
        *folder = read_note(&self.text[..len]).0.and_then(|p| p.rsplit_once('/')).map_or("", |p| p.0).into();
        // The folder may be gone as well.
        let mut end = 0;
        while end < folder.len() {
            end = folder[end + 1..].find('/').map_or(folder.len(), |k| end + 1 + k);
            match card.create_dir(&folder[..end]).await {
                Ok(()) | Err(Error::AlreadyExists) => {}
                // A file has that name now. The root is always there.
                Err(Error::NotADirectory | Error::InvalidName | Error::NameTooLong) => folder.clear(),
                Err(e) => return Err(e),
            }
        }
        if !folder.is_empty() && card.open_dir(folder).await.is_err() {
            folder.clear();
        }
        let marked = card.exists(&marks(n)).await?;
        place_for(card, folder, e.name(), to, marked).await?;
        if marked {
            *folder = beside(to);
            follow(card, &marks(n), folder).await?;
        }
        card.rename(from, to).await?;
        match card.remove(&home(n)).await {
            Ok(()) => _ = card.remove(&note(n)).await,
            // Somebody put more into it: that shows up now.
            Err(_) => self.due = true,
        }
        card.flush().await?;
        self.take_out(n);
        Ok(Some(&self.paths[1]))
    }

    /// Deletes `n` for good. [`Error::Again`] if there is more to do.
    pub(crate) async fn wipe<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        e: &mut DirEntry,
        n: u32,
    ) -> Result<(), Error<D::Error>> {
        match clear(card, e, &home(n), (&mut self.removal, &mut self.path, &mut self.steps)).await {
            Ok(()) | Err(Error::NotFound) => {}
            Err(e) => return Err(e),
        }
        for file in [marks(n), note(n)] {
            match card.remove(&file).await {
                Ok(()) | Err(Error::NotFound) => {}
                Err(e) => return Err(e),
            }
        }
        card.flush().await?;
        self.take_out(n);
        Ok(())
    }

    /// One thing less, or a step of that. False when all are gone.
    pub(crate) async fn empty_on<D: BlockDevice>(
        &mut self,
        card: &mut Volume<'_, D>,
        e: &mut DirEntry,
    ) -> Result<bool, Error<D::Error>> {
        // Not only those in the list, but also what is no thing of ours.
        if let Some(n) = self.items[..self.len].last().map(|i| i.n) {
            self.more = false;
            match self.wipe(card, e, n).await {
                Err(e @ (Error::Io(_) | Error::ReadOnly)) => return Err(e),
                Err(Error::Again) => {}
                // A damaged one stays, but not the others.
                Err(_) => self.take_out(n),
                Ok(()) => {}
            }
            return Ok(true);
        }
        match clear(card, e, FOLDER, (&mut self.removal, &mut self.path, &mut self.steps)).await {
            Err(Error::Again) => return Ok(true),
            Err(Error::Io(x)) => return Err(Error::Io(x)),
            _ => {}
        }
        card.flush().await?;
        // What is left after all shows up again.
        (self.emptying, self.more, self.due, self.sweep) = (false, false, true, None);
        self.revision += 1;
        Ok(false)
    }

    /// Adds up the folders, while nothing else is to be done. True if there is
    /// more.
    pub(crate) async fn count_step<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>, e: &mut DirEntry) -> bool {
        let mut c = match self.count.take() {
            Some(c) => c,
            None => {
                let Some(n) = self.items[..self.len].iter().find(|i| i.uncounted).map(|i| i.n) else { return false };
                self.ways[0] = card.open_dir(&home(n)).await.ok();
                Count { n, depth: 1, seen: 0, bytes: 0 }
            }
        };
        for _ in 0..AT_ONCE {
            let Some(way) = c.depth.checked_sub(1).and_then(|d| self.ways[d].as_mut()) else {
                c.depth = 0;
                break;
            };
            let read = if c.seen < COUNTED { card.read_dir_step(way, e).await } else { Ok(false) };
            if matches!(read, Err(Error::Again)) {
                break;
            }
            if !read.unwrap_or(false) {
                c.depth -= 1;
                continue;
            }
            c.seen += 1;
            if !e.is_dir() {
                c.bytes = c.bytes.saturating_add(e.size());
            } else if let Some(slot) = self.ways.get_mut(c.depth) {
                *slot = card.dir_cursor(e).ok();
                c.depth += usize::from(slot.is_some());
            }
        }
        if c.depth > 0 {
            self.count = Some(c);
        } else if let Some(i) = self.items[..self.len].iter_mut().find(|i| i.n == c.n) {
            (i.bytes, i.uncounted) = (c.bytes, false);
        }
        true
    }
}

impl Default for Bin {
    fn default() -> Self {
        Self::new()
    }
}

/// Text into bytes; what does not fit is left out.
struct Filled<'b> {
    buf: &'b mut [u8],
    len: usize,
}

impl core::fmt::Write for Filled<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let to = self.buf.get_mut(self.len..self.len + s.len()).ok_or(core::fmt::Error)?;
        to.copy_from_slice(s.as_bytes());
        self.len += s.len();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strange_text_leads_nowhere() {
        let at = |s: &str| read_note(s.as_bytes()).0.map(str::to_owned);
        assert_eq!(at("HandOS trash 1\n/Music/a.mp3\n2026-12-24 10:41\n").as_deref(), Some("/Music/a.mp3"));
        for bad in ["", "Music/a", "/../a", "/a/../../b", "/a//b", "/./a", "/.HandOS/index", "/a\u{7}", "/"] {
            assert_eq!(at(&text!("{HEAD}\n{bad}\n-\n") as &Str<80>), None, "{bad:?}");
        }
        assert_eq!(read_note(b"HandOS trash 1\n/\xFF\n"), (None, None));
        assert_eq!(read_note(b"HandOS trash 2\n/a\n2026-12-24 10:41\n"), (None, None));
        let day = day_number(2026, 12, 24);
        assert_eq!(read_time("2026-12-24 10:41"), Some(Moment { day, minute: 641 }));
        for bad in ["-", "1970-01-01 00:00", "2026-13-01 00:00", "2026-12-24 24:00", "2026-12-24", "9999-01-01 1:1"] {
            assert_eq!(read_time(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_plain_numbers_are_ours() {
        assert_eq!([number("1"), number("16777215")], [Some(1), Some(16_777_215)]);
        for bad in ["0", "01", "+1", "16777216", "4294967296", "a", "", "1 "] {
            assert_eq!(number(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_second_name_keeps_the_ending() {
        assert_eq!(another("Pier.bmp", 2), "Pier (2).bmp");
        assert_eq!(another("Read me", 3), "Read me (3)");
        assert_eq!(another(".profile", 2), ".profile (2)");
    }
}

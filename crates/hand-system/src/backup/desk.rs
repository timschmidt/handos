//! What the page of the backups shows and wishes for, when the one of the
//! night is due, and the work itself for whoever has the card.

use super::restore::{self, Way};
use super::{About, Book, Failed, Found, Head, Name, Part, Room, check, look, make};
use crate::put::Cards;
use core::cell::Cell;
use core::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex as Cs;
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::services::{BackupFit, BackupKind, BackupRow, BackupState, Moment};
use hand_apps::strings::Strings;
use hand_vault::lock::SHEET;
use hand_vault::stamp::Stamp;

/// The one of the night is due from this minute of the day on.
const HOUR: u16 = 3 * 60;
/// So many minutes the device has to lie still before.
const STILL: u32 = 5;
/// Percent, without a charger. It takes half a minute, but a card takes its
/// power in gulps.
const BATTERY: u8 = 30;
/// After one that failed, in milliseconds.
const AGAIN: u64 = 60 * 60_000;

/// Work for whoever has the card and the flash. They call [`serve`].
#[allow(clippy::large_enum_variant, reason = "there is one of them at a time")]
pub enum Errand {
    Look(Option<Stamp>),
    Make(About, Stamp),
    /// `theirs`: the stamp is that of the lock that has made it, by a recovery
    /// code, and not ours.
    Check {
        name: Name,
        stamp: Option<Stamp>,
        theirs: bool,
    },
    /// `now` is for a backup of what is there, if that can be read.
    Restore {
        now: Option<(About, Stamp)>,
        name: Name,
        head: Head,
        way: Way,
        model: i32,
    },
    /// What a restore has left.
    Sweep,
}

/// How it went.
#[allow(clippy::large_enum_variant, reason = "there is one of them at a time")]
pub enum Outcome {
    /// They are in the [`Book`].
    Listed(Result<(), Failed>),
    Made(Result<Name, Failed>),
    Checked(Result<Head, Failed>),
    /// On success the device has to restart now.
    Prepared(Result<(), Failed>),
    Swept,
}

impl Outcome {
    /// For whoever writes down what happens.
    #[must_use]
    pub fn failed(&self) -> Option<Failed> {
        match self {
            Self::Listed(r) => r.as_ref().err().copied(),
            Self::Made(r) => r.as_ref().err().copied(),
            Self::Checked(r) => r.as_ref().err().copied(),
            Self::Prepared(r) => r.err(),
            Self::Swept => None,
        }
    }
}

/// How far it is in thousandths, for [`Backups::goes_on`].
pub type Step = u16;
/// The bar moves by so much: each picture of it takes the panel a while.
const STEP: Step = 50;

/// Does an errand. `parts` are the stores in flash, `slot` is that of the other
/// firmware: `None` if it is needed for something else. `stop` ends the making
/// of a backup, and nothing else.
pub async fn serve<F: NorFlash, S: NorFlash>(
    errand: Errand,
    cards: &mut impl Cards,
    parts: &mut [Part<F>],
    slot: Option<&mut S>,
    room: &mut Room<'_>,
    mut tell: impl FnMut(Step),
    stop: impl Fn() -> bool,
) -> Outcome {
    match errand {
        Errand::Look(stamp) => Outcome::Listed(look(cards, stamp.as_ref(), room).await),
        Errand::Make(about, stamp) => Outcome::Made(make(cards, parts, &about, &stamp, room, tell, stop).await),
        Errand::Check { name, stamp, theirs } => {
            Outcome::Checked(match check(cards, &name, stamp.as_ref(), room, tell).await {
                Ok(h) if theirs && stamp.is_none_or(|s| s.id != h.lock) => Err(Failed::Damaged),
                done => done,
            })
        }
        Errand::Restore { now, name, head, way, model } => Outcome::Prepared(
            async {
                let slot = slot.ok_or(Failed::Trial)?;
                let mut known = [(0, 0); super::PARTS];
                for (k, p) in known.iter_mut().zip(parts.iter()) {
                    *k = (p.id, p.flash.capacity() as u32);
                }
                let two = |n: u16| (u32::from(n) * 2 / 3) as u16;
                let laid = restore::lay(cards, (&name, &head), (&way, model), &known, slot, room, |n| tell(two(n)));
                let laid = laid.await?;
                // As late as can be, so that it has all that was written.
                if let Some((about, stamp)) = now {
                    make(cards, parts, &about, &stamp, room, |n| tell(666 + n / 3), || false).await?;
                }
                laid.order(slot, room).await
            }
            .await,
        ),
        Errand::Sweep => {
            if let Some(slot) = slot {
                // If not now, then after the next start.
                _ = restore::sweep(slot, room).await;
            }
            Outcome::Swept
        }
    }
}

/// Between [`Backups`] and a task elsewhere that calls [`serve`]. For PSRAM:
/// what goes over it is too large for the messages between threads.
pub struct Line {
    /// For both sides.
    pub list: Book,
    errand: Mutex<Cs, Cell<Option<Errand>>>,
    outcome: Mutex<Cs, Cell<Option<Outcome>>>,
    far: AtomicU16,
    stops: AtomicBool,
}

impl Default for Line {
    fn default() -> Self {
        Self {
            list: Book::default(),
            errand: Mutex::new(Cell::new(None)),
            outcome: Mutex::new(Cell::new(None)),
            far: AtomicU16::new(0),
            stops: AtomicBool::new(false),
        }
    }
}

impl Line {
    /// The next errand, for the task, which then takes it.
    pub fn give(&self, e: Errand) {
        self.far.store(0, Ordering::Relaxed);
        self.errand.lock(|c| c.set(Some(e)));
    }

    pub fn take(&self) -> Option<Errand> {
        self.errand.lock(Cell::take)
    }

    /// Done, for the services.
    pub fn answer(&self, o: Outcome) {
        self.outcome.lock(|c| c.set(Some(o)));
    }

    pub fn answered(&self) -> Option<Outcome> {
        self.outcome.lock(Cell::take)
    }

    /// From the task. True if that is worth a look.
    pub fn tell(&self, n: Step) -> bool {
        self.far.swap(n, Ordering::Relaxed) / STEP != n / STEP
    }

    pub fn far(&self) -> Step {
        self.far.load(Ordering::Relaxed)
    }

    pub fn stop(&self, now: bool) {
        self.stops.store(now, Ordering::Relaxed);
    }

    pub fn is_stopped(&self) -> bool {
        self.stops.load(Ordering::Relaxed)
    }
}

/// What decides whether now is a good time for the backup of the night.
#[derive(Clone, Copy, Debug, Default)]
pub struct Night {
    /// The owner's, if the clock was set.
    pub now: Option<Moment>,
    /// The device was not touched for so many minutes.
    pub still: u32,
    pub on_usb: bool,
    /// Unknown counts as none.
    pub percent: u8,
    /// Something else needs the card or the processor: music, a recording, a
    /// track, a copy, a computer, an update, a map that is cut out.
    pub is_busy: bool,
}

/// One that is or was being read.
struct Chosen {
    i: usize,
    name: Name,
    row: BackupRow,
    /// It was read, and is whole.
    head: Option<Head>,
}

/// See the [module's](self) description.
pub struct Backups {
    /// To whoever does the errands, if that is another task.
    pub line: Option<&'static Line>,
    /// Where they put what they have found. `None`: nobody does them.
    list: Option<&'static Book>,
    /// Stores in memory stand in for damaged ones: nothing is there to be
    /// saved, and nobody knows the real lock.
    spare: bool,
    has_card: bool,
    state: BackupState,
    /// The one that is being made is that of the night: it gives way.
    by_night: bool,
    /// When that was, in milliseconds.
    since: u64,
    /// The list is that of this card.
    looked: bool,
    /// The one that is or was being checked.
    chosen: Option<Chosen>,
    /// What a recovery code has made for it.
    sheet: Option<[u8; SHEET]>,
    errand: Option<Errand>,
    /// A night that failed is tried again then, in milliseconds.
    next: u64,
    /// The errand is with whoever does it.
    out: bool,
    /// [`Errand::Sweep`] is not done yet.
    sweeps: bool,
}

impl Backups {
    /// Both: see the fields.
    #[must_use]
    pub fn new(list: Option<&'static Book>, spare: bool) -> Self {
        Self {
            line: None,
            list,
            spare,
            has_card: false,
            state: BackupState::Rest,
            by_night: false,
            since: 0,
            looked: false,
            chosen: None,
            sheet: None,
            errand: None,
            next: 0,
            out: false,
            sweeps: false,
        }
    }

    #[must_use]
    pub fn works(&self) -> bool {
        self.list.is_some()
    }

    #[must_use]
    pub fn is_spare(&self) -> bool {
        self.spare
    }

    #[must_use]
    pub fn state(&self) -> BackupState {
        self.state
    }

    /// Something would be lost if the card went now, or the power.
    #[must_use]
    pub fn is_at_work(&self) -> bool {
        matches!(self.state, BackupState::Making(_) | BackupState::Preparing(_) | BackupState::Restarting)
    }

    /// The slot of the other firmware is in use: no update may go there.
    #[must_use]
    pub fn holds_slot(&self) -> bool {
        self.sweeps || matches!(self.state, BackupState::Preparing(_) | BackupState::Restarting)
    }

    /// That of the night is being made, and it can wait.
    #[must_use]
    pub fn can_wait(&self) -> bool {
        self.by_night && matches!(self.state, BackupState::Making(_))
    }

    pub(crate) fn since(&self) -> u64 {
        self.since
    }

    #[must_use]
    pub fn wants(&self) -> bool {
        self.errand.is_some() && !self.out
    }

    pub fn take_errand(&mut self) -> Option<Errand> {
        if self.out {
            return None;
        }
        let e = self.errand.take();
        self.out = e.is_some();
        e
    }

    #[must_use]
    pub fn row(&self, i: usize) -> Option<BackupRow> {
        // The list changes with a backup that is made before.
        if let Some(c) = self.chosen.as_ref().filter(|c| c.i == i) {
            return Some(c.row);
        }
        self.found(i).map(|f| f.row)
    }

    fn found(&self, i: usize) -> Option<Found> {
        self.list.filter(|_| self.looked)?.with(|l| l.get(i).copied())
    }

    pub(crate) fn set_card(&mut self, there: bool) {
        (self.has_card, self.looked, self.chosen, self.sheet) = (there, false, None, None);
        // What is being done ends by itself, without its card. The slot is not
        // on the card.
        if !self.out {
            self.errand.take_if(|e| !matches!(e, Errand::Sweep));
            self.state = BackupState::Rest;
        }
    }

    fn begin(&mut self, state: BackupState, errand: Errand) {
        (self.state, self.errand) = (state, Some(errand));
    }

    fn is_free(&self) -> bool {
        self.works()
            && self.has_card
            && !self.out
            && self.errand.is_none()
            && matches!(self.state, BackupState::Rest | BackupState::Checked | BackupState::Failed(_))
    }

    /// A lock that was opened since: then the list can tell more.
    pub(crate) fn look(&mut self, stamp: Option<Stamp>, again: bool) {
        if self.is_free() && (again || !self.looked) {
            self.begin(BackupState::Looking, Errand::Look(stamp));
        }
    }

    pub(crate) fn make(&mut self, about: About, stamp: Option<Stamp>, ms: u64, words: &Strings) {
        if !self.is_free() {
            return;
        }
        let Some(stamp) = stamp.filter(|_| !self.spare) else { return self.fail(Failed::Locked, words) };
        (self.by_night, self.since) = (about.kind == BackupKind::Night, ms);
        self.begin(BackupState::Making(0), Errand::Make(about, stamp));
    }

    /// Whether the one of the night is to be made now. Looks through the card
    /// first, if nobody has.
    pub(crate) fn is_due(&mut self, n: &Night, ms: u64, stamp: impl FnOnce() -> Option<Stamp>) -> bool {
        let quiet = n.still >= STILL && !n.is_busy && (n.on_usb || n.percent >= BATTERY);
        let (Some(now), true) = (n.now.filter(Moment::is_known), quiet && !self.spare && ms >= self.next) else {
            return false;
        };
        if !self.is_free() {
            return false;
        }
        if !self.looked {
            self.look(stamp(), false);
            return false;
        }
        // Since three in the morning, of today or yesterday.
        let since = if now.minute >= HOUR { now.day } else { now.day - 1 };
        let since = Moment { day: since, minute: HOUR };
        // One from the future does not count: the clock was wrong.
        let has = |r: &BackupRow| r.own == Some(true) && r.fit == BackupFit::Good && r.at >= since && r.at <= now;
        !self.list.is_some_and(|l| l.with(|l| l.iter().any(|f| has(&f.row) && f.row.kind != BackupKind::Before)))
    }

    pub(crate) fn check(&mut self, i: usize, stamp: Option<Stamp>) {
        self.sheet = None;
        let Some(f) = self.found(i).filter(|_| self.is_free()) else { return };
        self.chosen = Some(Chosen { i, name: f.name, row: f.row, head: None });
        self.begin(BackupState::Checking(0), Errand::Check { name: f.name, stamp, theirs: false });
    }

    /// What the recovery code of this one opens.
    pub(crate) fn recovery_of(&self, i: usize) -> Option<[u8; 80]> {
        self.found(i)?.recovery
    }

    /// A recovery code has opened it, and this sheet will.
    pub(crate) fn opened(&mut self, i: usize, sheet: [u8; SHEET], stamp: Stamp) {
        let Some(Found { name, row, .. }) = self.found(i).filter(|_| self.is_free()) else { return };
        (self.chosen, self.sheet) = (Some(Chosen { i, name, row, head: None }), Some(sheet));
        self.begin(BackupState::Checking(0), Errand::Check { name, stamp: Some(stamp), theirs: true });
    }

    /// The owner has agreed. `now` is for the backup of what is there.
    pub(crate) fn restore(&mut self, now: About, stamp: Option<Stamp>, model: i32, words: &Strings) {
        if self.state != BackupState::Checked {
            return;
        }
        let Some(Chosen { name, head: Some(head), .. }) = self.chosen else { return };
        let way = match self.sheet.take() {
            Some(sheet) => Way::Sheet(sheet),
            None if self.spare || stamp.as_ref().is_some_and(|s| s.id == head.lock) => Way::Whole,
            None => Way::Open,
        };
        let now = match stamp {
            Some(s) if !self.spare => Some((now, s)),
            None if !self.spare => return self.fail(Failed::Locked, words),
            _ => None,
        };
        self.begin(BackupState::Preparing(0), Errand::Restore { now, name, head, way, model });
    }

    pub(crate) fn end(&mut self) {
        if matches!(self.state, BackupState::Checked | BackupState::Failed(_)) {
            (self.state, self.chosen, self.sheet) = (BackupState::Rest, None, None);
        }
    }

    /// After a start that has finished a restore.
    pub fn sweeps(&mut self) {
        (self.errand, self.sweeps) = (Some(Errand::Sweep), true);
    }

    /// True if there is something new to see.
    pub fn goes_on(&mut self, n: Step) -> bool {
        let (BackupState::Making(shown) | BackupState::Checking(shown) | BackupState::Preparing(shown)) =
            &mut self.state
        else {
            return false;
        };
        let new = n / STEP != *shown / STEP;
        *shown = n;
        new
    }

    fn fail(&mut self, why: Failed, words: &Strings) {
        self.state = match why {
            Failed::Stopped => BackupState::Rest,
            _ => BackupState::Failed(words.backup_failed[why as usize]),
        };
    }

    /// The errand is done. True if the device has to restart now.
    pub(crate) fn went(&mut self, done: Outcome, ms: u64, words: &Strings) -> bool {
        self.out = false;
        let by_night = core::mem::take(&mut self.by_night);
        let failed = match done {
            Outcome::Listed(Ok(())) => {
                self.looked = self.has_card;
                self.state = BackupState::Rest;
                None
            }
            Outcome::Made(Ok(_)) => {
                // With the new one, and without those that had to go.
                (self.looked, self.state) = (false, BackupState::Rest);
                None
            }
            Outcome::Checked(Ok(head)) => {
                if let Some(c) = &mut self.chosen {
                    c.head = Some(head);
                    self.state = BackupState::Checked;
                }
                None
            }
            Outcome::Prepared(Ok(())) => {
                self.state = BackupState::Restarting;
                return true;
            }
            Outcome::Swept => {
                self.sweeps = false;
                None
            }
            Outcome::Listed(Err(e)) | Outcome::Made(Err(e)) | Outcome::Checked(Err(e)) | Outcome::Prepared(Err(e)) => {
                Some(e)
            }
        };
        if let Some(why) = failed {
            self.fail(why, words);
            self.sheet = None;
            if by_night {
                // Nobody has asked for it. The page says by the list how old
                // the last one is.
                self.next = ms + AGAIN;
            }
        }
        if !self.has_card {
            self.set_card(false);
        }
        false
    }
}

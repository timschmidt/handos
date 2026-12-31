//! The device's side of the sync with a computer: what `hand-sync` wants to
//! know, asked of the owner on the screens.
//!
//! [`Organiser::share`](crate::organiser::Organiser::share) switches it on and
//! returns the [`Session`]. A task of the same thread as the interface gives it
//! one line after the other:
//!
//! ```text
//! loop {
//!     let line = wait for a computer;
//!     session.serve(line, memory).await;
//!     close the line;
//! }
//! ```
//!
//! and the interface looks at its screens again whenever [`Shared::news`]
//! says so. All else happens here:
//!
//! - Every lock of the device or of the private notes ends the session, and
//!   what it had in memory is wiped. A job with the store that was begun is
//!   done by then: each runs to its end before anybody else gets a turn.
//! - The owner is asked each time, with "no" as the answer after two minutes.
//! - A code for pairing exists only while its page is in front. One try ends
//!   it, and the owner has to ask for the next.
//! - If the session breaks off after something was changed, the owner hears
//!   of it.
//! - Files for the card ([`crate::incoming`]) are the exception to the first
//!   rule: once the owner has said yes, they come also while the device is
//!   locked. Nothing is read for that, and it may take longer than the device
//!   stays open. The owner can stop it. Files that go to the computer
//!   ([`crate::outgoing`]) are none: a lock ends them.

use crate::finish;
use crate::incoming;
use crate::organiser::Organiser;
use crate::sealing;
use crate::stock::Cell;
use core::future::poll_fn;
use core::task::Poll;
use embassy_futures::select::{Either, select};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_sync::waitqueue::WakerRegistration;
use embassy_time::{Duration, Instant, Timer};
use embedded_io_async::{Read, Write};
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::services::{self, Asked, Change, ComputerName, Incoming, Moment, Outgoing, Receiving, SyncNews, Wants};
use hand_pim::store::{Env, Store};
use hand_pim::zone::ZoneRule;
use hand_sync::{Consent, Host, Job, Key, Name, Names, Offer, PUBLIC, Pairing, Partner, Question, SEALED};
use hand_ui::Str;

pub use hand_sync::{Done, Error, Memory, Reason};

/// So long may the computer keep the session waiting, anew each time.
pub const PATIENCE: Duration = Duration::from_secs(60);
/// The same while files come in: the computer has nothing to do then but to
/// send. One that was killed says nothing, and until the session is over the
/// port is not the console's again.
pub const COMING: Duration = Duration::from_secs(10);
/// After that long an unanswered question counts as a "no".
pub const QUESTION: Duration = Duration::from_secs(120);

/// What the interface and the session have in common. Both run in one thread,
/// and neither keeps a borrow while it waits.
pub struct Shared<'m, F> {
    pub(crate) store: Cell<Store<'m, F>>,
    desk: Cell<Desk>,
    news: Signal<CriticalSectionRawMutex, ()>,
}

struct Desk {
    /// Seconds since 1970, or 0.
    now: u32,
    here: ZoneRule,
    /// Neither the device nor the private notes are locked.
    open: bool,
    /// Counts the locks: a session belongs to the time between two.
    locks: u32,
    /// There is a session.
    busy: bool,
    page: Page,
    /// Counts the questions.
    number: u32,
    asked: Option<Asked>,
    /// To the present question: yes, and with private entries.
    answer: Option<(bool, bool)>,
    guest: Option<ComputerName>,
    /// The owner has agreed to files, and they are coming.
    coming: Option<Coming>,
    news: Option<SyncNews>,
    /// Keys and texts of a session may still lie on the stack.
    unwiped: bool,
    /// The session, while it waits for something that changes here.
    waker: WakerRegistration,
}

/// Files on their way onto the card, or to the computer.
struct Coming {
    out: bool,
    from: [u8; 16],
    all: u64,
    done: u64,
    /// What the screens know of, and since when.
    told: (u64, Instant),
    stopped: bool,
}

/// So often the screens show how far it is, at most.
const TELL: Duration = Duration::from_secs(1);

/// The page with the code.
enum Page {
    Closed,
    Open(Pairing),
    /// The session has the code.
    Trying,
    Used,
    Done,
}

impl<'m, F: NorFlash> Shared<'m, F> {
    pub(crate) fn new(store: Cell<Store<'m, F>>) -> Self {
        let desk = Desk {
            now: 0,
            here: ZoneRule::UTC,
            open: false,
            locks: 0,
            busy: false,
            page: Page::Closed,
            number: 0,
            asked: None,
            answer: None,
            guest: None,
            coming: None,
            news: None,
            unwiped: false,
            waker: WakerRegistration::new(),
        };
        Self { store, desk: Cell::new(desk), news: Signal::new() }
    }

    /// Returns when the screens may show something else than before. For one
    /// waiter: the task of the interface, which then lets the shell hear
    /// [`Notice::Changed`](hand_apps::Notice::Changed).
    pub async fn news(&self) {
        self.news.wait().await;
    }

    /// Whether there were news since the last look, for a loop that does not
    /// wait.
    pub fn take_news(&self) -> bool {
        self.news.try_take().is_some()
    }

    fn desk<T>(&self, f: impl FnOnce(&mut Desk) -> T) -> T {
        f(&mut self.desk.borrow_mut())
    }

    /// For what the session changes: the screens should look.
    fn tell<T>(&self, f: impl FnOnce(&mut Desk) -> T) -> T {
        let r = self.desk(f);
        self.news.signal(());
        r
    }

    // For the organiser and the screens.

    pub(crate) fn set_time(&self, now: u32, here: ZoneRule) {
        self.desk(|d| (d.now, d.here) = (now, here));
    }

    pub(crate) fn set_open(&self, open: bool) {
        self.desk(|d| {
            if d.open && !open {
                d.lock();
            }
            d.open = open;
        });
    }

    /// Something was locked, perhaps only for a moment.
    pub(crate) fn lock(&self) {
        self.desk(Desk::lock);
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.desk(|d| d.busy)
    }

    pub(crate) fn say_kept(&self) {
        self.tell(|d| d.say(SyncNews::KeptBoth));
    }

    pub(crate) fn take_unwiped(&self) -> bool {
        self.desk(|d| core::mem::take(&mut d.unwiped))
    }

    pub(crate) fn show_pairing(&self, on: bool, random: fn(&mut [u8])) {
        self.desk(|d| match (&d.page, on && d.open) {
            (Page::Closed, true) => d.page = Page::Open(Pairing::new(random)),
            (Page::Closed, false) => {}
            (_, false) => d.page = Page::Closed,
            _ => {}
        });
    }

    pub(crate) fn pairing(&self) -> services::Pairing {
        self.desk(|d| match &d.page {
            Page::Closed => services::Pairing::Off,
            Page::Open(p) => p.code().map_or(services::Pairing::Used, |c| services::Pairing::Code(c.into())),
            Page::Trying => services::Pairing::Trying,
            Page::Used => services::Pairing::Used,
            Page::Done => services::Pairing::Done,
        })
    }

    pub(crate) fn new_code(&self, random: fn(&mut [u8])) {
        self.desk(|d| {
            if d.open && matches!(d.page, Page::Used) {
                d.page = Page::Open(Pairing::new(random));
            }
        });
    }

    pub(crate) fn guest(&self) -> Option<ComputerName> {
        self.desk(|d| d.guest)
    }

    pub(crate) fn receiving(&self) -> Option<Receiving> {
        self.desk(|d| {
            let c = d.coming.as_ref().filter(|c| !c.stopped)?;
            Some(Receiving { name: d.guest.unwrap_or_default(), done: c.done, all: c.all, out: c.out })
        })
    }

    /// The owner has had enough, of all computers or of this one.
    pub(crate) fn stop_files(&self, of: Option<&[u8; 16]>) {
        self.desk(|d| {
            if let Some(c) = d.coming.as_mut().filter(|c| of.is_none_or(|id| *id == c.from)) {
                c.stopped = true;
            }
        });
    }

    pub(crate) fn asked(&self) -> Option<Asked> {
        self.desk(|d| d.asked.filter(|_| d.open && d.answer.is_none()))
    }

    pub(crate) fn answer(&self, number: u32, yes: bool, private: bool) {
        self.desk(|d| {
            // No answer opens anything behind the lock.
            if d.open && d.answer.is_none() && d.asked.is_some_and(|a| a.number == number) {
                d.answer = Some((yes, yes && private));
                d.waker.wake();
            }
        });
    }

    pub(crate) fn take_told(&self) -> Option<SyncNews> {
        self.desk(|d| d.news.take())
    }
}

impl Desk {
    fn lock(&mut self) {
        self.locks = self.locks.wrapping_add(1);
        (self.page, self.asked, self.answer) = (Page::Closed, None, None);
        self.waker.wake();
    }

    /// The owner has to hear most of all that something was left half done.
    fn say(&mut self, what: SyncNews) {
        if !matches!(self.news, Some(SyncNews::BrokeOff(_))) {
            self.news = Some(what);
        }
    }
}

/// The firmware builds the system in one thread and uses it in another.
const _: () = {
    const fn goes_over<T: Send>() {}
    #[allow(dead_code, reason = "checked by the compiler, never called")]
    const fn check<'m, F: Send + 'm>() {
        goes_over::<Organiser<'m, F>>();
        goes_over::<&'m Shared<'m, F>>();
    }
};

/// Serves computers, one at a time.
pub struct Session<'m, F> {
    shared: &'m Shared<'m, F>,
    random: fn(&mut [u8]),
    /// The way to the card, if computers may put files there.
    pub files: Option<&'m incoming::Desk>,
    /// Who takes the step that needs much stack. Without it no session begins:
    /// the computer hears that the device is busy.
    pub sealer: Option<&'m sealing::Desk>,
    /// [`PATIENCE`], [`COMING`] and [`QUESTION`], unless a test has less time.
    pub patience: Duration,
    pub coming: Duration,
    pub question: Duration,
}

impl<'m, F: NorFlash> Session<'m, F> {
    pub(crate) fn new(shared: &'m Shared<'m, F>, random: fn(&mut [u8])) -> Self {
        Self { shared, random, files: None, sealer: None, patience: PATIENCE, coming: COMING, question: QUESTION }
    }

    #[must_use]
    pub fn shared(&self) -> &'m Shared<'m, F> {
        self.shared
    }

    /// Serves the computer at the other end of `line`; returns when it is
    /// done, when something has gone wrong, or when something is locked. The
    /// caller then closes the line. It may be dropped at any time, which is
    /// the same as pulling the cable.
    ///
    /// # Errors
    /// Why it ended. What the owner has to know is on the screen by then.
    pub async fn serve(&mut self, line: impl Read + Write, memory: &mut Memory) -> Result<Done, Error> {
        let shared = self.shared;
        let locks = shared.desk(|d| {
            d.busy = true;
            d.locks
        });
        let mut visit = Visit { session: self, locks, pairing: None, name: None, made: false, files: None };
        let locked = poll_fn(|cx| {
            shared.desk(|d| {
                d.waker.register(cx.waker());
                if d.locks == locks || d.coming.as_ref().is_some_and(|c| !c.out) {
                    Poll::Pending
                } else {
                    Poll::Ready(())
                }
            })
        });
        // The lock comes first: nothing is done any more once it is there.
        let end = match select(locked, hand_sync::serve(line, &mut visit, memory)).await {
            Either::First(()) => Err(Error::Ended(Reason::Locked)),
            Either::Second(end) => end,
        };
        if let Ok(done) = &end {
            visit.is_done(done);
        }
        end
    }
}

/// One session, as `hand-sync` sees the device. When it goes, also in the
/// middle, the screens hear of it.
struct Visit<'a, 'm, F: NorFlash> {
    session: &'a Session<'m, F>,
    locks: u32,
    /// The code from the page, which it is trying.
    pairing: Option<Pairing>,
    name: Option<Name>,
    /// Something was changed, and the session is not over.
    made: bool,
    /// Those that the owner has agreed to.
    files: Option<Agreed>,
}

#[derive(Clone, Copy, Default)]
struct Agreed {
    out: bool,
    all: u32,
    /// So many are where they were to go.
    done: u32,
    /// So many more may take the place of others.
    replace: u32,
    /// What is still to be read of the present one.
    left: u64,
}

/// When something was, on the owner's clock.
pub(crate) fn day_of(unix: u32, here: ZoneRule) -> Moment {
    if unix == 0 {
        return Moment::default();
    }
    let l = here.to_local(unix.into());
    Moment { day: l.day, minute: (l.secs / 60) as u16 }
}

/// A folder for the question. One that is too long must not look like another.
fn shown(folder: &str) -> Str<48> {
    let folder = folder.trim_matches('/');
    let mut out: Str<48> = folder.into();
    if out.len() < folder.len() {
        out.clear();
        for c in folder.chars() {
            if out.len() + c.len_utf8() > 45 {
                break;
            }
            out.push(c);
        }
        out.push_str("…");
    }
    out
}

fn name_of(n: &Name) -> ComputerName {
    n.as_str().into()
}

impl<F: NorFlash> Visit<'_, '_, F> {
    fn is_done(&mut self, done: &Done) {
        let name = self.name.as_ref().map(name_of).unwrap_or_default();
        let news = match done {
            Done::Paired(n) => SyncNews::Paired(name_of(n)),
            Done::Unpaired(n) => SyncNews::Unpaired(name_of(n)),
            Done::Synced { written, deleted } => SyncNews::Synced { name, written: *written, deleted: *deleted },
            Done::Looked => SyncNews::Synced { name, written: 0, deleted: 0 },
            // It is told when this goes, as after a broken line.
            Done::Took { .. } | Done::Gave { .. } => return,
        };
        self.made = false;
        self.session.shared.desk(|d| {
            if matches!((done, &d.page), (Done::Paired(_), Page::Trying)) {
                d.page = Page::Done;
            }
            d.say(news);
        });
    }

    /// Asks the owner: whether with private entries, or why not.
    /// The question goes when nobody waits for the answer any more.
    async fn ask(&self, who: &Partner, wants: Wants) -> Result<bool, Reason> {
        struct Gone<'a, 'm, F: NorFlash>(&'a Shared<'m, F>);
        impl<F: NorFlash> Drop for Gone<'_, '_, F> {
            fn drop(&mut self) {
                self.0.tell(|d| (d.asked, d.answer) = (None, None));
            }
        }
        let shared = self.session.shared;
        let name = name_of(&who.name);
        shared.tell(|d| {
            let paired = day_of(who.paired, d.here);
            d.number = d.number.wrapping_add(1);
            d.asked = Some(Asked { number: d.number, name, paired, wants });
            d.answer = None;
        });
        let _gone = Gone(shared);
        let answered = poll_fn(|cx| {
            shared.desk(|d| {
                d.waker.register(cx.waker());
                d.answer.map_or(Poll::Pending, Poll::Ready)
            })
        });
        match select(answered, Timer::after(self.session.question)).await {
            Either::First((yes, private)) => yes.then_some(private).ok_or(Reason::Refused),
            Either::Second(()) => Err(Reason::NoAnswer),
        }
    }
}

impl<F: NorFlash> Drop for Visit<'_, '_, F> {
    fn drop(&mut self) {
        let left = self.name.filter(|_| self.made);
        if let (Some(desk), Some(_)) = (self.session.files, self.files) {
            desk.forget();
        }
        self.session.shared.tell(|d| {
            (d.busy, d.guest, d.coming, d.unwiped) = (false, None, None, true);
            if let (Some(f), Some(n)) = (self.files, &self.name) {
                d.say(SyncNews::Files { name: name_of(n), came: f.done, all: f.all, out: f.out });
            }
            if matches!(d.page, Page::Trying) {
                d.page = Page::Used;
            }
            if let Some(n) = left {
                d.say(SyncNews::BrokeOff(name_of(&n)));
            }
        });
    }
}

impl<F: NorFlash> Visit<'_, '_, F> {
    /// So many bytes more are on the card. An error if the owner has stopped it.
    fn goes_on(&self, more: usize) -> Result<(), Reason> {
        let (going, news) = self.session.shared.desk(|d| {
            let Some(c) = &mut d.coming else { return (false, false) };
            c.done += more as u64;
            // A picture that is no other one would be drawn for nothing.
            let news = (c.done - c.told.0) * 100 >= c.all && c.told.1.elapsed() >= TELL && more > 0;
            if news {
                c.told = (c.done, Instant::now());
            }
            (!c.stopped, news)
        });
        if news {
            self.session.shared.news.signal(());
        }
        if going { Ok(()) } else { Err(Reason::Stopped) }
    }
}

impl<F: NorFlash> Visit<'_, '_, F> {
    /// The owner has agreed, and the screens can show how far it is.
    fn begins(&self, who: &Partner, all: u64, out: bool) {
        self.session.shared.tell(|d| {
            d.guest = Some(name_of(&who.name));
            let told = (0, Instant::now());
            d.coming = Some(Coming { out, from: who.computer, all, done: 0, told, stopped: false });
        });
    }
}

struct Writer {
    now: u32,
    random: fn(&mut [u8]),
}

impl Env for Writer {
    fn now(&mut self) -> u32 {
        self.now
    }
    fn random(&mut self, out: &mut [u8]) {
        (self.random)(out);
    }
}

fn counts(what: &Question<'_>) -> services::Changes {
    // The names of the categories come first there and last on the screen.
    let [names, events, contacts, tasks, notes] = what.changes.kinds;
    let kinds = [events, contacts, tasks, notes, names];
    services::Changes {
        kinds: kinds.map(|k| Change { new: k.new, changed: k.changed, deleted: k.delete, made_public: k.open }),
        sent: kinds.iter().fold(0, |n, k| n.saturating_add(k.get)),
        keeps_old: what.keeps_old,
    }
}

impl<F: NorFlash> Host for Visit<'_, '_, F> {
    async fn run(&mut self, job: &mut Job<'_>) {
        let shared = self.session.shared;
        let (locks, now) = shared.desk(|d| (d.locks, d.now));
        if locks != self.locks {
            return;
        }
        let mut env = Writer { now, random: self.session.random };
        let store: &mut Store<'_, F> = &mut shared.store.borrow_mut();
        // In one go: nobody can drop this in the middle, and the interface
        // never meets a store that is in use.
        finish(job.run(store, &mut env));
    }

    fn changed(&mut self, _: u32, _: u32) {
        self.made = true;
    }

    fn random(&mut self, out: &mut [u8]) {
        (self.session.random)(out);
    }

    async fn encapsulate(&mut self, public: &[u8; PUBLIC], random: &[u8; 32], to: &mut [u8; SEALED]) -> Option<Key> {
        self.session.sealer?.seal(public, random, to).await
    }

    fn zone(&mut self) -> ZoneRule {
        self.session.shared.desk(|d| d.here)
    }

    fn uptime(&mut self) -> u32 {
        // It wraps after 136 years.
        Instant::now().as_secs() as u32
    }

    /// The page gives its code away: whatever becomes of this try, the owner
    /// has to ask for another one.
    fn pairing(&mut self) -> Option<&mut Pairing> {
        if self.pairing.is_none() {
            self.pairing = self.session.shared.tell(|d| match core::mem::replace(&mut d.page, Page::Trying) {
                Page::Open(p) => Some(p),
                other => {
                    d.page = other;
                    None
                }
            });
        }
        self.pairing.as_mut()
    }

    async fn connect(&mut self, who: &Partner, restore: bool) -> Consent {
        self.name = Some(who.name);
        let answer = self.ask(who, if restore { Wants::ToRestore } else { Wants::ToSync }).await;
        if answer.is_ok() {
            self.session.shared.tell(|d| d.guest = Some(name_of(&who.name)));
        }
        match answer {
            Err(Reason::NoAnswer) => Consent::NoAnswer,
            Err(_) => Consent::No,
            Ok(false) => Consent::WithoutPrivate,
            Ok(true) => Consent::WithPrivate,
        }
    }

    async fn agree(&mut self, who: &Partner, what: &Question<'_>) -> Result<u8, Reason> {
        let wants = Wants::ToChange { restore: what.restore, changes: counts(what) };
        self.ask(who, wants).await.map(|_| 0xff)
    }

    async fn offered(&mut self, who: &Partner, all: &Offer<'_>) -> Result<(), Reason> {
        let desk = self.session.files.ok_or(Reason::Other)?;
        let folder = desk.look(all.folder, all.bytes).await?;
        let mut replaces = 0;
        for name in all.replace.into_iter().flat_map(|n| n.split('\0')) {
            replaces += u32::from(desk.is_taken(name).await?);
        }
        self.name = Some(who.name);
        let files = Incoming { files: all.count, bytes: all.bytes, folder: shown(&folder), replaces };
        self.ask(who, Wants::ToSend(files)).await?;
        self.files = Some(Agreed { all: all.count, replace: replaces, ..Agreed::default() });
        // The store has nothing to do with it and may tidy up.
        self.session.shared.desk(|d| d.busy = false);
        self.begins(who, all.bytes, false);
        Ok(())
    }

    async fn begin(&mut self, name: &str, size: u64) -> Result<(), Reason> {
        self.goes_on(0)?;
        let desk = self.session.files.ok_or(Reason::Other)?;
        let files = self.files.as_mut().ok_or(Reason::Other)?;
        let now = self.session.shared.desk(|d| day_of(d.now, d.here));
        let replaces = desk.begin(name, size, (files.replace > 0).then_some(now)).await?;
        files.replace -= u32::from(replaces);
        Ok(())
    }

    async fn piece(&mut self, bytes: &[u8]) -> Result<(), Reason> {
        self.goes_on(0)?;
        self.session.files.ok_or(Reason::Other)?.piece(bytes).await?;
        self.goes_on(bytes.len())
    }

    async fn end(&mut self, good: bool) -> Result<(), Reason> {
        let desk = self.session.files.ok_or(Reason::Other)?;
        if !good {
            desk.forget();
            return Ok(());
        }
        desk.finish().await?;
        self.files.iter_mut().for_each(|f| f.done += 1);
        Ok(())
    }

    async fn look(&mut self, who: &Partner, folder: &str) -> Result<(), Reason> {
        let desk = self.session.files.ok_or(Reason::Other)?;
        let (folder, drawer) = desk.find(folder).await?;
        self.ask(who, Wants::ToList { folder: shown(&folder), drawer }).await?;
        self.session.shared.tell(|d| d.guest = Some(name_of(&who.name)));
        Ok(())
    }

    async fn items(&mut self, to: &mut [u8]) -> Result<usize, Reason> {
        self.session.files.ok_or(Reason::Other)?.list(to).await
    }

    async fn wanted(&mut self, who: &Partner, files: &Names<'_>) -> Result<u64, Reason> {
        let desk = self.session.files.ok_or(Reason::Other)?;
        let (folder, drawer) = desk.find(files.folder).await?;
        let (mut count, mut bytes) = (0u32, 0u64);
        for name in files.iter() {
            (count, bytes) = (count + 1, bytes.saturating_add(desk.size(name).await?));
        }
        self.name = Some(who.name);
        self.ask(who, Wants::ToFetch(Outgoing { files: count, bytes, folder: shown(&folder), drawer })).await?;
        let before = self.files.unwrap_or_default();
        self.files = Some(Agreed { out: true, all: before.all + count, ..before });
        self.begins(who, bytes, true);
        Ok(bytes)
    }

    async fn open(&mut self, name: &str) -> Result<u64, Reason> {
        self.goes_on(0)?;
        let size = self.session.files.ok_or(Reason::Other)?.open(name).await?;
        if let Some(f) = &mut self.files {
            f.left = size;
            f.done += u32::from(size == 0);
        }
        Ok(size)
    }

    async fn read(&mut self, to: &mut [u8]) -> Result<usize, Reason> {
        self.goes_on(0)?;
        let n = self.session.files.ok_or(Reason::Other)?.read(to).await?;
        if let Some(f) = self.files.as_mut().filter(|f| f.left > 0) {
            f.left = f.left.saturating_sub(n as u64);
            f.done += u32::from(f.left == 0);
        }
        self.goes_on(n)?;
        Ok(n)
    }

    async fn patience(&mut self) {
        let s = self.session;
        let comes = s.shared.desk(|d| d.coming.as_ref().is_some_and(|c| !c.out));
        Timer::after(if comes { s.coming } else { s.patience }).await;
    }
}

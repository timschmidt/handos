//! Programs in Rune: their projects in the organiser's store, the desk at
//! which they are written, and what answers the one that runs.
//!
//! **What is stored when.** What the owner decides, such as a permission or
//! a place in the launcher, is stored before the call returns. The text goes
//! to flash one second after the first change, the state of a running app
//! once it rests, and both before anything else starts; a power cut loses no
//! more than that.
//!
//! **What the launcher starts.** A text is kept as a version once it ran to a
//! good end, had a page for five seconds, or was left for another screen. The
//! launcher starts the last of these, and the editor the text as it is now, so
//! that an app that one works on stays usable. If it stops with an error or
//! hangs later in the same run, the version before is the launcher's again.
//!
//! **Programs from someone else.** Before one starts, the vault and the
//! private notes are closed and the clipboard is wiped; until it has ended,
//! [`Programs::stranger_runs`] keeps every question for the PIN away. Where a
//! program is from is written beside it and never read out of it.
//!
//! **A Rune that is dead.** When [`Joined::rune_is_dead`] says so, end its
//! thread and wipe its heap, call [`Joined::bury_rune`], and start it again
//! on [`Joined::rune_ring`]. Until then no other program starts, and if a
//! foreign one was running, no PIN is asked for.

//!
//! **Without a screen.** An alarm that a program has set rings by
//! [`Joined::rings`]. Its `wake` runs when the time has come and no program
//! is on the screen, for two minutes at the most, by the version that the
//! launcher starts; one that is only covered is closed for it. [`Programs::progress`] does not speak of it, and neither does the
//! report; an error becomes a banner. The `wake` of a foreign program waits
//! until the vault and the private notes are closed, and while it runs no
//! PIN is compared. Keep the device awake while [`Joined::is_waking`].

mod asks;
mod courier;
mod hand;
mod shelf;

use crate::bare::Rest;
use crate::fetch;
use crate::joined::Joined;
use crate::organiser::Organiser;
use crate::pieces::Pieces;
use asks::Asks;
use core::cell::Cell;
use core::sync::atomic::AtomicU32;
use courier::{Courier, Errand};
use embassy_sync::blocking_mutex::raw::RawMutex;
use embedded_storage_async::nor_flash::NorFlash;
use hand::{Around, Hand, Web, Wish};
use hand_apps::bench::{self, Bench, Start};
use hand_apps::services::*;
use hand_apps::strings::Strings;
use hand_apps::workshop::title_in;
use hand_apps::{Id, MapForRune};
use hand_rune_abi::calls::Permissions;
use hand_rune_abi::host::{Origin, Phase};
use hand_rune_abi::msg::{SOURCE_MAX, STATE_MAX, Trouble};
use hand_rune_abi::package::{self, FILE_MAX};
use hand_ui::tools::TEXT_ROOM;
use hand_ui::{Str, TextBuf, text};
pub use shelf::Author;
pub(crate) use shelf::name_in;
use shelf::{Bell, LONGEST, Part, Project, Shelf, Source, What, hash};

/// Typed text goes to flash so long after the first change.
const SAVE_AFTER_MS: u64 = 1000;
/// If that fails, the next try is so much later.
const RETRY_AFTER_MS: u64 = 10_000;
/// An app that has had a page for so long without an error is good.
const RUNS_WELL_MS: u64 = 5000;
/// A state is stored once it has not changed for so long, or after the
/// second time at the latest: a game changes its own all the time.
const STATE_RESTS_MS: u64 = 1500;
const STATE_WAITS_MS: u64 = 10_000;
/// A `wake` gives way to the owner after so long, and ends after the second
/// time in any case.
const WAKE_YIELDS_MS: u64 = 3000;
const WAKE_ENDS_MS: u64 = 120_000;
/// Answers that programs can wait for at once.
const LATER: usize = 16;

const _: () = assert!(SOURCE_MAX <= LONGEST && STATE_MAX <= LONGEST);

/// The large memory of the desk, for PSRAM.
pub struct Memory {
    bench: bench::Memory,
    /// The state of what runs; or a file from or for the card.
    state: [u8; FILE_MAX],
}

impl Memory {
    #[must_use]
    pub const fn new() -> Self {
        Self { bench: bench::Memory::new(), state: [0; FILE_MAX] }
    }
}

impl Default for Memory {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy)]
enum Next {
    Run(u32, bool),
    Line(u32, Str<96>),
    Wake(u32),
}

/// What a program wants of the board. It is not asked for the result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Order {
    /// Milliseconds on, off, on and so on, up to the first two zeros.
    Buzz([u16; 16]),
    /// At the volume of [`Level::Volume`].
    Beep { hertz: u16, ms: u16 },
    /// A file of the program: see [`Joined::sound`].
    Play { program: u32, name: Str<40> },
}

/// What a running program leaves with HandOS.
struct Side {
    /// The state of program `state_of`, as it was saved last.
    state: &'static mut [u8],
    state_len: usize,
    state_of: u32,
    /// The first and the last change that is not in flash.
    state_since: Option<(u64, u64)>,
    later: [Option<(u32, Wish)>; LATER],
    asks: Asks,
    web: Web,
    /// What programs may read. A copied password is never here.
    clip: Str<TEXT_ROOM>,
    /// The shell has to take over what a program copied, or to wipe its own.
    clip_news: Option<ClipNews>,
    /// A program has set an alarm, and the shell has not asked yet.
    alarm_news: bool,
    /// Rows of the program's list that were used since the last look.
    used: Cell<u32>,
    /// Rows to which the owner said "Not now": no more until the next start.
    not_now: u32,
    /// What runs has lost its data and saves nothing more.
    cleared: bool,
    /// Messages for the owner, the oldest first, and of whom.
    banners: [Option<(u32, Str<64>)>; BANNERS],
    /// The screen that the running program wants to open.
    way: Option<(Id, u32)>,
    orders: [Option<Order>; BANNERS],
    /// The first error of a `wake`, and its line.
    fault: Option<(Trouble, u32)>,
    /// The shell has something to fetch.
    told: bool,
}

const BANNERS: usize = 4;

/// Puts `new` behind the others; if there is no room, the first one goes.
fn queue<T: Copy>(all: &mut [Option<T>; BANNERS], new: T) {
    if all.iter().all(Option::is_some) {
        all.rotate_left(1);
        all[BANNERS - 1] = None;
    }
    if let Some(free) = all.iter_mut().find(|a| a.is_none()) {
        *free = Some(new);
    }
}

fn take_first<T: Copy>(all: &mut [Option<T>; BANNERS]) -> Option<T> {
    let first = all[0].take();
    all.rotate_left(1);
    first
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum ClipNews {
    Copied,
    Wipe,
}

impl Side {
    /// The last message of a program takes the place of one that nobody has
    /// seen yet.
    fn add_banner(&mut self, id: u32, text: &str) {
        self.told = true;
        match self.banners.iter_mut().flatten().find(|b| b.0 == id) {
            Some(b) => b.1 = text.into(),
            None => queue(&mut self.banners, (id, text.into())),
        }
    }

    fn order(&mut self, o: Order) {
        queue(&mut self.orders, o);
        self.told = true;
    }

    fn set_state(&mut self, id: u32, state: &[u8], ms: u64) {
        let Some(to) = self.state.get_mut(..state.len()) else { return };
        to.copy_from_slice(state);
        (self.state_len, self.state_of) = (state.len(), id);
        self.state_since = Some((self.state_since.map_or(ms, |s| s.0), ms));
    }

    /// Stores what the program has saved, if it is not in flash yet. False if
    /// that is not possible now.
    fn save_state<F: NorFlash>(&mut self, shelf: &mut Shelf, org: &mut Organiser<'_, F>, ms: u64) -> bool {
        let (Some(_), id) = (self.state_since, self.state_of) else { return true };
        self.state_since = None;
        if shelf.get(id).is_none() {
            return true;
        }
        let done = shelf.put_state(org, id, self.state.get(..self.state_len).unwrap_or(&[]));
        if !done {
            self.state_since = Some((ms, ms + RETRY_AFTER_MS));
        }
        done
    }

    fn empty_clip(&mut self) {
        self.clip.wipe();
        self.clip_news = Some(ClipNews::Wipe);
    }

    fn set_clip(&mut self, text: &str) {
        self.clip.wipe();
        self.clip.push_str(text);
        // A wipe that the shell has not done yet is done by this as well.
        self.clip_news = Some(ClipNews::Copied);
    }

    fn note_use(&self, row: Option<usize>) {
        self.used.set(self.used.get() | row.map_or(0, |i| 1 << i));
    }
}

/// See the [module's](self) description. Some 216 KB, for PSRAM as well.
pub struct Desk {
    bench: Bench,
    ring: &'static [AtomicU32],
    shelf: Shelf,
    side: Side,
    courier: Courier,
    /// The program in the editor, and the number of the text that is stored.
    open: u32,
    stored: u32,
    /// Since when the text or a head is not stored.
    since: Option<u64>,
    /// What starts as soon as the program before has ended.
    next: Option<Next>,
    /// The program that a line of the console is about.
    reads: u32,
    /// The text that was started last, and whether it had a page.
    ran: u64,
    opened: bool,
    /// Since when it has a page, until its text is what the launcher starts.
    fresh: Option<u64>,
    /// What the launcher started before this run, once that has changed.
    before: Option<u32>,
    /// It did not answer the last time that somebody looked.
    hung: bool,
    /// A newer edition has taken its place meanwhile: how this run ends says
    /// nothing about that.
    outdated: bool,
    /// The program whose `wake` runs, and since when.
    waking: Option<(u32, u64)>,
    /// The owner waits for something that it stands in the way of.
    hurry: bool,
    /// Another screen lies over what runs.
    covered: bool,
    ms: u64,
    /// Something changed that no [`Joined::poll_rune`] has told yet: a
    /// drawing pass takes messages too.
    news: bool,
}

impl Desk {
    /// With `book` as the reference, or [`Reference::EMPTY`]. `None` cannot
    /// happen with a [`Memory`] as it is made here.
    pub fn new(m: &'static mut Memory, book: Reference<'static>) -> Option<Self> {
        let (bench, ring) = Bench::new(&mut m.bench, book)?;
        Some(Self {
            bench,
            ring,
            shelf: Shelf::new(),
            side: Side {
                state: &mut m.state,
                state_len: 0,
                state_of: 0,
                state_since: None,
                later: [None; LATER],
                asks: Asks::default(),
                web: Web::new(),
                clip: Str::new(),
                clip_news: None,
                alarm_news: false,
                used: Cell::new(0),
                not_now: 0,
                cleared: false,
                banners: [None; BANNERS],
                way: None,
                orders: [None; BANNERS],
                fault: None,
                told: false,
            },
            courier: Courier::default(),
            open: 0,
            stored: 0,
            since: None,
            next: None,
            reads: 0,
            ran: 0,
            opened: false,
            fresh: None,
            before: None,
            hung: false,
            outdated: false,
            waking: None,
            hurry: false,
            covered: false,
            ms: 0,
            news: false,
        })
    }

    /// See [`Joined::rune_ring`].
    #[must_use]
    pub fn ring(&self) -> &'static [AtomicU32] {
        self.ring
    }

    fn text(&self, id: u32) -> Option<Part> {
        self.shelf.of(id, What::Text).next().copied()
    }

    /// Notices what was typed.
    fn notice(&mut self, now: u32) {
        if self.open == 0 || self.bench.shop.ed.revision() == self.stored || self.since.is_some() {
            return;
        }
        self.since = Some(self.ms);
        if let Some(p) = self.shelf.get_mut(self.open) {
            (p.changed, p.dirty) = (now, true);
            if p.head.standing != Standing::New {
                p.head.standing = Standing::Changed;
            }
        }
    }

    /// A text that was changed and changed back is the one that ran.
    fn compare(&mut self, id: u32) {
        let same = |a: &Part, b: Part| (a.len, a.hash) == (b.len, b.hash);
        let (good, text) = (self.shelf.get(id).map(|p| p.good), self.text(id));
        let ran = self.shelf.of(id, What::Version).find(|v| Some(v.id) == good);
        if text.is_some_and(|t| ran.is_some_and(|v| same(v, t)))
            && let Some(p) = self.shelf.get_mut(id).filter(|p| p.head.standing == Standing::Changed)
        {
            (p.head.standing, p.dirty) = (Standing::Runs, true);
        }
    }

    /// Stores what was typed, and heads that have changed. False if that is
    /// not possible now.
    fn save<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>) -> bool {
        self.notice(org.utc());
        let mut done = true;
        let ed = &self.bench.shop.ed;
        if self.open != 0 && ed.revision() != self.stored && self.shelf.get(self.open).is_some_and(|p| !p.waits) {
            done = self.shelf.put_text(org, self.open, ed.text().parts(0..ed.text().len()).into_iter());
            if done {
                self.stored = ed.revision();
                self.compare(self.open);
                self.shelf.note_change(self.open);
            }
        }
        while done {
            let Some(id) = self.shelf.all().find(|p| p.dirty).map(|p| p.head.id) else { break };
            done = self.shelf.keep(org, id);
        }
        self.since = (!done).then_some(self.ms + RETRY_AFTER_MS);
        done
    }

    fn save_state<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>) -> bool {
        self.side.save_state(&mut self.shelf, org, self.ms)
    }

    /// The buffer in which programs leave their state, for whoever has borrowed
    /// it.
    pub(crate) fn scratch(&mut self) -> &mut [u8] {
        self.side.state
    }

    /// Stores whatever waits.
    pub(crate) fn keep<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>) -> bool {
        // Both are tried.
        self.save(org) & self.save_state(org)
    }

    /// Stores what has waited long enough. True if there was something.
    pub(crate) fn work<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>) -> bool {
        self.notice(org.utc());
        if self.since.is_none() && self.shelf.all().any(|p| p.dirty) {
            self.since = Some(self.ms);
        }
        if self.since.is_some_and(|t| self.ms.saturating_sub(t) >= SAVE_AFTER_MS) {
            self.save(org);
            return true;
        }
        let rests = |(first, last): (u64, u64)| {
            self.ms.saturating_sub(last) >= STATE_RESTS_MS
                || self.ms.saturating_sub(first) >= STATE_WAITS_MS && last <= self.ms
        };
        if self.side.state_since.is_some_and(rests) {
            self.save_state(org);
            return true;
        }
        false
    }

    /// See [`Joined::exchange_net`].
    pub(crate) fn browse<M: RawMutex>(&mut self, line: &fetch::Line<M>, online: bool, words: &Strings) {
        self.side.browse(line, online, &mut self.bench.session, words);
    }

    /// Reads the projects. Once at the start.
    pub(crate) fn load<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>) {
        self.shelf.load(org);
        self.drop_visitors(org);
    }

    /// There is another card, or none.
    pub(crate) fn set_card(&mut self, words: &'static Strings) {
        self.side.asks.set_card(words.card_troubles[hand_apps::services::Trouble::Gone as usize]);
        self.courier.set_card(words);
    }

    /// Deletes for good what came from a file and was not decided on.
    fn drop_visitors<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>) {
        self.courier.forget();
        let next = |shelf: &Shelf| shelf.all().find(|p| p.is_visitor()).map(|p| p.head.id);
        while let Some(id) = next(&self.shelf) {
            if self.open == id {
                self.open = 0;
            }
            self.shelf.remove(org, id);
        }
    }

    pub(crate) fn set_time(&mut self, ms: u64) {
        self.ms = ms;
    }

    /// Lets the program's messages in, and writes down how a start ended.
    fn pump<F: NorFlash, R: Rest>(&mut self, mut a: Around<'_, '_, F, R>) {
        let was = self.bench.progress();
        // What waits starts one round after the end of what ran: a Rune that
        // is dead can be replaced in between.
        let free = self.bench.is_free();
        let (id, wakes) = self.running();
        let Self { bench, shelf, side, reads, ms, .. } = self;
        let mut seen = bench.poll(*ms, &mut |report, go| {
            go(&mut Hand { around: a.lend(), shelf, side, report, id, reads: *reads, ms: *ms, wakes });
        });
        let gps = a.rest.radio(Radio::Gps).on == Some(true);
        for slot in &mut side.later {
            if let Some((number, wish)) = *slot
                && let Some(answer) = wish.answer(a.map, gps, side.web.online, *ms)
                && bench.session.answer(number, answer)
            {
                *slot = None;
            }
        }
        side.answer_ask(&mut bench.session);
        let today = a.organiser.moment_at(a.organiser.utc()).day;
        let used = side.used.take();
        if let Some(p) = shelf.get_mut(*reads).filter(|_| used != 0) {
            for (_, row) in p.rows.iter_mut().enumerate().filter(|r| used >> r.0 & 1 != 0) {
                if let Some(r) = row.as_mut().filter(|r| r.used != Some(today)) {
                    (r.used, p.dirty) = (Some(today), true);
                }
            }
        }
        match self.bench.session.phase() {
            Phase::Slow => self.hung = true,
            Phase::Open => self.hung = false,
            _ => {}
        }
        let now = self.bench.progress();
        if was != now {
            self.judge(a.organiser, now);
            seen = true;
        }
        if self.fresh.is_some_and(|t| self.ms.saturating_sub(t) >= RUNS_WELL_MS) {
            self.prove(a.organiser);
        }
        self.watch_wake(&mut a);
        self.news |= seen | core::mem::take(&mut self.side.told);
        self.wake_next(&a, free);
        if let Some(n) = self.next.filter(|_| free && self.bench.is_free()) {
            self.begin(a, n);
        }
    }

    /// The program that runs, and whether that is only its `wake`.
    fn running(&self) -> (u32, bool) {
        self.waking.map_or((self.bench.progress().0, false), |w| (w.0, true))
    }

    /// Answers for the owner while a `wake` runs, and looks to its end.
    fn watch_wake<F: NorFlash, R: Rest>(&mut self, a: &mut Around<'_, '_, F, R>) {
        let Some((id, since)) = self.waking else { return };
        let Self { bench, shelf, side, reads, ms, .. } = self;
        while bench.session.question().is_some() {
            let report = &mut bench.report;
            let mut hand = Hand { around: a.lend(), shelf, side, report, id, reads: *reads, ms: *ms, wakes: true };
            bench.session.agree(&mut hand, false);
            bench.session.enter(None);
        }
        _ = bench.session.take_toast();
        let gone = self.ms.saturating_sub(since);
        if self.bench.is_free() {
            self.waking = None;
            self.hurry = false;
            if let Some((trouble, line)) = self.side.fault.take() {
                if trouble == Trouble::Defect {
                    self.bench.is_broken();
                }
                let w = a.words;
                self.side.add_banner(id, &text!("{} · {} {line}", w.stopped, w.line_small) as &Str<64>);
            }
            self.keep(a.organiser);
        } else if gone > WAKE_ENDS_MS || gone > WAKE_YIELDS_MS && (self.hurry || self.next.is_some()) {
            self.bench.session.close(self.ms);
        }
    }

    /// The first program whose `wake` is due and would not disturb the owner,
    /// and whether it is still allowed: they may have changed their mind.
    fn due_wake<F: NorFlash, R: Rest>(&self, a: &Around<'_, '_, F, R>) -> Option<(u32, bool)> {
        let now = a.organiser.utc();
        let open = a.keeper.waits() || a.keeper.is_open(Lock::Vault) || a.keeper.is_open(Lock::Notes);
        let shut = !open || a.keeper.lock_style() == LockStyle::Off;
        let p = self.shelf.all().find(|p| {
            let due = p.bells.iter().flatten().any(|b| b.wake && b.at <= now);
            due && !p.waits && (shut || !p.head.foreign)
        })?;
        let row = p.row(Permission::Wake, "").and_then(|i| p.rows.get(i)?.as_ref());
        Some((p.head.id, row.is_some_and(|r| r.allowed == Some(true))))
    }

    /// Starts the next `wake`, or makes room for it.
    fn wake_next<F: NorFlash, R: Rest>(&mut self, a: &Around<'_, '_, F, R>, free: bool) {
        let Some((id, may)) = self.due_wake(a).filter(|_| self.next.is_none()) else { return };
        let waits = !self.side.asks.is_idle() || self.side.later.iter().any(Option::is_some);
        let idle = self.covered && self.waking.is_none() && !waits;
        if may && !self.bench.is_free() {
            if idle && self.bench.session.phase() == Phase::Open {
                self.bench.session.close(self.ms);
            }
            return;
        }
        if may && !free {
            return;
        }
        if let Some(p) = self.shelf.get_mut(id) {
            p.take_wakes(a.organiser.utc());
        }
        self.next = may.then_some(Next::Wake(id));
    }

    /// Takes out the alarm that [`Desk::next_bell`] speaks of.
    pub(crate) fn drop_alarm(&mut self) {
        let mut next: Option<&mut Option<Bell>> = None;
        for p in self.shelf.all_mut().filter(|p| !p.waits) {
            let first = p.bells.iter_mut().filter(|b| b.is_some_and(|b| !b.wake)).min_by_key(|b| b.map(|b| b.at));
            let Some(b) = first else { continue };
            if next.as_ref().is_none_or(|n| b.map(|b| b.at) < n.map(|n| n.at)) {
                (next, p.dirty) = (Some(b), true);
            }
        }
        if let Some(b) = next {
            *b = None;
        }
    }

    /// The owner's clock has changed: what a program has set for a time of day
    /// keeps that.
    pub(crate) fn move_bells(&mut self, to: impl Fn(u32) -> u32) {
        for p in self.shelf.all_mut() {
            for b in p.bells.iter_mut().flatten() {
                (b.at, p.dirty) = (to(b.at), true);
            }
        }
    }

    /// The next time at which a program rings (or `wake`s), and with what.
    pub(crate) fn next_bell(&self, wake: bool) -> Option<(Str<24>, i64, Str<40>)> {
        let all = self.shelf.all().filter(|p| !p.waits);
        let bells = all.flat_map(|p| p.bells.iter().flatten().map(move |b| (p, b))).filter(|b| b.1.wake == wake);
        bells.min_by_key(|b| b.1.at).map(|(p, b)| (p.head.name, b.at.into(), b.text))
    }

    /// Writes down what a start has come to.
    fn judge<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>, (id, state): (u32, RunState)) {
        if self.shelf.get(id).is_none() {
            // Deleted meanwhile, or a line of the console.
            return;
        }
        // The launcher runs a version, which says nothing about a text that
        // was changed since.
        let present = self.text(id).is_some_and(|t| t.hash == self.ran);
        let r = &self.bench.report;
        let standing = match state {
            RunState::Refused => Some(Standing::Wrong(r.flaws().first().map_or(1, |f| f.line + 1))),
            RunState::Failed => {
                let f = r.failure.filter(|f| f.line > 0 && f.trouble != Trouble::Stopped);
                f.map(|f| Standing::Wrong(f.line))
            }
            RunState::Open => Some(Standing::Runs),
            RunState::Ended if r.compiled.is_some_and(|c| c.script) => Some(Standing::Runs),
            _ => None,
        };
        if state == RunState::Open && !self.opened && self.waking.is_none() {
            (self.opened, self.fresh) = (true, Some(self.ms));
        }
        if let (Some(s), Some(p)) = (standing.filter(|_| present), self.shelf.get_mut(id))
            && p.head.standing != s
        {
            (p.head.standing, p.dirty) = (s, true);
        }
        let ended = matches!(state, RunState::Ended | RunState::Failed);
        if ended && (state == RunState::Failed || self.hung) {
            self.doubt(id);
        } else if ended && (self.opened || standing.is_some()) {
            self.make_good(org, id);
        }
        if ended {
            (self.fresh, self.before) = (None, None);
            self.keep(org);
        }
    }

    /// What runs has done so for long enough, or its owner turns to something
    /// else: from now on the launcher starts this text, also if the power goes
    /// before the program ends.
    pub(crate) fn prove<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>) {
        let (id, state) = self.bench.progress();
        if self.fresh.is_none() || state != RunState::Open || self.hung || self.shelf.get(id).is_none() {
            return;
        }
        self.fresh = None;
        self.make_good(org, id);
        self.keep(org);
    }

    /// The text that was started last is what the launcher starts.
    fn make_good<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>, id: u32) {
        if self.outdated {
            return;
        }
        let good = self.shelf.keep_version(org, id, self.bench.source());
        if let (Some(good), Some(p)) = (good, self.shelf.get_mut(id))
            && p.good != good
        {
            self.before = self.before.or(Some(p.good));
            (p.good, p.dirty) = (good, true);
        }
    }

    /// It went wrong after all, in the same run: what was used before comes
    /// back.
    fn doubt(&mut self, id: u32) {
        if let (Some(before), Some(p)) = (self.before.take(), self.shelf.get_mut(id)) {
            (p.good, p.dirty) = (before, true);
        }
    }

    /// Starts what was asked for, once nothing else runs.
    fn begin<F: NorFlash, R: Rest>(&mut self, mut a: Around<'_, '_, F, R>, next: Next) -> bool {
        self.next = None;
        let (Next::Run(id, _) | Next::Line(id, _) | Next::Wake(id)) = next;
        let edited = !matches!(next, Next::Run(_, false) | Next::Wake(_));
        let wakes = matches!(next, Next::Wake(_));
        (self.side.way, self.covered) = (None, false);
        // What cannot be stored runs all the same.
        self.keep(a.organiser);
        let Some(p) = self.shelf.get(id).copied() else { return false };
        let good = self.shelf.of(id, What::Version).find(|v| v.id == p.good && !edited).copied();
        let ready = if edited && self.open == id {
            self.bench.take_source()
        } else {
            let Some(part) = good.or_else(|| self.text(id)) else { return false };
            let bench = &mut self.bench;
            Shelf::read(a.organiser, &part, |b| core::str::from_utf8(b).is_ok_and(|t| bench.set_source([t])))
                .unwrap_or(false)
        };
        if !ready {
            return false;
        }
        if self.side.state_of != id {
            let side = &mut self.side;
            (side.state_of, side.state_len) = (id, 0);
            if let Some(part) = self.shelf.of(id, What::State).next() {
                Shelf::read(a.organiser, part, |b| {
                    if let Some(to) = side.state.get_mut(..b.len()) {
                        to.copy_from_slice(b);
                        side.state_len = b.len();
                    }
                });
            }
        }
        let mut uses = p.uses;
        if !p.head.foreign {
            // One's own may ask for everything: only the compiler knows for
            // what it does, and each thing is asked for once.
            Permission::ALL.into_iter().for_each(|w| uses.set(w, true));
        }
        (self.ran, self.opened, self.reads) = (hash([self.bench.source()]), false, id);
        (self.fresh, self.before, self.hung, self.outdated) = (None, None, false, false);
        (self.side.not_now, self.side.cleared) = (0, false);
        // Lent out for the start; nothing is saved during it.
        let state = core::mem::take(&mut self.side.state);
        let start = Start {
            id,
            name: &p.head.name,
            state: state.get(..self.side.state_len).unwrap_or(&[]),
            seed: a.organiser.seed(),
            hours24: a.rest.pref(Pref::Hours24) != 0,
            uses,
            origin: if p.head.foreign { Origin::Foreign } else { Origin::Own },
            wake: wakes,
            line: if let Next::Line(_, l) = &next { Some(l) } else { None },
        };
        let id = if start.line.is_some() { 0 } else { id };
        let Self { bench, shelf, side, reads, ms, .. } = self;
        let started = bench.start(&start, &mut |report, go| {
            go(&mut Hand { around: a.lend(), shelf, side, report, id, reads: *reads, ms: *ms, wakes });
        });
        self.side.state = state;
        self.side.fault = None;
        self.waking = (started && wakes).then_some((id, self.ms));
        started
    }
}

/// An app as it arrives, from a file or from somebody.
#[derive(Clone, Copy, Debug, Default)]
pub struct Arrival<'a> {
    pub name: &'a str,
    pub source: &'a str,
    pub icon: Option<Icon>,
    /// An index into `Strings::categories`.
    pub category: u8,
    /// What its file says that it may ask for.
    pub uses: Permissions,
    /// Whom it says it is from, and how it came. The owner is asked whether
    /// to keep it, and it is foreign. Without, it is the owner's own.
    pub from: Option<(&'a str, &'a str)>,
    /// What its file calls it. One of the same name, from the same author,
    /// makes place for it and leaves it what it has saved.
    pub package: &'a str,
    /// The public key with which the sender has proven who it is, if the way
    /// does that, as a direct message by mesh. Nothing in a file proves
    /// anything.
    pub author: Option<Author>,
}

impl<'m, F: NorFlash, R: Rest> Joined<'m, F, R> {
    fn desk(&mut self) -> (&mut Desk, Around<'_, 'm, F, R>) {
        let Self { rune, organiser, keeper, map, rest, words, .. } = self;
        (rune, Around { organiser, keeper, map, rest, words })
    }

    fn pump(&mut self) {
        let (desk, around) = self.desk();
        desk.pump(around);
    }

    /// Handles what Rune sent. Call it as often as something may have come.
    /// True if the screen may show something else now.
    pub fn poll_rune(&mut self) -> bool {
        self.pump();
        self.tape_step();
        core::mem::take(&mut self.rune.news)
    }

    /// The memory of the link, which Rune joins.
    #[must_use]
    pub fn rune_ring(&self) -> &'static [AtomicU32] {
        self.rune.ring
    }

    /// Rune does not answer any more. See the [module's](self) description.
    #[must_use]
    pub fn rune_is_dead(&self) -> bool {
        self.rune.bench.is_dead()
    }

    /// The old Rune is gone, and its memory wiped: a new one may join
    /// [`Joined::rune_ring`] after this.
    pub fn bury_rune(&mut self) {
        let (desk, mut a) = self.desk();
        let (id, wakes) = desk.running();
        let Desk { bench, shelf, side, reads, ms, .. } = desk;
        bench.bury(&mut |report, go| {
            go(&mut Hand { around: a.lend(), shelf, side, report, id, reads: *reads, ms: *ms, wakes });
        });
        desk.news = true;
        self.pump();
    }

    /// Nothing reads the reference after this, until there is another one: call
    /// it before the image that it lies in is written.
    pub fn close_reference(&mut self) {
        self.rune.bench.shop.close_book();
    }

    pub fn open_reference(&mut self, book: Reference<'static>) {
        self.rune.bench.shop.open_book(book);
    }

    /// What lies beside Rune in flash, but for the lexicon, which is the
    /// voice's. With [`Pieces::NONE`] nothing reads there from then on: call it
    /// before the image is written.
    pub fn set_pieces(&mut self, p: &Pieces) {
        self.reader.set_pieces(p);
    }

    /// There is no Rune that could run what waits to be started, for this
    /// reason, which the owner sees. The session is dead then, until
    /// [`Joined::bury_rune`]. Does nothing if no program waits or runs.
    pub fn refuse_rune(&mut self, why: &str) {
        let mut done = false;
        self.stage(&mut |session, _, services, _| {
            if !matches!(session.phase(), Phase::Idle | Phase::Ended | Phase::Failed | Phase::Dead) {
                session.give_up(services, why);
                done = true;
            }
        });
        self.rune.news |= done;
    }

    /// Out of the trash. False if there is no room for one more.
    pub(crate) fn bring_back_program(&mut self, id: u32) -> bool {
        let Self { rune, organiser, .. } = self;
        if !rune.shelf.takes_back() {
            return false;
        }
        rune.keep(organiser);
        let done = organiser.restore_of_rune(id);
        rune.shelf.load(organiser);
        if let Some(p) = rune.shelf.get_mut(id) {
            // It does not start because it was fetched out of the trash.
            p.take_wakes(organiser.utc());
            if core::mem::take(&mut p.waits) {
                // The owner did not want it then, and does now.
                rune.shelf.keep(organiser, id);
            }
        }
        done
    }

    /// Whether a code that was typed waits to be compared, and may be: use
    /// this and not the keeper's own.
    #[must_use]
    pub fn code_waits(&self) -> bool {
        self.keeper.waits() && !self.has_stranger()
    }

    /// Something of a foreign program runs, also without a screen: what
    /// belongs to the owner alone stays closed.
    pub(crate) fn has_stranger(&self) -> bool {
        self.rune.bench.session.origin() == Some(Origin::Foreign)
    }

    /// A code was typed: the `wake` of a foreign program ends soon, and then
    /// the code is compared.
    pub(crate) fn hurry_wake(&mut self) {
        self.rune.hurry = self.rune.waking.is_some() && self.has_stranger();
    }

    /// The `wake` of a program runs: do not sleep yet.
    #[must_use]
    pub fn is_waking(&self) -> bool {
        self.rune.waking.is_some()
    }

    /// What a program wants of the board, the oldest first.
    pub fn take_order(&mut self) -> Option<Order> {
        take_first(&mut self.rune.side.orders)
    }

    /// The bytes of a file for [`Order::Play`], 33 KB at the most. `None` if
    /// it is gone.
    pub fn sound<T>(&self, program: u32, name: &str, f: impl FnOnce(&[u8]) -> T) -> Option<T> {
        Shelf::read(&self.organiser, self.rune.shelf.file(program, name)?, f)
    }

    /// Why an app is not taken, for [`Notice::Refused`](hand_apps::Notice::Refused):
    /// somebody else gave it the name of one of ours, or one that deceives.
    #[must_use]
    pub fn refuses(&self, new: &Arrival<'_>) -> Option<&'static str> {
        new.from.and_then(|_| hand_apps::name_trouble(new.name, self.words))
    }

    /// Takes an app in. `None` if there is no room for it, or if it
    /// [has a wrong name](Self::refuses). One of the owner's own replaces the
    /// one before at once, and has its number; one from somebody else waits for
    /// [`Programs::keep_parcel`].
    pub fn receive_program(&mut self, new: &Arrival<'_>) -> Option<u32> {
        if self.refuses(new).is_some() {
            return None;
        }
        let mut p = Project::new(new.name);
        (p.head.icon, p.head.category, p.uses) = (new.icon, new.category, new.uses);
        p.head.foreign = new.from.is_some();
        p.waits = new.from.is_some();
        p.origin = new.from.map(|(from, way)| {
            let by = (from.into(), way.into(), self.organiser.utc());
            Source { by, changed: false, taken: 0 }
        });
        (p.package, p.author) = (new.package.into(), new.author);
        p.list_uses();
        if new.from.is_none()
            && let Some((id, _)) = self.rune.shelf.former(&p)
        {
            return self.renew(id, &p, true, None, new.source).then_some(id);
        }
        // Mail programs add returns, and one alone would hide a line's start.
        self.rune.shelf.add(&mut self.organiser, p, new.source.split('\r'))
    }

    /// Program `id` gets the text, the picture and the permissions of `new`;
    /// name, category, place and data stay as the owner has them, and the text
    /// that it had becomes a version. The new text is that of `from`, or
    /// `source`.
    fn renew(&mut self, id: u32, new: &Project, keep: bool, from: Option<&Part>, source: &str) -> bool {
        let Self { rune, organiser, .. } = self;
        if !rune.keep(organiser) || !rune.shelf.set_aside(organiser, id, 0) {
            return false;
        }
        let done = match from {
            Some(from) => rune.shelf.copy(organiser, from, What::Text, id),
            None => source.len() <= LONGEST && rune.shelf.put_text(organiser, id, [source].into_iter()),
        };
        if !done {
            return false;
        }
        if rune.open == id {
            rune.open = 0;
        }
        let now = organiser.utc();
        self.alter(id, |p| {
            p.head.icon = new.head.icon.or(p.head.icon);
            // The launcher starts the new text, which has not run yet.
            (p.changed, p.head.standing, p.good) = (now, Standing::New, 0);
            p.renew_uses(new.uses, keep);
            p.origin = new.origin;
            // The new text has not been started by the owner yet, so nothing
            // starts it before they do.
            p.bells.iter_mut().for_each(|b| _ = b.take_if(|b| b.wake || !keep));
        });
        if self.rune.running().0 == id && !self.rune.bench.is_free() {
            // It may still save something, which is for the new one too.
            (self.rune.outdated, self.rune.before) = (true, None);
            self.close_program();
        }
        true
    }

    /// As the lists show it.
    fn shown(&self, p: &Project) -> Program {
        Program { changed: self.organiser.moment_at(p.changed), ..p.head }
    }

    /// Changes a program and stores that at once.
    fn alter(&mut self, id: u32, f: impl FnOnce(&mut Project)) {
        if let Some(p) = self.rune.shelf.get_mut(id) {
            f(p);
            self.rune.shelf.keep(&mut self.organiser, id);
        }
    }

    /// Starts it now, or as soon as what runs has ended.
    fn start(&mut self, next: Next) -> bool {
        // A `wake` gets a moment to end by itself; it sets the next one.
        if self.rune.waking.is_none() {
            self.close_program();
        }
        let (Next::Run(id, _) | Next::Line(id, _) | Next::Wake(id)) = next;
        // What nobody has decided on yet does not run, whoever asks.
        if self.rune.shelf.get(id).is_none_or(|p| p.waits) {
            return false;
        }
        if !self.rune.bench.is_free() {
            self.rune.next = Some(next);
            return true;
        }
        let (desk, around) = self.desk();
        desk.begin(around, next)
    }
}

impl<F: NorFlash, R: Rest> Programs for Joined<'_, F, R> {
    fn programs(&self) -> usize {
        self.rune.shelf.all().filter(|p| !p.waits).count()
    }
    fn program(&self, i: usize) -> Option<Program> {
        self.rune.shelf.nth(i).map(|p| self.shown(p))
    }
    fn program_by(&self, id: u32) -> Option<Program> {
        self.rune.shelf.get(id).map(|p| self.shown(p))
    }
    fn title_of(&mut self, id: u32) -> Option<Str<24>> {
        self.rune.save(&mut self.organiser);
        let part = self.rune.text(id)?;
        Shelf::read(&self.organiser, &part, |b| Some(title_in(core::str::from_utf8(b).ok()?)?.into())).flatten()
    }
    fn create_program(&mut self, name: &str, source: &str) -> Option<u32> {
        let mut p = Project::new(name);
        p.head.foreign = false;
        self.rune.shelf.add(&mut self.organiser, p, [source].into_iter())
    }
    fn take_sample(&mut self, i: usize) -> Option<u32> {
        let sample = hand_samples::SAMPLES.get(i)?;
        let Self { rune, organiser, reader, words, .. } = self;
        let text = sample.text(reader.room()?)?;
        let p = package::read_folder(sample.head.as_bytes(), Some(sample.icon), text.as_bytes()).ok()?;
        let m = &p.manifest;
        // A second one has a number, as a duplicate has.
        let named = |name: &str| rune.shelf.all().any(|p| p.head.name == name);
        let mut name: Str<24> = m.name.as_str().into();
        for n in 2..=9 {
            if !named(&name) {
                break;
            }
            name = text!("{} {n}", m.name.as_str());
        }
        let category = words.categories.iter().position(|c| *c == m.category.as_str()).unwrap_or(3) as u8;
        let mut new = Project { uses: m.uses, ..Project::new(&name) };
        new.head = Program { foreign: false, in_launcher: true, icon: p.icon, category, ..new.head };
        new.list_uses();
        rune.shelf.add(organiser, new, [text].into_iter())
    }
    fn duplicate_program(&mut self, id: u32) -> Option<u32> {
        let Self { rune, organiser, .. } = self;
        rune.save(organiser);
        // A copy of a foreign program is as foreign, and nothing was allowed
        // to it yet.
        let old = *rune.shelf.get(id)?;
        let mut p =
            Project { uses: old.uses, origin: old.origin, ..Project::new(&text!("{} 2", old.head.name) as &Str<24>) };
        p.head = Program { in_launcher: false, standing: Standing::New, name: p.head.name, ..old.head };
        p.list_uses();
        let from = rune.text(id)?;
        // First its head, then its text: both do not fit into memory at once.
        let new = rune.shelf.add_head(organiser, p, from.len as usize)?;
        if !rune.shelf.copy(organiser, &from, What::Text, new) {
            rune.shelf.remove(organiser, new);
            return None;
        }
        Some(new)
    }
    fn trash_program(&mut self, id: u32) {
        // Also one of its alarms that was only put off.
        if let Some(p) = self.program_by(id) {
            self.forget_snoozed(&p.name);
        }
        let Self { rune, organiser, .. } = self;
        rune.keep(organiser);
        if !rune.shelf.trash(organiser, id) {
            return;
        }
        if rune.open == id {
            rune.open = 0;
        }
        if rune.side.state_of == id {
            rune.side.state_of = 0;
        }
        if self.rune.running() == (id, true) {
            self.rune.bench.session.close(self.rune.ms);
        }
        if self.rune.bench.progress().0 == id || matches!(self.rune.next, Some(Next::Run(n, _)) if n == id) {
            self.close_program();
        }
    }
    fn restore_program(&mut self, id: u32) -> bool {
        self.bring_back_program(id)
    }
    fn dress_program(&mut self, id: u32, name: &str, icon: Option<Icon>, category: u8) {
        self.alter(id, |p| (p.head.name, p.head.icon, p.head.category) = (name.into(), icon, category));
    }
    fn set_in_launcher(&mut self, id: u32, on: bool) {
        if on && self.rune.bench.progress().0 == id {
            self.rune.prove(&mut self.organiser);
        }
        self.alter(id, |p| p.head.in_launcher = on);
    }
    fn adopt_program(&mut self, id: u32) {
        if self.rune.shelf.get(id).is_none_or(|p| p.waits) {
            return;
        }
        // From now on it is nobody else's, and no newer one takes its place.
        // Where it came from is still known.
        let now = self.organiser.utc();
        self.alter(id, |p| {
            (p.head.foreign, p.package, p.author) = (false, Str::new(), None);
            if let Some(o) = &mut p.origin {
                o.taken = now;
            }
        });
    }
    fn came(&self, id: u32) -> Option<Came> {
        let Source { by: (from, way, at), changed, taken } = self.rune.shelf.get(id)?.origin?;
        let moment = |at| self.organiser.moment_at(at);
        Some(Came { from, way, at: moment(at), changed, taken: (taken != 0).then(|| moment(taken)) })
    }

    fn version_of(&self, id: u32, i: usize) -> Option<(Moment, u32)> {
        self.rune.shelf.version(id, i).map(|v| (self.organiser.moment_at(v.at), v.lines))
    }
    fn restore_version(&mut self, id: u32, i: usize) {
        let Self { rune, organiser, .. } = self;
        let Some(version) = rune.shelf.version(id, i).copied() else { return };
        // The text that goes becomes a version, or it would be lost.
        if !rune.save(organiser) || !rune.shelf.set_aside(organiser, id, version.id) {
            return;
        }
        if rune.shelf.copy(organiser, &version, What::Text, id) {
            if rune.open == id {
                rune.open = 0;
            }
            let now = organiser.utc();
            self.alter(id, |p| (p.changed, p.head.standing) = (now, Standing::Changed));
            self.rune.compare(id);
            self.rune.shelf.note_change(id);
        }
    }
    fn access(&self, id: u32, i: usize) -> Option<Access> {
        self.rune.shelf.get(id)?.shown().nth(i).map(|a| *a.1)
    }
    fn set_access(&mut self, id: u32, i: usize, on: bool) {
        let mut changed = 0;
        self.alter(id, |p| {
            let place = p.shown().nth(i).map(|a| a.0);
            if let Some(a) = place.and_then(|i| p.rows.get_mut(i)?.as_mut()).filter(|a| !a.is_any_host()) {
                a.allowed = Some(on);
                changed = place.map_or(0, |i| 1 << i);
            }
        });
        if self.rune.reads == id {
            self.rune.side.not_now &= !changed;
        }
    }
    fn clear_data(&mut self, id: u32) {
        let Self { rune, organiser, .. } = self;
        if rune.side.state_of == id {
            (rune.side.state_len, rune.side.state_since) = (0, None);
        }
        rune.shelf.clear_data(organiser, id);
        if self.rune.running().0 == id && !self.rune.bench.is_free() {
            // It still has the old data, and would save it again.
            self.rune.side.cleared = true;
            self.close_program();
        }
    }
    fn needs(&self, id: u32) -> Takes {
        self.rune.shelf.takes(id)
    }
    fn parcel(&self) -> Option<Parcel> {
        let last = self.rune.shelf.all().filter(|p| p.waits).max_by_key(|p| p.head.id)?;
        let (from, way, at) = last.origin?.by;
        let former = self.rune.shelf.former(last).map(|(id, proven)| Former { id, proven });
        let bytes = self.rune.text(last.head.id).map_or(0, |p| p.len);
        let at = self.organiser.moment_at(at);
        Some(Parcel { id: last.head.id, from, way, at, bytes, file: last.is_visitor(), former })
    }
    fn open_app_file(&mut self, i: usize) -> bool {
        let Some(row) = self.folder.file(i).filter(|r| !r.folder) else { return false };
        let Some((folder, index)) = self.folder.place(i) else { return false };
        let errand = Errand::Take { folder: folder.into(), index, name: row.name };
        self.drop_visitors();
        (self.rune.courier.errand, self.rune.courier.state) = (Some(errand), Arriving::Reading);
        true
    }
    fn arriving(&self) -> Arriving {
        self.rune.courier.state
    }
    fn save_app_file(&mut self, id: u32) -> bool {
        let ready = self.folder.has_card() && self.rune.courier.errand.is_none();
        if ready {
            self.rune.courier.errand = Some(Errand::Give(id));
        }
        ready
    }
    fn keep_parcel(&mut self, keep: bool) -> bool {
        let Some(parcel) = self.parcel() else { return false };
        let id = parcel.id;
        if keep && let Some(f) = parcel.former {
            // If the power goes in between, the owner is asked once more.
            let (Some(new), Some(text)) = (self.rune.shelf.get(id).copied(), self.rune.text(id)) else { return false };
            if !self.renew(f.id, &new, f.proven, Some(&text), "") {
                return false;
            }
            self.rune.shelf.remove(&mut self.organiser, id);
            return true;
        }
        if !keep && parcel.file {
            self.drop_visitors();
            return true;
        }
        // The editor gives up what was typed into it: this is what came.
        if self.rune.open == id {
            self.rune.open = 0;
        }
        if keep {
            self.alter(id, |p| p.waits = false);
        } else {
            // As it is: if the power went between two steps, it would have been kept.
            self.trash_program(id);
        }
        true
    }

    fn edit_program(&mut self, id: u32) -> bool {
        let Self { rune, organiser, .. } = self;
        if rune.open == id {
            return id != 0;
        }
        // What is not stored must not be forgotten either.
        let Some(part) = rune.save(organiser).then(|| rune.text(id)).flatten() else { return false };
        let shop = &mut rune.bench.shop;
        rune.open = 0;
        shop.ed.clear();
        let done = Shelf::read(organiser, &part, |b| core::str::from_utf8(b).is_ok_and(|t| shop.ed.load(t).is_ok()));
        if done != Some(true) {
            return false;
        }
        shop.opened();
        (rune.open, rune.stored) = (id, shop.ed.revision());
        true
    }
    fn reference(&self) -> Reference<'static> {
        self.rune.bench.shop.book()
    }
    fn workshop(&mut self, f: &mut dyn FnMut(&mut Workshop<'static>)) {
        f(&mut self.rune.bench.shop);
        self.rune.notice(self.organiser.utc());
    }

    fn run_program(&mut self, id: u32, edited: bool) -> bool {
        self.start(Next::Run(id, edited))
    }
    fn close_program(&mut self) {
        let d = &mut self.rune;
        d.next = None;
        if !d.bench.is_free() && d.waking.is_none() {
            d.bench.session.close(d.ms);
        }
        self.pump();
    }
    fn progress(&self) -> (u32, RunState) {
        match self.rune.next {
            Some(Next::Run(id, _)) => (id, RunState::Starting),
            _ => self.rune.bench.progress(),
        }
    }
    fn stage(&mut self, f: Play<'_>) {
        let (desk, around) = self.desk();
        let ((id, wakes), map) = (desk.running(), around.map);
        let Desk { bench, shelf, side, reads, ms, .. } = desk;
        let mut hand = Hand { around, shelf, side, report: &mut bench.report, id, reads: *reads, ms: *ms, wakes };
        f(&mut bench.session, &mut bench.view, &mut hand, &mut MapForRune(map));
        self.pump();
    }
    fn report(&self) -> Option<&Report> {
        Some(&self.rune.bench.report)
    }
    fn clear_output(&mut self) {
        self.rune.bench.report.clear();
    }
    fn work_out(&mut self, id: u32, line: &str) -> bool {
        self.start(Next::Line(id, line.into()))
    }

    fn stranger_runs(&self) -> bool {
        // A `wake` has nothing on the screen that could look like ours.
        self.rune.waking.is_none() && self.has_stranger()
    }
    fn share_clip(&mut self, text: Option<&str>) {
        let side = &mut self.rune.side;
        side.clip.wipe();
        side.clip.push_str(text.unwrap_or(""));
    }
    fn clip_news(&mut self, f: &mut dyn FnMut(Option<&str>)) {
        let side = &mut self.rune.side;
        match side.clip_news.take() {
            Some(ClipNews::Copied) => f(Some(&side.clip)),
            Some(ClipNews::Wipe) => f(None),
            None => {}
        }
    }
    fn cover_program(&mut self, covered: bool) {
        if covered {
            self.rune.prove(&mut self.organiser);
        }
        self.rune.covered = covered;
    }
    fn banner_news(&mut self) -> Option<(u32, Str<64>)> {
        let (id, text) = take_first(&mut self.rune.side.banners)?;
        self.rune.shelf.get(id).map(|_| (id, text))
    }
    fn alarm_news(&mut self) -> bool {
        core::mem::take(&mut self.rune.side.alarm_news)
    }
    fn way_news(&mut self) -> Option<(Id, u32)> {
        self.rune.side.way.take()
    }

    fn app_ask(&self) -> Option<(u32, AppAsk)> {
        self.current_ask()
    }
    fn ask_text(&mut self) -> Option<&mut dyn TextBuf> {
        self.message_text()
    }
    fn give(&mut self, what: Give<'_>) {
        self.give_to_ask(what);
    }
    fn show_ask(&mut self, top: Option<Id>, sheet: Option<Id>) {
        self.watch_ask(top, sheet);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sizes_in_the_table_are_right() {
        // The device's pointers are shorter.
        let kb = [size_of::<Memory>(), size_of::<Desk>()].map(|b| b.div_ceil(1024));
        assert!(kb[0] <= 506 && kb[1] <= 216, "{kb:?}");
    }
}

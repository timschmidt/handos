//! Programs in Rune: their projects in the organiser's store, the desk at
//! which they are written, and what answers the one that runs.
//!
//! **What is stored when.** What the owner decides, such as a permission or
//! a place in the launcher, is stored before the call returns. The text goes
//! to flash one second after the first change, the state of a running app
//! once it rests, and both before anything else starts; a power cut loses no
//! more than that.
//!
//! **What the launcher starts.** Each text that ran to a good end is kept as
//! a version. The launcher starts the last of these, and the editor the text
//! as it is now, so that an app that one works on stays usable.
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

mod hand;
mod shelf;

use crate::joined::Joined;
use crate::organiser::Organiser;
use core::cell::Cell;
use core::sync::atomic::AtomicU32;
use embedded_storage_async::nor_flash::NorFlash;
use hand::{Around, Hand, Wish};
use hand_apps::MapForRune;
use hand_apps::bench::{self, Bench, Start};
use hand_apps::services::*;
use hand_apps::workshop::title_in;
use hand_rune_abi::calls::Permissions;
use hand_rune_abi::host::{Origin, Phase};
use hand_rune_abi::msg::{SOURCE_MAX, STATE_MAX, Trouble};
use hand_ui::tools::TEXT_ROOM;
use hand_ui::{Str, text};
use shelf::{LONGEST, Part, Project, Shelf, What, hash};

/// Typed text goes to flash so long after the first change.
const SAVE_AFTER_MS: u64 = 1000;
/// If that fails, the next try is so much later.
const RETRY_AFTER_MS: u64 = 10_000;
/// A state is stored once it has not changed for so long, or after the
/// second time at the latest: a game changes its own all the time.
const STATE_RESTS_MS: u64 = 1500;
const STATE_WAITS_MS: u64 = 10_000;
/// Answers that programs can wait for at once.
const LATER: usize = 16;

const _: () = assert!(SOURCE_MAX <= LONGEST && STATE_MAX <= LONGEST);

/// The large memory of the desk, for PSRAM.
pub struct Memory {
    bench: bench::Memory,
    state: [u8; STATE_MAX],
}

impl Memory {
    #[must_use]
    pub const fn new() -> Self {
        Self { bench: bench::Memory::new(), state: [0; STATE_MAX] }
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
    /// What programs may read. A copied password is never here.
    clip: Str<TEXT_ROOM>,
    /// The shell has to take over what a program copied, or to wipe its own.
    clip_news: Option<ClipNews>,
    /// Rows of the program's list that were used since the last look.
    used: Cell<u32>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum ClipNews {
    Copied,
    Wipe,
}

impl Side {
    fn set_state(&mut self, id: u32, state: &[u8], ms: u64) {
        let Some(to) = self.state.get_mut(..state.len()) else { return };
        to.copy_from_slice(state);
        (self.state_len, self.state_of) = (state.len(), id);
        self.state_since = Some((self.state_since.map_or(ms, |s| s.0), ms));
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

/// See the [module's](self) description. Some 160 KB, for PSRAM as well.
pub struct Desk {
    bench: Bench,
    ring: &'static [AtomicU32],
    shelf: Shelf,
    side: Side,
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
    /// The program that Undo brings back.
    trashed: u32,
    ms: u64,
    /// Something changed that no [`Joined::poll_rune`] has told yet: a
    /// drawing pass takes messages too.
    news: bool,
}

impl Desk {
    /// `None` cannot happen with a [`Memory`] as it is made here.
    pub fn new(m: &'static mut Memory) -> Option<Self> {
        let (bench, ring) = Bench::new(&mut m.bench)?;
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
                clip: Str::new(),
                clip_news: None,
                used: Cell::new(0),
            },
            open: 0,
            stored: 0,
            since: None,
            next: None,
            reads: 0,
            ran: 0,
            opened: false,
            trashed: 0,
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

    /// Stores what was typed, and heads that have changed. False if that is
    /// not possible now.
    fn save<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>) -> bool {
        self.notice(org.utc());
        let mut done = true;
        let ed = &self.bench.shop.ed;
        if self.open != 0 && ed.revision() != self.stored && self.shelf.get(self.open).is_some() {
            done = self.shelf.put_text(org, self.open, ed.text().parts(0..ed.text().len()).into_iter());
            if done {
                self.stored = ed.revision();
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
        let (Some(_), id) = (self.side.state_since, self.side.state_of) else { return true };
        self.side.state_since = None;
        if self.shelf.get(id).is_none() {
            return true;
        }
        let old = self.shelf.of(id, What::State).next().map_or(0, |p| p.id);
        let state = self.side.state.get(..self.side.state_len).unwrap_or(&[]);
        let part = Part { id: old, len: state.len() as u32, at: org.utc(), ..Part::new(What::State, id) };
        let done = self.shelf.put(org, &part, |w| _ = w.raw(state)).is_some();
        if !done {
            self.side.state_since = Some((self.ms, self.ms + RETRY_AFTER_MS));
        }
        done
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

    /// Reads the projects. Once at the start.
    pub(crate) fn load<F: NorFlash>(&mut self, org: &mut Organiser<'_, F>) {
        self.shelf.load(org);
    }

    pub(crate) fn set_time(&mut self, ms: u64) {
        self.ms = ms;
    }

    /// Lets the program's messages in, and writes down how a start ended.
    fn pump<F: NorFlash, R: System>(&mut self, mut a: Around<'_, '_, F, R>) {
        let was = self.bench.progress();
        // What waits starts one round after the end of what ran: a Rune that
        // is dead can be replaced in between.
        let free = self.bench.is_free();
        let Self { bench, shelf, side, reads, ms, .. } = self;
        let mut seen = bench.poll(*ms, &mut |report, go| {
            let id = was.0;
            go(&mut Hand { around: a.lend(), shelf, side, report, id, reads: *reads, ms: *ms });
        });
        let gps = a.rest.radio(Radio::Gps).on == Some(true);
        for slot in &mut side.later {
            if let Some((number, wish)) = *slot
                && let Some(answer) = wish.answer(a.map, gps, *ms)
                && bench.session.answer(number, answer)
            {
                *slot = None;
            }
        }
        let today = a.organiser.moment_at(a.organiser.utc()).day;
        let used = side.used.take();
        if let Some(p) = shelf.get_mut(*reads).filter(|_| used != 0) {
            for (_, row) in p.rows.iter_mut().enumerate().filter(|r| used >> r.0 & 1 != 0) {
                if let Some(r) = row.as_mut().filter(|r| r.used != Some(today)) {
                    (r.used, p.dirty) = (Some(today), true);
                }
            }
        }
        let now = self.bench.progress();
        if was != now {
            self.judge(a.organiser, now);
            seen = true;
        }
        self.news |= seen;
        if let Some(n) = self.next.filter(|_| free && self.bench.is_free()) {
            self.begin(a, n);
        }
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
        self.opened |= state == RunState::Open;
        if let (Some(s), Some(p)) = (standing.filter(|_| present), self.shelf.get_mut(id))
            && p.head.standing != s
        {
            (p.head.standing, p.dirty) = (s, true);
        }
        let ended = matches!(state, RunState::Ended | RunState::Failed);
        if state == RunState::Ended && (self.opened || standing.is_some()) {
            let good = self.shelf.keep_version(org, id, self.bench.source());
            if let (Some(good), Some(p)) = (good, self.shelf.get_mut(id))
                && p.good != good
            {
                (p.good, p.dirty) = (good, true);
            }
        }
        if ended {
            self.keep(org);
        }
    }

    /// Starts what was asked for, once nothing else runs.
    fn begin<F: NorFlash, R: System>(&mut self, mut a: Around<'_, '_, F, R>, next: Next) -> bool {
        self.next = None;
        let (Next::Run(id, _) | Next::Line(id, _)) = next;
        let edited = !matches!(next, Next::Run(_, false));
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
            line: if let Next::Line(_, l) = &next { Some(l) } else { None },
        };
        let id = if start.line.is_some() { 0 } else { id };
        let Self { bench, shelf, side, reads, ms, .. } = self;
        let started = bench.start(&start, &mut |report, go| {
            go(&mut Hand { around: a.lend(), shelf, side, report, id, reads: *reads, ms: *ms });
        });
        self.side.state = state;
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
}

impl<'m, F: NorFlash, R: System> Joined<'m, F, R> {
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
        let id = desk.bench.progress().0;
        let Desk { bench, shelf, side, reads, ms, .. } = desk;
        bench.bury(&mut |report, go| {
            go(&mut Hand { around: a.lend(), shelf, side, report, id, reads: *reads, ms: *ms });
        });
        desk.news = true;
        self.pump();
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

    /// Whether a code that was typed waits to be compared, and may be: use
    /// this and not the keeper's own.
    #[must_use]
    pub fn code_waits(&self) -> bool {
        self.keeper.waits() && !self.stranger_runs()
    }

    /// Takes an app in. `None` if there is no room for it.
    pub fn receive_program(&mut self, new: &Arrival<'_>) -> Option<u32> {
        let mut p = Project::new(new.name);
        (p.head.icon, p.head.category, p.uses) = (new.icon, new.category, new.uses);
        p.head.foreign = new.from.is_some();
        p.sender = new.from.map(|(from, way)| (from.into(), way.into(), self.organiser.utc()));
        p.list_uses();
        self.rune.shelf.add(&mut self.organiser, p, [new.source].into_iter())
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
        self.close_program();
        let (Next::Run(id, _) | Next::Line(id, _)) = next;
        if self.rune.shelf.get(id).is_none() {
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

impl<F: NorFlash, R: System> Programs for Joined<'_, F, R> {
    fn programs(&self) -> usize {
        self.rune.shelf.all().filter(|p| p.sender.is_none()).count()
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
    fn duplicate_program(&mut self, id: u32) -> Option<u32> {
        let Self { rune, organiser, .. } = self;
        rune.save(organiser);
        // A copy of a foreign program is as foreign, and nothing was allowed
        // to it yet.
        let old = *rune.shelf.get(id)?;
        let mut p = Project { uses: old.uses, ..Project::new(&text!("{} 2", old.head.name) as &Str<24>) };
        p.head = Program { in_launcher: false, standing: Standing::New, name: p.head.name, ..old.head };
        p.list_uses();
        let from = rune.text(id)?;
        // First an empty one, then its text: both do not fit into memory at
        // once.
        let new = rune.shelf.add(organiser, p, [""].into_iter())?;
        if !rune.shelf.copy(organiser, &from, What::Text, new) {
            rune.shelf.remove(organiser, new);
            return None;
        }
        Some(new)
    }
    fn trash_program(&mut self, id: u32) {
        let Self { rune, organiser, .. } = self;
        rune.keep(organiser);
        if !rune.shelf.trash(organiser, id) {
            return;
        }
        rune.trashed = id;
        if rune.open == id {
            rune.open = 0;
        }
        if rune.side.state_of == id {
            rune.side.state_of = 0;
        }
        if self.rune.bench.progress().0 == id || matches!(self.rune.next, Some(Next::Run(n, _)) if n == id) {
            self.close_program();
        }
    }
    fn restore_program(&mut self) {
        let Self { rune, organiser, .. } = self;
        let id = core::mem::take(&mut rune.trashed);
        if id != 0 {
            rune.keep(organiser);
            organiser.restore_of_rune(id);
            rune.shelf.load(organiser);
        }
    }
    fn dress_program(&mut self, id: u32, name: &str, icon: Option<Icon>, category: u8) {
        self.alter(id, |p| (p.head.name, p.head.icon, p.head.category) = (name.into(), icon, category));
    }
    fn set_in_launcher(&mut self, id: u32, on: bool) {
        self.alter(id, |p| p.head.in_launcher = on);
    }
    fn adopt_program(&mut self, id: u32) {
        self.alter(id, |p| p.head.foreign = false);
    }

    fn version_of(&self, id: u32, i: usize) -> Option<(Moment, u32)> {
        self.rune.shelf.version(id, i).map(|v| (self.organiser.moment_at(v.at), v.lines))
    }
    fn restore_version(&mut self, id: u32, i: usize) {
        let Self { rune, organiser, .. } = self;
        let Some(version) = rune.shelf.version(id, i).copied() else { return };
        // The text that goes becomes a version, or it would be lost.
        let Some(text) = rune.save(organiser).then(|| rune.text(id)).flatten() else { return };
        let known = rune.shelf.of(id, What::Version).any(|v| v.hash == text.hash);
        if !known
            && (!rune.shelf.make_place(organiser, id, version.id)
                || !rune.shelf.copy(organiser, &text, What::Version, id))
        {
            return;
        }
        if rune.shelf.copy(organiser, &version, What::Text, id) {
            if rune.open == id {
                rune.open = 0;
            }
            let now = organiser.utc();
            self.alter(id, |p| (p.changed, p.head.standing) = (now, Standing::Changed));
        }
    }
    fn access(&self, id: u32, i: usize) -> Option<Access> {
        self.rune.shelf.get(id)?.shown().nth(i).map(|a| *a.1)
    }
    fn set_access(&mut self, id: u32, i: usize, on: bool) {
        self.alter(id, |p| {
            let place = p.shown().nth(i).map(|a| a.0);
            if let Some(a) = place.and_then(|i| p.rows.get_mut(i)?.as_mut()) {
                a.allowed = Some(on);
            }
        });
    }
    fn needs(&self, id: u32) -> Takes {
        self.rune.shelf.takes(id)
    }
    fn parcel(&self) -> Option<Parcel> {
        let last = self.rune.shelf.all().filter(|p| p.sender.is_some()).max_by_key(|p| p.head.id)?;
        let (from, way, at) = last.sender?;
        Some(Parcel { id: last.head.id, from, way, at: self.organiser.moment_at(at) })
    }
    fn keep_parcel(&mut self, keep: bool) {
        let Some(id) = self.parcel().map(|p| p.id) else { return };
        // One that comes back out of the trash was decided on.
        self.alter(id, |p| p.sender = None);
        if !keep {
            self.trash_program(id);
        }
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
        if !d.bench.is_free() {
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
        let (id, map) = (desk.bench.progress().0, around.map);
        let Desk { bench, shelf, side, reads, ms, .. } = desk;
        let mut hand = Hand { around, shelf, side, report: &mut bench.report, id, reads: *reads, ms: *ms };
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
        self.rune.bench.session.origin() == Some(Origin::Foreign)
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sizes_in_the_table_are_right() {
        // The device's pointers are shorter.
        assert!(size_of::<Memory>() <= 494 << 10 && size_of::<Desk>() <= 161 << 10);
    }
}

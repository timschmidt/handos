//! The desk for programs: the editor, the running app and what it reported,
//! in one block of memory. The device lends it from its large memory, a PC
//! from its heap:
//!
//! ```text
//! let (bench, ring) = Bench::new(Box::leak(Box::new(Memory::new())))?;
//! ```

use crate::services::RunState;
use crate::workshop::{ENTRIES, FLAWS, Flaw, Room, WORDS, Workshop};
use core::sync::atomic::AtomicU32;
use hand_edit::{Entry, Line};
use hand_reference::Reference;
use hand_rune_abi::calls::Permissions;
use hand_rune_abi::host::{BUFFER, Origin, Phase, Services, Session, usual};
use hand_rune_abi::link::{Link, words};
use hand_rune_abi::msg::{Compiled, Problem, Purpose, RING_WORDS, Run, SOURCE_MAX, Trouble};
use hand_rune_abi::view::AppView;
use hand_ui::Str;

const LINES: usize = 2048;
const UNDO: usize = 16 * 1024;
/// Changes that a project writes out together.
const CHANGES: usize = 4 * 1024;
const RING: usize = words(RING_WORDS);
const PRINTED: usize = 128;
const TALKS: usize = 6;
const NO_RUNE: &str = "Rune itself does not answer any more";

/// Some 480 KB.
pub struct Memory {
    text: [u8; SOURCE_MAX],
    ran: [u8; SOURCE_MAX],
    lines: [Line; LINES],
    undo: [u8; UNDO],
    log: [u8; CHANGES],
    entries: [Entry<'static>; ENTRIES],
    words: [u8; WORDS],
    ring: [AtomicU32; RING],
    buffers: [[u8; BUFFER]; 3],
}

impl Memory {
    #[must_use]
    pub const fn new() -> Self {
        const NO_ENTRY: Entry<'static> = Entry { path: "", args: "", gives: "", help: "", method: false };
        Self {
            text: [0; SOURCE_MAX],
            ran: [0; SOURCE_MAX],
            lines: [Line::NEW; LINES],
            undo: [0; UNDO],
            log: [0; CHANGES],
            entries: [NO_ENTRY; ENTRIES],
            words: [0; WORDS],
            ring: [const { AtomicU32::new(0) }; RING],
            buffers: [[0; BUFFER]; 3],
        }
    }
}

impl Default for Memory {
    fn default() -> Self {
        Self::new()
    }
}

/// A line that a program printed.
#[derive(Clone, Copy, Debug, Default)]
pub struct Printed {
    /// The line of the program that printed it, from 1; 0 is unknown.
    pub line: u32,
    pub text: Str<80>,
}

/// A line of the console and its answer.
#[derive(Clone, Copy, Debug, Default)]
pub struct Talk {
    pub line: Str<96>,
    pub answer: Str<96>,
    pub wrong: bool,
}

/// How a program came to its end.
#[derive(Clone, Copy, Debug, Default)]
pub struct Failure {
    pub trouble: Trouble,
    /// From 1; 0 is unknown.
    pub line: u32,
    /// Letters before it on its line, and its own.
    pub column: u32,
    pub length: u32,
    /// In Rune's own words.
    pub text: Str<200>,
    /// "called from line 12", the nearest first.
    pub trace: Str<96>,
    /// The line before, the line itself, and the one behind.
    pub code: [Str<64>; 3],
}

/// What came from the program beside its pages. Whoever answers a program
/// passes `printed`, `problem` and `compiled` of [`Services`] on to this.
pub struct Report {
    printed: [Printed; PRINTED],
    /// The place of the first line, and how many there are.
    first: usize,
    count: usize,
    flaws: [Flaw; FLAWS],
    flaw_count: usize,
    pub failure: Option<Failure>,
    pub compiled: Option<Compiled>,
    talks: [Talk; TALKS],
    talk_count: usize,
    /// A line of the console is being worked out; this is what it was.
    asked: Option<Str<96>>,
}

impl Default for Report {
    fn default() -> Self {
        Self {
            printed: [Printed::default(); PRINTED],
            first: 0,
            count: 0,
            flaws: [Flaw::default(); FLAWS],
            flaw_count: 0,
            failure: None,
            compiled: None,
            talks: [Talk::default(); TALKS],
            talk_count: 0,
            asked: None,
        }
    }
}

impl Report {
    /// Before a program starts.
    fn begin(&mut self) {
        (self.first, self.count, self.flaw_count) = (0, 0, 0);
        (self.failure, self.compiled) = (None, None);
    }

    pub fn clear(&mut self) {
        (self.first, self.count) = (0, 0);
    }

    pub fn printed(&mut self, line: u32, text: &str) {
        if let Some(asked) = self.asked.take() {
            return self.talk(&asked, text, false);
        }
        for part in text.lines() {
            self.printed[(self.first + self.count) % PRINTED] = Printed { line, text: part.into() };
            if self.count == PRINTED {
                self.first = (self.first + 1) % PRINTED;
            } else {
                self.count += 1;
            }
        }
    }

    pub fn problem(&mut self, p: &Problem<'_>) {
        if let Some(asked) = self.asked.take() {
            return self.talk(&asked, p.text, true);
        }
        let column = p.column.saturating_sub(1);
        match p.trouble {
            Trouble::Compile | Trouble::App => {
                if let Some(slot) = self.flaws.get_mut(self.flaw_count) {
                    let (line, length) = (p.line.saturating_sub(1), p.length.max(1));
                    *slot = Flaw { line, column, length, text: p.text.into() };
                    self.flaw_count += 1;
                }
            }
            // The program runs in spite of it.
            Trouble::Warning => {}
            trouble => {
                self.failure = Some(Failure {
                    trouble,
                    line: p.line,
                    column,
                    length: p.length,
                    text: p.text.into(),
                    trace: p.trace.into(),
                    code: Default::default(),
                });
            }
        }
    }

    /// Takes the lines around the failure from the text that ran.
    fn quote(&mut self, source: &str) {
        let Some(f) = self.failure.as_mut().filter(|f| f.line > 0) else { return };
        for (i, slot) in f.code.iter_mut().enumerate() {
            let line = (f.line as usize + i).checked_sub(2);
            *slot = line.and_then(|n| source.lines().nth(n)).unwrap_or("").into();
        }
    }

    pub fn talk(&mut self, line: &str, answer: &str, wrong: bool) {
        if self.talk_count == TALKS {
            self.talks.rotate_left(1);
            self.talk_count -= 1;
        }
        self.talks[self.talk_count] = Talk { line: line.into(), answer: answer.into(), wrong };
        self.talk_count += 1;
    }

    pub fn forget_talks(&mut self) {
        self.talk_count = 0;
    }

    #[must_use]
    pub fn talks(&self) -> &[Talk] {
        self.talks.get(..self.talk_count).unwrap_or(&[])
    }

    /// Lines that were printed. Older ones make room for new ones.
    #[must_use]
    pub fn lines(&self) -> usize {
        self.count
    }

    #[must_use]
    pub fn line(&self, i: usize) -> Option<&Printed> {
        (i < self.count).then(|| &self.printed[(self.first + i) % PRINTED])
    }

    #[must_use]
    pub fn flaws(&self) -> &[Flaw] {
        self.flaws.get(..self.flaw_count).unwrap_or(&[])
    }
}

/// Puts together what answers a program, with the report for what it prints,
/// and hands it on: `|report, go| go(&mut Hand { report, .. })`.
pub type Lend<'a> = &'a mut dyn FnMut(&mut Report, &mut dyn FnMut(&mut dyn Services));

/// What a program is started with, beside its text.
pub struct Start<'a> {
    pub id: u32,
    pub name: &'a str,
    /// What it saved last; empty at the first start.
    pub state: &'a [u8],
    pub seed: u64,
    pub hours24: bool,
    /// All that it may ask for.
    pub uses: Permissions,
    pub origin: Origin,
    /// Only its `wake(s)`: there is no page, nothing of it goes to the report,
    /// and [`Bench::progress`] speaks of no program.
    pub wake: bool,
    /// Only works out this line, with the program's state as it is kept. The
    /// answer becomes a [`Talk`] of the report.
    pub line: Option<&'a str>,
}

/// See the [module's](self) description.
pub struct Bench {
    pub shop: Workshop<'static>,
    pub session: Session<'static>,
    pub view: AppView,
    pub report: Report,
    ring: &'static [AtomicU32],
    /// Rune has reported a defect of its own, and nothing was started since.
    broken: bool,
    /// The one that was started last does not write to the report.
    quiet: bool,
    ran: &'static mut [u8],
    ran_len: usize,
    /// The program that was started last.
    id: u32,
}

impl Bench {
    /// The desk, and the memory that the other side of the link joins.
    pub fn new(m: &'static mut Memory, book: Reference<'static>) -> Option<(Self, &'static [AtomicU32])> {
        let editor = hand_edit::Memory { text: &mut m.text, lines: &mut m.lines, undo: &mut m.undo, log: &mut m.log };
        let shop = Workshop::new(Room { editor, entries: &mut m.entries, words: &mut m.words }, book)?;
        let ring: &'static [AtomicU32] = &m.ring;
        let [inbox, outbox, page] = &mut m.buffers;
        let session = Session::new(Link::create(ring)?, inbox, outbox, page);
        let (view, report) = (AppView::default(), Report::default());
        Some((
            Self { shop, session, view, report, ring, broken: false, quiet: false, ran: &mut m.ran, ran_len: 0, id: 0 },
            ring,
        ))
    }

    /// The text for the next start, in as many parts as it comes.
    pub fn set_source<'s>(&mut self, parts: impl IntoIterator<Item = &'s str>) -> bool {
        self.ran_len = 0;
        for p in parts {
            let end = self.ran_len + p.len();
            let Some(to) = self.ran.get_mut(self.ran_len..end) else { return false };
            to.copy_from_slice(p.as_bytes());
            self.ran_len = end;
        }
        true
    }

    /// The same, as it is in the editor now.
    pub fn take_source(&mut self) -> bool {
        let text = self.shop.ed.text();
        self.ran_len = 0;
        for p in text.parts(0..text.len()) {
            let end = self.ran_len + p.len();
            let Some(to) = self.ran.get_mut(self.ran_len..end) else { return false };
            to.copy_from_slice(p.as_bytes());
            self.ran_len = end;
        }
        true
    }

    /// The text that ran last.
    #[must_use]
    pub fn source(&self) -> &str {
        self.ran.get(..self.ran_len).and_then(|b| core::str::from_utf8(b).ok()).unwrap_or("")
    }

    /// Whether a program can be started. If not, close the one that runs and
    /// wait.
    #[must_use]
    pub fn is_free(&self) -> bool {
        matches!(self.session.phase(), Phase::Idle | Phase::Ended | Phase::Failed)
    }

    /// Starts the text from [`Bench::set_source`]. `services` gets the report
    /// lent, because it has to write there.
    pub fn start(&mut self, s: &Start<'_>, services: Lend<'_>) -> bool {
        if !self.is_free() {
            return false;
        }
        self.broken = false;
        self.report.asked = s.line.map(Into::into);
        let quiet = s.wake && s.line.is_none();
        if s.line.is_none() && !quiet {
            self.report.begin();
        }
        let source = self.ran.get(..self.ran_len).and_then(|b| core::str::from_utf8(b).ok()).unwrap_or("");
        let purpose = match s.line {
            Some(_) => Purpose::Line,
            None if quiet => Purpose::Wake,
            None => Purpose::Open,
        };
        let line = s.line.unwrap_or("");
        let run = Run { source, state: s.state, seed: s.seed, hours24: s.hours24, line, ..usual(purpose) };
        self.quiet = quiet;
        (self.id, self.view) = (if s.line.is_some() || quiet { 0 } else { s.id }, AppView::new(s.name));
        let mut started = false;
        services(&mut self.report, &mut |v| started = self.session.start(&run, s.uses, s.origin, v).is_ok());
        started
    }

    /// Handles what Rune sent. True if something changed that can be seen.
    pub fn poll(&mut self, now: u64, services: Lend<'_>) -> bool {
        let before = self.session.phase();
        let mut seen = false;
        services(&mut self.report, &mut |v| seen = self.session.poll(v, now));
        if self.session.phase() != before && self.session.phase() == Phase::Failed && !self.quiet {
            let source = self.ran.get(..self.ran_len).and_then(|b| core::str::from_utf8(b).ok()).unwrap_or("");
            self.report.quote(source);
            self.broken |= self.report.failure.is_some_and(|f| f.trouble == Trouble::Defect);
        }
        if before != Phase::Dead && self.session.phase() == Phase::Dead && !self.quiet {
            let text = NO_RUNE.into();
            self.report.failure = Some(Failure { trouble: Trouble::Defect, text, ..Failure::default() });
        }
        seen || self.session.phase() != before
    }

    /// Rune does not answer any more, or has reported a defect of its own:
    /// it has to be replaced, with [`Bench::bury`] in between. After a defect
    /// this may also wait for the next start.
    #[must_use]
    pub fn is_dead(&self) -> bool {
        self.broken || self.session.phase() == Phase::Dead
    }

    /// A program without a report has met a defect of Rune's own.
    pub fn is_broken(&mut self) {
        self.broken = true;
    }

    /// The old Rune has ended and its memory is wiped. A new one may join the
    /// same link after this. Right also when Rune has ended without a word:
    /// a program that still ran has failed then.
    pub fn bury(&mut self, services: Lend<'_>) {
        if self.session.phase() != Phase::Dead {
            services(&mut self.report, &mut |v| self.session.give_up(v, NO_RUNE));
        }
        self.broken = false;
        // The session keeps nothing of the link but its place.
        let Some(link) = Link::create(self.ring) else { return };
        services(&mut self.report, &mut |v| self.session.buried(v, link));
    }

    /// The program that was started last, and what came of it.
    #[must_use]
    pub fn progress(&self) -> (u32, RunState) {
        let p = match self.session.phase() {
            Phase::Idle => RunState::Nothing,
            Phase::Starting => RunState::Starting,
            Phase::Slow if self.session.page().is_none() => RunState::Slow,
            // Stopped before there was anything to see: it never opened.
            Phase::Closing if self.session.page().is_none() => RunState::Starting,
            Phase::Open | Phase::Slow | Phase::Closing => RunState::Open,
            Phase::Ended => RunState::Ended,
            Phase::Failed if self.report.failure.is_none() && !self.report.flaws().is_empty() => RunState::Refused,
            Phase::Failed | Phase::Dead => RunState::Failed,
        };
        (self.id, p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_keeps_the_last_lines() {
        let mut r = Report::default();
        (0..PRINTED as u32 + 5).for_each(|i| r.printed(i, "a\nb"));
        assert_eq!((r.lines(), r.line(0).unwrap().line), (PRINTED, 69));
        assert_eq!(r.line(PRINTED - 1).unwrap().line, 132);
        assert!(r.line(PRINTED).is_none());
    }

    #[test]
    fn a_failure_quotes_the_text_that_ran() {
        let mut r = Report::default();
        let p = Problem { trouble: Trouble::Fault, line: 1, column: 1, length: 1, ..Problem::default() };
        r.problem(&p);
        r.quote("one\ntwo\n");
        assert_eq!(r.failure.unwrap().code.map(|c| c.as_str().len()), [0, 3, 3]);
    }
}

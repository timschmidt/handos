//! Runs one program after the other.
//!
//! The thread works through this circle: take messages, handle what the owner
//! did, go on with functions whose answers have come, call timers, and when
//! something changed and the last page is on the screen, call `view` and send
//! the next page. Then it sleeps until there is news.

use crate::env;
use crate::modules::{self, Set};
use crate::parts;
use crate::ui::{self, Bound, Sent, Typed, Unfit};
use crate::value::{self, Kind, Text, kind, name};
use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::string::{String, ToString};
use alloc::{format, vec, vec::Vec};
use core::cell::{Cell, RefCell};
use core::fmt::Write as _;
use core::future::Future;
use core::mem::ManuallyDrop;
use core::ops::Bound::{Excluded, Unbounded};
use core::pin::Pin;
use core::task::{Context as Cx, Poll, Waker};
use hand_rune_abi::bytes::{Reader, Writer, cut};
use hand_rune_abi::calls::{Call, Permissions};
use hand_rune_abi::host::ONLY_READS;
use hand_rune_abi::link::{Link, LinkError};
use hand_rune_abi::msg::{
    Act, CallHead, Compiled, Event, LINE_FILE, MESSAGE_MAX, Problem, Purpose, Run, STATE_MAX, Trouble, from_rune,
    to_rune,
};
use hand_rune_abi::page::{HAS_BACK, Head, WANTS_KEYS};
use hand_rune_abi::value::Item;
use rune::ast::Spanned;
use rune::compile::{CompileVisitor, Located, MetaError, MetaRef};
use rune::diagnostics::Diagnostic;
use rune::runtime::{Globals, Object, RuntimeContext, VmError, VmExecution, VmOutcome, VmResume};
use rune::sync::Arc;
use rune::{ContextError, Diagnostics, Hash, Module, Options, Source, SourceId, Sources, Unit, Value, Vm};

/// What the engine needs from where it runs.
pub trait Port {
    fn link(&self) -> Link<'_>;
    /// Milliseconds since some start.
    fn now(&self) -> u64;
    /// Milliseconds since some start that this thread had the processor. Only they count as the
    /// time of a program. Where nobody measures that, all time counts.
    fn worked(&self) -> u64 {
        self.now()
    }
    /// Seconds since 1970 in the owner's time zone.
    fn clock(&self) -> i64;
    /// Sleeps until [`Port::wake`] of the other side, at most `ms`.
    fn wait(&self, ms: u32);
    /// Tells the other side that there is news.
    fn wake(&self);
    /// Called about every 1024 instructions of a program, and every 64 times that
    /// Rune takes memory, also while compiling. It may wait there while something more urgent
    /// goes on; Rune holds no lock.
    fn give_way(&self) {}
    /// Whether [`serve`] should return when nothing runs. On the device never.
    fn is_over(&self) -> bool {
        false
    }
}

/// How programs are run.
#[derive(Clone, Copy, Debug)]
pub struct Setup {
    pub set: Set,
    /// Keeps the language between two programs, and makes it ready before the
    /// first. A program then starts sooner by the time for that, which is most
    /// of it for a small one, for the memory that `Compiled::peak` shows for an
    /// empty one.
    pub keep: bool,
    /// The stack of the thread in bytes. A program that needs more than three
    /// quarters of it ends with an error. 0 if unknown; then nothing protects it.
    pub stack: usize,
    /// Bytes that nobody has taken yet, if the memory has an end. A program
    /// never gets all of them: some pieces Rune cannot do without.
    pub room: fn() -> usize,
    /// Rune reads a program in parts of at least so many bytes, each of whole
    /// functions.
    pub part: usize,
    /// One more module, for tests.
    pub extra: Option<fn() -> Result<Module, ContextError>>,
}

impl Default for Setup {
    fn default() -> Self {
        Self { set: Set::default(), keep: false, stack: 64 * 1024, room: || usize::MAX, part: 1024, extra: None }
    }
}

/// Milliseconds that one look can count: a device that slept is not the
/// program's fault.
const LOOK_MAX: u64 = 1000;
/// Bytes that Rune may take beyond the limit for tidying up after an error, and that stay free on the device.
const RESERVE: usize = 64 * 1024;
/// How many functions may wait at the same time.
const RUNNING_MAX: usize = 8;
const EVENTS_MAX: usize = 64;
const PAGES_MAX: usize = 16;
/// So many pages back it is known what the owner saw.
const FORMER_MAX: usize = 3;
/// Calls of functions inside each other, from which on it is a mistake.
const DEEP: usize = 2000;

/// A call whose reply is wanted.
struct Slot {
    number: u32,
    reply: Option<Vec<u8>>,
    /// Who waits for it.
    waits: Option<Waker>,
}

/// What native functions share with the engine.
pub(crate) struct Shared<'a> {
    pub port: &'a dyn Port,
    pub hours24: bool,
    pub granted: Cell<Permissions>,
    /// Functions without a result that HandOS has done, a bit for each number.
    pub can: Cell<u128>,
    run: u32,
    out: RefCell<Vec<u8>>,
    inbox: RefCell<Vec<u8>>,
    number: Cell<u32>,
    replies: RefCell<Vec<Slot>>,
    /// Events, and the page on which they happened, by its number.
    events: RefCell<VecDeque<(Vec<u8>, u32)>>,
    /// Pages sent, and the last one that is on the screen.
    sent_pages: Cell<u32>,
    on_screen: Cell<u32>,
    /// Only functions that change nothing.
    only_reads: bool,
    covered: Cell<bool>,
    /// It has just come back to the front.
    returned: Cell<bool>,
    closing: Cell<bool>,
    /// What HandOS refused in a function that has no other way to say so.
    refusal: RefCell<Option<String>>,
    pages: RefCell<Vec<(Value, Option<Value>)>>,
    random: Cell<u64>,
    /// A line that is not ended yet.
    line: RefCell<String>,
    // The watchdog.
    slow_after: u32,
    stop_after: u32,
    /// Milliseconds that the program has worked since HandOS called it, and
    /// when that was last looked at.
    worked: Cell<u64>,
    looked: Cell<u64>,
    patience: Cell<u32>,
    slow: Cell<bool>,
    /// HandOS makes the language ready. That is not the work of the program.
    preparing: Cell<bool>,
    /// The first line of the function that the engine called.
    at_line: Cell<u32>,
    halted: Cell<Option<Trouble>>,
    /// The function at work, for [`last_words`].
    at_work: Cell<*const VmExecution<Vm>>,
    program: RefCell<Option<Program>>,
}

impl<'a> Shared<'a> {
    fn new(port: &'a dyn Port, run: &Run<'_>) -> Self {
        Self {
            port,
            hours24: run.hours24,
            granted: Cell::default(),
            can: Cell::new(0),
            run: run.run,
            out: RefCell::default(),
            inbox: RefCell::default(),
            number: Cell::new(0),
            replies: RefCell::default(),
            events: RefCell::default(),
            sent_pages: Cell::new(0),
            on_screen: Cell::new(0),
            only_reads: run.purpose == Purpose::Line,
            covered: Cell::new(false),
            returned: Cell::new(false),
            closing: Cell::new(false),
            refusal: RefCell::default(),
            pages: RefCell::default(),
            random: Cell::new(run.seed),
            line: RefCell::default(),
            slow_after: run.slow_after,
            stop_after: run.stop_after,
            worked: Cell::new(0),
            looked: Cell::new(port.worked()),
            patience: Cell::new(port.link().patience()),
            slow: Cell::new(false),
            preparing: Cell::new(false),
            at_line: Cell::new(0),
            halted: Cell::new(None),
            at_work: Cell::new(core::ptr::null()),
            program: RefCell::new(None),
        }
    }

    // -- the watchdog --

    /// Whether the program may go on; then the milliseconds since the last time.
    pub fn watch(&self) -> Option<u64> {
        let link = self.port.link();
        link.beat();
        let took = self.count_time(LOOK_MAX);
        let begin = self.port.now();
        self.port.give_way();
        // Only if it waited: otherwise what this look itself takes would never
        // count.
        if self.port.now() > begin {
            self.looked.set(self.port.worked());
        }
        if self.halted.get().is_some() {
            return None;
        }
        if link.stopped() == self.run {
            self.halted.set(Some(Trouble::Stopped));
            return None;
        }
        if link.patience() != self.patience.replace(link.patience()) {
            self.worked.set(0);
            self.slow.set(false);
        }
        if self.preparing.get() {
            return Some(took);
        }
        let worked = self.worked.get();
        if worked >= self.stop_after.into() {
            self.halted.set(Some(Trouble::Endless));
            return None;
        }
        if worked >= self.slow_after.into() && !self.slow.replace(true) {
            // Without room, HandOS does not even take messages.
            _ = link.send(from_rune::SLOW, &[&self.run.to_le_bytes(), &self.at_line.get().to_le_bytes()]);
            self.port.wake();
        }
        Some(took)
    }

    /// Counts the time since the last look, or `most` of it.
    fn count_time(&self, most: u64) -> u64 {
        let now = self.port.worked();
        let took = now.saturating_sub(self.looked.replace(now));
        self.worked.set(self.worked.get() + took.min(most));
        took
    }

    /// Waits for HandOS in the middle of a function. The owner may be asked
    /// something meanwhile, so the time counts only a little.
    fn wait(&self, ms: u32) {
        self.count_time(LOOK_MAX);
        let begin = self.port.now();
        self.port.wait(ms);
        // Waiting is no work, but a program that does nothing else has to end too.
        self.worked.set(self.worked.get() + self.port.now().saturating_sub(begin).min(10));
        self.looked.set(self.port.worked());
    }

    /// Something of the program is about to run.
    fn fresh_watch(&self) {
        self.worked.set(0);
        self.looked.set(self.port.worked());
        self.slow.set(false);
        if self.halted.get().is_none() {
            env::pardon();
        }
    }

    /// The owner sees the last page.
    fn shown(&self) -> bool {
        self.on_screen.get() == self.sent_pages.get()
    }

    fn is_over(&self) -> bool {
        self.port.link().stopped() == self.run
    }

    // -- messages --

    /// Sends a message, and waits for room if there is none.
    fn post(&self, kind: u16, pieces: &[&[u8]]) -> Result<(), LinkError> {
        loop {
            match self.port.link().send(kind, pieces) {
                Err(LinkError::Full) if !self.is_over() => self.wait(20),
                done => {
                    self.port.wake();
                    return done;
                }
            }
        }
    }

    fn message(&self, kind: u16, f: impl FnOnce(&mut Writer<'_>)) -> Result<(), LinkError> {
        let mut out = self.out.borrow_mut();
        out.resize(MESSAGE_MAX, 0);
        let mut w = Writer::new(&mut out);
        f(&mut w);
        self.post(kind, &[w.done().ok_or(LinkError::TooLong)?])
    }

    /// Sends a call. Gives its number.
    pub fn send(&self, call: Call, reply: bool, args: usize, f: impl FnOnce(&mut Writer<'_>)) -> Result<u32, VmError> {
        if self.only_reads && !call.only_reads() {
            return Err(crate::api::fail(ONLY_READS));
        }
        let number = if reply {
            self.number.set(self.number.get().wrapping_add(1).max(1));
            self.number.get()
        } else {
            0
        };
        let head = CallHead { run: self.run, number, function: call as u16, args: args as u8 };
        self.message(from_rune::CALL, |w| {
            head.write(w);
            f(w);
        })
        .map_err(|_| crate::api::fail("That is too long to be sent"))?;
        if reply {
            self.replies.borrow_mut().push(Slot { number, reply: None, waits: None });
        }
        Ok(number)
    }

    /// A call without a result.
    pub fn tell(&self, call: Call, args: usize, f: impl FnOnce(&mut Writer<'_>)) -> Result<Value, VmError> {
        self.send(call, false, args, f)?;
        Ok(value::unit())
    }

    /// A call, and its reply. Holds up the program, and nothing else.
    pub fn ask(&self, call: Call, args: usize, f: impl FnOnce(&mut Writer<'_>)) -> Result<Vec<u8>, VmError> {
        let number = self.send(call, true, args, f)?;
        loop {
            self.receive();
            if let Some(reply) = self.take_reply(number) {
                return Ok(reply);
            }
            if self.is_over() || self.closing.get() {
                self.halted.set(Some(Trouble::Stopped));
                env::condemn();
                return Err(crate::api::fail("The app was closed"));
            }
            self.wait(100);
        }
    }

    pub fn take_reply(&self, number: u32) -> Option<Vec<u8>> {
        let mut all = self.replies.borrow_mut();
        let i = all.iter().position(|r| r.number == number && r.reply.is_some())?;
        all.swap_remove(i).reply
    }

    /// The same for something that waits. `join` looks again only at those of
    /// its futures that were woken, so the reply does that.
    pub fn poll_reply(&self, number: u32, cx: &Cx<'_>) -> Poll<Vec<u8>> {
        if let Some(reply) = self.take_reply(number) {
            return Poll::Ready(reply);
        }
        if let Some(slot) = self.replies.borrow_mut().iter_mut().find(|s| s.number == number) {
            slot.waits = Some(cx.waker().clone());
        }
        Poll::Pending
    }

    /// Sorts everything that has come. True if there was something.
    fn receive(&self) -> bool {
        if !self.port.link().has_news() {
            return false;
        }
        let mut inbox = self.inbox.borrow_mut();
        inbox.resize(MESSAGE_MAX, 0);
        let mut any = false;
        loop {
            let (kind, len) = match self.port.link().receive(&mut inbox) {
                Ok(Some(m)) => m,
                Ok(None) => return any,
                Err(LinkError::TooLong) => continue,
                Err(_) => {
                    self.closing.set(true);
                    return true;
                }
            };
            let b = &inbox[..len];
            let r = &mut Reader::new(b);
            if r.u32() != Some(self.run) {
                continue;
            }
            any = true;
            match kind {
                to_rune::EVENT => {
                    let mut events = self.events.borrow_mut();
                    if events.len() < EVENTS_MAX {
                        events.push_back((b.into(), self.on_screen.get()));
                    }
                }
                to_rune::REPLY => {
                    let number = r.u32().unwrap_or(0);
                    let mut waits = None;
                    if let Some(slot) = self.replies.borrow_mut().iter_mut().find(|s| s.number == number) {
                        slot.reply = Some(r.rest().into());
                        waits = slot.waits.take();
                    }
                    if let Some(w) = waits {
                        w.wake();
                    }
                }
                to_rune::SHOWN => self.on_screen.set(self.sent_pages.get()),
                to_rune::COVER => {
                    let on = r.bool().unwrap_or(false);
                    if self.covered.replace(on) && !on {
                        self.returned.set(true);
                    }
                }
                to_rune::CLOSE => self.closing.set(true),
                _ => {}
            }
        }
    }

    // -- for the functions --

    /// `at`: the place in the program's text, if it is known.
    pub fn print(&self, text: &str, end: bool, at: Option<usize>) {
        let mut l = self.line.borrow_mut();
        l.push_str(text);
        if end || l.len() > 1000 {
            let program = self.program.borrow();
            let before = at.and_then(|at| program.as_ref()?.texts.own.as_bytes().get(..at));
            let line = before.map_or(0, |b| b.iter().filter(|c| **c == b'\n').count() as u32 + 1);
            let line = if self.only_reads { 0 } else { line };
            _ = self.message(from_rune::PRINT, |w| _ = w.u32(self.run).u32(line).text_cut(&l, 2000));
            l.clear();
        }
    }

    /// An error that ends the handler and is shown to the owner, not one that
    /// ends the app.
    /// A line of the console: it changes and shows nothing.
    pub fn only_reads(&self) -> bool {
        self.only_reads
    }

    pub fn refuse(&self, why: &str) -> VmError {
        *self.refusal.borrow_mut() = Some(why.into());
        env::condemn();
        crate::api::fail(why)
    }

    pub fn open(&self, f: &Value, with: Option<&Value>) -> Result<Value, VmError> {
        let mut pages = self.pages.borrow_mut();
        if pages.len() >= PAGES_MAX {
            return Err(crate::api::fail(format!("{PAGES_MAX} pages lie on top of each other; use nav::back()")));
        }
        pages.push((f.clone(), with.cloned()));
        Ok(value::unit())
    }

    pub fn back(&self) -> Result<Value, VmError> {
        self.pages.borrow_mut().pop();
        Ok(value::unit())
    }

    /// By chance, both ends included. Each number is equally likely up to one
    /// part in 2^64 divided by the range.
    pub fn random(&self, from: i64, to: i64) -> i64 {
        // SplitMix64.
        let s = self.random.get().wrapping_add(0x9e37_79b9_7f4a_7c15);
        self.random.set(s);
        let z = (s ^ (s >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        let z = z ^ (z >> 31);
        let (low, high) = (from.min(to), from.max(to));
        let range = u128::from(high.wrapping_sub(low) as u64) + 1;
        low.wrapping_add(((u128::from(z) * range) >> 64) as i64)
    }

    fn problem(&self, p: &Problem<'_>) {
        // The font of the editor has no "…".
        let text = p.text.replace('…', "...");
        _ = self.message(from_rune::PROBLEM, |w| Problem { run: self.run, text: &text, ..*p }.write(w));
    }
}

/// The compiled program and its texts, to find places in it.
struct Program {
    unit: Arc<Unit>,
    file: String,
    /// Rune does not give them out again.
    texts: Texts,
}

/// What Rune has read: the parts of the program's own text, then [`HELPERS`],
/// then the owner's line.
struct Texts {
    own: String,
    /// Where the parts begin.
    starts: Vec<u32>,
    line: String,
}

impl Texts {
    fn parts(&self) -> impl Iterator<Item = &str> {
        let ends = self.starts.iter().skip(1).map(|e| *e as usize).chain([self.own.len()]);
        self.starts.iter().zip(ends).map(|(from, to)| self.own.get(*from as usize..to).unwrap_or(""))
    }

    fn is_helper(&self, source: SourceId) -> bool {
        source.into_index() == self.starts.len()
    }
}

/// What stands around the owner's line.
const LINE_HEAD: &str = "pub async fn __hand_line(s) { ";

/// Where in the text something is.
#[derive(Clone, Copy, Default)]
struct Spot {
    /// In the owner's line, not in the program.
    in_line: bool,
    line: u32,
    column: u32,
    length: u32,
}

impl Spot {
    fn new(texts: &Texts, source: SourceId, span: rune::ast::Span) -> Option<Self> {
        let i = source.into_index();
        let in_line = i == texts.starts.len() + 1;
        let (text, before, skip) = match texts.starts.get(i) {
            Some(start) => (&texts.own, *start as usize, 0),
            None if in_line => (&texts.line, 0, LINE_HEAD.len()),
            None => return None,
        };
        let from = (before + span.start.into_usize()).saturating_sub(skip);
        let to = (before + span.end.into_usize()).saturating_sub(skip).min(text.len());
        let before = text.get(..from)?;
        let line = before.bytes().filter(|b| *b == b'\n').count();
        // Letters, not bytes.
        let column = before.rsplit('\n').next().unwrap_or("").chars().count();
        // To the end of the first line, so that the editor can mark it.
        let length = text.get(from..to).unwrap_or("").lines().next().unwrap_or("").chars().count();
        Some(Self { in_line, line: line as u32 + 1, column: column as u32 + 1, length: length as u32 })
    }

    fn problem<'a>(&self, trouble: Trouble, file: &'a str, text: &'a str) -> Problem<'a> {
        let file = if self.in_line { LINE_FILE } else { file };
        let (line, column, length) = (self.line, self.column, self.length);
        Problem { trouble, line, column, length, file, text, ..Problem::default() }
    }
}

impl Program {
    /// The place of an instruction, if it is in a text of the owner.
    /// `after`: the one before it, for a place to return to.
    fn spot(&self, unit: &Unit, ip: usize, after: bool) -> Option<Spot> {
        let info = unit.debug_info()?;
        let at = if after { ip.checked_sub(1)? } else { ip };
        // What a macro makes can carry the place 0, and the first instruction
        // of a function has none; the neighbours in the same function know
        // more.
        let begin = info.functions_rev.range(..=at).next_back().map_or(0, |(ip, _)| *ip);
        let end = info.functions_rev.range((Excluded(at), Unbounded)).next().map_or(usize::MAX, |(ip, _)| *ip);
        let before = info.instructions.range(begin..=at).rev();
        let near = before.chain(info.instructions.range(at.saturating_add(1).min(end)..end)).map(|(_, i)| i);
        let inst = near.clone().take(16).find(|i| i.span.start.into_usize() > 0).or(near.clone().next())?;
        Spot::new(&self.texts, inst.source_id, inst.span)
    }

    /// The text at a place, to the end of its first line.
    fn code(&self, at: &Spot) -> &str {
        let text = if at.in_line { &self.texts.line } else { &self.texts.own };
        let line = text.lines().nth((at.line as usize).wrapping_sub(1)).unwrap_or("");
        let mut starts = line.char_indices().map(|c| c.0).chain([line.len()]);
        let from = starts.nth((at.column as usize).saturating_sub(1)).unwrap_or(line.len());
        let to = starts.nth((at.length as usize).saturating_sub(1)).unwrap_or(line.len());
        line.get(from..to).unwrap_or("")
    }

    /// The place of an error, and the lines that led to it.
    fn trace(&self, places: impl Iterator<Item = (usize, bool)>) -> (Spot, String) {
        let mut first = None;
        let mut trace = String::new();
        for s in places.filter_map(|(ip, after)| self.spot(&self.unit, ip, after)).take(9) {
            if first.is_none() {
                first = Some(s);
            } else {
                _ = match s.in_line {
                    true => writeln!(trace, "called from here"),
                    false => writeln!(trace, "called from line {}", s.line),
                };
            }
        }
        (first.unwrap_or_default(), trace)
    }
}

/// Last message of a program whose thread cannot go on, for the panic handler
/// of the device. HandOS then starts the image again.
pub fn last_words(what: &str) {
    env::shared(|s| {
        // The message buffer may be in use at this very moment.
        let mut buf = [0; 600];
        let mut w = Writer::new(&mut buf);
        let place = s.where_now(false);
        let place = place.as_ref();
        let spot = place.map_or(Spot::default(), |p| p.0);
        let p = Problem { run: s.run, ..spot.problem(Trouble::Defect, "", cut(what, 300)) };
        p.write(&mut w);
        let link = s.port.link();
        _ = w.done().map(|b| link.send(from_rune::PROBLEM, &[b]));
        _ = link.send(from_rune::ENDED, &[&s.run.to_le_bytes(), &[0]]);
        s.port.wake();
    });
}

impl Shared<'_> {
    /// The place in the program at this moment.
    /// `between`: it stopped before an instruction, not in the middle of one.
    /// Then only the next one says where it is: after a jump, what lies before
    /// that in the code is not what ran last, but whatever stands before a loop
    /// or before a function.
    fn where_now(&self, between: bool) -> Option<(Spot, String)> {
        let at = self.at_work.get();
        if at.is_null() {
            return None;
        }
        let program = self.program.try_borrow().ok()?;
        // SAFETY: `Task` sets the pointer while its function runs, and takes
        // it away before that goes. Here the function has stopped for good, by
        // a panic, so nothing changes under this look.
        let vm = unsafe { &*at }.vm();
        let frames = vm.call_frames().iter().rev().map(|f| (f.ip, true));
        let at = if between { vm.ip() } else { vm.last_ip() };
        Some(program.as_ref()?.trace(core::iter::once((at, false)).chain(frames)))
    }
}

/// A function of the program that was started and perhaps waits.
struct Task {
    /// Borrows from `exec`, so it goes first.
    resume: ManuallyDrop<Pin<Box<VmResume<'static, 'static, Vm>>>>,
    exec: *mut VmExecution<Vm>,
    /// Called by the timer of the page.
    timer: bool,
    /// The first line of the called function, or 0.
    line: u32,
}

impl Task {
    fn new(exec: VmExecution<Vm>, timer: bool, line: u32) -> Self {
        let exec = Box::into_raw(Box::new(exec));
        // SAFETY: the box is freed in `drop`, after `resume`. Nobody else
        // borrows it, but for the look of `where_now` after a panic.
        let resume = unsafe { &mut *exec }.resume();
        Self { resume: ManuallyDrop::new(Box::pin(resume)), exec, timer, line }
    }

    /// Lets it run until it ends or waits.
    fn go(&mut self, s: &Shared<'_>) -> Poll<Result<VmOutcome, VmError>> {
        s.at_line.set(self.line);
        s.at_work.set(self.exec);
        let done = self.resume.as_mut().poll(&mut Cx::from_waker(Waker::noop()));
        s.at_work.set(core::ptr::null());
        done
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        // SAFETY: made in `new` and dropped only here, the borrower first.
        unsafe {
            ManuallyDrop::drop(&mut self.resume);
            drop(Box::from_raw(self.exec));
        }
    }
}

const ENDLESS: &str = "This runs without end";

/// Why a program gets no more permits, for the owner.
fn condemned(halted: Option<Trouble>, deep: bool, full: bool) -> Option<(Trouble, &'static str)> {
    match halted {
        Some(t) => Some((t, ENDLESS)),
        None if deep => Some((Trouble::Deep, "Calls or values are nested too deeply here")),
        None if full => Some((Trouble::Memory, "The memory for this app is full")),
        None => None,
    }
}

/// How a program ended before its time. What was wrong is already told.
struct Failed;

/// The functions through which all others are called. They lie in a text of
/// their own, so that the machine that runs them is ours to look into.
const HELPERS: &str = r#"
pub async fn __hand0(f) { let r = f(); if __hand_waits(r) { r.await } else { r } }
pub async fn __hand1(f, a) { let r = f(a); if __hand_waits(r) { r.await } else { r } }
pub async fn __hand2(f, a, b) { let r = f(a, b); if __hand_waits(r) { r.await } else { r } }
pub async fn __hand3(f, a, b, c) { let r = f(a, b, c); if __hand_waits(r) { r.await } else { r } }
pub fn __hand_say(v) { format!("{v}") }
pub fn __hand_show(v) { format!("{v:?}") }
fn __hand_waits(r) { r is ::std::future::Future }
"#;

/// Collects the permissions of the functions that a program uses.
struct Uses {
    asks: Vec<(Hash, u32)>,
    found: u32,
}

impl CompileVisitor for Uses {
    fn visit_meta(&mut self, _: &dyn Located, meta: MetaRef<'_>) -> Result<(), MetaError> {
        for (hash, bits) in &self.asks {
            if *hash == meta.hash {
                self.found |= bits;
            }
        }
        Ok(())
    }
}

impl Uses {
    fn new() -> Self {
        let all = crate::api::declarations().filter_map(|(line, p)| {
            let path = crate::api::Declared::read(line).path;
            let item = rune::ItemBuf::with_crate_item(path.split("::").next()?, path.split("::").skip(1)).ok()?;
            Some((Hash::type_hash(&item), 1 << p? as u32))
        });
        Self { asks: all.collect(), found: 0 }
    }
}

struct Engine<'a> {
    s: &'a Shared<'a>,
    runtime: Arc<RuntimeContext>,
    unit: Arc<Unit>,
    /// The program's `static` items, for as long as it runs.
    globals: Globals,
    seed: u64,
    state: Value,
    view: Option<Value>,
    tasks: Vec<Task>,
    page: Vec<u8>,
    sent: Sent,
    /// The pages before, the latest first: what the owner did may be older.
    former: VecDeque<Sent>,
    /// What was typed last.
    typed: Option<Typed>,
    /// Counts the functions that have run or gone on, but for `view`.
    calls: u32,
    seen: u32,
    /// Something changed since the last page.
    stale: bool,
    /// The day, and by how many seconds the clock is ahead of [`Port::now`].
    today: (i64, i64),
    /// Since when, and last, something changed that is not saved.
    unsaved: Option<(u64, u64)>,
    saved: Vec<u8>,
    timer: Option<(u32, u64)>,
    waiting: u8,
    /// Where the function begins that ran last since the state was kept, or 0.
    worked_at: u32,
    /// The owner knows that the state is nearly full.
    warned: bool,
}

/// What the owner meant, see [`Engine::meant`].
enum Meant {
    Nothing,
    Set(String, Value),
    Typed(Typed, Value),
    /// Without the state, which comes first.
    Call(Value, Vec<Value>),
    Back,
}

/// From here on the owner is warned that the state is nearly full.
const STATE_FULL: usize = STATE_MAX / 8 * 7;

fn kb(bytes: usize) -> String {
    format!("{:.1}", bytes as f64 / 1024.0)
}

/// Which function in the program's text a value is.
fn code(f: &Value) -> Option<Hash> {
    Some(f.borrow_ref::<rune::runtime::Function>().ok()?.type_hash())
}

/// What compiling needs besides the program.
fn language(setup: Setup) -> Result<rune::Context, String> {
    modules::context(setup.set, setup.extra).map_err(|e| e.to_string())
}

/// What running needs of it: tables of 150 KB, which only take room while
/// something is compiled. To make them is quick.
fn runtime(context: &rune::Context) -> Result<Arc<RuntimeContext>, String> {
    Arc::try_new(context.runtime().map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

/// Runs programs until the end of time, or as [`Port::is_over`] says.
pub fn serve(port: &dyn Port, setup: Setup) {
    env::stack(setup.stack);
    env::room(setup.room);
    let mut inbox = vec![0; MESSAGE_MAX];
    _ = port.link().send(from_rune::READY, &[&hand_rune_abi::VERSION.to_le_bytes()]);
    port.wake();
    let mut kept = if setup.keep { language(setup).ok() } else { None };
    loop {
        match port.link().receive(&mut inbox) {
            Ok(Some((to_rune::RUN, len))) => {
                // The buffer is long, and the compiler needs the room.
                let message = inbox[..len].to_vec();
                inbox = Vec::new();
                let done = Run::read(&message).map(|run| {
                    env::reset_peak();
                    (run.run, run_one(port, setup, &mut kept, &run))
                });
                drop(message);
                inbox.resize(MESSAGE_MAX, 0);
                if let Some((run, good)) = done {
                    while port.link().send(from_rune::ENDED, &[&run.to_le_bytes(), &[good.into()]])
                        == Err(LinkError::Full)
                    {
                        port.wait(20);
                    }
                    port.wake();
                }
            }
            Ok(Some(_)) => {}
            Ok(None) if port.is_over() => return,
            Ok(None) => port.wait(1000),
            Err(LinkError::TooLong) => {}
            // HandOS has to make a new link.
            Err(_) => return,
        }
    }
}

/// Runs one program from the start to its end. True if it ended well.
fn run_one(port: &dyn Port, setup: Setup, kept: &mut Option<rune::Context>, run: &Run<'_>) -> bool {
    let shared = Shared::new(port, run);
    let working = env::Working::new(&shared);
    let good = start(&shared, setup, kept, run).is_ok();
    // Everything of the program is gone: only now its tools may go.
    shared.pages.borrow_mut().clear();
    *shared.program.borrow_mut() = None;
    drop(working);
    good || shared.halted.get() == Some(Trouble::Stopped)
}

fn start(s: &Shared<'_>, setup: Setup, kept: &mut Option<rune::Context>, run: &Run<'_>) -> Result<(), Failed> {
    let begin = s.port.now();
    // Who has no more time gets no memory either: then the time is the reason.
    let over = || {
        let (trouble, text) = condemned(s.halted.get(), false, false)?;
        if trouble != Trouble::Stopped {
            s.problem(&Problem { trouble, file: run.file, text, ..Problem::default() });
        }
        Some(Failed)
    };
    let defect = |e: &dyn core::fmt::Display| {
        over().unwrap_or_else(|| {
            s.problem(&Problem { trouble: Trouble::Defect, text: cut(&e.to_string(), 500), ..Problem::default() });
            Failed
        })
    };
    let before = env::memory().0;
    if kept.is_none() {
        s.preparing.set(true);
        *kept = Some(language(setup).map_err(|e| defect(&e))?);
        s.preparing.set(false);
    }
    let Some(language) = kept.as_ref() else { return Err(Failed) };
    let empty = env::memory().0;

    let most = (run.memory as usize).min((setup.room)().saturating_sub(RESERVE));
    env::limit(Some(run.memory as usize));
    env::leave(RESERVE);
    _ = env::was_refused();
    s.fresh_watch();
    let mut uses = Uses::new();
    let unit = compile(s, language, &mut uses, run, most / 1024, setup.part);
    env::limit(None);
    let unit = unit?;
    let (used, peak) = env::memory();
    let program = used.saturating_sub(empty);
    s.preparing.set(true);
    let runtime = runtime(language);
    s.preparing.set(false);
    s.fresh_watch();
    let runtime = runtime.map_err(|e| defect(&e))?;
    if !setup.keep {
        // The runtime alone needs a sixth of it.
        *kept = None;
    }

    let globals = Globals::new(unit.clone()).map_err(|e| defect(&e))?;
    let mut e = Engine {
        s,
        runtime,
        globals,
        unit,
        seed: run.seed,
        state: value::unit(),
        view: None,
        tasks: Vec::new(),
        page: vec![0; MESSAGE_MAX],
        sent: Sent::default(),
        former: VecDeque::new(),
        typed: None,
        calls: 0,
        seen: 0,
        stale: true,
        today: (0, 0),
        unsaved: None,
        saved: Vec::new(),
        timer: None,
        waiting: 0,
        worked_at: 0,
        warned: false,
    };
    let [view, main, wake] = ["view", "main", "wake"].map(|n| e.function(n));
    s.message(from_rune::COMPILED, |w| {
        let c = Compiled {
            run: s.run,
            uses: uses.found,
            script: view.is_none() && main.is_some(),
            wakes: wake.is_some(),
            took: s.port.now().saturating_sub(begin) as u32,
            peak: peak.saturating_sub(before) as u32,
            kept: used.saturating_sub(before) as u32,
        };
        c.write(w);
    })
    .map_err(|_| Failed)?;
    env::limit(Some((run.memory as usize).saturating_sub(program)));
    env::leave(RESERVE);
    // Also before it begins.
    if let Some(failed) = over() {
        return Err(failed);
    }

    let result = match (run.purpose, view, main, wake) {
        (Purpose::Check, ..) => Ok(()),
        (Purpose::Wake, _, _, Some(wake)) => e.load(run).and_then(|()| e.script(&wake, true)),
        (Purpose::Line, ..) => e.load(run).and_then(|()| e.line()),
        (Purpose::Wake, ..) => Err(e.app("This app has no `pub fn wake(s)`")),
        (Purpose::Open, Some(view), ..) => {
            e.view = Some(view);
            e.load(run).and_then(|()| e.circle())
        }
        (Purpose::Open, None, Some(main), _) => e.script(&main, false),
        (Purpose::Open, None, None, _) => {
            let private = ["view", "main"].iter().find(|n| run.source.contains(&format!("fn {n}(")));
            Err(match private {
                Some(n) => e.app(&format!("`{n}` has to be public: write `pub fn {n}`")),
                None => e.app("An app needs `pub fn view(s)`, or `pub fn main()` for a script"),
            })
        }
    };
    let rest = core::mem::take(&mut *s.line.borrow_mut());
    if !rest.is_empty() {
        s.print(&rest, true, None);
    }
    result
}

/// `most`: the KB that it may take. `part`: see [`Setup::part`].
fn compile(
    s: &Shared<'_>,
    context: &rune::Context,
    uses: &mut Uses,
    run: &Run<'_>,
    most: usize,
    part: usize,
) -> Result<Arc<Unit>, Failed> {
    let out = |e: rune::alloc::Error| {
        _ = env::was_refused();
        env::limit(None);
        // Whoever is to end gets no memory any more: then it is not the size.
        let text = match s.halted.get() {
            Some(Trouble::Stopped) => return Failed,
            halted => condemned(halted, false, false).map_or_else(
                || (Trouble::Memory, format!("The program is too large for the device: {e}")),
                |(t, m)| (t, m.into()),
            ),
        };
        s.problem(&Problem { trouble: text.0, file: run.file, text: &text.1, ..Problem::default() });
        Failed
    };
    let mut sources = Sources::new();
    let texts = Texts { own: run.source.into(), starts: parts::cut(run.source, part), line: run.line.into() };
    for text in texts.parts() {
        sources.insert(Source::new(run.file, text).map_err(out)?).map_err(out)?;
    }
    sources.insert(Source::new("HandOS", HELPERS).map_err(out)?).map_err(out)?;
    if run.purpose == Purpose::Line {
        let text = format!("{LINE_HEAD}{}\n}}", run.line);
        sources.insert(Source::new(LINE_FILE, &text).map_err(out)?).map_err(out)?;
    }
    let mut options = Options::from_default_env().unwrap_or_else(|_| unreachable!("there is no environment"));
    // Nothing that a person writes gets there, and the thread's stack is
    // small.
    for o in ["max-macro-depth=8", "max-ast-depth=48", "max-const-depth=32", "max-item-depth=64", "max-import-depth=32"]
    {
        debug_assert!(options.parse_option(o).is_ok(), "{o}");
        #[cfg(not(debug_assertions))]
        let _ = options.parse_option(o);
    }
    _ = options.parse_option("const-budget=200000");
    let mut found = Diagnostics::new();
    let unit = rune::prepare(&mut sources)
        .with_context(context)
        .with_options(&options)
        .with_diagnostics(&mut found)
        .with_visitor(uses)
        .map_err(out)?
        .build();
    let (full, deep) = (env::was_refused(), env::was_deep());
    env::limit(None);
    if s.halted.get() == Some(Trouble::Stopped) {
        return Err(Failed);
    }
    // Constants are worked out while compiling.
    if let Some((trouble, text)) = condemned(s.halted.get(), deep, false) {
        s.problem(&Problem { trouble, file: run.file, text, ..Problem::default() });
        return Err(Failed);
    }
    // One large piece can also find no place while there is still room in small ones.
    let no_place =
        |d: &Diagnostic| matches!(d, Diagnostic::Fatal(f) if f.to_string().starts_with("Failed to allocate"));
    if full || found.diagnostics().iter().any(no_place) {
        let text = format!("The program is too large: compiling needs more than {most} KB");
        s.problem(&Problem { trouble: Trouble::Memory, file: run.file, text: &text, ..Problem::default() });
        return Err(Failed);
    }
    let show = |trouble, id: SourceId, span: Option<rune::ast::Span>, text: &str| {
        let at = span.and_then(|span| Spot::new(&texts, id, span)).unwrap_or_default();
        let mut text = named(None, text);
        // A function of the program with the name of a module hides it.
        if let Some(name) = text.strip_prefix("Missing item ").and_then(|t| t.split("::").next())
            && crate::api::declarations().any(|(d, _)| d.trim_start_matches("async ").split("::").next() == Some(name))
            && run.source.contains(&format!("fn {name}("))
        {
            text += &format!(". Your function `{name}` hides the module `{name}`; give it another name");
        }
        s.problem(&at.problem(trouble, run.file, &text));
    };
    // One mistake often leads to many messages.
    let mut errors = 0;
    for d in found.diagnostics().iter().filter(|d| matches!(d, Diagnostic::Fatal(_))).take(8) {
        if let Diagnostic::Fatal(f) = d {
            show(Trouble::Compile, f.source_id(), f.as_compile_error().map(|e| e.span()), &f.to_string());
            errors += 1;
        }
    }
    for d in found.diagnostics().iter().filter(|d| matches!(d, Diagnostic::Warning(_))).take(8) {
        if let Diagnostic::Warning(w) = d
            && !texts.is_helper(w.source_id())
            // Every `let (x, y) = …`. If it does not fit, the error says so.
            && w.to_string() != "Pattern might panic"
        {
            show(Trouble::Warning, w.source_id(), Some(w.span()), &w.to_string());
        }
    }
    match unit {
        Ok(unit) => {
            let unit = Arc::try_new(unit).map_err(out)?;
            *s.program.borrow_mut() = Some(Program { unit: unit.clone(), file: run.file.into(), texts });
            Ok(unit)
        }
        Err(e) => {
            if errors == 0 {
                s.problem(&Problem { file: run.file, text: &e.to_string(), ..Problem::default() });
            }
            Err(Failed)
        }
    }
}

/// `==` stops the program for some values of different kinds, and Rune only
/// says that it found another type. `code` is the comparison.
fn cannot_compare(code: &str, text: &str) -> Option<String> {
    if !code.contains("==") && !code.contains("!=") {
        return None;
    }
    let (a, b) = text.strip_prefix("Expected type `")?.strip_suffix('`')?.split_once("` but found `")?;
    let short = |path: &str| match path.rsplit("::").next().unwrap_or(path) {
        "Tuple" => "()".to_string(),
        s => s.to_string(),
    };
    let (a, b) = (short(a), short(b));
    Some(format!("{a} and {b} cannot be compared. Ask first what it is, as in `x is {a} && x == y`"))
}

/// Rune knows a function of a value only by a number made of its type and its
/// name.
fn missing_function(unit: &Unit, text: &str) -> Option<String> {
    let (hash, of) = text.strip_prefix("Missing instance function `0x")?.split_once("` for `")?;
    let hash = Hash::new(u64::from_str_radix(hash, 16).ok()?);
    let of = of.trim_end_matches('`');
    let number = |path: &str| {
        let mut path = path.trim_start_matches("::").split("::");
        Some(Hash::type_hash(&rune::ItemBuf::with_crate_item(path.next()?, path).ok()?))
    };
    // Rune's ranges say what they are made of, as `Range<::std::i64>`.
    let (of, made_of) = of.split_once('<').map_or((of, None), |(of, m)| (of, Some(m.trim_end_matches('>'))));
    let mut own = number(of)?;
    if let Some(m) = made_of {
        own = own.with_type_parameters(Hash::parameters([number(m)?]));
    }
    let name = unit.debug_info()?.ident_for_hash(Hash::associated_function(own, hash))?;
    Some(format!("{} has no function `{name}`", of.rsplit("::").next()?))
}

/// Puts names in the place of Rune's numbers for them, where it knows them.
fn named(unit: Option<&Unit>, text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("0x") {
        let digits = rest[i + 2..].bytes().take_while(u8::is_ascii_hexdigit).count();
        let hash = u64::from_str_radix(&rest[i + 2..i + 2 + digits], 16).ok().map(Hash::new);
        let name = hash.and_then(|h| unit?.debug_info()?.ident_for_hash(h));
        out.push_str(&rest[..i]);
        out.push_str(name.unwrap_or(&rest[i..i + 2 + digits]));
        rest = &rest[i + 2 + digits..];
    }
    out + rest
}

impl Engine<'_> {
    /// A public function of the program.
    fn function(&self, name: &str) -> Option<Value> {
        // A function keeps the machine's `static` items, so they belong here too.
        let vm = Vm::new(self.runtime.clone(), self.unit.clone()).with_globals(self.globals.clone());
        Value::try_from(vm.lookup_function([name]).ok()?).ok()
    }

    /// Ends the app with an error in words.
    fn app(&self, text: &str) -> Failed {
        self.s.problem(&Problem { trouble: Trouble::App, text, ..Problem::default() });
        Failed
    }

    /// The same, with the first line of the function that was called.
    fn app_here(&self, text: &str) -> Failed {
        let line = self.s.at_line.get();
        self.tell(Trouble::App, text, Some((Spot { line, column: u32::from(line > 0), ..Spot::default() }, "".into())))
    }

    /// Ends the app after an error in the program.
    fn fault(&self, e: &VmError) -> Failed {
        let (full, deep) = (env::was_refused(), env::was_deep());
        // The error has to be described, whatever the memory is.
        env::limit(Some(RESERVE));
        let mut depth = 0;
        let mut places = Vec::new();
        for l in e.stacktrace() {
            depth += l.frames.len();
            places.push((l.ip, !places.is_empty()));
            places.extend(l.frames.iter().rev().take(16).map(|f| (f.ip, true)));
        }
        if self.s.halted.get() == Some(Trouble::Stopped) {
            return Failed;
        }
        let (trouble, text) = match condemned(self.s.halted.get(), deep, full) {
            None | Some((Trouble::Memory | Trouble::Deep, _)) if depth > DEEP => {
                (Trouble::Deep, "A function calls itself again and again".to_string())
            }
            Some((t, text)) => (t, text.to_string()),
            None => {
                let text = e.at().to_string();
                let text = text.strip_prefix("Panicked: ").unwrap_or(&text);
                let known = missing_function(&self.unit, text);
                (Trouble::Fault, known.unwrap_or_else(|| named(Some(&self.unit), text)))
            }
        };
        let program = self.s.program.borrow();
        let Some(p) = program.as_ref() else { return Failed };
        let (at, trace) = p.trace(places.into_iter());
        let text = if trouble == Trouble::Fault { cannot_compare(p.code(&at), &text).unwrap_or(text) } else { text };
        let at = self.or_begin(at);
        self.s.problem(&Problem { trace: &trace, ..at.problem(trouble, &p.file, cut(&text, 500)) });
        Failed
    }

    /// Prepares a call of one of the program's functions.
    fn task(&self, f: &Value, args: &[Value], timer: bool) -> Result<Task, VmError> {
        let mut vm =
            Vm::new(self.runtime.clone(), self.unit.clone()).with_seed(self.seed).with_globals(self.globals.clone());
        let name = ["__hand0", "__hand1", "__hand2", "__hand3"][args.len().min(3)];
        let mut all = rune::alloc::Vec::new();
        for v in core::iter::once(f).chain(args) {
            all.try_push(v.clone())?;
        }
        Ok(Task::new(vm.execute([name], all)?.into_owned(), timer, self.line_of(f)))
    }

    /// The first line of a function of the program that does something, or 0.
    fn line_of(&self, f: &Value) -> u32 {
        let find = || {
            let hash = f.borrow_ref::<rune::runtime::Function>().ok()?.type_hash();
            let ip = *self.unit.debug_info()?.functions_rev.iter().find(|(_, h)| **h == hash)?.0;
            // Not everything at its beginning has a place in the text.
            let ip = *self.unit.debug_info()?.instructions.range(ip..).next()?.0;
            Some(self.s.program.borrow().as_ref()?.spot(&self.unit, ip, false)?.line)
        };
        find().unwrap_or(0)
    }

    /// Lets a task run. `None` if it waits now.
    fn go(&self, t: &mut Task) -> Result<Option<Value>, Failed> {
        self.s.fresh_watch();
        let done = self.guarded(t)?;
        let e = match done {
            Poll::Pending => return Ok(None),
            Poll::Ready(Ok(VmOutcome::Complete(v))) => return Ok(Some(v)),
            Poll::Ready(Ok(_)) => None,
            Poll::Ready(Err(e)) => Some(e),
        };
        let refusal = self.s.refusal.borrow_mut().take();
        // In the console it is an error like any other: nothing can be shown.
        if let Some(why) = refusal
            && self.s.halted.get().is_none()
            && !self.s.only_reads
        {
            self.toast(&why);
            return Ok(Some(value::unit()));
        }
        if let Some(e) = e {
            return Err(self.fault(&e));
        }
        // Out of instructions. The machine still stands there.
        self.s.at_work.set(t.exec);
        let place = self.s.where_now(true);
        self.s.at_work.set(core::ptr::null());
        if self.s.halted.get() == Some(Trouble::Stopped) {
            return Err(Failed);
        }
        let why = condemned(self.s.halted.get(), env::was_deep(), env::was_refused());
        let (trouble, text) = why.unwrap_or((Trouble::Endless, ENDLESS));
        Err(self.tell(trouble, text, place))
    }

    fn tell(&self, trouble: Trouble, text: &str, place: Option<(Spot, String)>) -> Failed {
        let (at, trace) = place.unwrap_or_default();
        let at = self.or_begin(at);
        let program = self.s.program.borrow();
        let file = program.as_ref().map_or("", |p| &p.file);
        self.s.problem(&Problem { trace: &trace, ..at.problem(trouble, file, text) });
        Failed
    }

    /// The first line of the function that was called, if nothing better is known.
    fn or_begin(&self, at: Spot) -> Spot {
        if at.line > 0 { at } else { Spot { line: self.s.at_line.get(), column: 1, ..at } }
    }

    #[cfg(not(feature = "std"))]
    fn guarded(&self, t: &mut Task) -> Result<Poll<Result<VmOutcome, VmError>>, Failed> {
        Ok(t.go(self.s))
    }

    /// On the PC a panic in a native function can be caught here. On the
    /// device the thread stops in its panic handler, see [`last_words`].
    #[cfg(feature = "std")]
    fn guarded(&self, t: &mut Task) -> Result<Poll<Result<VmOutcome, VmError>>, Failed> {
        use std::panic::{AssertUnwindSafe, catch_unwind};
        catch_unwind(AssertUnwindSafe(|| t.go(self.s))).map_err(|what| {
            let text = what.downcast_ref::<String>().cloned();
            let text = text.or_else(|| what.downcast_ref::<&str>().map(|s| (*s).into())).unwrap_or_default();
            let place = self.s.where_now(false);
            self.s.at_work.set(core::ptr::null());
            self.tell(Trouble::Defect, &text, place)
        })
    }

    /// Calls a function that must not wait, such as `view`.
    fn call(&self, f: &Value, args: &[Value], what: &str) -> Result<Value, Failed> {
        let mut t = self.task(f, args, false).map_err(|e| self.fault(&e))?;
        match self.go(&mut t)? {
            Some(v) => Ok(v),
            None => Err(self.app_here(&format!("{what} cannot wait with .await; do that in a handler"))),
        }
    }

    fn toast(&self, text: &str) {
        _ = self.s.tell(Call::UiToast, 1, |w| _ = w.item(Item::Text(cut(text, 200))));
    }

    /// What a handler gave back: an `Err` is shown.
    fn finished(&self, v: &Value) {
        if kind(v) == Kind::Result
            && let Ok(r) = v.borrow_ref::<Result<Value, Value>>()
            && let Err(e) = &*r
        {
            self.toast(&self.words(e));
        }
    }

    /// An error in words. One of Rune's own can only be read by the program.
    fn words(&self, v: &Value) -> String {
        if matches!(kind(v), Kind::Text | Kind::Char | Kind::Unit) {
            return value::shown(v);
        }
        self.said(v, "__hand_say").or_else(|| self.said(v, "__hand_show")).unwrap_or_else(|| name(v))
    }

    /// What one of the [`HELPERS`] makes of a value.
    fn said(&self, v: &Value, how: &str) -> Option<String> {
        let mut t = self.task(&self.function(how)?, core::slice::from_ref(v), false).ok()?;
        self.s.fresh_watch();
        match self.guarded(&mut t) {
            Ok(Poll::Ready(Ok(VmOutcome::Complete(v)))) => value::text(&v),
            _ => None,
        }
    }

    // -- the state --

    /// Takes what was saved, or calls `start`.
    fn load(&mut self, run: &Run<'_>) -> Result<(), Failed> {
        let old = if run.state.is_empty() { None } else { value::read(&mut Reader::new(run.state)).unwrap_or(None) };
        self.state = match (old, self.function("start")) {
            (Some(v), _) => {
                self.saved = run.state.into();
                v
            }
            (None, Some(start)) => self.call(&start, &[], "`start`")?,
            (None, None) => Value::try_from(Object::new()).map_err(|e| self.fault(&e.into()))?,
        };
        if kind(&self.state) != Kind::Object {
            let what = name(&self.state);
            return Err(self.app_here(&format!("`start` has to give an object, like #{{ n: 0 }}, not {what}")));
        }
        self.worked_at = self.s.at_line.get();
        self.save()
    }

    /// Ends the app because its state cannot be kept, with the function that
    /// ran last. While the app is in use, the owner hears of it as of any other
    /// error; before that, its author does.
    fn not_kept(&self, text: &str) -> Failed {
        let trouble = if self.sent.number > 0 { Trouble::Fault } else { Trouble::App };
        let line = self.worked_at;
        let program = self.s.program.borrow();
        let file = program.as_ref().map_or("", |p| &p.file);
        let at = Spot { line, column: u32::from(line > 0), ..Spot::default() };
        self.s.problem(&at.problem(trouble, file, text));
        Failed
    }

    /// The bytes of the state, if they can be counted, and what in it is the
    /// largest, in words.
    fn measure(&mut self) -> (Option<usize>, String) {
        // Large enough, and not in use.
        let mut w = Writer::new(&mut self.page);
        let (mut all, mut most) = (Some(3), (0, String::new()));
        if let Ok(o) = self.state.borrow_ref::<Object>() {
            for (key, v) in o.iter() {
                w.back_to(0);
                let good = value::write(&mut w, v).is_ok() && !w.is_full();
                let size = if good { w.at() } else { MESSAGE_MAX };
                all = all.filter(|_| good).map(|n| n + 2 + key.len() + size);
                if size > most.0 {
                    most = (size, key.as_str().into());
                }
            }
        }
        let (size, key) = most;
        let part = if size * 2 > all.unwrap_or(0) { "Most of it" } else { "The largest part" };
        let more = if size == MESSAGE_MAX { "more than " } else { "" };
        (all, format!("{part} is `{}`, {more}{} KB.", cut(&key, 24), kb(size)))
    }

    /// Before it is too late: once to the owner, and to the author in the
    /// output.
    fn warn(&mut self, size: usize) {
        self.warned = true;
        let (_, most) = self.measure();
        let room = STATE_MAX / 1024;
        let text = format!("The state has {} KB of {room} KB. {most} Keep what is large with store::set.", kb(size));
        _ = self.s.message(from_rune::PRINT, |w| _ = w.u32(self.s.run).u32(self.worked_at).text(&text));
        if self.view.is_some() {
            self.toast(&format!("This app is nearly full: {} of {room} KB are in use", kb(size)));
        }
    }

    /// Sends the state to be kept, if it is another one.
    fn save(&mut self) -> Result<(), Failed> {
        self.unsaved = None;
        if self.s.only_reads {
            return Ok(());
        }
        let mut buf = vec![0; STATE_MAX];
        let mut w = Writer::new(&mut buf);
        if let Err(why) = value::write(&mut w, &self.state) {
            return Err(self.not_kept(&format!("The state cannot be kept: {why}")));
        }
        let Some(state) = w.done() else {
            let (all, most) = self.measure();
            let all = all.map_or(format!("more than {}", kb(MESSAGE_MAX)), kb);
            let room = STATE_MAX / 1024;
            return Err(self.not_kept(&format!(
                "The state has {all} KB, and {room} KB can be kept. {most} Keep what is large with store::set."
            )));
        };
        if *state != *self.saved {
            self.saved = state.into();
            _ = self.s.message(from_rune::STATE, |w| _ = w.u32(self.s.run).bytes(state));
        }
        let size = state.len();
        if size > STATE_FULL && !self.warned {
            self.warn(size);
        }
        self.worked_at = 0;
        Ok(())
    }

    fn changed(&mut self) {
        let now = self.s.port.now();
        self.stale = true;
        self.unsaved = Some((self.unsaved.map_or(now, |u| u.0), now));
    }

    // -- scripts --

    /// Runs one function to its end, however long it waits.
    fn script(&mut self, f: &Value, with_state: bool) -> Result<(), Failed> {
        let args = if with_state { vec![self.state.clone()] } else { Vec::new() };
        let Some(result) = self.finish(f, &args)? else { return Ok(()) };
        if with_state {
            self.worked_at = self.line_of(f);
            self.save()?;
        }
        if let Ok(r) = result.borrow_ref::<Result<Value, Value>>()
            && let Err(e) = &*r
        {
            return Err(self.app(&self.words(e)));
        }
        Ok(())
    }

    /// Calls a function and waits for its end. `None` if the owner closed it
    /// before.
    fn finish(&self, f: &Value, args: &[Value]) -> Result<Option<Value>, Failed> {
        let mut t = self.task(f, args, false).map_err(|e| self.fault(&e))?;
        loop {
            if let Some(v) = self.go(&mut t)? {
                return Ok(Some(v));
            }
            while !self.s.receive() {
                if self.s.is_over() {
                    self.s.halted.set(Some(Trouble::Stopped));
                }
                if self.s.is_over() || self.s.closing.get() {
                    return Ok(None);
                }
                self.s.port.wait(100);
            }
        }
    }

    /// Works out the owner's line and prints what it gives.
    fn line(&mut self) -> Result<(), Failed> {
        let Some(f) = self.function("__hand_line") else { return Err(self.app("There is no line")) };
        let v = self.finish(&f, core::slice::from_ref(&self.state))?;
        if let Some(v) = v {
            self.s.print(&self.said(&v, "__hand_show").unwrap_or_default(), true, None);
        }
        Ok(())
    }

    // -- apps --

    /// The circle of an app, until it is closed.
    fn circle(&mut self) -> Result<(), Failed> {
        loop {
            self.s.receive();
            if self.s.is_over() {
                self.s.halted.set(Some(Trouble::Stopped));
                return Err(Failed);
            }
            self.look_at_clock();
            loop {
                let next = self.s.events.borrow_mut().pop_front();
                let Some((b, page)) = next else { break };
                let Some(e) = Event::read(&b) else { continue };
                // For a row, the page has to say what the state is now. The
                // act before may have moved the rows. The same for a button,
                // if a function has run since the page was made.
                let row = matches!(e.act, Act::Open(..) | Act::Tick(..) | Act::RowMenu(..));
                let button = matches!(e.act, Act::Button(_) | Act::Menu(_)) && self.calls != self.sent.calls;
                if self.stale && (row || button) {
                    if !self.s.shown() {
                        self.s.events.borrow_mut().push_front((b, page));
                        break;
                    }
                    self.show()?;
                }
                self.event(&e, page)?;
            }
            // Those that wait, each in its turn.
            let mut i = 0;
            while i < self.tasks.len() {
                let mut t = self.tasks.remove(i);
                match self.go(&mut t)? {
                    Some(v) => {
                        self.finished(&v);
                        self.worked_at = t.line;
                        self.calls = self.calls.wrapping_add(1);
                        self.changed();
                    }
                    None => {
                        self.tasks.insert(i, t);
                        i += 1;
                    }
                }
            }
            if self.s.closing.get() {
                return self.save();
            }
            let now = self.s.port.now();
            if let (Some((ms, at)), false) = (self.timer, self.s.covered.get())
                && now >= at
                && self.s.shown()
            {
                // Not one call after the other if the device was busy.
                self.timer = Some((ms, (at + u64::from(ms)).max(now)));
                let every = self.sent.every.clone();
                if let Some((_, f)) = every
                    && !self.tasks.iter().any(|t| t.timer)
                {
                    self.begin(&f, &[], true)?;
                }
            }
            if self.waiting != self.tasks.len() as u8 {
                self.waiting = self.tasks.len() as u8;
                _ = self.s.message(from_rune::WAITING, |w| _ = w.u32(self.s.run).u8(self.waiting));
            }
            if self.stale && self.s.shown() {
                self.show()?;
            }
            // Soon after the last change, but not later than ten seconds.
            let save_at = self.unsaved.map(|(first, last)| (last + 1000).min(first + 10_000));
            let now = self.s.port.now();
            if save_at.is_some_and(|t| now >= t) {
                self.save()?;
                continue;
            }
            let timer = self.timer.filter(|_| !self.s.covered.get() && self.s.shown()).map(|t| t.1);
            let until = [save_at, timer].into_iter().flatten().min().map_or(1000, |t| t.saturating_sub(now));
            if until > 0 && !self.s.port.link().has_news() {
                self.s.port.wait(until.min(1000) as u32);
            }
        }
    }

    /// A page may show the day, or what other apps have changed. So it is made
    /// anew when the app comes back to the front, when a day begins, and when
    /// the clock is set.
    fn look_at_clock(&mut self) {
        if self.s.covered.get() {
            return;
        }
        let clock = self.s.port.clock();
        let now = (clock.div_euclid(86_400), clock - (self.s.port.now() / 1000) as i64);
        let was = core::mem::replace(&mut self.today, now);
        // Both count whole seconds, not at the same moment.
        if self.s.returned.take() || now.0 != was.0 || (now.1 - was.1).abs() > 2 {
            self.stale = true;
        }
    }

    /// Calls a handler with the state and `args`.
    fn begin(&mut self, f: &Value, args: &[Value], timer: bool) -> Result<(), Failed> {
        if self.tasks.len() >= RUNNING_MAX {
            self.toast("The app is still working");
            return Ok(());
        }
        let args: Vec<Value> = core::iter::once(&self.state).chain(args).cloned().collect();
        let mut t = self.task(f, &args, timer).map_err(|e| self.fault(&e))?;
        self.worked_at = t.line;
        match self.go(&mut t)? {
            Some(v) => self.finished(&v),
            None => self.tasks.push(t),
        }
        self.calls = self.calls.wrapping_add(1);
        self.changed();
        Ok(())
    }

    /// The page on which something happened: `page` was on the screen then.
    /// HandOS may have had the next one already, which the shape tells.
    fn page_of(&self, shape: u32, page: u32) -> Option<&Sent> {
        let all = || core::iter::once(&self.sent).chain(&self.former).filter(|s| s.shape == shape);
        let number = |n: u32| all().find(|s| s.number == n);
        number(page).or_else(|| number(page.wrapping_add(1))).or_else(|| all().next())
    }

    /// What an act means now: a value to set, or a function to call.
    ///
    /// The page may be another one than the owner saw. Then a part counts as
    /// the same if it stands for the same place in the state, and a row if it
    /// has the same text. A button must be on both pages, and nothing of the
    /// program may have run in between: a second press of Delete was not meant
    /// for what comes next. Everything else is left out.
    fn meant(&self, e: &Event<'_>, page: u32) -> Result<Meant, VmError> {
        let Some(was) = self.page_of(e.shape, page) else { return Ok(Meant::Nothing) };
        let now = &self.sent;
        if was.place != now.place {
            return Ok(Meant::Nothing);
        }
        let other = was.shape != now.shape;
        let quiet = was.calls == self.calls;
        let n = |v: u16| Value::from(i64::from(v));
        // The part on both pages, and its number now.
        let both = |i: u16| {
            let at = now.part_of(was, i.into())?;
            Some((was.parts.get(usize::from(i))?, now.parts.get(at)?))
        };
        // Its place is fixed, or nobody can have moved what lies there.
        let steady = |key: &str| !other || quiet || !key.split('.').any(|k| k.parse::<usize>().is_ok());
        // Longer ago nobody knows which row it was.
        let known = was.number.wrapping_sub(page) <= 1;
        let row = |i: u16, row: u16| match both(i).filter(|_| known)? {
            (Bound::List { rows: old, menu: old_menu, .. }, Bound::List { open, tick, menu, rows }) => {
                let mark = rows.get(usize::from(row))?;
                (old.get(usize::from(row)) == Some(mark)).then_some((open, tick, menu, old_menu))
            }
            _ => None,
        };
        // A function of the same name in the text; it may hold other values.
        let same = |old: &Option<Value>, new: &Option<Value>| {
            new.clone().filter(|new| !other || old.as_ref().is_some_and(|old| code(old) == code(new)))
        };
        let button = |old: &[(Text, Value)], new: &[(Text, Value)], i: u8| {
            let old = old.get(usize::from(i))?;
            if !other {
                return new.get(usize::from(i)).map(|b| b.1.clone());
            }
            let found = new.iter().find(|b| b.0 == old.0 && code(&b.1) == code(&old.1));
            found.filter(|_| quiet).map(|b| b.1.clone())
        };
        let call = |f: Option<Value>, args: Vec<Value>| Ok(f.map_or(Meant::Nothing, |f| Meant::Call(f, args)));
        let set = |key: &str, v: Value| Ok(Meant::Set(key.into(), v));
        // What the owner saw at `at`, if it can still be chosen.
        let choice = |key: &str, old: &[String], new: &[String], at: u16| match old.get(usize::from(at)) {
            Some(v) if new.contains(v) => set(key, Value::try_from(v.as_str())?),
            _ => Ok(Meant::Nothing),
        };
        match e.act {
            Act::Button(i) => call(button(&was.buttons, &now.buttons, i), Vec::new()),
            Act::Menu(i) => call(button(&was.menu, &now.menu, i), Vec::new()),
            Act::Choice(i) => match (&was.choice, &now.choice) {
                (Some((old, seen)), Some((key, values))) if old == key => choice(key, seen, values, i),
                _ => Ok(Meant::Nothing),
            },
            Act::Tab(i) => match (&was.tabs, &now.tabs) {
                (Some((old, seen)), Some((key, texts))) if old == key => {
                    let i = usize::from(i);
                    let label = seen.get(i);
                    let at = if texts.get(i) == label { Some(i) } else { texts.iter().position(|t| Some(t) == label) };
                    at.filter(|_| label.is_some()).map_or(Ok(Meant::Nothing), |at| set(key, (at as i64).into()))
                }
                _ => Ok(Meant::Nothing),
            },
            Act::Key(k) => call(same(&was.key, &now.key), vec![Value::try_from(k)?]),
            Act::Back => Ok(Meant::Back),
            Act::Text(i, t) => match both(i) {
                Some((Bound::Field(_, seen), Bound::Field(key, _))) => {
                    let text = value::find(&self.state, key).and_then(|v| value::text(&v));
                    // It is typed into the text that the owner sees. If the
                    // program has put another one there, that one stays.
                    let typed = self.typed.as_ref().is_some_and(|t| t.key == *key && Some(&t.text) == text.as_ref());
                    if typed || Some(seen) == text.as_ref() {
                        return Ok(Meant::Typed(Typed { key: key.clone(), text: t.into(), value: 0.0 }, t.try_into()?));
                    }
                    Ok(Meant::Nothing)
                }
                Some((Bound::Number(_, seen), Bound::Number(key, _))) => {
                    let state = value::find(&self.state, key);
                    let whole = state.as_ref().is_some_and(|v| kind(v) == Kind::Int);
                    let state = state.and_then(|v| value::number(&v));
                    let typed = self.typed.as_ref().is_some_and(|t| t.key == *key && Some(t.value) == state);
                    if !typed && Some(*seen) != state {
                        return Ok(Meant::Nothing);
                    }
                    let text = t.trim();
                    // Nothing yet, or only a sign: the number is 0 until then.
                    let blank = matches!(text, "" | "-" | "." | "-.");
                    let new = if whole { text.parse::<i64>().ok().map(|n| n as f64) } else { text.parse::<f64>().ok() };
                    let new = if blank { Some(0.0) } else { new.filter(|v| v.is_finite()) };
                    Ok(new.map_or(Meant::Nothing, |v| {
                        let value = if whole { text.parse::<i64>().unwrap_or(0).into() } else { v.into() };
                        Meant::Typed(Typed { key: key.clone(), text: t.into(), value: v }, value)
                    }))
                }
                _ => Ok(Meant::Nothing),
            },
            Act::Switch(i, on) => match both(i) {
                Some((_, Bound::Switch(key))) if steady(key) => set(key, on.into()),
                _ => Ok(Meant::Nothing),
            },
            Act::Slider(i, v) => match both(i) {
                Some((_, Bound::Slider(key, from, to))) if steady(key) => {
                    let v = v.clamp(*from, *to);
                    let decimal = value::find(&self.state, key).is_some_and(|v| kind(&v) == Kind::Float);
                    set(key, if decimal { f64::from(v).into() } else { i64::from(v).into() })
                }
                _ => Ok(Meant::Nothing),
            },
            Act::Pick(i, at) => match both(i) {
                Some((Bound::Pick(_, seen), Bound::Pick(key, values))) if steady(key) => choice(key, seen, values, at),
                _ => Ok(Meant::Nothing),
            },
            Act::Open(i, r) => call(row(i, r).and_then(|l| l.0.clone()), vec![n(r)]),
            Act::Tick(i, r) => call(row(i, r).and_then(|l| l.1.clone()), vec![n(r)]),
            Act::RowMenu(i, r, item) => {
                let line = row(i, r).and_then(|(_, _, menu, old)| {
                    let line = menu.get(usize::from(item))?;
                    (old.get(usize::from(item))?.0 == line.0).then(|| line.1.clone())
                });
                call(line, vec![n(r)])
            }
            Act::Tap(i, x, y) | Act::Drag(i, x, y) => match both(i) {
                Some((Bound::Canvas { tap: t, drag: d }, Bound::Canvas { tap, drag })) => {
                    let f = if matches!(e.act, Act::Tap(..)) { same(t, tap) } else { same(d, drag) };
                    call(f, vec![i64::from(x).into(), i64::from(y).into()])
                }
                _ => Ok(Meant::Nothing),
            },
        }
    }

    /// Does what the owner did, if it still means what the owner saw.
    fn event(&mut self, e: &Event<'_>, page: u32) -> Result<(), Failed> {
        self.seen = e.number;
        let (key, v) = match self.meant(e, page).map_err(|e| self.fault(&e))? {
            Meant::Nothing => {
                // The next page shows how it is.
                self.stale = true;
                return Ok(());
            }
            Meant::Call(f, args) => return self.begin(&f, &args, false),
            Meant::Back => {
                _ = self.s.back();
                self.calls = self.calls.wrapping_add(1);
                self.changed();
                return Ok(());
            }
            Meant::Set(key, v) => (key, v),
            Meant::Typed(typed, v) => {
                let key = typed.key.clone();
                self.typed = Some(typed);
                (key, v)
            }
        };
        if !value::put(&self.state, &key, v).map_err(|e| self.fault(&e))? {
            return Err(self.app(&format!("The state has no place `{key}`")));
        }
        self.changed();
        Ok(())
    }

    /// Calls `view` and sends the page.
    fn show(&mut self) -> Result<(), Failed> {
        self.stale = false;
        let (top, depth) = {
            let pages = self.s.pages.borrow();
            (pages.last().cloned(), pages.len())
        };
        let (f, with) = match top {
            Some((f, with)) => (f, with),
            None => match &self.view {
                Some(v) => (v.clone(), None),
                None => return Ok(()),
            },
        };
        let args: Vec<Value> = core::iter::once(self.state.clone()).chain(with).collect();
        let page = self.call(&f, &args, "`view`")?;
        let mut buf = core::mem::take(&mut self.page);
        let hash = f.borrow_ref::<rune::runtime::Function>().map_or(Hash::EMPTY, |f| f.type_hash());
        let place = (hash.into_inner() as u32) ^ (hash.into_inner() >> 32) as u32 ^ (depth as u32).rotate_left(27);
        let mut w = Writer::new(&mut buf);
        let head = Head { run: self.s.run, shape: 0, place, seen: self.seen, flags: 0, title: "" };
        let flags = |has_keys: bool| (u8::from(depth > 0) * HAS_BACK) | (u8::from(has_keys) * WANTS_KEYS);
        let keys = page.borrow_ref::<ui::Page>().is_ok_and(|p| p.wants_keys());
        let mut draw = |f: &Value, ink: Value| match self.call(f, &[self.state.clone(), ink], "A drawing") {
            Ok(_) => Ok(()),
            Err(Failed) => Err(Unfit::Reported),
        };
        let sent =
            ui::write(&page, Head { flags: flags(keys), ..head }, &self.state, self.typed.as_ref(), &mut w, &mut draw);
        let sent = sent.map_err(|u| match u {
            Unfit::Vm(e) => self.fault(&e),
            Unfit::App(text) => self.app_here(&text),
            Unfit::Reported => Failed,
        })?;
        let every = sent.every.as_ref().map(|e| e.0);
        // The same timer goes on; another one starts anew.
        let of = |s: &Sent| (s.place, s.every.as_ref().map(|e| (e.0, code(&e.1))));
        let same = self.timer.is_some() && of(&sent) == of(&self.sent);
        if !same {
            self.timer = every.map(|ms| (ms, self.s.port.now() + u64::from(ms)));
        }
        self.s.sent_pages.set(self.s.sent_pages.get().wrapping_add(1));
        let posted = w.done().map(|b| self.s.post(from_rune::PAGE, &[b]));
        if !matches!(posted, Some(Ok(()))) && !self.s.is_over() {
            return Err(self.app_here("This page is too large"));
        }
        let sent = Sent { number: self.s.sent_pages.get(), calls: self.calls, ..sent };
        self.former.truncate(FORMER_MAX - 1);
        self.former.push_front(core::mem::replace(&mut self.sent, sent));
        self.page = buf;
        Ok(())
    }
}

//! The task that has the modem.

use crate::lines::{Got, LONGEST, Lines, after, number, values};
use crate::parts::{Found, Set, Table, hash};
use crate::pdu::{self, Pdu, Status, Submit};
use crate::{Who, gsm};
use core::fmt::Write as _;
use embassy_futures::select::{Either, select};
use embedded_io_async::{Read, Write};
use heapless::{String, Vec};

pub use crate::pdu::{is_number, seconds};

/// Bytes of a text to send.
pub const SEND: usize = 240;
/// Bytes of a text that came, all its parts together.
const TEXT: usize = 4096;

/// The pins, by what they do and not by their levels.
pub trait Pins {
    /// The modem's supply. \[HD\] 3.2.2: never off while it runs, that can damage its flash. [`Modem`] sees to it.
    fn supply(&mut self, on: bool);
    /// The power key.
    fn key(&mut self, pressed: bool);
    /// \[HD\] 3.2.3: only for a modem that does not answer, and never together with the key.
    fn reset(&mut self, held: bool);
}

pub trait Clock {
    /// Milliseconds of the running time.
    fn now(&self) -> u64;
    fn sleep(&self, ms: u64) -> impl Future<Output = ()>;
}

/// Who wants something of the modem, and hears of it. All but [`changed`](Self::changed) return at once.
pub trait Owner {
    /// Whether the modem may be on: it looks for a network then, which is sending.
    fn wanted(&self) -> bool;
    /// Resolves when something is to be asked again. One that comes while nobody waits must not be lost.
    fn changed(&self) -> impl Future<Output = ()>;
    /// The next thing to do. A text only if `may_send`: whoever gives one has written down that it was given, because
    /// after a power cut nobody else knows.
    fn order(&self, may_send: bool) -> Option<Order>;
    fn radio(&self, r: &Radio);
    /// There is a call, or something about it has changed.
    fn call(&self, c: &Call);
    /// The call is over.
    fn ended(&self, why: Ended);
    /// Somebody called during another call, and was told that the line is busy.
    fn missed(&self, number: &str);
    fn sent(&self, id: u32, fate: Fate);
    /// A message. False if there is no room for it: it stays in the modem and comes again.
    fn message(&self, from: &str, sent: u32, text: &str, how: Body) -> bool;
    /// Whether the last message is where a power cut does not reach it. Only then the modem's own is deleted.
    fn kept(&self) -> bool;
    /// Seconds since 1970 now, 0 if nobody knows.
    fn unix(&self) -> u32;
    /// What the network says about the time: a hint, as anybody can be a network. Quarters of an hour from Greenwich.
    fn time(&self, unix: u32, quarters: i8);
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant, reason = "without an allocator there is no box")]
pub enum Order {
    /// Tried once, never again by itself.
    Pin(String<8>),
    Puk {
        puk: String<8>,
        pin: String<8>,
    },
    Dial(Who),
    Answer,
    HangUp,
    Mute(bool),
    Speaker(bool),
    /// 0-9, * or #.
    Tone(char),
    Send {
        id: u32,
        to: Who,
        text: String<SEND>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Off,
    Starting,
    NoSim,
    /// With the tries that are left, if the modem says it.
    Pin(Option<u8>),
    Puk(Option<u8>),
    /// The SIM does not answer, or is for another device.
    BadSim,
    Searching,
    /// The network does not want this SIM.
    Denied,
    Registered,
    /// The modem does not answer. It is tried again, less and less often.
    Failed,
    Stopping,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Radio {
    pub phase: Phase,
    pub operator: String<24>,
    /// 0 to 4, `None` if unknown.
    pub bars: Option<u8>,
    pub roaming: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// Ours, and it does not ring there yet.
    Dialing,
    /// Ours, and it rings there.
    Alerting,
    /// Somebody calls.
    Ringing,
    Active,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    /// Empty if it is withheld.
    pub number: Who,
    pub how: How,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    Over,
    Busy,
    NoAnswer,
    /// The modem or the network did not take it.
    Refused,
}

/// What became of a text of ours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    /// It has not left, and can be given again.
    Later,
    /// The network has it.
    Sent,
    /// The network or the modem does not want it.
    Refused,
    /// Nobody knows whether it left, or only a part did. Only its owner may send it again.
    Perhaps,
    /// Its receiver has all of it.
    Delivered,
    /// The network gave up.
    Undelivered,
}

/// What there is of a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Body {
    Whole,
    /// Parts are missing, and nobody waits for them any more.
    Cut,
    /// Bytes for a program: there is no text.
    Data,
}

/// The large part, 7 KB: for whatever memory there is most of.
pub struct Work {
    lines: Lines,
    table: Table,
    text: String<TEXT>,
    pdu: [u8; pdu::MAX],
    out: Digits,
}

/// A message as it is written on the UART.
type Digits = String<{ 2 * pdu::MAX }>;

impl Default for Work {
    fn default() -> Self {
        Self::new()
    }
}

impl Work {
    #[must_use]
    pub const fn new() -> Self {
        Self { lines: Lines::new(), table: Table::new(), text: String::new(), pdu: [0; pdu::MAX], out: String::new() }
    }
}

// Times in ms. \[AT\] gives 9 s for most commands.
const ANSWER: u64 = 9_000;
/// 40 s after the message, \[AT\] 9.2.13; a little more, as a late answer is worth much.
const SENDING: u64 = 60_000;
/// ATD and ATA have no limit in the manual. Guess: the call list tells the rest.
const CALLING: u64 = 20_000;
/// A list is as long as it is; between two lines of it there is not more than this.
const LISTING: u64 = 9_000;
/// \[HD\] table 10: the UART is ready after 8 s.
const BOOT: u64 = 20_000;
/// \[HD\] table 10: 50 ms. Twice that, as a longer press does nothing else up to 2.5 s.
const PRESS_ON: u64 = 100;
/// \[HD\] table 11: at least 2.5 s, and the UART goes 2 s later.
const PRESS_OFF: u64 = 3_000;
const GOING_OFF: u64 = 3_000;
/// \[HD\] table 12: 2 to 2.5 s.
const RESET: u64 = 2_200;
/// How often the call, the network, the SIM and the messages are asked for though nothing was heard.
const CALL_EVERY: u64 = 1_000;
const NET_EVERY: u64 = 30_000;
const SIM_EVERY: u64 = 5_000;
const SMS_EVERY: u64 = 300_000;
/// After something did not work that may work soon.
const AGAIN: u64 = 5_000;
/// A text that the network did not take waits so long.
const SEND_AGAIN: u64 = 60_000;
/// Between two starts of a modem that fails, in seconds.
const PAUSES: [u16; 4] = [2, 30, 120, 900];

/// Why there is nothing more to do with this start of the modem.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Break {
    /// The owner wants it off.
    Off,
    /// It has started anew by itself.
    Again,
    /// It does not answer.
    Dead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Ok,
    /// With the number behind it, if there is one.
    Error(Option<u32>),
    /// The call has ended instead of beginning.
    Ended(Ended),
    /// It waits for a message.
    Prompt,
    /// There was no answer, though it answers other things.
    Silent,
}

/// What was heard without being asked for, and is still to be looked at.
#[derive(Default)]
struct Heard {
    restarted: bool,
    /// The number, as far as it is known.
    rings: Option<Who>,
    call: bool,
    net: bool,
    sms: bool,
    /// The next line is a report of so many octets.
    report: Option<usize>,
    why: Option<Ended>,
}

struct Wire<'w, U> {
    uart: U,
    lines: &'w mut Lines,
    chunk: [u8; 32],
    at: usize,
    len: usize,
}

impl<U: Read + Write> Wire<'_, U> {
    /// The next line, or `None` at `until`. Nothing is lost if this is dropped before.
    async fn next(&mut self, clock: &impl Clock, until: u64) -> Option<Got> {
        loop {
            while self.at < self.len {
                self.at += 1;
                if let Some(got) = self.lines.put(self.chunk[self.at - 1]) {
                    return Some(got);
                }
            }
            let left = until.saturating_sub(clock.now());
            if left == 0 {
                return None;
            }
            (self.at, self.len) = (0, 0);
            match select(self.uart.read(&mut self.chunk), clock.sleep(left)).await {
                Either::First(Ok(n)) if n > 0 => self.len = n,
                // Bytes were lost, or the line is noise. What is missing will be asked for again.
                Either::First(_) => clock.sleep(10).await,
                Either::Second(()) => return None,
            }
        }
    }

    async fn write(&mut self, clock: &impl Clock, parts: &[&str]) {
        let all = async {
            for p in parts {
                if self.uart.write_all(p.as_bytes()).await.is_err() {
                    return;
                }
            }
            _ = self.uart.flush().await;
        };
        // Whoever does not take bytes does not answer either, and that is noticed.
        select(all, clock.sleep(2_000)).await;
    }
}

/// A text that has left, until a report about each part has come.
#[derive(Clone, Copy)]
struct Left {
    id: u32,
    reference: u8,
    to: u32,
    arrived: bool,
}

/// When something is to be asked again.
#[derive(Default)]
struct Due {
    call: u64,
    net: u64,
    sim: u64,
    sms: u64,
    send: u64,
}

pub struct Modem<'w, U, P, C, O> {
    wire: Wire<'w, U>,
    /// `None` only while a command fills it, which needs all the rest of us.
    table: Option<&'w mut Table>,
    out: Option<&'w mut Digits>,
    text: &'w mut String<TEXT>,
    pdu: &'w mut [u8; pdu::MAX],
    pins: P,
    clock: C,
    owner: O,
    heard: Heard,
    powered: bool,
    /// Its settings are made: whoever starts anew now is noticed.
    set: bool,
    sim: bool,
    radio: Radio,
    call: Option<Call>,
    /// How often in a row the list of calls was empty.
    empty: u8,
    hanging: Option<u8>,
    waved: bool,
    due: Due,
    failures: usize,
    /// Answers that may still come to what was asked before.
    owed: u8,
    /// It was right, for another start of the modem. Only in memory, and only while the modem is wanted.
    pin: Option<String<8>>,
    left: Vec<Left, 16>,
    /// Given to the owner, and not deleted before it is kept.
    holding: Option<Set>,
    /// Those that could not be deleted: they are not to come again and again.
    stuck: Vec<Found, 16>,
    reference: u8,
    /// Something of the text that is being sent may have left.
    gone: bool,
}

/// The last eight digits of a number: a report may give it another beginning than we did.
fn tail(number: &str) -> u32 {
    hash(&number[number.floor_char_boundary(number.len().saturating_sub(8))..])
}

/// How a call that did not begin, or has ended, is told.
fn ending(line: &str) -> Option<Ended> {
    Some(match line {
        "NO CARRIER" => Ended::Over,
        "BUSY" => Ended::Busy,
        "NO ANSWER" => Ended::NoAnswer,
        "NO DIALTONE" => Ended::Refused,
        _ => return None,
    })
}

/// 27.007, 9.2, and 27.005, 3.2.5.
fn error(line: &str) -> Option<Option<u32>> {
    if line == "ERROR" {
        return Some(None);
    }
    let code = after(line, "+CME ERROR").or_else(|| after(line, "+CMS ERROR"))?;
    Some(code.parse().ok())
}

/// What an error means for a message that was given to the modem, 27.005, 3.2.5. Below 128 stand the reasons of the
/// network, 24.011, E-2.
fn refused(code: Option<u32>) -> Fate {
    match code {
        // No service, no SIM yet, or somebody else uses it; out of order, congestion and the like: the network says
        // that it did not take the message.
        Some(38 | 41 | 42 | 47 | 301 | 310..=316 | 331) => Fate::Later,
        // A time that ran out says nothing about the message, and "unknown" nothing at all.
        Some(300 | 332 | 500) | None => Fate::Perhaps,
        Some(_) => Fate::Refused,
    }
}

impl<'w, U: Read + Write, P: Pins, C: Clock, O: Owner> Modem<'w, U, P, C, O> {
    /// `reference` is where the numbers of long messages begin: another one at each start. Reading from `uart` must
    /// lose nothing when it is dropped.
    pub fn new(uart: U, pins: P, clock: C, owner: O, work: &'w mut Work, reference: u8) -> Self {
        let Work { lines, table, text, pdu, out } = work;
        Self {
            wire: Wire { uart, lines, chunk: [0; 32], at: 0, len: 0 },
            table: Some(table),
            out: Some(out),
            text,
            pdu,
            pins,
            clock,
            owner,
            heard: Heard::default(),
            powered: false,
            set: false,
            sim: false,
            radio: Radio::default(),
            call: None,
            empty: 0,
            hanging: None,
            waved: false,
            due: Due::default(),
            failures: 0,
            owed: 0,
            pin: None,
            left: Vec::new(),
            holding: None,
            stuck: Vec::new(),
            reference,
            gone: false,
        }
    }

    /// For ever.
    pub async fn run(&mut self) {
        loop {
            while !self.owner.wanted() {
                self.pin = None;
                self.tell(Phase::Off);
                self.owner.changed().await;
            }
            let end = match self.up().await {
                Ok(()) => self.serve().await,
                Err(b) => b,
            };
            self.no_call(Ended::Over);
            self.set = false;
            self.sim = false;
            self.holding = None;
            match end {
                Break::Again => {}
                Break::Off => {
                    self.tell(Phase::Stopping);
                    self.down().await;
                    self.failures = 0;
                }
                Break::Dead => {
                    self.tell(Phase::Failed);
                    self.down().await;
                    let pause = u64::from(PAUSES[self.failures.min(PAUSES.len() - 1)]) * 1000;
                    self.failures += 1;
                    self.pause(pause).await;
                }
            }
        }
    }

    /// Waits, but not longer than the modem is wanted.
    async fn pause(&mut self, ms: u64) {
        let until = self.clock.now() + ms;
        while self.owner.wanted() && self.clock.now() < until {
            let left = until - self.clock.now();
            select(self.owner.changed(), self.clock.sleep(left)).await;
        }
    }

    fn tell(&mut self, phase: Phase) {
        let mut r = Radio { phase, ..Radio::default() };
        if phase == Phase::Registered {
            r = Radio { phase, ..self.radio.clone() };
        }
        if r != self.radio {
            self.radio = r;
            self.owner.radio(&self.radio);
        }
    }

    // -- Power, \[HD\] 3.2 -----------------------------------------------------

    async fn up(&mut self) -> Result<(), Break> {
        self.tell(Phase::Starting);
        if self.powered && self.answers(3).await {
            return Ok(());
        }
        if self.powered {
            self.down().await;
        }
        self.pins.supply(true);
        self.powered = true;
        self.clock.sleep(200).await;
        self.pins.key(true);
        self.clock.sleep(PRESS_ON).await;
        self.pins.key(false);
        if self.boots().await? {
            return Ok(());
        }
        self.pins.reset(true);
        self.clock.sleep(RESET).await;
        self.pins.reset(false);
        if self.boots().await? { Ok(()) } else { Err(Break::Dead) }
    }

    async fn boots(&mut self) -> Result<bool, Break> {
        let until = self.clock.now() + BOOT;
        while self.clock.now() < until {
            if !self.owner.wanted() {
                return Err(Break::Off);
            }
            if self.answers(1).await {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Off in the way that does it no harm. Without its supply it is off in any case.
    async fn down(&mut self) {
        if !self.powered {
            return;
        }
        self.set = false;
        // An answer that is still to come must not be taken for this one.
        let ok = self.answers(1).await && matches!(self.ask(&["AT+CPOF"], ANSWER, &mut |_| {}).await, Ok(Answer::Ok));
        if !ok {
            self.pins.key(true);
            self.clock.sleep(PRESS_OFF).await;
            self.pins.key(false);
        }
        self.clock.sleep(GOING_OFF).await;
        self.pins.supply(false);
        self.powered = false;
        self.wire.lines.clear();
        self.heard = Heard::default();
        self.owed = 0;
        // The next start has to be a real one.
        self.clock.sleep(1_000).await;
    }

    // -- Commands -------------------------------------------------------------

    /// Whether it says OK, and has nothing more to say afterwards: from then on an answer belongs to its question.
    async fn answers(&mut self, tries: u8) -> bool {
        for _ in 0..tries {
            self.wire.write(&self.clock, &["AT\r"]).await;
            self.owed = self.owed.saturating_add(1);
            let mut until = self.clock.now() + 1_000;
            let mut ok = false;
            loop {
                match self.wire.next(&self.clock, until).await {
                    Some(Got::Line) if self.wire.lines.line() == "OK" => {
                        ok = true;
                        self.owed = self.owed.saturating_sub(1);
                    }
                    Some(Got::Line) => _ = self.listen(""),
                    Some(Got::Prompt) => {}
                    None if ok => {
                        self.owed = 0;
                        return true;
                    }
                    None => break,
                }
                if ok {
                    // One that is slow still has to answer the questions before.
                    until = self.clock.now() + if self.owed == 0 { 200 } else { 2_500 };
                }
            }
        }
        false
    }

    /// Gives a command and hears its answer. Every line of it that nobody would send unasked goes to `each`. The time
    /// begins anew with each line.
    async fn ask(&mut self, command: &[&str], limit: u64, each: &mut dyn FnMut(&str)) -> Result<Answer, Break> {
        self.wire.write(&self.clock, command).await;
        self.wire.write(&self.clock, &["\r"]).await;
        self.hear(command.first().copied().unwrap_or(""), limit, each).await
    }

    async fn hear(&mut self, asked: &str, limit: u64, each: &mut dyn FnMut(&str)) -> Result<Answer, Break> {
        let begin = self.clock.now();
        let mut until = begin + limit;
        loop {
            let Some(got) = self.wire.next(&self.clock, until).await else {
                // A late answer would be taken for that of the next command.
                self.wire.lines.clear();
                self.owed = 1;
                return if self.answers(3).await { Ok(Answer::Silent) } else { Err(Break::Dead) };
            };
            // Somebody who talks for ever is no modem.
            until = (self.clock.now() + limit).min(begin + limit.max(120_000));
            if got == Got::Prompt {
                return Ok(Answer::Prompt);
            }
            if self.listen(asked) {
                if self.heard.restarted {
                    return Err(Break::Again);
                }
                continue;
            }
            let line = self.wire.lines.line();
            if line == "OK" {
                return Ok(Answer::Ok);
            }
            if let Some(code) = error(line) {
                return Ok(Answer::Error(code));
            }
            if let Some(e) = ending(line) {
                return Ok(Answer::Ended(e));
            }
            each(line);
        }
    }

    /// A command without anything to say but yes.
    async fn set(&mut self, command: &str) -> Result<bool, Break> {
        Ok(self.ask(&[command], ANSWER, &mut |_| {}).await? == Answer::Ok)
    }

    /// Looks at the last line. True if the modem says it by itself, and not because of what was asked.
    fn listen(&mut self, asked: &str) -> bool {
        let line = self.wire.lines.line();
        let h = &mut self.heard;
        if let Some(len) = h.report.take()
            && let Some(n) = pdu::unhex(line, self.pdu)
        {
            if let Some(Pdu::Report(r)) = pdu::parse(&self.pdu[..n], len) {
                self.reported(&r);
            }
            return true;
        }
        let is = |name: &str| after(line, name);
        let own = |command: &str| asked.starts_with(command);
        // One value is news; an answer has the mode in front of it, 27.007, 7.2 and 10.1.22.
        let news = |v: &str| values(v).count() == 1;
        match line {
            // Our commands come back only from a modem that has forgotten that it should not do that.
            l if l.starts_with("AT") => h.restarted |= self.set,
            // Guess: seen in reports of others about this modem, not in its manual.
            "RDY" | "*ATREADY: 1" => h.restarted |= self.set,
            "SMS DONE" | "PB DONE" | "SMS READY" | "Call Ready" | "SMS Ready" => {}
            "RING" => {
                h.call = true;
                h.rings.get_or_insert_default();
            }
            // \[AT\] 2.2.1, 2.2.3.
            l if l.starts_with("VOICE CALL") || l.starts_with("MISSED_CALL") => h.call = true,
            l if !own("ATD") && !own("ATA") && ending(l).is_some() => {
                (h.call, h.why) = (true, ending(l));
            }
            _ => {
                if is("+CRING").is_some() {
                    h.call = true;
                    h.rings.get_or_insert_default();
                } else if let Some(v) = is("+CLIP") {
                    h.call = true;
                    let from = values(v).next().unwrap_or("");
                    h.rings = Some(from.try_into().unwrap_or_default());
                } else if is("+CCWA").is_some() {
                    h.call = true;
                } else if is("+CMTI").is_some() || is("+CDSI").is_some() {
                    h.sms = true;
                } else if let Some(v) = is("+CDS") {
                    // Older ones put the empty name in front.
                    h.report = values(v).last().and_then(|v| v.parse().ok());
                } else if let Some(v) = is("+CREG").or_else(|| is("+CEREG")).filter(|v| news(v)) {
                    _ = v;
                    h.net = true;
                } else if let Some(v) = is("+CTZV") {
                    let hint = time(v);
                    if let Some((unix, quarters)) = hint {
                        self.owner.time(unix, quarters);
                    }
                } else if is("+CPIN").is_some() && !own("AT+CPIN") {
                    // It says so when it starts, and when the SIM is taken out.
                    h.restarted |= self.set;
                } else {
                    return false;
                }
            }
        }
        self.ringing();
        true
    }

    /// Somebody calls: say so at once, also in the middle of something that takes long.
    fn ringing(&mut self) {
        let Some(number) = self.heard.rings.take() else { return };
        match &mut self.call {
            None => {
                self.call = Some(Call { number, how: How::Ringing });
                self.empty = 0;
            }
            Some(c) if c.how == How::Ringing && c.number.is_empty() && !number.is_empty() => c.number = number,
            _ => return,
        }
        if let Some(c) = &self.call {
            self.owner.call(c);
        }
    }

    // -- At work ----------------------------------------------------------------

    async fn serve(&mut self) -> Break {
        self.heard = Heard::default();
        self.due = Due::default();
        if let Err(b) = self.settings().await {
            return b;
        }
        // Whatever it said before belongs to its start.
        self.heard.restarted = false;
        self.set = true;
        loop {
            if let Err(b) = self.turn().await {
                return b;
            }
        }
    }

    /// Those that need no SIM. Some may be unknown to a modem; without the first ones nothing can be done.
    async fn settings(&mut self) -> Result<(), Break> {
        for must in ["ATE0", "AT+CMEE=1", "ATS0=0"] {
            // Twice: a byte may have been lost.
            if !self.set(must).await? && !self.set(must).await? {
                return Err(Break::Dead);
            }
        }
        for may in ["AT+CSCS=\"IRA\"", "AT+CLIP=1", "AT+CTZR=1", "AT+CREG=1", "AT+CEREG=1", "AT+COPS=3,0"] {
            self.set(may).await?;
        }
        Ok(())
    }

    /// Does one thing, or waits until there is one.
    async fn turn(&mut self) -> Result<(), Break> {
        if !self.owner.wanted() {
            return Err(Break::Off);
        }
        if self.heard.restarted {
            return Err(Break::Again);
        }
        let now = self.clock.now();
        let may_send = self.sim && self.radio.phase == Phase::Registered && self.call.is_none() && now >= self.due.send;
        if let Some(o) = self.owner.order(may_send) {
            return self.obey(o).await;
        }
        if self.heard.call || self.call.is_some() && now >= self.due.call {
            return self.look_at_calls().await;
        }
        if now >= self.due.sim {
            return self.look_at_sim().await;
        }
        if self.sim && (self.heard.net || now >= self.due.net) {
            return self.look_at_net().await;
        }
        if self.sim && self.call.is_none() {
            if self.holding.is_some() {
                if self.owner.kept() {
                    return self.forget().await;
                }
            } else if self.heard.sms || now >= self.due.sms {
                return self.collect().await;
            }
        }
        let mut until = self.due.sim;
        if self.sim {
            until = until.min(self.due.net).min(if self.holding.is_none() { self.due.sms } else { until });
            until = if self.due.send > now { until.min(self.due.send) } else { until };
        }
        if self.call.is_some() {
            until = until.min(self.due.call);
        }
        let until = until.max(now + 20);
        match select(self.wire.next(&self.clock, until), self.owner.changed()).await {
            Either::First(Some(Got::Line)) => {
                self.listen("");
            }
            _ => return Ok(()),
        }
        Ok(())
    }

    async fn obey(&mut self, o: Order) -> Result<(), Break> {
        match o {
            Order::Pin(pin) => {
                if matches!(self.radio.phase, Phase::Pin(_)) {
                    self.unlock(pin).await?;
                }
            }
            Order::Puk { puk, pin } => {
                if matches!(self.radio.phase, Phase::Puk(_)) && is_code(&puk) && is_code(&pin) {
                    self.ask(&["AT+CPIN=", &puk, ",", &pin], ANSWER, &mut |_| {}).await?;
                    self.due.sim = self.clock.now();
                }
            }
            Order::Dial(number) => return self.dial(number).await,
            Order::Answer => {
                if self.call.as_ref().is_some_and(|c| c.how == How::Ringing) {
                    self.ask(&["ATA"], CALLING, &mut |_| {}).await?;
                    self.heard.call = true;
                }
            }
            Order::HangUp => {
                if self.call.is_some() {
                    self.hanging = Some(0);
                    return self.hang_up().await;
                }
            }
            Order::Mute(on) => {
                self.set(if on { "AT+CMUT=1" } else { "AT+CMUT=0" }).await?;
            }
            // \[AT\] 7.2.20: 1 is the handset, 3 the loudspeaker. Which of them the board has is not known.
            Order::Speaker(on) => {
                self.set(if on { "AT+CSDVC=3" } else { "AT+CSDVC=1" }).await?;
            }
            Order::Tone(c) => {
                if self.call.is_some() && matches!(c, '0'..='9' | '*' | '#') {
                    self.ask(&["AT+VTS=", c.encode_utf8(&mut [0; 4])], ANSWER, &mut |_| {}).await?;
                }
            }
            Order::Send { id, to, text } => {
                let done = self.send(id, &to, &text).await;
                // Whatever has happened, this one is not to be left without a word.
                let fate = *done.as_ref().unwrap_or(&if self.gone { Fate::Perhaps } else { Fate::Later });
                if fate == Fate::Later {
                    self.due.send = self.clock.now() + SEND_AGAIN;
                }
                self.owner.sent(id, fate);
                done?;
            }
        }
        Ok(())
    }

    // -- The SIM, 27.007, 8.3 -----------------------------------------------------

    async fn look_at_sim(&mut self) -> Result<(), Break> {
        self.due.sim = self.clock.now() + if self.sim { NET_EVERY } else { SIM_EVERY };
        let mut said = String::<16>::new();
        let mut each = |l: &str| {
            if let Some(v) = after(l, "+CPIN") {
                said = v.try_into().unwrap_or_default();
            }
        };
        let a = self.ask(&["AT+CPIN?"], ANSWER, &mut each).await?;
        let phase = match (a, said.as_str()) {
            (Answer::Ok, "READY") => {
                if !self.sim {
                    self.sim = self.messages().await?;
                    (self.due.net, self.due.sms) = (0, 0);
                    self.failures = 0;
                    if self.radio.phase != Phase::Registered {
                        self.tell(Phase::Searching);
                    }
                }
                return Ok(());
            }
            (Answer::Ok, "SIM PIN") => Phase::Pin(self.tries(0).await?),
            (Answer::Ok, "SIM PUK") => Phase::Puk(self.tries(1).await?),
            (Answer::Error(Some(10)), _) => Phase::NoSim,
            // Busy: it has just been given power.
            (Answer::Error(Some(14)) | Answer::Silent, _) => return Ok(()),
            (Answer::Error(Some(_)), _) => Phase::BadSim,
            // \[AT\] 6.2.2: it is bound to another device or network, or broken.
            (Answer::Ok, s) if s.starts_with("PH-") || s == "SIM CRASH" => Phase::BadSim,
            // An answer that was cut.
            _ => {
                self.due.sim = self.clock.now() + 500;
                return Ok(());
            }
        };
        if self.sim {
            // It was taken out, or put in anew.
            return Err(Break::Again);
        }
        self.failures = 0;
        self.tell(phase);
        // After a start in between, the one that was right just now, and only while a mistake would cost nothing.
        if phase == Phase::Pin(Some(3))
            && let Some(pin) = self.pin.take()
        {
            self.unlock(pin).await?;
        }
        Ok(())
    }

    /// \[AT\] 6.2.8: how often a code can still be tried.
    async fn tries(&mut self, which: usize) -> Result<Option<u8>, Break> {
        let mut left = None;
        let mut each = |l: &str| {
            if let Some(v) = after(l, "+SPIC") {
                left = number(v, which).and_then(|n| u8::try_from(n).ok());
            }
        };
        self.ask(&["AT+SPIC"], ANSWER, &mut each).await?;
        Ok(left)
    }

    /// Once. Without an answer nobody knows whether a try was used up, so the next look asks for that.
    async fn unlock(&mut self, pin: String<8>) -> Result<(), Break> {
        if !is_code(&pin) {
            return Ok(());
        }
        // Without quotes, as in the example of \[AT\] 6.2.2.
        let a = self.ask(&["AT+CPIN=", &pin], ANSWER, &mut |_| {}).await?;
        self.pin = (a == Answer::Ok).then_some(pin);
        self.due.sim = self.clock.now() + if a == Answer::Ok { 500 } else { 0 };
        Ok(())
    }

    // -- The network, 27.007, 7 ---------------------------------------------------

    async fn look_at_net(&mut self) -> Result<(), Break> {
        self.heard.net = false;
        self.due.net = self.clock.now() + NET_EVERY;
        let mut best = 0;
        for (ask, name) in [("AT+CREG?", "+CREG"), ("AT+CEREG?", "+CEREG")] {
            let (mut mode, mut stat) = (None, None);
            let mut each = |l: &str| {
                if let Some(v) = after(l, name) {
                    (mode, stat) = (number(v, 0), number(v, 1));
                }
            };
            self.ask(&[ask], ANSWER, &mut each).await?;
            // We set 1. Only a start sets it back.
            if mode == Some(0) && stat.is_some() {
                if !self.set(if name == "+CREG" { "AT+CREG=1" } else { "AT+CEREG=1" }).await? {
                    continue;
                }
                self.heard.restarted = true;
            }
            let rank = |s: u32| match s {
                1 | 6 => 4,
                5 | 7 => 3,
                3 => 2,
                _ => 1,
            };
            if let Some(s) = stat.filter(|s| rank(*s) > rank(best)) {
                best = s;
            }
        }
        if !matches!(best, 1 | 5 | 6 | 7) {
            // While it searches it finds something at any moment, and may not say so.
            self.due.net = self.clock.now() + AGAIN;
            self.tell(if best == 3 { Phase::Denied } else { Phase::Searching });
            return Ok(());
        }
        let mut bars = None;
        let mut each = |l: &str| {
            if let Some(v) = after(l, "+CSQ").and_then(|v| number(v, 0)) {
                // 27.007, 8.5: steps of 2 dBm from -113. The bars are ours.
                bars = match v {
                    0..=1 => Some(0),
                    2..=9 => Some(1),
                    10..=14 => Some(2),
                    15..=19 => Some(3),
                    20..=31 => Some(4),
                    _ => None,
                };
            }
        };
        self.ask(&["AT+CSQ"], ANSWER, &mut each).await?;
        let mut operator = String::new();
        let mut each = |l: &str| {
            if let Some(v) = after(l, "+COPS").and_then(|v| values(v).nth(2)) {
                operator = v[..v.floor_char_boundary(24)].try_into().unwrap_or_default();
            }
        };
        self.ask(&["AT+COPS?"], ANSWER, &mut each).await?;
        let r = Radio { phase: Phase::Registered, operator, bars, roaming: matches!(best, 5 | 7) };
        if r != self.radio {
            self.radio = r;
            self.owner.radio(&self.radio);
        }
        // From now on: with a modem that is slow nothing else would have its turn.
        self.due.net = self.clock.now() + NET_EVERY;
        Ok(())
    }

    // -- Calls, 27.007, 6 and 7 ----------------------------------------------------

    fn no_call(&mut self, why: Ended) {
        self.hanging = None;
        self.waved = false;
        self.heard.why = None;
        if self.call.take().is_some() {
            self.owner.ended(why);
        }
    }

    async fn dial(&mut self, number: Who) -> Result<(), Break> {
        if self.call.is_some() {
            return Ok(());
        }
        if !is_number(&number) {
            // A code of the network can redirect all calls: not by accident.
            self.owner.ended(Ended::Refused);
            return Ok(());
        }
        let call = Call { number, how: How::Dialing };
        self.owner.call(&call);
        self.call = Some(call.clone());
        self.empty = 0;
        self.heard.why = None;
        // The semicolon makes it a call and not a data connection.
        match self.ask(&["ATD", &call.number, ";"], CALLING, &mut |_| {}).await? {
            Answer::Error(_) => self.no_call(Ended::Refused),
            Answer::Ended(e) => self.no_call(if e == Ended::Over { Ended::Refused } else { e }),
            _ => self.due.call = self.clock.now() + CALL_EVERY,
        }
        Ok(())
    }

    /// Until it is true: the microphone of a call that goes on is open.
    async fn hang_up(&mut self) -> Result<(), Break> {
        let Some(n) = self.hanging else { return Ok(()) };
        if n >= 4 {
            return Err(Break::Dead);
        }
        self.hanging = Some(n + 1);
        self.set("AT+CHUP").await?;
        self.heard.call = true;
        Ok(())
    }

    async fn look_at_calls(&mut self) -> Result<(), Break> {
        self.heard.call = false;
        self.due.call = self.clock.now() + CALL_EVERY;
        let (mut ours, mut waiting, mut odd): (Option<Call>, Option<Who>, bool) = (None, None, false);
        let mut each = |l: &str| {
            let Some(v) = after(l, "+CLCC") else {
                odd = true;
                return;
            };
            let from: Who = values(v).nth(5).unwrap_or("").try_into().unwrap_or_default();
            let how = match (number(v, 2), number(v, 3)) {
                // Not a voice: a data connection is in this list as well.
                (Some(_), Some(1..)) => return,
                (Some(0 | 1), Some(0)) => How::Active,
                (Some(2), Some(0)) => How::Dialing,
                (Some(3), Some(0)) => How::Alerting,
                (Some(4), Some(0)) => How::Ringing,
                (Some(5), Some(0)) => {
                    waiting = Some(from);
                    return;
                }
                (Some(6), Some(0)) => return,
                _ => {
                    odd = true;
                    return;
                }
            };
            // Two: the one that rings is not ours.
            match &ours {
                Some(_) if how == How::Ringing => waiting = Some(from),
                Some(c) if c.how != How::Ringing => {}
                _ => {
                    if let Some(c) = ours.replace(Call { number: from, how }) {
                        waiting = Some(c.number);
                    }
                }
            }
        };
        let a = self.ask(&["AT+CLCC"], ANSWER, &mut each).await?;
        if a != Answer::Ok || odd {
            return Ok(());
        }
        if let Some(from) = waiting {
            // Whoever calls hears "busy", 27.007, 7.13. We hold no call that this could end.
            self.set("AT+CHLD=0").await?;
            if !core::mem::replace(&mut self.waved, true) {
                self.owner.missed(&from);
            }
        } else {
            self.waved = false;
        }
        let Some(mut new) = ours else {
            if self.call.is_some() {
                self.empty += 1;
                // Once can be a line that was lost.
                if self.empty >= 2 {
                    let why = self.heard.why.unwrap_or(Ended::Over);
                    self.no_call(why);
                } else {
                    self.due.call = self.clock.now() + 200;
                }
            }
            return Ok(());
        };
        self.empty = 0;
        if self.hanging.is_some() {
            return self.hang_up().await;
        }
        if let Some(c) = &self.call
            && new.number.is_empty()
        {
            new.number = c.number.clone();
        }
        if self.call.as_ref() != Some(&new) {
            self.owner.call(&new);
            self.call = Some(new);
        }
        Ok(())
    }

    // -- Messages, 27.005 ------------------------------------------------------------

    /// The settings that need the SIM. False if it is not ready for them.
    async fn messages(&mut self) -> Result<bool, Break> {
        // Messages as octets: text mode says too little about long ones.
        if !self.set("AT+CMGF=0").await? {
            return Ok(false);
        }
        // The modem's own store has 180 places, a SIM perhaps ten. The old ones on the SIM stay where they are.
        if !self.set("AT+CPMS=\"ME\",\"ME\",\"ME\"").await? {
            self.set("AT+CPMS=\"SM\",\"SM\",\"SM\"").await?;
        }
        // Keep what comes and say where; reports come directly, 3.4.1.
        if !self.set("AT+CNMI=2,1,0,1,0").await? {
            self.set("AT+CNMI=1,1,0,1,0").await?;
        }
        Ok(true)
    }

    async fn send(&mut self, id: u32, to: &str, text: &str) -> Result<Fate, Break> {
        let Some(m) = Submit::new(text).filter(|_| is_number(to)) else { return Ok(Fate::Refused) };
        self.reference = self.reference.wrapping_add(1);
        self.left.retain(|l| l.id != id);
        self.gone = false;
        for i in 0..m.parts() {
            // Once a part has left, the whole can only be sent again by somebody who knows.
            let not_yet = |f: Fate| if i > 0 { Fate::Perhaps } else { f };
            let Some(n) = m.write(to, self.reference, i, true, self.pdu) else { return Ok(Fate::Refused) };
            let Some(out) = &mut self.out else { return Ok(not_yet(Fate::Later)) };
            out.clear();
            for b in &self.pdu[..n] {
                _ = write!(out, "{b:02X}");
            }
            let mut len = String::<4>::new();
            _ = write!(len, "{}", n - 1);
            match self.ask(&["AT+CMGS=", &len], ANSWER, &mut |_| {}).await? {
                Answer::Prompt => {}
                Answer::Error(code) => {
                    // It did not even ask for the message.
                    return Ok(not_yet(if refused(code) == Fate::Refused { Fate::Refused } else { Fate::Later }));
                }
                _ => {
                    // Escape, 3.5.1: whatever it waits for, there will be none.
                    self.wire.write(&self.clock, &["\x1b"]).await;
                    return Ok(not_yet(Fate::Later));
                }
            }
            let mut given = None;
            let mut each = |l: &str| {
                if let Some(v) = after(l, "+CMGS") {
                    given = number(v, 0).and_then(|n| u8::try_from(n).ok());
                }
            };
            self.gone = true;
            let digits = self.out.as_ref().map_or("", |o| o.as_str());
            self.wire.write(&self.clock, &[digits, "\x1a"]).await;
            match self.hear("AT+CMGS", SENDING, &mut each).await? {
                Answer::Ok => {}
                Answer::Error(code) => return Ok(not_yet(refused(code))),
                // The number alone means that the network has it.
                _ if given.is_some() => {}
                _ => return Ok(Fate::Perhaps),
            }
            if let Some(reference) = given {
                if self.left.is_full() {
                    self.left.remove(0);
                }
                _ = self.left.push(Left { id, reference, to: tail(to), arrived: false });
            }
        }
        Ok(Fate::Sent)
    }

    fn reported(&mut self, r: &pdu::Report) {
        let to = tail(&r.to);
        // The latest with this number: they begin anew after 255.
        let Some(l) = self.left.iter_mut().rev().find(|l| (l.reference, l.to) == (r.reference, to)) else { return };
        let id = l.id;
        match r.status {
            Status::Trying => return,
            Status::Delivered => {
                l.arrived = true;
                if self.left.iter().any(|l| l.id == id && !l.arrived) {
                    return;
                }
                self.owner.sent(id, Fate::Delivered);
            }
            Status::Failed => self.owner.sent(id, Fate::Undelivered),
        }
        self.left.retain(|l| l.id != id);
    }

    /// Looks through the store, and gives the owner one message of it.
    async fn collect(&mut self) -> Result<(), Break> {
        self.heard.sms = false;
        self.due.sms = self.clock.now() + SMS_EVERY;
        let Some(table) = self.table.take() else { return Ok(()) };
        table.clear();
        // Those that nobody has to see, and reports.
        let mut useless: Vec<u16, 16> = Vec::new();
        let mut reports: Vec<pdu::Report, 8> = Vec::new();
        let (mut at, mut odd) = (None, false);
        let mut each = |l: &str| {
            if let Some(v) = after(l, "+CMGL") {
                let index = number(v, 0).and_then(|n| u16::try_from(n).ok()).filter(|i| *i != 0);
                let len = values(v).last().and_then(|v| v.parse::<usize>().ok());
                odd |= at.is_some();
                at = index.zip(len);
                return;
            }
            let (Some((index, len)), mut b) = (at.take(), [0; pdu::MAX]) else { return };
            let m = pdu::unhex(l, &mut b).and_then(|n| pdu::parse(&b[..n], len));
            match m {
                Some(Pdu::Deliver(d)) if !d.silent => table.put(index, &d),
                Some(Pdu::Deliver(_)) => _ = useless.push(index),
                Some(Pdu::Report(r)) => {
                    if useless.push(index).is_ok() {
                        _ = reports.push(r);
                    }
                }
                Some(Pdu::Other) => {}
                None => odd = true,
            }
        };
        let a = self.ask(&["AT+CMGL=4"], LISTING, &mut each).await;
        self.table = Some(table);
        let a = a?;
        for r in &reports {
            self.reported(r);
        }
        for i in useless {
            self.delete(i).await?;
        }
        if a != Answer::Ok || odd || at.is_some() {
            // A line was cut, or the store is not ready.
            self.due.sms = self.clock.now() + AGAIN;
        }
        let (stuck, now) = (&self.stuck, self.owner.unix());
        let next = self.table.as_mut().and_then(|t| {
            t.drop_these(|f| stuck.contains(f));
            t.next(now)
        });
        let Some(set) = next else { return Ok(()) };
        // There may be more.
        self.due.sms = self.clock.now();
        if !self.give(&set).await? {
            self.due.sms = self.clock.now() + AGAIN;
            return Ok(());
        }
        self.holding = Some(set);
        Ok(())
    }

    /// Reads a message again, all its parts, and gives it to the owner.
    async fn give(&mut self, set: &Set) -> Result<bool, Break> {
        self.text.clear();
        let mut units = gsm::Units::default();
        let (mut from, mut how) = (Who::new(), Body::Whole);
        for index in &set.parts {
            if *index == 0 {
                how = Body::Cut;
                _ = self.text.push('…');
                continue;
            }
            let mut place = String::<6>::new();
            _ = write!(place, "{index}");
            let (mut len, mut line) = (None, None);
            // The line is as long as nothing else: it goes where an outgoing one would be.
            let Some(out) = self.out.take() else { return Ok(false) };
            let mut each = |l: &str| {
                if let Some(v) = after(l, "+CMGR") {
                    len = values(v).last().and_then(|v| v.parse::<usize>().ok());
                } else if len.is_some() && line.is_none() {
                    out.clear();
                    line = Some(out.push_str(l).is_ok());
                }
            };
            let a = self.ask(&["AT+CMGR=", &place], ANSWER, &mut each).await;
            let n = pdu::unhex(out, self.pdu);
            self.out = Some(out);
            let (Answer::Ok, Some(len), Some(true)) = (a?, len, line) else { return Ok(false) };
            let Some(n) = n else { return Ok(false) };
            let Some(Pdu::Deliver(d)) = pdu::parse(&self.pdu[..n], len) else { return Ok(false) };
            if d.alphabet == pdu::Alphabet::Data {
                how = Body::Data;
            }
            let text = &mut *self.text;
            // A line's end is one character here.
            d.letters(&mut units, |c| _ = text.push(if c == '\r' { '\n' } else { c }));
            from = d.from;
        }
        if let Some(c) = units.end() {
            _ = self.text.push(c);
        }
        Ok(self.owner.message(&from, set.sent, self.text, how))
    }

    /// The owner has it: the modem need not.
    async fn forget(&mut self) -> Result<(), Break> {
        let Some(set) = self.holding.take() else { return Ok(()) };
        for f in &set.all {
            if !self.delete(f.index).await? {
                if self.stuck.is_full() {
                    self.stuck.remove(0);
                }
                _ = self.stuck.push(*f);
            }
        }
        self.due.sms = self.clock.now();
        Ok(())
    }

    async fn delete(&mut self, index: u16) -> Result<bool, Break> {
        let mut place = String::<6>::new();
        _ = write!(place, "{index}");
        let a = self.ask(&["AT+CMGD=", &place], ANSWER, &mut |_| {}).await?;
        // Whatever is not there any more is gone as well: 321, no such place.
        Ok(matches!(a, Answer::Ok | Answer::Error(Some(321))))
    }
}

fn is_code(s: &str) -> bool {
    (4..=8).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

/// \[AT\] 4.2.12: the zone, then the date and the time at Greenwich.
fn time(v: &str) -> Option<(u32, i8)> {
    let mut v = values(v);
    let quarters: i8 = v.next()?.parse().ok()?;
    let three = |s: &str, by: char| {
        let mut f = s.split(by).map(|n| n.parse::<u32>().ok());
        Some((f.next()??, f.next()??, f.next()??))
    };
    let ((year, month, day), (hour, minute, second)) = (three(v.next()?, '/')?, three(v.next()?, ':')?);
    let unix = pdu::seconds(year % 100, month, day, hour, minute, second, 0)?;
    (quarters.unsigned_abs() <= 56).then_some((unix, quarters))
}

const _: () = assert!(LONGEST > 2 * pdu::MAX);

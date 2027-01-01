//! HandOS's side of a running app.
//!
//! A [`Session`] belongs to the interface task. [`Session::poll`] never
//! waits: it takes what Rune has sent, performs calls with the help of
//! [`Services`], and keeps the last page. Whether a function is allowed is
//! decided here and not in the Rune image, for each call again.

use crate::bytes::{Reader, Text, Writer};
use crate::calls::{Call, Permission, Permissions};
use crate::link::{Link, LinkError};
use crate::msg::{
    Act, CallHead, Compiled, Event, MESSAGE_MAX, Problem, Purpose, Run, STATE_MAX, Trouble, from_rune, to_rune,
};
use crate::page::{Page, Place};
use crate::value::{Item, is_value};

/// A sentence for the owner of the device.
pub type Sentence = Text<96>;

/// Which records.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Event,
    Contact,
    Task,
    Note,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pick<'a> {
    All,
    /// Those that contain the text, as in Find.
    Find(&'a str),
    Id(i64),
    /// Events of a day by time, repeats included.
    Day(i64),
}

/// A record as apps see it. Times are local seconds since 1970, days count
/// from the same day. What an app leaves out is empty or 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Record<'a> {
    Event { id: i64, title: &'a str, start: i64, end: i64, place: &'a str, note: &'a str },
    Contact { id: i64, name: &'a str, phone: &'a str, email: &'a str, mesh: &'a str, note: &'a str },
    Task { id: i64, title: &'a str, done: bool, due: Option<i64>, priority: i64, note: &'a str },
    Note { id: i64, title: &'a str, text: &'a str },
}

impl<'a> Record<'a> {
    fn write(&self, w: &mut Writer<'_>) {
        use Item::{Bool, Int, Text};
        match *self {
            Record::Event { id, title, start, end, place, note } => {
                w.item(Item::Record(6)).pair("id", Int(id)).pair("title", Text(title)).pair("start", Int(start));
                w.pair("end", Int(end)).pair("place", Text(place)).pair("note", Text(note));
            }
            Record::Contact { id, name, phone, email, mesh, note } => {
                w.item(Item::Record(6)).pair("id", Int(id)).pair("name", Text(name)).pair("phone", Text(phone));
                w.pair("email", Text(email)).pair("mesh", Text(mesh)).pair("note", Text(note));
            }
            Record::Task { id, title, done, due, priority, note } => {
                w.item(Item::Record(6)).pair("id", Int(id)).pair("title", Text(title)).pair("done", Bool(done));
                w.pair("due", Int(due.unwrap_or(0))).pair("priority", Int(priority)).pair("note", Text(note));
            }
            Record::Note { id, title, text } => {
                w.item(Item::Record(3)).pair("id", Int(id)).pair("title", Text(title)).pair("text", Text(text));
            }
        }
    }

    /// From an app's object. Keys of the app's own are passed over; one of
    /// ours with a value of another kind is an error.
    fn read(kind: Kind, r: &mut Reader<'a>) -> Result<Self, Sentence> {
        let mut texts = [""; 5];
        let mut ints = [0; 4];
        let mut done = false;
        let mut bad = None;
        let names: ([&str; 5], [&str; 4]) = match kind {
            Kind::Event => (["title", "place", "note", "", ""], ["id", "start", "end", ""]),
            Kind::Contact => (["name", "phone", "email", "mesh", "note"], ["id", "", "", ""]),
            Kind::Task => (["title", "note", "", "", ""], ["id", "due", "priority", ""]),
            Kind::Note => (["title", "text", "", "", ""], ["id", "", "", ""]),
        };
        let place = |all: &[&str], key: &str| all.iter().position(|n| *n == key && !key.is_empty());
        let sound = r.record(|key, mut v| {
            let fine = if let Some(i) = place(&names.0, key) {
                v.string().map(|s| texts[i] = s).is_some()
            } else if let Some(i) = place(&names.1, key) {
                v.int().map(|n| ints[i] = n).is_some()
            } else if key == "done" && kind == Kind::Task {
                matches!(v.item(), Some(Item::Bool(b)) if { done = b; true })
            } else {
                true
            };
            if !fine {
                bad = Some(key);
            }
        });
        if sound.is_none() {
            return Err("A record has to be an object, like #{ title: \"Tea\" }".into());
        }
        if let Some(key) = bad {
            let mut s = Sentence::new("The value of ");
            s.push(key);
            s.push(" is of the wrong kind");
            return Err(s);
        }
        let id = ints[0];
        Ok(match kind {
            Kind::Event => Record::Event {
                id,
                title: texts[0],
                place: texts[1],
                note: texts[2],
                start: ints[1],
                end: ints[2].max(ints[1]),
            },
            Kind::Contact => {
                Record::Contact { id, name: texts[0], phone: texts[1], email: texts[2], mesh: texts[3], note: texts[4] }
            }
            Kind::Task => Record::Task {
                id,
                title: texts[0],
                note: texts[1],
                due: Some(ints[1]).filter(|d| *d != 0),
                priority: ints[2].clamp(0, 5),
                done,
            },
            Kind::Note => Record::Note { id, title: texts[0], text: texts[1] },
        })
    }
}

/// Work whose result comes later, by [`Session::answer`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Later<'a> {
    /// The owner chooses a file.
    OpenFile,
    /// The owner chooses a folder.
    OpenFolder,
    /// A file of the folder that the owner chose last in this run.
    ReadFile {
        name: &'a str,
    },
    SaveFile {
        name: &'a str,
        text: &'a str,
    },
    Position,
    /// Record into this app's folder.
    Record {
        seconds: u32,
    },
    /// Only `https`, and with a checked certificate. `body`: send it.
    Fetch {
        url: &'a str,
        body: Option<&'a str>,
    },
    /// Opens the message; the owner sends it or not.
    WriteMessage {
        to: &'a str,
        text: &'a str,
    },
}

/// The result of something from [`Later`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Answer<'a> {
    /// The owner chose Cancel.
    Cancelled,
    /// Saved, sent.
    Done,
    File {
        name: &'a str,
        text: &'a str,
    },
    /// The names of its files, one to a line.
    Folder {
        name: &'a str,
        files: &'a str,
    },
    Place(Place),
    /// What is in a file, or the name of a recording.
    Text(&'a str),
    Fetched {
        status: u16,
        text: &'a str,
    },
    /// Why not, in a sentence.
    Failed(&'a str),
}

/// Where an app comes from. HandOS keeps this beside the app, never in it: a
/// file cannot say that it is one's own, and [`crate::package`] does not know
/// this. Opening the source and accepting it makes an app one's own.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Origin {
    /// Written on this device, or accepted.
    Own,
    /// From someone else. It never gets private records, and while it runs
    /// HandOS asks neither for the PIN nor for the vault.
    #[default]
    Foreign,
}

/// What the rest of HandOS does for the app of this session. Everything
/// returns at once.
pub trait Services {
    /// A program is about to start; nothing of it runs yet. For
    /// [`Origin::Foreign`]: close the vault and the private records, wipe
    /// their keys from memory, and empty the clipboard, before returning.
    fn begins(&mut self, origin: Origin);
    /// The program has ended, and nothing of it runs any more. It comes once
    /// for each [`Services::begins`], however the program ended. For
    /// [`Origin::Foreign`]: empty the clipboard; the PIN may be asked for
    /// again.
    fn ended(&mut self, origin: Origin);

    /// Whether this HandOS can do that at all. If not, the app gets the
    /// refusal [`CANNOT`], and the owner is not asked for a permission that
    /// would be of no use. Every HandOS can do [`Call::UiToast`], which shows
    /// such refusals. The answer stays the same while an app runs.
    fn can(&self, _call: Call) -> bool {
        true
    }

    /// What the owner decided for this app before; `None` if never asked.
    /// `what` is the host for [`Permission::Http`], else empty.
    fn allowed(&self, p: Permission, what: &str) -> Option<bool>;
    /// The owner decided now.
    fn allow(&mut self, p: Permission, what: &str, yes: bool);

    /// Gives the records from number `from` on until `put` says that it is
    /// full, which it is before it takes the record. Private ones only if
    /// `private` and if the device is unlocked.
    fn records(&self, kind: Kind, pick: Pick<'_>, private: bool, from: usize, put: &mut dyn FnMut(&Record<'_>) -> bool);
    /// Gives the new id.
    fn add(&mut self, r: &Record<'_>) -> Result<i64, Sentence>;
    fn change(&mut self, r: &Record<'_>) -> Result<(), Sentence>;
    fn remove(&mut self, kind: Kind, id: i64) -> Result<(), Sentence>;

    /// A file in the app's folder. Names are checked before.
    fn load(&self, name: &str, put: &mut dyn FnMut(&[u8]));
    fn store(&mut self, name: &str, data: &[u8]) -> Result<(), Sentence>;
    fn forget(&mut self, name: &str);
    fn names(&self, put: &mut dyn FnMut(&str));

    /// "Thu 24 Dec", in the owner's language.
    fn date(&self, day: i64) -> Text<32>;
    fn alarm(&mut self, time: i64, text: &str) -> Result<(), Sentence>;
    fn cancel_alarms(&mut self);
    fn wake(&mut self, time: i64) -> Result<(), Sentence>;

    fn last_place(&self) -> Option<Place>;
    fn show_place(&mut self, p: Place, text: &str);
    /// Hundredths of g; `None` without the sensor.
    fn motion(&self) -> Option<[i32; 3]>;
    fn steps(&self) -> i64;
    fn battery(&self) -> i64;
    /// `None` if there is no part of that name in any model.
    fn has(&self, part: &str) -> Option<bool>;
    /// Milliseconds on, off, on and so on; two seconds together at most.
    fn buzz(&mut self, times: &[u16]);
    fn beep(&mut self, hertz: u16, ms: u16);
    fn play(&mut self, name: &str) -> Result<(), Sentence>;
    /// Never a copied password.
    fn clip(&self, put: &mut dyn FnMut(&str));
    fn set_clip(&mut self, text: &str);

    fn banner(&mut self, text: &str);
    fn badge(&mut self, n: u16);
    /// Opens another app. False if there is none of that name.
    fn open_app(&mut self, name: &str) -> bool;

    /// Begins something; the result goes to [`Session::answer`] with this
    /// number. It may be asked for again before that.
    fn begin(&mut self, number: u32, what: Later<'_>);

    /// A line that the program printed, and the line of its text where that
    /// is; 0 if unknown.
    fn printed(&mut self, _line: u32, _text: &str) {}
    /// An error or a warning. Several can come for one run.
    fn problem(&mut self, _p: &Problem<'_>) {}
    fn compiled(&mut self, _c: &Compiled) {}
    /// Keep this for the next start.
    fn keep(&mut self, _state: &[u8]) {}
}

/// A question that is on the screen, over the page.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Question {
    pub number: u32,
    pub what: Asked,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Asked {
    /// The program asks; the text on the button that agrees.
    Confirm { text: Text<200>, verb: Text<20> },
    /// The program wants a line of text.
    Input { label: Text<60>, text: Text<200> },
    /// HandOS asks: may this app do that? With the host, if it is about one.
    Permit { permission: Permission, what: Text<64> },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Phase {
    #[default]
    Idle,
    /// Compiling, or before the first page.
    Starting,
    Open,
    /// A handler has run for long: offer Wait and Stop.
    Slow,
    /// Saving its state.
    Closing,
    /// Ended by itself or on request.
    Ended,
    /// Ended by an error, which was given to [`Services::problem`].
    Failed,
    /// Rune itself does not answer or is damaged. Replace it, see
    /// [`Session::buried`].
    Dead,
}

/// Milliseconds that Rune has for ending a run before it counts as dead.
const PATIENCE: u64 = 3000;
const QUESTIONS: usize = 4;

/// One app in front. The buffers are [`MESSAGE_MAX`] long. What it sends is
/// written straight into the ring, see [`Link::compose`].
#[derive(Debug)]
pub struct Session<'b> {
    link: Link<'b>,
    inbox: &'b mut [u8],
    page: &'b mut [u8],
    page_len: usize,
    /// Counts pages, to see when there is a new one.
    pages: u32,
    unshown: bool,
    run: u32,
    phase: Phase,
    uses: Permissions,
    origin: Origin,
    /// [`Services::begins`] was called, and [`Services::ended`] not yet.
    begun: bool,
    event: u32,
    waiting: u8,
    slow_line: u32,
    /// Nothing may be changed: [`Purpose::Line`].
    only_reads: bool,
    questions: [Option<Question>; QUESTIONS],
    toast: Option<Sentence>,
    /// When a stop or a close was asked for.
    ending: Option<u64>,
}

impl<'b> Session<'b> {
    #[must_use]
    pub fn new(link: Link<'b>, inbox: &'b mut [u8], page: &'b mut [u8]) -> Self {
        Self {
            link,
            inbox,
            page,
            page_len: 0,
            pages: 0,
            unshown: false,
            run: 0,
            phase: Phase::Idle,
            uses: Permissions::default(),
            origin: Origin::Foreign,
            begun: false,
            event: 0,
            waiting: 0,
            slow_line: 0,
            only_reads: false,
            questions: [None; QUESTIONS],
            toast: None,
            ending: None,
        }
    }

    /// Starts a program; `run.run` is filled in here. `uses` is the list in
    /// the app's file: nothing else can be asked for. `origin` is HandOS's own
    /// knowledge, see [`Origin`].
    ///
    /// # Errors
    ///
    /// While another one runs, or if the message does not fit.
    pub fn start(
        &mut self,
        run: &Run<'_>,
        uses: Permissions,
        origin: Origin,
        s: &mut dyn Services,
    ) -> Result<(), LinkError> {
        if !matches!(self.phase, Phase::Idle | Phase::Ended | Phase::Failed) {
            return Err(LinkError::Full);
        }
        let number = self.run.wrapping_add(1).max(1);
        let mut message = self.link.compose(MESSAGE_MAX);
        Run { run: number, ..*run }.write(&mut message.writer);
        if message.writer.is_full() {
            return Err(LinkError::TooLong);
        }
        // First everything is locked, then the program is handed over.
        s.begins(origin);
        if let Err(e) = message.send(to_rune::RUN) {
            s.ended(origin);
            return Err(e);
        }
        (self.origin, self.begun) = (origin, true);
        (self.run, self.uses, self.phase, self.page_len) = (number, uses, Phase::Starting, 0);
        (self.waiting, self.questions, self.toast, self.ending) = (0, [None; QUESTIONS], None, None);
        self.unshown = false;
        self.only_reads = run.purpose == Purpose::Line;
        self.pages += 1;
        Ok(())
    }

    /// Where the app that runs comes from; `None` if none runs. While it is
    /// [`Origin::Foreign`], ask for neither the PIN nor the vault.
    #[must_use]
    pub fn origin(&self) -> Option<Origin> {
        self.begun.then_some(self.origin)
    }

    /// What the app's file says that it may ask for.
    #[must_use]
    pub fn uses(&self) -> Permissions {
        self.uses
    }

    /// Tells that the program is gone, once. In [`Phase::Dead`] it may still
    /// run: [`Session::buried`] says when it does not.
    fn end(&mut self, s: &mut dyn Services) {
        if core::mem::take(&mut self.begun) {
            s.ended(self.origin);
        }
    }

    /// After [`Phase::Dead`]: the thread of Rune has ended, its memory is
    /// wiped, and `link` was made after that by [`Link::create`]; it may lie in
    /// the same words. The phase is [`Phase::Failed`] then, and a program can be
    /// started. The new Rune may run already. Does nothing in any other phase.
    pub fn buried(&mut self, s: &mut dyn Services, link: Link<'b>) {
        if self.phase == Phase::Dead {
            self.end(s);
            self.link = link;
            (self.phase, self.ending) = (Phase::Failed, None);
            (self.waiting, self.questions) = (0, [None; QUESTIONS]);
        }
    }

    #[must_use]
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// On [`Phase::Slow`]: the first line of the function that HandOS called and
    /// that works for so long; 0 if unknown. The program itself may be in one that it calls.
    #[must_use]
    pub fn slow_line(&self) -> u32 {
        self.slow_line
    }

    /// Handlers that wait for something: the title says "Working…".
    #[must_use]
    pub fn is_working(&self) -> bool {
        self.waiting > 0
    }

    /// The page to be shown, and a number that changes with it.
    #[must_use]
    pub fn page(&self) -> Option<(Page<'_>, u32)> {
        if self.page_len == 0 {
            return None;
        }
        Some((Page::read(self.page.get(..self.page_len)?)?, self.pages))
    }

    /// The question that lies over the page now.
    #[must_use]
    pub fn question(&self) -> Option<&Question> {
        self.questions.iter().flatten().next()
    }

    /// A line to show for a moment.
    pub fn take_toast(&mut self) -> Option<Sentence> {
        self.toast.take()
    }

    /// The page is on the screen: Rune may send the next one. This keeps a
    /// moving program at the pace of the display.
    pub fn shown(&mut self) {
        if core::mem::take(&mut self.unshown) {
            self.tell(to_rune::SHOWN, &[&self.run.to_le_bytes()]);
        }
    }

    /// Something else covers the app, or no longer: its clock stands still.
    pub fn cover(&mut self, covered: bool) {
        self.tell(to_rune::COVER, &[&self.run.to_le_bytes(), &[covered.into()]]);
    }

    /// Tells the program what the owner did on the page. False if it is lost,
    /// because the program does not keep up. Gives the event's number.
    pub fn event(&mut self, act: Act<'_>) -> Option<u32> {
        if !matches!(self.phase, Phase::Open | Phase::Slow) {
            return None;
        }
        let shape = self.page()?.0.head.shape;
        let number = self.event.wrapping_add(1);
        let mut message = self.link.compose(MESSAGE_MAX);
        Event { run: self.run, shape, number, act }.write(&mut message.writer);
        message.send(to_rune::EVENT).ok()?;
        self.event = number;
        Some(number)
    }

    /// Answers a [`Asked::Confirm`] or [`Asked::Permit`].
    pub fn agree(&mut self, s: &mut dyn Services, yes: bool) {
        if matches!(self.question(), Some(q) if matches!(q.what, Asked::Input { .. })) {
            return;
        }
        let Some(q) = self.take_question() else { return };
        if let Asked::Permit { permission, what } = &q.what {
            s.allow(*permission, what, yes);
            // Another handler may have asked for the same meanwhile.
            for i in 0..self.questions.len() {
                if let Some(same) = self.questions[i].take_if(|o| o.what == q.what) {
                    self.reply(same.number, |w| _ = w.item(Item::Ok).item(Item::Bool(yes)));
                }
            }
        }
        self.reply(q.number, |w| _ = w.item(Item::Ok).item(Item::Bool(yes)));
    }

    /// Answers a [`Asked::Input`]; `None` for Cancel.
    pub fn enter(&mut self, text: Option<&str>) {
        if !matches!(self.question(), Some(q) if matches!(q.what, Asked::Input { .. })) {
            return;
        }
        let Some(q) = self.take_question() else { return };
        self.reply(q.number, |w| {
            w.item(Item::Ok);
            match text {
                Some(t) => w.item(Item::Some).item(Item::Text(t)),
                None => w.item(Item::None),
            };
        });
    }

    fn take_question(&mut self) -> Option<Question> {
        self.questions.iter_mut().find(|q| q.is_some())?.take()
    }

    /// The result of [`Services::begin`]. False if it does not fit now: try
    /// again after the next [`Session::poll`].
    pub fn answer(&mut self, number: u32, a: Answer<'_>) -> bool {
        self.reply(number, |w| {
            use Item::{Int, Ok, Record, Some, Text};
            match a {
                Answer::Cancelled => w.item(Ok).item(Item::None),
                Answer::Done => w.item(Ok).item(Item::Bool(true)),
                Answer::File { name, text } => {
                    w.item(Ok).item(Some).item(Record(2)).pair("name", Text(name)).pair("text", Text(text))
                }
                Answer::Place(p) => write_place(w.item(Ok), p),
                Answer::Folder { name, files } => {
                    w.item(Ok).item(Some).item(Record(2)).pair("name", Text(name));
                    let all = || files.split('\n').filter(|f| !f.is_empty());
                    w.text("files").item(Item::List(all().count().min(usize::from(u16::MAX)) as u16));
                    all().for_each(|f| _ = w.item(Text(f)));
                    w
                }
                Answer::Text(t) => w.item(Ok).item(Text(t)),
                Answer::Fetched { status, text } => {
                    w.item(Ok).item(Record(2)).pair("status", Int(status.into())).pair("text", Text(text))
                }
                Answer::Failed(why) => w.refusal(why),
            };
        })
    }

    /// Sends a reply. One that is too long becomes an error.
    fn reply(&mut self, number: u32, f: impl FnOnce(&mut Writer<'_>)) -> bool {
        // Rune does not wait for one.
        if number == 0 {
            return true;
        }
        let mut message = self.link.compose(MESSAGE_MAX);
        let w = &mut message.writer;
        w.u32(self.run).u32(number);
        let start = w.at();
        f(w);
        if w.is_full() {
            w.back_to(start);
            w.refusal("The answer is too long for the device");
        }
        w.is_full() || message.send(to_rune::REPLY).is_ok()
    }

    fn tell(&self, kind: u16, pieces: &[&[u8]]) {
        // Without room the program is stuck, which the phases show.
        _ = self.link.send(kind, pieces);
    }

    /// Saves the state and ends the run. [`Phase::Ended`] follows.
    pub fn close(&mut self, now: u64) {
        if matches!(self.phase, Phase::Starting | Phase::Open | Phase::Slow) {
            self.tell(to_rune::CLOSE, &[&self.run.to_le_bytes()]);
            (self.phase, self.ending) = (Phase::Closing, Some(now));
        }
    }

    /// Ends the run at once, even in the middle of a loop. What the last
    /// handler changed is lost.
    pub fn stop(&mut self, now: u64) {
        if matches!(self.phase, Phase::Starting | Phase::Open | Phase::Slow | Phase::Closing) {
            self.link.stop(self.run);
            (self.phase, self.ending) = (Phase::Closing, Some(now));
        }
    }

    /// Ends the run at once, and says why: for when there is no Rune at the
    /// other end of the link, for instance because its image is missing. The
    /// phase is [`Phase::Dead`] then: the next start needs
    /// [`Session::buried`], with a new link.
    pub fn give_up(&mut self, s: &mut dyn Services, why: &str) {
        if matches!(self.phase, Phase::Idle | Phase::Ended | Phase::Failed) {
            return;
        }
        self.link.stop(self.run);
        s.problem(&Problem { run: self.run, trouble: Trouble::Defect, text: why, ..Problem::default() });
        self.end(s);
        (self.phase, self.ending) = (Phase::Dead, None);
        self.waiting = 0;
        self.questions = [None; QUESTIONS];
    }

    /// The owner chose Wait on [`Phase::Slow`].
    pub fn go_on(&mut self) {
        if self.phase == Phase::Slow {
            self.link.go_on();
            // It may still be compiling.
            self.phase = if self.page_len == 0 { Phase::Starting } else { Phase::Open };
        }
    }

    /// Handles everything that Rune has sent. True if something changed that
    /// can be seen.
    pub fn poll(&mut self, s: &mut dyn Services, now: u64) -> bool {
        let mut seen = false;
        // Not without end: a program that prints in a loop must not hold up
        // the interface.
        for _ in 0..32 {
            match self.link.receive(self.inbox) {
                Ok(None) => break,
                Ok(Some((kind, len))) => seen |= self.take(kind, len, s),
                // The message is lost, and with it the order of things.
                Err(_) => {
                    self.phase = Phase::Dead;
                    return true;
                }
            }
        }
        if self.ending.is_some_and(|t| now.saturating_sub(t) > PATIENCE) {
            if self.phase == Phase::Closing && self.link.stopped() != self.run {
                // It does not even save: stop it the hard way.
                self.stop(now);
            } else {
                (self.phase, self.ending) = (Phase::Dead, None);
            }
            seen = true;
        }
        seen
    }

    fn take(&mut self, kind: u16, len: usize, s: &mut dyn Services) -> bool {
        // Lent out while the message is handled.
        let inbox = core::mem::take(&mut self.inbox);
        let seen = inbox.get(..len).is_some_and(|b| self.message(kind, b, s).unwrap_or(false));
        self.inbox = inbox;
        seen
    }

    /// `None` for a damaged message, or one of an earlier run.
    fn message(&mut self, kind: u16, b: &[u8], s: &mut dyn Services) -> Option<bool> {
        if kind == from_rune::READY {
            return Some(false);
        }
        let r = &mut Reader::new(b);
        if r.u32()? != self.run || matches!(self.phase, Phase::Idle | Phase::Ended | Phase::Failed | Phase::Dead) {
            return None;
        }
        match kind {
            from_rune::PAGE => {
                Page::read(b)?;
                self.page.get_mut(..b.len())?.copy_from_slice(b);
                self.page_len = b.len();
                self.pages += 1;
                self.unshown = true;
                if matches!(self.phase, Phase::Starting | Phase::Slow) {
                    self.phase = Phase::Open;
                }
            }
            from_rune::CALL => return self.call(b, s),
            from_rune::PRINT => {
                s.printed(r.u32()?, r.text()?);
                return Some(false);
            }
            from_rune::PROBLEM => s.problem(&Problem::read(b)?),
            from_rune::STATE => {
                let state = r.bytes()?;
                if !self.only_reads && state.len() <= STATE_MAX && is_value(state) {
                    s.keep(state);
                }
                return Some(false);
            }
            from_rune::SLOW => {
                if self.phase == Phase::Open || self.phase == Phase::Starting {
                    self.phase = Phase::Slow;
                    self.slow_line = r.u32().unwrap_or(0);
                }
            }
            from_rune::COMPILED => s.compiled(&Compiled::read(b)?),
            from_rune::ENDED => {
                self.phase = if r.bool()? { Phase::Ended } else { Phase::Failed };
                (self.ending, self.questions, self.waiting) = (None, [None; QUESTIONS], 0);
                self.end(s);
            }
            from_rune::WAITING => self.waiting = r.u8()?,
            _ => return Some(false),
        }
        Some(true)
    }

    fn call(&mut self, b: &[u8], s: &mut dyn Services) -> Option<bool> {
        let r = &mut Reader::new(b);
        let head = CallHead::read(r)?;
        let Some(call) = Call::from_number(head.function) else {
            self.reply(head.number, |w| _ = w.refusal("This HandOS does not have that function"));
            return Some(false);
        };
        // In the console, what changes something is refused for that reason.
        let asked = !matches!(call, Call::UiToast | Call::Permit) && (call.only_reads() || !self.only_reads);
        if asked && !s.can(call) {
            if head.number > 0 {
                self.reply(head.number, |w| _ = w.refusal(CANNOT));
                return Some(false);
            }
            // Rune does not wait for an answer, but somebody should know.
            self.toast = Some(CANNOT.into());
            return Some(true);
        }
        match self.perform(call, head.number, r, s) {
            Some(Done::Seen) => return Some(true),
            Some(Done::Unseen) => {}
            // Rune checks what it sends, so this is a defect. It must not
            // wait for an answer.
            None => _ = self.reply(head.number, |w| _ = w.refusal("The arguments do not fit the function")),
        }
        Some(false)
    }

    /// Room for a question, or an answer as if it were cancelled.
    fn question_for(&mut self, number: u32, what: Asked) -> Done {
        let cancel = matches!(what, Asked::Input { .. });
        // The oldest is first.
        if self.questions[0].is_none() {
            self.questions.rotate_left(1);
        }
        match self.questions.iter_mut().find(|q| q.is_none()) {
            Some(q) => *q = Some(Question { number, what }),
            None => {
                _ = self
                    .reply(number, |w| _ = w.item(Item::Ok).item(if cancel { Item::None } else { Item::Bool(false) }))
            }
        }
        Done::Seen
    }

    /// Performs a call. `None` if its arguments are not as they should be.
    fn perform(&mut self, call: Call, number: u32, r: &mut Reader<'_>, s: &mut dyn Services) -> Option<Done> {
        if self.only_reads && !call.only_reads() {
            self.reply(number, |w| _ = w.refusal(ONLY_READS));
            return Some(Done::Unseen);
        }
        if let Some(p) = call.asks() {
            let what = if p == Permission::Http { asked_host(r.clone().string()?) } else { Some("") };
            // An address without a clear host was never allowed. It must not
            // be looked up under another name, not even an empty one.
            if !self.uses.has(p) || !what.is_some_and(|w| s.allowed(p, w) == Some(true)) {
                self.reply(number, |w| _ = w.refusal(REFUSED));
                return Some(Done::Unseen);
            }
        }
        let fine = |r: &mut Self| r.reply(number, |w| _ = w.item(Item::Ok).item(Item::Unit));
        let result = |me: &mut Self, r: Result<(), Sentence>| {
            me.reply(number, |w| {
                _ = match &r {
                    Ok(()) => w.item(Item::Ok).item(Item::Unit),
                    Err(why) => w.refusal(why),
                }
            })
        };
        match call {
            Call::CalendarAll | Call::ContactsAll | Call::TasksAll | Call::NotesAll => {
                let from = r.int()?;
                self.records(number, kind_of(call), Pick::All, from, s);
            }
            Call::CalendarFind | Call::ContactsFind | Call::TasksFind | Call::NotesFind => {
                let from = r.int()?;
                self.records(number, kind_of(call), Pick::Find(r.string()?), from, s);
            }
            Call::CalendarDay => {
                let from = r.int()?;
                self.records(number, Kind::Event, Pick::Day(r.int()?), from, s);
            }
            Call::CalendarGet | Call::ContactsGet | Call::TasksGet | Call::NotesGet => {
                let id = r.int()?;
                let private = self.may_see_private(s);
                self.reply(number, |w| {
                    w.item(Item::Ok);
                    let mut found = false;
                    s.records(kind_of(call), Pick::Id(id), private, 0, &mut |rec| {
                        if !found {
                            rec.write(w.item(Item::Some));
                        }
                        !core::mem::replace(&mut found, true)
                    });
                    if !found {
                        w.item(Item::None);
                    }
                });
            }
            Call::CalendarAdd | Call::ContactsAdd | Call::TasksAdd | Call::NotesAdd => {
                let id = Record::read(kind_of(call), r).and_then(|rec| s.add(&rec));
                self.reply(number, |w| {
                    _ = match &id {
                        Ok(id) => w.item(Item::Ok).item(Item::Int(*id)),
                        Err(why) => w.refusal(why),
                    }
                });
            }
            Call::CalendarChange | Call::ContactsChange | Call::TasksChange | Call::NotesChange => {
                let done = Record::read(kind_of(call), r).and_then(|rec| s.change(&rec));
                result(self, done);
            }
            Call::CalendarRemove | Call::ContactsRemove | Call::TasksRemove | Call::NotesRemove => {
                let done = s.remove(kind_of(call), r.int()?);
                result(self, done);
            }
            Call::StoreGet | Call::StoreRead => {
                let name = r.string()?;
                let mut found = false;
                self.reply(number, |w| {
                    w.item(Item::Ok);
                    if is_file_name(name) {
                        s.load(name, &mut |data| {
                            if core::mem::replace(&mut found, true) {
                                return;
                            }
                            if call == Call::StoreGet && is_value(data) {
                                w.item(Item::Some).raw(data);
                            } else if let (Call::StoreRead, Ok(t)) = (call, core::str::from_utf8(data)) {
                                w.item(Item::Some).item(Item::Text(t));
                            } else {
                                found = false;
                            }
                        });
                    }
                    if !found {
                        w.item(Item::None);
                    }
                });
            }
            Call::StoreSet | Call::StoreWrite => {
                let name = r.string()?;
                let data = if call == Call::StoreSet { r.rest() } else { r.string()?.as_bytes() };
                let done = if !is_file_name(name) {
                    Err("A name may have letters, digits, - _ and a dot".into())
                } else if call == Call::StoreSet && !is_value(data) {
                    return None;
                } else {
                    s.store(name, data)
                };
                result(self, done);
            }
            Call::StoreRemove => {
                let name = r.string()?;
                if is_file_name(name) {
                    s.forget(name);
                }
                fine(self);
            }
            Call::StoreNames => {
                self.reply(number, |w| {
                    w.item(Item::Ok).u8(8);
                    let (at, mut n) = (w.at(), 0u16);
                    w.u16(0);
                    s.names(&mut |name| {
                        let start = w.at();
                        if w.item(Item::Text(name)).is_full() {
                            w.back_to(start);
                        } else {
                            n += 1;
                        }
                    });
                    w.set_u16(at, n);
                });
            }
            Call::ClockDate => {
                let day = r.int()?;
                self.reply(number, |w| _ = w.item(Item::Ok).item(Item::Text(&s.date(day))));
            }
            Call::ClockAlarm => {
                let done = s.alarm(r.int()?, r.string()?);
                result(self, done);
            }
            Call::ClockCancel => {
                s.cancel_alarms();
                fine(self);
            }
            Call::ClockWake => {
                let done = s.wake(r.int()?);
                result(self, done);
            }
            Call::GpsLast => {
                self.reply(number, |w| {
                    _ = match s.last_place() {
                        Some(p) => write_place(w.item(Item::Ok).item(Item::Some), p),
                        None => w.item(Item::Ok).item(Item::None),
                    }
                });
            }
            Call::MapShow => {
                let p = Place::from_degrees(r.number()?, r.number()?)?;
                s.show_place(p, r.string()?);
                fine(self);
            }
            Call::MotionNow => {
                let m = s.motion().unwrap_or_default().map(|v| Item::Float(f64::from(v) / 100.0));
                self.reply(number, |w| {
                    w.item(Item::Ok).item(Item::Record(3)).pair("x", m[0]).pair("y", m[1]).pair("z", m[2]);
                });
            }
            Call::MotionSteps => _ = self.reply(number, |w| _ = w.item(Item::Ok).item(Item::Int(s.steps()))),
            Call::DeviceBattery => _ = self.reply(number, |w| _ = w.item(Item::Ok).item(Item::Int(s.battery()))),
            Call::DeviceHas => {
                let has = s.has(r.string()?);
                self.reply(number, |w| {
                    _ = match has {
                        Some(yes) => w.item(Item::Ok).item(Item::Bool(yes)),
                        None => w.refusal("There is no part of that name"),
                    }
                });
            }
            Call::BuzzPlay => {
                let Item::List(n) = r.item()? else { return None };
                let mut times = [0; 16];
                let mut left = 2000;
                for t in times.iter_mut().take(n.into()) {
                    *t = r.int()?.clamp(0, left) as u16;
                    left -= i64::from(*t);
                }
                s.buzz(&times[..usize::from(n).min(times.len())]);
                fine(self);
            }
            Call::SoundBeep => {
                let hertz = r.int()?.clamp(20, 20_000) as u16;
                s.beep(hertz, r.int()?.clamp(0, 5000) as u16);
                fine(self);
            }
            Call::SoundPlay => {
                let name = r.string()?;
                let done = if is_file_name(name) { s.play(name) } else { Err("There is no such sound".into()) };
                result(self, done);
            }
            Call::ClipGet => {
                self.reply(number, |w| {
                    w.item(Item::Ok);
                    let mut found = false;
                    s.clip(&mut |t| {
                        if !core::mem::replace(&mut found, true) {
                            w.item(Item::Some).item(Item::Text(t));
                        }
                    });
                    if !found {
                        w.item(Item::None);
                    }
                });
            }
            Call::ClipSet => {
                s.set_clip(r.string()?);
                fine(self);
            }
            Call::UiToast => {
                self.toast = Some(r.string()?.into());
                return Some(Done::Seen);
            }
            Call::UiBanner => {
                s.banner(r.string()?);
                fine(self);
            }
            Call::UiBadge => {
                s.badge(r.int()?.clamp(0, 999) as u16);
                fine(self);
            }
            Call::NavApp => {
                let done = if s.open_app(r.string()?) { Ok(()) } else { Err("There is no app of that name".into()) };
                result(self, done);
            }
            Call::UiAsk => {
                let (text, verb) = (r.string()?.into(), r.string()?.into());
                return Some(self.question_for(number, Asked::Confirm { text, verb }));
            }
            Call::UiInput => {
                let (label, text) = (r.string()?.into(), r.string()?.into());
                return Some(self.question_for(number, Asked::Input { label, text }));
            }
            Call::Permit => return self.permit(number, r, s),
            Call::FilesOpen => s.begin(number, Later::OpenFile),
            Call::FilesFolder => s.begin(number, Later::OpenFolder),
            Call::FilesRead => s.begin(number, Later::ReadFile { name: r.string()? }),
            Call::FilesSave => s.begin(number, Later::SaveFile { name: r.string()?, text: r.string()? }),
            Call::GpsHere => s.begin(number, Later::Position),
            Call::MicRecord => s.begin(number, Later::Record { seconds: r.int()?.clamp(1, 600) as u32 }),
            Call::HttpGet => s.begin(number, Later::Fetch { url: r.string()?, body: None }),
            Call::HttpPost => s.begin(number, Later::Fetch { url: r.string()?, body: Some(r.string()?) }),
            Call::MessagesWrite => s.begin(number, Later::WriteMessage { to: r.string()?, text: r.string()? }),
        }
        Some(Done::Unseen)
    }

    fn permit(&mut self, number: u32, r: &mut Reader<'_>, s: &mut dyn Services) -> Option<Done> {
        let p = Permission::from_number(r.int()?.try_into().ok()?)?;
        let mut what = "";
        if p == Permission::Http {
            let Some(host) = asked_host(r.string()?) else {
                self.reply(number, |w| _ = w.refusal("The address has to begin with https://"));
                return Some(Done::Unseen);
            };
            what = host;
        }
        // Which function wants it; Rune says so since 3.0.
        let can = match r.int().and_then(|n| Call::from_number(n.try_into().ok()?)) {
            Some(call) if call.asks() == Some(p) => s.can(call),
            _ => Call::ALL.iter().any(|c| c.asks() == Some(p) && s.can(*c)),
        };
        if !can {
            self.reply(number, |w| _ = w.refusal(CANNOT));
            return Some(Done::Unseen);
        }
        let known = if self.uses.has(p) { s.allowed(p, what) } else { Some(false) };
        match known {
            Some(yes) => {
                self.reply(number, |w| _ = w.item(Item::Ok).item(Item::Bool(yes)));
                Some(Done::Unseen)
            }
            None => Some(self.question_for(number, Asked::Permit { permission: p, what: what.into() })),
        }
    }

    /// Private records are for one's own apps only, and only if allowed.
    fn may_see_private(&self, s: &dyn Services) -> bool {
        self.origin == Origin::Own
            && self.uses.has(Permission::Private)
            && s.allowed(Permission::Private, "") == Some(true)
    }

    /// One batch of records, and the number of the next one or -1.
    fn records(&mut self, number: u32, kind: Kind, pick: Pick<'_>, from: i64, s: &dyn Services) {
        let from = usize::try_from(from).unwrap_or(0);
        let private = self.may_see_private(s);
        self.reply(number, |w| {
            w.item(Item::Ok).item(Item::Tuple(2));
            let next = w.at();
            w.item(Item::Int(-1)).u8(8);
            let (at, mut n, mut more) = (w.at(), 0u16, false);
            w.u16(0);
            s.records(kind, pick, private, from, &mut |rec| {
                let start = w.at();
                rec.write(w);
                if w.is_full() {
                    w.back_to(start);
                    // One that never fits is left out, or this has no end.
                    more = true;
                    return false;
                }
                n += 1;
                n < 1000 || {
                    more = true;
                    false
                }
            });
            w.set_u16(at, n);
            if more {
                let end = w.at();
                w.back_to(next);
                w.item(Item::Int((from + usize::from(n).max(1)) as i64));
                w.forward_to(end);
            }
        });
    }
}

enum Done {
    /// The screen has to be drawn again.
    Seen,
    Unseen,
}

/// For [`Purpose::Line`].
pub const ONLY_READS: &str = "Here, nothing can be changed or shown";

/// The refusal of a function that this HandOS does not have yet.
pub const CANNOT: &str = "This HandOS cannot do this yet";
/// What an app is told when the owner refuses.
pub const REFUSED: &str = "This is not allowed for the app; see its page in Settings";

fn kind_of(c: Call) -> Kind {
    match c as u16 {
        0..=7 => Kind::Event,
        8..=13 => Kind::Contact,
        14..=19 => Kind::Task,
        _ => Kind::Note,
    }
}

fn write_place<'w, 'b>(w: &'w mut Writer<'b>, p: Place) -> &'w mut Writer<'b> {
    let (lat, lon) = p.degrees();
    w.item(Item::Record(2)).pair("lat", Item::Float(lat)).pair("lon", Item::Float(lon))
}

/// Names of files in an app's folder: no paths, nothing hidden.
#[must_use]
pub fn is_file_name(s: &str) -> bool {
    let good = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
    (1..=40).contains(&s.len()) && s.bytes().all(good) && !s.starts_with('.') && !s.ends_with('.')
}

/// The host of an `https` address, as it is asked for and shown. `None` for
/// everything that could be read in two ways, such as a user name before the
/// host.
#[must_use]
pub fn host_of(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    let name = host.split_once(':').map_or(Some(host), |(h, port)| port.parse::<u16>().ok().map(|_| h))?;
    let good = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.');
    let clean = !url.bytes().any(|b| b <= b' ' || b == 0x7f || b == b'\\');
    (clean && !name.is_empty() && !name.starts_with('.') && name.bytes().all(good)).then_some(name)
}

/// The same, if it fits into the question for the owner, who has to see all of
/// it. For asking and for looking up alike.
fn asked_host(url: &str) -> Option<&str> {
    host_of(url).filter(|h| h.len() <= 64)
}

/// The size of the buffers of a [`Session`].
pub const BUFFER: usize = MESSAGE_MAX;

/// A [`Run`] with the usual limits, for the caller to fill in: an endless loop
/// is reported after 5 seconds and ends after 40.
#[must_use]
pub fn usual(purpose: Purpose) -> Run<'static> {
    Run {
        purpose,
        memory: 1536 * 1024,
        slow_after: 5_000,
        stop_after: 40_000,
        file: crate::package::FILES[2],
        ..Run::default()
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use core::sync::atomic::AtomicU32;
    use std::string::{String, ToString};
    use std::vec::Vec;

    use super::*;

    /// Says yes to everything it is asked for, and notes it.
    #[derive(Default)]
    struct Yes {
        looked_up: core::cell::RefCell<Vec<(Permission, String)>>,
        begun: Vec<String>,
    }

    impl Services for Yes {
        fn begins(&mut self, _: Origin) {}
        fn ended(&mut self, _: Origin) {}
        fn allowed(&self, p: Permission, what: &str) -> Option<bool> {
            self.looked_up.borrow_mut().push((p, what.to_string()));
            Some(true)
        }
        fn allow(&mut self, _: Permission, _: &str, _: bool) {}
        fn records(&self, _: Kind, _: Pick<'_>, _: bool, _: usize, _: &mut dyn FnMut(&Record<'_>) -> bool) {}
        fn add(&mut self, _: &Record<'_>) -> Result<i64, Sentence> {
            Ok(1)
        }
        fn change(&mut self, _: &Record<'_>) -> Result<(), Sentence> {
            Ok(())
        }
        fn remove(&mut self, _: Kind, _: i64) -> Result<(), Sentence> {
            Ok(())
        }
        fn load(&self, _: &str, _: &mut dyn FnMut(&[u8])) {}
        fn store(&mut self, _: &str, _: &[u8]) -> Result<(), Sentence> {
            Ok(())
        }
        fn forget(&mut self, _: &str) {}
        fn names(&self, _: &mut dyn FnMut(&str)) {}
        fn date(&self, _: i64) -> Text<32> {
            "".into()
        }
        fn alarm(&mut self, _: i64, _: &str) -> Result<(), Sentence> {
            Ok(())
        }
        fn cancel_alarms(&mut self) {}
        fn wake(&mut self, _: i64) -> Result<(), Sentence> {
            Ok(())
        }
        fn last_place(&self) -> Option<Place> {
            None
        }
        fn show_place(&mut self, _: Place, _: &str) {}
        fn motion(&self) -> Option<[i32; 3]> {
            None
        }
        fn steps(&self) -> i64 {
            0
        }
        fn battery(&self) -> i64 {
            0
        }
        fn has(&self, _: &str) -> Option<bool> {
            None
        }
        fn buzz(&mut self, _: &[u16]) {}
        fn beep(&mut self, _: u16, _: u16) {}
        fn play(&mut self, _: &str) -> Result<(), Sentence> {
            Ok(())
        }
        fn clip(&self, _: &mut dyn FnMut(&str)) {}
        fn set_clip(&mut self, _: &str) {}
        fn banner(&mut self, _: &str) {}
        fn badge(&mut self, _: u16) {}
        fn open_app(&mut self, _: &str) -> bool {
            false
        }
        fn begin(&mut self, _: u32, what: Later<'_>) {
            let Later::Fetch { url, .. } = what else { panic!("{what:?}") };
            self.begun.push(url.to_string());
        }
    }

    /// An address without a clear host is refused, whatever the table of
    /// permissions would say to an empty name.
    #[test]
    fn a_refused_address_is_not_asked_about() {
        let words: Vec<AtomicU32> = (0..crate::link::words(4096)).map(|_| AtomicU32::new(0)).collect();
        let mut b = [std::vec![0; BUFFER], std::vec![0; BUFFER], std::vec![0; BUFFER]];
        let [inbox, page, rune_buf] = &mut b;
        let mut s = Session::new(Link::create(&words).unwrap(), inbox, page);
        let rune = Link::join(&words).unwrap();
        let mut yes = Yes::default();
        let uses = Permissions::default().with(Permission::Http);
        s.start(&usual(Purpose::Open), uses, Origin::Foreign, &mut yes).unwrap();
        assert_eq!(rune.receive(rune_buf).unwrap().unwrap().0, to_rune::RUN);

        let long = std::format!("https://{}.example.org/", "a".repeat(64));
        let bad = [
            "",
            "http://example.org/",
            "https://",
            "https://me@example.org/",
            "https://EXAMPLE.org/",
            "https://example.org\\@evil.example/",
            "https://[::1]/",
            &long,
        ];
        let good = "https://example.org/a";
        for (i, url) in bad.into_iter().chain([good]).enumerate() {
            for (call, args) in [(Call::HttpGet, 1), (Call::HttpPost, 2), (Call::Permit, 2)] {
                let mut out = [0; 400];
                let mut w = Writer::new(&mut out);
                CallHead { run: 1, number: 7, function: call as u16, args }.write(&mut w);
                if call == Call::Permit {
                    w.item(Item::Int(Permission::Http as i64));
                }
                w.item(Item::Text(url));
                if call == Call::HttpPost {
                    w.item(Item::Text("body"));
                }
                rune.send(from_rune::CALL, &[w.done().unwrap()]).unwrap();
                s.poll(&mut yes, 0);
                let reply = rune.receive(rune_buf).unwrap();
                if i < bad.len() {
                    let r = &mut Reader::new(&rune_buf[..reply.unwrap().1]);
                    assert_eq!((r.u32(), r.u32(), r.item()), (Some(1), Some(7), Some(Item::Err)), "{call:?} {url}");
                    assert!(yes.looked_up.borrow().is_empty() && yes.begun.is_empty(), "{call:?} {url}");
                }
            }
        }
        // The good one is asked about by its name, three times.
        let asked = yes.looked_up.borrow();
        assert!(asked.len() == 3 && asked.iter().all(|a| *a == (Permission::Http, "example.org".into())), "{asked:?}");
        assert_eq!(yes.begun, [good, good]);
    }

    /// A Rune of 3.3 does not know that choosing a file and writing a message
    /// need a permission: it asks for none, and nothing begins. What neither
    /// side knows is refused too.
    #[test]
    fn an_older_rune_is_refused_what_needs_the_owner() {
        let words: Vec<AtomicU32> = (0..crate::link::words(4096)).map(|_| AtomicU32::new(0)).collect();
        let mut b = [std::vec![0; BUFFER], std::vec![0; BUFFER], std::vec![0; BUFFER]];
        let [inbox, page, rune_buf] = &mut b;
        let mut s = Session::new(Link::create(&words).unwrap(), inbox, page);
        let rune = Link::join(&words).unwrap();
        let mut yes = Yes::default();
        // What that Rune has found in the program.
        let uses = Permissions::default().with(Permission::Http);
        s.start(&usual(Purpose::Open), uses, Origin::Own, &mut yes).unwrap();
        assert_eq!(rune.receive(rune_buf).unwrap().unwrap().0, to_rune::RUN);
        for (function, args, why) in
            [(40, 0, REFUSED), (41, 2, REFUSED), (90, 2, REFUSED), (44, 0, "This HandOS does not have that function")]
        {
            let mut out = [0; 100];
            let mut w = Writer::new(&mut out);
            CallHead { run: 1, number: 7, function, args }.write(&mut w);
            for _ in 0..args {
                w.item(Item::Text("a"));
            }
            rune.send(from_rune::CALL, &[w.done().unwrap()]).unwrap();
            s.poll(&mut yes, 0);
            let (_, n) = rune.receive(rune_buf).unwrap().unwrap();
            let r = &mut Reader::new(&rune_buf[..n]);
            assert_eq!((r.u32(), r.u32(), r.item()), (Some(1), Some(7), Some(Item::Err)), "{function}");
            assert_eq!(r.string(), Some(why), "{function}");
        }
        assert!(yes.looked_up.borrow().is_empty() && yes.begun.is_empty());
    }

    /// An answer waits while Rune has not read enough, and then goes as a whole;
    /// one that could never go becomes a refusal, also while there is no room.
    #[test]
    fn answers_wait_for_room() {
        let words: Vec<AtomicU32> =
            (0..crate::link::words(crate::msg::RING_WORDS)).map(|_| AtomicU32::new(0)).collect();
        let mut b = [std::vec![0; BUFFER], std::vec![0; BUFFER], std::vec![0; BUFFER]];
        let [inbox, page, rune_buf] = &mut b;
        let mut s = Session::new(Link::create(&words).unwrap(), inbox, page);
        let rune = Link::join(&words).unwrap();
        let run = usual(Purpose::Open);
        s.start(&run, Permissions::default(), Origin::Own, &mut Yes::default()).unwrap();
        let text = "0123456789".repeat(4000);
        let file = Answer::File { name: "a", text: &text };
        assert!(s.answer(1, file));
        assert!(!s.answer(2, file));
        let mut next = || rune.receive(rune_buf).unwrap().map(|(kind, n)| (kind, rune_buf[..n].to_vec()));
        assert_eq!(next().unwrap().0, to_rune::RUN);
        let is_file = |m: Option<(u16, Vec<u8>)>, number| {
            let (kind, b) = m.unwrap();
            let r = &mut Reader::new(&b);
            assert_eq!((kind, r.u32(), r.u32(), r.item()), (to_rune::REPLY, Some(1), Some(number), Some(Item::Ok)));
            assert_eq!((r.item(), r.item()), (Some(Item::Some), Some(Item::Record(2))));
            assert_eq!(
                (r.text(), r.string(), r.text(), r.string()),
                (Some("name"), Some("a"), Some("text"), Some(&*text))
            );
        };
        is_file(next(), 1);
        // Nothing came of the second. Now it goes, round the end of the ring.
        assert!(next().is_none());
        assert!(s.answer(2, file));
        let long = "x".repeat(BUFFER);
        assert!(s.answer(3, Answer::File { name: "a", text: &long }));
        is_file(next(), 2);
        let (_, b) = next().unwrap();
        let r = &mut Reader::new(&b);
        assert_eq!((r.u32(), r.u32(), r.item()), (Some(1), Some(3), Some(Item::Err)));
        assert!(b.len() < 100 && next().is_none());

        // A program that is too large is not even announced.
        let mut s = Session::new(Link::create(&words).unwrap(), &mut [], &mut []);
        let run = Run { source: &long, ..run };
        assert_eq!(s.start(&run, Permissions::default(), Origin::Own, &mut Yes::default()), Err(LinkError::TooLong));
        assert_eq!((s.phase(), s.origin(), rune.has_news()), (Phase::Idle, None, false));
    }
}

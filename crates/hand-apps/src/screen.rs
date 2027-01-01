//! What a screen is, and how screens follow each other.

use crate::services::{Day, Feature, Lock, Moment, Pref, Record, Repeat, System, Task, Waste, day_number};
use crate::strings::{Strings, figures, time};
use crate::usage::Use;
use hand_ui::{Image, Menu, Rect, Str, Switch, TextTools, Ui, text};

/// What a screen leaves behind when another covers it. Only the top screen
/// is alive; the ones below are rebuilt from this record.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Resume(pub [u32; 6]);

/// Where to go after an event.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Nav<Id = crate::Id> {
    #[default]
    Stay,
    /// Opens a screen with an argument whose meaning is the screen's own.
    Go(Id, u32),
    /// The same, without a way back to this one.
    Replace(Id, u32),
    Back,
    /// To the launcher, forgetting the way.
    Home,
    /// Closes the sheet, or leaves the page, and answers the screen below it.
    Reply(Reply),
    /// To the app at this place in [`Cx::recent`], where it was left.
    Switch(usize),
}

/// What a sheet was asked for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reply {
    Day(Day),
    /// None at all, where the sheet offered it.
    NoDay,
    /// Minutes since midnight. An end before the start is on the next day.
    Time {
        from: u16,
        to: u16,
        all_day: bool,
    },
    /// There is news where the sheet was opened.
    Done,
    /// The answer that a list of choices would have given: it arrives as
    /// [`Message::Chosen`].
    Chosen(u16),
}

/// An app and the place where it was left.
#[derive(Clone, Copy, Debug)]
pub struct Recent {
    /// An index into `Strings::apps`.
    pub app: usize,
    pub place: Str<32>,
    pub(crate) entry: Entry,
}

/// Something that happened outside the screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Notice {
    /// The battery is low. It is said once, and until somebody has seen it.
    Battery(Low),
    /// The wall clock moved on by a minute.
    Minute,
    /// Start-up is complete.
    Started,
    /// Data that the screen shows has changed.
    Changed,
    UsbConnected,
    UsbGone,
    /// An alarm rings now.
    Alarm,
    /// Somebody calls.
    Call,
    /// They called, and nobody took it.
    MissedCall {
        from: Str<32>,
    },
    /// An app stopped; [`Settings::crash`](crate::services::Settings::crash)
    /// says why.
    Crashed,
    /// Something typed could not be stored; it stays in memory for now.
    NotSaved {
        /// For want of room.
        full: bool,
    },
    /// Something was not written to the card.
    CardNotWritten {
        /// For want of room.
        full: bool,
    },
    /// Another card is in the slot, or none.
    Card(Slot),
    /// The system could not do what was asked for; a sentence says why.
    Refused(&'static str),
    /// What was asked for is done; a sentence says so.
    Told(&'static str),
    /// A message arrived.
    Message {
        from: Str<32>,
        text: Str<64>,
        chat: u32,
        /// See [`Chat::stranger`](crate::services::Chat::stranger).
        stranger: bool,
    },
}

/// How low. The numbers are places in `Strings::battery_low`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Low {
    /// The battery saver has come on.
    Saver,
    /// It may go out at any time.
    Empty,
}

/// What is in the slot for the card. The numbers are places in
/// [`Strings::card_news`](crate::strings::Strings).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Slot {
    Gone,
    Ready,
    /// It can only be read.
    Locked,
    /// No file system that this device knows.
    Unreadable,
    /// It answers nothing until it loses its power.
    Stuck,
}

/// An answer or a command for a screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Message {
    /// A menu item, by its id.
    Command(u16),
    /// A choice from [`Cx::choose`], by its id.
    Chosen(u16),
    /// The confirming button of the [`Question`] with this id.
    Confirmed(u32),
    /// The answer of a sheet that this screen opened.
    Reply(Reply),
    Notice(Notice),
}

/// What was deleted, for Undo. It is the shell that brings it back, wherever
/// the owner has gone meanwhile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Gone {
    /// Also the day that was left out of an event.
    Record(Record, u32),
    Program(u32),
    /// The name that it had; its records still have its number.
    Category(Record, u8, Str<24>),
    /// Something on the card.
    File(u32),
    Secret(u32),
    /// The last bookmark, as long as its book is open.
    Bookmark,
    /// Chosen in the list of the trash.
    Thrown(Waste, u32),
    /// Not gone but ticked: a task, and when it was due. One that comes so many
    /// times has one less since.
    Tick {
        id: u32,
        due: Option<Day>,
        remind: Option<u16>,
        repeat: Repeat,
    },
    // Of these only the last one can come back, and each has its own toast.
    Host,
    Snippet,
    Wake,
    City,
    Tape,
    Place,
    /// A conversation or a node.
    Chat,
}

impl Gone {
    /// It may be behind the PIN of the private notes.
    fn is_record(self) -> bool {
        match self {
            Self::Record(..) => true,
            Self::Thrown(what, _) => what != Waste::Program && !what.is_on_card(),
            _ => false,
        }
    }

    /// Why it did not come back, in words; `None` if the PIN may help.
    pub(crate) fn why_not(self, sys: &dyn System, s: &'static Strings) -> Option<&'static str> {
        match self {
            Self::Program(_) | Self::Thrown(Waste::Program, _) => Some(s.too_many_programs),
            Self::Bookmark => Some(s.book_closed),
            _ if !self.is_record() => Some(s.card_busy),
            _ if sys.is_open(Lock::Notes) => Some(s.stays_in_trash),
            _ => None,
        }
    }

    /// False if it cannot come back now.
    pub(crate) fn bring_back(self, sys: &mut dyn System) -> bool {
        match self {
            Self::Record(what, id) => return sys.restore(what, id),
            Self::Thrown(what, id) => return sys.bring_back(what, id),
            Self::Bookmark => return sys.restore_bookmark(),
            Self::Category(what, i, name) => _ = sys.name_category(what, i, &name),
            Self::Program(id) => return sys.bring_back(Waste::Program, id),
            Self::File(id) => return sys.restore_file(id),
            Self::Secret(id) => sys.restore_secret(id),
            Self::Tick { id, due, remind, repeat } => {
                if let Some(t) = sys.task(id) {
                    sys.set_task(id, &Task { done: false, due, remind, repeat, ..t });
                }
            }
            Self::Host => sys.restore_host(),
            Self::Snippet => sys.restore_snippet(),
            Self::Wake => sys.restore_wake(),
            Self::City => sys.restore_city(),
            Self::Tape => sys.restore_tape(),
            Self::Place => return sys.restore_place(),
            Self::Chat => return sys.restore_chat(),
        }
        true
    }
}

/// A yes-or-no question. The safe answer has the focus.
#[derive(Clone, Copy, Debug, Default)]
pub struct Question {
    /// Comes back in [`Message::Confirmed`].
    pub id: u32,
    pub head: &'static str,
    pub body: Str<192>,
    pub icon: Option<&'static Image>,
    /// The verb on the confirming button.
    pub yes: &'static str,
}

/// What a screen asked for during a call. The shell acts on it afterwards.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Wishes {
    pub toast: Option<(Str<96>, Option<Gone>)>,
    pub back: Option<Gone>,
    pub question: Option<Question>,
    /// What the screen reader says of either of them instead.
    pub said: Option<&'static str>,
    pub choice: Option<Menu>,
    pub ctrl: bool,
    pub lock: bool,
    pub secret: Option<Str<512>>,
    pub copy: Option<Str<512>>,
    pub lock_vault: bool,
}

/// A screen's view of the world.
pub struct Cx<'a> {
    pub sys: &'a mut dyn System,
    /// The words of the present language.
    pub s: &'static Strings,
    /// Milliseconds since start.
    pub now: u64,
    pub(crate) wishes: &'a mut Wishes,
    /// When this screen opened.
    pub(crate) opened: u64,
    /// Ctrl is on, for the terminal's strip.
    pub ctrl: bool,
    /// The apps used last, the latest first, and the one that is open.
    pub recent: &'a [Recent],
    pub app: Option<usize>,
    /// What the apps have taken from the battery, the hungriest first.
    pub(crate) usage: &'a [Use],
    /// Not during a [`Screen::view`], where the [`Ui`] has it: see
    /// [`Ui::copy`].
    pub(crate) tools: Option<&'a mut TextTools>,
}

/// Where a calendar begins while nobody knows the day: not half a century away.
pub(crate) const SOME_DAY: Day = day_number(2027, 1, 1);

impl Cx<'_> {
    /// Words above the command bar, for 2.5 seconds.
    pub fn toast(&mut self, s: &str) {
        self.wishes.toast = Some((s.into(), None));
    }

    /// An alarm was set. Says so if it is easily missed.
    pub(crate) fn alarm_is_set(&mut self) {
        if crate::services::is_missed(self.sys) {
            self.toast(self.s.missed_set);
        }
    }

    /// The same for one that rings once, then.
    pub(crate) fn alarm_is_set_for(&mut self, at: Moment) {
        if self.sys.knows_time() && at <= self.sys.now().moment() {
            self.toast(self.s.alarm_over);
        } else {
            self.alarm_is_set();
        }
    }

    /// The same with Undo, which brings `gone` back.
    pub fn toast_undo(&mut self, s: &str, gone: Gone) {
        self.wishes.toast = Some((s.into(), Some(gone)));
    }

    /// Takes something out of the trash, after the PIN if it needs one, and
    /// says how that went.
    pub fn bring_back(&mut self, what: Waste, id: u32) {
        self.wishes.back = Some(Gone::Thrown(what, id));
    }

    /// The same for something on the card, by its id in the trash. Without one
    /// nothing was deleted.
    pub fn toast_file(&mut self, s: &str, id: Option<u32>) {
        match id {
            Some(id) => self.toast_undo(s, Gone::File(id)),
            None => self.toast(self.s.card_busy),
        }
    }

    /// Whether to show what is not built yet: only in the pictures.
    #[must_use]
    pub fn planned(&self) -> bool {
        self.sys.built(Feature::Planned)
    }

    /// Asks before something that leaves the device or cannot come back.
    pub fn ask(&mut self, q: Question) {
        self.wishes.question = Some(q);
    }

    /// The same for a question with something in it that is not for everybody's
    /// ears: the screen reader says `said` instead.
    pub fn ask_quietly(&mut self, q: Question, said: &'static str) {
        self.ask(q);
        self.wishes.said = Some(said);
    }

    /// A toast of that kind.
    pub fn toast_quietly(&mut self, s: &str, said: &'static str) {
        self.toast(s);
        self.wishes.said = Some(said);
    }

    /// Opens the list of a pop-up trigger; [`Message::Chosen`] answers.
    pub fn choose(&mut self, mut m: Menu) {
        m.place = hand_ui::Place::Corner;
        self.wishes.choice = Some(m);
    }

    /// Puts a text on the clipboard. During a [`Screen::view`], long ones
    /// need [`Ui::copy`].
    pub fn copy(&mut self, text: &str) {
        let Some(t) = self.tools.as_deref_mut() else {
            self.wishes.copy = Some(text.into());
            return;
        };
        let done = t.copy(text).is_ok();
        self.toast(if done { self.s.copied } else { self.s.too_long });
    }

    fn long(&self) -> bool {
        self.sys.pref(Pref::Hours24) != 0
    }

    /// Pixels that a column of times needs more for "12:30p".
    #[must_use]
    pub fn wide(&self) -> i32 {
        if self.long() { 0 } else { 8 }
    }

    /// A time of day, by 24 or by 12 hours.
    #[must_use]
    pub fn clock(&self, minutes: u16) -> Str<8> {
        time(minutes, self.long())
    }

    /// A full hour for a narrow column: "13:00" or "1p".
    #[must_use]
    pub fn hour(&self, hour: i32) -> Str<8> {
        let minutes = (60 * hour) as u16;
        if self.long() {
            return time(minutes, true);
        }
        let s = time(minutes, false);
        let (h, half) = s.split_once(":00").unwrap_or((&s, ""));
        text!("{h}{half}")
    }

    /// The same without "a" or "p", for large figures.
    #[must_use]
    pub fn figures(&self, minutes: u16) -> Str<8> {
        figures(minutes, self.long())
    }

    /// Where a calendar begins: today, or if nobody knows the day, one that
    /// is not half a century away.
    #[must_use]
    pub fn first_day(&self) -> Day {
        if self.sys.knows_time() { self.sys.now().moment().day } else { SOME_DAY }
    }

    /// `None` while nobody knows it: then nothing is of today, and nothing is
    /// late.
    #[must_use]
    pub fn today(&self) -> Option<Day> {
        self.sys.knows_time().then(|| self.sys.now().moment().day)
    }

    /// When something was: the time today, the weekday within a week, else
    /// the date; nothing if nobody knew the time then.
    #[must_use]
    pub fn when(&self, today: Day, m: Moment) -> Str<16> {
        // Then every day is another one.
        let today = if self.sys.knows_time() { today } else { Day::MIN };
        self.s.when(today, m, self.long())
    }

    /// The same for a password: it is forgotten after a minute.
    pub fn copy_secret(&mut self, text: &str) {
        self.wishes.secret = Some(text.into());
    }

    /// Locks the vault and private notes, and forgets a copied password.
    pub fn lock_vault(&mut self) {
        self.wishes.lock_vault = true;
    }

    /// Turns Ctrl on for the next key.
    pub fn tap_ctrl(&mut self) {
        self.wishes.ctrl = true;
    }

    /// Locks the device.
    pub fn lock(&mut self) {
        self.wishes.lock = true;
    }

    /// How far a sheet of height `h` still has to slide in. Asks for the next
    /// frame by itself.
    pub fn slide(&self, ui: &mut Ui<'_>, h: i32) -> i32 {
        crate::shell::slide(ui, self.opened, h)
    }
}

/// One screen. It reaches the system only through [`Cx`].
pub trait Screen {
    /// Opened, with the argument of [`Nav::Go`].
    fn open(&mut self, _cx: &mut Cx<'_>, _arg: u32) {}
    /// Handles an event or draws, depending on the pass: see [`Ui`].
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav;
    /// The items behind the title tab. None: there is no menu.
    fn menu(&self, _cx: &Cx<'_>, _m: &mut Menu) {}
    fn message(&mut self, _cx: &mut Cx<'_>, _m: Message) -> Nav {
        Nav::Stay
    }
    /// The place to come back to.
    fn save(&self) -> Resume {
        Resume::default()
    }
    /// Where in its app this is, for the app switcher: a name, a folder.
    fn place(&self, _cx: &mut Cx<'_>) -> Str<32> {
        Str::new()
    }
    /// The part of the screen, and the number of the picture, that the
    /// firmware draws over in grey levels when nothing moves any more.
    fn grey_area(&self) -> Option<(Rect, usize)> {
        None
    }
    /// Called after [`Screen::open`] when coming back.
    fn restore(&mut self, _cx: &mut Cx<'_>, _r: &Resume) {}
    /// Called before another screen takes its place, or the vault closes.
    fn leave(&mut self, _cx: &mut Cx<'_>) {}
    /// A key switch went down or up: for games, which must know when a key is
    /// let go. [`Screen::view`] hears of what it types as well. Only while
    /// nothing lies over the screen.
    fn switch(&mut self, _cx: &mut Cx<'_>, _s: Switch, _down: bool) {}
    /// The time that it asked for with [`Ui::wake_at`] has come, or an earlier
    /// one. Unlike drawing, this may change something.
    fn beat(&mut self, _cx: &mut Cx<'_>, _covered: bool) {}
    /// Something moves in it by itself, and small things must be dark enough
    /// to be followed: the panel gives each picture a long refresh.
    fn moves(&self) -> bool {
        false
    }
    /// It is drawn for a device that lies on its side, 320 by 240.
    fn is_sideways(&self) -> bool {
        false
    }
    /// A sheet that looks right over such a screen as well.
    fn turns(&self) -> bool {
        false
    }
    /// Lies over the screen before, which stays visible.
    fn is_sheet(&self) -> bool {
        false
    }
    /// Takes every key and has no menu, quick panel or way out but its own:
    /// start-up, lock, alarm.
    fn is_alone(&self) -> bool {
        false
    }
}

/// One entry of the way back.
#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub id: crate::Id,
    pub arg: u32,
    pub resume: Resume,
}

/// Screens below the top one, the launcher first.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stack {
    entries: [Option<Entry>; Self::DEPTH],
    len: usize,
}

impl Stack {
    /// Three levels are normal, four rare; the rest is for Find and links.
    pub const DEPTH: usize = 8;

    /// Adds an entry. When full, the oldest one above the root is forgotten.
    pub fn push(&mut self, e: Entry) {
        if self.len == Self::DEPTH {
            self.entries.copy_within(2.., 1);
            self.len -= 1;
        }
        self.entries[self.len] = Some(e);
        self.len += 1;
    }

    pub fn pop(&mut self) -> Option<Entry> {
        self.len = self.len.checked_sub(1)?;
        self.entries[self.len].take()
    }

    /// Forgets all entries but these.
    pub fn retain(&mut self, keep: impl Fn(&Entry) -> bool) {
        let all = core::mem::take(&mut self.len);
        for i in 0..all {
            if let Some(e) = self.entries[i].take().filter(&keep) {
                self.entries[self.len] = Some(e);
                self.len += 1;
            }
        }
    }

    /// Whether the way back leads there.
    #[must_use]
    pub fn has(&self, id: crate::Id, arg: u32) -> bool {
        self.entries[..self.len].iter().flatten().any(|e| (e.id, e.arg) == (id, arg))
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// What [`Stack::pop`] would give.
    #[must_use]
    pub fn last(&self) -> Option<&Entry> {
        self.entries.get(self.len.checked_sub(1)?)?.as_ref()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.len
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_stack_keeps_its_root() {
        let mut s = Stack::default();
        for i in 0..12 {
            s.push(Entry { id: crate::Id::Launcher, arg: i, resume: Resume::default() });
        }
        assert_eq!(s.len(), Stack::DEPTH);
        let mut last = 0;
        for want in (5..12).rev() {
            last = s.pop().unwrap().arg;
            assert_eq!(last, want);
        }
        assert_eq!((last, s.pop().unwrap().arg), (5, 0));
        assert!(s.pop().is_none());
    }
}

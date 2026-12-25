//! What a screen is, and how screens follow each other.

use crate::services::System;
use crate::strings::Strings;
use hand_ui::{Image, Menu, Str, Ui};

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
}

/// Something that happened outside the screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Notice {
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
    /// A message arrived.
    Message {
        from: Str<32>,
        text: Str<64>,
        chat: u32,
    },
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
    /// Undo in the toast with this id.
    Undo(u32),
    Notice(Notice),
}

/// A yes-or-no question. The safe answer has the focus.
#[derive(Clone, Copy, Debug, Default)]
pub struct Question {
    /// Comes back in [`Message::Confirmed`].
    pub id: u32,
    pub head: &'static str,
    pub body: Str<128>,
    pub icon: Option<&'static Image>,
    /// The verb on the confirming button.
    pub yes: &'static str,
}

/// What a screen asked for during a call. The shell acts on it afterwards.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Wishes {
    pub toast: Option<(Str<48>, Option<u32>)>,
    pub question: Option<Question>,
    pub choice: Option<Menu>,
    pub ctrl: bool,
    pub lock: bool,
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
    /// Text that was copied.
    pub clip: &'a mut Str<512>,
}

impl Cx<'_> {
    /// One line above the command bar, for 2.5 seconds.
    pub fn toast(&mut self, s: &str) {
        self.wishes.toast = Some((s.into(), None));
    }

    /// The same with Undo; [`Message::Undo`] brings `id` back.
    pub fn toast_undo(&mut self, s: &str, id: u32) {
        self.wishes.toast = Some((s.into(), Some(id)));
    }

    /// Asks before something that leaves the device or cannot come back.
    pub fn ask(&mut self, q: Question) {
        self.wishes.question = Some(q);
    }

    /// Opens the list of a pop-up trigger; [`Message::Chosen`] answers.
    pub fn choose(&mut self, mut m: Menu) {
        m.place = hand_ui::Place::Corner;
        self.wishes.choice = Some(m);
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
    /// Called after [`Screen::open`] when coming back.
    fn restore(&mut self, _cx: &mut Cx<'_>, _r: &Resume) {}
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

    pub fn clear(&mut self) {
        *self = Self::default();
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

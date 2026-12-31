//! Calendar, contacts and tasks. Lists are asked for row by row, and `None`
//! for a row that should exist means that it is not read yet: it stays empty
//! until [`Notice::Changed`](crate::Notice::Changed). So a store that is
//! slow, or larger than memory, can stand behind these traits.

use super::{DateTime, Day, Moment};
use hand_ui::{Str, TextBuf};

/// What can be made, thrown away and brought back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Record {
    Event,
    Contact,
    Task,
    /// Its own methods are in [`Notes`](super::Notes).
    Note,
}

/// A text of a record, edited in place: every change is stored as it is
/// made, and nothing is cut to the size of a screen's buffer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Field {
    EventTitle,
    EventPlace,
    EventNotes,
    TaskTitle,
    TaskNotes,
    Given,
    Family,
    Company,
    Mobile,
    Email,
    Mesh,
    ContactNotes,
}

/// Most categories for one kind of record.
pub const CATEGORIES: usize = 15;

pub trait Records {
    /// Makes an empty record; an event lies on `at`.
    fn add(&mut self, what: Record, at: Moment) -> u32;
    /// Thirty days in the trash.
    fn trash(&mut self, what: Record, id: u32);
    /// False if it stays there: one that is private needs
    /// [`Lock::Notes`](super::Lock) open.
    fn restore(&mut self, what: Record, id: u32) -> bool;
    /// Takes a record out for good if it was made a moment ago and nothing was
    /// entered into it since. Whether it did.
    fn drop_blank(&mut self, id: u32) -> bool;
    fn text(&mut self, f: Field, id: u32) -> Option<&mut dyn TextBuf>;
    /// Category `i` of this kind of record, below [`CATEGORIES`]. There may
    /// be gaps where one was deleted.
    fn category(&self, what: Record, i: usize) -> Option<Str<24>>;
    /// A new one. `None` if there is no room.
    fn make_category(&mut self, what: Record, name: &str) -> Option<u8>;
    /// Another name. An empty one deletes the category; its records stay and
    /// have none then, until the name is back. False if that was not stored.
    fn name_category(&mut self, what: Record, i: u8, name: &str) -> bool;
    /// What a record belongs to, if that still has a name.
    fn category_of(&self, what: Record, id: u32) -> Option<u8>;
    fn set_category(&mut self, what: Record, id: u32, i: Option<u8>);
    /// Lists only this category from now on.
    fn show_category(&mut self, what: Record, i: Option<u8>);
    fn shown_category(&self, what: Record) -> Option<u8>;
}

/// What can lie in the trash. The numbers are those of `Strings::trash_kinds`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Waste {
    Event,
    Contact,
    Task,
    Note,
    /// One in Rune, with its versions, its state and its files.
    Program,
    // From here on: on the card.
    File,
    Folder,
    Picture,
    Recording,
    Song,
}

impl Waste {
    /// It lies on the card, and goes with it.
    #[must_use]
    pub const fn is_on_card(self) -> bool {
        self as u8 > Self::Program as u8
    }
}

/// Something in the trash.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Thrown {
    pub what: Waste,
    pub id: u32,
    /// Empty for a private record while those are locked.
    pub title: Str<48>,
    pub private: bool,
    /// Since when, and the days until it goes for good (0: today); not known
    /// if the clock was not set.
    pub since: Option<(Moment, u8)>,
}

/// What was deleted, for thirty days: events, contacts, tasks, notes, programs,
/// and files of the card that is in the slot.
pub trait Trash {
    fn thrown(&self) -> usize;
    /// The last one thrown away first.
    fn thrown_at(&self, i: usize) -> Option<Thrown>;
    /// Takes one out of the trash. False if it is still in there, as for a
    /// program when there are too many already, or for a private record while
    /// those are locked.
    fn bring_back(&mut self, what: Waste, id: u32) -> bool;
    /// Deletes one for good, if it is still in the trash.
    fn drop_thrown(&mut self, what: Waste, id: u32);
    /// Deletes for good all that [`Trash::thrown`] counts. This goes on in
    /// the background, for records also after a power cut.
    fn empty_trash(&mut self);
    /// Bytes that it takes on the card, as far as they were counted.
    fn trash_on_card(&self) -> u64;
}

/// How often something comes back.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Repeat {
    #[default]
    Never,
    Daily,
    Weekdays,
    Weekly,
    Fortnightly,
    Monthly,
    Yearly,
    /// A rule from elsewhere that these words cannot say. It is kept.
    Other,
}

impl Repeat {
    /// Those that can be chosen, in the order of `Strings::repeats`.
    pub const ALL: [Self; 7] =
        [Self::Never, Self::Daily, Self::Weekdays, Self::Weekly, Self::Fortnightly, Self::Monthly, Self::Yearly];
}

/// An event on one day, as lists show it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Event {
    pub id: u32,
    pub title: Str<48>,
    pub place: Str<32>,
    /// The start of its notes.
    pub note: Str<64>,
    /// Minutes since midnight, within this day.
    pub from: u16,
    pub to: u16,
    pub all_day: bool,
    /// There are more of it on other days.
    pub repeats: bool,
}

/// Alarms, in minutes before the start, the nearest first.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Leads {
    list: [u16; Self::MOST],
    len: u8,
}

impl Leads {
    pub const MOST: usize = 4;

    #[must_use]
    pub fn as_slice(&self) -> &[u16] {
        &self.list[..usize::from(self.len)]
    }

    /// Puts one in, or takes it out if it is there. False if there is no
    /// room.
    pub fn toggle(&mut self, minutes: u16) -> bool {
        let n = usize::from(self.len);
        if let Some(i) = self.as_slice().iter().position(|m| *m == minutes) {
            self.list[i..n].rotate_left(1);
            self.len -= 1;
        } else if n < Self::MOST {
            self.list[n] = minutes;
            self.len += 1;
            self.list[..=n].sort_unstable();
        } else {
            return false;
        }
        true
    }
}

impl FromIterator<u16> for Leads {
    fn from_iter<I: IntoIterator<Item = u16>>(all: I) -> Self {
        let mut l = Self::default();
        for m in all {
            if !l.as_slice().contains(&m) {
                l.toggle(m);
            }
        }
        l
    }
}

/// When an event is, for editing.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Times {
    pub day: Day,
    pub from: u16,
    /// More than 24 hours if it ends on a later day.
    pub to: u16,
    pub all_day: bool,
    pub repeat: Repeat,
    pub alarms: Leads,
}

/// The next alarm, or the one that rings.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Alarm {
    pub at: DateTime,
    pub title: Str<48>,
    pub note: Str<48>,
    /// A last line of what is worth knowing now.
    pub more: Str<64>,
}

pub trait Agenda {
    /// Entry `i` of a day, by its start.
    fn event(&self, day: Day, i: usize) -> Option<Event>;
    /// When a day is taken: bit 0 before noon, bit 1 until 17:00, bit 2 later.
    fn parts(&self, day: Day) -> u8;
    /// The first day from `day` on with something in it.
    fn next_busy(&self, day: Day) -> Option<Day>;
    /// The last day before `day` with something in it, within a year.
    fn last_busy(&self, day: Day) -> Option<Day>;
    fn times(&self, id: u32) -> Option<Times>;
    fn set_times(&mut self, id: u32, t: Times);
    /// Makes what a repeating event is on `day` an event of its own.
    fn take_out(&mut self, id: u32, day: Day) -> Option<u32>;
    /// A repeating event does not happen on `day`. [`Records::restore`] with
    /// its id takes this back.
    fn leave_out(&mut self, id: u32, day: Day);
    fn alarm(&self) -> Option<Alarm>;
    fn snooze(&mut self, minutes: u16);
    fn stop_alarm(&mut self);
}

/// A line in the list of contacts.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ContactRow {
    pub id: u32,
    /// "Devi, Priya"
    pub name: Str<48>,
    /// The best way to reach them; empty means by mesh.
    pub reach: Str<32>,
    pub star: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Contact {
    /// "Priya Devi"
    pub name: Str<48>,
    /// Their conversation, if the mesh reaches them.
    pub chat: Option<u32>,
    /// Minutes since they were heard, and repeaters in between.
    pub heard: Option<(u32, u8)>,
    /// Month and day.
    pub birthday: Option<(u8, u8)>,
    pub star: bool,
    pub category: Option<u8>,
}

pub trait Contacts {
    /// Lists only names with a word that starts like this; empty for all.
    fn look_up(&mut self, what: &str);
    fn contacts(&self) -> usize;
    fn contact_row(&self, i: usize) -> Option<ContactRow>;
    fn contact(&self, id: u32) -> Option<Contact>;
    /// Stores the star, the birthday and the category.
    fn set_contact(&mut self, id: u32, c: &Contact);
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Task {
    pub id: u32,
    pub title: Str<48>,
    pub due: Option<Day>,
    /// 1 is the most urgent; 0 means none.
    pub priority: u8,
    pub done: bool,
    pub repeat: Repeat,
    /// Minutes since midnight of the due day.
    pub remind: Option<u16>,
    pub category: Option<u8>,
}

pub trait Tasks {
    fn tasks(&self) -> usize;
    fn task_row(&self, i: usize) -> Option<Task>;
    fn task(&self, id: u32) -> Option<Task>;
    /// Stores everything but the title, which is a [`Field`].
    fn set_task(&mut self, id: u32, t: &Task);
    fn show_done(&mut self, show: bool);
    fn shows_done(&self) -> bool;
}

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
    /// Whether only the PIN opens it. `None` if it is deleted.
    fn is_private(&self, what: Record, id: u32) -> Option<bool>;
    /// Keeps all that is in it secret, or no longer. False without a PIN, or
    /// while [`Lock::Notes`](super::Lock) is shut.
    fn set_private(&mut self, what: Record, id: u32, on: bool) -> bool;
    /// Lists leave private ones out as long as they are locked, and there are
    /// some. Where a list has a line for them anyway this is false.
    fn hides(&self, what: Record) -> bool;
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

/// What a rule counts in.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Unit {
    Day,
    #[default]
    Week,
    Month,
    Year,
}

/// Which day of a month or a year: each is told by the first day.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Spot {
    /// The 24th. Months without that day are left out.
    #[default]
    Date,
    /// The fourth Thursday.
    Nth,
    /// The last Thursday.
    Last,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Until {
    #[default]
    Never,
    /// The last day on which it may be.
    Day(Day),
    /// So many times in all, with those that were left out.
    Times(u16),
}

/// A rule by which something comes back, as its owner can make it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Cycle {
    pub unit: Unit,
    /// Each, or only every second or third one.
    pub every: u16,
    /// Of weeks: the days, bit 0 is Monday. None: that of the first day.
    pub days: u8,
    /// Of months and years.
    pub spot: Spot,
    pub until: Until,
}

/// Days, weeks or so from one time to the next, at most.
pub const MOST_CYCLES: u16 = 999;
/// The most times that it can be.
pub const MOST_TIMES: u16 = 9999;

const MONDAY_TO_FRIDAY: u8 = 0b1_1111;

/// Which one of its weekday a day is in its month, from 1 on, and whether it
/// is the last.
#[must_use]
pub fn place_in_month(day: Day) -> (u8, bool) {
    let t = DateTime::at(Moment { day, minute: 0 });
    let week_later = DateTime::at(Moment { day: day.saturating_add(7), minute: 0 });
    (t.day.div_ceil(7), week_later.month != t.month)
}

fn bit(day: Day) -> u8 {
    1 << super::weekday(day)
}

impl Cycle {
    const fn of(unit: Unit, every: u16, days: u8) -> Self {
        Self { unit, every, days, spot: Spot::Date, until: Until::Never }
    }

    /// The days of the week that it is on, if it begins on `first`.
    #[must_use]
    pub fn on(&self, first: Day) -> u8 {
        if self.days == 0 { bit(first) } else { self.days }
    }

    /// As one of the usual ones, if it says the same.
    #[must_use]
    pub fn repeat(mut self, first: Day) -> Repeat {
        self.every = self.every.max(1);
        if self.unit != Unit::Week || self.days == bit(first) {
            self.days = 0;
        }
        if matches!(self.unit, Unit::Day | Unit::Week) {
            self.spot = Spot::Date;
        }
        Repeat::ALL.into_iter().find(|r| r.cycle() == Some(self)).unwrap_or(Repeat::Own(self))
    }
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
    /// By a rule of the owner's own, which is none of those above.
    Own(Cycle),
    /// A rule from elsewhere that these words cannot say. It is kept.
    Other,
}

impl Repeat {
    /// Those that can be chosen at once, in the order of `Strings::repeats`.
    pub const ALL: [Self; 7] =
        [Self::Never, Self::Daily, Self::Weekdays, Self::Weekly, Self::Fortnightly, Self::Monthly, Self::Yearly];

    /// Its line in `Strings::repeats`.
    #[must_use]
    pub fn line(self) -> usize {
        let own = Self::ALL.len();
        Self::ALL.iter().position(|r| *r == self).unwrap_or(if self == Self::Other { own + 1 } else { own })
    }

    /// The same as a rule. `None` if it never comes back, or nobody can say how.
    #[must_use]
    pub fn cycle(self) -> Option<Cycle> {
        Some(match self {
            Self::Never | Self::Other => return None,
            Self::Daily => Cycle::of(Unit::Day, 1, 0),
            Self::Weekdays => Cycle::of(Unit::Week, 1, MONDAY_TO_FRIDAY),
            Self::Weekly => Cycle::of(Unit::Week, 1, 0),
            Self::Fortnightly => Cycle::of(Unit::Week, 2, 0),
            Self::Monthly => Cycle::of(Unit::Month, 1, 0),
            Self::Yearly => Cycle::of(Unit::Year, 1, 0),
            Self::Own(c) => c,
        })
    }

    /// The first day from `day` on that it is on.
    #[must_use]
    pub fn first(self, day: Day) -> Day {
        let days = self.cycle().map_or(0, |c| c.days);
        (day..day.saturating_add(7)).find(|d| days & bit(*d) != 0).unwrap_or(day)
    }

    /// The rule and the first day, if that goes from one day to another: what
    /// was on Monday and Thursday and now begins on a Tuesday is on Tuesday and
    /// Thursday.
    #[must_use]
    pub fn moved(self, from: Day, to: Day) -> (Self, Day) {
        let Self::Own(mut c) = self else { return (self, self.first(to)) };
        if c.days != 0 && c.days & bit(to) == 0 {
            c.days = c.days & !bit(from) | bit(to);
        }
        if c.spot == Spot::Last && !place_in_month(to).1 {
            c.spot = Spot::Nth;
        } else if c.spot == Spot::Nth && place_in_month(to).0 > 4 {
            // Most months have no fifth one.
            c.spot = Spot::Last;
        }
        if let Until::Day(d) = &mut c.until {
            *d = (*d).max(to);
        }
        (c.repeat(to), to)
    }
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
    /// One that is locked is on no day.
    pub private: bool,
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
    /// More than 24 hours if it ends on a later day. Of an all-day event this
    /// counts its days, see [`Times::days`].
    pub to: u16,
    pub all_day: bool,
    pub repeat: Repeat,
    pub alarms: Leads,
}

impl Times {
    /// The most days that an all-day event can have here.
    pub const DAYS: u16 = 45;

    /// On how many days it is, from its first to its last.
    #[must_use]
    pub fn days(&self) -> u16 {
        1 + self.to / 1440
    }

    /// Puts it on another day, and its rule along.
    pub fn move_to(&mut self, day: Day) {
        (self.repeat, self.day) = self.repeat.moved(self.day, day);
    }

    /// Gives it another rule. It begins on the next day that fits.
    pub fn set_repeat(&mut self, r: Repeat) {
        (self.repeat, self.day) = (r, r.first(self.day));
    }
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
    /// Ends a repeating event before `day`, and goes on with a new one from
    /// there. The id of that, which is the old one if nothing was before it.
    fn split(&mut self, id: u32, day: Day) -> Option<u32>;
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
    /// While it is locked the name is empty.
    pub private: bool,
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
    /// The contact as a QR code that phones know. `None` if it is too long even
    /// without its note, or locked.
    fn contact_code(&mut self, id: u32) -> Option<ContactCode<'_>>;
    /// Writes it to the card as a file that other programs know. A notice says
    /// when it is done. False if there is no card, or it is busy.
    fn save_contact(&mut self, id: u32) -> bool;
}

pub struct ContactCode<'a> {
    pub code: hand_qr::Code<'a>,
    /// There is a note, and it is in it.
    pub with_note: Option<bool>,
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
    /// While it is locked the list has an empty title and nothing else.
    pub private: bool,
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Thursday 24 December 2026: the fourth Thursday, and not the last.
    const THURSDAY: Day = 20_811;

    #[test]
    fn a_rule_that_is_one_of_the_usual_ones_has_its_name() {
        for r in Repeat::ALL.into_iter().skip(1) {
            assert_eq!(r.cycle().unwrap().repeat(THURSDAY), r);
            assert_eq!(Repeat::ALL[r.line()], r);
        }
        let week = |every, days| Cycle { every, days, ..Cycle::default() };
        assert_eq!(week(1, 0b1000).repeat(THURSDAY), Repeat::Weekly);
        assert_eq!(week(0, 0).repeat(THURSDAY), Repeat::Weekly);
        assert_eq!(week(1, 0b0100).repeat(THURSDAY), Repeat::Own(week(1, 0b0100)));
        // What means nothing for the unit is forgotten.
        let day = Cycle { unit: Unit::Day, every: 1, days: 3, spot: Spot::Last, until: Until::Never };
        assert_eq!(day.repeat(THURSDAY), Repeat::Daily);
        let own = Cycle { until: Until::Times(3), ..day }.repeat(THURSDAY);
        assert!(own.line() == 7 && Repeat::Other.line() == 8, "{own:?}");
    }

    #[test]
    fn a_rule_goes_along_with_its_first_day() {
        let own = |days, spot, until| {
            let unit = if days == 0 { Unit::Month } else { Unit::Week };
            Repeat::Own(Cycle { unit, every: 2, days, spot, until })
        };
        // Monday and Thursday, from a Thursday to the Tuesday after.
        let r = own(0b1001, Spot::Date, Until::Never);
        assert_eq!(r.moved(THURSDAY, THURSDAY + 5), (own(0b0011, Spot::Date, Until::Never), THURSDAY + 5));
        assert_eq!(r.moved(THURSDAY, THURSDAY + 4), (r, THURSDAY + 4));
        // The 31st is the last Thursday, and the fifth.
        let (nth, last) = (own(0, Spot::Nth, Until::Never), own(0, Spot::Last, Until::Never));
        assert_eq!((place_in_month(THURSDAY), place_in_month(THURSDAY + 7)), ((4, false), (5, true)));
        assert_eq!(nth.moved(THURSDAY, THURSDAY + 7).0, last);
        assert_eq!(last.moved(THURSDAY + 7, THURSDAY).0, nth);
        // It never ends before it begins: then it would be nowhere.
        let r = own(0, Spot::Date, Until::Day(THURSDAY + 1));
        assert_eq!(r.moved(THURSDAY, THURSDAY + 9).0, own(0, Spot::Date, Until::Day(THURSDAY + 9)));
        // On weekdays, from a Saturday on: it begins on the Monday.
        assert_eq!(Repeat::Weekdays.moved(THURSDAY, THURSDAY + 2), (Repeat::Weekdays, THURSDAY + 4));
        assert_eq!(Repeat::Weekly.moved(THURSDAY, THURSDAY + 2), (Repeat::Weekly, THURSDAY + 2));
    }
}

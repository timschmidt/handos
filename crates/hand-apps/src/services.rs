//! What screens need from the system.
//!
//! All methods return at once: the UI task answers them from what it knows,
//! and turns requests into messages for the tasks that do the work. Changes
//! come back as a [`Notice`](crate::Notice). [`Fake`](crate::fake::Fake)
//! implements everything for the simulator and the tests.

mod comms;
mod media;
mod pim;
mod tools;

pub use comms::*;
pub use media::*;
pub use pim::*;
pub use tools::*;

use hand_ui::{Key, Str, TextBuf};

/// Days since 1 January 1970, a Thursday.
pub type Day = i32;

/// A day and the minutes since its midnight.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, PartialOrd, Ord)]
pub struct Moment {
    pub day: Day,
    pub minute: u16,
}

/// Local time.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DateTime {
    pub year: u16,
    /// 1 to 12.
    pub month: u8,
    pub day: u8,
    /// 0 is Monday.
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
}

impl DateTime {
    /// Minutes since midnight.
    #[must_use]
    pub fn minutes(&self) -> i32 {
        i32::from(self.hour) * 60 + i32::from(self.minute)
    }

    #[must_use]
    pub fn moment(&self) -> Moment {
        Moment { day: day_number(self.year.into(), self.month, self.day), minute: self.minutes() as u16 }
    }

    /// The reverse, for years that a `u16` holds.
    #[must_use]
    pub fn at(m: Moment) -> Self {
        // Counted in years from March, so that a leap day is a year's last.
        let days = i64::from(m.day) + 719_468;
        let era = days.div_euclid(146_097);
        let in_era = days.rem_euclid(146_097);
        let year = (in_era - in_era / 1460 + in_era / 36_524 - in_era / 146_096) / 365;
        let in_year = in_era - (365 * year + year / 4 - year / 100);
        let month = (5 * in_year + 2) / 153;
        let day = in_year - (153 * month + 2) / 5 + 1;
        let month = if month < 10 { month + 3 } else { month - 9 };
        let year = year + era * 400 + i64::from(month <= 2);
        Self {
            year: year.clamp(0, 65_535) as u16,
            month: month as u8,
            day: day as u8,
            weekday: weekday(m.day),
            hour: (m.minute / 60 % 24) as u8,
            minute: (m.minute % 60) as u8,
        }
    }
}

/// The number of a date. A day past the month's end counts into the next.
#[must_use]
pub fn day_number(year: i32, month: u8, day: u8) -> Day {
    let month = i64::from(month.clamp(1, 12));
    let year = i64::from(year) - i64::from(month <= 2);
    let in_year = (153 * ((month + 9) % 12) + 2) / 5 + i64::from(day) - 1;
    let era = year.div_euclid(400);
    let y = year.rem_euclid(400);
    (era * 146_097 + y * 365 + y / 4 - y / 100 + in_year - 719_468) as Day
}

/// 0 is Monday.
#[must_use]
pub fn weekday(day: Day) -> u8 {
    (i64::from(day) + 3).rem_euclid(7) as u8
}

/// Hardware that differs between devices.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Part {
    Modem,
    Audio,
    ScreenLight,
    Card,
}

/// Something that is on or off.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Flag {
    Night,
    Silent,
    Aeroplane,
    /// Battery saver at 15 %.
    Saver,
}

/// A level from 0 to 100.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Level {
    ScreenLight,
    Volume,
}

/// Something only the system can do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    /// Flash the panel clean.
    Clean,
    /// Lock and go to standby.
    Sleep,
    Restart,
    /// Off until the side key is pressed.
    SwitchOff,
    /// Disconnect the battery until USB wakes it.
    StorageMode,
}

/// What the USB port does while a computer is connected.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum UsbUse {
    ChargeOnly,
    #[default]
    Developer,
    CardReader,
}

pub trait Device {
    fn now(&self) -> DateTime;
    fn version(&self) -> &str;
    /// Start-up progress in percent.
    fn started(&self) -> u8;
    fn has(&self, p: Part) -> bool;
    fn flag(&self, f: Flag) -> bool;
    fn set_flag(&mut self, f: Flag, on: bool);
    fn level(&self, l: Level) -> i32;
    fn set_level(&mut self, l: Level, v: i32);
    /// The present value of a settings page, as its row shows it.
    fn setting(&self, page: usize) -> Str<32>;
    fn act(&mut self, a: Action);
    fn set_usb(&mut self, u: UsbUse);
    /// A computer or a charger is connected.
    fn on_usb(&self) -> bool;
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
    pub millivolts: u16,
    /// Negative while discharging.
    pub milliamps: i16,
    /// Until empty, at today's average use.
    pub hours_left: u16,
}

pub trait Power {
    fn battery(&self) -> Battery;
    /// The charge in percent over the last 48 hours, oldest first; returns
    /// how many points were written.
    fn history(&self, out: &mut [u8]) -> usize;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Radio {
    Wifi,
    Bluetooth,
    Mesh,
    Cellular,
    Gps,
}

impl Radio {
    pub const ALL: [Radio; 5] = [Radio::Wifi, Radio::Bluetooth, Radio::Mesh, Radio::Cellular, Radio::Gps];
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RadioState {
    /// `None` where the hardware is missing.
    pub on: Option<bool>,
    /// One word or two, for the quick panel.
    pub short: Str<16>,
    /// What it is doing, for the radios page.
    pub detail: Str<48>,
    /// Its share of what the radios used today, in percent.
    pub share: u8,
}

/// A Wi-Fi network.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Network {
    pub name: Str<32>,
    /// "Connected", "Saved", or its protection.
    pub state: Str<16>,
    /// 0 to 4.
    pub bars: u8,
    pub locked: bool,
    pub connected: bool,
    pub saved: bool,
}

pub trait Radios {
    fn radio(&self, r: Radio) -> RadioState;
    fn set_radio(&mut self, r: Radio, on: bool);
    fn networks(&self) -> usize;
    fn network(&self, i: usize) -> Option<Network>;
    fn join(&mut self, i: usize, password: &str);
}

/// What the list of notes shows.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct NoteHead {
    pub id: u32,
    /// The first line; empty for a locked private note.
    pub title: Str<48>,
    /// The start of the text.
    pub preview: Str<48>,
    pub changed: Moment,
    pub private: bool,
    pub category: Str<24>,
}

pub trait Notes {
    fn notes(&self) -> usize;
    fn note(&self, i: usize) -> Option<NoteHead>;
    /// The note's text for editing; every change is stored as it is made.
    fn note_text(&mut self, id: u32) -> Option<&mut dyn TextBuf>;
    /// Makes an empty note and returns its id.
    fn add_note(&mut self) -> u32;
    fn copy_note(&mut self, id: u32) -> Option<u32>;
    fn trash_note(&mut self, id: u32);
    fn restore_note(&mut self, id: u32);
}

/// The app a search result belongs to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Contact,
    Message,
    Event,
    Place,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Hit {
    pub kind: Kind,
    /// The record's id: a contact, a conversation, an event, a place.
    pub id: u32,
    pub title: Str<32>,
    pub detail: Str<40>,
}

pub trait Finder {
    /// Calls `hit` with the best results for `what`, grouped by kind.
    fn find(&self, what: &str, hit: &mut dyn FnMut(Hit));
}

/// The terminal's picture: lines of plain text.
pub trait Console {
    fn name(&self) -> Str<32>;
    fn line(&self, i: usize) -> Str<96>;
    /// Column and line of the cursor.
    fn cursor(&self) -> (usize, usize);
    fn type_key(&mut self, k: Key);
}

/// All services together.
pub trait System:
    Device
    + Power
    + Radios
    + Notes
    + Finder
    + Console
    + Records
    + Agenda
    + Contacts
    + Tasks
    + Messages
    + MeshNet
    + Phone
    + Settings
    + Vault
    + Clocks
    + Files
    + Sensors
    + Tape
    + Player
    + Recorder
    + Books
    + Pictures
{
}
impl<
    T: Device
        + Power
        + Radios
        + Notes
        + Finder
        + Console
        + Records
        + Agenda
        + Contacts
        + Tasks
        + Messages
        + MeshNet
        + Phone
        + Settings
        + Vault
        + Clocks
        + Files
        + Sensors
        + Tape
        + Player
        + Recorder
        + Books
        + Pictures,
> System for T
{
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against a count day by day.
    #[test]
    fn day_numbers_follow_the_calendar() {
        let (mut y, mut m, mut d) = (1970u16, 1u8, 1u8);
        for n in 0..60_000 {
            let t = DateTime::at(Moment { day: n, minute: 61 });
            assert_eq!((t.year, t.month, t.day, t.hour, t.minute), (y, m, d, 1, 1));
            assert_eq!(i32::from(t.weekday), (n + 3) % 7);
            assert_eq!(t.moment(), Moment { day: n, minute: 61 });
            let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
            let len = [31, 28 + u8::from(leap), 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][usize::from(m) - 1];
            d += 1;
            if d > len {
                (d, m) = (1, m + 1);
            }
            if m > 12 {
                (m, y) = (1, y + 1);
            }
        }
        assert_eq!(day_number(2026, 12, 24), 20_811);
        assert_eq!(day_number(1969, 12, 31), -1);
        _ = DateTime::at(Moment { day: i32::MIN, minute: u16::MAX });
    }
}

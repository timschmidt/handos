//! What screens need from the system.
//!
//! All methods return at once: the UI task answers them from what it knows,
//! and turns requests into messages for the tasks that do the work. Changes
//! come back as a [`Notice`](crate::Notice). [`Fake`](crate::fake::Fake)
//! implements everything for the simulator and the tests.

use hand_ui::{Key, Str, TextBuf};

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

/// An entry in the calendar.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Event {
    pub title: Str<48>,
    pub place: Str<32>,
    /// How far it is, or what to bring.
    pub note: Str<32>,
    /// Minutes since midnight.
    pub from: u16,
    pub to: u16,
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
    /// Entry `i` of the day `days` from today.
    fn event(&self, days: i32, i: usize) -> Option<Event>;
    fn alarm(&self) -> Option<Alarm>;
    fn snooze(&mut self, minutes: u16);
    fn stop_alarm(&mut self);
}

pub trait Inbox {
    fn unread(&self) -> u32;
    /// Who wrote the unread messages.
    fn unread_from(&self) -> Str<48>;
}

/// What the list of notes shows.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct NoteHead {
    pub id: u32,
    /// The first line; empty for a locked private note.
    pub title: Str<48>,
    /// The start of the text.
    pub preview: Str<48>,
    pub changed: Str<12>,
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
pub trait System: Device + Power + Radios + Agenda + Inbox + Notes + Finder + Console {}
impl<T: Device + Power + Radios + Agenda + Inbox + Notes + Finder + Console> System for T {}

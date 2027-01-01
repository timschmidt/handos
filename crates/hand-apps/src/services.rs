//! What screens need from the system.
//!
//! All methods return at once: the UI task answers them from what it knows,
//! and turns requests into messages for the tasks that do the work. Changes
//! come back as a [`Notice`](crate::Notice). [`Fake`](crate::fake::Fake)
//! implements everything for the simulator and the tests.

mod backup;
mod bench;
mod comms;
mod exchange;
mod games;
mod media;
mod nav;
mod pim;
mod programs;
mod sync;
mod tools;
mod vault;
mod vpn;

pub use backup::*;
pub use bench::*;
pub use comms::*;
pub use exchange::*;
pub use games::*;
pub use media::*;
pub use nav::*;
pub use pim::*;
pub use programs::*;
pub use sync::*;
pub use tools::*;
pub use vault::*;
pub use vpn::*;

use crate::strings::{EN, Strings};
use core::fmt;
use hand_ui::{Canvas, Key, Movement, Str, TextBuf};

/// Days since 1 January 1970, a Thursday.
pub type Day = i32;

/// A day and the minutes since its midnight.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, PartialOrd, Ord)]
pub struct Moment {
    pub day: Day,
    pub minute: u16,
}

impl Moment {
    /// False for what was written while nobody knew the time: 1970 in our
    /// stores, and on a card the first minute of 1980 or, by `hand-fs`, of
    /// 2000. No screen shows such a one.
    #[must_use]
    pub fn is_known(&self) -> bool {
        const NOBODY_KNEW: [Day; 2] = [day_number(1980, 1, 1), day_number(2000, 1, 1)];
        self.day > 0 && !(self.minute == 0 && NOBODY_KNEW.contains(&self.day))
    }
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
pub const fn day_number(year: i32, month: u8, day: u8) -> Day {
    let month = if month < 1 {
        1
    } else if month > 12 {
        12
    } else {
        month as i64
    };
    let year = year as i64 - (month <= 2) as i64;
    let in_year = (153 * ((month + 9) % 12) + 2) / 5 + day as i64 - 1;
    let era = year.div_euclid(400);
    let y = year.rem_euclid(400);
    (era * 146_097 + y * 365 + y / 4 - y / 100 + in_year - 719_468) as Day
}

/// 0 is Monday.
#[must_use]
pub fn weekday(day: Day) -> u8 {
    (i64::from(day) + 3).rem_euclid(7) as u8
}

/// Hardware that differs between devices, and that something here works.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Part {
    /// The motion sensor has its program, or may still get it.
    Motion,
    Modem,
    Audio,
    ScreenLight,
    /// The light of the keys. Where the screen has one, it follows that.
    KeyLight,
    Card,
    /// The player: sound, and a card with the music.
    Music,
}

/// What a device may not be able to do yet, although there is a place for it.
/// A row or a button that would do nothing is left out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Feature {
    /// Buttons that nothing stands behind on any device: only the pictures of
    /// the design show them.
    Planned,
    Act(Action),
    Request(Request),
    Pref(Pref),
    Flag(Flag),
    /// What the USB port can do beside charging.
    Usb(UsbUse),
    /// The app that begins with this screen.
    App(crate::Id),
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
    /// The light: the screen's, which that of the keys follows, or that of the
    /// keys alone where the screen has none.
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
    /// Restart into the chip's own loader, for a new firmware over USB.
    Install,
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
    /// The words of the screens: English, or the language of
    /// [`Pref::Language`] once somebody has brought it.
    fn words(&self) -> &'static Strings {
        &EN
    }
    fn set_words(&mut self, _: &'static Strings) {}
    fn now(&self) -> DateTime;
    /// Whether anything has told the time since the clock last stood still.
    /// If not, `now` is a number like any other, and no screen shows it.
    fn knows_time(&self) -> bool;
    fn version(&self) -> &str;
    /// The number of the release; 0 if it is none.
    fn build(&self) -> u32;
    /// Since the start.
    fn minutes_up(&self) -> u32;
    /// Start-up progress in percent.
    fn started(&self) -> u8;
    fn has(&self, p: Part) -> bool;
    /// How the clock goes, as it is kept: for the settings only.
    fn drift(&self) -> Option<[u8; 4]> {
        None
    }
    fn set_drift(&mut self, _: [u8; 4]) {}
    /// Whether anything happens when this is used.
    fn built(&self, _: Feature) -> bool {
        true
    }
    fn flag(&self, f: Flag) -> bool;
    fn set_flag(&mut self, f: Flag, on: bool);
    /// Whether the owner wants the flag as it is. What came by itself also goes
    /// by itself, and is not to be kept.
    fn is_chosen(&self, _: Flag) -> bool {
        true
    }
    fn level(&self, l: Level) -> i32;
    fn set_level(&mut self, l: Level, v: i32);
    /// The present value of a settings page, as its row shows it.
    fn setting(&self, page: usize) -> Str<32>;
    fn act(&mut self, a: Action);
    fn set_usb(&mut self, u: UsbUse);
    /// A computer or a charger is connected, whether or not the battery is
    /// being charged.
    fn on_usb(&self) -> bool;
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Battery {
    pub percent: u8,
    /// Being charged; on USB that may be off, or done.
    pub charging: bool,
    pub millivolts: u16,
    /// Negative while discharging.
    pub milliamps: i16,
    /// Until it is empty, if it goes on as in the last `measured` hours; 0 if
    /// nobody can say.
    pub hours_left: u16,
    pub measured: u16,
    /// What the gauge believes is in it, and how much it holds when full; 0 if
    /// it does not know this cell.
    pub left_mah: u16,
    pub full_mah: u16,
}

impl Battery {
    /// Whether anything has read the gauge: no battery has 0 volts.
    #[must_use]
    pub fn is_known(&self) -> bool {
        self.millivolts != 0
    }
}

/// What was on in an hour of the past. Indexes into `Strings::was_on`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Was {
    /// Somebody has touched a key or the glass.
    Used,
    Wifi,
    Bluetooth,
    Mesh,
    Cellular,
    Gps,
    Sound,
    Usb,
}

impl Was {
    pub const ALL: [Self; 8] =
        [Self::Used, Self::Wifi, Self::Bluetooth, Self::Mesh, Self::Cellular, Self::Gps, Self::Sound, Self::Usb];
}

/// An hour of the past.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Hour {
    /// The charge at its end.
    pub percent: u8,
    /// A bit for each [`Was`] that was so at any time in it.
    pub on: u8,
}

impl Hour {
    /// So many are kept: a week.
    pub const MOST: usize = 7 * 24;

    #[must_use]
    pub fn was(&self, w: Was) -> bool {
        self.on >> w as u8 & 1 != 0
    }
}

/// What takes much from the battery as long as it is on. Indexes into
/// `Strings::loads`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Load {
    Processor,
    Wifi,
    Bluetooth,
    Mesh,
    Cellular,
    Gps,
    Sound,
    Card,
}

impl Load {
    pub const ALL: [Self; 8] =
        [Self::Processor, Self::Wifi, Self::Bluetooth, Self::Mesh, Self::Cellular, Self::Gps, Self::Sound, Self::Card];

    #[must_use]
    pub const fn radio(self) -> Option<Radio> {
        match self {
            Self::Wifi => Some(Radio::Wifi),
            Self::Bluetooth => Some(Radio::Bluetooth),
            Self::Mesh => Some(Radio::Mesh),
            Self::Cellular => Some(Radio::Cellular),
            Self::Gps => Some(Radio::Gps),
            _ => None,
        }
    }
}

/// Whether it is on, and who needs it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Holding {
    pub on: bool,
    pub by: Str<64>,
}

impl Holding {
    /// Adds one to those who need it.
    pub fn add(&mut self, who: &str) {
        if !self.by.is_empty() {
            self.by.push_str(", ");
        }
        self.by.push_str(who);
    }
}

pub trait Power {
    fn battery(&self) -> Battery;
    /// Who keeps it on. `None`: this device has none, or nobody can tell.
    fn holding(&self, l: Load) -> Option<Holding>;
    /// The hour that was so many before this one. `None`: nobody knows, or the
    /// device was off.
    fn hour(&self, ago: usize) -> Option<Hour>;
    /// Somebody has touched a key or the glass.
    fn note_use(&mut self) {}
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Radio {
    Wifi,
    Bluetooth,
    Mesh,
    Cellular,
    Gps,
}

/// Unread messages, if there is an app to read them with. The others wait until there is.
pub fn unread(sys: &dyn System) -> u32 {
    if sys.built(Feature::App(crate::Id::Messages)) { sys.unread() } else { 0 }
}

impl Radio {
    pub const ALL: [Radio; 5] = [Radio::Wifi, Radio::Bluetooth, Radio::Mesh, Radio::Cellular, Radio::Gps];
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RadioState {
    /// `None` where the hardware is missing, or nothing works it.
    pub on: Option<bool>,
    /// One word or two, for the quick panel.
    pub short: Str<16>,
    /// What it is doing, for the radios page.
    pub detail: Str<48>,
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
    /// Somebody else answers in the place of every page: see
    /// [`Radios::test_network`].
    pub wants_sign_in: bool,
}

pub trait Radios {
    fn radio(&self, r: Radio) -> RadioState;
    fn set_radio(&mut self, r: Radio, on: bool);
    fn networks(&self) -> usize;
    fn network(&self, i: usize) -> Option<Network>;
    /// Somebody has looked for them since the list was opened.
    fn networks_known(&self) -> bool {
        true
    }
    fn join(&mut self, i: usize, password: &str);
    /// Leaves this network and deletes its password.
    fn forget(&mut self, _i: usize) {}
    /// Whether the network that is joined leads to the Internet, or to a page
    /// to sign in at. Its [`Network::state`] tells. That asks a page of the
    /// project, so only the owner begins it.
    fn test_network(&mut self) {}
    /// What networks know this device by. Empty if nobody can tell.
    fn wifi_address(&self) -> Str<17> {
        Str::new()
    }

    // Keyboards over Bluetooth. Whoever has no such radio leaves them out.

    /// Those that are paired, and behind them those that were found.
    fn keyboards(&self) -> usize {
        0
    }
    fn keyboard(&self, _i: usize) -> Option<Keyboard> {
        None
    }
    fn keyboard_search(&self) -> Search {
        Search::Cannot
    }
    /// Looks for a limited time.
    fn look_for_keyboards(&mut self) {}
    fn pair_keyboard(&mut self, _id: u64) {}
    /// How far that is, and with whom.
    fn keyboard_step(&self) -> Option<(Str<32>, KeyboardStep)> {
        None
    }
    /// Yes to [`KeyboardStep::Unchecked`].
    fn trust_keyboard(&mut self) {}
    /// Ends the pairing, or forgets how it ended.
    fn end_keyboard_step(&mut self) {}
    /// Deletes what it was paired with. One that is connected goes.
    fn forget_keyboard(&mut self, _id: u64) {}
}

/// An external keyboard.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Keyboard {
    /// The list changes while one looks at it; this does not.
    pub id: u64,
    pub name: Str<32>,
    pub state: Str<48>,
    pub paired: bool,
    /// It is paired, but knows us no more: it can be paired again as it stands.
    pub again: bool,
    pub connected: bool,
    /// 0 to 4, of one that is not paired.
    pub bars: u8,
}

/// Whether somebody looks for keyboards.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Search {
    /// Not now: one is connected, or the radio does something else.
    Cannot,
    Never,
    Looks,
    /// It is over.
    Done,
}

/// How far pairing is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyboardStep {
    Calls,
    /// To be typed there. Six digits.
    Passkey(u32),
    /// It has no way to type one: does the owner want it all the same?
    Unchecked,
    Done,
    Failed(KeyboardTrouble),
}

/// `Strings::keyboard_troubles`, in its order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyboardTrouble {
    Gone,
    /// It cannot do LE Secure Connections.
    TooOld,
    Passkey,
    /// It knows nothing of us any more.
    Forgotten,
    NoKeyboard,
    Refused,
    /// There are as many as can be kept.
    Full,
}

/// What the list of notes shows.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct NoteHead {
    pub id: u32,
    /// The first line; empty for a private note that is locked.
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
    /// The same by its id, wherever it is in the list.
    fn note_head(&self, id: u32) -> Option<NoteHead>;
    /// Categories are those of [`Records::category`] for a note's kind.
    fn set_note_category(&mut self, id: u32, i: Option<u8>);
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
    /// The screen itself finds these, among those of the launcher.
    App,
    /// And these, among the pages of Settings.
    Setting,
    Contact,
    Message,
    Event,
    Task,
    Note,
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

/// A computer to work on.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Host {
    pub name: Str<24>,
    /// Who, where, and how one proves it.
    pub detail: Str<48>,
    pub state: HostState,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum HostState {
    /// Nothing that a stranger could stand in for, such as a cable.
    #[default]
    Plain,
    /// Its key is known.
    Known,
    New,
    Connected,
}

/// How to reach a host, by SSH if nothing else is said.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HostForm {
    pub name: Str<24>,
    /// A name or a number.
    pub address: Str<64>,
    pub port: u16,
    pub user: Str<32>,
    /// An SSH key in the vault, by its id. The password is asked for if there
    /// is none, or if the host does not take it.
    pub key: Option<u32>,
    /// What to start there instead of the shell, such as `tmux new -A`.
    pub command: Str<64>,
    /// [`Link::OldExchange`] is not asked about here.
    pub old_is_fine: bool,
    /// The jump host, by its [`Console::host_id`]: the connection goes to that
    /// one, and through it to this. If it is not in the list any more, there
    /// is no connection.
    pub via: Option<u8>,
    /// By Telnet, which protects nothing: for equipment that knows no better.
    /// User, key and command are not used then; the host asks for what it wants.
    pub telnet: bool,
}

/// The port that a host is reached at if nobody says another.
#[must_use]
pub fn usual_port(telnet: bool) -> u16 {
    if telnet { 23 } else { 22 }
}

/// How SSH agrees on the keys of a connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Exchange {
    MlKem,
    /// Of OpenSSH before 9.9.
    Sntrup,
    /// Without protection against quantum computers.
    X25519,
}

impl Exchange {
    /// As OpenSSH calls it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::MlKem => "mlkem768x25519-sha256",
            Self::Sntrup => "sntrup761x25519-sha512",
            Self::X25519 => "curve25519-sha256",
        }
    }

    /// Whether a quantum computer cannot open later what is recorded now.
    #[must_use]
    pub fn is_quantum_safe(self) -> bool {
        self != Self::X25519
    }
}

/// What the terminal's connection is doing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Link {
    /// It ended; why, in a few words, if not as wished.
    Closed(Str<48>),
    Connecting,
    /// Nothing is known of the host: [`Console::trust_key`] after a person
    /// has compared its key.
    NewKey {
        /// "ED25519"
        kind: Str<16>,
        /// SHA-256 in base 64, 43 letters.
        print: Str<44>,
    },
    /// The host has another key than before. This is the end, unless the new
    /// one is given to [`Console::replace_key`].
    ChangedKey {
        kind: Str<16>,
        print: Str<44>,
    },
    /// The host is the right one, but whoever records the connection could read
    /// it with a quantum computer one day. Nothing secret was sent yet:
    /// [`Console::connect_anyway`].
    OldExchange,
    /// [`Console::answer_host`] with the password. `again`: the last one was
    /// wrong.
    Password {
        again: bool,
    },
    /// The host asks something in its own words, which nobody has checked.
    Question {
        text: Str<96>,
        /// The answer may be seen while it is typed.
        shown: bool,
    },
    Open,
}

/// Connections that can be open at the same time. Each costs some 100 KB of
/// PSRAM: a terminal with its scrollback, and what the connection works in.
pub const SESSIONS: usize = 2;

/// The columns of an upright terminal: of what is usual, in large letters, and
/// in small ones.
pub const COLUMNS: [usize; 3] = [40, 30, 48];

/// A line that is kept to be sent to hosts.
pub type Snippet = Str<120>;
/// So many of them.
pub const SNIPPETS: usize = 12;

/// One of the [`SESSIONS`], open or not any more.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionRow {
    pub host: usize,
    pub name: Str<24>,
    /// For the files of the host, and not for a shell.
    pub files: bool,
    /// It is open, or about to be.
    pub is_live: bool,
}

/// Hosts, and terminals on some of them. One of the [`SESSIONS`] is in use;
/// all that says nothing else is about that one.
pub trait Console {
    fn host(&self, i: usize) -> Option<Host>;
    /// For editing; none for a host that is not reached by SSH.
    fn host_form(&self, i: usize) -> Option<HostForm>;
    /// What [`HostForm::via`] calls it; unlike `i` it never changes.
    fn host_id(&self, i: usize) -> Option<u8>;
    /// How the last connection to it agreed on its keys, if there was one.
    fn host_exchange(&self, i: usize) -> Option<Exchange>;
    /// Changes host `i`, or adds one behind the last. False if there is no
    /// room for another.
    fn set_host(&mut self, i: usize, h: &HostForm) -> bool;
    fn trash_host(&mut self, i: usize);
    fn restore_host(&mut self);
    /// Opens a shell in a session that is free, and uses that. What follows is
    /// in [`Console::link`]. False if all are taken.
    fn connect(&mut self, i: usize) -> bool;
    /// None if it was never used.
    fn session(&self, k: usize) -> Option<SessionRow>;
    fn session_in_use(&self) -> usize;
    fn use_session(&mut self, k: usize);
    /// The same host again after the connection ended. What is on the screen
    /// stays.
    fn reconnect(&mut self);
    fn link(&self) -> Link;
    /// The one that the link is or was with.
    fn host_in_use(&self) -> Option<usize>;
    fn trust_key(&mut self);
    /// The last six characters of the new key, typed by a person. False, and
    /// nothing is done, if they are others.
    fn replace_key(&mut self, typed: &str) -> bool;
    /// The answer to [`Link::OldExchange`]. `always`: this host is not asked
    /// about again, see [`HostForm::old_is_fine`].
    fn connect_anyway(&mut self, always: bool);
    fn answer_host(&mut self, answer: &str);
    fn disconnect(&mut self);
    /// The host, or the title that its program has set.
    fn name(&self) -> Str<32>;
    /// Many columns, for a device on its side.
    /// How the picture lies, and whether its letters are large.
    fn set_wide(&mut self, wide: bool, large: bool);
    /// For an upright one. `i`: one of [`COLUMNS`].
    fn set_columns(&mut self, i: usize);
    /// Columns and rows.
    fn console_size(&self) -> (usize, usize);
    /// Draws the whole picture from row `y` of the canvas down.
    fn draw_console(&self, c: &mut Canvas<'_>, y: i32);
    fn type_key(&mut self, k: Key);
    /// False if it is too much at once.
    fn paste_console(&mut self, text: &str) -> bool;
    /// Rows back into what has gone by, or forward if negative.
    fn scroll_console(&mut self, rows: i32);
    /// Marks the word at a pixel of the picture, or all from the mark that
    /// began there to this one.
    fn mark_console(&mut self, x: i32, y: i32, begin: bool);
    fn unmark_console(&mut self);
    /// The marked text; without a mark, all that is to be seen.
    fn copy_console(&self, out: &mut dyn fmt::Write);
    /// In the order in which they were made.
    fn snippet(&self, i: usize) -> Option<Snippet>;
    /// Changes one, or adds one behind the last. False without room.
    fn set_snippet(&mut self, i: usize, line: &str) -> bool;
    fn trash_snippet(&mut self, i: usize);
    /// Brings back the one that was deleted last.
    fn restore_snippet(&mut self);
}

/// An alarm is easily missed: the motor is switched off, and the board has no
/// speaker. The audio model rings in headphones, which nobody wears at night,
/// and cannot tell whether they are plugged in; the other one has no sound.
#[must_use]
pub fn is_missed<S: Settings + ?Sized>(sys: &S) -> bool {
    sys.pref(Pref::Vibrate) == 0
}

/// How much moves. It is one setting with two rows: [`Pref::Movement`] has the
/// pace, and [`Pref::LessMovement`] is its last choice as a switch.
#[must_use]
pub fn movement<S: Settings + ?Sized>(sys: &S) -> Movement {
    match (sys.pref(Pref::LessMovement), sys.pref(Pref::Movement)) {
        (0, 1) => Movement::Half,
        (0, _) => Movement::Full,
        _ => Movement::Pages,
    }
}

/// Text is large where there is room for it.
#[must_use]
pub fn large<S: Settings + ?Sized>(sys: &S) -> bool {
    sys.pref(Pref::RowSize) != 0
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
    + Trash
    + Agenda
    + Contacts
    + Tasks
    + Messages
    + MeshNet
    + Post
    + Vpn
    + Phone
    + Settings
    + Vault
    + Clocks
    + Files
    + FarFiles
    + Sensors
    + Bench
    + Tape
    + Player
    + Games
    + Recorder
    + Books
    + Pictures
    + Maps
    + Programs
    + Computers
    + Backups
    + CardRecords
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
        + Trash
        + Agenda
        + Contacts
        + Tasks
        + Messages
        + MeshNet
        + Post
        + Vpn
        + Phone
        + Settings
        + Vault
        + Clocks
        + Files
        + FarFiles
        + Sensors
        + Bench
        + Tape
        + Player
        + Games
        + Recorder
        + Books
        + Pictures
        + Maps
        + Programs
        + Computers
        + Backups
        + CardRecords,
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

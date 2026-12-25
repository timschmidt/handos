//! Settings, PIN, vault, clock, files, sensors, and what crashed.

use super::DateTime;
use hand_ui::Str;

/// A value that a settings page changes. What the numbers mean is said by
/// the page: 0 and 1 for a switch, percent for a slider, the place in the
/// list for a choice.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Pref {
    LightTime,
    Movement,
    RowSize,
    Vibrate,
    MessageSound,
    AlarmSound,
    Recordings,
    HoldTime,
    RepeatTime,
    EnterSends,
    KeyLight,
    LockAfter,
    LockNews,
    EraseVault,
    LockVault,
    TimeFrom,
    Zone,
    Hours24,
    WeekStart,
    Units,
    DecimalSign,
    Region,
    LessMovement,
    Speech,
    SpeechRate,
    LookForUpdates,
    EarlyVersions,
}

impl Pref {
    pub const COUNT: usize = Self::EarlyVersions as usize + 1;
}

/// A line of text that only the system knows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Info {
    /// When and how well the clock was set.
    ClockSet,
    /// "Up to date · asked Wed 21:14"
    UpdateState,
    /// The version that can be gone back to; empty if there is none.
    OldVersion,
    Model,
}

/// Room on a store, in kilobytes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Space {
    pub free: u32,
    pub all: u32,
}

/// A part of the board, as found at start-up.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PartRow {
    pub chip: Str<24>,
    pub found: bool,
}

/// Something only these pages ask for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request {
    TrySound,
    EjectCard,
    FormatCard,
    LookForUpdate,
    OldVersion,
    SaveCrash,
}

/// Why an app stopped.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Crash {
    /// An index into `Strings::apps`.
    pub app: usize,
    /// What was saved until when; empty if nothing was at risk.
    pub saved: Str<64>,
    /// For the bug report. No messages, contacts or positions.
    pub lines: [Str<40>; 6],
}

pub trait Settings {
    fn pref(&self, p: Pref) -> i32;
    fn set_pref(&mut self, p: Pref, v: i32);
    fn info(&self, i: Info) -> Str<48>;
    fn set_clock(&mut self, t: DateTime);
    /// The name that others on the mesh see.
    fn mesh_name(&self) -> Str<32>;
    fn set_mesh_name(&mut self, name: &str);
    fn card_space(&self) -> Option<Space>;
    fn inner_space(&self) -> Space;
    /// Kilobytes that music, pictures, recordings, maps and the rest take.
    fn used(&self, what: usize) -> u32;
    /// In the order of `Strings::parts`.
    fn part(&self, i: usize) -> Option<PartRow>;
    fn request(&mut self, r: Request);
    fn crash(&self) -> Option<Crash>;
}

/// What the PIN opens.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lock {
    Device,
    Vault,
    Notes,
}

/// What wrong PINs have led to.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Tries {
    /// Wrong tries since the last right one.
    pub wrong: u32,
    /// Seconds until the next one is taken; it grows with each.
    pub wait: u32,
}

/// With [`Pref::EraseVault`], so many wrong tries erase what is locked.
pub const ERASE_AFTER: u32 = 10;

/// A one-time code.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Code {
    pub title: Str<32>,
    pub sub: Str<32>,
    pub digits: Str<12>,
    /// Seconds that it stays valid, and that it is valid in all.
    pub left: u8,
    pub period: u8,
}

/// A login or a key. The secret itself is only copied, never listed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Secret {
    pub title: Str<32>,
    pub sub: Str<48>,
}

pub trait Vault {
    fn is_open(&self, l: Lock) -> bool;
    fn close(&mut self, l: Lock);
    fn has_pin(&self) -> bool;
    fn set_pin(&mut self, pin: &str);
    /// True if the PIN is right. While there is a wait, no try is taken.
    fn try_pin(&mut self, l: Lock, pin: &str) -> bool;
    fn tries(&self) -> Tries;
    /// These are empty while the vault is closed.
    fn code(&self, i: usize) -> Option<Code>;
    fn login(&self, i: usize) -> Option<Secret>;
    fn key(&self, i: usize) -> Option<Secret>;
    /// The password of login `i`, or the public half of key `i`. Whoever
    /// keeps the clipboard forgets it after a minute.
    fn reveal(&mut self, key: bool, i: usize) -> Str<256>;
}

/// A place in the world clock.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct City {
    pub name: Str<24>,
    /// Minutes that it is ahead of us now.
    pub ahead: i16,
}

/// An alarm that is not an event.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Wake {
    pub minute: u16,
    pub name: Str<24>,
    /// Bit 0 is Monday; none of them means once.
    pub days: u8,
    /// For one that rings once.
    pub day: i32,
    pub on: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Timer {
    /// Seconds; 0 when none is set.
    pub all: u32,
    pub left: u32,
    pub running: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Stopwatch {
    /// Tenths of a second.
    pub tenths: u32,
    pub running: bool,
    pub laps: usize,
}

pub trait Clocks {
    fn city(&self, i: usize) -> Option<City>;
    fn wake(&self, i: usize) -> Option<Wake>;
    /// Stores alarm `i`, or adds one behind the last.
    fn set_wake(&mut self, i: usize, w: &Wake);
    fn timer(&self) -> Timer;
    fn start_timer(&mut self, seconds: u32);
    fn pause_timer(&mut self, pause: bool);
    fn stopwatch(&self) -> Stopwatch;
    /// The length of lap `i` and the time when it ended, in tenths.
    fn lap(&self, i: usize) -> (u32, u32);
    fn run_stopwatch(&mut self, run: bool);
    fn add_lap(&mut self);
    fn reset_stopwatch(&mut self);
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FileRow {
    pub name: Str<64>,
    pub folder: bool,
    pub bytes: u64,
}

/// One folder at a time is open.
pub trait Files {
    /// Below the store's root; empty for the root itself.
    fn folder(&self) -> Str<96>;
    /// The card, or the store inside.
    fn on_card(&self) -> bool;
    fn use_card(&mut self, card: bool);
    fn files(&self) -> usize;
    fn file(&self, i: usize) -> Option<FileRow>;
    fn enter_folder(&mut self, i: usize);
    /// False at the root.
    fn leave_folder(&mut self) -> bool;
    fn trash_file(&mut self, i: usize);
    fn restore_file(&mut self);
}

/// What the sensors page shows.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Sense {
    /// Hundredths of g for X, Y and Z.
    #[default]
    Motion,
    /// Steps today; the chart has one value for each quarter of an hour.
    Steps,
    /// Light and nearness, as the sensor counts.
    Light,
    /// Signal and noise of the mesh, dBm.
    Radio,
}

/// Values in a chart: one for each pixel.
pub const CHART: usize = 222;

pub trait Sensors {
    /// The present numbers; fewer than three for some.
    fn reading(&self, s: Sense) -> [Option<i32>; 3];
    /// The last values of line `k` for a chart, oldest first, from -128 at
    /// the bottom to 127. False if there is no such line.
    fn chart(&self, s: Sense, k: usize, out: &mut [i8; CHART]) -> bool;
    /// Keeps the numbers and the chart as they are.
    fn hold_sensors(&mut self, on: bool);
    fn sensors_held(&self) -> bool;
}

/// How the calculator works, kept while it is closed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalcState {
    pub memory: f64,
    pub radians: bool,
    /// An index into `Strings::places`.
    pub places: u8,
}

pub trait Tape {
    fn calc(&self) -> CalcState;
    fn set_calc(&mut self, c: CalcState);
    /// Line `back` before the last one: what was asked, and the result.
    fn tape(&self, back: usize) -> Option<(Str<64>, f64)>;
    fn add_tape(&mut self, what: &str, result: f64);
    fn clear_tape(&mut self);
}

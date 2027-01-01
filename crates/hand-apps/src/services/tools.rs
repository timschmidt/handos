//! Settings, PIN, vault, clock, files, sensors, and what crashed.

use super::{DateTime, Moment, weekday};
use crate::zones;
use hand_pim::zone::ZoneRule;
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
    /// See [`zones`](crate::zones).
    Zone,
    Hours24,
    WeekStart,
    Units,
    DecimalSign,
    Region,
    LessMovement,
    Speech,
    SpeechRate,
    /// [`LOOKS`] is on. It stood at 1 on every device before anything could
    /// look, and nobody had chosen that.
    LookForUpdates,
    EarlyVersions,
    /// Books are looked for on the whole card, not only in its folder.
    BooksAnywhere,
    /// How loud the screen reader is. The volume of all else, and Silent, do
    /// not matter to it: it is what its owner sees with.
    SpeechVolume,
    /// Which T-Deck Pro this is, as its owner says: nobody else can tell. 0 is
    /// unknown, see [`MODEL_AUDIO`].
    Model,
    /// The list of books goes by title, not by when they were read.
    BooksByTitle,
    /// The lights come on when somebody picks the device up.
    RaiseToWake,
    /// What is printed on external keyboards, as `Strings::key_layouts`.
    KeyLayout,
    /// A backup each night, if there is a card.
    NightBackup,
    /// How many columns the upright terminal has, as [`super::COLUMNS`].
    TermColumns,
    /// Where no map is on the card, pictures of one come from openstreetmap.org.
    OnlineMap,
    /// How a position is written: in degrees, by UTM or by MGRS.
    Coordinates,
    /// The maps on the card show paths first, and roads after them.
    TrailMap,
    /// Which of the region's networks the radio of the mesh is in, from 1. 0 as long as nobody has chosen a region:
    /// [`Self::Region`] is kept as Europe on devices that were never asked.
    MeshPreset,
    /// Of the screens: 0 is English, then as [`LANGUAGES`]. See
    /// [`Device::words`](super::Device::words).
    Language,
}

/// The one with a converter for sound. The other has a modem at the same pins,
/// which must not be driven then.
pub const MODEL_AUDIO: i32 = 1;
pub const MODEL_4G: i32 = 2;

/// The languages beside English, by the two letters of their tables, in the
/// order of the setting. It is kept as a number: a new one goes to the end.
pub const LANGUAGES: [&str; 2] = ["de", "fr"];

/// Of [`Pref::LookForUpdates`]: once a day, by itself.
pub const LOOKS: i32 = 2;

impl Pref {
    pub const COUNT: usize = Self::ALL.len();
    /// In their order. A new one goes to the end: the numbers are kept in
    /// flash.
    pub const ALL: [Self; 40] = {
        use Pref::*;
        [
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
            BooksAnywhere,
            SpeechVolume,
            Model,
            BooksByTitle,
            RaiseToWake,
            KeyLayout,
            NightBackup,
            TermColumns,
            OnlineMap,
            Coordinates,
            TrailMap,
            MeshPreset,
            Language,
        ]
    };

    /// What they are on a new device, in the order of [`Pref::ALL`].
    pub const FIRST: [i32; Self::COUNT] = {
        let mut all = [0; Self::COUNT];
        let on = [
            Self::LightTime,
            Self::Vibrate,
            Self::Recordings,
            Self::HoldTime,
            Self::RepeatTime,
            Self::KeyLight,
            Self::LockAfter,
            Self::LockNews,
            Self::Hours24,
            Self::NightBackup,
        ];
        let mut i = 0;
        while i < on.len() {
            all[on[i] as usize] = 1;
            i += 1;
        }
        all[Self::SpeechRate as usize] = 40;
        all[Self::SpeechVolume as usize] = 50;
        all
    };
}

/// A line of text that only the system knows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Info {
    /// When and how well the clock was set.
    ClockSet,
    /// "from GPS": who has set it.
    ClockFrom,
    Model,
    /// How the device is locked, in a word or two.
    Lock,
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
    /// Shakes the motor three times, whatever the owner has set.
    TryShake,
    EjectCard,
    /// The same card again, without taking it out.
    UseCard,
    FormatCard,
    /// A computer at the cable gets it as a USB drive.
    CardToUsb,
    /// That is over.
    CardFromUsb,
    LookForUpdate,
    /// The owner has agreed to the update of this build that is shown.
    InstallUpdate(u32),
    /// The new version that was found on the network goes onto the card.
    LoadUpdate,
    /// What came of it goes too.
    StopUpdate,
    /// The owner has agreed to have [`OldVersion`] back.
    GoBack,
    SaveCrash,
    /// What the hardware test has found, as a text on the card.
    SaveTest,
}

/// What the card is doing, for whoever wants to take it out.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CardUse {
    /// Nothing that somebody would miss.
    #[default]
    Rest,
    /// Music plays or a book is open. Their places are kept.
    Open,
    /// Something of the owner's would be lost, for this reason.
    Held(&'static str),
    /// Everything is being written and closed.
    Closing,
    /// It can be taken out.
    Out,
    /// There is no file system on it that this device knows.
    Unreadable,
    Formatting,
    /// A computer has it, by USB: see [`Lent`].
    Lent,
}

/// The card as a USB drive of a computer.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Lent {
    #[default]
    Rest,
    /// Everything of ours is being written and closed.
    Closing,
    /// No computer has found it yet.
    Waiting,
    /// Kilobytes that the computer has read and written, and since how many
    /// seconds it does neither.
    Used { read: u32, written: u32, quiet: u32 },
    /// HandOS takes it back and looks at it.
    Ending,
    /// That was the last time.
    Over(Back, Health),
}

/// Why the computer has the card no more. The places in `Strings::lend_over`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Back {
    Ejected,
    /// The owner has ended it.
    Asked,
    Locked,
    /// No computer came.
    Nobody,
    /// It went to sleep.
    Silent,
    /// The cable was pulled.
    Unplugged,
    /// A trial had its time.
    TimeUp,
    Failed,
}

/// How the card is after that. The places in `Strings::lend_health`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Health {
    /// Nothing was written.
    Same,
    Fine,
    /// The computer had not let go of it yet.
    Unfinished,
    /// Files or folders that lead nowhere.
    Faults,
    /// There is no card that we can read.
    Missing,
}

/// An update beside the version that runs.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Age {
    #[default]
    Newer,
    Same,
    Older,
}

/// Which of its parts would be installed now.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Shows {
    #[default]
    System,
    /// HandOS now, and the part for apps after the restart.
    Both,
    /// The part for apps alone.
    Apps,
}

/// An update that is signed and may be installed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Offer {
    pub version: Str<48>,
    pub build: u32,
    /// Kilobytes of what is installed now.
    pub kb: u32,
    pub age: Age,
    pub shows: Shows,
    /// The owner's apps run now, and will not with it.
    pub apps_rest: bool,
}

/// A new version on the network. Nothing of it is here yet.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Fresh {
    pub version: Str<48>,
    /// Kilobytes of the whole file.
    pub kb: u32,
}

/// The version from before the last update, which is still in the device.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct OldVersion {
    pub version: Str<48>,
    /// The owner's apps will not run with it.
    pub apps_rest: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum UpdateState {
    /// This build trusts no key, so it can install nothing.
    NoKey,
    /// Nobody has looked yet.
    #[default]
    Rest,
    Looking,
    /// There is no file for an update.
    Nothing,
    /// Neither there nor on the network is anything newer.
    Newest,
    /// There is no file, and the network could not be asked, for this reason.
    Unreached(&'static str),
    /// On the network. [`Settings::update_notes`] says what is new.
    Online(Fresh),
    /// It comes onto the card. With what is done, per mille.
    Loading(Fresh, u16),
    Found(Offer),
    /// With what is done, per mille.
    Installing(Offer, u16),
    /// For this reason; true if the owner's apps do not run now.
    Failed(&'static str, bool),
    /// This version is in place and starts with the next restart.
    Restart(Str<48>),
    /// All of this version is in place.
    Done(Str<48>),
    /// This version runs, and its part for apps is not there yet.
    AppsWait(Str<48>),
}

/// What a [`Crash`] has done.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Damage {
    /// The app was closed, and nothing else.
    #[default]
    Closed,
    /// HandOS had to start again with it.
    Restarted,
    /// No app: HandOS cannot read its store, leaves it as it is, and works
    /// with an empty one in memory. `app` and `saved` are not shown.
    NoStore,
}

/// Why an app stopped.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Crash {
    pub damage: Damage,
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
    /// What time servers say, if the owner has to decide between them and the
    /// clock. Once: until [`Settings::choose_time`] has the answer.
    fn other_time(&self) -> Option<DateTime> {
        None
    }
    fn choose_time(&mut self, _other: bool) {}
    /// The name that others on the mesh see.
    fn mesh_name(&self) -> Str<32>;
    fn set_mesh_name(&mut self, name: &str);
    fn card_space(&self) -> Option<Space>;
    fn update_state(&self) -> UpdateState {
        UpdateState::Rest
    }
    /// What the makers say about the version of [`UpdateState::Online`].
    fn update_notes(&self) -> &str {
        ""
    }
    /// Asking for it makes the device look for it, which takes some seconds.
    fn old_version(&self) -> Option<OldVersion> {
        None
    }
    fn card_use(&self) -> CardUse {
        CardUse::Rest
    }
    fn lent(&self) -> Lent {
        Lent::Rest
    }
    fn inner_space(&self) -> Space;
    /// Kilobytes that music, pictures, recordings, maps and the rest take, if
    /// that is known.
    fn used(&self, what: usize) -> Option<u32>;
    /// In the order of `Strings::parts`.
    fn part(&self, i: usize) -> Option<PartRow>;
    fn request(&mut self, r: Request);
    fn crash(&self) -> Option<Crash>;
}

/// A place in the world clock.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct City {
    pub name: Str<24>,
    /// As [`Pref::Zone`].
    pub zone: i32,
    /// Minutes that it is ahead of us now.
    pub ahead: i16,
}

/// An alarm that is not an event.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Wake {
    /// Given by the system, and no other alarm's before the next start.
    pub id: u32,
    pub minute: u16,
    pub name: Str<48>,
    /// Bit 0 is Monday; none of them means once.
    pub days: u8,
    /// For one that rings once.
    pub day: i32,
    pub on: bool,
    /// It has rung and was put off until this minute of the day. Whoever
    /// stores the alarm without it ends that too.
    pub again: Option<u16>,
}

impl Wake {
    /// It will ring, be it after a snooze.
    #[must_use]
    pub fn waits(&self) -> bool {
        self.on || self.again.is_some()
    }

    /// When it rings next after `now`, by a clock without summer time.
    #[must_use]
    pub fn next(&self, now: Moment) -> Moment {
        let first = now.day + i32::from(self.minute <= now.minute);
        let today = |d: &i32| self.days >> weekday(*d) & 1 != 0;
        let day = match self.days & 0x7F {
            0 if self.day > first => self.day,
            0 => first,
            _ => (first..first + 7).find(today).unwrap_or(first),
        };
        Moment { day, minute: self.minute }
    }
}

/// The alarms in memory. Each keeps its place while others come and go, so
/// that none has to be written anew because of another.
#[derive(Default)]
pub struct Wakes {
    places: [Option<Wake>; Self::MOST],
    made: u32,
    /// The one deleted last, for Undo.
    thrown: Option<Wake>,
}

impl Wakes {
    pub const MOST: usize = 8;

    /// Where the alarm with this id has its place.
    #[must_use]
    pub fn place(id: u32) -> usize {
        id as usize % Self::MOST
    }

    fn at(&self, i: usize) -> Option<usize> {
        (0..Self::MOST).filter(|p| self.places[*p].is_some()).nth(i)
    }

    #[must_use]
    pub fn get(&self, i: usize) -> Option<Wake> {
        self.places[self.at(i)?]
    }

    /// Stores alarm `i`, or adds one.
    pub fn set(&mut self, i: usize, w: &Wake) {
        match self.at(i).and_then(|p| self.places[p].as_mut()) {
            Some(old) => *old = Wake { id: old.id, again: None, ..*w },
            None => _ = self.add(w),
        }
    }

    /// An id for an alarm that was stored in this place: [`Wakes::add`] puts it there again. Otherwise the alarms
    /// behind a gap would move up after a restart, and one would ring twice if the power goes while they are written.
    #[must_use]
    pub fn id_for(place: usize) -> u32 {
        (Self::MOST + place) as u32
    }

    /// Adds one behind the last, or in a gap if there is no room behind it. One with an id goes to the place of that,
    /// if nobody is there.
    pub fn add(&mut self, w: &Wake) -> Option<u32> {
        let behind = self.places.iter().rposition(Option::is_some).map_or(0, |p| p + 1);
        let own = Some(Self::place(w.id)).filter(|p| w.id != 0 && self.places[*p].is_none());
        let place = match own {
            Some(p) => p,
            None if behind < Self::MOST => behind,
            None => self.places.iter().position(Option::is_none)?,
        };
        self.made += 1;
        let id = self.made * Self::MOST as u32 + place as u32;
        self.places[place] = Some(Wake { id, again: None, ..*w });
        Some(id)
    }

    pub fn trash(&mut self, i: usize) {
        if let Some(p) = self.at(i) {
            self.thrown = self.places[p].take();
        }
    }

    /// Brings back the one deleted last.
    pub fn restore(&mut self) {
        let Some(w) = self.thrown.take() else { return };
        match &mut self.places[Self::place(w.id)] {
            free @ None => *free = Some(w),
            Some(_) => _ = self.add(&w),
        }
    }
}

/// The cities of the world clock in memory, by their zones.
#[derive(Default)]
pub struct Cities {
    zones: [i32; Self::MOST],
    count: usize,
    thrown: Option<(usize, i32)>,
}

impl Cities {
    pub const MOST: usize = 8;

    /// City `i`, for somebody in the zone `here` at this time UTC.
    #[must_use]
    pub fn get(&self, i: usize, here: i32, utc: i64) -> Option<City> {
        let zone = *self.zones[..self.count].get(i)?;
        let offset = |z| zones::zone(z).rule(&ZoneRule::UTC).offset_at(utc) / 60;
        Some(City { name: zones::city(zones::zone(zone)), zone, ahead: (offset(zone) - offset(here)) as i16 })
    }

    fn insert(&mut self, i: usize, zone: i32) -> bool {
        if self.count == Self::MOST {
            return false;
        }
        self.zones[i..=self.count].rotate_right(1);
        self.zones[i] = zone;
        self.count += 1;
        true
    }

    /// False if there is no room.
    pub fn add(&mut self, zone: i32) -> bool {
        self.insert(self.count, zone)
    }

    /// Two change their places.
    pub fn swap(&mut self, a: usize, b: usize) {
        if a.max(b) < self.count {
            self.zones.swap(a, b);
        }
    }

    pub fn trash(&mut self, i: usize) {
        if i < self.count {
            self.thrown = Some((i, self.zones[i]));
            self.zones[i..self.count].rotate_left(1);
            self.count -= 1;
        }
    }

    /// Brings back the one deleted last.
    pub fn restore(&mut self) {
        if let Some((i, zone)) = self.thrown.take() {
            self.insert(i.min(self.count), zone);
        }
    }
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
    /// Adds a zone, as [`Pref::Zone`]. False if there is no room.
    fn add_city(&mut self, zone: i32) -> bool;
    fn swap_cities(&mut self, a: usize, b: usize);
    fn trash_city(&mut self, i: usize);
    /// Brings back the city deleted last.
    fn restore_city(&mut self);
    fn wake(&self, i: usize) -> Option<Wake>;
    /// Stores alarm `i`, or adds one. It keeps its id.
    fn set_wake(&mut self, i: usize, w: &Wake);
    /// The id of the new alarm; none if there is no room.
    fn add_wake(&mut self, w: &Wake) -> Option<u32>;
    fn trash_wake(&mut self, i: usize);
    /// Brings back the alarm deleted last.
    fn restore_wake(&mut self);
    /// When alarm `i` rings next. None if it is off, or nobody knows the time.
    fn rings_at(&self, i: usize) -> Option<Moment>;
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

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FolderState {
    #[default]
    Ready,
    /// Another folder is on its way; the rows are still those of the last.
    Reading,
    NoCard,
    /// The card did not answer, or is damaged.
    Failed,
}

/// What was picked up in one folder, to be put down in another.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Carried {
    pub name: Str<48>,
    /// The first one stays where it is.
    pub copy: bool,
    /// Bytes copied until now, if that is going on.
    pub done: Option<u64>,
}

/// Why a file cannot have a name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NameFault {
    /// Another file has it.
    Taken,
    /// With letters that no file name has.
    Bad,
    /// Not now.
    Busy,
}

/// One folder at a time is open.
/// What was not done on the card, if there is more to say than that.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CardFault {
    /// This was not deleted: the card is too full to keep it in the trash.
    NoTrash(Str<48>),
    /// What was to be done, with what, and why it was not.
    NotDone(Errand, Str<48>, Trouble),
}

/// An index into `Strings::errands`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Errand {
    Copy,
    Move,
    Rename,
    MakeFolder,
}

/// Why something was not done. An index into `Strings::card_troubles`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trouble {
    Full,
    /// It is not there any more.
    Gone,
    /// The path is too long, or has too many folders in it.
    TooLong,
    /// More than a file on this card can hold.
    TooLarge,
    /// The name is in use.
    Taken,
    /// The card or the file is protected.
    Protected,
    Damaged,
    /// The card did not answer as it should.
    Broken,
}

pub trait Files {
    /// Somebody looks at it: it may have changed.
    fn look_in_folder(&mut self);
    fn folder_state(&self) -> FolderState;
    /// Another number for each folder that was opened, and the row to begin
    /// at: the folder that one comes from, or the top.
    fn folder_opened(&self) -> (u32, usize);
    /// There are more files in it than [`Files::files`] has room for.
    fn more_files(&self) -> bool;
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
    /// A file, or a folder with all that is in it. The id by which it comes
    /// back; `None` if that is not possible now.
    fn trash_file(&mut self, i: usize) -> Option<u32>;
    /// Out of the trash, also a picture or a recording. False if that is not
    /// possible now.
    fn restore_file(&mut self, id: u32) -> bool;
    /// Once after something was not done.
    fn card_fault(&mut self) -> Option<CardFault>;
    /// Something is being deleted for good, here or in the trash, and that takes a while.
    fn is_deleting(&self) -> bool {
        false
    }
    /// Deletes for good what the last [`CardFault::NoTrash`] was about. False
    /// if that is not possible now.
    fn delete_for_good(&mut self) -> bool;
    /// Remembers a file or folder, to be copied or moved. False while
    /// something is being copied.
    fn pick_up(&mut self, i: usize, copy: bool) -> bool;
    fn carried(&self) -> Option<Carried>;
    /// Not a folder into itself, nor anything into the store inside.
    fn fits_here(&self) -> bool;
    /// Puts it into this folder; with a number if the name is taken.
    fn put_down(&mut self) -> bool;
    /// Forgets it, and stops a copy.
    fn let_go(&mut self);
    fn rename_file(&mut self, i: usize, name: &str) -> Result<(), NameFault>;
    fn make_folder(&mut self, name: &str) -> Result<(), NameFault>;
}

/// What a thing on a host is.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FarKind {
    #[default]
    File,
    Folder,
    /// It leads to a file or a folder; the host knows to which.
    Link,
    /// A device or a pipe: nothing to copy.
    Other,
}

/// A file on a host.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FarRow {
    /// As long as a list has room for.
    pub name: Str<64>,
    pub kind: FarKind,
    pub bytes: u64,
    /// Good until the folder is read again; what is asked for with an old one
    /// is not done.
    pub id: u32,
}

/// A file on its way between the card and a host.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Ferry {
    pub name: Str<48>,
    /// To the host.
    pub up: bool,
    pub done: u64,
    /// 0 if nobody knows.
    pub all: u64,
}

/// What became of something that was asked of a host.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FarNews {
    /// To be said as it is.
    Said(Str<96>),
    /// The host has a file of that name already:
    /// [`FarFiles::send_to_host`] with `replace`, after a question.
    Exists(Str<48>),
}

/// The files of a host, by SFTP over SSH. One folder at a time is open. How
/// the connection goes is in [`Console::link`](super::Console::link), as for a
/// shell.
pub trait FarFiles {
    /// The same as [`Console::connect`](super::Console::connect), but for the
    /// files of host `i` and not for a shell. False also if those of another
    /// one are open: only one session can be for files.
    fn open_host_files(&mut self, i: usize) -> bool;
    /// Whether the session in use is for files.
    fn is_for_files(&self) -> bool;
    /// The folder's path as the host calls it; empty until one is open.
    fn host_folder(&self) -> Str<96>;
    /// Another number for each time that it was read, and the row to begin at.
    fn host_folder_opened(&self) -> (u32, usize);
    /// Something else is on its way; the rows are still those of before.
    fn host_is_busy(&self) -> bool;
    fn host_files(&self) -> usize;
    /// There are more of them than there is room for.
    fn more_host_files(&self) -> bool;
    fn host_file(&self, i: usize) -> Option<FarRow>;
    /// Opens a folder; copies a file to the card, into [`DOWNLOADS`]. False if
    /// that is not possible now.
    fn open_host_file(&mut self, id: u32) -> bool;
    /// False at the root, or if it is busy.
    fn leave_host_folder(&mut self) -> bool;
    fn make_host_folder(&mut self, name: &str) -> Result<(), NameFault>;
    fn rename_host_file(&mut self, id: u32, name: &str) -> Result<(), NameFault>;
    /// For good: no host has a trash. A folder only if it is empty. False if it
    /// is not possible now.
    fn delete_host_file(&mut self, id: u32) -> bool;
    /// Copies what was picked up in [`Files`] into the open folder. False if
    /// that is not possible now.
    fn send_to_host(&mut self, replace: bool) -> bool;
    fn ferry(&self) -> Option<Ferry>;
    /// What is there of it stays, hidden: the same again goes on from there.
    fn stop_ferry(&mut self);
    /// Once after something was done, or was not.
    fn host_news(&mut self) -> Option<FarNews>;
}

/// Where files of a host go to on the card.
pub const DOWNLOADS: &str = "/Downloads";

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
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CalcState {
    pub memory: f64,
    pub radians: bool,
    /// An index into `Strings::places`.
    pub places: u8,
    /// An index into `Strings::calc_pages`.
    pub page: u8,
    /// The last result of the page for whole numbers.
    pub bits: u64,
    /// Indexes into `Strings::bases` and `Strings::widths`.
    pub base: u8,
    pub width: u8,
    pub signed: bool,
    /// An index into `Strings::quantities`, and one of its units.
    pub quantity: u8,
    pub unit: u8,
}

impl CalcState {
    pub const START: Self = Self {
        memory: 0.0,
        radians: false,
        places: 1,
        page: 0,
        bits: 0,
        base: 0,
        width: 2,
        signed: true,
        quantity: 0,
        unit: 0,
    };
}

pub trait Tape {
    fn calc(&self) -> CalcState;
    fn set_calc(&mut self, c: CalcState);
    /// What is typed on a page, and not calculated yet.
    fn calc_line(&self, page: u8) -> Str<64>;
    fn set_calc_line(&mut self, page: u8, line: &str);
    /// Line `back` before the last one: what was asked, and the result.
    fn tape(&self, back: usize) -> Option<(Str<64>, f64)>;
    fn add_tape(&mut self, what: &str, result: f64);
    fn clear_tape(&mut self);
    /// The lines cleared last, below those that have come since.
    fn restore_tape(&mut self);
}

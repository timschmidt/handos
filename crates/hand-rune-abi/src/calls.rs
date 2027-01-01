//! What an app can ask of HandOS, and what the owner has to allow.
//!
//! The numbers are part of the interface: new ones go to the end, and none is
//! used twice. The names, arguments and results are described in
//! `docs/rune/api`; `hand-rune` checks that both agree.

/// Something the owner allows or refuses, for each app.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Permission {
    CalendarRead,
    CalendarChange,
    ContactsRead,
    ContactsChange,
    TasksRead,
    TasksChange,
    NotesRead,
    NotesChange,
    /// Private records as well. No function asks for it: the owner switches
    /// it on in Settings.
    Private,
    Gps,
    /// For each host by itself.
    Http,
    Mic,
    Clip,
    /// Run by itself at a set time.
    Wake,
    /// Files of the card that the owner chooses, each time.
    Files,
    /// Write a message for the owner to send.
    Messages,
}

impl Permission {
    pub const ALL: [Self; 16] = {
        use Permission::*;
        [
            CalendarRead,
            CalendarChange,
            ContactsRead,
            ContactsChange,
            TasksRead,
            TasksChange,
            NotesRead,
            NotesChange,
            Private,
            Gps,
            Http,
            Mic,
            Clip,
            Wake,
            Files,
            Messages,
        ]
    };

    /// As in an app's file and in the descriptions.
    #[must_use]
    pub const fn name(self) -> &'static str {
        use Permission::*;
        match self {
            CalendarRead => "calendar-read",
            CalendarChange => "calendar-change",
            ContactsRead => "contacts-read",
            ContactsChange => "contacts-change",
            TasksRead => "tasks-read",
            TasksChange => "tasks-change",
            NotesRead => "notes-read",
            NotesChange => "notes-change",
            Private => "private",
            Gps => "gps",
            Http => "http",
            Mic => "mic",
            Clip => "clip",
            Wake => "wake",
            Files => "files",
            Messages => "messages",
        }
    }

    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == name)
    }

    #[must_use]
    pub fn from_number(n: u8) -> Option<Self> {
        Self::ALL.get(usize::from(n)).copied()
    }
}

/// A set of permissions.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Permissions(pub u32);

impl Permissions {
    #[must_use]
    pub fn has(self, p: Permission) -> bool {
        self.0 >> p as u8 & 1 != 0
    }

    pub fn set(&mut self, p: Permission, on: bool) {
        self.0 = self.0 & !(1 << p as u8) | u32::from(on) << p as u8;
    }

    #[must_use]
    pub fn with(mut self, p: Permission) -> Self {
        self.set(p, true);
        self
    }

    pub fn iter(self) -> impl Iterator<Item = Permission> {
        Permission::ALL.into_iter().filter(move |p| self.has(*p))
    }

    #[must_use]
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

macro_rules! calls {
    ($($number:literal $name:ident $(asks $ask:ident)? $(waits $w:literal)?;)*) => {
        /// A function that HandOS performs for an app.
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        #[repr(u16)]
        pub enum Call {
            $($name = $number,)*
        }

        impl Call {
            pub const ALL: &'static [Self] = &[$(Self::$name,)*];

            #[must_use]
            pub fn from_number(n: u16) -> Option<Self> {
                match n {
                    $($number => Some(Self::$name),)*
                    _ => None,
                }
            }

            /// What the owner has to allow first.
            #[must_use]
            pub fn asks(self) -> Option<Permission> {
                match self {
                    $($(Self::$name => Some(Permission::$ask),)?)*
                    _ => None,
                }
            }

            /// It changes nothing outside, and shows nothing: allowed in
            /// [`Purpose::Line`](crate::msg::Purpose::Line).
            #[must_use]
            pub fn only_reads(self) -> bool {
                use Call::*;
                matches!(
                    self,
                    CalendarAll | CalendarFind | CalendarGet | CalendarDay | ContactsAll | ContactsFind | ContactsGet
                        | TasksAll | TasksFind | TasksGet | NotesAll | NotesFind | NotesGet
                        | StoreGet | StoreNames | StoreRead | ClockDate | GpsHere | GpsLast
                        | MotionNow | MotionSteps | DeviceBattery | DeviceHas | ClipGet | HttpGet | Permit
                )
            }

            /// Its answer may take long; the app goes on meanwhile.
            #[must_use]
            pub fn waits(self) -> bool {
                match self {
                    $($(Self::$name => $w,)?)*
                    _ => false,
                }
            }
        }
    };
}

calls! {
    // Organiser. All records of a kind, those with a text, one by its id.
    1 CalendarAll asks CalendarRead;
    2 CalendarFind asks CalendarRead;
    3 CalendarGet asks CalendarRead;
    4 CalendarDay asks CalendarRead;
    5 CalendarAdd asks CalendarChange;
    6 CalendarChange asks CalendarChange;
    7 CalendarRemove asks CalendarChange;
    8 ContactsAll asks ContactsRead;
    9 ContactsFind asks ContactsRead;
    10 ContactsGet asks ContactsRead;
    11 ContactsAdd asks ContactsChange;
    12 ContactsChange asks ContactsChange;
    13 ContactsRemove asks ContactsChange;
    14 TasksAll asks TasksRead;
    15 TasksFind asks TasksRead;
    16 TasksGet asks TasksRead;
    17 TasksAdd asks TasksChange;
    18 TasksChange asks TasksChange;
    19 TasksRemove asks TasksChange;
    20 NotesAll asks NotesRead;
    21 NotesFind asks NotesRead;
    22 NotesGet asks NotesRead;
    23 NotesAdd asks NotesChange;
    24 NotesChange asks NotesChange;
    25 NotesRemove asks NotesChange;

    // The app's own folder.
    30 StoreGet;
    31 StoreSet;
    32 StoreRemove;
    33 StoreNames;
    34 StoreRead;
    35 StoreWrite;

    // The owner chooses, on a sheet of HandOS's own.
    40 FilesOpen asks Files waits true;
    41 FilesSave asks Files waits true;
    42 FilesFolder asks Files waits true;
    // From the folder that was chosen last.
    43 FilesRead asks Files waits true;

    50 ClockDate;
    51 ClockAlarm;
    52 ClockCancel;
    53 ClockWake asks Wake;

    60 GpsHere asks Gps waits true;
    61 GpsLast asks Gps;
    62 MapShow;
    63 MotionNow;
    64 MotionSteps;
    65 DeviceBattery;
    66 DeviceHas;
    67 BuzzPlay;
    68 SoundBeep;
    69 SoundPlay;
    70 MicRecord asks Mic waits true;
    71 ClipGet asks Clip;
    72 ClipSet;

    80 HttpGet asks Http waits true;
    81 HttpPost asks Http waits true;

    90 MessagesWrite asks Messages waits true;

    100 UiAsk waits true;
    101 UiInput waits true;
    102 UiToast;
    103 UiBanner;
    104 UiBadge;
    105 NavApp;

    // Before a function that asks: the permission's number, and a text that
    // says for what, such as a host. The answer is true or false.
    120 Permit waits true;
}

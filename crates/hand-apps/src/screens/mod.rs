//! The screens. Only the top one and at most one sheet are alive, so the
//! largest variant of [`AppScreen`] is what they cost in memory.

mod alarm;
mod books;
mod boot;
mod calculator;
mod calendar;
mod clock;
mod contacts;
mod files;
mod find;
pub(crate) mod launcher;
mod lock;
mod maps;
mod mesh;
mod messages;
mod music;
mod notes;
mod parts;
mod phone;
mod pick;
mod pictures;
mod pin;
mod power;
mod quick;
mod radios;
mod recorder;
mod sensors;
mod settings;
mod system;
mod tasks;
mod terminal;
mod usb;
mod vault;

use crate::screen::Screen;

macro_rules! screens {
    ($($(#[$doc:meta])* $name:ident: $ty:ty,)*) => {
        /// Names every screen.
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum Id { $($(#[$doc])* $name,)* }

        impl Id {
            pub const ALL: &[Self] = &[$(Self::$name,)*];
        }

        pub(crate) enum AppScreen { $($name($ty),)* }

        impl AppScreen {
            pub fn create(id: Id) -> Self {
                match id { $(Id::$name => Self::$name(<$ty>::default()),)* }
            }

            pub fn get(&self) -> &dyn Screen {
                match self { $(Self::$name(s) => s,)* }
            }

            pub fn get_mut(&mut self) -> &mut dyn Screen {
                match self { $(Self::$name(s) => s,)* }
            }
        }
    };
}

screens! {
    Boot: boot::Boot,
    /// Home.
    Launcher: launcher::Launcher,
    Lock: lock::Lock,
    /// Argument: 0 opens the device, 1 the vault, 2 private notes, 4 the
    /// security page.
    Pin: pin::Pin,
    /// A new PIN or passphrase, or none.
    LockSetup: pin::LockSetup,
    /// Shows a new recovery code. Argument: 1 makes one first.
    Recovery: pin::Recovery,
    /// The PIN is forgotten. Argument: as for the PIN.
    Recover: pin::Recover,
    /// The first start. Argument: the step, from 0.
    Setup: system::Setup,
    Crash: system::Crash,
    /// Sheet: the last six apps.
    Switcher: system::Switcher,
    /// Sheet: sleep, restart, off.
    PowerMenu: system::PowerMenu,
    /// Sheet: radios, light, volume.
    QuickPanel: quick::QuickPanel,
    Find: find::Find,
    Settings: settings::Settings,
    /// Argument: the page, as its place in `Strings::pages`.
    SettingsPage: settings::SettingsPage,
    Radios: radios::Radios,
    Wifi: radios::Wifi,
    /// Sheet: the password. Argument: the network's index.
    WifiJoin: radios::WifiJoin,
    Power: power::Power,
    /// Sheet: what the USB port does.
    Usb: usb::Usb,
    Alarm: alarm::Alarm,
    Notes: notes::Notes,
    /// Argument: the note's id.
    NoteEdit: notes::NoteEdit,
    Calendar: calendar::Calendar,
    /// Argument: an event's id.
    EventEdit: calendar::EventEdit,
    /// Sheets that answer with [`Message::Reply`](crate::Message::Reply).
    PickDay: pick::PickDay,
    PickTime: pick::PickTime,
    Contacts: contacts::Contacts,
    /// Argument: the contact's id, also for its editor.
    ContactCard: contacts::ContactCard,
    ContactEdit: contacts::ContactEdit,
    Tasks: tasks::Tasks,
    TaskEdit: tasks::TaskEdit,
    Messages: messages::Messages,
    /// Argument: the conversation.
    Conversation: messages::Conversation,
    /// Argument: the tab.
    Nodes: mesh::Nodes,
    /// Argument: the channel's id.
    Channel: mesh::Channel,
    Phone: phone::Phone,
    InCall: phone::InCall,
    Files: files::Files,
    Calculator: calculator::Calculator,
    /// Argument: the tab, as for the two below.
    Clock: clock::Clock,
    Vault: vault::Vault,
    /// Argument: the entry's id.
    Secret: vault::Secret,
    SecretEdit: vault::SecretEdit,
    /// Sheet: makes a password.
    Generate: vault::Generate,
    Sensors: sensors::Sensors,
    Music: music::Music,
    Library: music::Library,
    Queue: music::Queue,
    Recorder: recorder::Recorder,
    Books: books::Books,
    /// The reader. Argument: the book's place in the list.
    Page: books::Page,
    /// Its chapters, or with argument 1 its bookmarks.
    Contents: books::Contents,
    Pictures: pictures::Pictures,
    /// Argument: its place in the list.
    Picture: pictures::Picture,
    /// Argument: 0, or one more than the id of a place that was found.
    Maps: maps::Maps,
    MapSave: maps::MapSave,
    MapAreas: maps::MapAreas,
    Track: maps::Track,
    Gps: maps::Gps,
    Terminal: terminal::Terminal,
    Hosts: terminal::Hosts,
    /// Argument: 0 for a new host, else one more than its place.
    HostEdit: terminal::HostEdit,
    /// Sheet: what the host asks before it lets one in.
    HostAsks: terminal::HostAsks,
}

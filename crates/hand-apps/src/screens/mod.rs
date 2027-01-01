//! The screens. Only the top one and at most one sheet are alive, so the
//! largest variant of [`AppScreen`] is what they cost in memory.

mod about;
mod alarm;
mod app_asks;
mod backup;
pub(crate) mod bench;
mod books;
pub(crate) mod boot;
mod calc_pages;
mod calculator;
mod calendar;
pub(crate) mod card_reader;
mod categories;
mod clock;
mod code;
pub(crate) mod computers;
mod contacts;
mod exchange;
mod files;
mod find;
mod games;
mod host_files;
mod keyboards;
pub(crate) mod launcher;
mod lock;
mod maps;
mod mesh;
mod mesh_send;
mod messages;
mod music;
mod notes;
mod parts;
pub(crate) mod phone;
mod pick;
mod pictures;
pub(crate) mod pin;
mod post;
mod power;
mod private;
mod quick;
mod radios;
mod recorder;
mod reference;
mod rename;
mod repeat;
mod rune;
mod rune_app;
mod sensors;
pub(crate) mod settings;
pub(crate) use settings::TIME as TIME_PAGE;
mod snippets;
mod system;
mod tasks;
mod terminal;
mod trash;
mod update;
pub(crate) mod usb;
mod vault;
mod vpn;
mod walks;
pub(crate) mod zone;

pub use maps::ForRune as MapForRune;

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
    /// What the firmware is made of.
    Licences: about::Licences,
    /// Argument: the part's place in `hand_about::PARTS`.
    Licence: about::Licence,
    /// What was found about each part.
    HardwareTest: bench::HardwareTest,
    /// Argument: the part's place in `Test::ALL`.
    HardwareStep: bench::HardwareStep,
    /// Those on the card.
    Backup: backup::Backup,
    /// Argument: its place in the list.
    BackupOpened: backup::BackupOpened,
    /// Argument: 1 if it asks by itself.
    Zone: zone::Zone,
    /// Those that may sync.
    Computers: computers::Computers,
    Pair: computers::Pair,
    /// Sheet: what a computer wants. Only the shell opens it.
    ComputerAsks: computers::ComputerAsks,
    Radios: radios::Radios,
    /// The region, the network and the name of the LoRa radio.
    MeshRadio: mesh_send::MeshRadio,
    Wifi: radios::Wifi,
    /// Sheet: the password. Argument: the network's index.
    WifiJoin: radios::WifiJoin,
    Vpn: vpn::Vpn,
    VpnEdit: vpn::VpnEdit,
    /// The files on the card that may be one.
    VpnFiles: vpn::VpnFiles,
    /// A file of the card that the owner has opened. Argument: 1 if from that list.
    VpnOpened: vpn::VpnOpened,
    Bluetooth: keyboards::Bluetooth,
    /// Sheet: how far pairing is.
    KeyboardPair: keyboards::KeyboardPair,
    Power: power::Power,
    PowerUse: power::PowerUse,
    /// What is on, and who needs it.
    PowerLoads: power::PowerLoads,
    /// The battery's last week, and what was on.
    PowerPast: power::PowerPast,
    /// Sheet: what the USB port does.
    Usb: usb::Usb,
    /// The card as a drive of a computer.
    CardReader: card_reader::CardReader,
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
    /// Argument: the kind of record and the base of the answer.
    Categories: categories::Categories,
    /// Sheet: a name for something.
    Rename: rename::Rename,
    Contacts: contacts::Contacts,
    /// Argument: the contact's id, also for its editor.
    ContactCard: contacts::ContactCard,
    ContactEdit: contacts::ContactEdit,
    /// A QR code of a contact. Argument: its id.
    ContactShare: contacts::ContactShare,
    Tasks: tasks::Tasks,
    TaskEdit: tasks::TaskEdit,
    /// The rule by which an event comes back. Argument: its id.
    EventRepeat: repeat::EventRepeat,
    /// The same for a task.
    TaskRepeat: repeat::TaskRepeat,
    Messages: messages::Messages,
    /// Argument: the conversation.
    Conversation: messages::Conversation,
    /// Argument: the number of a long message.
    Letter: messages::Letter,
    /// The picture of a message. Argument: the message's number.
    LetterPicture: messages::LetterPicture,
    /// Argument: the picture's place in the list, and how often it is turned: see [`pictures::to_send`].
    SendPicture: pictures::SendPicture,
    /// Argument: the tab.
    Nodes: mesh::Nodes,
    /// Argument: the channel's id.
    Channel: mesh::Channel,
    /// Argument: 1 to join one, 0 for a new one.
    ChannelAdd: mesh_send::ChannelAdd,
    /// A link as a code. Argument: the channel's id, or `u32::MAX` for our own.
    MeshLink: mesh_send::MeshLink,
    /// Argument: the node's id.
    MeshNode: mesh_send::MeshNode,
    /// Who we are on the Reticulum network, and its server.
    Post: post::Post,
    WriteTo: post::WriteTo,
    Phone: phone::Phone,
    /// The call that rings or runs. A locked device shows it too, and nothing else with it.
    InCall: phone::InCall,
    /// Sheet: the PIN of the SIM card, or its PUK.
    SimPin: phone::SimPin,
    Files: files::Files,
    /// What a file of the card would bring.
    TakeIn: exchange::TakeIn,
    /// Argument: the kind of record.
    HandOut: exchange::HandOut,
    /// The whole vault, into one sealed file.
    VaultOut: exchange::VaultOut,
    Calculator: calculator::Calculator,
    Games: games::Games,
    /// Argument of these: the game, as its place in `Strings::games`.
    Game: games::Play,
    GameRules: games::GameRules,
    GameScores: games::GameScores,
    GameHelp: games::GameHelp,
    /// Argument: the tab, as for the two below.
    Clock: clock::Clock,
    /// Argument: the id of an alarm of the clock.
    WakeEdit: clock::WakeEdit,
    Vault: vault::Vault,
    /// Argument: the entry's id.
    Secret: vault::Secret,
    SecretEdit: vault::SecretEdit,
    /// Sheet: makes a password.
    Generate: vault::Generate,
    Sensors: sensors::Sensors,
    Music: music::Music,
    Library: music::Library,
    /// Argument: an artist or an album, see there.
    Shelf: music::Shelves,
    Queue: music::Queue,
    ToPlaylist: music::ToPlaylist,
    Lyrics: music::Words,
    Trash: trash::Trash,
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
    MapServer: maps::MapServer,
    MapAreas: maps::MapAreas,
    /// Argument: 0 for the owner's places, 1 for the tracks.
    MapPlaces: walks::MapPlaces,
    /// Argument: its place in the list.
    TrackShow: walks::TrackShow,
    Track: maps::Track,
    Gps: maps::Gps,
    Terminal: terminal::Terminal,
    Hosts: terminal::Hosts,
    /// Argument: 0 for a new host, else one more than its place.
    HostEdit: terminal::HostEdit,
    HostFiles: host_files::HostFiles,
    Snippets: snippets::Snippets,
    /// Sheet. Argument: 0 for a new one, else one more than its place.
    SnippetEdit: snippets::SnippetEdit,
    /// Sheet: what the host asks before it lets one in.
    HostAsks: terminal::HostAsks,
    /// The programs in Rune.
    Projects: rune::Projects,
    NewProject: rune::NewProject,
    /// Apps that come with HandOS.
    Samples: rune::Samples,
    /// Argument: the program's id, as for all below but the reference.
    RenameProject: rune::RenameProject,
    Versions: rune::Versions,
    /// The editor.
    Code: code::Code,
    GoTo: code::GoTo,
    /// What a program printed, and the errors.
    Output: code::Output,
    Console: code::Console,
    Reference: reference::Reference,
    /// The functions of a module. Argument: the page, as below.
    RefModule: reference::RefModule,
    RefPage: reference::RefPage,
    AddApp: rune_app::AddApp,
    PickIcon: rune_app::PickIcon,
    IconEdit: rune_app::IconEdit,
    AppPage: rune_app::AppPage,
    AppAccess: rune_app::AppAccess,
    /// An app from someone else.
    Received: rune_app::Received,
    /// The program that runs.
    RuneApp: rune_app::RuneApp,
    /// Sheet: what it wants of the owner. Only the program opens it.
    AppAsks: app_asks::AppAsks,
    /// Sheet: it does not answer.
    Busy: rune_app::Busy,
    Stopped: rune_app::Stopped,
}

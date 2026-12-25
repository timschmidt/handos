//! The screens. Only the top one and at most one sheet are alive, so the
//! largest variant of [`AppScreen`] is what they cost in memory.

mod alarm;
mod boot;
mod calendar;
mod find;
mod launcher;
mod lock;
mod maps;
mod notes;
mod power;
mod quick;
mod radios;
mod settings;
mod terminal;
mod usb;

use crate::screen::Screen;

macro_rules! screens {
    ($($(#[$doc:meta])* $name:ident: $ty:ty,)*) => {
        /// Names every screen.
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum Id { $($(#[$doc])* $name,)* }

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
    /// Sheet: radios, light, volume.
    QuickPanel: quick::QuickPanel,
    Find: find::Find,
    Settings: settings::Settings,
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
    /// Argument: the conversation. Not built yet.
    Messages: launcher::NotBuilt,
    Maps: maps::Maps,
    Terminal: terminal::Terminal,
}

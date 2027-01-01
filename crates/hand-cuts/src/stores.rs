//! One file for each store. The names are those that the count prints.
use crate::{Count, cut};

mod device;
mod games;
mod lock;
mod messages;
mod programs;
mod records;
mod settings;

pub type Run = fn(&str, u64, u64) -> Count;

/// A store that can be cut.
pub struct Entry {
    pub name: &'static str,
    pub run: Run,
}

/// All of them.
pub const ALL: &[Entry] = &[
    Entry { name: "records", run: cut::<records::Records> },
    Entry { name: "messages", run: cut::<messages::Chats> },
    Entry { name: "settings", run: cut::<settings::Values<3, 96, 24>> },
    Entry { name: "settings of games", run: cut::<settings::Values<6, 8, 8>> },
    Entry { name: "settings of the device", run: cut::<device::On<device::Choices>> },
    Entry { name: "hosts", run: cut::<device::On<device::Hosts>> },
    Entry { name: "networks", run: cut::<device::On<device::Nets>> },
    Entry { name: "tunnel", run: cut::<device::On<device::Tunnel>> },
    Entry { name: "keyboards", run: cut::<device::On<device::Keyboards>> },
    Entry { name: "apps in Rune", run: cut::<device::On<programs::Programs>> },
    Entry { name: "lock", run: cut::<lock::Codes> },
    Entry { name: "games", run: cut::<games::Games> },
];

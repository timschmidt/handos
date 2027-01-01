//! One file for each store. The names are those that the count prints.
use crate::{Count, cut};

mod games;
mod lock;
mod messages;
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
    Entry { name: "lock", run: cut::<lock::Codes> },
    Entry { name: "games", run: cut::<games::Games> },
];

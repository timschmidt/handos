//! The names of the small icons, for rows and drawings. New ones go to the
//! end: their numbers are part of the interface.

/// In the order of their numbers.
pub const NAMES: [&str; 35] = [
    "back", "forward", "up", "down", "menu", "more", "add", "remove", "close", "check", "find", "send", "trash",
    "edit", "share", "locate", "layers", "download", "play", "pause", "prev", "next", "record", "stop", "call",
    "keyboard", "lock", "star", "folder", "file", "person", "place", "alert", "erase", "repeat",
];

/// The number of an icon.
#[must_use]
pub fn number(name: &str) -> Option<u8> {
    NAMES.iter().position(|n| *n == name).map(|i| i as u8)
}

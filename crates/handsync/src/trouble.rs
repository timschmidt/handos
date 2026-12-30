//! Why something was not done, in words for the owner.

use hand_sync::{Error, Reason};
use std::path::Path;
use std::{fmt, io};

#[derive(Debug)]
pub enum Trouble {
    Device(Error),
    /// A file, and what is wrong with it.
    File(String, String),
    /// So many of so many would be deleted.
    TooMany {
        deleted: usize,
        of: usize,
        on_device: bool,
    },
    /// A file is gone that had entries.
    Missing(String),
    Other(String),
}

impl Trouble {
    pub fn file(path: &Path, e: &io::Error) -> Self {
        Trouble::File(path.display().to_string(), e.to_string())
    }
}

impl From<Error> for Trouble {
    fn from(e: Error) -> Self {
        Trouble::Device(e)
    }
}

impl std::error::Error for Trouble {}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Trouble::Device(Error::Full { missing, trash }) => {
                let mut what = Vec::new();
                if missing.bytes > 0 {
                    what.push(format!("{} KB", missing.bytes / 1024 + 1));
                }
                if missing.records > 0 {
                    // A long one takes several.
                    what.push(format!("places for {} records", missing.records));
                }
                if missing.names > 0 {
                    what.push("memory for the names of contacts".into());
                }
                let what = what.join(" and ");
                write!(f, "The device has not enough room. Missing: {what}. Nothing was changed.")?;
                if *trash > 0 {
                    // Each sync puts something there: old versions, and what was deleted.
                    write!(f, " Its trash holds {} KB: empty the trash on the device.", trash / 1024 + 1)?;
                }
                Ok(())
            }
            Trouble::Device(e) => f.write_str(match e {
                Error::Cut => {
                    "The connection was lost: at the cable, or because the device was locked or restarted. Nothing is \
                     lost by that. Unlock it and run handsync again."
                }
                Error::Late => {
                    "The device does not answer. Look at it: is it switched on, awake and unlocked? If its screen \
                     does not react either, restart it. Is it another port, or does another program use this one?"
                }
                Error::Ended(Reason::Locked) => "The device is locked. Unlock it and run handsync again.",
                Error::Ended(Reason::Unknown) => "The device does not know this computer. Pair them again.",
                Error::Ended(Reason::NotPairing) => {
                    "The device shows no code, or there were too many tries. Open Settings, Computers, Pair there."
                }
                // Somebody on the line between the two gets one guess for each code that is typed.
                Error::Ended(Reason::WrongCode) => {
                    "Wrong code. Close the page on the device, open it again and take the new code. If a code that you \
                     typed right is wrong again, somebody may be between the two: use a cable."
                }
                Error::Ended(Reason::Refused) => "Refused on the device. Nothing was changed.",
                Error::Ended(Reason::NoAnswer) => {
                    "Nobody has answered on the device, and after two minutes that is a No. Nothing was changed. Run \
                     handsync again and look at the screen of the device: the question comes there once it is unlocked."
                }
                Error::Ended(Reason::Busy) => "The device is busy. Try again in a moment.",
                Error::Ended(Reason::TooMany) => "The device has four computers already. Remove one there first.",
                Error::Ended(Reason::Version) => {
                    "The device and this tool are of different versions. Update the older one of them; until then \
                     nothing is changed."
                }
                Error::Ended(Reason::Store) => "The device reports an error of its memory.",
                Error::Ended(Reason::NotAllowed) => "The device refused a change that was not agreed to.",
                Error::Ended(Reason::Full) => {
                    "The device is full. What was not sent is still here. Empty the trash on the device, then run \
                     handsync again."
                }
                Error::Ended(Reason::TooLong) => "That took too long for one sync. Run handsync again to go on.",
                Error::Ended(Reason::NoCard) => "The device has no card, or it was taken out.",
                Error::Ended(Reason::Card) => "The card can only be read, or it does not work.",
                Error::Ended(Reason::CardFull) => "The card has not enough room.",
                Error::Ended(Reason::Exists) => {
                    "There is something of this name on the card already. With --replace a file there goes to the \
                     trash; folders, recordings and tracks always stay."
                }
                Error::Ended(Reason::Missing) => "There is no such file or folder on the card.",
                Error::Ended(Reason::Changed) => "It was changed or deleted on the device just now.",
                Error::Ended(Reason::Path) => "The card cannot have such a folder or name.",
                Error::Ended(Reason::Damaged) => "It did not come whole.",
                Error::Ended(Reason::Stopped) => "Stopped on the device. What had come whole stays.",
                Error::Ended(Reason::Other) => "The device has ended it for an unknown reason.",
                Error::Broken | Error::Full { .. } => "What the device sent makes no sense. Is it the right one?",
            }),
            Trouble::File(file, what) => write!(f, "{file}: {what}"),
            Trouble::TooMany { deleted, of, on_device } => {
                let place = if *on_device { "on the device" } else { "in the folder" };
                write!(
                    f,
                    "{deleted} of {of} entries would be deleted {place}. If that is right, run again with --delete. \
                     Nothing was changed."
                )
            }
            Trouble::Missing(file) => write!(
                f,
                "{file} is gone, and it had entries. Put it back, or run again with --delete to delete them on the \
                 device. Nothing was changed."
            ),
            Trouble::Other(what) => f.write_str(what),
        }
    }
}

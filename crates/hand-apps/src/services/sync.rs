//! The computers that may sync with the device. They begin; the owner allows
//! it here, each time.

use super::Moment;
use hand_ui::Str;

/// The name that a computer gave itself when it was paired.
pub type ComputerName = Str<32>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Computer {
    pub id: [u8; 16],
    pub name: ComputerName,
    /// Unknown if the device had no time then.
    pub paired: Moment,
    /// The end of the last sync; unknown if there was none.
    pub last: Moment,
}

/// What the page for pairing shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pairing {
    /// The page is not in front, or something is locked.
    #[default]
    Off,
    /// To be typed at the computer.
    Code(Str<6>),
    /// A computer is just trying it.
    Trying,
    /// Somebody has tried the code, and it was not the right one or the line
    /// was cut. Nobody can pair before the owner asks for another code.
    Used,
    /// There is a new partner, and the page may go.
    Done,
}

/// How many entries of one kind are about to change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub new: u32,
    pub changed: u32,
    pub deleted: u32,
    /// How many of the changed ones are private now and will not be any more.
    pub made_public: u32,
}

/// What a computer wants to do to the entries of the device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Events, contacts, tasks, notes, names of categories.
    pub kinds: [Change; 5],
    /// Entries that go to the computer.
    pub sent: u32,
    /// What is replaced goes to the trash. If not there is no room for that.
    pub keeps_old: bool,
}

impl Changes {
    #[must_use]
    pub fn made_public(&self) -> u32 {
        self.kinds.iter().fold(0, |n, k| n.saturating_add(k.made_public))
    }

    /// Whether the device has something else afterwards.
    #[must_use]
    pub fn any_here(&self) -> bool {
        self.kinds.iter().any(|k| k.new | k.changed | k.deleted != 0)
    }

    /// Something that is there now will not be there any more.
    #[must_use]
    pub fn loses_old(&self) -> bool {
        !self.keeps_old && self.kinds.iter().any(|k| k.changed != 0)
    }
}

/// Files that a computer wants to put onto the card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Incoming {
    pub files: u32,
    /// All together.
    pub bytes: u64,
    /// Without the slash in front; empty for the root of the card.
    pub folder: Str<48>,
    /// So many files that are there now go to the trash of the card.
    pub replaces: u32,
}

/// What the owner keeps in a folder of the card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Drawer {
    #[default]
    Other,
    Recordings,
    Tracks,
}

/// Files of one folder of the card that a computer wants to read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Outgoing {
    pub files: u32,
    pub bytes: u64,
    /// As in [`Incoming`].
    pub folder: Str<48>,
    pub drawer: Drawer,
}

/// Files on their way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Receiving {
    pub name: ComputerName,
    /// Bytes of all together.
    pub done: u64,
    pub all: u64,
    /// They go to the computer.
    pub out: bool,
}

/// What a computer asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wants {
    /// To read, for a sync or to put a backup back.
    ToSync,
    ToRestore,
    /// It has read, and this is what it is about to do.
    ToChange {
        restore: bool,
        changes: Changes,
    },
    ToSend(Incoming),
    /// To see what is in a folder of the card.
    ToList {
        folder: Str<48>,
        drawer: Drawer,
    },
    ToFetch(Outgoing),
}

/// A computer waits for the owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Asked {
    /// Another one for each question, so that no answer goes to a wrong one.
    pub number: u32,
    pub name: ComputerName,
    /// As in [`Computer`]. Shown with the name: another computer can take one
    /// that looks the same, but not the day.
    pub paired: Moment,
    pub wants: Wants,
}

/// What became of a session, for the owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncNews {
    Paired(ComputerName),
    /// The computer has given itself up.
    Unpaired(ComputerName),
    Synced {
        name: ComputerName,
        written: u32,
        deleted: u32,
    },
    /// So many of the files that the owner agreed to are on the card, or on the
    /// computer.
    Files {
        name: ComputerName,
        came: u32,
        all: u32,
        out: bool,
    },
    /// It ended in the middle, and some of the changes were made.
    BrokeOff(ComputerName),
    /// It changed an entry into which the owner was typing. The typed text
    /// stays, and the computer's version is in the trash.
    KeptBoth,
}

pub trait Computers {
    /// Whether this device can sync at all. If not, no screen speaks of it.
    fn has_sync(&self) -> bool;
    /// They can be read only while private notes are open.
    fn computer(&self, i: usize) -> Option<Computer>;
    /// Its key opens nothing from now on. False if that could not be stored.
    fn remove_computer(&mut self, id: &[u8; 16]) -> bool;
    /// The page for pairing is in front, or not any more. The shell calls
    /// this; a new code comes each time.
    fn show_pairing(&mut self, on: bool);
    fn pairing(&self) -> Pairing;
    /// Another code after one that was [used](Pairing::Used).
    fn new_code(&mut self);
    /// The computer that the owner has let in, as long as it is there.
    fn syncing(&self) -> Option<ComputerName>;
    fn asked(&self) -> Option<Asked>;
    /// `private` counts only for whether it may read.
    fn answer_computer(&mut self, number: u32, yes: bool, private: bool);
    /// Files that the owner has agreed to, until they are there.
    fn receiving(&self) -> Option<Receiving>;
    /// What has come whole stays.
    fn stop_files(&mut self);
    /// Once for each.
    fn sync_news(&mut self) -> Option<SyncNews>;
}

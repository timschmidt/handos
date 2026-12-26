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

/// A computer waits for the owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Asked {
    /// Another one for each question, so that no answer goes to a wrong one.
    pub number: u32,
    pub name: ComputerName,
    /// As in [`Computer`]. Shown with the name: another computer can take one
    /// that looks the same, but not the day.
    pub paired: Moment,
    /// It wants to put a backup back.
    pub restore: bool,
    /// What it is about to do; before it may read anything, nothing.
    pub changes: Option<Changes>,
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
    /// Once for each.
    fn sync_news(&mut self) -> Option<SyncNews>;
}

//! Appointments, contacts, tasks and notes from files of the card, and into
//! some.

use super::Record;
use hand_ui::Str;

/// Of a file that leaves the device: whoever has it can try for years.
pub const SHORTEST_PASSWORD: usize = 10;

/// What a file holds, and what becomes of it here.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Intake {
    pub name: Str<64>,
    /// Events, contacts, tasks and notes in it that can be read.
    pub counts: [u16; 4],
    /// Entries of a vault in it.
    pub sealed: u16,
    pub new: u16,
    /// Here already, and changed in the file since.
    pub newer: u16,
    /// Here already, just the same.
    pub same: u16,
    /// Here already, and changed here since. They stay as they are.
    pub kept: u16,
    /// Nobody can read them, or they are cancelled.
    pub left: u16,
    /// Private ones, while the private notes are locked. They stay out.
    pub locked: u16,
    /// Those of which a part is missing here, as it is too long or unknown.
    pub cut: u16,
}

impl Intake {
    /// There is something to take in.
    #[must_use]
    pub fn brings(&self) -> bool {
        self.new > 0 || self.newer > 0
    }
}

/// What was written.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Handed {
    /// The file, or the folder of the notes.
    pub path: Str<64>,
    pub count: u16,
    /// Nobody can read these, so they are not in it.
    pub left: u16,
}

/// What is going on. Numbers are thousandths.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ExchangeState {
    #[default]
    Rest,
    /// The file is read to its end before anybody is asked.
    Looking(u16),
    /// This file is a vault and wants its password: [`CardRecords::unseal`].
    /// True if the last one was wrong.
    Sealed(Str<64>, bool),
    /// Now the owner decides: [`CardRecords::take_in`].
    Found(Intake),
    Storing(u16),
    Stored(Intake),
    Writing(u16),
    Written(Handed),
    /// A sentence.
    Failed(&'static str),
}

pub trait CardRecords {
    fn exchange_state(&self) -> ExchangeState;
    /// Reads file `i` of the folder shown, and stores nothing. With `as_note`
    /// its text becomes a note, whatever its name is. False if it is not on the
    /// card.
    fn look_into(&mut self, i: usize, as_note: bool) -> bool;
    /// The password of the vault's file, which opens it in some seconds.
    fn unseal(&mut self, password: &str);
    /// The owner has agreed to what was found.
    fn take_in(&mut self);
    /// How many of these there are for a file, and how many private ones, which
    /// never go into one.
    fn to_hand_out(&self, what: Record) -> (u16, u16);
    /// Writes them to the card. `table`: tasks as `.csv` and not as `.ics`.
    fn hand_out(&mut self, what: Record, table: bool);
    /// Writes the whole vault to the card, sealed with this password of at least
    /// [`SHORTEST_PASSWORD`] bytes. The vault has to be open.
    fn hand_out_vault(&mut self, password: &str);
    /// The owner has seen the end, or wants none. What was stored until then
    /// stays, and half a file goes.
    fn end_exchange(&mut self);
}

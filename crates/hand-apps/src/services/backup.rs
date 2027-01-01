//! Backups on the card.

use super::Moment;
use hand_ui::Str;

/// Why there is one: the places in `Strings::backup_kinds`. The numbers are in
/// the files.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum BackupKind {
    #[default]
    Night,
    ByHand,
    /// What was there before a restore.
    Before,
}

impl BackupKind {
    pub const ALL: [Self; 3] = [Self::Night, Self::ByHand, Self::Before];
}

/// Whether this device can use one.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BackupFit {
    #[default]
    Good,
    Damaged,
    /// A later HandOS has made it.
    Newer,
}

/// A backup, as the list and its page show it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BackupRow {
    /// Not [`Moment::is_known`] if the clock was not set.
    pub at: Moment,
    pub kind: BackupKind,
    /// Made under the lock of this device: what is sealed in it opens here.
    /// `None` if nobody can say, since this device was not unlocked or its own
    /// stores are damaged.
    pub own: Option<bool>,
    /// What is sealed in it can be opened with a recovery code.
    pub by_code: bool,
    /// Events, contacts, tasks and notes, without private ones.
    pub counts: [u16; 4],
    pub version: Str<24>,
    pub fit: BackupFit,
}

impl BackupRow {
    /// Of a file that nobody can read.
    pub const UNKNOWN: Self = Self {
        at: Moment { day: 0, minute: 0 },
        kind: BackupKind::Night,
        own: None,
        by_code: false,
        counts: [0; 4],
        version: Str::new(),
        fit: BackupFit::Damaged,
    };
}

/// What is going on. Numbers are thousandths.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BackupState {
    #[default]
    Rest,
    /// The card is being looked through.
    Looking,
    Making(u16),
    /// The chosen one is read to its end before anybody is asked.
    Checking(u16),
    /// It is whole. Now the owner decides: [`Backups::restore_backup`].
    Checked,
    /// What is there now goes to the card, and the chosen one into the flash.
    Preparing(u16),
    /// The rest is done at the start. The device restarts by itself.
    Restarting,
    /// Nothing was changed. A sentence.
    Failed(&'static str),
}

pub trait Backups {
    /// This device can make some at all.
    fn has_backups(&self) -> bool;
    fn backup_state(&self) -> BackupState;
    /// Looks through the card, unless that was done.
    fn look_for_backups(&mut self);
    /// The newest first. `None` also while nobody has looked.
    fn backup(&self, i: usize) -> Option<BackupRow>;
    /// Makes one now.
    fn back_up(&mut self);
    /// Reads the chosen one to its end: [`BackupState::Checked`], or why not.
    fn check_backup(&mut self, i: usize);
    /// The owner has agreed to the one that was checked.
    fn restore_backup(&mut self);
    /// The code of this device and the recovery code of a backup that was made
    /// elsewhere, so that what is sealed in it can be opened here.
    /// [`Vault::check`](super::Vault::check) tells of it as of any code, and then
    /// it is read as by [`Backups::check_backup`].
    fn open_backup(&mut self, i: usize, code: &str, recovery: &str);
    /// The owner has read the last answer, or does not want what was checked.
    fn end_backup(&mut self);
}

//! Why something was not done, in words for whoever stands before it.

/// What the visitor has agreed to: a set of bits, as the page hands it over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Yes(pub u32);

impl Yes {
    /// Everything on the device is replaced.
    pub const REPLACE: Yes = Yes(1);
    /// The copy is saved as a file.
    pub const SAVED: Yes = Yes(2);
    /// This model was not tried.
    pub const MODEL: Yes = Yes(4);
    /// Not newer than what is there, or nobody knows.
    pub const OLDER: Yes = Yes(8);
    /// A file of one's own, signed by nobody.
    pub const OWN: Yes = Yes(16);
    /// A copy that does not say where it is from, or is from another device.
    pub const FOREIGN: Yes = Yes(32);

    #[must_use]
    pub fn has(self, what: Yes) -> bool {
        self.0 & what.0 == what.0
    }

    pub(crate) fn need(self, what: Yes, or: Stop) -> Result<(), Stop> {
        if self.has(what) { Ok(()) } else { Err(or) }
    }
}

impl std::ops::BitOr for Yes {
    type Output = Yes;
    fn bitor(self, other: Yes) -> Yes {
        Yes(self.0 | other.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    // The connection.
    Lost,
    Silent,
    Refused,
    Garbled,
    Memory,
    // The device.
    NotS3,
    Protected,
    FlashSize,
    // What is on it.
    Table,
    Unsure,
    Trial,
    OtherDevice,
    Changed,
    // The files.
    NoRelease,
    Format,
    Signature,
    Damaged,
    Board,
    TooLarge,
    NoGuard,
    NoTrial,
    ChecksOnly,
    Loader,
    Interface,
    NoSecond,
    BackupLength,
    BackupDamaged,
    BackupEmpty,
    // What needs a word.
    NoBackup,
    NotSaved,
    Replace,
    Model,
    Older,
    Own,
    Foreign,
    Unknown,
    // The page.
    Order,
}

impl Stop {
    /// Which word would let it go on, if any would.
    #[must_use]
    pub fn needs(self) -> Yes {
        match self {
            Stop::NotSaved => Yes::SAVED,
            Stop::Replace => Yes::REPLACE,
            Stop::Model => Yes::MODEL,
            Stop::Older => Yes::OLDER,
            Stop::Own => Yes::OWN,
            Stop::Foreign | Stop::Unknown => Yes::FOREIGN,
            _ => Yes(0),
        }
    }

    /// A short name for the page and for tests.
    #[must_use]
    pub fn name(self) -> String {
        format!("{self:?}")
    }

    #[must_use]
    pub fn text(self) -> &'static str {
        match self {
            Stop::Lost => {
                "The connection broke. Nothing is lost for good: put the cable in again and connect once more. What was \
                 written already is found and not written twice."
            }
            Stop::Silent => {
                "The device does not answer. Bring it into its loader by hand, as described below, and connect again."
            }
            Stop::Refused => "The chip's loader refused a command. Bring it into its loader by hand and try once more.",
            Stop::Garbled => {
                "What arrives differs from what the chip says it holds, three times in a row. The cable, a hub or the \
                 port loses data. Take another cable, without a hub, and connect again."
            }
            Stop::Memory => {
                "The device does not keep what is written to it, three times in a row at the same place. Take another \
                 cable and try once more. If it stops there again, the memory may be worn."
            }
            Stop::NotS3 => "This is not an ESP32-S3, so it is not a T-Deck Pro. Nothing was written.",
            Stop::Protected => {
                "This chip is locked: secure boot, flash encryption or the secure download mode is switched on. HandOS \
                 would not start on it, and a copy of it could not be brought back, as each such chip has a key of its \
                 own. So this page leaves it alone. Nothing was written."
            }
            Stop::FlashSize => "The memory has not the 16 MB of a T-Deck Pro. Nothing was written.",
            Stop::Table => {
                "The memory of this device is not divided as HandOS does it, so there is nothing to update. Nothing was \
                 written. Use the first installation, which saves everything before."
            }
            Stop::Unsure => {
                "It cannot be told which firmware runs on this device, so the page does not guess which one to replace. \
                 Nothing was written. Start the device once and let it run for a minute, then connect again. If it does \
                 not start, use the first installation or bring back a copy."
            }
            Stop::Trial => {
                "The device is still trying its last update, and the version before is needed in case it fails. Nothing \
                 was written. Start the device and let it run for two minutes, then connect again."
            }
            Stop::OtherDevice => "This is another device than before. Nothing was written. Look at it again first.",
            Stop::Changed => {
                "The device holds something else now than when it was saved: it has run in between. Nothing was written. \
                 Save it again."
            }
            Stop::NoRelease => "There is no release yet.",
            Stop::Format => "This is not a firmware for this device. Nothing was written.",
            Stop::Signature => {
                "The file is not signed by the project, or it was changed. Do not use it. Nothing was written."
            }
            Stop::Damaged => "The file is damaged or not whole. Fetch it again. Nothing was written.",
            Stop::Board => "The file is for another device. Nothing was written.",
            Stop::TooLarge => "The file does not fit into its place. Nothing was written.",
            Stop::NoGuard => {
                "This firmware does not set the limits of the battery's charger, which is dangerous for the battery. It \
                 cannot be installed. Nothing was written."
            }
            Stop::NoTrial => "This firmware does not know how to go back to the one before. Nothing was written.",
            Stop::ChecksOnly => "This firmware was built for checks only and stops at its start. Nothing was written.",
            Stop::Loader => "The boot loader on this site is not the one this page knows. Nothing was written.",
            Stop::Interface => "The two parts of this file do not fit each other. Nothing was written.",
            Stop::NoSecond => {
                "There is no second part to install: it is there already, or another version runs on the device. Nothing \
                 was written."
            }
            Stop::BackupLength => "A copy has 16 MB. This file is longer or shorter. Nothing was written.",
            Stop::BackupDamaged => {
                "This copy is damaged: its contents differ from what was saved. Nothing was written."
            }
            Stop::BackupEmpty => "There is nothing in this file that a T-Deck Pro could start. Nothing was written.",
            Stop::NoBackup => "Save what is on the device first.",
            Stop::NotSaved => "Say first that the copy is saved.",
            Stop::Replace => "Everything on the device will be replaced. Say first that this is what you want.",
            Stop::Model => "Nobody in the project has tried this model. Say first that you want to go on.",
            Stop::Older => {
                "This version is not newer than the one on the device, or the device does not say which one it has. An \
                 older version may not read what a newer one has stored. Say first that you want to go on."
            }
            Stop::Own => "Nobody has checked this file. Say first that you want to use it.",
            Stop::Foreign => "This copy is from another device. Say first that you want to go on.",
            Stop::Unknown => "This copy does not say which device it is from. Say first that you want to go on.",
            Stop::Order => "Connect to the device first.",
        }
    }
}

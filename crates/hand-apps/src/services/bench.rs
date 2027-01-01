//! The hardware test: what its parts say about themselves, and what was found.

use super::Day;
use hand_ui::Str;

/// What is tested, in this order. Indexes into `Strings::tests`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Test {
    Keys,
    Touch,
    Display,
    Lights,
    Sound,
    Microphone,
    Card,
    Wifi,
    Gps,
    Mesh,
    Motion,
    Battery,
    // What was found is stored by its place: new ones come last.
    Vibration,
    Usb,
    Bluetooth,
}

impl Test {
    pub const COUNT: usize = Self::ALL.len();
    pub const ALL: [Self; 15] = [
        Self::Keys,
        Self::Touch,
        Self::Display,
        Self::Lights,
        Self::Sound,
        Self::Microphone,
        Self::Card,
        Self::Wifi,
        Self::Gps,
        Self::Mesh,
        Self::Motion,
        Self::Battery,
        Self::Vibration,
        Self::Usb,
        Self::Bluetooth,
    ];
}

/// Indexes into `Strings::verdicts`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Verdict {
    #[default]
    NotTried,
    Passed,
    Failed,
}

/// What was found, for the part's place in [`Test::ALL`]. Kept over a restart.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Tested {
    pub found: [Verdict; Test::COUNT],
    /// Of the last test, if the day was known.
    pub day: Option<Day>,
}

/// What a part says while it is tested.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Finding {
    /// `None` as long as it has proved neither, or if only the owner can tell.
    pub works: Option<bool>,
    /// What there is to see so far: "Level 43 %".
    pub seen: Str<80>,
}

pub trait Bench {
    /// Lights, microphone, card, satellite receiver, motion sensor and motor. `None`:
    /// nothing here can test it. The other tests need no more than the services
    /// that there are. Of the last three only whether they are there counts.
    fn finding(&self, t: Test) -> Option<Finding>;
    /// Begins a test anew, or ends the one that runs. While it runs: all
    /// lights are fully on; microphone, motion sensor or receiver work; the
    /// card is written; networks are looked for.
    fn run_test(&mut self, t: Option<Test>);
    fn tested(&self) -> Tested;
    fn set_tested(&mut self, t: Tested);
}

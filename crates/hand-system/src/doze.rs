//! When the processor may sleep, and until when.
//!
//! Only the decision: the firmware asks [`Rules::next`] each time it looks,
//! and puts the chip to sleep or not. Three things speak against a sleep:
//! somebody was here a moment ago, something is at work ([`Why`]), or one of
//! the tasks that must go on has stopped ([`Rounds`]). And no sleep may last
//! beyond the next thing that is planned. The scheduler of the firmware wakes
//! for its own timers too; that both have to be wrong before an alarm is slept
//! over is the reason to work it out here once more.
//!
//! All times are milliseconds of one clock that never goes back.

/// What is at work and needs the clocks, or a person who is here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Why {
    /// Asleep the chip does not answer a computer.
    Usb,
    /// The charger was not found safe lately.
    Charger,
    /// Wi-Fi or Bluetooth.
    Radio,
    Sound,
    Microphone,
    /// An update or a program is written into the flash.
    Update,
    /// The card is being formatted.
    Format,
    Game,
    /// A pulse that stands still is a light that shines with all it has.
    Light,
    /// The satellite receiver talks all the time.
    Receiver,
    /// A computer syncs.
    Sync,
    /// The panel is driven just now.
    Panel,
    /// A call, or an answer of the modem that is due. Nobody says it yet: the
    /// driver of the modem will.
    Modem,
    /// A task has stopped, see [`Rounds`].
    Stopped,
}

impl Why {
    pub const ALL: [Self; 14] = [
        Self::Usb,
        Self::Charger,
        Self::Radio,
        Self::Sound,
        Self::Microphone,
        Self::Update,
        Self::Format,
        Self::Game,
        Self::Light,
        Self::Receiver,
        Self::Sync,
        Self::Panel,
        Self::Modem,
        Self::Stopped,
    ];
}

/// Any number of reasons to stay awake.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Reasons(u32);

impl Reasons {
    pub const NONE: Self = Self(0);

    #[must_use]
    pub const fn with(self, why: Why, holds: bool) -> Self {
        Self(self.0 | (holds as u32) << why as u8)
    }

    #[must_use]
    pub const fn has(self, why: Why) -> bool {
        self.0 >> why as u8 & 1 != 0
    }

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// One bit for each, in the order of [`Why::ALL`].
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }
}

/// What to do now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Next {
    /// Stay awake, and ask again at this time or when something happens.
    Stay { until: u64 },
    /// Sleep whenever nobody has anything to do, and ask again at this time or
    /// when something happens. Nothing that is planned comes before.
    Sleep { until: u64 },
}

#[derive(Clone, Copy, Debug)]
pub struct Rules {
    /// Awake for so long after each key and finger.
    pub quiet: u64,
    /// Awake for so long after the start.
    pub young: u64,
    /// How often to look while something keeps it awake.
    pub look: u64,
    /// No longer than this without a look around.
    pub longest: u64,
    /// A sleep that would be shorter is not worth its beginning.
    pub shortest: u64,
}

impl Rules {
    /// `plans` are the times of all that has to happen by itself; one that is
    /// over is due now.
    #[must_use]
    pub fn next(&self, now: u64, input: Option<u64>, reasons: Reasons, plans: &[u64]) -> Next {
        // An input from the future is one of now.
        let awake = input.map_or(0, |t| t.min(now).saturating_add(self.quiet)).max(self.young);
        let look = now.saturating_add(self.look.max(1));
        if now < awake {
            return Next::Stay { until: awake.min(look) };
        }
        if !reasons.is_empty() {
            return Next::Stay { until: look };
        }
        let until = plans.iter().copied().fold(now.saturating_add(self.longest), u64::min);
        let soon = now.saturating_add(self.shortest.max(1));
        if until < soon {
            // Whoever planned it has to have its turn first. Awake, its own
            // timer is in time.
            return Next::Stay { until: soon };
        }
        Next::Sleep { until }
    }
}

/// Tasks that come round by themselves, asleep or not. One that has stopped
/// keeps the device awake: then the watchdog and the console can do their
/// work, and nobody sleeps on while the battery has no guard.
#[derive(Clone, Copy, Debug)]
pub struct Rounds<const N: usize> {
    /// When each came last, and how long it may stay away.
    all: [(u64, u64); N],
}

impl<const N: usize> Rounds<N> {
    #[must_use]
    pub fn new(now: u64, most: [u64; N]) -> Self {
        Self { all: most.map(|m| (now, m)) }
    }

    /// Number `i` has come round.
    pub fn came(&mut self, i: usize, now: u64) {
        if let Some((last, _)) = self.all.get_mut(i) {
            *last = now.max(*last);
        }
    }

    /// The first that is overdue.
    #[must_use]
    pub fn missing(&self, now: u64) -> Option<usize> {
        self.all.iter().position(|(last, most)| now.saturating_sub(*last) > *most)
    }

    /// When the next one would be missing: a sleep has to end by then, or
    /// nobody would notice.
    #[must_use]
    pub fn due(&self) -> u64 {
        self.all.iter().map(|(last, most)| last.saturating_add(*most).saturating_add(1)).min().unwrap_or(u64::MAX)
    }
}

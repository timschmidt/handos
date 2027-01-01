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
    /// Those of the device.
    pub const DEVICE: Self = Self {
        quiet: 3_000,
        // The trial of a new firmware ends meanwhile, and the charger has been
        // asked about USB several times.
        young: 90_000,
        look: 1_000,
        // While it sleeps, time is counted by an oscillator that changes with
        // the temperature. So often it is compared with the crystal.
        longest: 60_000,
        shortest: 20,
    };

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

/// The next time after `now` that is a multiple of `every`. Whoever looks after
/// something at such times wakes the processor together with the others.
#[must_use]
pub const fn next_round(now: u64, every: u64) -> u64 {
    let every = if every == 0 { 1 } else { every };
    (now / every + 1).saturating_mul(every)
}

/// How long until the next full minute, in microseconds, from the time since
/// 1970. Reckoned from whole seconds it would come up to one second late.
#[must_use]
pub const fn to_minute(unix_us: i64) -> u64 {
    const MINUTE: i64 = 60_000_000;
    (MINUTE - unix_us.rem_euclid(MINUTE)).unsigned_abs()
}

/// How long a tick of the slow oscillator may take, in 1/2^19 us: 204 to 68
/// kHz. It has some 136 kHz, and each chip another number.
const TICK: core::ops::RangeInclusive<u32> = 2_570_000..=7_710_000;

/// A tick, if the crystal of 40 MHz had `crystal` cycles in `ticks` of them.
#[must_use]
pub fn tick(crystal: u32, ticks: u32) -> Option<u32> {
    let t = (u64::from(crystal) << 19).checked_div(40 * u64::from(ticks))?;
    u32::try_from(t).ok().filter(|t| TICK.contains(t))
}

/// Which length of a tick counts after a comparison with the crystal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tick {
    /// This one, just measured.
    New(u32),
    /// Still the last one: the comparison failed. The device sleeps all the
    /// same, or its battery would be empty in a day, but its clock is rough.
    Old,
    /// There is none, so no sleep would end in time.
    None,
}

/// Judges what was `measured`, the last one first. What is far from the length
/// `before` counts only if two in a row say the same.
#[must_use]
pub fn judge(measured: &[Option<u32>], before: u32) -> Tick {
    let near = |a: u32, b: u32, part: u32| a.abs_diff(b) <= b / part;
    let mut good = measured.iter().flatten().copied().filter(|t| TICK.contains(t));
    match (good.next(), good.next()) {
        (Some(t), _) if near(t, before, 10) => Tick::New(t),
        (Some(t), Some(u)) if near(t, u, 100) => Tick::New(t),
        _ if TICK.contains(&before) => Tick::Old,
        _ => Tick::None,
    }
}

/// Keeps the clock right over many sleeps. The slow oscillator counts in them,
/// and it runs faster as the chip cools: on the unit by 0.6 % within a minute,
/// by half of that in the first seconds. So it is compared often at first, and
/// after each comparison the time slept since the last one is put right, as if
/// the length of a tick had changed evenly.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pace {
    /// By this tick the sleeps were counted.
    tick: Option<u32>,
    step: usize,
    due: u64,
}

impl Pace {
    /// From one comparison to the next, in milliseconds.
    const STEPS: [u64; 6] = [1_000, 2_000, 4_000, 8_000, 15_000, 30_000];

    #[must_use]
    pub const fn new() -> Self {
        Self { tick: None, step: 0, due: 0 }
    }

    /// The chip has been kept awake, so it is warm again.
    pub fn awake(&mut self) {
        (self.step, self.due) = (0, 0);
    }

    /// When to compare again.
    #[must_use]
    pub fn due(&self) -> u64 {
        self.due
    }

    /// The comparison at `now` found `tick`, or nothing. Since the last one the
    /// chip has slept for `slept_us`, by the clock. Returns by how many
    /// microseconds the clock has to go forward, or back.
    pub fn compared(&mut self, now: u64, tick: Option<u32>, slept_us: u64) -> i64 {
        self.due = now.saturating_add(Self::STEPS.get(self.step).copied().unwrap_or(Rules::DEVICE.longest));
        self.step += 1;
        let Some(new) = tick else { return 0 };
        let Some(old) = self.tick.replace(new).filter(|t| *t > 0) else { return 0 };
        let off = i128::from(slept_us) * (i128::from(new) - i128::from(old)) / (2 * i128::from(old));
        i64::try_from(off).unwrap_or(0)
    }
}

/// Tells how late a minute was shown. Other things on the page of the clock
/// change too, and say nothing about that.
#[derive(Clone, Copy, Debug, Default)]
pub struct Face(Option<(i64, i64)>);

impl Face {
    #[must_use]
    pub const fn new() -> Self {
        Self(None)
    }

    /// The interface shows this time now, of a clock that was `set` then.
    /// Returns how many microseconds ago the first minute began that it had
    /// not shown yet.
    pub fn shows(&mut self, unix_us: i64, set: i64) -> Option<u64> {
        const MINUTE: i64 = 60_000_000;
        let now = unix_us.div_euclid(MINUTE);
        let last = self.0.filter(|l| l.1 == set).map(|l| l.0);
        // Put right by some milliseconds it may be in the last minute again.
        self.0 = Some((last.map_or(now, |l| l.max(now)), set));
        last.filter(|l| now > *l).map(|l| unix_us.abs_diff((l + 1) * MINUTE))
    }
}

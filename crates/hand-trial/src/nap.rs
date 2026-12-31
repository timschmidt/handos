//! What a trial of sleeping has come to, in words that outlive a restart.
//!
//! The device cannot be asked while it sleeps, and a sleep may end in a
//! restart. So everything is written down at once in memory of the low-power
//! part, and told afterwards. A record is only ever read: nothing in it starts
//! a trial, and one that is damaged counts as none.
use core::fmt;

/// Another number for another order of the words.
const MARK: u32 = 0x6e61_7003;

/// The longest trial.
pub const MOST_SECS: u32 = 3600;

/// What the trial is about.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Kind {
    /// Sleeping, as if USB were not plugged in.
    Plain = 1,
    /// The same, with a chip that calls all the time.
    Motion,
    /// A sleep that only the watchdog can end.
    Stuck,
}

/// How far it came, or why it ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Stage {
    /// Nobody has ended it: the device restarted in the middle.
    Runs = 1,
    /// Its time was over.
    Done,
    /// The charger was not as before, or its guard had news.
    Charger,
    /// The clock of the low-power part said that it is long over.
    Overdue,
    /// The sleep that the watchdog should have ended was ended by its timer.
    NotBitten,
}

/// Each is one word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
pub enum Count {
    /// Sleeps, and attempts that ended at once.
    Sleeps = 5,
    Short,
    LongestSleepUs,
    /// From the end of a sleep to the beginning of the next.
    LongestAwakeUs,
    /// Until a task that waited for this moment had its turn.
    LongestStepUs,
    /// The panel was busy when the chip wanted to sleep. It did not.
    PanelBusy,
    /// Alarms of the trial, those that rang, and how late.
    Planned,
    Rang,
    Early,
    LatestUs,
    /// Alarms of the clock that rang in the trial.
    Clock,
    ClockLatestUs,
    /// Full minutes, and how late the interface was told.
    Minutes,
    MinuteLatestUs,
    Refreshes,
    Missed,
    PanelFaults,
    I2cFaults,
    CardFaults,
    LoraFaults,
    LoraPackets,
    /// Looks at the charger, those that failed, and those that found
    /// something else than at the beginning.
    ChargerLooks,
    ChargerSilent,
    ChargerWrong,
    /// The guard had news: limits put back, a fault, another state.
    ChargerNews,
    /// Seconds in which it would have liked to sleep, but a driver kept it.
    Held,
    /// The slow oscillator, as the time of a tick in 1/2^19 us.
    LeastPeriod,
    MostPeriod,
    /// Every reason to stay awake that came up, see `hand_system::doze`.
    Reasons,
    /// The restart because no computer came back was used up.
    Restarted,
    /// The look at the charger after the end: 1 as before, 2 different, 3 no
    /// answer.
    After,
    /// 1 from the beginning of a sleep to its end. If it is still set, whatever
    /// ended the trial ended a sleep.
    Asleep,
    /// How often the device left the bus and came back to it.
    Left,
    Back,
    /// Comparisons of the slow oscillator with the crystal. Those that the
    /// hardware gave up, those without any answer, and those that were too far
    /// from the last one, with the cycles of the crystal in the last of these.
    Compared,
    GaveUp,
    Silent,
    Odd,
    OddCrystal,
    /// How often a sleep was allowed.
    Allowed,
    /// Looks while it was allowed and none came, those that found a lock of a
    /// driver, and whose: one bit for each of [`HOLDERS`].
    Looks,
    Locked,
    Holders,
    /// By how many microseconds the clock was put right in all, as an `i32`.
    Mended,
    /// How often each of [`TURNS`] came round, from here on.
    Turns,
}

/// Who comes round by themselves while the device lies there. Each time ends a
/// sleep; the last two are the trial's own.
pub const TURNS: [&str; 10] =
    ["panel", "interface", "beat", "guard", "gauge", "motion", "music", "rules", "alarms", "looks"];

/// Who may keep the chip awake without a reason of `hand_system::doze`. The
/// last one is a driver of `esp-hal`: a transfer by I2C, for instance.
pub const HOLDERS: [&str; 5] = ["panel", "light", "spi", "gps", "other"];

/// The names of those bits, each after a space.
pub struct Names(pub u32);

impl fmt::Display for Names {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let holds = |i: &usize| self.0 >> i & 1 != 0;
        (0..HOLDERS.len()).filter(holds).try_for_each(|i| write!(f, " {}", HOLDERS[i]))
    }
}

const COUNTS: usize = 5;
/// The last of [`Count`].
const LAST: usize = Count::Turns as usize + TURNS.len() - 1;
const SLEPT: usize = LAST + 1;
const AWAKE: usize = SLEPT + 2;
/// By what the chip calls the source, 16 bits.
const SOURCES: usize = AWAKE + 2;
/// By pin, see [`PINS`].
const BY_PIN: usize = SOURCES + 16;
/// So many words a record has.
pub const WORDS: usize = BY_PIN + PINS.len() + 1;

/// The pins that may wake the device, by number and name. The line on which a
/// modem rings (pin 7 of the 4G model) belongs here once it has a driver; on
/// the audio model that pin is the bit clock of the sound.
pub const PINS: [(u8, &str); 5] = [(0, "side"), (5, "lora"), (12, "glass"), (15, "keys"), (21, "motion")];

/// The names that the manual has for what can wake the chip (Technical
/// Reference Manual 1.8, table 10.4-3).
const NAMES: [&str; 16] = [
    "ext0", "ext1", "gpio", "timer", "4", "wifi", "uart0", "uart1", "touch", "ulp", "bt", "riscv", "crystal", "trap",
    "14", "15",
];

/// The record itself: plain words, wherever they lie.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Nap(pub [u32; WORDS]);

impl Nap {
    #[must_use]
    pub fn begin(kind: Kind, secs: u32) -> Self {
        let mut w = [0; WORDS];
        w[..5].copy_from_slice(&[MARK, Stage::Runs as u32, kind as u32, secs, check(kind as u32, secs)]);
        w[Count::LeastPeriod as usize] = u32::MAX;
        Self(w)
    }

    /// `None` if there is none, or if it is damaged.
    #[must_use]
    pub fn read(words: [u32; WORDS]) -> Option<Self> {
        let n = Self(words);
        let good = words[0] == MARK
            && words[4] == check(words[2], words[3])
            && (1..=MOST_SECS).contains(&words[3])
            && n.stage().is_some()
            && n.kind().is_some();
        good.then_some(n)
    }

    #[must_use]
    pub fn stage(&self) -> Option<Stage> {
        use Stage::*;
        [Runs, Done, Charger, Overdue, NotBitten].into_iter().find(|s| *s as u32 == self.0[1])
    }

    #[must_use]
    pub fn kind(&self) -> Option<Kind> {
        [Kind::Plain, Kind::Motion, Kind::Stuck].into_iter().find(|k| *k as u32 == self.0[2])
    }

    #[must_use]
    pub fn secs(&self) -> u32 {
        self.0[3]
    }

    /// Only the first reason counts.
    pub fn end(&mut self, why: Stage) {
        if self.0[1] == Stage::Runs as u32 {
            self.0[1] = why as u32;
        }
    }

    #[must_use]
    pub fn get(&self, c: Count) -> u32 {
        self.0[c as usize]
    }

    pub fn set(&mut self, c: Count, to: u32) {
        self.0[c as usize] = to;
    }

    pub fn add(&mut self, c: Count, n: u32) {
        self.0[c as usize] = self.0[c as usize].saturating_add(n);
    }

    /// Number `who` of [`TURNS`] has come round.
    pub fn turn(&mut self, who: usize) {
        if who < TURNS.len() {
            let at = Count::Turns as usize + who;
            self.0[at] = self.0[at].saturating_add(1);
        }
    }

    pub fn most(&mut self, c: Count, n: u32) {
        self.0[c as usize] = self.0[c as usize].max(n);
    }

    fn sum(&mut self, at: usize, us: u64) {
        let all = self.long(at).saturating_add(us);
        (self.0[at], self.0[at + 1]) = (all as u32, (all >> 32) as u32);
    }

    fn long(&self, at: usize) -> u64 {
        u64::from(self.0[at + 1]) << 32 | u64::from(self.0[at])
    }

    #[must_use]
    pub fn slept_us(&self) -> u64 {
        self.long(SLEPT)
    }

    #[must_use]
    pub fn awake_us(&self) -> u64 {
        self.long(AWAKE)
    }

    /// The chip is about to sleep, after so long awake.
    pub fn sleeps(&mut self, awake_us: u64) {
        self.set(Count::Asleep, 1);
        self.sum(AWAKE, awake_us);
        self.most(Count::LongestAwakeUs, short(awake_us));
    }

    /// It has slept for so long, and `sources` and `pins` woke it: one bit for
    /// each source, and one for each pin that has called.
    pub fn wakes(&mut self, slept_us: u64, sources: u32, pins: u64) {
        /// The way into a sleep and out again takes longer than this, so
        /// there was none.
        const NONE_US: u64 = 300;
        self.set(Count::Asleep, 0);
        if slept_us < NONE_US {
            return self.add(Count::Short, 1);
        }
        self.sum(SLEPT, slept_us);
        self.add(Count::Sleeps, 1);
        self.most(Count::LongestSleepUs, short(slept_us));
        for i in (0..NAMES.len()).filter(|i| sources >> i & 1 != 0) {
            self.0[SOURCES + i] = self.0[SOURCES + i].saturating_add(1);
        }
        for (i, (pin, _)) in PINS.iter().enumerate() {
            self.0[BY_PIN + i] = self.0[BY_PIN + i].saturating_add((pins >> pin & 1) as u32);
        }
        let known = PINS.iter().fold(0, |all, (pin, _)| all | 1u64 << pin);
        self.0[BY_PIN + PINS.len()] = self.0[BY_PIN + PINS.len()].saturating_add((pins & !known).count_ones());
    }

    /// How often a pin of [`PINS`] woke it.
    #[must_use]
    pub fn by_pin(&self, pin: u8) -> u32 {
        PINS.iter().position(|p| p.0 == pin).map_or(0, |i| self.0[BY_PIN + i])
    }

    /// One alarm of the trial. `late` in microseconds, below 0: too early.
    pub fn rang(&mut self, late: i64) {
        self.add(Count::Rang, 1);
        if late < 0 {
            self.add(Count::Early, 1);
        }
        self.most(Count::LatestUs, short(late.unsigned_abs()));
    }

    /// The slow oscillator was compared with the crystal.
    pub fn compared(&mut self, period: u32) {
        self.0[Count::LeastPeriod as usize] = self.get(Count::LeastPeriod).min(period);
        self.most(Count::MostPeriod, period);
    }

    /// Whether everything was as it should be, and if not, the first thing
    /// that was not.
    ///
    /// # Errors
    /// What is wrong, in a few words.
    pub fn verdict(&self) -> Result<(), &'static str> {
        use Count::*;
        let kind = self.kind();
        if self.get(ChargerWrong) > 0 || self.get(After) == 2 {
            return Err("the charger had other limits");
        }
        if self.get(ChargerNews) > 0 {
            return Err("the guard of the charger had news");
        }
        if kind == Some(Kind::Stuck) {
            return match self.stage() {
                Some(Stage::Runs) if self.get(Asleep) == 1 => Ok(()),
                Some(Stage::Runs) => Err("it restarted, but not out of a sleep"),
                _ => Err("the watchdog did not end the sleep"),
            };
        }
        // As late as this nobody notices. The scheduler of the interface may
        // draw a page before it hears an alarm.
        const LATE_US: u32 = 100_000;
        const RING_US: u32 = 1_500_000;
        let slept = self.slept_us();
        let all = slept.saturating_add(self.awake_us());
        let failed = [GaveUp, Silent, Odd].into_iter().any(|c| self.get(c) > 0);
        let faults: [(bool, &str); 17] = [
            (self.stage() == Some(Stage::Runs), "it ended with a restart"),
            (self.stage() != Some(Stage::Done), "it was broken off"),
            (self.get(ChargerSilent) > 0 || self.get(After) == 3, "the charger did not answer"),
            (self.get(Left) != 1 || self.get(Back) != 1, "it left USB more than once"),
            (failed, "the slow oscillator could not be compared"),
            (self.get(Sleeps) == 0, "it never slept"),
            (self.get(Rang) < self.get(Planned), "an alarm of the trial was missing"),
            (self.get(Early) > 0, "an alarm of the trial came early"),
            (self.get(LatestUs) > LATE_US, "an alarm of the trial was late"),
            (self.get(ClockLatestUs) > RING_US, "an alarm of the clock was late"),
            (self.get(MinuteLatestUs) > RING_US, "a minute was late"),
            (self.get(PanelFaults) > 0, "the panel had faults"),
            (self.get(I2cFaults) > 0, "I2C had faults"),
            (self.get(CardFaults) > 0, "the card had faults"),
            (self.get(LoraFaults) > 0, "LoRa had faults"),
            (kind == Some(Kind::Motion) && self.by_pin(21) == 0, "the line of the motion sensor woke nobody"),
            (kind == Some(Kind::Plain) && slept < all / 2, "it was awake most of the time"),
        ];
        faults.iter().find(|f| f.0).map_or(Ok(()), |f| Err(f.1))
    }
}

fn short(us: u64) -> u32 {
    u32::try_from(us).unwrap_or(u32::MAX)
}

/// So that a word that has changed by itself is no trial.
const fn check(kind: u32, secs: u32) -> u32 {
    (MARK ^ kind.rotate_left(8)).wrapping_add(secs).rotate_left(13) ^ 0x5a5a_5a5a
}

/// One line about a record. It begins with `hand_doze`, and has names and
/// numbers only.
pub struct Line<'a>(&'a Nap, u8);

impl Nap {
    pub fn lines(&self) -> impl Iterator<Item = Line<'_>> {
        (0..11).map(|i| Line(self, i))
    }
}

impl fmt::Display for Line<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use Count::*;
        let Self(nap, line) = self;
        let n = |c| nap.get(c);
        write!(f, "hand_doze ")?;
        match line {
            0 => write!(f, "trial kind={:?} secs={} end={:?}", nap.kind(), nap.secs(), nap.stage()),
            1 => write!(
                f,
                "sleeps={} slept_ms={} awake_ms={} longest_sleep_ms={} longest_awake_ms={} step_us={} short={}",
                n(Sleeps),
                nap.slept_us() / 1000,
                nap.awake_us() / 1000,
                n(LongestSleepUs) / 1000,
                n(LongestAwakeUs) / 1000,
                n(LongestStepUs),
                n(Short)
            ),
            2 => {
                write!(f, "woken")?;
                for (i, name) in NAMES.iter().enumerate().filter(|(i, _)| nap.0[SOURCES + i] > 0) {
                    write!(f, " {name}={}", nap.0[SOURCES + i])?;
                }
                write!(f, " pins")?;
                for (i, (_, name)) in PINS.iter().enumerate() {
                    write!(f, " {name}={}", nap.0[BY_PIN + i])?;
                }
                write!(f, " other={}", nap.0[BY_PIN + PINS.len()])
            }
            3 => write!(
                f,
                "alarms planned={} rang={} early={} latest_us={} clock={} clock_latest_us={} minutes={} \
                 minute_latest_us={}",
                n(Planned),
                n(Rang),
                n(Early),
                n(LatestUs),
                n(Clock),
                n(ClockLatestUs),
                n(Minutes),
                n(MinuteLatestUs)
            ),
            4 => write!(
                f,
                "panel refreshes={} missed={} faults={} busy_at_sleep={}",
                n(Refreshes),
                n(Missed),
                n(PanelFaults),
                n(PanelBusy)
            ),
            5 => write!(
                f,
                "faults i2c={} card={} lora={} lora_packets={}",
                n(I2cFaults),
                n(CardFaults),
                n(LoraFaults),
                n(LoraPackets)
            ),
            6 => {
                let after = ["not_looked", "same", "different", "no_answer"];
                write!(
                    f,
                    "charger looks={} silent={} wrong={} news={} after={}",
                    n(ChargerLooks),
                    n(ChargerSilent),
                    n(ChargerWrong),
                    n(ChargerNews),
                    after.get(n(After) as usize).unwrap_or(&"damaged")
                )
            }
            7 => write!(
                f,
                "usb left={} back={} restarted={} asleep={} held_s={} reasons={:#x} period={}..{}",
                n(Left),
                n(Back),
                n(Restarted),
                n(Asleep),
                n(Held),
                n(Reasons),
                n(LeastPeriod),
                n(MostPeriod)
            ),
            8 => {
                write!(
                    f,
                    "compared={} gave_up={} silent={} odd={} odd_crystal={} allowed={} looks={} locked={} by{}",
                    n(Compared),
                    n(GaveUp),
                    n(Silent),
                    n(Odd),
                    n(OddCrystal),
                    n(Allowed),
                    n(Looks),
                    n(Locked),
                    Names(n(Holders))
                )
            }
            9 => {
                write!(f, "mended_us={} turns", n(Mended).cast_signed())?;
                (0..TURNS.len()).try_for_each(|i| write!(f, " {}={}", TURNS[i], nap.0[Turns as usize + i]))
            }
            _ => match nap.verdict() {
                Ok(()) => write!(f, "verdict=right"),
                Err(why) => write!(f, "verdict=wrong: {why}"),
            },
        }
    }
}

const _: () = assert!(Count::Sleeps as usize == COUNTS);

//! Which part of the board is on, when, and how long the battery lasts. Logic only: nothing here touches hardware.
//!
//! * [`State`] is what the device as a whole does.
//! * A **lease** says that somebody needs a part ([`Leases`]). The last one to let go switches it off.
//! * [`wanted`] makes [`Levels`] of both, and [`transition`] the [`Step`]s from one to the other, in a safe order.
//!
//! The firmware takes only [`Budget`] from here: each driver switches its own part, the page "In use" asks them, and
//! `hand_system::drain` measures how long the battery lasts.
//!
//! * [`Estimator`] says how long the battery lasts and what that is based on; [`DRAWS`] is the table behind it.
use crate::gauge;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum State {
    /// Screen and touch are live.
    #[default]
    Active,
    /// Nobody has touched anything for some seconds; "Doze" in docs/PLAN.md. The picture stays, the light is off, the
    /// processor sleeps, any key or touch wakes it.
    Dimmed,
    /// The lock screen is drawn and the glass is off. Only the side key, an alarm, or somebody's lease does anything.
    Standby,
    /// The battery is disconnected, see [`crate::charger::Charger::enter_storage`]. Only USB ends it.
    Storage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Part {
    Processor,
    Keyboard,
    Screen,
    Touch,
    Motion,
    Card,
    Lora,
    Gps,
    Audio,
    Haptics,
    KeyLight,
    ScreenLight,
    Wifi,
    Ble,
}

/// All parts, in the order in which they are switched on: those that everything needs first, the largest consumers
/// last. The touch controller comes before haptics: its loader may answer at the address of the haptic driver.
pub const PARTS: [Part; 14] = [
    Part::Processor,
    Part::Keyboard,
    Part::Screen,
    Part::Touch,
    Part::Motion,
    Part::Card,
    Part::Lora,
    Part::Gps,
    Part::Audio,
    Part::Haptics,
    Part::KeyLight,
    Part::ScreenLight,
    Part::Wifi,
    Part::Ble,
];

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub enum Level {
    /// As little as the board allows. Many parts have no switch and only sleep deeply.
    #[default]
    Off,
    /// It saves current and still notices what it must.
    Sleep,
    On,
}

/// A level for every part.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Levels([Level; PARTS.len()]);

impl Levels {
    #[must_use]
    pub fn get(&self, part: Part) -> Level {
        self.0[part as usize]
    }

    pub fn set(&mut self, part: Part, level: Level) {
        self.0[part as usize] = level;
    }
}

/// How much the battery allows. The limits are those of docs/PLAN.md.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Budget {
    #[default]
    Normal,
    /// From 15 % on: no Wi-Fi, BLE, GPS and key light, whoever holds a lease.
    Saving,
    /// From 3 % on: save everything and switch off. Only what that needs is on.
    Empty,
}

impl Budget {
    /// What the gauge says, but not more than the voltage allows: the gauge may believe in a larger cell, and an empty
    /// one goes out at once. *Guess*: a lithium cell that gives some 100 mA has 3.55 V when 15 % are left, and 3.3 V at
    /// 3 %. Between 3.55 and 3.6 V nothing changes, or a radio that goes off would bring itself back.
    #[must_use]
    pub const fn trusted(percent: u8, battery_mv: u16) -> u8 {
        let most = match battery_mv {
            0..=3300 => 3,
            3301..=3550 => 15,
            3551..=3600 => 17,
            _ => 100,
        };
        if percent < most { percent } else { most }
    }

    /// The next budget. It goes back up only 3 % higher, or it would flicker; and `Empty` ends only with USB.
    #[must_use]
    pub const fn next(self, percent: u8, usb: bool) -> Self {
        if usb {
            return Self::Normal;
        }
        match self {
            Self::Empty => Self::Empty,
            _ if percent <= 3 => Self::Empty,
            Self::Saving if percent < 18 => Self::Saving,
            _ if percent <= 15 => Self::Saving,
            _ => Self::Normal,
        }
    }
}

/// The level of a part without a lease, and with one.
const fn range(state: State, part: Part) -> (Level, Level) {
    use Level::{Off, On, Sleep};
    match (state, part) {
        (State::Storage, _) => (Off, Off),
        (State::Active, Part::Processor | Part::Keyboard | Part::Screen | Part::Touch) => (On, On),
        (State::Dimmed, Part::Processor | Part::Screen | Part::Touch) => (Sleep, On),
        (State::Dimmed, Part::Keyboard) => (On, On),
        (State::Standby, Part::Processor) => (Sleep, On),
        // It keeps its settings; nobody listens, or keys would wake the device in a pocket.
        (State::Standby, Part::Keyboard) => (Sleep, Sleep),
        // A lease of the screen draws the lock screen anew.
        (State::Standby, Part::Screen) => (Off, On),
        // Its deep sleep. Glass that sees nothing cannot be pressed in a pocket.
        (State::Standby, Part::Touch) => (Off, Off),
        // It keeps its firmware, which takes three seconds to load.
        (_, Part::Motion) => (Sleep, On),
        (State::Dimmed | State::Standby, Part::KeyLight | Part::ScreenLight) => (Off, Off),
        _ => (Off, On),
    }
}

/// What every part should do now.
#[must_use]
pub fn wanted<const N: usize>(state: State, leases: &Leases<N>, budget: Budget) -> Levels {
    let mut levels = Levels::default();
    for part in PARTS {
        let forbidden = match budget {
            Budget::Normal => false,
            Budget::Saving => matches!(part, Part::Wifi | Part::Ble | Part::Gps | Part::KeyLight),
            // The card, to finish writing, and the screen, to say so.
            Budget::Empty => !matches!(part, Part::Processor | Part::Screen | Part::Card),
        };
        let (idle, leased) = range(state, part);
        levels.set(part, if leases.held(part) && !forbidden { leased } else { idle });
    }
    // In light sleep the ESP32 loses what these send or need: samples, blocks, bytes of a UART, the radio's clock. The
    // others are chips that go on by themselves and wake it with a pin.
    let busy = [Part::Card, Part::Gps, Part::Audio, Part::Wifi, Part::Ble];
    if busy.iter().any(|part| levels.get(*part) == Level::On) {
        levels.set(Part::Processor, Level::On);
    }
    levels
}

/// Who needs a part: a name for the page that shows it, for example "player".
pub type Holder = &'static str;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lease {
    pub part: Part,
    pub holder: Holder,
    /// It ends then by itself.
    pub until_ms: Option<u64>,
}

/// No room for another lease. A holder that lets go of nothing is the likely reason.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Full;

/// Up to `N` leases.
#[derive(Clone, Copy, Debug)]
pub struct Leases<const N: usize = 32>([Option<Lease>; N]);

impl<const N: usize> Default for Leases<N> {
    fn default() -> Self {
        Self([None; N])
    }
}

impl<const N: usize> Leases<N> {
    /// Keeps `part` awake for `holder`. A second call by the same holder only changes the end.
    pub fn take(&mut self, part: Part, holder: Holder, until_ms: Option<u64>) -> Result<(), Full> {
        let same = |l: &Option<Lease>| l.is_some_and(|l| l.part == part && l.holder == holder);
        let place = self.0.iter().position(same).or_else(|| self.0.iter().position(Option::is_none));
        self.0[place.ok_or(Full)?] = Some(Lease { part, holder, until_ms });
        Ok(())
    }

    /// Lets go. Without a lease this does nothing.
    pub fn release(&mut self, part: Part, holder: Holder) {
        for lease in &mut self.0 {
            if lease.is_some_and(|l| l.part == part && l.holder == holder) {
                *lease = None;
            }
        }
    }

    /// Ends the leases whose time is over, and tells when the next one ends.
    pub fn expire(&mut self, now_ms: u64) -> Option<u64> {
        for lease in &mut self.0 {
            if lease.and_then(|l| l.until_ms).is_some_and(|until| until <= now_ms) {
                *lease = None;
            }
        }
        self.iter().filter_map(|l| l.until_ms).min()
    }

    pub fn held(&self, part: Part) -> bool {
        self.iter().any(|l| l.part == part)
    }

    pub fn iter(&self) -> impl Iterator<Item = Lease> + '_ {
        self.0.iter().filter_map(|l| *l)
    }
}

/// A supply that the ESP32 switches. There are three; the LoRa radio's belongs to its own driver in `hand-radio`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rail {
    /// [`crate::pins::GPS_POWER`].
    Gps,
    /// [`crate::pins::AUDIO_POWER`].
    Audio,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    /// The driver finishes what it does and puts its chip into its lowest state.
    Stop(Part),
    /// The driver puts its chip into the state that still notices things.
    Sleep(Part),
    /// The driver sets its chip up and starts it.
    Start(Part),
    /// Make the pins to this part inputs without pull-ups.
    ReleasePins(Part),
    /// Connect the pins to this part again.
    ConnectPins(Part),
    Switch(Rail, bool),
    WaitMs(u16),
    /// [`crate::charger::Charger::enter_storage`].
    DisconnectBattery,
}

/// Steps to be done one after the other. A step that fails does not stop the others.
#[derive(Clone, Copy, Debug)]
pub struct Steps {
    steps: [Option<Step>; Self::ROOM],
    count: usize,
}

impl Default for Steps {
    fn default() -> Self {
        Self { steps: [None; Self::ROOM], count: 0 }
    }
}

impl Steps {
    /// No part needs more than four, and there is one at the end.
    const ROOM: usize = PARTS.len() * 4 + 1;

    fn push(&mut self, step: Step) {
        if let Some(place) = self.steps.get_mut(self.count) {
            *place = Some(step);
            self.count += 1;
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = Step> + '_ {
        self.steps.iter().filter_map(|s| *s)
    }
}

/// The way from one set of levels to another. First everything that goes down, so that the peaks do not add up; then
/// what goes up, one part after the other.
///
/// * **The satellite receiver's pins must not be driven while its supply is off** (MIA DS 3.2). A UART line rests high
///   and would feed the chip through its input.
/// * Its supply gets 10 ms before anything else starts: it takes up to 100 mA at first (MIA DS 4.4).
/// * The audio converter stops as in [`crate::audio::STOP`], which includes switching its supply; here the switch comes
///   again, as the last word.
/// * The LoRa radio has no step for its supply on purpose. It shares its SPI lines with the screen and the card, so
///   without a supply it would be fed through them. Asleep, it needs less than its regulator.
#[must_use]
pub fn transition(from: &Levels, to: &Levels) -> Steps {
    let mut steps = Steps::default();
    for part in PARTS.iter().rev().copied().filter(|p| to.get(*p) < from.get(*p)) {
        if to.get(part) == Level::Sleep {
            steps.push(Step::Sleep(part));
            continue;
        }
        steps.push(Step::Stop(part));
        match part {
            Part::Gps => {
                steps.push(Step::ReleasePins(part));
                steps.push(Step::Switch(Rail::Gps, false));
            }
            Part::Audio => steps.push(Step::Switch(Rail::Audio, false)),
            _ => {}
        }
    }
    for part in PARTS.iter().copied().filter(|p| to.get(*p) > from.get(*p)) {
        let rail = match part {
            Part::Gps => Some(Rail::Gps),
            Part::Audio => Some(Rail::Audio),
            _ => None,
        };
        if let Some(rail) = rail.filter(|_| from.get(part) == Level::Off) {
            steps.push(Step::Switch(rail, true));
            steps.push(Step::WaitMs(10));
            if part == Part::Gps {
                steps.push(Step::ConnectPins(part));
            }
        }
        steps.push(if to.get(part) == Level::On { Step::Start(part) } else { Step::Sleep(part) });
    }
    steps
}

/// The way into storage mode. Refused while somebody still writes to the card or calculates; names one of them.
///
/// Ask the owner first: without USB at hand the device cannot be switched on again.
pub fn into_storage<const N: usize>(from: &Levels, leases: &Leases<N>) -> Result<Steps, Holder> {
    if let Some(lease) = leases.iter().find(|l| matches!(l.part, Part::Card | Part::Processor)) {
        return Err(lease.holder);
    }
    let mut steps = transition(from, &Levels::default());
    steps.push(Step::DisconnectBattery);
    Ok(steps)
}

/// Where a figure comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    /// Typical value from the maker, at 25 °C.
    DataSheet(&'static str),
    /// Nobody has measured it, and no data sheet was at hand that says it for this board.
    Guess(&'static str),
}

/// What a part takes, in microamps.
#[derive(Clone, Copy, Debug)]
pub struct Draw {
    /// `None` for what is always there.
    pub part: Option<Part>,
    pub level: Level,
    pub microamps: u32,
    pub source: Source,
}

const fn draw(part: Part, level: Level, microamps: u32, source: Source) -> Draw {
    Draw { part: Some(part), level, microamps, source }
}
const fn always(microamps: u32, source: Source) -> Draw {
    Draw { part: None, level: Level::On, microamps, source }
}

/// The current of every part. **None of this has been measured on this board.**
///
/// The figures are at 3.3 V and are taken for the battery's current as they are: from 3.7 V, a converter with 90 %
/// efficiency happens to come out even, and the linear regulators do anyway. At very small currents the converter is
/// worse, so standby is estimated too well.
pub const DRAWS: [Draw; 33] = {
    use Level::{Off, On, Sleep};
    use Source::{DataSheet, Guess};
    [
        always(32, DataSheet("BQ25896 DS 8.5: battery connected, no USB; 60 at most")),
        always(50, DataSheet("BQ27220 DS 6.5: normal mode; 9 in its sleep mode")),
        always(500, DataSheet("PCM5102A DS 8.5: power-down of the digital half, which has no switch; 800 at most")),
        always(100, Guess("two regulators and three switched-off ones, I2C pull-ups, dividers")),
        draw(Part::Processor, Off, 8, DataSheet("ESP32-S3 DS table 5-10: deep sleep")),
        draw(Part::Processor, Sleep, 380, DataSheet("ESP32-S3 DS table 5-10: light sleep 240, 8 MB PSRAM 140")),
        draw(Part::Processor, On, 60_000, Guess("240 MHz, half idle; ESP32-S3 DS table 5-9 has 48 to 108 mA")),
        draw(Part::Keyboard, Off, 10, DataSheet("TCA8418 DS 6.5: at most, no key pressed")),
        draw(Part::Keyboard, Sleep, 10, DataSheet("TCA8418 DS 6.5: at most, no key pressed")),
        draw(Part::Keyboard, On, 20, Guess("a key now and then; TCA8418 DS has 18 with one held")),
        draw(Part::Screen, Off, 5, Guess("controller in deep sleep")),
        draw(Part::Screen, Sleep, 5, Guess("controller in deep sleep")),
        draw(Part::Screen, On, 3_000, Guess("an update now and then")),
        draw(Part::Touch, Off, 50, DataSheet("CST328 doc: sleep")),
        draw(Part::Touch, Sleep, 300, DataSheet("CST328 doc: monitor mode")),
        draw(Part::Touch, On, 2_800, DataSheet("CST328 doc: touched all the time")),
        draw(Part::Motion, Off, 8, DataSheet("BHI260AP DS table 115: all asleep, 32 KB of RAM")),
        draw(Part::Motion, Sleep, 8, DataSheet("BHI260AP DS table 115: all asleep, 32 KB of RAM")),
        draw(Part::Motion, On, 98, DataSheet("BHI260AP DS table 14: steps; 37 for tilt")),
        draw(Part::Card, Sleep, 200, Guess("differs between cards")),
        draw(Part::Card, On, 30_000, Guess("reading; writing takes more")),
        draw(Part::Lora, Off, 2, Guess("asleep, with its regulator")),
        draw(Part::Lora, On, 5_000, Guess("listening; docs/PLAN.md has it from the SX1262 data sheet")),
        draw(Part::Gps, On, 13_000, DataSheet("MIA DS table 16: tracking, VCC and V_IO; 8 with cyclic tracking")),
        draw(
            Part::Audio,
            On,
            30_000,
            DataSheet("PCM5102A DS 8.5: both halves at 48 kHz, full scale; headphones extra"),
        ),
        draw(Part::Haptics, Off, 2, DataSheet("DRV2605 DS 6.5: shutdown")),
        draw(Part::Haptics, On, 80_000, Guess("a small motor")),
        draw(Part::KeyLight, On, 50_000, Guess("at full brightness, by the resistor and the limit in `light`")),
        // Some boards of V1.1 have none. It stays off there and counts for nothing.
        draw(Part::ScreenLight, On, 50_000, Guess("the same; more cannot flow")),
        draw(Part::Wifi, Sleep, 5_000, Guess("connected, asleep between beacons")),
        draw(Part::Wifi, On, 90_000, DataSheet("ESP32-S3 DS 5.6: receiving 88 to 91 mA; sending takes up to 340")),
        draw(Part::Ble, Sleep, 1_000, Guess("announcing itself once a second")),
        draw(Part::Ble, On, 30_000, Guess("connected and busy")),
    ]
};

/// What the table gives for all parts together, and how much of that is only a guess.
#[must_use]
pub fn expected_microamps(levels: &Levels) -> (u32, u32) {
    DRAWS.iter().filter(|d| d.part.is_none_or(|part| levels.get(part) == d.level)).fold((0, 0), |(sum, guessed), d| {
        let guess = if matches!(d.source, Source::Guess(_)) { d.microamps } else { 0 };
        (sum + d.microamps, guessed + guess)
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Basis {
    /// The gauge has measured the current for some time while nothing was switched.
    Measured,
    /// Added up from [`DRAWS`]: the gauge cannot measure so little, or has just begun.
    Table,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Estimate {
    /// Until 3 % are left, where the device switches itself off.
    pub minutes: u32,
    pub microamps: u32,
    pub basis: Basis,
}

/// Readings until the average counts, at one per second.
const ENOUGH: u32 = 30;

/// Tells how long the battery lasts if everything goes on as it does now.
#[derive(Clone, Copy, Debug, Default)]
pub struct Estimator {
    levels: Levels,
    readings: u32,
    average: u32,
}

impl Estimator {
    /// Takes a reading of the gauge, made while the parts were at `levels`.
    ///
    /// `None` while the battery is charged, and while the gauge still takes it for one of 3000 mAh: its figures mean
    /// nothing then.
    pub fn update(&mut self, reading: &gauge::Reading, levels: &Levels) -> Option<Estimate> {
        if *levels != self.levels {
            *self = Self { levels: *levels, ..Self::default() };
        }
        let current = u32::from(reading.current_ma.unsigned_abs()) * 1000;
        if reading.current_ma > 0 {
            self.readings = 0;
            return None;
        }
        // A zero is not "nothing": the gauge says so for everything below its threshold.
        if reading.current_ma == 0 {
            self.readings = 0;
        } else {
            self.readings = (self.readings + 1).min(4 * ENOUGH);
            // The mean of all readings at first, then one that follows slowly.
            self.average = self.average.saturating_add_signed(
                (i64::from(current) - i64::from(self.average)).div_euclid(i64::from(self.readings)) as i32,
            );
        }
        if reading.design_mah != gauge::DESIGN_MAH {
            return None;
        }
        let (microamps, basis) = if self.readings >= ENOUGH {
            (self.average.max(1), Basis::Measured)
        } else {
            (expected_microamps(levels).0, Basis::Table)
        };
        let reserve = u32::from(reading.full_mah) * 3 / 100;
        let left = u32::from(reading.remaining_mah).saturating_sub(reserve);
        let minutes = u64::from(left) * 60_000 / u64::from(microamps);
        Some(Estimate { minutes: minutes as u32, microamps, basis })
    }
}

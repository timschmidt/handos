use hand_board::gauge::Reading;
use hand_board::power::{
    Basis, Budget, DRAWS, Draw, Estimator, Full, Leases, Level, Levels, PARTS, Part, Rail, State, Step,
    expected_microamps, into_storage, transition, wanted,
};
use hand_board::{audio, power};

use crate::sim::Dice;

const STATES: [State; 4] = [State::Active, State::Dimmed, State::Standby, State::Storage];

fn leases(parts: &[Part]) -> Leases {
    let mut leases = Leases::default();
    parts.iter().for_each(|p| leases.take(*p, "test", None).unwrap());
    leases
}

/// Does the steps, and objects to every dangerous one.
#[derive(Default)]
struct Board {
    levels: Levels,
    gps_supply: bool,
    gps_pins: bool,
    audio_supply: bool,
    settling: bool,
    going_up: bool,
}

impl Board {
    fn run(&mut self, steps: impl Iterator<Item = Step>) {
        self.going_up = false;
        for step in steps {
            match step {
                Step::WaitMs(ms) => self.settling &= ms < 10,
                Step::ReleasePins(part) => {
                    assert_eq!((part, self.levels.get(part)), (Part::Gps, Level::Off));
                    self.gps_pins = false;
                }
                Step::ConnectPins(_) => {
                    assert!(self.gps_supply && !self.settling, "pins to a receiver without supply");
                    self.gps_pins = true;
                }
                Step::Switch(rail, on) => {
                    assert!(!self.settling, "two supplies at once");
                    self.settling = on;
                    match rail {
                        Rail::Gps => {
                            assert!(!self.gps_pins, "the pins are still driven");
                            self.gps_supply = on;
                        }
                        Rail::Audio => {
                            assert!(on || self.levels.get(Part::Audio) == Level::Off);
                            self.audio_supply = on;
                        }
                    }
                }
                Step::Stop(part) | Step::Sleep(part) | Step::Start(part) => {
                    assert!(!self.settling, "{part:?} before the supply has settled");
                    let level = match step {
                        Step::Stop(_) => Level::Off,
                        Step::Sleep(_) => Level::Sleep,
                        _ => Level::On,
                    };
                    assert_ne!(level, self.levels.get(part));
                    let up = level > self.levels.get(part);
                    assert!(up || !self.going_up, "{part:?} goes down after others went up");
                    self.going_up |= up;
                    match part {
                        Part::Gps if up => assert!(self.gps_supply && self.gps_pins),
                        Part::Audio if up => assert!(self.audio_supply),
                        _ => {}
                    }
                    self.levels.set(part, level);
                }
                Step::DisconnectBattery => assert_eq!(self.levels, Levels::default()),
            }
        }
        assert!(!self.settling);
        assert_eq!(self.gps_supply, self.levels.get(Part::Gps) != Level::Off);
        assert_eq!(self.audio_supply, self.levels.get(Part::Audio) != Level::Off);
        assert_eq!(self.gps_pins, self.gps_supply);
    }
}

/// From any levels to any others.
#[test]
fn every_way_is_safe() {
    let mut dice = Dice(1);
    let mut board = Board::default();
    for _ in 0..200_000 {
        let mut to = Levels::default();
        for part in PARTS {
            to.set(part, [Level::Off, Level::Sleep, Level::On][dice.below(3) as usize]);
        }
        let steps = transition(&board.levels, &to);
        board.run(steps.iter());
        assert_eq!(board.levels, to);
    }
    assert_eq!(transition(&board.levels, &board.levels).iter().count(), 0);
}

#[test]
fn what_is_on_in_which_state() {
    let level = |state, held: &[Part], part| wanted(state, &leases(held), Budget::Normal).get(part);
    use Level::{Off, On, Sleep};
    use Part::{Audio, Gps, Haptics, Keyboard, Lora, Motion, Processor, Screen, ScreenLight, Touch};
    for (state, processor, screen, touch) in
        [(State::Active, On, On, On), (State::Dimmed, Sleep, Sleep, Sleep), (State::Standby, Sleep, Off, Off)]
    {
        assert_eq!((level(state, &[], Processor), level(state, &[], Screen)), (processor, screen));
        assert_eq!(level(state, &[], Touch), touch);
        // Nothing that costs is on without a lease.
        assert!([Gps, Audio, Lora, Haptics, ScreenLight].iter().all(|p| level(state, &[], *p) == Off));
        assert!([Gps, Audio, Lora, Haptics].iter().all(|p| level(state, &[*p], *p) == On));
    }
    // Music in a pocket: the processor runs, the glass and the light stay off.
    assert_eq!(level(State::Standby, &[Audio], Processor), On);
    assert_eq!(level(State::Standby, &[Lora], Processor), Sleep);
    assert_eq!(level(State::Standby, &[Audio, Touch, ScreenLight], Touch), Off);
    assert_eq!(level(State::Standby, &[Audio, Touch, ScreenLight], ScreenLight), Off);
    assert_eq!(level(State::Standby, &[], Keyboard), Sleep);
    assert_eq!(level(State::Standby, &[Motion], Motion), On);
    assert_eq!(wanted(State::Storage, &leases(&PARTS), Budget::Normal), Levels::default());
}

#[test]
fn a_low_battery_overrules_leases() {
    let all = leases(&PARTS);
    let on = |budget, part| wanted(State::Active, &all, budget).get(part) == Level::On;
    for part in [Part::Wifi, Part::Ble, Part::Gps, Part::KeyLight] {
        assert!(on(Budget::Normal, part) && !on(Budget::Saving, part) && !on(Budget::Empty, part));
    }
    assert!(on(Budget::Saving, Part::Lora) && !on(Budget::Empty, Part::Lora));
    assert!(on(Budget::Empty, Part::Card) && on(Budget::Empty, Part::Processor));
}

#[test]
fn the_budget_does_not_flicker() {
    let mut budget = Budget::Normal;
    let mut seen = vec![];
    for percent in [16, 15, 16, 17, 18, 15, 4, 3, 4, 50] {
        budget = budget.next(percent, false);
        seen.push(budget);
    }
    use Budget::{Empty, Normal, Saving};
    assert_eq!(seen, [Normal, Saving, Saving, Saving, Normal, Saving, Saving, Empty, Empty, Empty]);
    assert_eq!(budget.next(1, true), Normal);
}

#[test]
fn leases_end() {
    let mut leases = Leases::<3>::default();
    leases.take(Part::Gps, "map", Some(100)).unwrap();
    leases.take(Part::Gps, "clock", None).unwrap();
    leases.take(Part::Audio, "player", Some(50)).unwrap();
    assert_eq!(leases.take(Part::Lora, "mesh", None), Err(Full));
    // Renewed, not taken twice.
    leases.take(Part::Gps, "map", Some(200)).unwrap();
    assert_eq!(leases.expire(50), Some(200));
    assert!(!leases.held(Part::Audio) && leases.held(Part::Gps));
    assert_eq!(leases.expire(200), None);
    assert!(leases.held(Part::Gps), "the clock still holds it");
    leases.release(Part::Gps, "map");
    leases.release(Part::Gps, "clock");
    assert_eq!(leases.iter().count(), 0);
}

#[test]
fn storage_waits_for_writers() {
    for state in STATES {
        let mut board = Board::default();
        let held = leases(&[Part::Gps, Part::Audio]);
        let levels = wanted(state, &held, Budget::Normal);
        board.run(transition(&Levels::default(), &levels).iter());
        let steps = into_storage(&levels, &held).unwrap();
        assert_eq!(steps.iter().last(), Some(Step::DisconnectBattery));
        board.run(steps.iter());
    }
    assert_eq!(into_storage(&Levels::default(), &leases(&[Part::Card])).unwrap_err(), "test");
}

/// Two lines for the same thing would count twice, a missing one not at all.
#[test]
fn the_table_of_currents_is_complete() {
    for part in PARTS {
        for level in [Level::Off, Level::Sleep, Level::On] {
            let count = DRAWS.iter().filter(|d: &&Draw| d.part == Some(part) && d.level == level).count();
            assert!(count < 2 && (level != Level::On || count == 1), "{part:?} {level:?}");
        }
    }
    let of = |state, held: &[Part]| expected_microamps(&wanted(state, &leases(held), Budget::Normal));
    let (standby, guessed) = of(State::Standby, &[]);
    assert!(standby < of(State::Dimmed, &[]).0 && of(State::Dimmed, &[]).0 < of(State::Active, &[]).0);
    assert!(guessed < standby / 5, "{guessed} of {standby}");
    // docs/PLAN.md wants 1.9 mA at most without mesh.
    assert!(standby < 1900, "{standby}");
}

fn reading(current_ma: i16) -> Reading {
    Reading {
        battery_mv: 3800,
        current_ma,
        remaining_mah: 742,
        full_mah: 1400,
        percent: 53,
        cycles: 1,
        health: 100,
        chip_celsius: 25,
        design_mah: 1400,
    }
}

#[test]
fn the_estimate_says_what_it_is_based_on() {
    let mut estimator = Estimator::default();
    let levels = wanted(State::Active, &leases(&[]), Budget::Normal);
    let first = estimator.update(&reading(-100), &levels).unwrap();
    assert_eq!((first.basis, first.microamps), (Basis::Table, expected_microamps(&levels).0));
    let last = (0..40).map(|_| estimator.update(&reading(-100), &levels).unwrap()).last().unwrap();
    // 742 mAh less 3 % of 1400 at 100 mA: 7 hours.
    assert_eq!((last.basis, last.microamps, last.minutes), (Basis::Measured, 100_000, 420));
    // It follows a change, slowly.
    let later = (0..300).map(|_| estimator.update(&reading(-200), &levels).unwrap()).last().unwrap();
    assert!((180_000..=200_000).contains(&later.microamps), "{}", later.microamps);

    // Other levels, another current: from the start.
    let standby = wanted(State::Standby, &leases(&[]), Budget::Normal);
    assert_eq!(estimator.update(&reading(-200), &standby).unwrap().basis, Basis::Table);
    // The gauge cannot see so little.
    let quiet = (0..100).map(|_| estimator.update(&reading(0), &standby).unwrap()).last().unwrap();
    assert_eq!((quiet.basis, quiet.microamps), (Basis::Table, expected_microamps(&standby).0));

    assert_eq!(estimator.update(&reading(300), &standby), None);
    assert_eq!(estimator.update(&Reading { design_mah: 3000, ..reading(-100) }, &standby), None);
    for (remaining_mah, full_mah) in [(0, 0), (0, u16::MAX), (u16::MAX, 0), (u16::MAX, u16::MAX)] {
        for current_ma in [i16::MIN, -1, 0] {
            let strange = Reading { remaining_mah, full_mah, ..reading(current_ma) };
            for _ in 0..200 {
                estimator.update(&strange, &levels).unwrap();
            }
        }
    }
}

#[test]
fn audio_rules() {
    use audio::{Action, Format, START, STOP};
    let rates: Vec<u32> = (0..=400_000).filter(|r| Format::new(*r).is_some()).collect();
    assert_eq!(rates, [16_000, 32_000, 44_100, 48_000, 96_000, 192_000, 384_000]);
    assert_eq!(Format::new(16_000).unwrap().bit_clock(), 1_024_000);
    let at = |list: &[Action], action| list.iter().position(|a| *a == action).unwrap();
    assert!(at(&START, Action::Power(true)) < at(&START, Action::Clocks(true)));
    assert!(at(&STOP, Action::Clocks(false)) < at(&STOP, Action::Power(false)));
    assert_eq!(power::PARTS.len(), 14);
}

#[test]
fn a_low_voltage_counts_more_than_a_hopeful_gauge() {
    assert_eq!(Budget::trusted(62, 3_900), 62);
    assert_eq!(Budget::trusted(62, 3_540), 15);
    assert_eq!(Budget::trusted(62, 3_290), 3);
    assert_eq!(Budget::trusted(2, 4_100), 2);
    // The radios go off, and the voltage recovers a little.
    let mut b = Budget::Normal.next(Budget::trusted(62, 3_545), false);
    assert_eq!(b, Budget::Saving);
    b = b.next(Budget::trusted(62, 3_590), false);
    assert_eq!(b, Budget::Saving);
    assert_eq!(b.next(Budget::trusted(62, 3_650), false), Budget::Normal);
}

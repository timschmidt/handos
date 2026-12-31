use std::cell::RefCell;
use std::rc::Rc;

use hand_board::Error;
use hand_board::charger::{
    ADDRESS, Charger, Current, Input, Phase, Settings, Temperature, Thermistor, Voltage, allowed,
};

use crate::block_on;
use crate::sim::{Bq25896, Bus, Dice, Fault, Time};

fn fixture() -> (Bus, Rc<RefCell<Bq25896>>, Charger<Bus, Time>) {
    let bus = Bus::default();
    let chip = bus.attach(ADDRESS, Bq25896::new());
    let charger = Charger::new(bus.clone(), bus.time.clone());
    (bus, chip, charger)
}

const ON: Settings = Settings { charge: true, current: Current::Normal, voltage: Voltage::Full, input: Input::Usb };

/// The bits as BQ25896 DS 9.4 explains them, written down a second time.
fn harmless(register: u8, value: u8) -> bool {
    let value = u32::from(value);
    let bit = |n: u32| value >> n & 1 != 0;
    match register {
        // Input at most 1000 mA, no high impedance.
        0x00 => 100 + 50 * (value & 0x3F) <= 1000 && !bit(7),
        // No optimiser that raises the input current, no detection that does.
        0x02 => !bit(4) && !bit(1) && !bit(0),
        // No voltage towards USB, no load on the battery.
        0x03 => !bit(5) && !bit(7),
        // At most 0.5 C of 1400 mAh with 10 % tolerance; no current pulses.
        0x04 => (value & 0x7F) * 64 * 110 <= 700 * 100 && !bit(7),
        // Precharge at most 0.1 C, and it ends at 0.1 C.
        0x05 => (value >> 4) * 64 + 64 <= 140 && (value & 15) * 64 + 64 <= 140,
        0x06 => 3840 + 16 * (value >> 2) <= 4208 && bit(1),
        // Ends when full, timer on and at most 12 hours, and the watchdog off: it would bring 2048 mA back.
        0x07 => bit(7) && bit(3) && value >> 1 & 3 <= 2 && value >> 4 & 3 == 0 && bit(0),
        // Nothing added to the voltage.
        0x08 => value >> 5 == 0 && value >> 2 & 7 == 0,
        // Lower voltage when warm, no search for more input, no pulses.
        0x09 => !bit(4) && !bit(7) && !bit(1) && !bit(0),
        _ => false,
    }
}

#[test]
fn nothing_outside_the_limits_can_be_written() {
    let mut count = 0;
    for register in 0..=255 {
        for value in 0..=255 {
            if allowed(register, value) {
                assert!(harmless(register, value), "{register:#04x} = {value:#010b}");
                count += 1;
            }
        }
    }
    // Few enough to look at one by one.
    assert_eq!(count, 19 + 2 + 2 + 10 + 1 + 24 + 2 + 1 + 2);
}

#[test]
fn every_choice_arrives_in_the_chip() {
    for current in [Current::Slow, Current::Normal] {
        for voltage in [Voltage::LongLife, Voltage::Full] {
            for input in [Input::Weak, Input::Usb, Input::Adapter] {
                let (_, chip, mut charger) = fixture();
                chip.borrow_mut().plug(true);
                block_on(charger.start(Settings { charge: true, current, voltage, input })).unwrap();
                let chip = chip.borrow();
                assert_eq!(chip.output(), (current.milliamps(), voltage.millivolts()));
                assert_eq!(chip.input_ma(), input.milliamps());
                assert!(chip.charging());
            }
        }
    }
}

#[test]
fn it_does_not_charge_unless_told_to() {
    let (_, chip, mut charger) = fixture();
    chip.borrow_mut().plug(true);
    assert!(chip.borrow().charging(), "the chip starts by itself");
    block_on(charger.start(Settings::default())).unwrap();
    assert!(!chip.borrow().charging());
    assert_eq!(block_on(charger.check()).unwrap().phase, Phase::NotCharging);
}

/// The chip raises the input limit to 3.25 A when USB is plugged in, unless that is switched off.
#[test]
fn plugging_in_does_not_raise_the_input_limit() {
    let (_, chip, mut charger) = fixture();
    chip.borrow_mut().plug(true);
    assert_eq!(chip.borrow().input_ma(), 3250);
    chip.borrow_mut().plug(false);
    block_on(charger.start(ON)).unwrap();
    chip.borrow_mut().plug(true);
    assert_eq!(chip.borrow().input_ma(), 500);
    let status = block_on(charger.check()).unwrap();
    assert_eq!((status.usb, status.phase, status.restored), (true, Phase::Charging, false));
}

#[test]
fn the_limits_stay_for_hours_without_a_word() {
    let (bus, chip, mut charger) = fixture();
    chip.borrow_mut().plug(true);
    block_on(charger.start(ON)).unwrap();
    bus.time.pass_ms(6 * 3_600_000);
    chip.borrow_mut().tick(bus.time.us());
    assert_eq!(chip.borrow().output(), (512, 4208));
    assert!(!block_on(charger.check()).unwrap().restored);
}

#[test]
fn a_reset_is_noticed_and_the_limits_come_back() {
    let (bus, chip, mut charger) = fixture();
    chip.borrow_mut().plug(true);
    block_on(charger.start(ON)).unwrap();
    bus.fail_at(0, Fault::Reset);
    assert!(block_on(charger.check()).unwrap().restored);
    bus.work();
    assert_eq!(chip.borrow().output(), (512, 4208));
    assert_eq!(chip.borrow().input_ma(), 500);
    assert!(!block_on(charger.check()).unwrap().restored);
}

/// Whoever looks beside the guard sees a chip that has lost its limits, changes nothing, and leaves the guard to find it.
#[test]
fn a_look_takes_nothing_from_the_guard() {
    let (_, chip, mut charger) = fixture();
    chip.borrow_mut().plug(true);
    assert!(!block_on(charger.look()).unwrap().rests(), "a chip that nobody has told anything charges");
    block_on(charger.start(Settings::default())).unwrap();
    let before = block_on(charger.look()).unwrap();
    assert!(before.rests());
    let registers = chip.borrow().registers;
    assert_eq!(block_on(charger.look()), Ok(before));
    assert_eq!(chip.borrow().registers, registers);

    for (register, value) in [(0x03, 0x1A), (0x07, 0x9D)] {
        let was = std::mem::replace(&mut chip.borrow_mut().registers[register], value);
        let after = block_on(charger.look()).unwrap();
        assert!(!after.rests() && after != before, "{register:#04x}");
        chip.borrow_mut().registers[register] = was;
    }
    chip.borrow_mut().registers[0] = 0x48;
    assert_ne!(block_on(charger.look()), Ok(before));
    assert!(block_on(charger.check()).unwrap().restored);
    assert_eq!(block_on(charger.look()), Ok(before));
}

/// It would charge with 2048 mA after each reset.
#[test]
fn a_chip_that_resets_all_the_time_is_not_trusted() {
    let (bus, chip, mut charger) = fixture();
    chip.borrow_mut().plug(true);
    block_on(charger.start(ON)).unwrap();
    for round in 0..3 {
        bus.fail_at(0, Fault::Reset);
        assert_eq!(block_on(charger.check()).is_ok(), round < 2);
    }
    bus.work();
    assert!(!chip.borrow().charging());
    assert!(!charger.settings().charge);
}

/// Whatever goes wrong while the limits are written: either all is as asked, or there is an error and the chip has
/// never been told to charge with more than asked.
#[test]
fn no_fault_leads_to_more_than_was_asked() {
    for number in 0..45 {
        for fault in [
            Fault::NoAnswer,
            Fault::Stretched,
            Fault::Reset,
            Fault::Wrong { byte: 0, mask: 0x10 },
            Fault::Wrong { byte: 0, mask: 1 },
        ] {
            let (bus, chip, mut charger) = fixture();
            chip.borrow_mut().plug(true);
            bus.fail_at(number, fault);
            let result = block_on(charger.start(ON));
            bus.work();
            let safe = chip.borrow().output() == (512, 4208) && chip.borrow().input_ma() == 500;
            if result.is_ok() && fault != Fault::Reset {
                assert!(safe && chip.borrow().charging(), "{number} {fault:?}");
            }
            // The next check at the latest puts it right, also after a reset at the very end.
            let _ = block_on(charger.check());
            assert_eq!(block_on(charger.check()).map(|s| s.restored), Ok(false), "{number} {fault:?}");
            assert_eq!(chip.borrow().output(), (512, 4208));
            assert_eq!(chip.borrow().input_ma(), 500);
        }
    }
}

#[test]
fn temperature_faults_are_passed_on() {
    let (_, chip, mut charger) = fixture();
    chip.borrow_mut().plug(true);
    block_on(charger.start(ON)).unwrap();
    for (code, temperature) in [
        (0, Temperature::Normal),
        (2, Temperature::Warm),
        (3, Temperature::Cool),
        (5, Temperature::Cold),
        (6, Temperature::Hot),
        (7, Temperature::Cold),
    ] {
        chip.borrow_mut().ntc = code;
        assert_eq!(block_on(charger.check()).unwrap().temperature, temperature);
    }
}

#[test]
fn measures() {
    let (_, chip, mut charger) = fixture();
    chip.borrow_mut().plug(true);
    chip.borrow_mut().battery_mv = 3904;
    block_on(charger.start(ON)).unwrap();
    let m = block_on(charger.measure()).unwrap();
    assert_eq!((m.battery_mv, m.system_mv, m.usb_mv, m.charge_ma), (3904, 3944, Some(5000), 500));
    assert_eq!(m.thermistor.celsius(), Some(25));
    // Measuring changes none of the limits.
    assert!(!block_on(charger.check()).unwrap().restored);
}

/// Against the formula for such a thermistor (B = 3435 K, BQ27220 DS 7.3) and the resistors of the board.
#[test]
fn the_thermistor_table_follows_the_formula() {
    for celsius in 0..=60 {
        let kelvin = f64::from(celsius) + 273.15;
        let ntc = 10.0 * (3435.0 * (1.0 / kelvin - 1.0 / 298.15)).exp();
        let low = ntc * 30.1 / (ntc + 30.1);
        let ratio = (1000.0 * low / (low + 5.23)).round() as u16;
        let read = Thermistor(ratio).celsius().unwrap();
        assert!((i32::from(read) - celsius).abs() <= 2, "{celsius} °C reads as {read}");
    }
    let open = Thermistor((1000.0_f64 * 30.1 / (30.1 + 5.23)) as u16);
    assert!(open.missing() && open.celsius().is_none());
    for ratio in 0..=u16::MAX {
        let _ = Thermistor(ratio).celsius();
    }
}

#[test]
fn storage_mode_is_refused_with_usb_and_ends_with_it() {
    let (_, chip, mut charger) = fixture();
    chip.borrow_mut().plug(true);
    block_on(charger.start(ON)).unwrap();
    assert_eq!(block_on(charger.enter_storage()), Err(Error::Refused));
    assert!(chip.borrow().battery_connected());
    chip.borrow_mut().plug(false);
    block_on(charger.enter_storage()).unwrap();
    assert!(!chip.borrow().battery_connected());
    chip.borrow_mut().plug(true);
    assert!(chip.borrow().battery_connected());
}

#[test]
fn another_chip_is_left_alone() {
    let (_, chip, mut charger) = fixture();
    chip.borrow_mut().registers[0x14] = 0x1E;
    let before = chip.borrow().registers;
    assert_eq!(block_on(charger.start(ON)), Err(Error::WrongChip));
    assert_eq!(chip.borrow().registers, before);
}

/// A long run with random faults and plugging: after every good check, the limits hold.
#[test]
fn a_long_life_with_faults() {
    for seed in 0..100 {
        let (bus, chip, mut charger) = fixture();
        let mut dice = Dice(seed);
        let mut faults = Dice(seed + 500);
        bus.fail(move |_, _| (faults.below(60) == 0).then(|| faults.fault()));
        let _ = block_on(charger.start(ON));
        for _ in 0..100 {
            bus.time.pass_ms(5000);
            if dice.below(5) == 0 {
                let usb = dice.below(2) == 0;
                chip.borrow_mut().plug(usb);
            }
            let _ = block_on(charger.check());
        }
        bus.work();
        for _ in 0..2 {
            let _ = block_on(charger.check());
        }
        assert_eq!(chip.borrow().output(), (512, 4208), "seed {seed}");
        assert_eq!(chip.borrow().input_ma(), 500);
    }
}

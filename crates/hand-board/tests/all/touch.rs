use std::cell::RefCell;
use std::rc::Rc;

use hand_board::Error;
use hand_board::touch::{ADDRESS, CST66XX_REPORT, CST328_REPORT, Chip, Parsed, Touch, parse_cst66xx, parse_cst328};

use crate::block_on;
use crate::sim::{Bus, Dice, Fault, Hynitron, Kind, Pin, Time};

type Fixture = (Bus, Rc<RefCell<Hynitron>>, Touch<Bus, Time, Pin>);

pub fn fixture(kind: Kind) -> Fixture {
    let bus = Bus::default();
    let chip = bus.attach(ADDRESS, Hynitron::new(kind));
    let feel = chip.clone();
    let pin = Pin::new(&bus.time, move |now, high| feel.borrow_mut().reset_pin(now, high));
    let touch = Touch::new(bus.clone(), bus.time.clone(), pin);
    (bus, chip, touch)
}

const KINDS: [Kind; 2] = [Kind::Cst328, Kind::Cst66xx];

fn points(touch: &mut Touch<Bus, Time, Pin>) -> Option<Vec<(u8, u16, u16)>> {
    let report = block_on(touch.read()).unwrap();
    report.map(|r| r.fingers().iter().map(|f| (f.id, f.x, f.y)).collect())
}

#[test]
fn finds_out_which_chip_it_is() {
    for (kind, chip, firmware) in
        [(Kind::Cst328, Chip::Cst328, 0x0102_0304), (Kind::Cst66xx, Chip::Cst66xx, 0x0506_0708)]
    {
        let (bus, _, mut touch) = fixture(kind);
        assert_eq!(block_on(touch.read()), Err(Error::State));
        let info = block_on(touch.start()).unwrap();
        assert_eq!((info.chip, info.size, info.firmware), (chip, (240, 320), firmware));
        assert!(bus.time.ms() < 420, "{}", bus.time.ms());
    }
}

#[test]
fn reports_up_to_five_fingers_at_the_edges_of_the_glass() {
    for kind in KINDS {
        let (_, chip, mut touch) = fixture(kind);
        block_on(touch.start()).unwrap();
        assert_eq!(points(&mut touch).unwrap_or_default(), []);
        let all = [(0, 0, 0), (1, 239, 0), (2, 0, 319), (3, 239, 319), (4, 123, 257)];
        for count in 0..=5 {
            chip.borrow_mut().report(&all[..count].iter().map(|(i, x, y)| (*i, *x, *y, 9, true)).collect::<Vec<_>>());
            assert_eq!(points(&mut touch).unwrap(), all[..count]);
            assert!(chip.borrow().acknowledged);
        }
        // One that has just left is not on the glass.
        chip.borrow_mut().report(&[(0, 5, 6, 0, false), (1, 7, 8, 9, true)]);
        assert_eq!(points(&mut touch).unwrap(), [(1, 7, 8)]);
    }
}

#[test]
fn another_resolution_is_scaled_to_the_panel() {
    let (_, chip, mut touch) = fixture(Kind::Cst66xx);
    chip.borrow_mut().size = (480, 640);
    block_on(touch.start()).unwrap();
    chip.borrow_mut().report(&[(0, 479, 639, 1, true), (1, 240, 320, 1, true)]);
    assert_eq!(points(&mut touch).unwrap(), [(0, 239, 319), (1, 120, 160)]);
}

#[test]
fn sleeps_and_wakes_by_reset_only() {
    for kind in KINDS {
        let (_, chip, mut touch) = fixture(kind);
        block_on(touch.start()).unwrap();
        block_on(touch.sleep()).unwrap();
        assert!(chip.borrow().asleep);
        assert_eq!(block_on(touch.read()), Err(Error::State));
        block_on(touch.start()).unwrap();
        assert!(!chip.borrow().asleep);
    }
}

#[test]
fn a_damaged_report_is_read_again() {
    for (kind, byte) in [(Kind::Cst328, 6), (Kind::Cst66xx, 5)] {
        let (bus, chip, mut touch) = fixture(kind);
        block_on(touch.start()).unwrap();
        chip.borrow_mut().report(&[(0, 100, 200, 9, true)]);
        bus.fail_at(0, Fault::Wrong { byte, mask: 0x10 });
        assert_eq!(points(&mut touch).unwrap(), [(0, 100, 200)]);
        chip.borrow_mut().report(&[(0, 100, 200, 9, true)]);
        bus.fail(move |_, _| Some(Fault::Wrong { byte, mask: 0x10 }));
        assert_eq!(block_on(touch.read()), Err(Error::Damaged));
    }
}

#[test]
fn a_dead_chip_is_reported_in_time() {
    for fault in [Fault::NoAnswer, Fault::Stretched] {
        let (bus, _, mut touch) = fixture(Kind::Cst328);
        bus.fail(move |_, _| Some(fault));
        assert!(block_on(touch.start()).is_err());
        assert!(bus.time.ms() < 1500, "{}", bus.time.ms());
        assert_eq!(touch.info(), None);
    }
}

/// Any bytes at all, and good reports with a few wrong ones: no panic, and never a finger outside the panel.
#[test]
fn damaged_reports_never_leave_the_panel() {
    let mut dice = Dice(1);
    let mut chip = Hynitron::new(Kind::Cst66xx);
    for round in 0..200_000 {
        let mut a = [0; CST328_REPORT];
        let mut b = [0; CST66XX_REPORT];
        a.iter_mut().chain(&mut b).for_each(|x| *x = dice.roll() as u8);
        if round % 2 == 0 {
            // Near enough to a report to get past the first checks.
            a[5] &= 7;
            a[6] = 0xAB;
            b[2..4].copy_from_slice(&[0xFF, dice.below(6) as u8]);
            let end = 4 + 5 * usize::from(b[3]);
            let sum = 0x55 + b[4..end].iter().map(|x| u16::from(*x)).sum::<u16>();
            b[..2].copy_from_slice(&sum.to_le_bytes());
        }
        let size = (1 + dice.below(4096) as u16, 1 + dice.below(4096) as u16);
        for parsed in [parse_cst328(&a, size), parse_cst66xx(&b, size)] {
            if let Parsed::Fingers(report) = parsed {
                assert!(report.fingers().iter().all(|f| f.x < 240 && f.y < 320));
            }
        }
    }
    // Every single wrong bit of a report with a sum is noticed.
    chip.report(&[(0, 100, 200, 9, true), (1, 5, 300, 9, true)]);
    crate::sim::Chip::write(&mut chip, 0, &[0xD0, 0x07, 0, 0]);
    let good: [u8; CST66XX_REPORT] = chip.memory()[..CST66XX_REPORT].try_into().unwrap();
    let whole = parse_cst66xx(&good, (240, 320));
    assert!(matches!(whole, Parsed::Fingers(r) if r.fingers().len() == 2));
    let Parsed::Fingers(both) = whole else { panic!() };
    for bit in 0..14 * 8 {
        let mut bad = good;
        bad[bit / 8] ^= 1 << (bit % 8);
        match parse_cst66xx(&bad, (240, 320)) {
            Parsed::Damaged => {}
            // Type and count are not part of the chip's sum: a finger may be missing, none may be invented.
            Parsed::Nothing => assert_eq!(bit / 8, 2),
            Parsed::Fingers(some) => {
                assert!(bit / 8 == 3 && some.fingers().iter().all(|f| both.fingers().contains(f)), "bit {bit}");
            }
        }
    }
}

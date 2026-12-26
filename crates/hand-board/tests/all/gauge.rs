use std::cell::RefCell;
use std::rc::Rc;

use hand_board::Error;
use hand_board::gauge::{ADDRESS, Gauge, Step, Written};

use crate::block_on;
use crate::sim::{Bq27220, Bus, Fault, Time};

fn fixture() -> (Bus, Rc<RefCell<Bq27220>>, Gauge<Bus, Time>) {
    let bus = Bus::default();
    bus.time.pass_ms(1);
    let chip = bus.attach(ADDRESS, Bq27220::new());
    let gauge = Gauge::new(bus.clone(), bus.time.clone());
    (bus, chip, gauge)
}

#[test]
fn reads() {
    let (_, _, mut gauge) = fixture();
    let r = block_on(gauge.read()).unwrap();
    assert_eq!((r.battery_mv, r.current_ma, r.percent, r.cycles), (3805, -120, 50, 7));
    assert_eq!((r.remaining_mah, r.full_mah, r.design_mah, r.chip_celsius), (1500, 3000, 3000, 25));
}

#[test]
fn garbage_is_read_again() {
    let (bus, _, mut gauge) = fixture();
    bus.fail_at(0, Fault::Wrong { byte: 3, mask: 0x80 });
    assert_eq!(block_on(gauge.read()).unwrap().battery_mv, 3805);
    bus.fail(|_, _| Some(Fault::Wrong { byte: 3, mask: 0x80 }));
    bus.time.pass_ms(1000);
    assert_eq!(block_on(gauge.read()), Err(Error::Damaged));
}

#[test]
fn sets_the_capacity_once() {
    for access in [1, 2, 3] {
        let (bus, chip, mut gauge) = fixture();
        chip.borrow_mut().access = access;
        assert_eq!(block_on(gauge.set_design_capacity()), Ok(Written::Now));
        assert_eq!((chip.borrow().design(), chip.borrow().full()), (1400, 1400));
        assert!(!chip.borrow().in_config());
        assert_eq!(chip.borrow().access, 3, "locked at the end");
        assert!(bus.time.ms() < 16_000);

        // What the chip has learned since is not overwritten.
        chip.borrow_mut().memory.insert(0x929E, 0x50);
        bus.time.pass_ms(1000);
        assert_eq!(block_on(gauge.set_design_capacity()), Ok(Written::Before));
        assert_eq!(chip.borrow().full(), 0x0550);
    }
}

/// The manual has two ways, and no document says which one the chip takes.
#[test]
fn either_way_of_writing_is_found() {
    for wants_word in [false, true] {
        let (_, chip, mut gauge) = fixture();
        chip.borrow_mut().wants_word = wants_word;
        assert_eq!(block_on(gauge.set_design_capacity()), Ok(Written::Now));
        let r = gauge.report();
        assert_eq!((r.step, r.access, r.as_word), (Step::Check, [2, 1], wants_word));
        let [old, new] = [3000_u16, 1400].map(u16::to_be_bytes).map(|[h, l]| [0x9D, 0x92, h, l, h, l]);
        assert_eq!((r.before, r.written, r.after), (old, new, new));
        assert_eq!((chip.borrow().design(), chip.borrow().full()), (1400, 1400));
    }
}

/// What it has counted is worth more than a write that it does not take.
#[test]
fn a_write_that_is_not_taken_costs_nothing() {
    let (_, chip, mut gauge) = fixture();
    // Slower than we write.
    chip.borrow_mut().gap_us = 50_000;
    assert_eq!(block_on(gauge.set_design_capacity()), Err(Error::Damaged));
    assert_eq!((gauge.report().step, chip.borrow().started_over), (Step::Select, 0));

    let (_, chip, mut gauge) = fixture();
    chip.borrow_mut().deaf = true;
    assert_eq!(block_on(gauge.set_design_capacity()), Err(Error::State));
    assert_eq!((gauge.report().step, gauge.report().as_word), (Step::Write, true));
    assert_eq!((chip.borrow().started_over, chip.borrow().in_config()), (0, false));

    // Keys that it does not know.
    let (_, chip, mut gauge) = fixture();
    chip.borrow_mut().access = 3;
    chip.borrow_mut().other_keys = true;
    assert_eq!(block_on(gauge.set_design_capacity()), Err(Error::State));
    assert_eq!((gauge.report().step, gauge.report().access), (Step::Unseal, [3, 3]));
    assert_eq!((chip.borrow().started_over, chip.borrow().in_config()), (0, false));
}

#[test]
fn an_empty_battery_makes_it_forget() {
    let (_, chip, mut gauge) = fixture();
    block_on(gauge.set_design_capacity()).unwrap();
    crate::sim::Chip::reset(&mut *chip.borrow_mut());
    assert_eq!(chip.borrow().design(), 3000);
}

/// Every transfer of the procedure fails once in every way. The chip never stays in the mode in which it does not
/// count, holds the old values or the new ones and nothing in between, and the next try succeeds.
#[test]
fn any_fault_leaves_it_counting() {
    let transfers = {
        let (bus, _, mut gauge) = fixture();
        block_on(gauge.set_design_capacity()).unwrap();
        bus.transfers(ADDRESS)
    };
    assert!(transfers > 20, "{transfers}");
    for number in 0..transfers {
        for fault in [
            Fault::NoAnswer,
            Fault::Stretched,
            Fault::Reset,
            Fault::Wrong { byte: 0, mask: 0x04 },
            Fault::Wrong { byte: 1, mask: 0x04 },
        ] {
            let (bus, chip, mut gauge) = fixture();
            bus.fail_at(number, fault);
            let result = block_on(gauge.set_design_capacity());
            bus.work();
            bus.time.pass_ms(2000);
            block_on(gauge.read()).unwrap();
            assert!(!chip.borrow().in_config(), "{number} {fault:?}");
            let values = (chip.borrow().design(), chip.borrow().full());
            assert!([(3000, 3000), (1400, 1400)].contains(&values), "{number} {fault:?} {values:?}");
            if result.is_ok() && fault != Fault::Reset {
                assert_eq!(values, (1400, 1400), "{number} {fault:?}");
            }
            bus.time.pass_ms(2000);
            block_on(gauge.set_design_capacity()).unwrap();
            assert_eq!(chip.borrow().design(), 1400, "{number} {fault:?}");
        }
    }
}

/// The procedure is cut off in the middle, for example by a reset of the ESP32: the next call ends the mode.
#[test]
fn a_call_that_was_cut_off_is_cleaned_up() {
    for stop in 5.. {
        let (bus, chip, mut gauge) = fixture();
        bus.fail(move |_, n| (n >= stop).then_some(Fault::NoAnswer));
        if block_on(gauge.set_design_capacity()).is_ok() {
            assert!(stop > 30, "cut off at every transfer");
            break;
        }
        let left_behind = chip.borrow().in_config();
        bus.work();
        bus.time.pass_ms(2000);
        block_on(gauge.set_design_capacity()).unwrap();
        bus.time.pass_ms(2000);
        block_on(gauge.read()).unwrap();
        assert!(!chip.borrow().in_config() && chip.borrow().design() == 1400, "{stop} {left_behind}");
    }
}

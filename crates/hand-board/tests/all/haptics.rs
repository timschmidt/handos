use std::cell::RefCell;
use std::rc::Rc;

use hand_board::Error;
use hand_board::haptics::{ADDRESS, Effect, Haptics};

use crate::block_on;
use crate::sim::{Bus, Drv2605, Fault, Pin, Time};

pub fn attach(bus: &Bus) -> (Rc<RefCell<Drv2605>>, Haptics<Bus, Time, Pin>) {
    let chip = bus.attach(ADDRESS, Drv2605::new());
    let feel = chip.clone();
    let pin = Pin::new(&bus.time, move |now, high| feel.borrow_mut().enable_pin(now, high));
    let haptics = Haptics::new(bus.clone(), bus.time.clone(), pin);
    (chip, haptics)
}

#[test]
fn plays_and_sleeps() {
    let bus = Bus::default();
    let (chip, mut haptics) = attach(&bus);
    for (effect, steps) in [
        (Effect::Key, vec![26]),
        (Effect::Tap, vec![24]),
        (Effect::Alarm, vec![15, 0x80 | 25, 15]),
        (Effect::Key, vec![26]),
    ] {
        block_on(haptics.play(effect)).unwrap();
        assert_eq!(chip.borrow().played.last(), Some(&steps));
        assert!(block_on(haptics.playing()).unwrap());
        bus.time.pass_ms(60);
        assert!(!block_on(haptics.playing()).unwrap());
        haptics.sleep();
        assert!(!chip.borrow().enabled);
        assert!(!block_on(haptics.playing()).unwrap());
    }
    assert_eq!(chip.borrow().played.len(), 4);
}

/// Not asleep in between: a key right after the other.
#[test]
fn the_next_effect_cuts_the_last_one_short() {
    let bus = Bus::default();
    let (chip, mut haptics) = attach(&bus);
    block_on(haptics.play(Effect::Alarm)).unwrap();
    block_on(haptics.play(Effect::Key)).unwrap();
    assert_eq!(chip.borrow().played.last(), Some(&vec![26]));
}

#[test]
fn a_fault_costs_one_effect() {
    for number in 0..10 {
        for fault in [Fault::NoAnswer, Fault::Stretched, Fault::Reset] {
            let bus = Bus::default();
            let (chip, mut haptics) = attach(&bus);
            block_on(haptics.play(Effect::Key)).unwrap();
            bus.fail_at(number, fault);
            let _ = block_on(haptics.play(Effect::Tap));
            let _ = block_on(haptics.play(Effect::Tap));
            bus.work();
            block_on(haptics.play(Effect::Refused)).unwrap();
            assert_eq!(chip.borrow().played.last(), Some(&vec![10]));
        }
    }
}

#[test]
fn another_chip_is_not_used() {
    let bus = Bus::default();
    let (chip, mut haptics) = attach(&bus);
    chip.borrow_mut().registers[0] = 0;
    assert_eq!(block_on(haptics.play(Effect::Key)), Err(Error::WrongChip));
    assert!(chip.borrow().played.is_empty());
}

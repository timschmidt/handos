use std::cell::RefCell;
use std::rc::Rc;

use hand_board::Error;
use hand_board::motion::{ADDRESS, Event, Events, Motion, Sensor};

use crate::block_on;
use crate::sim::{Bhi260, Bus, Dice, Fault, Time};

/// Made up; only the first two bytes are like Bosch's.
fn image() -> Vec<u8> {
    let mut dice = Dice(3);
    let mut image: Vec<u8> = (0..10_300).map(|_| dice.roll() as u8).collect();
    image[..2].copy_from_slice(&[0x2B, 0x66]);
    image
}

fn fixture() -> (Bus, Rc<RefCell<Bhi260>>, Motion<Bus, Time>) {
    let bus = Bus::default();
    let chip = bus.attach(ADDRESS, Bhi260::new(image()));
    let motion = Motion::new(bus.clone(), bus.time.clone());
    (bus, chip, motion)
}

fn booted() -> (Bus, Rc<RefCell<Bhi260>>, Motion<Bus, Time>) {
    let (bus, chip, mut motion) = fixture();
    let image = image();
    block_on(motion.boot(image.as_slice(), image.len())).unwrap();
    (bus, chip, motion)
}

fn service(motion: &mut Motion<Bus, Time>) -> (Result<(), ()>, Vec<Event>) {
    let mut events = vec![];
    let result = block_on(motion.service(|e| events.push(e)));
    (result.map_err(|_| ()), events)
}

#[test]
fn loads_the_image_in_short_transfers() {
    let (_, chip, mut motion) = booted();
    assert!(chip.borrow().running);
    // 1.6 ms at 400 kHz.
    assert!(chip.borrow().largest_transfer <= 69);
    // After a reset of the ESP32 it still runs.
    assert_eq!(block_on(motion.resume()), Ok(true));
}

#[test]
fn a_wrong_image_does_not_run() {
    let good = image();
    let mut damaged = good.clone();
    damaged[5000] ^= 1;
    let (_, chip, mut motion) = fixture();
    assert_eq!(block_on(motion.resume()), Ok(false));
    assert_eq!(block_on(motion.boot(damaged.as_slice(), damaged.len())), Err(Error::Damaged));
    assert_eq!(block_on(motion.boot(&good[..9000], good.len())), Err(Error::Refused));
    assert_eq!(block_on(motion.boot(&good[4..], good.len() - 4)), Err(Error::Refused));
    for length in [0, 4, 10_299, 400_000] {
        assert_eq!(block_on(motion.boot(good.as_slice(), length)), Err(Error::Refused));
    }
    assert!(!chip.borrow().running);
    assert_eq!(service(&mut motion).0, Err(()));
    assert_eq!(block_on(motion.enable(Sensor::Tilt, 1.0, 0)), Err(Error::State));
    // And the next try works.
    block_on(motion.boot(good.as_slice(), good.len())).unwrap();
}

#[test]
fn a_fault_while_loading_is_an_error_and_not_a_sick_chip() {
    let image = image();
    for number in (0..190).step_by(7) {
        for fault in [Fault::NoAnswer, Fault::Stretched, Fault::Reset] {
            let (bus, chip, mut motion) = fixture();
            bus.fail_at(number, fault);
            let result = block_on(motion.boot(image.as_slice(), image.len()));
            bus.work();
            assert_eq!(result.is_ok(), chip.borrow().running, "{number} {fault:?} {result:?}");
            block_on(motion.boot(image.as_slice(), image.len())).unwrap();
        }
    }
}

#[test]
fn switches_sensors_and_asks_what_there_is() {
    let (_, chip, mut motion) = booted();
    let sensors = block_on(motion.sensors()).unwrap();
    assert!(sensors.has(Sensor::AnyMotion) && sensors.has(Sensor::Steps) && !sensors.has(Sensor::PickUp));
    block_on(motion.enable(Sensor::Steps, 25.0, 60_000)).unwrap();
    block_on(motion.disable(Sensor::Steps)).unwrap();
    assert_eq!(chip.borrow().configured, [(53, 25.0, 60_000), (53, 0.0, 0)]);
    for rate in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        assert_eq!(block_on(motion.enable(Sensor::Steps, rate, 0)), Err(Error::Refused));
    }
}

#[test]
fn events_arrive_from_both_stores() {
    let (_, chip, mut motion) = booted();
    // Started, tilt, steps, a time stamp, orientation; then acceleration, with a filler between.
    chip.borrow_mut().store(0, &[254, 16, 0x34, 0x12, 48, 53, 1, 1, 0, 0, 252, 9, 9, 70, 3, 143]);
    chip.borrow_mut().store(1, &[255, 4, 0, 0x10, 0xFF, 0xFF, 1, 0]);
    let expected = [
        Event::Started(0x1234),
        Event::Seen(Sensor::Tilt),
        Event::Steps(257),
        Event::Orientation(3),
        Event::Seen(Sensor::AnyMotion),
        Event::Acceleration([4096, -1, 1]),
    ];
    assert_eq!(service(&mut motion), (Ok(()), expected.to_vec()));
    assert_eq!(service(&mut motion), (Ok(()), vec![]));
}

#[test]
fn long_transfers_are_read_in_pieces() {
    let (_, chip, mut motion) = booted();
    let steps: Vec<u8> = (0..500_u32).flat_map(|n| [vec![53], n.to_le_bytes().to_vec()].concat()).collect();
    chip.borrow_mut().store(0, &steps);
    let (result, events) = service(&mut motion);
    assert!(result.is_ok() && events.into_iter().eq((0..500).map(Event::Steps)));
}

#[test]
fn a_reset_and_nonsense_are_noticed() {
    let (_, chip, mut motion) = booted();
    // Number 200 does not exist: the rest of the transfer is thrown away, the next one is read.
    chip.borrow_mut().store(0, &[48, 200, 48, 48]);
    assert_eq!(service(&mut motion), (Err(()), vec![Event::Seen(Sensor::Tilt)]));
    chip.borrow_mut().store(0, &[61]);
    assert_eq!(service(&mut motion), (Ok(()), vec![Event::Seen(Sensor::PickUp)]));
    // An impossible length does not hold the bus.
    chip.borrow_mut().store_raw(0, [0xFF, 0xFF], &[]);
    assert_eq!(service(&mut motion).0, Err(()));
    assert_eq!(chip.borrow().registers[6], 0);
    // The chip's own watchdog.
    chip.borrow_mut().store(0, &[254, 19, 0, 4]);
    assert_eq!(service(&mut motion), (Err(()), vec![Event::Reset]));
    assert_eq!(block_on(motion.enable(Sensor::Tilt, 1.0, 0)), Err(Error::State));
}

/// Any bytes, in pieces of any size: no panic, and the same events as in one piece.
#[test]
fn random_streams() {
    let mut dice = Dice(5);
    for _ in 0..20_000 {
        let kinds = [0, 255, 48, 53, 70, 251, 252, 253, 254, 4, 250, 200];
        let data: Vec<u8> = (0..dice.below(80))
            .map(|_| if dice.below(2) == 0 { kinds[dice.below(12) as usize] } else { dice.roll() as u8 })
            .collect();
        let mut whole = vec![];
        let good = Events::default().take(&data, &mut |e| whole.push(e));
        let (mut parts, mut events, mut rest, mut all) = (vec![], Events::default(), data.as_slice(), true);
        while all && !rest.is_empty() {
            let (part, left) = rest.split_at(1 + dice.below(rest.len() as u64) as usize);
            all = events.take(part, &mut |e| parts.push(e));
            rest = left;
        }
        assert_eq!((good, whole), (all, parts));
    }
}

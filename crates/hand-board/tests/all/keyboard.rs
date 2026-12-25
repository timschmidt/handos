use std::cell::RefCell;
use std::rc::Rc;

use hand_board::keyboard::{ADDRESS, Keyboard, SideKey, switch};
use hand_ui::keys::Switch;

use crate::block_on;
use crate::sim::{Bus, Dice, Fault, Tca8418, Time};

type Events = Vec<(Switch, bool)>;

fn start() -> (Bus, Rc<RefCell<Tca8418>>, Keyboard<Bus, Time>) {
    let bus = Bus::default();
    let chip = bus.attach(ADDRESS, Tca8418::default());
    let mut keyboard = Keyboard::new(bus.clone(), bus.time.clone());
    assert_eq!(service(&mut keyboard), (true, vec![]));
    (bus, chip, keyboard)
}

fn service(keyboard: &mut Keyboard<Bus, Time>) -> (bool, Events) {
    let mut events = vec![];
    let result = block_on(keyboard.service(|switch, down| events.push((switch, down))));
    (result.is_ok(), events)
}

const Q: Switch = Switch::Letter(b'q');
const A: Switch = Switch::Letter(b'a');

/// The printed keyboard, left to right, against the chip's numbers, which run from right to left.
#[test]
fn every_key_is_where_it_is_printed() {
    let letters = |row: &str| row.bytes().map(Switch::Letter).collect::<Vec<_>>();
    let rows = [
        letters("qwertyuiop"),
        [letters("asdfghjkl"), vec![Switch::Backspace]].concat(),
        [vec![Switch::Alt], letters("zxcvbnm"), vec![Switch::Dollar, Switch::Enter]].concat(),
    ];
    for (row, keys) in rows.iter().enumerate() {
        for (column, key) in keys.iter().enumerate() {
            assert_eq!(switch(row as u8 * 10 + 10 - column as u8), Some(*key));
        }
    }
    let last = [Switch::Shift, Switch::Mic, Switch::Space, Switch::Sym, Switch::Shift];
    for (column, key) in last.iter().enumerate() {
        assert_eq!(switch(35 - column as u8), Some(*key));
    }
    assert!((0..=0).chain(36..=255).all(|n| switch(n).is_none()));
}

#[test]
fn presses_and_releases_arrive_in_order_and_the_line_goes_up() {
    let (_, chip, mut keyboard) = start();
    chip.borrow_mut().press(10);
    chip.borrow_mut().press(20);
    chip.borrow_mut().release(10);
    assert!(chip.borrow().interrupt_is_low());
    assert_eq!(service(&mut keyboard), (true, vec![(Q, true), (A, true), (Q, false)]));
    assert!(!chip.borrow().interrupt_is_low());
    assert!(keyboard.any_down());
    chip.borrow_mut().release(20);
    assert_eq!(service(&mut keyboard).1, [(A, false)]);
    assert!(!keyboard.any_down());
}

#[test]
fn the_two_shift_keys_are_one() {
    let (_, chip, mut keyboard) = start();
    for (number, press, events) in [
        (35, true, vec![(Switch::Shift, true)]),
        (31, true, vec![]),
        (35, false, vec![]),
        (31, false, vec![(Switch::Shift, false)]),
    ] {
        if press {
            chip.borrow_mut().press(number)
        } else {
            chip.borrow_mut().release(number)
        }
        assert_eq!(service(&mut keyboard).1, events);
    }
}

#[test]
fn an_overflow_leaves_no_key_stuck_and_keeps_the_newest() {
    let (_, chip, mut keyboard) = start();
    chip.borrow_mut().press(33);
    service(&mut keyboard);
    // Its release is the first event, and 11 follow.
    chip.borrow_mut().release(33);
    for n in [1, 2, 3, 4, 5] {
        chip.borrow_mut().press(n);
        chip.borrow_mut().release(n);
    }
    chip.borrow_mut().press(10);
    let (good, events) = service(&mut keyboard);
    assert!(good);
    assert_eq!(events[0], (Switch::Space, false));
    assert_eq!(events.last(), Some(&(Q, true)));
    assert_eq!(keyboard.health().overflows, 1);
    chip.borrow_mut().release(10);
    assert_eq!(service(&mut keyboard).1, [(Q, false)]);
}

/// A key that was given up while it was held releases quietly later.
#[test]
fn a_late_release_is_no_event() {
    let (bus, chip, mut keyboard) = start();
    chip.borrow_mut().press(35);
    service(&mut keyboard);
    bus.fail(|_, _| Some(Fault::NoAnswer));
    assert_eq!(service(&mut keyboard), (false, vec![(Switch::Shift, false)]));
    bus.work();
    assert_eq!(service(&mut keyboard), (true, vec![]));
    chip.borrow_mut().release(35);
    assert_eq!(service(&mut keyboard).1, []);
    assert_eq!(keyboard.health().damaged, 0);
}

/// One wrong bit in an event: the key it was, the key it became, or press and release exchanged.
#[test]
fn a_misread_event_leaves_no_key_down() {
    for bit in 0..8 {
        for misread in [3, 7] {
            let (bus, chip, mut keyboard) = start();
            // The transfers of one round: status, event, clearing, status. 7 is the event of the second round.
            bus.fail_at(misread - 2, Fault::Wrong { byte: 0, mask: 1 << bit });
            chip.borrow_mut().press(10);
            service(&mut keyboard);
            chip.borrow_mut().release(10);
            service(&mut keyboard);
            assert!(!keyboard.any_down(), "bit {bit}, transfer {misread}");
        }
    }
}

#[test]
fn a_chip_that_was_reset_is_set_up_again() {
    let (bus, chip, mut keyboard) = start();
    chip.borrow_mut().press(10);
    service(&mut keyboard);
    bus.fail_at(0, Fault::Reset);
    assert_eq!(service(&mut keyboard), (true, vec![(Q, false)]));
    bus.work();
    assert_eq!(keyboard.health().resets, 1);
    chip.borrow_mut().press(20);
    assert_eq!(service(&mut keyboard).1, [(A, true)]);
}

/// A bus that is held must not hold the caller.
#[test]
fn a_stretched_clock_ends_in_time() {
    let (bus, _, mut keyboard) = start();
    bus.fail(|_, _| Some(Fault::Stretched));
    let before = bus.time.ms();
    assert!(!service(&mut keyboard).0);
    assert!(bus.time.ms() - before <= 110);
}

/// Whatever fails: presses and releases alternate for every switch, and when all fingers are up and the bus works
/// again, no key is down.
#[test]
fn no_key_gets_stuck_whatever_fails() {
    for seed in 0..3000 {
        let (bus, chip, mut keyboard) = start();
        let mut dice = Dice(seed);
        let mut down: Vec<Switch> = vec![];
        let mut check = |events: Events| {
            for (switch, pressed) in events {
                assert_eq!(pressed, !down.contains(&switch), "seed {seed}");
                if pressed { down.push(switch) } else { down.retain(|s| *s != switch) }
            }
            down.is_empty()
        };
        let mut faults = Dice(seed + 1000);
        bus.fail(move |_, _| (faults.below(12) == 0).then(|| faults.fault()));
        for _ in 0..60 {
            for _ in 0..dice.below(6) {
                let number = 1 + dice.below(35) as u8;
                if dice.below(2) == 0 { chip.borrow_mut().press(number) } else { chip.borrow_mut().release(number) }
            }
            check(service(&mut keyboard).1);
        }
        bus.work();
        for number in 1..=35 {
            chip.borrow_mut().release(number);
            check(service(&mut keyboard).1);
        }
        let (good, events) = service(&mut keyboard);
        assert!(good && check(events), "seed {seed}");
        assert!(!keyboard.any_down());
    }
}

#[test]
fn the_side_key_does_not_bounce() {
    let mut key = SideKey::default();
    let mut events = vec![];
    // A press with bounces, a long rest, a release with bounces.
    for (ms, pressed) in
        [(0, true), (1, false), (2, true), (4, false), (5, true), (30, true), (500, false), (503, true), (505, false)]
    {
        events.extend(key.sample(pressed, ms).map(|e| (ms, e)));
    }
    assert!(key.unsettled());
    events.extend(key.sample(false, 526).map(|e| (526, e)));
    assert_eq!(events, [(0, true), (526, false)]);
    assert!(!key.unsettled());
    // A tap shorter than the rest is still a press and a release.
    assert_eq!(key.sample(true, 600), Some(true));
    assert_eq!(key.sample(false, 605), None);
    assert!(key.unsettled());
    assert_eq!(key.sample(false, 626), Some(false));
}

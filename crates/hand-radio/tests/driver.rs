mod mock;

use hand_radio::*;
use mock::*;

const US: Link = Link {
    frequency_hz: 910_525_000,
    bandwidth: Bandwidth::Khz62,
    spreading: Spreading::Sf7,
    coding: Coding::Of5,
    preamble: 32,
    sync_word: SYNC_PRIVATE,
};
const ON: Listen = Listen::Continuous { boosted: false };

fn listening(link: Link, how: Listen) -> (Shared, MockRadio) {
    let chip = Chip::new();
    let mut radio = radio(&chip);
    run(&chip, radio.listen(link, how)).unwrap();
    (chip, radio)
}

fn packet(data: &[u8]) -> Heard {
    Heard { data: data.to_vec(), rssi: 194, snr: -18, crc_ok: true, has_crc: true }
}

#[test]
fn chip_is_set_up_as_the_board_needs_it() {
    let (chip, _) = listening(US, ON);
    let chip = chip.borrow();
    assert_eq!(chip.mode, Mode::Receive);
    // 2.4 V and 5 ms in steps of 15.625 us; switching regulator; DIO2 as switch; 902-928 MHz.
    assert_eq!(chip.last(0x97), [0x97, 0x04, 0x00, 0x01, 0x40]);
    assert_eq!(chip.last(0x96), [0x96, 0x01]);
    assert_eq!(chip.last(0x9D), [0x9D, 0x01]);
    assert_eq!(chip.last(0x98), [0x98, 0xE1, 0xE9]);
    // 910.525 MHz * 2^25 / 32 MHz = 954744832 (rounded down).
    assert_eq!(chip.last(0x86), [0x86, 0x38, 0xE8, 0x66, 0x66]);
    assert_eq!(chip.last(0x8B), [0x8B, 7, 0x03, 1, 0]);
    // Erratum 15.4, as after a reset. Nothing for sending is touched.
    assert_eq!(chip.registers[0x08D8], 0xC8);
    assert_eq!(chip.registers[0x0736] & 4, 4);
    assert_eq!(chip.resets, 1);
}

#[test]
fn packets_arrive_with_their_level() {
    let (chip, mut radio) = listening(US, ON);
    let mut buf = [0; MAX_PACKET];
    assert_eq!(run(&chip, radio.read(&mut buf)), Ok(None));
    for data in [&b"hello"[..], &[7; 255], &[]] {
        assert!(chip.borrow_mut().hear(packet(data)));
        run(&chip, radio.wait()).unwrap();
        let got = run(&chip, radio.read(&mut buf)).unwrap().unwrap();
        assert_eq!(&buf[..got.len as usize], data);
        assert_eq!((got.rssi_dbm, got.snr_quarter_db), (-97, -18));
        assert_eq!(chip.borrow().mode, Mode::Receive);
    }
    assert_eq!(run(&chip, radio.read(&mut buf)), Ok(None));
    assert_eq!(run_for(&chip, 60_000_000, radio.wait()), None);
}

#[test]
fn damaged_packets_are_counted_and_dropped() {
    let (chip, mut radio) = listening(US, ON);
    let mut buf = [0; MAX_PACKET];
    for (crc_ok, has_crc) in [(false, true), (true, false)] {
        chip.borrow_mut().hear(Heard { crc_ok, has_crc, ..packet(b"x") });
        assert_eq!(run(&chip, radio.read(&mut buf)), Ok(None));
    }
    assert_eq!(radio.statistics().damaged, 2);
    assert_eq!(run_for(&chip, 1_000_000, radio.wait()), None, "interrupt was cleared");
}

#[test]
fn standby_listening_sleeps_but_catches_every_long_preamble() {
    let (chip, mut radio) = listening(US, IN_TURNS);
    let (listen, sleep) = chip.borrow().cycle_us;
    let symbol = US.symbol_us() as u64;
    // Asleep for 40 % of the time. More is not possible with 32 symbols and the time the oscillator needs.
    assert!(sleep * 100 / (listen + sleep + 6000) >= 40, "{listen} {sleep}");
    // Wherever in the cycle a preamble starts, 8 symbols must fall into a listening window. Waking takes 6 ms more.
    let cycle = listen + sleep + 6000;
    for start in (0..cycle).step_by(100) {
        let first = listen.saturating_sub(start);
        let second = (start + 32 * symbol).saturating_sub(cycle).min(listen);
        assert!(first.max(second) >= 8 * symbol, "start {start}: {first} {second}");
    }
    // Data sheet 13.1.7: preamble, sync word and header within 2 * listen + sleep.
    assert!(2 * listen + sleep >= (32 + 12) * symbol);

    let mut buf = [0; MAX_PACKET];
    for i in 0..200 {
        assert_eq!(run_for(&chip, 1717, radio.wait()), None);
        match i % 5 {
            // Reading without a reason must not disturb the cycle, asleep or not.
            0 => assert_eq!(run(&chip, radio.read(&mut buf)), Ok(None)),
            1 => assert_eq!(run(&chip, radio.level()), Ok(-115)),
            2 => assert_eq!(run(&chip, radio.check()), Ok(Health::Good)),
            _ => {
                chip.borrow_mut().hear(packet(&[i]));
                run(&chip, radio.wait()).unwrap();
                assert_eq!(run(&chip, radio.read(&mut buf)).unwrap().unwrap().len, 1);
                assert_eq!(buf[0], i);
            }
        }
        assert_eq!(chip.borrow().mode, Mode::Cycle);
    }
    // Back to continuous from any point of the cycle.
    run(&chip, radio.listen(US, ON)).unwrap();
    assert_eq!(chip.borrow().mode, Mode::Receive);
    assert_eq!(chip.borrow().resets, 1);

    // Too short to sleep: stay on.
    run(&chip, radio.listen(US, Listen::DutyCycled { shortest_preamble: 16 })).unwrap();
    assert_eq!(chip.borrow().mode, Mode::Receive);
}

const IN_TURNS: Listen = Listen::DutyCycled { shortest_preamble: 32 };

/// On the bench unit each check in turns found the oscillator marked as failed, and started the chip again.
#[test]
fn a_check_in_turns_lets_the_cycle_go_on() {
    let (chip, mut radio) = listening(US, IN_TURNS);
    for i in 0..200 {
        // At every point of the cycle.
        assert_eq!(run_for(&chip, 100_000 + 317 * i, radio.wait()), None);
        assert_eq!(run(&chip, radio.check()), Ok(Health::Good));
        assert_eq!(radio.state(), (0x50, 0x20));
        assert!(radio.is_cycling() && chip.borrow().mode == Mode::Cycle);
    }
    assert_eq!((chip.borrow().count(0x94), chip.borrow().resets, chip.borrow().count(0x80)), (1, 1, 2));
}

#[test]
fn a_check_in_turns_leaves_a_packet_that_waits() {
    let (chip, mut radio) = listening(US, IN_TURNS);
    let mut buf = [0; MAX_PACKET];
    assert!(chip.borrow_mut().hear(packet(b"kept")));
    assert_eq!(run(&chip, radio.check()), Ok(Health::Good));
    assert_eq!(run(&chip, radio.read(&mut buf)).unwrap().unwrap().len, 4);
    assert_eq!((&buf[..4], chip.borrow().mode), (&b"kept"[..], Mode::Cycle));
}

/// Display and card may have the bus until the window is over: then the question wakes the chip.
#[test]
fn a_check_that_comes_too_late_tries_the_next_window() {
    let (chip, mut radio) = listening(US, IN_TURNS);
    let (listen, _) = chip.borrow().cycle_us;
    for late in [listen + 1000, listen + 20_000] {
        assert_eq!(run_for(&chip, 200_000, radio.wait()), None);
        chip.borrow_mut().holds_us = [late].into();
        assert_eq!(run(&chip, radio.check()), Ok(Health::Good));
        assert_eq!((chip.borrow().mode, chip.borrow().resets), (Mode::Cycle, 1));
    }
}

/// The oscillator's mark is let pass only while the chip takes turns and receives, and nothing else is.
#[test]
fn what_is_wrong_in_turns_is_still_found() {
    let wrong: [fn(&mut Chip); 5] = [
        |c| c.sleepless = true,
        |c| c.mode = Mode::Standby,
        |c| c.registers[0x0740] = 0,
        // The synthesizer has no clock to lock to.
        |c| c.wake_errors = 1 << 5 | 1 << 6,
        |c| c.errors = 1,
    ];
    for (i, spoil) in wrong.into_iter().enumerate() {
        let (chip, mut radio) = listening(US, IN_TURNS);
        spoil(&mut chip.borrow_mut());
        assert_eq!(run_for(&chip, 200_000, radio.wait()), None);
        assert_eq!(run(&chip, radio.check()), Ok(Health::Restarted), "{i}");
    }
    let (chip, mut radio) = listening(US, ON);
    chip.borrow_mut().errors = 1 << 5;
    assert_eq!(run(&chip, radio.check()), Ok(Health::Restarted), "without breaks it counts");
}

#[test]
fn hung_chip_is_recovered() {
    let (chip, mut radio) = listening(US, ON);
    // A reset is enough.
    chip.borrow_mut().hung = true;
    assert_eq!(run(&chip, radio.check()), Err(Error::Hung));
    assert_eq!(run(&chip, radio.check()), Ok(Health::Good));
    assert_eq!((chip.borrow().resets, chip.borrow().power_cycles), (2, 0));
    // Only taking the supply away helps.
    (chip.borrow_mut().hung, chip.borrow_mut().deep) = (true, true);
    assert_eq!(run(&chip, radio.level()), Err(Error::Hung));
    assert_eq!(run(&chip, radio.level()), Ok(-115));
    assert_eq!(chip.borrow().power_cycles, 1);
    assert_eq!(chip.borrow().mode, Mode::Receive);
}

#[test]
fn lost_settings_are_noticed() {
    let (chip, mut radio) = listening(US, ON);
    // A dip in the supply: the chip is back at its defaults. First while listening, then with another sync word.
    chip.borrow_mut().mode = Mode::Standby;
    assert_eq!(run(&chip, radio.check()), Ok(Health::Restarted));
    chip.borrow_mut().registers[0x0740] = 0;
    assert_eq!(run(&chip, radio.check()), Ok(Health::Restarted));
    assert_eq!(run(&chip, radio.check()), Ok(Health::Good));
    assert_eq!(chip.borrow().mode, Mode::Receive);
}

#[test]
fn errors_are_reported_and_then_repaired() {
    let (chip, mut radio) = listening(US, ON);
    chip.borrow_mut().bus_errors = 1;
    assert_eq!(run(&chip, radio.level()), Err(Error::Bus));
    assert_eq!(run(&chip, radio.level()), Ok(-115));

    chip.borrow_mut().broken_calibration = true;
    radio.off().unwrap();
    assert_eq!(run(&chip, radio.listen(US, ON)), Err(Error::Fault(1 << 5)));
    chip.borrow_mut().broken_calibration = false;
    assert_eq!(run(&chip, radio.listen(US, ON)), Ok(()));
}

/// Its value after a reset is right. The driver may not write it, so a wrong one is a fault.
#[test]
fn a_wrong_polarity_is_a_fault() {
    let (chip, mut radio) = listening(US, ON);
    let writes = |c: &Shared| c.borrow().log.iter().filter(|c| c.starts_with(&[0x0D, 0x07, 0x36])).count();
    chip.borrow_mut().registers[0x0736] = 0x09;
    assert_eq!(run(&chip, radio.listen(US, ON)), Err(Error::Fault(0)));
    // The next call begins with a reset.
    assert_eq!(run(&chip, radio.listen(US, ON)), Ok(()));
    assert_eq!((writes(&chip), chip.borrow().mode), (0, Mode::Receive));
}

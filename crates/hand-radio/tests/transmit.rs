//! Sending, against a mock chip. Only with the feature `transmit`, which only the trial at the bench has.
mod mock;

use hand_radio::airtime::RECORD_LEN;
use hand_radio::region::Refusal;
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
const EU: Link = Link { frequency_hz: 869_618_000, spreading: Spreading::Sf8, coding: Coding::Of8, ..US };
const ON: Listen = Listen::Continuous { boosted: false };
const DIPOLE: AntennaFitted = AntennaFitted::confirmed_by_owner(215);

fn listening(link: Link, how: Listen) -> (Shared, Sender) {
    let chip = Chip::new();
    let mut radio = sender(&chip);
    run(&chip, radio.listen(link, how)).unwrap();
    (chip, radio)
}

fn packet(data: &[u8]) -> Heard {
    Heard { data: data.to_vec(), rssi: 194, snr: -18, crc_ok: true, has_crc: true }
}

fn transmissions(chip: &Shared) -> usize {
    chip.borrow().log.iter().filter(|c| matches!(c[0], 0x83 | 0xD1 | 0xD2)).count()
}

/// Every public call, in a mixed order, on a radio nobody has enabled.
#[test]
fn receive_only_radio_never_transmits() {
    let chip = Chip::new();
    let mut radio = sender(&chip);
    let mut buf = [0; MAX_PACKET];
    assert!(!radio.can_transmit());
    assert_eq!(run(&chip, radio.send(b"no", 22, 0)), Err(SendError::ReceiveOnly));
    assert!(chip.borrow().log.is_empty(), "the chip was not even touched");
    let mut seed = 1u32;
    for i in 0..3000u64 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        match seed >> 28 {
            0 => drop(run(&chip, radio.listen(US, ON))),
            1 => drop(run(&chip, radio.listen(EU, Listen::DutyCycled { shortest_preamble: 32 }))),
            2 => drop(run(&chip, radio.level())),
            3 => drop(run(&chip, radio.channel_active())),
            4 => drop(run(&chip, radio.check())),
            5 => drop(radio.off()),
            6 => drop(run_for(&chip, 5000, radio.wait())),
            7 => drop(run(&chip, radio.read(&mut buf))),
            8 => drop(chip.borrow_mut().hear(packet(&[1, 2, 3]))),
            9 => chip.borrow_mut().hung = true,
            10 => chip.borrow_mut().bus_errors = 1,
            11 => assert!(radio.airtime_record(10, i).is_none()),
            12 => assert!(radio.disable_transmit().is_none()),
            _ => assert_eq!(run(&chip, radio.send(&buf[..20], 22, i)), Err(SendError::ReceiveOnly)),
        }
    }
    assert_eq!(transmissions(&chip), 0);
    assert!(chip.borrow().count(0x82) > 100 && chip.borrow().count(0x94) > 100, "the test did something");
}

#[test]
fn receive_only_again_after_disabling() {
    let (chip, mut radio) = listening(US, ON);
    radio.enable_transmit(Region::Us902, DIPOLE, Airtime::never_used());
    run(&chip, radio.send(b"one", 22, 0)).unwrap();
    assert!(radio.disable_transmit().is_some());
    assert_eq!(run(&chip, radio.send(b"two", 22, 0)), Err(SendError::ReceiveOnly));
    assert_eq!(transmissions(&chip), 1);
}

#[test]
fn power_is_cut_to_the_limit() {
    let (chip, mut radio) = listening(US, ON);
    chip.borrow_mut().transmit_us = 10_000;
    radio.enable_transmit(Region::Us902, DIPOLE, Airtime::never_used());
    // Narrow signal: 15.249, -1.25 dBm radiated, 2.15 dB antenna: -3.4, rounded down.
    let sent = run(&chip, radio.send(b"narrow", 22, 0)).unwrap();
    assert_eq!(sent.power_dbm, -4);
    // Wide signal: 15.247, 1 W, more than the chip has.
    run(&chip, radio.listen(Link { bandwidth: Bandwidth::Khz500, ..US }, ON)).unwrap();
    assert_eq!(run(&chip, radio.send(b"wide", 30, 0)).unwrap().power_dbm, 22);
    assert_eq!(run(&chip, radio.send(b"wide", 5, 0)).unwrap().power_dbm, 5);
    let chip = chip.borrow();
    let sent: Vec<_> = chip.sent.iter().map(|(_, p, d)| (*p, d.as_slice())).collect();
    assert_eq!(sent, [(-4, &b"narrow"[..]), (22, b"wide"), (5, b"wide")]);
    // Erratum 15.1: the bit is set for narrow signals and clear for 500 kHz.
    let modulation: Vec<_> = chip.log.iter().filter(|c| c.starts_with(&[0x0D, 0x08, 0x89])).map(|c| c[3] & 4).collect();
    assert_eq!(modulation, [4, 0, 0]);
    // SX1262 amplifier, and listening again.
    assert_eq!(chip.last(0x95), [0x95, 4, 7, 0, 1]);
    assert_eq!(chip.mode, Mode::Receive);
}

#[test]
fn nothing_is_sent_outside_the_region() {
    let (chip, mut radio) = listening(US, ON);
    radio.enable_transmit(Region::Eu863, DIPOLE, Airtime::never_used());
    assert_eq!(run(&chip, radio.send(b"x", 0, 0)), Err(SendError::Refused(Refusal::OutsideBand)));
    radio.enable_transmit(Region::Us902, DIPOLE, Airtime::never_used());
    run(&chip, radio.listen(EU, ON)).unwrap();
    assert_eq!(run(&chip, radio.send(b"x", 0, 0)), Err(SendError::Refused(Refusal::OutsideBand)));
    // So strong an antenna that even the weakest setting is too much.
    run(&chip, radio.listen(US, ON)).unwrap();
    radio.enable_transmit(Region::Us902, AntennaFitted::confirmed_by_owner(1000), Airtime::never_used());
    assert_eq!(run(&chip, radio.send(b"x", -9, 0)), Err(SendError::Refused(Refusal::PowerTooLow)));
    assert_eq!(run(&chip, radio.send(b"", 0, 0)), Err(SendError::Length));
    assert_eq!(run(&chip, radio.send(&[0; 256], 0, 0)), Err(SendError::Length));
    assert_eq!(transmissions(&chip), 0);
}

#[test]
fn listens_before_talking() {
    let (chip, mut radio) = listening(US, ON);
    radio.enable_transmit(Region::Us902, DIPOLE, Airtime::never_used());
    let send = |radio: &mut Sender| run(&chip, radio.send(b"x", 0, 0));

    // Another LoRa signal.
    chip.borrow_mut().channel_active.push_back(true);
    assert_eq!(send(&mut radio), Err(SendError::Busy));
    // Something loud that is not LoRa: -70 dBm.
    chip.borrow_mut().level = 140;
    assert_eq!(send(&mut radio), Err(SendError::Busy));
    chip.borrow_mut().level = 230;
    // A packet coming in is not interrupted, and stays until it is read.
    let standbys = chip.borrow().count(0x80);
    chip.borrow_mut().begin(true);
    assert_eq!(send(&mut radio), Err(SendError::Busy));
    chip.borrow_mut().hear(packet(b"in"));
    assert_eq!(send(&mut radio), Err(SendError::Busy));
    assert_eq!(chip.borrow().count(0x80), standbys);
    let mut buf = [0; MAX_PACKET];
    assert!(run(&chip, radio.read(&mut buf)).unwrap().is_some());
    // A preamble that came to nothing costs one try.
    chip.borrow_mut().begin(false);
    assert_eq!(send(&mut radio), Err(SendError::Busy));
    assert_eq!(transmissions(&chip), 0);
    assert!(send(&mut radio).is_ok());

    // The same from the sleeping cycle, at every phase.
    run(&chip, radio.listen(US, Listen::DutyCycled { shortest_preamble: 32 })).unwrap();
    for _ in 0..100 {
        assert_eq!(run_for(&chip, 1717, radio.wait()), None);
        assert!(send(&mut radio).is_ok());
        assert_eq!(chip.borrow().mode, Mode::Cycle);
    }
}

#[test]
fn transmitter_that_does_not_stop_is_reset() {
    let (chip, mut radio) = listening(US, ON);
    radio.enable_transmit(Region::Us902, DIPOLE, Airtime::never_used());
    chip.borrow_mut().never_done = true;
    assert_eq!(run(&chip, radio.send(b"x", 0, 0)), Err(SendError::Radio(Error::Hung)));
    assert_eq!((chip.borrow().mode, chip.borrow().resets), (Mode::Receive, 2));
    // Dropped in the middle: the next call resets.
    assert!(run_for(&chip, 100_000, radio.send(b"x", 0, 0)).is_none());
    assert_eq!(chip.borrow().mode, Mode::Transmit);
    run(&chip, radio.check()).unwrap();
    assert_eq!((chip.borrow().mode, chip.borrow().resets), (Mode::Receive, 3));
}

/// Send as much as the driver lets us for a day, with restarts at bad moments, and look at every hour of it.
#[test]
fn hourly_airtime_is_never_exceeded() {
    // 868.1 MHz: 1 %.
    let link = Link { frequency_hz: 868_100_000, ..EU };
    let us = link.airtime_us(100) as u64;
    let (chip, mut radio) = listening(link, ON);
    chip.borrow_mut().transmit_us = us;
    radio.enable_transmit(Region::Eu863, DIPOLE, Airtime::never_used());
    let mut stored = [0; RECORD_LEN];
    let (mut writes, mut boot, mut restarts) = (0, 0, 0u64);
    let day = 24 * 3600 * 1_000_000;
    while chip.borrow().now_us < day {
        // The clock of the driver starts at zero with every restart, as on the device.
        let now_ms = (chip.borrow().now_us - boot) / 1000;
        match run(&chip, radio.send(&[1; 100], 14, now_ms)) {
            Ok(sent) => assert_eq!(sent.airtime_us as u64, us),
            Err(SendError::Airtime(Hold::StoreFirst)) => {
                let record = radio.airtime_record(100, now_ms).unwrap();
                stored = record.bytes;
                writes += 1;
                radio.airtime_stored(&record);
            }
            Err(SendError::Airtime(Hold::Wait(ms))) => {
                assert!(ms > 0 && ms <= 65 * 60 * 1000);
                chip.borrow_mut().now_us += ms as u64 * 1000;
            }
            other => panic!("{other:?}"),
        }
        if chip.borrow().now_us > (restarts + 1) * 7 * 3600 * 1_000_000 {
            // No clock survived this restart.
            restarts += 1;
            boot = chip.borrow().now_us;
            radio.enable_transmit(Region::Eu863, DIPOLE, Airtime::restore(&stored, None, 0));
        }
    }
    let chip = chip.borrow();
    let starts: Vec<u64> = chip.sent.iter().map(|(at, ..)| *at).collect();
    let hour = 3600 * 1_000_000;
    let mut first = 0;
    for (last, at) in starts.iter().enumerate() {
        while starts[first] + hour <= *at {
            first += 1;
        }
        assert!((last - first + 1) as u64 * us <= hour / 100, "hour ending at {at}");
    }
    // The limit is also used: at least three quarters of what the law allows.
    assert!(starts.len() as u64 * us > 24 * hour / 100 * 3 / 4, "{} packets", starts.len());
    assert!(restarts == 3 && writes < 24 * 12, "{writes} writes");
}

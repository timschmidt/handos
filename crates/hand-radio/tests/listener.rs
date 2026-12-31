//! The receiver as the firmware works it, against a mock chip.
mod mock;

use hand_radio::listener::{Levels, Listener, State};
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
const STEADY: Listen = Listen::Continuous { boosted: true };
const IN_TURNS: Listen = Listen::DutyCycled { shortest_preamble: 32 };

/// With what its owner wants, as the task has it.
struct Mock {
    l: Listener<Bus, Reset, Busy, Dio1, Power, Clock>,
    on: bool,
    how: Listen,
}
impl std::ops::Deref for Mock {
    type Target = Listener<Bus, Reset, Busy, Dio1, Power, Clock>;
    fn deref(&self) -> &Self::Target {
        &self.l
    }
}
impl std::ops::DerefMut for Mock {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.l
    }
}

/// As the firmware measures: in the widest channel.
fn at(frequency_hz: u32) -> Link {
    Link { frequency_hz, bandwidth: Bandwidth::Khz500, ..US }
}

fn new(chip: &Shared) -> Mock {
    Mock { l: Listener::new(radio(chip), clock(chip), US, STEADY), on: false, how: STEADY }
}

/// The beginning of each round of the task.
fn round(chip: &Shared, m: &mut Mock) -> bool {
    let now = ms(chip);
    run(chip, m.l.switch(m.on, m.how, now))
}

fn ms(chip: &Shared) -> u64 {
    chip.borrow().now_us / 1000
}

fn on(chip: &Shared, m: &mut Mock, how: Listen) -> bool {
    (m.on, m.how) = (true, how);
    round(chip, m)
}

fn off(chip: &Shared, m: &mut Mock) -> bool {
    m.on = false;
    round(chip, m)
}

fn packet(data: &[u8]) -> Heard {
    Heard { data: data.to_vec(), rssi: 194, snr: -18, crc_ok: true, has_crc: true }
}

/// What the task does: wait, and take what came. Every packet within so many milliseconds.
fn listen(chip: &Shared, l: &mut Mock, for_ms: u64) -> Vec<Vec<u8>> {
    let (end, mut all, mut buf) = (ms(chip) + for_ms, vec![], [0; MAX_PACKET]);
    while ms(chip) < end {
        round(chip, l);
        let left = end.saturating_sub(ms(chip)) * 1000;
        if run_for(chip, left, l.wait()).is_none() {
            break;
        }
        if let Some(r) = run(chip, l.take(&mut buf)) {
            all.push(buf[..usize::from(r.len)].to_vec());
        }
    }
    all
}

/// The supply is off, and nobody has said anything to the chip.
fn untouched(chip: &Shared) -> bool {
    chip.borrow().mode == Mode::Off && chip.borrow().seen.is_empty()
}

#[test]
fn off_until_somebody_wants_it() {
    let chip = Chip::new();
    let mut l = new(&chip);
    assert_eq!(listen(&chip, &mut l, 5000), [[0u8; 0]; 0]);
    assert!(!off(&chip, &mut l) && untouched(&chip));
    let report = l.report(0);
    assert_eq!((report.state, report.chip, report.ms), (State::Off, (0, 0), 0));
    run(&chip, l.check());
    assert!(untouched(&chip), "neither a report nor a check wakes it");

    assert!(on(&chip, &mut l, STEADY));
    assert!(!on(&chip, &mut l, STEADY));
    assert_eq!((l.state(), chip.borrow().mode), (State::Listening, Mode::Receive));
    let heard = chip.borrow_mut().hear(packet(b"one"));
    assert!(heard);
    assert_eq!(listen(&chip, &mut l, 1000), [b"one"]);
    assert!(off(&chip, &mut l));
    assert_eq!((l.state(), chip.borrow().mode), (State::Off, Mode::Off));
}

#[test]
fn counts_packets_and_time() {
    let chip = Chip::new();
    let mut l = new(&chip);
    on(&chip, &mut l, STEADY);
    chip.borrow_mut().hear(packet(b"a"));
    listen(&chip, &mut l, 2000);
    chip.borrow_mut().hear(Heard { crc_ok: false, ..packet(b"b") });
    assert!(listen(&chip, &mut l, 3000).is_empty(), "damaged");
    off(&chip, &mut l);
    // Off does not count.
    listen(&chip, &mut l, 60_000);
    chip.borrow_mut().now_us += 60_000_000;
    on(&chip, &mut l, IN_TURNS);
    listen(&chip, &mut l, 5000);
    run(&chip, l.check());
    let now = ms(&chip);
    let r = l.report(now);
    assert_eq!((r.counts.received, r.counts.damaged, r.false_alarms, r.refused), (1, 1, 0, (0, 0)));
    assert!(r.ms.abs_diff(10_000) < 200 && r.in_turns, "{r:?}");
    // Status: listening. The oscillator's mark comes with the turns.
    assert_eq!(r.chip, (0x50, 0x20));
}

/// The bus is shared: before each transfer the display or the card may have it for two milliseconds, and the chip may
/// fall asleep meanwhile.
#[test]
fn a_busy_bus_loses_no_packet() {
    for how in [STEADY, IN_TURNS] {
        let chip = Chip::new();
        chip.borrow_mut().others_us = 2000;
        let mut l = new(&chip);
        assert!(on(&chip, &mut l, how));
        for i in 0..500u32 {
            listen(&chip, &mut l, u64::from(i % 97));
            let heard = chip.borrow_mut().hear(packet(&i.to_le_bytes()));
            assert!(heard, "{how:?} {i}");
            assert_eq!(listen(&chip, &mut l, 40), [i.to_le_bytes()], "{how:?}");
            let now = ms(&chip);
            match i % 50 {
                7 => run(&chip, l.check()),
                9 => _ = l.report(now),
                _ => {}
            }
        }
        let now = ms(&chip);
        let r = l.report(now);
        assert_eq!((r.counts.received, r.state, r.refused), (500, State::Listening, (0, 0)));
        assert_eq!(r.counts.starts, 1, "{how:?}");
    }
}

#[test]
fn gives_up_on_a_chip_that_stays_busy() {
    let chip = Chip::new();
    chip.borrow_mut().dead = true;
    let mut l = new(&chip);
    assert!(on(&chip, &mut l, STEADY));
    assert_eq!(l.state(), State::GivenUp(Error::Hung));
    assert!(ms(&chip) < 500, "{} ms", ms(&chip));
    assert!(chip.borrow().seen.is_empty(), "nobody spoke to a busy chip, so nobody held the bus");
    assert_eq!(chip.borrow().mode, Mode::Off);
    // It is left alone, whatever is asked, until it is switched off and on.
    assert!(!on(&chip, &mut l, STEADY) && !on(&chip, &mut l, IN_TURNS));
    assert!(listen(&chip, &mut l, 600_000).is_empty());
    run(&chip, l.check());
    assert!(chip.borrow().seen.is_empty());
    chip.borrow_mut().dead = false;
    assert!(off(&chip, &mut l));
    assert!(on(&chip, &mut l, STEADY));
    assert_eq!(l.state(), State::Listening);
}

#[test]
fn gives_up_on_a_line_that_stays_high() {
    let chip = Chip::new();
    let mut l = new(&chip);
    on(&chip, &mut l, STEADY);
    chip.borrow_mut().stuck = true;
    let start = ms(&chip);
    while l.state() == State::Listening && ms(&chip) < 60_000 {
        assert!(listen(&chip, &mut l, 100).is_empty());
    }
    assert_eq!(l.state(), State::GivenUp(Error::Fault(0)));
    let took = ms(&chip) - start;
    // Not in a tight loop, and not for long.
    assert!((500..5000).contains(&took), "{took} ms");
    assert_eq!(chip.borrow().mode, Mode::Off);
}

#[test]
fn one_fault_is_mended_and_many_are_not() {
    let chip = Chip::new();
    let mut l = new(&chip);
    on(&chip, &mut l, STEADY);
    for _ in 0..10 {
        // A dip of the supply, with a good minute after it.
        chip.borrow_mut().mode = Mode::Standby;
        for _ in 0..2 {
            run(&chip, l.check());
            round(&chip, &mut l);
        }
        assert_eq!((l.state(), chip.borrow().mode), (State::Listening, Mode::Receive));
    }
    for i in 1..=3 {
        chip.borrow_mut().mode = Mode::Standby;
        run(&chip, l.check());
        round(&chip, &mut l);
        assert_eq!(l.state() == State::Listening, i < 3);
    }
    assert_eq!(chip.borrow().mode, Mode::Off);
}

/// Questions only, and the supply is off again.
#[test]
fn the_first_look_asks_and_changes_nothing() {
    let chip = Chip::new();
    let mut l = new(&chip);
    let look = run(&chip, l.look(0)).unwrap();
    assert_eq!((look.status, look.errors, look.sync_word), (0x20, 0x20, 0x1424));
    assert_eq!((look.iq_polarity, look.gain, &look.version), (0x0D, 0x94, b"SX1261 V2D 2D02\0"));
    let seen = |c: &Shared| c.borrow().seen.clone();
    assert!(seen(&chip).iter().all(|c| [0xC0, 0x17, 0x1D].contains(c)), "{:02x?}", seen(&chip));
    assert_eq!((chip.borrow().log.len(), chip.borrow().mode, l.state()), (0, Mode::Off, State::Off));

    // A radio that was on goes on.
    on(&chip, &mut l, STEADY);
    let now = ms(&chip);
    run(&chip, l.look(now)).unwrap();
    round(&chip, &mut l);
    assert_eq!((l.state(), chip.borrow().mode), (State::Listening, Mode::Receive));
    let heard = chip.borrow_mut().hear(packet(b"on"));
    assert!(heard);
    assert_eq!(listen(&chip, &mut l, 100), [b"on"]);
    // Nobody at home.
    let chip = Chip::new();
    chip.borrow_mut().bus_errors = 100;
    assert_eq!(run(&chip, new(&chip).look(0)), Err(Error::Bus));
    assert_eq!(chip.borrow().mode, Mode::Off);
}

#[test]
fn levels_of_other_frequencies() {
    for was_on in [false, true] {
        let chip = Chip::new();
        let mut l = new(&chip);
        if was_on {
            on(&chip, &mut l, IN_TURNS);
        }
        let start = ms(&chip);
        for hz in [433_920_000, 482_000_000, 880_000_000, 915_000_000] {
            chip.borrow_mut().level = 200;
            let now = ms(&chip);
            assert_eq!(run(&chip, l.levels(at(hz), STEADY, now)), Ok(Levels { least: -100, middle: -100, most: -100 }));
            let steps = ((u64::from(hz) << 25) / 32_000_000) as u32;
            assert_eq!(chip.borrow().last(0x86)[1..], steps.to_be_bytes());
            assert_eq!(chip.borrow().last(0x8B)[2], 6, "500 kHz");
        }
        // The chip cannot go there, and says so without harm to the rest.
        let now = ms(&chip);
        assert_eq!(run(&chip, l.levels(at(100_000_000), STEADY, now)), Err(Error::Frequency));
        round(&chip, &mut l);
        let mode = if was_on { Mode::Cycle } else { Mode::Off };
        assert_eq!(chip.borrow().mode, mode);
        if was_on {
            assert_eq!(chip.borrow().last(0x86), [0x86, 0x38, 0xE8, 0x66, 0x66]);
            assert_eq!(chip.borrow().last(0x8B)[2], 3);
        }
        let now = ms(&chip);
        // That was no time of listening to the mesh.
        assert!(l.report(now).ms < 100 && now - start > 200);
    }
}

/// What the bench unit did: it gave up after three minutes, and once more had an error of the turns while it already
/// listened without breaks.
#[test]
fn turns_go_on_and_leave_nothing_behind() {
    let chip = Chip::new();
    let mut l = new(&chip);
    on(&chip, &mut l, IN_TURNS);
    let report = |l: &mut Mock| {
        run(&chip, l.check());
        l.report(ms(&chip))
    };
    for _ in 0..10 {
        assert!(listen(&chip, &mut l, 60_000).is_empty());
        let r = report(&mut l);
        assert_eq!((r.state, r.in_turns, r.counts.starts, r.chip), (State::Listening, true, 1, (0x50, 0x20)));
    }
    on(&chip, &mut l, STEADY);
    let r = report(&mut l);
    assert_eq!((r.state, r.in_turns, r.counts.starts, r.chip), (State::Listening, false, 1, (0x50, 0)));
    assert!(r.ms >= 600_000);
}

#[test]
fn faults_of_one_way_do_not_count_against_the_other() {
    let chip = Chip::new();
    let mut l = new(&chip);
    chip.borrow_mut().sleepless = true;
    on(&chip, &mut l, IN_TURNS);
    let fault = |l: &mut Mock, how| {
        chip.borrow_mut().mode = Mode::Standby;
        run(&chip, l.check());
        on(&chip, l, how);
        l.state() == State::Listening
    };
    assert!(fault(&mut l, IN_TURNS) && fault(&mut l, STEADY), "two of the turns");
    assert!(fault(&mut l, STEADY) && fault(&mut l, STEADY), "two of the other");
    assert!(!fault(&mut l, STEADY));
}

/// No levels of a chip that sleeps, or does not take turns.
#[test]
fn levels_in_turns_are_from_listening_windows() {
    let chip = Chip::new();
    let mut l = new(&chip);
    chip.borrow_mut().sleepless = true;
    assert_eq!(run(&chip, l.levels(US, IN_TURNS, 0)), Err(Error::Fault(0)));
    chip.borrow_mut().sleepless = false;
    round(&chip, &mut l);
    chip.borrow_mut().others_us = 9000;
    assert!(run(&chip, l.levels(US, IN_TURNS, 0)).is_err());
}

/// The chip gives halves of a decibel; we round towards zero.
#[test]
fn least_middle_and_most_of_all_levels() {
    let mut seed = 3u32;
    for i in 0..50 {
        let how = [STEADY, IN_TURNS][i % 2];
        let chip = Chip::new();
        let mut l = new(&chip);
        let raw: Vec<u8> = (0..listener::LEVELS)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            })
            .collect();
        chip.borrow_mut().levels = raw.iter().copied().collect();
        let mut sorted: Vec<i16> = raw.iter().map(|r| -i16::from(*r) / 2).collect();
        sorted.sort();
        let want = Levels { least: sorted[0], middle: sorted[listener::LEVELS / 2], most: sorted[63] };
        assert_eq!(run(&chip, l.levels(Link { frequency_hz: 915_000_000, ..US }, how, 0)), Ok(want));
        assert!(chip.borrow().levels.is_empty());
    }
}

/// Whatever happens in whatever order: nothing that sends reaches the chip, and the lock never had to step in.
#[test]
fn nothing_ever_sends() {
    let chip = Chip::new();
    chip.borrow_mut().others_us = 1500;
    let mut l = new(&chip);
    let mut buf = [0; MAX_PACKET];
    let mut seed = 7u32;
    for i in 0..5000u32 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let now = ms(&chip);
        match seed >> 28 {
            0 => _ = on(&chip, &mut l, STEADY),
            1 | 2 => _ = on(&chip, &mut l, IN_TURNS),
            3 => _ = off(&chip, &mut l),
            4 => run(&chip, l.check()),
            5 => _ = run(&chip, l.look(now)),
            6 => {
                _ = run(&chip, l.levels(at(150_000_000 + seed % 810_000_000), STEADY, now));
                round(&chip, &mut l);
            }
            7 => chip.borrow_mut().hung = true,
            8 => chip.borrow_mut().bus_errors = seed >> 8 & 3,
            9 => chip.borrow_mut().broken_calibration = seed & 0x100 != 0,
            10 => _ = chip.borrow_mut().hear(packet(&i.to_le_bytes())),
            11 => _ = l.report(now),
            12 => _ = run(&chip, l.take(&mut buf)),
            _ => _ = listen(&chip, &mut l, 30),
        }
    }
    let now = ms(&chip);
    assert_eq!(l.report(now).refused, (0, 0));
    let chip = chip.borrow();
    for op in [0x83, 0xD1, 0xD2, 0xC5, 0x88, 0x0E, 0x8E, 0x95] {
        assert!(!chip.seen.contains(&op), "{op:#04x}");
    }
    assert!(chip.sent.is_empty() && chip.seen.len() > 10_000, "{}", chip.seen.len());
}

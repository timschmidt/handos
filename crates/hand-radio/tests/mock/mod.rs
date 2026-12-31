//! A stand-in for the SX1262 that behaves as the data sheet says, on a clock that only runs while the driver waits.
//!
//! It is strict: a command sent while BUSY is high, or one that is not allowed in the current mode, fails the test.

#![allow(dead_code, reason = "one copy for several files with tests, and none of them uses all of it")]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::convert::Infallible;
use std::future::{Future, poll_fn};
use std::pin::pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use embedded_hal::digital::{ErrorType, InputPin, OutputPin};
use embedded_hal_async::delay::DelayNs;
use embedded_hal_async::digital::Wait;
use embedded_hal_async::spi::{self, Operation, SpiDevice};
use hand_radio::{ListenOnly, Pins, Radio, T_DECK_PRO};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off,
    Standby,
    Receive,
    Cycle,
    Transmit,
    Detect,
}

#[derive(Clone, Debug)]
pub struct Heard {
    pub data: Vec<u8>,
    pub rssi: u8,
    pub snr: i8,
    pub crc_ok: bool,
    pub has_crc: bool,
}

pub struct Chip {
    pub now_us: u64,
    alarms: Vec<u64>,
    pub mode: Mode,
    reset_low: bool,
    busy_until: u64,
    done_at: Option<u64>,
    irq: u16,
    waking: u16,
    pub registers: Vec<u8>,
    buffer: [u8; 256],
    packet: Option<Heard>,
    tcxo: bool,
    calibrated: bool,
    pub errors: u16,
    /// Commands in order, without the ones that only ask.
    pub log: Vec<Vec<u8>>,
    /// What went out, with the power it was sent at.
    pub sent: Vec<(u64, i8, Vec<u8>)>,
    length: u8,
    power: i8,
    pub cycle_us: (u64, u64),
    cycle_start: u64,

    /// What it marks as failed whenever it wakes from the sleep of the cycle.
    pub wake_errors: u16,
    /// It takes the command for the cycle, and does not sleep.
    pub sleepless: bool,
    // What the test arranges.
    pub channel_active: VecDeque<bool>,
    pub level: u8,
    /// Before that one, these in turn.
    pub levels: VecDeque<u8>,
    pub transmit_us: u64,
    pub never_done: bool,
    /// BUSY stays high until a reset, or until the supply was off if `deep` is set.
    pub hung: bool,
    pub deep: bool,
    /// BUSY stays high whatever is done.
    pub dead: bool,
    pub bus_errors: u32,
    /// Display and card have the bus for up to so long before we get it.
    pub others_us: u64,
    /// Before that: exactly so long, once each.
    pub holds_us: VecDeque<u64>,
    /// DIO1 is high whatever the chip does.
    pub stuck: bool,
    /// Commands of all kinds that were seen, also those that only ask.
    pub seen: Vec<u8>,
    pub broken_calibration: bool,
    pub resets: u32,
    pub power_cycles: u32,
}

impl Chip {
    pub fn new() -> Rc<RefCell<Self>> {
        Rc::new(RefCell::new(Self {
            now_us: 0,
            alarms: vec![],
            mode: Mode::Off,
            reset_low: false,
            busy_until: 0,
            done_at: None,
            irq: 0,
            waking: 0,
            registers: vec![0; 0x1000],
            buffer: [0; 256],
            packet: None,
            tcxo: false,
            calibrated: false,
            errors: 0,
            log: vec![],
            sent: vec![],
            length: 0,
            power: 0,
            cycle_us: (0, 0),
            cycle_start: 0,
            // As the bench unit does, with an oscillator that the chip feeds.
            wake_errors: 1 << 5,
            sleepless: false,
            channel_active: VecDeque::new(),
            level: 230,
            levels: VecDeque::new(),
            transmit_us: 50_000,
            never_done: false,
            hung: false,
            deep: false,
            dead: false,
            bus_errors: 0,
            others_us: 0,
            holds_us: VecDeque::new(),
            stuck: false,
            seen: vec![],
            broken_calibration: false,
            resets: 0,
            power_cycles: 0,
        }))
    }

    fn restart(&mut self) {
        self.mode = Mode::Standby;
        self.busy_until = self.now_us + 3500;
        self.done_at = None;
        self.irq = 0;
        self.waking = 0;
        self.registers.fill(0);
        self.registers[0x0740] = 0x14;
        self.registers[0x0741] = 0x24;
        self.registers[0x0736] = 0x0D;
        self.registers[0x0889] = 0x01;
        self.registers[0x08D8] = 0xC8;
        self.registers[0x08AC] = 0x94;
        self.registers[0x0320..0x032F].copy_from_slice(b"SX1261 V2D 2D02");
        self.packet = None;
        self.tcxo = false;
        self.calibrated = false;
        // The oscillator has no supply yet (data sheet 13.3.6).
        self.errors = 1 << 5;
        if !self.deep {
            self.hung = false;
        }
    }

    fn settle(&mut self) {
        let (listen, sleep) = self.cycle_us;
        if self.mode == Mode::Cycle && !self.sleepless && self.now_us - self.cycle_start >= listen + sleep {
            self.errors |= self.wake_errors;
        }
        if let Some(at) = self.done_at
            && at <= self.now_us
        {
            self.done_at = None;
            match self.mode {
                Mode::Transmit => self.irq |= 1,
                Mode::Detect => {
                    self.irq |= 1 << 7;
                    if self.channel_active.pop_front().unwrap_or(false) {
                        self.irq |= 1 << 8;
                    }
                }
                _ => unreachable!(),
            }
            self.mode = Mode::Standby;
        }
    }

    pub fn sleeping(&self) -> bool {
        let (listen, sleep) = self.cycle_us;
        self.mode == Mode::Cycle && !self.sleepless && (self.now_us - self.cycle_start) % (listen + sleep) >= listen
    }

    fn busy(&self) -> bool {
        self.dead
            || self.hung
            || self.mode == Mode::Off
            || self.reset_low
            || self.now_us < self.busy_until
            || self.sleeping()
    }

    /// Put a packet on the air. Returns whether the chip was able to hear it.
    pub fn hear(&mut self, packet: Heard) -> bool {
        self.settle();
        if !matches!(self.mode, Mode::Receive | Mode::Cycle) {
            return false;
        }
        self.irq |= 1 << 1 | 1 << 2 | 1 << 4;
        if !packet.crc_ok {
            self.irq |= 1 << 6;
        }
        self.registers[0x076B] = (packet.has_crc as u8) << 4;
        // Anywhere in the buffer, wrapping around.
        for (i, b) in packet.data.iter().enumerate() {
            self.buffer[(200 + i) % 256] = *b;
        }
        self.packet = Some(packet);
        if self.mode == Mode::Cycle {
            self.mode = Mode::Standby;
        }
        true
    }

    /// The first part of a packet: preamble, and the header if `header`.
    pub fn begin(&mut self, header: bool) {
        self.irq |= 1 << 2 | (header as u16) << 4;
    }

    fn status(&self) -> u8 {
        (match self.mode {
            Mode::Off => 0,
            Mode::Standby | Mode::Detect => 2,
            Mode::Receive | Mode::Cycle => 5,
            Mode::Transmit => 6,
        }) << 4
    }

    fn command(&mut self, sent: &[u8], answer_len: usize) -> Vec<u8> {
        self.settle();
        if self.sleeping() {
            // The chip select wakes it. The command itself is lost.
            self.mode = Mode::Standby;
            self.busy_until = self.now_us + 340;
            self.errors |= self.wake_errors;
            return vec![0xFF; answer_len];
        }
        if self.hung && sent == [0xC0, 0] {
            // The driver may knock without looking when the chip could be asleep.
            return vec![];
        }
        assert!(!self.busy(), "command {sent:02X?} while busy");
        // GetStatus is the wake-up call, everything else that reads is not logged either.
        let mut answer = match sent[0] {
            0xC0 => vec![self.status()],
            0x12 => vec![self.status(), (self.irq >> 8) as u8, self.irq as u8],
            0x13 => vec![self.packet.as_ref().map_or(0, |p| p.data.len() as u8), 200],
            0x14 => self.packet.as_ref().map_or(vec![0; 3], |p| vec![p.rssi, p.snr as u8, p.rssi]),
            0x15 => {
                assert!(matches!(self.mode, Mode::Receive | Mode::Cycle), "level outside of receiving");
                vec![self.levels.pop_front().unwrap_or(self.level)]
            }
            0x17 => self.errors.to_be_bytes().to_vec(),
            0x1D => {
                let at = u16::from_be_bytes([sent[1], sent[2]]) as usize;
                self.registers[at..at + answer_len].to_vec()
            }
            0x1E => (0..answer_len).map(|i| self.buffer[(sent[1] as usize + i) % 256]).collect(),
            _ => {
                assert_eq!(answer_len, 0, "command {sent:02X?} has no answer");
                self.act(sent);
                vec![]
            }
        };
        answer.resize(answer_len, 0);
        answer
    }

    fn act(&mut self, sent: &[u8]) {
        self.log.push(sent.to_vec());
        let time = |b: &[u8]| (b[0] as u64) << 16 | (b[1] as u64) << 8 | b[2] as u64;
        let standby = self.mode == Mode::Standby;
        match sent[0] {
            0x80 => {
                self.mode = Mode::Standby;
                self.done_at = None;
            }
            0x02 => self.irq &= !u16::from_be_bytes([sent[1], sent[2]]),
            0x07 => self.errors = 0,
            0x08 => self.waking = u16::from_be_bytes([sent[3], sent[4]]),
            0x0D => {
                let at = u16::from_be_bytes([sent[1], sent[2]]) as usize;
                self.registers[at..at + sent.len() - 3].copy_from_slice(&sent[3..]);
            }
            0x0E => {
                assert_eq!(sent[1], 0);
                self.buffer[..sent.len() - 2].copy_from_slice(&sent[2..]);
            }
            0x97 => self.tcxo = true,
            0x89 => {
                assert!(standby && self.tcxo, "calibration needs the oscillator");
                self.calibrated = true;
                self.busy_until = self.now_us + 3500;
                if self.broken_calibration {
                    self.errors = 1 << 5;
                }
            }
            0x8C => self.length = sent[4],
            0x8E => self.power = sent[1] as i8,
            0x82 => {
                assert!(standby && self.calibrated);
                assert_eq!(sent[1..], [0xFF; 3], "continuous");
                self.mode = Mode::Receive;
            }
            0x94 => {
                assert!(standby && self.calibrated);
                self.cycle_us = (time(&sent[1..4]) * 125 / 8, time(&sent[4..7]) * 125 / 8);
                self.cycle_start = self.now_us;
                self.mode = Mode::Cycle;
            }
            0xC5 => {
                assert!(standby && self.calibrated);
                self.mode = Mode::Detect;
                self.done_at = Some(self.now_us + 10_000);
            }
            0x83 => {
                assert!(standby && self.calibrated);
                assert_ne!(time(&sent[1..4]), 0, "a transmission must end by itself");
                assert!(time(&sent[1..4]) * 125 / 8 >= self.transmit_us, "ended too early");
                assert_eq!(self.registers[0x08D8] & 0x1E, 0x1E, "erratum 15.2");
                self.mode = Mode::Transmit;
                self.done_at = (!self.never_done).then_some(self.now_us + self.transmit_us);
                let data = self.buffer[..self.length as usize].to_vec();
                self.sent.push((self.now_us, self.power, data));
            }
            0x86 | 0x88 | 0x8A | 0x8B | 0x8F | 0x93 | 0x95 | 0x96 | 0x98 | 0x9D => assert!(standby),
            other => panic!("unknown command {other:02X}"),
        }
    }

    pub fn count(&self, opcode: u8) -> usize {
        self.log.iter().filter(|c| c[0] == opcode).count()
    }

    pub fn last(&self, opcode: u8) -> &[u8] {
        self.log.iter().rfind(|c| c[0] == opcode).expect("command was sent")
    }
}

pub type Shared = Rc<RefCell<Chip>>;

pub struct Bus(Shared);
pub struct Reset(Shared);
pub struct Busy(Shared);
pub struct Dio1(Shared);
pub struct Power(Shared);
pub struct Clock(Shared);

#[derive(Debug)]
pub struct Broken;
impl spi::Error for Broken {
    fn kind(&self) -> spi::ErrorKind {
        spi::ErrorKind::Other
    }
}
impl spi::ErrorType for Bus {
    type Error = Broken;
}
impl SpiDevice for Bus {
    async fn transaction(&mut self, operations: &mut [Operation<'_, u8>]) -> Result<(), Broken> {
        let mut chip = self.0.borrow_mut();
        if chip.bus_errors > 0 {
            chip.bus_errors -= 1;
            return Err(Broken);
        }
        if let Some(us) = chip.holds_us.pop_front() {
            chip.now_us += us;
        } else if chip.others_us > 0 {
            // Any length up to that, the same with every run.
            chip.now_us += chip.now_us.wrapping_mul(0x9E37_79B9).wrapping_add(12_345) % chip.others_us;
        }
        let mut sent = vec![];
        let mut answer_len = 0;
        for o in operations.iter() {
            match o {
                Operation::Write(b) => {
                    assert_eq!(answer_len, 0, "writing after reading");
                    sent.extend_from_slice(b);
                }
                Operation::Read(b) => answer_len += b.len(),
                _ => panic!("unexpected operation"),
            }
        }
        chip.seen.push(sent[0]);
        let mut answer = chip.command(&sent, answer_len).into_iter();
        for o in operations.iter_mut() {
            if let Operation::Read(b) = o {
                b.fill_with(|| answer.next().unwrap());
            }
        }
        // Longer than any real transfer at 8 MHz would be a mistake in the test, not in the chip.
        chip.now_us += (sent.len() + answer_len) as u64;
        Ok(())
    }
}

macro_rules! pins {
    ($($name:ident)*) => { $(impl ErrorType for $name { type Error = Infallible; })* };
}
pins!(Reset Busy Dio1 Power);

impl OutputPin for Reset {
    fn set_low(&mut self) -> Result<(), Infallible> {
        self.0.borrow_mut().reset_low = true;
        Ok(())
    }
    fn set_high(&mut self) -> Result<(), Infallible> {
        let mut chip = self.0.borrow_mut();
        if chip.reset_low && chip.mode != Mode::Off {
            chip.resets += 1;
            chip.restart();
        }
        chip.reset_low = false;
        Ok(())
    }
}
impl OutputPin for Power {
    fn set_low(&mut self) -> Result<(), Infallible> {
        let mut chip = self.0.borrow_mut();
        chip.mode = Mode::Off;
        (chip.hung, chip.deep) = (false, false);
        chip.power_cycles += 1;
        Ok(())
    }
    fn set_high(&mut self) -> Result<(), Infallible> {
        let mut chip = self.0.borrow_mut();
        if chip.mode == Mode::Off {
            chip.restart();
        }
        Ok(())
    }
}
impl InputPin for Busy {
    fn is_high(&mut self) -> Result<bool, Infallible> {
        let mut chip = self.0.borrow_mut();
        chip.settle();
        Ok(chip.busy())
    }
    fn is_low(&mut self) -> Result<bool, Infallible> {
        self.is_high().map(|b| !b)
    }
}

async fn until(chip: &Shared, mut done: impl FnMut(&mut Chip) -> bool) {
    poll_fn(|_| {
        let mut chip = chip.borrow_mut();
        chip.settle();
        if done(&mut chip) {
            return Poll::Ready(());
        }
        // Wake at everything the chip will do by itself.
        let now = chip.now_us;
        let mut events: Vec<u64> = chip.done_at.into_iter().chain([chip.busy_until]).collect();
        if chip.mode == Mode::Cycle {
            let (listen, sleep) = chip.cycle_us;
            let phase = (now - chip.cycle_start) % (listen + sleep);
            events.push(now + if phase < listen { listen - phase } else { listen + sleep - phase });
        }
        chip.alarms.extend(events.into_iter().filter(|t| *t > now));
        Poll::Pending
    })
    .await
}

impl Wait for Busy {
    async fn wait_for_low(&mut self) -> Result<(), Infallible> {
        until(&self.0, |c| !c.busy()).await;
        Ok(())
    }
    async fn wait_for_high(&mut self) -> Result<(), Infallible> {
        until(&self.0, |c| c.busy()).await;
        Ok(())
    }
    async fn wait_for_rising_edge(&mut self) -> Result<(), Infallible> {
        unimplemented!()
    }
    async fn wait_for_falling_edge(&mut self) -> Result<(), Infallible> {
        unimplemented!()
    }
    async fn wait_for_any_edge(&mut self) -> Result<(), Infallible> {
        unimplemented!()
    }
}
impl Wait for Dio1 {
    async fn wait_for_high(&mut self) -> Result<(), Infallible> {
        until(&self.0, |c| c.stuck || c.irq & c.waking != 0).await;
        Ok(())
    }
    async fn wait_for_low(&mut self) -> Result<(), Infallible> {
        unimplemented!()
    }
    async fn wait_for_rising_edge(&mut self) -> Result<(), Infallible> {
        unimplemented!()
    }
    async fn wait_for_falling_edge(&mut self) -> Result<(), Infallible> {
        unimplemented!()
    }
    async fn wait_for_any_edge(&mut self) -> Result<(), Infallible> {
        unimplemented!()
    }
}
impl DelayNs for Clock {
    async fn delay_ns(&mut self, ns: u32) {
        let mut end = None;
        poll_fn(|_| {
            let mut chip = self.0.borrow_mut();
            let end = *end.get_or_insert(chip.now_us + ns.div_ceil(1000) as u64);
            if chip.now_us >= end {
                return Poll::Ready(());
            }
            chip.alarms.push(end);
            Poll::Pending
        })
        .await
    }
    async fn delay_us(&mut self, us: u32) {
        for _ in 0..us / 1_000_000 {
            self.delay_ns(1_000_000_000).await;
        }
        self.delay_ns(us % 1_000_000 * 1000).await;
    }
}

pub type MockRadio = Radio<ListenOnly<Bus>, Reset, Busy, Dio1, Power, Clock>;

fn pins(chip: &Shared) -> Pins<Reset, Busy, Dio1, Power> {
    Pins { reset: Reset(chip.clone()), busy: Busy(chip.clone()), dio1: Dio1(chip.clone()), power: Power(chip.clone()) }
}

/// As the firmware has it.
pub fn radio(chip: &Shared) -> MockRadio {
    Radio::receiver(Bus(chip.clone()), pins(chip), Clock(chip.clone()), T_DECK_PRO)
}

pub fn clock(chip: &Shared) -> Clock {
    Clock(chip.clone())
}

pub fn bus(chip: &Shared) -> Bus {
    Bus(chip.clone())
}

#[cfg(feature = "transmit")]
pub type Sender = Radio<Bus, Reset, Busy, Dio1, Power, Clock>;

#[cfg(feature = "transmit")]
pub fn sender(chip: &Shared) -> Sender {
    Radio::new(Bus(chip.clone()), pins(chip), Clock(chip.clone()), T_DECK_PRO)
}

/// Run to the end. The clock jumps to the next thing that happens; if nothing ever would, the test fails.
pub fn run<T>(chip: &Shared, future: impl Future<Output = T>) -> T {
    run_for(chip, u64::MAX, future).expect("finished")
}

/// Run for at most this long, then drop the future.
pub fn run_for<T>(chip: &Shared, us: u64, future: impl Future<Output = T>) -> Option<T> {
    let end = chip.borrow().now_us.saturating_add(us);
    let mut future = pin!(future);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        chip.borrow_mut().alarms.clear();
        if let Poll::Ready(value) = future.as_mut().poll(&mut cx) {
            return Some(value);
        }
        let mut chip = chip.borrow_mut();
        let next = chip.alarms.iter().copied().min().unwrap_or(u64::MAX).min(end);
        assert_ne!(next, u64::MAX, "waits for ever");
        chip.now_us = chip.now_us.max(next);
        if next == end {
            return None;
        }
    }
}

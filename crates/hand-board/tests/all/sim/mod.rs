//! One simulated I2C bus with a clock of its own, on which models of all chips of the board sit, and which fails when
//! told to. The models follow the data sheets, not the drivers: they know nothing of what the drivers expect.
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::future::pending;
use std::rc::Rc;

use embedded_hal::digital::{ErrorType as PinErrorType, OutputPin};
use embedded_hal_async::delay::DelayNs;
use embedded_hal_async::i2c::{ErrorKind, ErrorType, I2c, NoAcknowledgeSource, Operation};

mod charger;
mod gauge;
mod haptics;
mod keyboard;
mod motion;
mod touch;

pub use charger::Bq25896;
pub use gauge::Bq27220;
pub use haptics::Drv2605;
pub use keyboard::Tca8418;
pub use motion::Bhi260;
pub use touch::{Hynitron, Kind};

/// The time of the simulation in microseconds. Only transfers and waiting take time.
#[derive(Clone, Default)]
pub struct Time(Rc<Cell<u64>>);

impl Time {
    pub fn us(&self) -> u64 {
        self.0.get()
    }
    pub fn ms(&self) -> u64 {
        self.us() / 1000
    }
    pub fn pass_ms(&self, ms: u64) {
        self.0.set(self.us() + ms * 1000);
    }
}

impl DelayNs for Time {
    async fn delay_ns(&mut self, ns: u32) {
        self.0.set(self.us() + u64::from(ns).div_ceil(1000));
    }
}

/// A chip on the bus. A false answer is "not acknowledged".
pub trait Chip {
    fn write(&mut self, now_us: u64, data: &[u8]) -> bool;
    fn read(&mut self, now_us: u64, data: &mut [u8]) -> bool;
    /// A power dip: back to the state after power-on.
    fn reset(&mut self);
    /// Whether it listens to this address now.
    fn answers(&self, _now_us: u64, address: u8, own: u8) -> bool {
        address == own
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fault {
    NoAnswer,
    /// The clock line stays low until the driver gives up.
    Stretched,
    /// One byte of what is read arrives changed.
    Wrong {
        byte: usize,
        mask: u8,
    },
    /// The chip loses its supply for a moment just before this transfer.
    Reset,
}

/// An address and the chip there.
type Place = (u8, Rc<RefCell<dyn Chip>>);
type Plan = Box<dyn FnMut(u8, u64) -> Option<Fault>>;

#[derive(Clone, Default)]
pub struct Bus {
    pub time: Time,
    chips: Rc<RefCell<Vec<Place>>>,
    plan: Rc<RefCell<Option<Plan>>>,
    counts: Rc<RefCell<BTreeMap<u8, u64>>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoAnswer;

impl embedded_hal_async::i2c::Error for NoAnswer {
    fn kind(&self) -> ErrorKind {
        ErrorKind::NoAcknowledge(NoAcknowledgeSource::Unknown)
    }
}

impl Bus {
    pub fn attach<C: Chip + 'static>(&self, address: u8, chip: C) -> Rc<RefCell<C>> {
        let chip = Rc::new(RefCell::new(chip));
        self.chips.borrow_mut().push((address, chip.clone()));
        chip
    }

    /// Asks `plan` before each transfer whether it fails, with the address and the number of transfers to that address
    /// so far.
    pub fn fail(&self, plan: impl FnMut(u8, u64) -> Option<Fault> + 'static) {
        self.counts.borrow_mut().clear();
        *self.plan.borrow_mut() = Some(Box::new(plan));
    }

    /// Lets the transfer with this number, counted from now, fail.
    pub fn fail_at(&self, number: u64, fault: Fault) {
        self.fail(move |_, n| (n == number).then_some(fault));
    }

    pub fn work(&self) {
        *self.plan.borrow_mut() = None;
        self.counts.borrow_mut().clear();
    }

    /// Transfers to this address since [`Bus::fail`] or [`Bus::work`].
    pub fn transfers(&self, address: u8) -> u64 {
        self.counts.borrow().get(&address).copied().unwrap_or(0)
    }
}

impl ErrorType for Bus {
    type Error = NoAnswer;
}

impl I2c for Bus {
    async fn transaction(&mut self, address: u8, operations: &mut [Operation<'_>]) -> Result<(), NoAnswer> {
        let number = {
            let mut counts = self.counts.borrow_mut();
            let count = counts.entry(address).or_default();
            *count += 1;
            *count - 1
        };
        let fault = self.plan.borrow_mut().as_mut().and_then(|plan| plan(address, number));
        match fault {
            Some(Fault::NoAnswer) => return Err(NoAnswer),
            Some(Fault::Stretched) => pending().await,
            _ => {}
        }
        let now = self.time.us();
        let chips: Vec<_> =
            self.chips.borrow().iter().filter(|(own, c)| c.borrow().answers(now, address, *own)).cloned().collect();
        assert!(chips.len() < 2, "two chips answer at {address:#04x} at the same time");
        let Some((_, chip)) = chips.first() else { return Err(NoAnswer) };
        let mut chip = chip.borrow_mut();
        if fault == Some(Fault::Reset) {
            chip.reset();
        }
        for operation in operations {
            let length = match operation {
                Operation::Write(data) => {
                    if !chip.write(self.time.us(), data) {
                        return Err(NoAnswer);
                    }
                    data.len()
                }
                Operation::Read(data) => {
                    if !chip.read(self.time.us(), data) {
                        return Err(NoAnswer);
                    }
                    if let Some(Fault::Wrong { byte, mask }) = fault {
                        let at = byte % data.len();
                        data[at] ^= mask;
                    }
                    data.len()
                }
            };
            // 9 bits per byte at 400 kHz.
            self.time.0.set(self.time.us() + (length as u64 + 1) * 45 / 2);
        }
        Ok(())
    }
}

/// An output of the ESP32 that a chip feels: every change goes to `feel` with the time.
#[derive(Clone)]
pub struct Pin(Rc<dyn Fn(u64, bool)>, Time);

impl Pin {
    pub fn new(time: &Time, feel: impl Fn(u64, bool) + 'static) -> Self {
        Self(Rc::new(feel), time.clone())
    }
}

impl PinErrorType for Pin {
    type Error = Infallible;
}

impl OutputPin for Pin {
    fn set_low(&mut self) -> Result<(), Infallible> {
        (self.0)(self.1.us(), false);
        Ok(())
    }
    fn set_high(&mut self) -> Result<(), Infallible> {
        (self.0)(self.1.us(), true);
        Ok(())
    }
}

/// Numbers that look random and are the same at every run (splitmix64).
pub struct Dice(pub u64);

impl Dice {
    pub fn roll(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (self.0 ^ self.0 >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ z >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ z >> 31
    }
    pub fn below(&mut self, limit: u64) -> u64 {
        self.roll() % limit
    }
    pub fn fault(&mut self) -> Fault {
        match self.below(4) {
            0 => Fault::NoAnswer,
            1 => Fault::Stretched,
            2 => Fault::Wrong { byte: self.below(32) as usize, mask: 1 << self.below(8) },
            _ => Fault::Reset,
        }
    }
}

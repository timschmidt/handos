//! A simulated card that answers byte by byte, as *SD* chapter 7 describes it.
use core::cell::RefCell;
use core::convert::Infallible;
use embedded_hal_async::spi::{ErrorType, SpiBus};
use hand_board::card::{Card, Error, Info, SECTOR};
use std::collections::VecDeque;
use std::rc::Rc;

#[derive(Default)]
struct State {
    selected: bool,
    spi_mode: bool,
    /// The bytes of a command that arrives.
    frame: Vec<u8>,
    answer: VecDeque<u8>,
    app: bool,
    /// How often it says "not ready yet".
    slow: u32,
    old: bool,
    by_sector: bool,
    damage: bool,
    /// Takes a command, but never brings the data.
    silent: bool,
    commands: Vec<(u8, u32)>,
}

#[derive(Clone, Default)]
struct Sim(Rc<RefCell<State>>);

fn crc16(data: &[u8]) -> u16 {
    data.iter().fold(0u16, |crc, b| {
        (0..8).fold(crc ^ u16::from(*b) << 8, |c, _| if c & 0x8000 == 0 { c << 1 } else { c << 1 ^ 0x1021 })
    })
}

fn content(sector: u32) -> [u8; SECTOR] {
    core::array::from_fn(|i| (sector as usize * 31 + i * 7) as u8)
}

impl State {
    fn block(&mut self, data: &[u8]) {
        if self.silent {
            self.answer.push_back(0);
            return;
        }
        // It needs a while to find the data.
        self.answer.extend([0, 0xFF, 0xFF, 0xFF, 0xFE]);
        self.answer.extend(data);
        let sum = crc16(data) ^ u16::from(self.damage);
        self.answer.extend(sum.to_be_bytes());
    }

    fn obey(&mut self) {
        let f = core::mem::take(&mut self.frame);
        let (command, argument) = (f[0] & 0x3F, u32::from_be_bytes([f[1], f[2], f[3], f[4]]));
        self.commands.push((command, argument));
        self.answer.push_back(0xFF);
        let idle = u8::from(self.slow > 0);
        let app = core::mem::take(&mut self.app);
        match command {
            0 => {
                assert_eq!(f[5], 0x95);
                self.spi_mode = true;
                self.answer.push_back(1);
            }
            8 if self.old => self.answer.push_back(5),
            8 => {
                assert_eq!(f[5], 0x87);
                self.answer.extend([1, 0, 0, 1, 0xAA]);
            }
            55 => {
                self.app = true;
                self.answer.push_back(idle);
            }
            41 if app => {
                self.answer.push_back(idle);
                self.slow = self.slow.saturating_sub(1);
            }
            58 => self.answer.extend([0, if self.by_sector { 0xC0 } else { 0x80 }, 0xFF, 0x80, 0]),
            9 => {
                let mut csd = [0; 16];
                if self.by_sector {
                    (csd[0], csd[8], csd[9]) = (0x40, 0x3B, 0x37);
                } else {
                    (csd[5], csd[6], csd[7], csd[8], csd[9], csd[10]) = (0x5A, 0x83, 0xFF, 0xC0, 0x03, 0x80);
                }
                self.block(&csd);
            }
            17 => self.block(&content(if self.by_sector { argument } else { argument / 512 })),
            _ => panic!("command {command}"),
        }
    }

    fn byte(&mut self, sent: u8) -> u8 {
        if !self.selected {
            return 0xFF;
        }
        if let Some(b) = self.answer.pop_front() {
            assert_eq!(sent, 0xFF, "ones while the card talks");
            return b;
        }
        if !self.frame.is_empty() || sent & 0xC0 == 0x40 {
            self.frame.push(sent);
            if self.frame.len() == 6 {
                self.obey();
            }
        }
        0xFF
    }
}

impl ErrorType for Sim {
    type Error = Infallible;
}

impl SpiBus for Sim {
    async fn read(&mut self, _: &mut [u8]) -> Result<(), Infallible> {
        panic!("may send zeros")
    }
    async fn write(&mut self, words: &[u8]) -> Result<(), Infallible> {
        words.iter().for_each(|w| _ = self.0.borrow_mut().byte(*w));
        Ok(())
    }
    async fn transfer(&mut self, _: &mut [u8], _: &[u8]) -> Result<(), Infallible> {
        unimplemented!()
    }
    async fn transfer_in_place(&mut self, words: &mut [u8]) -> Result<(), Infallible> {
        words.iter_mut().for_each(|w| *w = self.0.borrow_mut().byte(*w));
        Ok(())
    }
    async fn flush(&mut self) -> Result<(), Infallible> {
        Ok(())
    }
}

struct Select(Sim);

impl embedded_hal::digital::ErrorType for Select {
    type Error = Infallible;
}

impl embedded_hal::digital::OutputPin for Select {
    fn set_low(&mut self) -> Result<(), Infallible> {
        self.0.0.borrow_mut().selected = true;
        Ok(())
    }
    fn set_high(&mut self) -> Result<(), Infallible> {
        let mut s = self.0.0.borrow_mut();
        s.selected = false;
        s.answer.clear();
        s.frame.clear();
        Ok(())
    }
}

struct NoDelay;

impl embedded_hal_async::delay::DelayNs for NoDelay {
    async fn delay_ns(&mut self, _: u32) {}
}

fn sim(state: State) -> (Sim, Card<Select>) {
    let sim = Sim(Rc::new(RefCell::new(state)));
    (sim.clone(), Card::new(Select(sim)))
}

fn wait<T>(f: impl Future<Output = T>) -> T {
    embassy_futures::block_on(f)
}

#[test]
fn reads_large_and_old_cards() {
    for (old, by_sector, sectors) in [(false, true, 15_160 * 1024), (false, false, 4 << 20), (true, false, 4 << 20)] {
        let (mut bus, mut card) = sim(State { slow: 7, old, by_sector, ..State::default() });
        let mut out = [0; SECTOR];
        assert_eq!(wait(card.read(&mut bus, 0, &mut out, || false)), Err(Error::Missing), "not started");
        assert_eq!(wait(card.start(&mut bus, &mut NoDelay)), Ok(Info { sectors, by_sector }));
        for sector in [0, 1, 77_777] {
            wait(card.read(&mut bus, sector, &mut out, || false)).unwrap();
            assert!(out == content(sector));
        }
    }
}

/// Everything that a card could take as an order to change something.
#[test]
fn never_writes() {
    let (mut bus, mut card) = sim(State { slow: 2, by_sector: true, ..State::default() });
    wait(card.start(&mut bus, &mut NoDelay)).unwrap();
    wait(card.read(&mut bus, 9, &mut [0; SECTOR], || false)).unwrap();
    let state = bus.0.borrow();
    assert!(state.commands.iter().all(|c| [0, 8, 9, 17, 41, 55, 58].contains(&c.0)), "{:?}", state.commands);
}

#[test]
fn reports_what_is_wrong() {
    // The bus floats high without a card.
    let (mut bus, _) = sim(State::default());
    let (_, mut card) = sim(State::default());
    assert_eq!(wait(card.start(&mut bus, &mut NoDelay)), Err(Error::Missing));
    let (mut bus, mut card) = sim(State { slow: u32::MAX, ..State::default() });
    assert_eq!(wait(card.start(&mut bus, &mut NoDelay)), Err(Error::Timeout));
    let (mut bus, mut card) = sim(State { damage: true, ..State::default() });
    assert_eq!(wait(card.start(&mut bus, &mut NoDelay)), Err(Error::Damaged));
}

/// A dying card must not hold the bus for longer than the caller allows.
#[test]
fn gives_up_when_it_is_late() {
    let (mut bus, mut card) = sim(State::default());
    wait(card.start(&mut bus, &mut NoDelay)).unwrap();
    bus.0.borrow_mut().silent = true;
    let asked = core::cell::Cell::new(0);
    let late = || {
        asked.set(asked.get() + 1);
        asked.get() == 10
    };
    assert_eq!(wait(card.read(&mut bus, 9, &mut [0; SECTOR], late)), Err(Error::Timeout));
    assert_eq!(asked.get(), 10);
    bus.0.borrow_mut().silent = false;
    wait(card.read(&mut bus, 9, &mut [0; SECTOR], || false)).unwrap();
}

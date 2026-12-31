//! A simulated card that answers byte by byte, as *SD* chapter 7 describes it.
use core::cell::RefCell;
use core::convert::Infallible;
use embedded_hal_async::spi::{ErrorType, SpiBus};
use hand_board::card::{Away, Card, Error, Id, Info, SECTOR};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

#[derive(Default)]
struct State {
    selected: bool,
    spi_mode: bool,
    /// It has power, and was told to wake up since then.
    awake: bool,
    /// The last figure of its name.
    name: u8,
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
    /// What was written, over [`content`].
    sectors: HashMap<u32, [u8; SECTOR]>,
    /// A block that arrives: where it goes, and its bytes from the sign on.
    block: Option<(u32, Vec<u8>)>,
    /// So many bytes on the bus it holds the line low, and has always done so before.
    busy: u32,
    takes: u32,
    checks: bool,
    locked: bool,
    /// It cannot store, and says so when it is asked.
    worn: bool,
    error: u8,
    /// It got something while it was busy, or a command to stop in a transfer in which all was well. The one on the
    /// unit held its line low after such a transfer until it lost its power.
    hung: bool,
    /// So many blocks are spoiled on their way, counted down.
    noise: u32,
    /// Blocks follow from here until it is told to stop.
    reads_on: Option<u32>,
    /// The same for blocks that it gets. The driver begins no such transfer.
    writes_on: Option<u32>,
    /// It found an error in what it got: now it waits for the command that stops, and for nothing else.
    upset: bool,
    /// So many bytes pass after it was selected, or told that no more comes, before it shows that it is busy.
    lags: u32,
    lag: u32,
    /// So many blocks, counted down, are taken without an answer, and so is a command to write several.
    mute: u32,
    mute_command: bool,
    /// All bytes that were on the bus.
    clocks: u32,
    /// It does not know how to do several at once.
    single: bool,
    /// While it was selected: so many sectors, and the most of all times.
    held: u32,
    held_most: u32,
}

#[derive(Clone, Default)]
struct Sim(Rc<RefCell<State>>);

fn crc16(data: &[u8]) -> u16 {
    data.iter().fold(0u16, |crc, b| {
        (0..8).fold(crc ^ u16::from(*b) << 8, |c, _| if c & 0x8000 == 0 { c << 1 } else { c << 1 ^ 0x1021 })
    })
}

const NAME: Id = Id([0x5A, 0x5A, 0x5A, 0x5A, 0x5A, 0x5A, 0x5A, 0x5A, 0x5A, 0x5A, 0x5A, 0x5A, 0x5A, 0x5A, 0x5A, 0]);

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
        // In its other mode the select line means nothing to it, and it answers elsewhere.
        if !self.spi_mode && command != 0 {
            self.answer.clear();
            return;
        }
        if !self.awake && ![0, 8, 41, 55, 58, 59].contains(&command) {
            self.answer.push_back(5);
            return;
        }
        match command {
            0 => {
                assert_eq!(f[5], 0x95);
                (self.spi_mode, self.awake) = (true, false);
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
                self.awake = idle == 0;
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
                csd[14] = u8::from(self.locked) << 4;
                self.block(&csd);
            }
            10 => {
                let mut id = [0x5A; 16];
                id[15] = self.name;
                self.block(&id);
            }
            12 => {
                let was_busy = self.reads_on.take().is_some() || self.writes_on.take().is_some();
                self.upset = false;
                if !was_busy {
                    self.answer.push_back(4);
                    return;
                }
                // A byte of what was on its way, which looks like an answer; then the answer; then it is busy.
                self.answer.clear();
                self.answer.extend([0x00, 0xFF, 0x00, 0x00, 0x00, 0xFF]);
            }
            18 if self.single => self.answer.push_back(4),
            18 => {
                self.answer.push_back(0);
                self.reads_on = Some(self.number(argument));
            }
            13 => {
                let error = core::mem::take(&mut self.error);
                self.answer.extend([0, error]);
            }
            17 => {
                let data = self.sector(argument);
                self.block(&data);
            }
            24 => {
                if core::mem::take(&mut self.mute_command) {
                    self.answer.clear();
                } else {
                    self.answer.push_back(0);
                }
                self.block = Some((argument, vec![]));
            }
            59 => {
                self.checks = argument == 1;
                self.answer.push_back(idle);
            }
            _ => panic!("command {command}"),
        }
    }

    fn number(&self, argument: u32) -> u32 {
        assert!(self.by_sector || argument.is_multiple_of(512));
        if self.by_sector { argument } else { argument / 512 }
    }

    fn sector(&self, argument: u32) -> [u8; SECTOR] {
        let n = self.number(argument);
        self.sectors.get(&n).copied().unwrap_or_else(|| content(n))
    }

    /// The bytes after a command to write.
    fn arrives(&mut self, sent: u8) {
        let Some((at, mut data)) = self.block.take() else { return };
        if data.is_empty() && sent == 0xFF {
            self.block = Some((at, data));
            return;
        }
        let sign = if self.writes_on.is_some() { 0xFC } else { 0xFE };
        assert!(!data.is_empty() || sent == sign, "{sent:x}");
        data.push(sent);
        if data.len() < 1 + SECTOR + 2 {
            self.block = Some((at, data));
            return;
        }
        if self.noise > 0 {
            self.noise -= 1;
            data[77] ^= 0x10;
        }
        let sum = u16::from_be_bytes([data[513], data[514]]);
        if self.checks && sum != crc16(&data[1..=SECTOR]) {
            self.answer.push_back(0xEB);
            self.upset = self.writes_on.is_some();
            return;
        }
        if self.mute > 0 {
            self.mute -= 1;
        } else {
            self.answer.push_back(0xE5);
        }
        self.busy = self.takes;
        self.held += 1;
        self.held_most = self.held_most.max(self.held);
        if self.worn {
            self.error = 0x04;
        } else {
            let n = self.writes_on.unwrap_or_else(|| self.number(at));
            self.sectors.insert(n, data[1..=SECTOR].try_into().unwrap());
        }
        self.writes_on = self.writes_on.map(|n| n + 1);
    }

    fn byte(&mut self, sent: u8) -> u8 {
        self.clocks += 1;
        let busy = self.answer.is_empty() && self.busy > 0;
        self.busy -= u32::from(busy);
        if !self.selected {
            return 0xFF;
        }
        if self.hung {
            return 0;
        }
        if busy {
            self.hung |= sent != 0xFF;
            if self.lag > 0 {
                self.lag -= 1;
                return 0xFF;
            }
            return 0;
        }
        if self.reads_on.is_some() {
            // It listens while it sends.
            if !self.frame.is_empty() || sent & 0xC0 == 0x40 {
                self.frame.push(sent);
                if self.frame.len() == 6 {
                    self.obey();
                    return 0xFF;
                }
            }
            if self.answer.is_empty()
                && let Some(n) = self.reads_on
            {
                let mut data = self.sectors.get(&n).copied().unwrap_or_else(|| content(n));
                let sum = crc16(&data).to_be_bytes();
                if self.noise > 0 {
                    self.noise -= 1;
                    data[99] ^= 1;
                }
                self.answer.extend(std::iter::repeat_n(0xFF, 3 + n as usize % 11));
                self.answer.push_back(0xFE);
                self.answer.extend(data);
                self.answer.extend(sum);
                self.reads_on = Some(n + 1);
                self.held += 1;
                self.held_most = self.held_most.max(self.held);
            }
            return self.answer.pop_front().unwrap();
        }
        if self.writes_on.is_some() && self.block.is_none() && self.answer.is_empty() && self.frame.is_empty() {
            match sent {
                // Only one command is allowed now.
                0x4C if self.upset => {}
                0xFC if !self.upset => self.block = Some((0, vec![])),
                0xFD if !self.upset => {
                    (self.writes_on, self.busy, self.lag) = (None, self.takes, self.lags);
                    return 0xFF;
                }
                0xFF => return 0xFF,
                // Real cards hear no command here, not even the one that stops, nor the one that makes them idle.
                _ => {
                    self.hung = !self.upset;
                    return 0xFF;
                }
            }
        }
        if self.block.is_some() && self.answer.is_empty() {
            self.arrives(sent);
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
        let mut s = self.0.0.borrow_mut();
        (s.selected, s.lag) = (true, s.lags);
        Ok(())
    }
    fn set_high(&mut self) -> Result<(), Infallible> {
        let mut s = self.0.0.borrow_mut();
        // *SD* 7.1: never within a transfer, but for a card that is storing.
        assert!(s.reads_on.is_none() && s.block.as_ref().is_none_or(|b| b.1.is_empty()), "let go too early");
        (s.selected, s.held) = (false, 0);
        s.answer.clear();
        s.frame.clear();
        s.block = None;
        Ok(())
    }
}

/// Starts a card as the firmware does.
fn start(bus: &mut Sim, card: &mut Card<Select>) -> Result<Info, Error<Infallible>> {
    wait(async {
        let modern = card.begin(bus).await?;
        for _ in 0..100 {
            if card.ready(bus, modern).await? {
                return card.describe(bus, modern).await;
            }
            // Others use the bus meanwhile.
            bus.write(&[0x40, 0, 0, 0, 0, 0x95]).await.unwrap();
        }
        Err(Error::Timeout)
    })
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
        assert_eq!(start(&mut bus, &mut card), Ok(Info { sectors, by_sector, writable: true, id: NAME }));
        for sector in [0, 1, 77_777] {
            wait(card.read(&mut bus, sector, &mut out, || false)).unwrap();
            assert!(out == content(sector));
        }
    }
}

/// Everything that a card could take as an order to change something.
#[test]
fn reading_never_writes() {
    let (mut bus, mut card) = sim(State { slow: 2, by_sector: true, ..State::default() });
    start(&mut bus, &mut card).unwrap();
    wait(card.read(&mut bus, 9, &mut [0; SECTOR], || false)).unwrap();
    let state = bus.0.borrow();
    assert!(
        state.commands.iter().all(|c| [0, 8, 9, 10, 12, 17, 41, 55, 58, 59].contains(&c.0)),
        "{:?}",
        state.commands
    );
}

#[test]
fn reports_what_is_wrong() {
    // The bus floats high without a card.
    let (mut bus, _) = sim(State::default());
    let (_, mut card) = sim(State::default());
    assert_eq!(start(&mut bus, &mut card), Err(Error::Missing));
    let (mut bus, mut card) = sim(State { slow: u32::MAX, ..State::default() });
    assert_eq!(start(&mut bus, &mut card), Err(Error::Timeout));
    let (mut bus, mut card) = sim(State { damage: true, ..State::default() });
    assert_eq!(start(&mut bus, &mut card), Err(Error::Damaged));
}

/// A dying card must not hold the bus for longer than the caller allows.
#[test]
fn gives_up_when_it_is_late() {
    let (mut bus, mut card) = sim(State::default());
    start(&mut bus, &mut card).unwrap();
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

fn ready(state: State) -> (Sim, Card<Select>) {
    let (mut bus, mut card) = sim(state);
    start(&mut bus, &mut card).unwrap();
    (bus, card)
}

/// Writes as the firmware does. How often it had to ask, too.
fn put(bus: &mut Sim, card: &mut Card<Select>, sector: u32, data: &[u8; SECTOR]) -> Result<u32, Error<Infallible>> {
    wait(card.write(bus, sector, data))?;
    let mut asked = 1;
    while !wait(card.stored(bus))? {
        asked += 1;
        assert!(asked < 1000);
        // Others use the bus meanwhile.
        wait(bus.write(&[0x51, 0, 0, 0, 0, 0x55])).unwrap();
    }
    Ok(asked)
}

#[test]
fn writes_one_sector_and_nothing_beside_it() {
    for by_sector in [true, false] {
        let (mut bus, mut card) = ready(State { by_sector, takes: 60, ..State::default() });
        let data = core::array::from_fn(|i| (i * 13) as u8);
        assert!(put(&mut bus, &mut card, 77_777, &data).unwrap() > 1);
        let mut out = [0; SECTOR];
        for (sector, wanted) in [(77_776, content(77_776)), (77_777, data), (77_778, content(77_778))] {
            wait(card.read(&mut bus, sector, &mut out, || false)).unwrap();
            assert!(out == wanted, "{sector}");
        }
        assert_eq!(bus.0.borrow().sectors.len(), 1);
    }
}

#[test]
fn a_spoiled_block_is_not_stored() {
    let (mut bus, mut card) = ready(State { by_sector: true, noise: 1, ..State::default() });
    let data = [7; SECTOR];
    assert_eq!(put(&mut bus, &mut card, 5, &data), Err(Error::Damaged));
    assert!(bus.0.borrow().sectors.is_empty());
    assert_eq!(put(&mut bus, &mut card, 5, &data), Ok(1));
    assert!(bus.0.borrow().sectors[&5] == data);
}

#[test]
fn a_worn_or_locked_card_is_told_from_a_good_one() {
    let (mut bus, mut card) = ready(State { worn: true, takes: 9, ..State::default() });
    assert_eq!(put(&mut bus, &mut card, 5, &[1; SECTOR]), Err(Error::Refused(13, 4)));
    let (mut bus, mut card) = ready(State { locked: true, ..State::default() });
    assert!(!card.info().unwrap().writable);
    assert!(put(&mut bus, &mut card, 5, &[1; SECTOR]).is_err());
    assert!(bus.0.borrow().commands.iter().all(|c| c.0 != 24));
    // Beyond its end.
    let (mut bus, mut card) = ready(State::default());
    assert!(put(&mut bus, &mut card, 4 << 20, &[1; SECTOR]).is_err());
    assert!(bus.0.borrow().sectors.is_empty());
}

/// Whoever does not wait gets an error, and what is being stored stays whole.
#[test]
fn a_busy_card_takes_nothing_for_an_answer() {
    let (mut bus, mut card) = ready(State { by_sector: true, takes: 4000, ..State::default() });
    wait(card.write(&mut bus, 5, &[1; SECTOR])).unwrap();
    assert_eq!(wait(card.stored(&mut bus)), Ok(false));
    assert_eq!(wait(card.read(&mut bus, 5, &mut [0; SECTOR], || false)), Err(Error::Busy));
    assert_eq!(wait(card.write(&mut bus, 6, &[2; SECTOR])), Err(Error::Busy));
    assert_eq!(wait(card.is_same(&mut bus, || false)), Err(Error::Busy));
    assert_eq!(wait(card.begin(&mut bus)), Err(Error::Busy));
    let state = bus.0.borrow();
    assert!(state.sectors.len() == 1 && !state.hung);
}

/// Pulls the card out and puts in one with this name.
fn swap(bus: &Sim, name: u8) {
    let mut s = bus.0.borrow_mut();
    (s.spi_mode, s.awake, s.name, s.checks) = (false, false, name, false);
    (s.reads_on, s.writes_on, s.busy, s.upset, s.hung) = (None, None, 0, false, false);
}

/// A card that was away, if only for a moment, and another one in its place: neither may get what belongs to the files
/// of before, whether anybody has asked or not.
#[test]
fn a_card_that_was_away_gets_nothing() {
    for (name, asks) in [(0, true), (0, false), (1, true), (1, false)] {
        let (mut bus, mut card) = ready(State { by_sector: true, ..State::default() });
        assert_eq!(wait(card.is_same(&mut bus, || false)), Ok(true));
        put(&mut bus, &mut card, 5, &[1; SECTOR]).unwrap();
        swap(&bus, name);
        if asks {
            assert_eq!(wait(card.is_same(&mut bus, || false)), Ok(false));
        }
        assert!(put(&mut bus, &mut card, 6, &[2; SECTOR]).is_err());
        assert!(wait(card.read(&mut bus, 5, &mut [0; SECTOR], || false)).is_err());
        assert_eq!(bus.0.borrow().sectors.len(), 1);
        // A new start makes it a card again, and tells the two apart.
        assert_eq!(start(&mut bus, &mut card).unwrap().id == NAME, name == 0);
        assert_eq!(wait(card.is_same(&mut bus, || false)), Ok(true));
        put(&mut bus, &mut card, 6, &[2; SECTOR]).unwrap();
    }
}

/// Another card that somebody else has started: only its name says so.
#[test]
fn another_card_is_known_by_its_name() {
    let (mut bus, mut card) = ready(State { by_sector: true, ..State::default() });
    bus.0.borrow_mut().name = 7;
    assert_eq!(wait(card.is_same(&mut bus, || false)), Ok(false));
    assert_eq!(card.info(), None);
    assert!(put(&mut bus, &mut card, 6, &[2; SECTOR]).is_err());
    assert!(bus.0.borrow().sectors.is_empty());
}

/// Nobody learns the number of somebody's card from what the device prints.
#[test]
fn the_name_is_not_printed() {
    let (_, card) = ready(State { name: 0x77, ..State::default() });
    let said = format!("{:?}", card.info().unwrap());
    assert!(said.contains("id: Id }") && !said.contains("90"), "{said}");
}

/// Reads as the firmware does: `most` sectors, then others have the bus.
fn read_all(
    bus: &mut Sim,
    card: &mut Card<Select>,
    first: u32,
    n: usize,
    most: u32,
) -> Result<Vec<[u8; 512]>, Error<Infallible>> {
    let mut out = vec![[0; SECTOR]; n];
    let mut done = 0;
    while done < n {
        let state = bus.0.clone();
        let enough = || state.borrow().held > most;
        let got = wait(card.read_many(bus, first + done as u32, &mut out[done..], || false, enough))?;
        assert!(got > 0);
        done += got;
        wait(bus.write(&[0x52, 0, 0, 0, 0, 0x55])).unwrap();
    }
    Ok(out)
}

#[test]
fn several_sectors_are_read_in_one_transfer() {
    for (by_sector, n, most) in [(true, 1, 1), (true, 16, 5), (false, 16, 5), (true, 9, 100), (false, 40, 1)] {
        let (mut bus, mut card) = ready(State { by_sector, ..State::default() });
        let data: Vec<[u8; SECTOR]> = (0..n).map(|k| core::array::from_fn(|i| (i * 13 + k * 7 + 1) as u8)).collect();
        for (sector, one) in (1000..).zip(&data) {
            put(&mut bus, &mut card, sector, one).unwrap();
        }
        bus.0.borrow_mut().held_most = 0;
        let back = read_all(&mut bus, &mut card, 999, n + 2, most).unwrap();
        assert!(back[0] == content(999) && back[n + 1] == content(1000 + n as u32) && back[1..=n] == data);
        // The card is one block ahead when it is told to stop.
        assert!(bus.0.borrow().held_most <= most + 2);
        // And it obeys as before.
        assert_eq!(wait(card.is_same(&mut bus, || false)), Ok(true));
        put(&mut bus, &mut card, 5, &data[0]).unwrap();
        bus.0.borrow_mut().noise = 1;
        assert_eq!(read_all(&mut bus, &mut card, 1000, n, 9), Err(Error::Damaged));
        assert!(read_all(&mut bus, &mut card, 1000, n, 9).unwrap() == data);
    }
    // One that cannot do it says so, and does one after the other.
    let (mut bus, mut card) = ready(State { by_sector: true, single: true, ..State::default() });
    assert_eq!(read_all(&mut bus, &mut card, 5, 3, 9), Err(Error::Refused(18, 4)));
    put(&mut bus, &mut card, 5, &[1; SECTOR]).unwrap();
}

/// A card shows a few bytes late that it is busy. Who believes it to be done asks too early, and hears nothing.
#[test]
fn a_card_may_be_busy_a_little_later() {
    for lags in [0, 1, 3, 6] {
        let (mut bus, mut card) = ready(State { by_sector: true, takes: 700, lags, ..State::default() });
        for sector in 50..56 {
            assert!(put(&mut bus, &mut card, sector, &[2; SECTOR]).unwrap() > 1);
        }
        assert_eq!(bus.0.borrow().sectors.len(), 6);
    }
}

/// What the card answers gets lost, once: it took the block, or waits for one, and the driver does not know.
#[test]
fn a_lost_answer_does_not_leave_the_card_waiting() {
    for (mute, mute_command, takes) in [(1, false, 0), (1, false, 900), (0, true, 0), (0, true, 900)] {
        let (mut bus, mut card) = ready(State { by_sector: true, takes, ..State::default() });
        (bus.0.borrow_mut().mute, bus.0.borrow_mut().mute_command) = (mute, mute_command);
        assert!(put(&mut bus, &mut card, 50, &[1; SECTOR]).is_err());
        // As the firmware does.
        while !wait(card.stored(&mut bus)).unwrap() {}
        assert_eq!(bus.0.borrow().sectors.len(), mute as usize);
        assert_eq!(wait(card.is_same(&mut bus, || false)), Ok(true));
        put(&mut bus, &mut card, 50, &[1; SECTOR]).unwrap();
        assert!(read_all(&mut bus, &mut card, 50, 1, 9).unwrap() == [[1; SECTOR]]);
        assert_eq!(bus.0.borrow().sectors.len(), 1);
    }
}

/// The driver believes all to be over, and the card waits for more. The next start finds out, also when the card is
/// busy before.
#[test]
fn a_start_wakes_a_card_that_waits_for_more() {
    for (busy, upset) in [(0, false), (0, true), (3000, false)] {
        let (mut bus, mut card) = ready(State { by_sector: true, ..State::default() });
        {
            let mut s = bus.0.borrow_mut();
            (s.writes_on, s.busy, s.upset) = (Some(7), busy, upset);
        }
        let mut tries = 0;
        while let Err(e) = start(&mut bus, &mut card) {
            assert_eq!(e, Error::Busy);
            tries += 1;
            assert!(tries < 200);
        }
        assert!(bus.0.borrow().sectors.is_empty());
        put(&mut bus, &mut card, 5, &[1; SECTOR]).unwrap();
    }
}

/// Told apart from an empty socket, and left alone soon: 0.7 ms at 20 us for a byte.
#[test]
fn a_card_that_is_busy_for_ever_is_told_from_none() {
    let (mut bus, mut card) = ready(State { by_sector: true, ..State::default() });
    wait(card.write(&mut bus, 5, &[1; SECTOR])).unwrap();
    (bus.0.borrow_mut().hung, bus.0.borrow_mut().clocks) = (true, 0);
    for _ in 0..3 {
        assert_eq!(start(&mut bus, &mut card), Err(Error::Busy));
        assert!(core::mem::take(&mut bus.0.borrow_mut().clocks) < 35);
    }
    assert_eq!(wait(Card::new(Select(bus.clone())).quiet(&mut bus)), Err(Error::Busy));
    // Out and in again.
    swap(&bus, 0);
    start(&mut bus, &mut card).unwrap();
    put(&mut bus, &mut card, 5, &[1; SECTOR]).unwrap();
}

/// An empty socket is looked at every few seconds, and the display waits so long: 4 ms at 20 us for a byte.
#[test]
fn an_empty_socket_is_soon_seen() {
    let (mut bus, mut card) = ready(State { by_sector: true, ..State::default() });
    // Pulled out in the middle: its answer to a block did not come.
    bus.0.borrow_mut().mute = 1;
    assert!(wait(card.write(&mut bus, 5, &[1; SECTOR])).is_err());
    let mut empty = Sim::default();
    let mut looks = vec![];
    for _ in 0..3 {
        assert_eq!(wait(card.begin(&mut empty)), Err(Error::Missing));
        looks.push(core::mem::take(&mut empty.0.borrow_mut().clocks));
    }
    // Once with the rest of a block.
    assert!(looks[0] < 800 && looks[1] < 200 && looks[2] == looks[1], "{looks:?}");
}

/// The processor starts anew in the middle of a transfer, and the card had power all the time.
#[test]
fn a_card_in_the_middle_of_something_is_found() {
    for (reads_on, writes_on, half) in
        [(Some(7), None, None), (None, Some(7), None), (None, Some(7), Some(200)), (None, None, Some(200))]
    {
        let (mut bus, _) = ready(State { by_sector: true, ..State::default() });
        {
            let mut s = bus.0.borrow_mut();
            (s.reads_on, s.writes_on) = (reads_on, writes_on);
            s.block = half.map(|n| (7, vec![0x11; n]));
        }
        let mut card = Card::new(Select(bus.clone()));
        wait(card.quiet(&mut bus)).unwrap();
        start(&mut bus, &mut card).unwrap();
        assert!(bus.0.borrow().sectors.is_empty());
        let mut data = [0; SECTOR];
        wait(card.read(&mut bus, 9, &mut data, || false)).unwrap();
        assert!(data == content(9));
    }
}

/// The file system above the driver: what it wrote is there after a new start, and blocks that are spoiled on their way
/// are sent again.
#[test]
fn files_go_through_it() {
    struct Disk(Sim, Card<Select>);
    impl hand_fs::BlockDevice for Disk {
        type Error = Error<Infallible>;
        async fn read(&mut self, lba: u32, buf: &mut [hand_fs::Sector]) -> Result<(), Self::Error> {
            for (i, s) in buf.iter_mut().enumerate() {
                self.1.read(&mut self.0, lba + i as u32, s, || false).await?;
            }
            Ok(())
        }
        async fn write(&mut self, lba: u32, buf: &[hand_fs::Sector]) -> Result<(), Self::Error> {
            for (i, s) in buf.iter().enumerate() {
                let once = put(&mut self.0, &mut self.1, lba + i as u32, s);
                if once == Err(Error::Damaged) {
                    put(&mut self.0, &mut self.1, lba + i as u32, s)?;
                } else {
                    once?;
                }
                let mut s = self.0.0.borrow_mut();
                s.noise = u32::from(s.sectors.len().is_multiple_of(5));
            }
            Ok(())
        }
        fn sector_count(&self) -> u32 {
            // Not all of it: a table for 2 GB is large.
            1 << 17
        }
    }
    let (bus, card) = ready(State { by_sector: true, takes: 20, ..State::default() });
    bus.0.borrow_mut().sectors.insert(0, [0; SECTOR]);
    let mut disk = Disk(bus.clone(), card);
    wait(hand_fs::format::format(&mut disk, None, 1, &mut [[0; 512]; 8])).unwrap();
    let text: Vec<u8> = (0..70_000u32).map(|i| (i.wrapping_mul(0x9E37_79B1) >> 24) as u8).collect();
    let mut cache = [const { hand_fs::CacheSlot::EMPTY }; 8];
    let mut v = wait(hand_fs::Volume::mount(disk, &mut cache, hand_fs::MountOptions::default())).unwrap();
    let mut f = wait(v.open("/A long name.bin", hand_fs::OpenMode::CreateNew)).unwrap();
    assert_eq!(wait(v.write(&mut f, &text)).unwrap(), text.len());
    wait(v.close(f)).unwrap();
    drop(v);

    let mut card = Card::new(Select(bus.clone()));
    start(&mut bus.clone(), &mut card).unwrap();
    let mut cache = [const { hand_fs::CacheSlot::EMPTY }; 8];
    let mut v = wait(hand_fs::Volume::mount(Disk(bus, card), &mut cache, hand_fs::MountOptions::default())).unwrap();
    let mut f = wait(v.open("/A long name.bin", hand_fs::OpenMode::Read)).unwrap();
    let mut back = vec![0; text.len() + 1];
    assert_eq!(wait(v.read_exact_or_eof(&mut f, &mut back)).unwrap(), text.len());
    assert!(back[..text.len()] == text);
}

/// After it was let go of, a card is asked whether it was taken out, and nothing else.
#[test]
fn a_card_that_was_let_go_of_is_known_until_it_is_out() {
    let (mut bus, mut card) = ready(State { by_sector: true, ..State::default() });
    let mut away = Away::default();
    let mut ask = |bus: &mut Sim, card: &mut Card<Select>| {
        let answer = wait(card.is_out(bus, || false));
        (away.hears(answer), away.is_near())
    };
    for _ in 0..20 {
        assert_eq!(ask(&mut bus, &mut card), (false, false));
    }
    // One answer gets lost, and the next one is there.
    let mut nobody = Sim::default();
    assert_eq!(ask(&mut nobody, &mut card), (false, true));
    assert_eq!(ask(&mut bus, &mut card), (false, false));
    // Out, and in again before anybody asked; or another one that was started already.
    for name in [0, 1] {
        swap(&bus, name);
        let asked = bus.0.borrow().commands.len();
        assert_eq!(ask(&mut bus, &mut card), (false, true));
        assert_eq!(ask(&mut bus, &mut card), (false, true));
        assert_eq!(ask(&mut bus, &mut card), (true, false));
        // In its other mode it hears commands, but only this one was sent.
        assert!(bus.0.borrow().commands[asked..].iter().all(|c| *c == (10, 0)));
        start(&mut bus, &mut card).unwrap();
        assert_eq!(ask(&mut bus, &mut card), (false, false));
        assert_eq!(wait(card.is_same(&mut bus, || false)), Ok(true));
    }
    bus.0.borrow_mut().name = 7;
    assert_eq!(ask(&mut bus, &mut card), (false, true));
}

/// Something on the line that answers without sense: each byte from this row of chance.
struct Noise {
    seed: u32,
    kind: u32,
    clocks: u32,
    /// The clock at which a command ended.
    asked: u32,
}

impl Noise {
    fn byte(&mut self, sent: u8) -> u8 {
        self.clocks += 1;
        if sent != 0xFF {
            self.asked = self.clocks;
        }
        self.seed = self.seed.wrapping_mul(0x9E37_79B1).rotate_left(13) ^ self.clocks;
        match self.kind {
            // Always busy; or silent; or mostly so; or anything.
            0 => 0,
            1 => 0xFF,
            2 if !self.seed.is_multiple_of(37) => 0xFF,
            3 if !self.seed.is_multiple_of(37) => 0,
            // An answer that all is well, and then never the data.
            4 if self.asked == 0 || self.clocks != self.asked + 3 => 0xFF,
            4 => 0,
            _ => self.seed as u8,
        }
    }
}

impl ErrorType for Noise {
    type Error = Infallible;
}

impl SpiBus for Noise {
    async fn read(&mut self, _: &mut [u8]) -> Result<(), Infallible> {
        panic!("may send zeros")
    }
    async fn write(&mut self, words: &[u8]) -> Result<(), Infallible> {
        words.iter().for_each(|w| _ = self.byte(*w));
        Ok(())
    }
    async fn transfer(&mut self, _: &mut [u8], _: &[u8]) -> Result<(), Infallible> {
        unimplemented!()
    }
    async fn transfer_in_place(&mut self, words: &mut [u8]) -> Result<(), Infallible> {
        words.iter_mut().for_each(|w| *w = self.byte(*w));
        Ok(())
    }
    async fn flush(&mut self) -> Result<(), Infallible> {
        Ok(())
    }
}

/// The display waits for the bus. Whatever is on the line after the card was let go of, a question is soon over: 2000
/// bytes are 0.8 ms at the speed for reading, of which `late` allows this one 600.
#[test]
fn nonsense_after_an_eject_does_not_hold_the_bus() {
    let (mut most, mut outs) = (0, 0);
    for kind in 0..6 {
        for seed in 1..400 {
            let (_, mut card) = ready(State { by_sector: true, ..State::default() });
            let (bus, mut away) = (RefCell::new(Noise { seed, kind, clocks: 0, asked: 0 }), Away::default());
            struct Shared<'a>(&'a RefCell<Noise>);
            impl ErrorType for Shared<'_> {
                type Error = Infallible;
            }
            impl SpiBus for Shared<'_> {
                async fn read(&mut self, w: &mut [u8]) -> Result<(), Infallible> {
                    wait(self.0.borrow_mut().read(w))
                }
                async fn write(&mut self, w: &[u8]) -> Result<(), Infallible> {
                    wait(self.0.borrow_mut().write(w))
                }
                async fn transfer(&mut self, _: &mut [u8], _: &[u8]) -> Result<(), Infallible> {
                    unimplemented!()
                }
                async fn transfer_in_place(&mut self, w: &mut [u8]) -> Result<(), Infallible> {
                    wait(self.0.borrow_mut().transfer_in_place(w))
                }
                async fn flush(&mut self) -> Result<(), Infallible> {
                    Ok(())
                }
            }
            for _ in 0..30 {
                let from = bus.borrow().clocks;
                let late = || bus.borrow().clocks - from > 600;
                let answer = wait(card.is_out(&mut Shared(&bus), late));
                most = most.max(bus.borrow().clocks - from);
                let out = away.hears(answer);
                // A line that is held is a card that is busy.
                assert!(kind != 0 || (!out && answer == Err(Error::Busy)), "{answer:?}");
                assert!(kind != 4 || (!out && answer == Err(Error::Timeout)), "{answer:?}");
                outs += u32::from(out && kind == 1);
            }
        }
    }
    assert!((600..2000).contains(&most), "{most} bytes");
    // Nobody at all is no card.
    assert!(outs > 0);
}

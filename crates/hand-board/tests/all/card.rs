//! A simulated card that answers byte by byte, as *SD* chapter 7 describes it.
use core::cell::RefCell;
use core::convert::Infallible;
use embedded_hal_async::spi::{ErrorType, SpiBus};
use hand_board::card::{Card, Error, Id, Info, SECTOR};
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
    /// It is asked although it is busy.
    deaf: bool,
    /// So many blocks are spoiled on their way, counted down.
    noise: u32,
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
            13 => {
                let error = core::mem::take(&mut self.error);
                self.answer.extend([0, error]);
            }
            17 => {
                let data = self.sector(argument);
                self.block(&data);
            }
            24 => {
                self.answer.push_back(0);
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
        assert!(!data.is_empty() || sent == 0xFE, "{sent:x}");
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
            return;
        }
        self.answer.push_back(0xE5);
        self.busy = self.takes;
        if self.worn {
            self.error = 0x04;
        } else {
            self.sectors.insert(self.number(at), data[1..=SECTOR].try_into().unwrap());
        }
    }

    fn byte(&mut self, sent: u8) -> u8 {
        let busy = self.answer.is_empty() && self.busy > 0;
        self.busy -= u32::from(busy);
        if !self.selected {
            return 0xFF;
        }
        if busy {
            assert!(self.deaf || sent == 0xFF, "it understands nothing now");
            return 0;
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
        self.0.0.borrow_mut().selected = true;
        Ok(())
    }
    fn set_high(&mut self) -> Result<(), Infallible> {
        let mut s = self.0.0.borrow_mut();
        s.selected = false;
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
    assert!(state.commands.iter().all(|c| [0, 8, 9, 10, 17, 41, 55, 58, 59].contains(&c.0)), "{:?}", state.commands);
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
    bus.0.borrow_mut().deaf = true;
    assert!(wait(card.read(&mut bus, 5, &mut [0; SECTOR], || false)).is_err());
    assert!(wait(card.write(&mut bus, 6, &[2; SECTOR])).is_err());
    assert_eq!(bus.0.borrow().sectors.len(), 1);
}

/// Pulls the card out and puts in one with this name.
fn swap(bus: &Sim, name: u8) {
    let mut s = bus.0.borrow_mut();
    (s.spi_mode, s.awake, s.name, s.checks) = (false, false, name, false);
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

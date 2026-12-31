//! A keyboard that is none: the same host stack in the role of a peripheral,
//! with a HID service. And an owner who gives orders and reads the news.

#![allow(dead_code, reason = "each test takes what it needs")]

use crate::air::{Air, Broken, Radio, Who};
use bt_hci::controller::ExternalController;
use bt_hci_transport::{PacketToController, PacketToHost, Transport};
use embassy_futures::select::{Either, Either3, select, select3};
use embassy_futures::{block_on, yield_now};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::channel::Channel;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Timer, with_timeout};
use hand_blue::host::{self, NoRadio, Rest, Times};
use hand_blue::line::{Bonds, Found, Line, News, Order, Stroke, Trouble};
use hand_blue::{Address, Bond};
use hand_hid::Change;
use std::cell::{Cell, RefCell};
use std::convert::Infallible;
use std::pin::pin;
use trouble_host::prelude::{
    AttPermissions, AttributeServer, AttributeTable, BondInformation, CharacteristicProp, DefaultPacketPool,
    GattConnectionEvent, HostResources, IdentityResolvingKey, IoCapabilities, PermissionLevel, Service,
};

/// The keyboard of HID 1.11, appendix E.6, with the number 1 for its report.
pub const MAP: &[u8] = &[
    0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x85, 0x01, 0x05, 0x07, 0x19, 0xe0, 0x29, 0xe7, 0x15, 0x00, 0x25, 0x01, 0x75,
    0x01, 0x95, 0x08, 0x81, 0x02, 0x95, 0x01, 0x75, 0x08, 0x81, 0x01, 0x95, 0x06, 0x75, 0x08, 0x15, 0x00, 0x25, 0x65,
    0x05, 0x07, 0x19, 0x00, 0x29, 0x65, 0x81, 0x00, 0xc0,
];
/// It has a wheel and nothing else.
pub const WHEEL: &[u8] = &[
    0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x85, 0x01, 0x09, 0x38, 0x15, 0x81, 0x25, 0x7f, 0x75, 0x08, 0x95, 0x01, 0x81,
    0x06, 0xc0,
];

pub const OWN: Address = Address { bytes: [1, 0, 0, 0, 0, 0xc0], random: true };
pub const PEER: Address = Address { bytes: [2, 0, 0, 0, 0, 0xc0], random: true };

/// Flags, the HID service, the look of a keyboard, a name.
pub const TELLS: &[u8] =
    &[2, 1, 6, 3, 3, 0x12, 0x18, 3, 0x19, 0xc1, 3, 9, 9, b'K', b'e', b'y', b's', b' ', b'O', b'n', b'e'];

pub fn quick() -> Times {
    let ms = Duration::from_millis;
    Times {
        look: ms(400),
        connect: ms(300),
        settle: ms(5),
        secure: ms(300),
        pair: ms(2000),
        answer: ms(500),
        find: ms(1000),
        end: ms(300),
        again: ms(20),
    }
}

/// What it is like, and what it remembers.
pub struct Made {
    pub io: IoCapabilities,
    pub map: &'static [u8],
    pub bonds: RefCell<Vec<BondInformation>>,
    /// Reports to be sent, as soon as somebody wants them.
    pub keys: Channel<NoopRawMutex, [u8; 8], 64>,
    /// What its user types as the passkey.
    pub typed: Signal<NoopRawMutex, u32>,
    pub wants_passkey: Cell<bool>,
    /// It sends before it was asked to, and even without encryption.
    pub rushes: bool,
    /// It hides behind this address.
    pub private: Option<Address>,
}

/// By this it can be known then: the sample data of the Core Specification
/// (Vol 3, Part H, appendix D.7), the address there, and another one that
/// `openssl` made from the same key.
pub const IRK: [u8; 16] =
    [0x9b, 0x7d, 0x39, 0x0a, 0xa6, 0x10, 0x10, 0x34, 0x05, 0xad, 0xc8, 0x57, 0xa3, 0x34, 0x02, 0xec];
pub const TODAY: Address = Address { bytes: [0xaa, 0xfb, 0x0d, 0x94, 0x81, 0x70], random: true };
pub const TOMORROW: Address = Address { bytes: [0xff, 0x96, 0xf7, 0x33, 0x1c, 0x4a], random: true };

impl Made {
    pub fn new(io: IoCapabilities) -> Self {
        Self {
            io,
            map: MAP,
            bonds: RefCell::default(),
            keys: Channel::new(),
            typed: Signal::new(),
            wants_passkey: Cell::new(false),
            rushes: false,
            private: None,
        }
    }

    pub fn press(&self, mods: u8, keys: &[u8]) {
        let mut r = [0; 8];
        r[0] = mods;
        r[2..2 + keys.len()].copy_from_slice(keys);
        self.keys.try_send(r).unwrap();
    }

    /// From one start of its stack to the next.
    pub async fn live(&self, air: &Air) -> Infallible {
        loop {
            self.once(air).await;
            yield_now().await;
        }
    }

    async fn once(&self, air: &Air) {
        air.pose(self.private.map(|a| a.bytes));
        let mut room: HostResources<DefaultPacketPool, 1, 1> = HostResources::new();
        let controller: ExternalController<_, 2> = ExternalController::new(Radio(air, Who::Peer));
        let mut stack = trouble_host::new(controller, &mut room)
            .set_random_address(trouble_host::Address::random(PEER.bytes))
            .set_io_capabilities(self.io);
        if self.private.is_some() {
            stack = stack.enable_privacy(IdentityResolvingKey::from_le_bytes(IRK).unwrap());
        }
        let stack = stack.build();
        for b in self.bonds.borrow().iter() {
            stack.add_bond_information(b.clone()).unwrap();
        }
        let mut table: AttributeTable<'_, NoopRawMutex, 24> = AttributeTable::new();
        table.add_service(Service::new(0x1800u16)).add_characteristic_ro(0x2a00u16, b"Keys One").build();
        table.add_service(Service::new(0x180fu16)).add_characteristic_ro(0x2a19u16, &90u8).build();
        let mut hid = table.add_service(Service::new(0x1812u16));
        hid.add_characteristic_ro(0x2a4au16, &[0x11, 1, 0, 2]).build();
        hid.add_characteristic_ro(0x2a4bu16, self.map).read_permission(PermissionLevel::EncryptionRequired).build();
        let mut input =
            hid.add_characteristic_small(0x2a4du16, [CharacteristicProp::Read, CharacteristicProp::Notify], [0u8; 8]);
        let all = AttPermissions { read: PermissionLevel::Allowed, write: PermissionLevel::NotAllowed };
        input.add_descriptor_small(0x2908u16, all, [1u8, 1]);
        let input = input.cccd_permission(PermissionLevel::EncryptionRequired).build();
        let mut lamps =
            hid.add_characteristic_small(0x2a4du16, [CharacteristicProp::Read, CharacteristicProp::Write], [0u8; 1]);
        lamps.add_descriptor_small(0x2908u16, all, [1u8, 2]);
        lamps.build();
        hid.build();
        let server = AttributeServer::<NoopRawMutex, DefaultPacketPool, 24, 1>::new(table);
        let mut runner = stack.runner();
        let mut role = stack.peripheral();
        let work = async {
            use trouble_host::prelude::Advertisement::ConnectableScannableUndirected;
            let how = ConnectableScannableUndirected { adv_data: TELLS, scan_data: &[] };
            let Ok(a) = role.advertise(&Default::default(), how).await else { return };
            // The host stack waits for ever if a connection is over before it
            // has looked.
            let missed = async {
                let before = air.links();
                while air.links() == before {
                    yield_now().await;
                }
                while air.is_linked() {
                    yield_now().await;
                }
                Timer::after_millis(20).await;
            };
            let Either::First(Ok(c)) = select(a.accept(), missed).await else { return };
            let c = c.with_attribute_server(&server).unwrap();
            c.raw().set_bondable(true).unwrap();
            loop {
                let ready = input.should_notify(&c) && c.raw().security_level().is_ok_and(|l| l.encrypted());
                let key = async {
                    if ready || self.rushes { self.keys.receive().await } else { std::future::pending().await }
                };
                // After a write that switches the reports on, it looks again.
                match select3(c.next(), key, self.typed.wait()).await {
                    Either3::First(e) => match e {
                        GattConnectionEvent::Disconnected { .. } => return,
                        GattConnectionEvent::PassKeyInput => self.wants_passkey.set(true),
                        GattConnectionEvent::PairingComplete { bond: Some(b), .. } => {
                            self.bonds.replace(vec![b]);
                        }
                        GattConnectionEvent::Gatt { event } => {
                            if let Ok(r) = event.accept() {
                                r.send().await;
                            }
                        }
                        _ => {}
                    },
                    Either3::Second(k) if self.rushes => {
                        let mut p = vec![0x1b];
                        p.extend_from_slice(&input.handle.to_le_bytes());
                        p.extend_from_slice(&k);
                        air.say(4, &p);
                    }
                    Either3::Second(k) => _ = input.notify(&c, &k, false).await,
                    Either3::Third(n) => _ = c.pass_key_input(n),
                }
            }
        };
        select(runner.run(), work).await;
    }
}

/// The owner of the device.
pub struct Owner<'a> {
    pub air: &'a Air,
    pub made: &'a Made,
    pub line: &'a Line<NoopRawMutex>,
    pub rest: &'a Rest<NoopRawMutex>,
    /// Whether the controller finds enough of it.
    pub memory: &'a Cell<bool>,
}

impl Owner<'_> {
    pub async fn order(&self, o: Order) {
        self.line.orders.send(o).await;
    }

    pub async fn news(&self) -> News {
        with_timeout(Duration::from_secs(5), self.line.news.receive()).await.expect("no news")
    }

    /// Reads on until `f` has an answer.
    pub async fn until<R>(&self, mut f: impl FnMut(&News) -> Option<R>) -> R {
        let mut others = Vec::new();
        for _ in 0..50 {
            let n = self.news().await;
            if let Some(r) = f(&n) {
                return r;
            }
            others.push(n);
        }
        panic!("only {others:?}");
    }

    pub async fn find(&self) -> Found {
        self.order(Order::Look).await;
        self.until(|n| if let News::Seen(l) = n { l[0] } else { None }).await
    }

    /// How a pairing went that did not work.
    pub async fn trouble(&self) -> Trouble {
        self.until(|n| match n {
            News::Failed(t) => Some(*t),
            News::Paired(_) => panic!("it was paired"),
            _ => None,
        })
        .await
    }

    /// Pairs as the owner does who reads the passkey and types it there.
    pub async fn pair(&self) -> Bond {
        let f = self.find().await;
        self.order(Order::Pair(f)).await;
        let key = self.until(|n| if let News::Passkey(k) = n { Some(*k) } else { None }).await;
        self.made.typed.signal(key);
        self.until(|n| if let News::Paired(b) = n { Some(*b) } else { None }).await
    }

    pub async fn stroke(&self) -> Stroke {
        with_timeout(Duration::from_secs(5), self.line.keys.receive()).await.expect("no key")
    }

    pub async fn change(&self) -> (u8, bool) {
        match self.stroke().await {
            Stroke::Key(Change { key, down }) => (key, down),
            Stroke::Release => panic!("it was gone"),
        }
    }

    pub fn has_keys(&self) -> bool {
        !self.line.keys.is_empty()
    }

    pub async fn pause(&self, ms: u64) {
        Timer::after_millis(ms).await;
    }
}

pub fn bonds(b: Bond) -> Bonds {
    let mut all = Bonds::default();
    all[1] = Some(b);
    all
}

/// Runs the device, the keyboard, and what the owner does.
pub fn play<R>(made: &Made, bonds: Bonds, script: impl AsyncFnOnce(Owner<'_>) -> R) -> R {
    let air = Air::new(11);
    play_in(&air, made, bonds, script)
}

/// A controller that needs memory.
struct Chip<'a>(&'a Air, &'a Cell<bool>);

/// One that runs.
struct Runs<'a>(Radio<'a>);

impl Drop for Runs<'_> {
    fn drop(&mut self) {
        self.0.0.stop();
    }
}

impl embedded_io::ErrorType for Runs<'_> {
    type Error = Broken;
}

impl Transport for Runs<'_> {
    async fn read<'a, P: PacketToHost<'a>>(&self, rx: &'a mut [u8]) -> Result<P, Broken> {
        self.0.read(rx).await
    }

    async fn write<P: PacketToController>(&self, tx: &P) -> Result<(), Broken> {
        self.0.write(tx).await
    }
}

impl<'c> host::Source for Chip<'c> {
    type Radio<'a>
        = Runs<'c>
    where
        Self: 'a;

    fn start(&mut self) -> Result<Runs<'c>, NoRadio> {
        if self.1.get() { Ok(Runs(Radio(self.0, Who::Central))) } else { Err(NoRadio::Memory) }
    }
}

pub fn play_in<R>(air: &Air, made: &Made, bonds: Bonds, script: impl AsyncFnOnce(Owner<'_>) -> R) -> R {
    play_with(air, made, bonds, made.live(air), script)
}

/// The same without a keyboard: the test itself says what a peer would.
pub fn play_raw<R>(air: &Air, bonds: Bonds, script: impl AsyncFnOnce(Owner<'_>) -> R) -> R {
    let made = Made::new(IoCapabilities::KeyboardOnly);
    play_with(air, &made, bonds, std::future::pending(), script)
}

fn play_with<R>(
    air: &Air,
    made: &Made,
    bonds: Bonds,
    keyboard: impl Future<Output = Infallible>,
    script: impl AsyncFnOnce(Owner<'_>) -> R,
) -> R {
    let (line, times) = (Line::new(), quick());
    let (rest, memory) = (&Rest::new(), &Cell::new(true));
    block_on(async {
        let device = async {
            line.orders.send(Order::On { own: OWN, bonds }).await;
            host::serve(&mut Chip(air, memory), &line, rest, &times).await
        };
        let owner = with_timeout(Duration::from_secs(30), script(Owner { air, made, line: &line, rest, memory }));
        match select(select(pin!(device), pin!(keyboard)), pin!(owner)).await {
            Either::Second(r) => r.expect("it takes too long"),
            Either::First(_) => unreachable!(),
        }
    })
}

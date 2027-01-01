//! Who we are, and the requests of a computer beside the data.

use crate::PACKET;
use core::cell::Cell;
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::signal::Signal;
use embassy_usb_driver::{Bus, EndpointAddress, Event};

/// By what the computer knows us.
#[derive(Clone, Copy, Debug)]
pub struct Identity<'a> {
    pub vendor: u16,
    pub product: u16,
    /// As the computer shows it, of at most 30 characters.
    pub maker: &'a str,
    pub name: &'a str,
    /// At least twelve digits or letters from A to F, by the standard, and no
    /// two devices with the same.
    pub serial: &'a str,
}

/// Bytes of the longest answer: a text of 30 characters.
const ANSWER: usize = 62;
/// Bytes of the configuration with all that is in it.
const CONFIG: u8 = 32;

/// The requests that matter, as the first two bytes: kind and number.
mod request {
    /// Of the class: start anew, and the number of the last unit.
    pub const START_ANEW: [u8; 2] = [0x21, 0xFF];
    pub const LAST_UNIT: [u8; 2] = [0xA1, 0xFE];
}

/// What the requests and the data have to know of each other.
pub(crate) struct Flow {
    /// Nobody moves data, or touches the card for it.
    idle: Cell<bool>,
    stopped: Signal<NoopRawMutex, ()>,
    go: Signal<NoopRawMutex, ()>,
    /// Both ways are closed until the computer starts us anew.
    closed: Cell<bool>,
    /// Nothing begins any more.
    over: Cell<bool>,
}

impl Flow {
    pub fn new() -> Self {
        let (stopped, go) = (Signal::new(), Signal::new());
        Self { idle: Cell::new(true), stopped, go, closed: Cell::new(false), over: Cell::new(false) }
    }

    /// For the data: waits until the ways are open. False at the very end.
    pub async fn begin(&self) -> bool {
        self.idle.set(true);
        self.stopped.signal(());
        self.go.wait().await;
        self.idle.set(self.over.get());
        !self.over.get()
    }

    /// For the data: what came was no command.
    pub fn close(&self) {
        self.closed.set(true);
    }

    /// Closes the ways, and waits until the data has noticed. A sector that is
    /// on its way to the card gets there.
    async fn halt(&self, bus: &mut impl Bus, ways: [EndpointAddress; 2]) {
        for way in ways {
            if bus.endpoint_is_enabled(way) {
                bus.endpoint_set_enabled(way, false).await;
            }
        }
        while !self.idle.get() {
            self.stopped.wait().await;
        }
    }

    async fn start(&self, bus: &mut impl Bus, ways: [EndpointAddress; 2]) {
        self.halt(bus, ways).await;
        self.closed.set(false);
        for way in ways {
            bus.endpoint_set_enabled(way, true).await;
        }
        self.go.signal(());
    }

    /// The end, for both.
    pub async fn end(&self, bus: &mut impl Bus, ways: [EndpointAddress; 2]) {
        self.halt(bus, ways).await;
        self.over.set(true);
        self.go.signal(());
    }
}

/// The answers to the requests.
pub(crate) struct Control<'a> {
    id: &'a Identity<'a>,
    flow: &'a Flow,
    /// The data's endpoints: to the computer and from it.
    ways: [EndpointAddress; 2],
    is_configured: bool,
    is_asleep: bool,
}

impl<'a> Control<'a> {
    pub fn new(id: &'a Identity<'a>, flow: &'a Flow, ways: [EndpointAddress; 2]) -> Self {
        Self { id, flow, ways, is_configured: false, is_asleep: false }
    }

    /// A computer uses us now.
    pub fn is_used(&self) -> bool {
        self.is_configured && !self.is_asleep
    }

    pub async fn event(&mut self, bus: &mut impl Bus, e: Event) {
        match e {
            Event::Reset(_) | Event::PowerRemoved => (self.is_configured, self.is_asleep) = (false, false),
            Event::Suspend => self.is_asleep = true,
            Event::Resume => self.is_asleep = false,
            Event::Setup(s) => {
                self.is_asleep = false;
                self.setup(bus, s).await;
            }
            // That there is power, which the cable says better.
            _ => {}
        }
    }

    async fn setup(&mut self, bus: &mut impl Bus, s: [u8; 8]) {
        let [kind, number, low, high, index, _, ..] = s;
        let wanted = usize::from(u16::from_le_bytes([s[6], s[7]]));
        // Nothing that is sent to us this way has data behind it.
        if kind & 0x80 == 0 && wanted > 0 {
            return bus.control_reject().await;
        }
        let mut b = [0; ANSWER];
        let n = match [kind, number] {
            // Status: of us, of the one interface, of an endpoint.
            [0x80 | 0x81, 0] => Some(2),
            [0x82, 0] => {
                let way = self.way(index);
                b[0] = way.is_some_and(|w| bus.endpoint_is_stalled(w)).into();
                (way.is_some() || index & 0x7F == 0).then_some(2)
            }
            [0x80, 6] => self.describe(high, low, &mut b),
            [0x80, 8] => {
                b[0] = self.is_configured.into();
                Some(1)
            }
            [0x81, 10] => self.is_configured.then_some(1),
            request::LAST_UNIT => Some(1),
            _ => {
                return if self.order(bus, [kind, number], low, index).await {
                    if [kind, number] != [0, 5] {
                        bus.control_accept().await;
                    }
                } else {
                    bus.control_reject().await;
                };
            }
        };
        match n {
            Some(_) if wanted == 0 => bus.control_accept().await,
            // If the computer goes away meanwhile, the bus says so itself.
            Some(n) => _ = bus.control_data_in(&b[..n.min(wanted)], n < wanted).await,
            None => bus.control_reject().await,
        }
    }

    /// The endpoint for data with this address.
    fn way(&self, address: u8) -> Option<EndpointAddress> {
        self.ways.into_iter().find(|w| u8::from(*w) == address)
    }

    /// A request without data. False if it is none of ours.
    async fn order(&mut self, bus: &mut impl Bus, what: [u8; 2], value: u8, index: u8) -> bool {
        match (what, value) {
            // The address. It is answered with it.
            ([0, 5], 0..=127) => bus.control_accept_set_address(value).await,
            ([0, 9], 0) => {
                self.flow.halt(bus, self.ways).await;
                self.is_configured = false;
            }
            ([0, 9], 1) => {
                self.flow.start(bus, self.ways).await;
                self.is_configured = true;
            }
            ([1, 11], 0) | (request::START_ANEW, _) if self.is_configured && index == 0 => {
                self.flow.start(bus, self.ways).await;
            }
            // Opens an endpoint again, or closes it.
            ([2, 1 | 3], 0) => match self.way(index) {
                Some(way) if what[1] == 3 || !self.flow.closed.get() => {
                    bus.endpoint_set_stalled(way, what[1] == 3).await;
                }
                // Only starting anew does that now.
                Some(_) => {}
                None => return index & 0x7F == 0,
            },
            _ => return false,
        }
        true
    }

    /// Writes a descriptor. None if there is no such.
    fn describe(&self, kind: u8, which: u8, b: &mut [u8; ANSWER]) -> Option<usize> {
        let id = self.id;
        match (kind, which) {
            (1, 0) => {
                let (v, p) = (id.vendor.to_le_bytes(), id.product.to_le_bytes());
                let all = [18, 1, 0, 2, 0, 0, 0, PACKET as u8, v[0], v[1], p[0], p[1], 0, 1, 1, 2, 3, 1];
                b[..18].copy_from_slice(&all);
                Some(18)
            }
            (2, 0) => {
                let [to, from] = self.ways.map(u8::from);
                let all: [u8; CONFIG as usize] = [
                    // It takes up to 500 mA from the cable, as its serial port says too.
                    9,
                    2,
                    CONFIG,
                    0,
                    1,
                    1,
                    0,
                    0x80,
                    250, //
                    // Mass storage, SCSI, Bulk-Only.
                    9,
                    4,
                    0,
                    0,
                    2,
                    8,
                    6,
                    0x50,
                    0, //
                    7,
                    5,
                    to,
                    2,
                    PACKET as u8,
                    0,
                    0, //
                    7,
                    5,
                    from,
                    2,
                    PACKET as u8,
                    0,
                    0,
                ];
                b[..all.len()].copy_from_slice(&all);
                Some(all.len())
            }
            // The one language: English of the United States.
            (3, 0) => {
                b[..4].copy_from_slice(&[4, 3, 9, 4]);
                Some(4)
            }
            (3, 1..=3) => {
                let text = [id.maker, id.name, id.serial][usize::from(which) - 1];
                let mut n = 2;
                for (to, c) in b[2..].as_chunks_mut::<2>().0.iter_mut().zip(text.encode_utf16()) {
                    to.copy_from_slice(&c.to_le_bytes());
                    n += 2;
                }
                (b[0], b[1]) = (n as u8, 3);
                Some(n)
            }
            _ => None,
        }
    }
}

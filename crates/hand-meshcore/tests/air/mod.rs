//! Several nodes that share a radio channel, with range, loss and collisions, on a clock that runs as fast as it can.
#![allow(dead_code, reason = "each test file uses its own part")]

use hand_meshcore::model::{Freshness, Signal};
use hand_meshcore::*;
use std::cell::Cell;
use std::rc::Rc;

pub struct Dice(pub u64);
impl Dice {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn chance(&mut self, permille: u64) -> bool {
        (self.next() >> 32) % 1000 < permille
    }
}
impl Random for Dice {
    fn fill(&mut self, bytes: &mut [u8]) {
        bytes.fill_with(|| (self.next() >> 40) as u8);
    }
}

/// A generator that can be looked at while a node has it.
#[derive(Clone)]
pub struct Shared(pub Rc<Cell<u64>>);
impl Shared {
    pub fn new(state: u64) -> Self {
        Self(Rc::new(Cell::new(state)))
    }
}
impl Random for Shared {
    fn fill(&mut self, bytes: &mut [u8]) {
        let mut dice = Dice(self.0.get());
        dice.fill(bytes);
        self.0.set(dice.0);
    }
}

pub const UNIX: u32 = 1_800_000_000;
pub const STEP: u64 = 5;

/// Time on air with the US preset.
pub fn airtime_us(len: usize) -> u32 {
    const { assert!(presets::USA.frequency_hz == 910_525_000 && presets::USA.bandwidth_hz == 62_500) };
    let link = hand_radio::Link {
        frequency_hz: presets::USA.frequency_hz,
        bandwidth: hand_radio::Bandwidth::Khz62,
        spreading: hand_radio::Spreading::Sf7,
        coding: hand_radio::Coding::Of5,
        preamble: presets::USA.preamble(),
        sync_word: hand_radio::SYNC_PRIVATE,
    };
    link.airtime_us(len)
}

pub fn now(ms: u64) -> Now {
    Now { ms, unix: UNIX + (ms / 1000) as u32 }
}

/// Something with an antenna.
pub trait Station {
    /// Do what is due. Returns a packet to send. `busy`: somebody can be heard sending.
    fn step(&mut self, ms: u64, busy: bool) -> Option<Vec<u8>>;
    fn hear(&mut self, ms: u64, raw: &[u8], signal: Signal);
    fn sent(&mut self, ms: u64, airtime_us: u32);
}

pub type Ours = Node<Shared, 16, 4, 8, 4>;

/// Our node, with what happened to it written down.
pub struct Mine {
    pub node: Ours,
    pub random: Shared,
    pub log: Vec<String>,
}

pub fn config(name: &str) -> Config {
    let timing = Timing { empty_us: airtime_us(0), full_us: airtime_us(255) };
    Config { silent: false, ..Config::new(name, timing) }
}

pub fn identity(seed: u8) -> Identity {
    let mut bytes = [0; 32];
    bytes[31] = seed;
    Identity::from_seed(&bytes).unwrap()
}

impl Mine {
    pub fn new(name: &str, seed: u8) -> Self {
        Self::with(name, seed, seed as u64 + 77)
    }

    pub fn with(name: &str, seed: u8, random: u64) -> Self {
        let random = Shared::new(random);
        Self { node: Node::new(identity(seed), config(name), random.clone()), random, log: vec![] }
    }

    pub fn note(log: &mut Vec<String>, event: Event) {
        log.push(match event {
            Event::Advert { name, kind, hops, .. } => format!("advert {} {kind:?} {hops}", name.as_str()),
            Event::Text { from, text, direct, freshness, .. } => {
                // Marked, so that every test notices one that should be new.
                let mark = if freshness == Freshness::New { String::new() } else { format!("old {freshness:?} ") };
                format!("{mark}text {} {} {text}", from.0, if direct { "direct" } else { "flood" })
            }
            Event::Post { author, text, .. } => format!("post {:02x}{:02x} {text}", author[0], author[1]),
            Event::ChannelText { channel, sender, text, .. } => format!("channel {} {sender}: {text}", channel.0),
            Event::ChannelData { channel, format, data } => format!("data {} {format} {data:02x?}", channel.0),
            Event::Relayed { message, by } => format!("relayed {} {by:02x?}", message.0),
            Event::Delivered { message } => format!("delivered {}", message.0),
            Event::Failed { message } => format!("failed {}", message.0),
            Event::LoggedIn { contact, admin, .. } => format!("login {} {admin}", contact.0),
            Event::Reply { text, .. } => format!("reply {text}"),
            Event::Answer { request: Request::Status, data, .. } => {
                let status = Status::parse(data).unwrap();
                format!("answer Status {} mV, up {} s, {} received", status.battery_mv, status.uptime, status.received)
            }
            Event::Answer { request, data, .. } => format!("answer {request:?} {data:02x?}"),
            Event::PathFound { there, back, .. } => format!("path {there:02x?} {back:02x?}"),
            Event::NoAnswer { contact } => format!("no answer {}", contact.0),
            Event::Trace { snr, hashes, size, .. } => format!("trace {snr:?} {hashes:02x?} {size}"),
            Event::Nearby { key, snr_there, .. } => format!("nearby {:02x} {snr_there}", key.0[0]),
        });
    }

    pub fn count(&self, what: &str) -> usize {
        self.log.iter().filter(|l| l.starts_with(what)).count()
    }

    pub fn has(&self, what: &str) -> bool {
        self.count(what) > 0
    }

    pub fn id(&self, name: &str) -> ContactId {
        self.node
            .contacts()
            .find(|(_, c)| c.name.as_str() == name)
            .unwrap_or_else(|| panic!("{name}: {:?}", self.log))
            .0
    }
}

impl Station for Mine {
    fn step(&mut self, ms: u64, busy: bool) -> Option<Vec<u8>> {
        while let Some(event) = self.node.tick(now(ms)) {
            Self::note(&mut self.log, event);
        }
        let mut out = [0; MAX_PACKET];
        let len = self.node.outgoing(now(ms), &mut out)?;
        if busy {
            self.node.channel_busy(now(ms));
            return None;
        }
        Some(out[..len].to_vec())
    }
    fn hear(&mut self, ms: u64, raw: &[u8], signal: Signal) {
        if let Some(event) = self.node.receive(now(ms), raw, signal) {
            Self::note(&mut self.log, event);
        }
    }
    fn sent(&mut self, ms: u64, airtime_us: u32) {
        self.node.sent(now(ms), airtime_us);
    }
}

struct Transmission {
    from: usize,
    start: u64,
    end: u64,
    raw: Vec<u8>,
}

pub struct Air {
    pub ms: u64,
    /// Signal to noise in quarters of a decibel from one station to another, if in range.
    pub links: Vec<Vec<Option<i8>>>,
    pub loss_permille: u64,
    pub dice: Dice,
    current: Vec<Transmission>,
    pub transmissions: usize,
    pub collisions: usize,
    /// Everything sent, with the sender.
    pub record: Vec<(usize, Vec<u8>)>,
}

impl Air {
    pub fn new(stations: usize, links: &[(usize, usize)]) -> Self {
        let mut table = vec![vec![None; stations]; stations];
        for (i, (a, b)) in links.iter().enumerate() {
            (table[*a][*b], table[*b][*a]) = (Some(20 + i as i8), Some(30 - i as i8));
        }
        let dice = Dice(4242);
        Self {
            ms: 1000,
            links: table,
            loss_permille: 0,
            dice,
            current: vec![],
            transmissions: 0,
            collisions: 0,
            record: vec![],
        }
    }

    pub fn cut(&mut self, a: usize, b: usize) {
        (self.links[a][b], self.links[b][a]) = (None, None);
    }

    /// Let so many milliseconds pass.
    pub fn run(&mut self, stations: &mut [&mut dyn Station], ms: u64) {
        let end = self.ms + ms;
        while self.ms < end {
            self.ms += STEP;
            let now = self.ms;
            // What has ended arrives, unless something else was in the air at the same place.
            for done in self.current.iter().filter(|t| t.end > now - STEP && t.end <= now) {
                for (to, station) in stations.iter_mut().enumerate() {
                    if to == done.from {
                        station.sent(now, ((done.end - done.start) * 1000) as u32);
                        continue;
                    }
                    let Some(snr) = self.links[done.from][to] else { continue };
                    let disturbed = self.current.iter().any(|t| {
                        !core::ptr::eq(t, done)
                            && t.start < done.end
                            && t.end > done.start
                            && (t.from == to || self.links[t.from][to].is_some())
                    });
                    if disturbed {
                        self.collisions += 1;
                    } else if !self.dice.chance(self.loss_permille) {
                        let rssi_dbm = -110 + snr as i16 / 4;
                        station.hear(now, &done.raw, Signal { rssi_dbm, snr_quarter_db: snr });
                    }
                }
            }
            self.current.retain(|t| t.end + 5000 > now);
            for (at, station) in stations.iter_mut().enumerate() {
                let active = |t: &&Transmission| t.end > now;
                if self.current.iter().filter(active).any(|t| t.from == at) {
                    continue;
                }
                // Two stations that begin within one symbol or two do not notice each other.
                let busy = self
                    .current
                    .iter()
                    .filter(active)
                    .any(|t| self.links[t.from][at].is_some() && t.start + 2 * STEP <= now);
                if let Some(raw) = station.step(now, busy) {
                    let end = now + airtime_us(raw.len()).div_ceil(1000) as u64;
                    self.record.push((at, raw.clone()));
                    self.current.push(Transmission { from: at, start: now, end, raw });
                    self.transmissions += 1;
                }
            }
        }
    }
}

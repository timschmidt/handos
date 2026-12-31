//! Two Bluetooth controllers that hear each other, and nothing else: below
//! them no radio, above them real host stacks, or a test that plays a peer
//! byte by byte. Everything arrives at once and in order.

#![allow(dead_code, reason = "each test takes what it needs")]

use bt_hci_transport::{PacketKind, PacketToController, PacketToHost, ReadHciError, Transport};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::convert::Infallible;
use std::future::poll_fn;
use std::task::{Poll, Waker};

pub const HANDLE: u16 = 1;
/// Of an event: the other side ended it, the connection timed out.
pub const ENDED: u8 = 0x13;
pub const TIMED_OUT: u8 = 0x08;

#[derive(Debug)]
pub struct Broken;

impl core::fmt::Display for Broken {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("the packet cannot be read")
    }
}

impl std::error::Error for Broken {}

impl embedded_io::Error for Broken {
    fn kind(&self) -> embedded_io::ErrorKind {
        embedded_io::ErrorKind::Other
    }
}

impl From<ReadHciError<Infallible>> for Broken {
    fn from(_: ReadHciError<Infallible>) -> Self {
        Self
    }
}

#[derive(Default)]
struct Side {
    /// To the host, each with its kind in front.
    out: VecDeque<Vec<u8>>,
    waker: Option<Waker>,
    addr: [u8; 6],
    /// What it tells about itself, while it does.
    tells: Vec<u8>,
    heard: bool,
    scans: bool,
    calls: Option<[u8; 6]>,
    /// It wants to hear only of these.
    only: Option<Vec<[u8; 6]>>,
    accepts: Vec<[u8; 6]>,
    key: Option<[u8; 16]>,
    commands: Vec<u16>,
}

impl Side {
    fn give(&mut self, packet: Vec<u8>) {
        self.out.push_back(packet);
        if let Some(w) = self.waker.take() {
            w.wake();
        }
    }

    fn event(&mut self, code: u8, data: &[u8]) {
        let mut p = vec![PacketKind::Event as u8, code, data.len() as u8];
        p.extend_from_slice(data);
        self.give(p);
    }

    fn done(&mut self, op: u16, data: &[u8]) {
        let mut p = vec![1, op as u8, (op >> 8) as u8, 0];
        p.extend_from_slice(data);
        self.event(0x0e, &p);
    }

    fn begun(&mut self, op: u16) {
        self.event(0x0f, &[0, 1, op as u8, (op >> 8) as u8]);
    }
}

struct State {
    sides: [Side; 2],
    linked: bool,
    encrypted: bool,
    /// The link breaks when so many more packets have passed.
    breaks_after: Option<usize>,
    passed: usize,
    links: usize,
    /// The peer is heard at this address, whatever its host says.
    poses: Option<[u8; 6]>,
    dice: u64,
    hang_ups: usize,
    misses: usize,
    /// The central has begun one, and nobody is there.
    missed: bool,
}

pub struct Air(RefCell<State>);

/// Whose controller.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Who {
    Central = 0,
    Peer = 1,
}

impl Who {
    const fn other(self) -> Self {
        match self {
            Self::Central => Self::Peer,
            Self::Peer => Self::Central,
        }
    }
}

/// What a host stack gets.
#[derive(Clone, Copy)]
pub struct Radio<'a>(pub &'a Air, pub Who);

impl embedded_io::ErrorType for Radio<'_> {
    type Error = Broken;
}

impl Transport for Radio<'_> {
    async fn read<'a, P: PacketToHost<'a>>(&self, rx: &'a mut [u8]) -> Result<P, Broken> {
        let packet = self.0.next(self.1).await;
        let kind = match packet[0] {
            2 => PacketKind::AclData,
            _ => PacketKind::Event,
        };
        P::read_hci(kind, &mut &packet[1..], rx).map_err(|_| Broken)
    }

    async fn write<P: PacketToController>(&self, tx: &P) -> Result<(), Broken> {
        let mut bytes = vec![0; tx.size()];
        tx.write_hci(&mut bytes[..]).map_err(|_| Broken)?;
        match P::KIND {
            PacketKind::Cmd => self.0.command(self.1, &bytes),
            PacketKind::AclData => self.0.pass(self.1, &bytes),
            _ => {}
        }
        Ok(())
    }
}

impl Air {
    /// `seed`: what both controllers throw as dice begins there.
    pub fn new(seed: u64) -> Self {
        let mut sides = [Side::default(), Side::default()];
        sides[0].addr = [1, 0, 0, 0, 0, 0xc0];
        sides[1].addr = [2, 0, 0, 0, 0, 0xc0];
        let state = State {
            sides,
            linked: false,
            encrypted: false,
            breaks_after: None,
            passed: 0,
            links: 0,
            poses: None,
            dice: seed | 1,
            hang_ups: 0,
            misses: 0,
            missed: false,
        };
        Self(RefCell::new(state))
    }

    pub fn break_after(&self, packets: Option<usize>) {
        self.0.borrow_mut().breaks_after = packets;
    }

    /// How many packets of data went either way.
    pub fn passed(&self) -> usize {
        self.0.borrow().passed
    }

    pub fn pose(&self, address: Option<[u8; 6]>) {
        self.0.borrow_mut().poses = address;
    }

    /// How many connections there were.
    pub fn links(&self) -> usize {
        self.0.borrow().links
    }

    pub fn is_linked(&self) -> bool {
        self.0.borrow().linked
    }

    pub fn is_encrypted(&self) -> bool {
        self.0.borrow().encrypted
    }

    pub fn is_scanning(&self) -> bool {
        self.0.borrow().sides[0].scans
    }

    /// Whether the host of `who` has given this command.
    pub fn was_told(&self, who: Who, op: u16) -> bool {
        self.0.borrow().sides[who as usize].commands.contains(&op)
    }

    /// The peer without a host: it tells about itself like this from now on.
    pub fn tell(&self, data: &[u8]) {
        let mut s = self.0.borrow_mut();
        s.sides[1].tells = data.to_vec();
        s.sides[1].heard = true;
        s.meet();
    }

    pub async fn next(&self, who: Who) -> Vec<u8> {
        poll_fn(|cx| {
            let side = &mut self.0.borrow_mut().sides[who as usize];
            match side.out.pop_front() {
                Some(p) => Poll::Ready(p),
                None => {
                    side.waker = Some(cx.waker().clone());
                    Poll::Pending
                }
            }
        })
        .await
    }

    /// The peer without a host: the next whole message, with its channel.
    pub async fn hear(&self) -> (u16, Vec<u8>) {
        let mut whole: Vec<u8> = Vec::new();
        loop {
            let p = self.next(Who::Peer).await;
            if p[0] != PacketKind::AclData as u8 {
                continue;
            }
            whole.extend_from_slice(&p[5..]);
            if whole.len() >= 4 {
                let want = usize::from(u16::from_le_bytes([whole[0], whole[1]]));
                if whole.len() >= 4 + want {
                    return (u16::from_le_bytes([whole[2], whole[3]]), whole[4..4 + want].to_vec());
                }
            }
        }
    }

    /// The peer without a host says something on a channel.
    pub fn say(&self, channel: u16, data: &[u8]) {
        let mut p = (data.len() as u16).to_le_bytes().to_vec();
        p.extend_from_slice(&channel.to_le_bytes());
        p.extend_from_slice(data);
        self.piece(true, &p);
    }

    /// One packet of the peer, as it is: the first of a message, or more of it.
    pub fn piece(&self, first: bool, data: &[u8]) {
        let head = HANDLE | if first { 0 } else { 0x1000 };
        let mut p = head.to_le_bytes().to_vec();
        p.extend_from_slice(&(data.len() as u16).to_le_bytes());
        p.extend_from_slice(data);
        self.pass(Who::Peer, &p);
    }

    /// So often the peer ends the connection when it is to be encrypted.
    pub fn hang_up(&self, times: usize) {
        self.0.borrow_mut().hang_ups = times;
    }

    /// So often a connection does not come about: the controller of the central
    /// tells of one, and the peer knows nothing of it.
    pub fn miss(&self, times: usize) {
        self.0.borrow_mut().misses = times;
    }

    /// Any packet for the host of the central, with its kind in front.
    pub fn raw(&self, packet: &[u8]) {
        self.0.borrow_mut().sides[0].give(packet.to_vec());
    }

    pub fn end(&self, why: u8) {
        self.0.borrow_mut().end(why);
    }

    /// The controller of the central has no current any more.
    pub fn stop(&self) {
        let mut s = self.0.borrow_mut();
        s.end(TIMED_OUT);
        let side = &mut s.sides[0];
        (side.scans, side.calls) = (false, None);
        side.out.clear();
    }

    fn pass(&self, from: Who, packet: &[u8]) {
        let mut s = self.0.borrow_mut();
        s.notice(from);
        if !s.linked {
            return;
        }
        s.passed += 1;
        let mut p = vec![PacketKind::AclData as u8];
        p.extend_from_slice(packet);
        // What a host sends as the first piece arrives as one that was
        // complete at the start: 0b00 becomes 0b10.
        if p[2] & 0x30 == 0 {
            p[2] |= 0x20;
        }
        s.sides[from.other() as usize].give(p);
        s.sides[from as usize].event(0x13, &[1, HANDLE as u8, 0, 1, 0]);
        if let Some(n) = s.breaks_after.as_mut() {
            *n = n.saturating_sub(1);
            if *n == 0 {
                s.breaks_after = None;
                s.end(TIMED_OUT);
            }
        }
    }

    fn command(&self, who: Who, c: &[u8]) {
        let mut s = self.0.borrow_mut();
        s.notice(who);
        let op = u16::from_le_bytes([c[0], c[1]]);
        let data = &c[3..];
        let me = who as usize;
        s.sides[me].commands.push(op);
        match op {
            0x0c03 => {
                if s.linked {
                    s.end(ENDED);
                }
                let side = &mut s.sides[me];
                (side.heard, side.scans, side.calls) = (false, false, None);
                side.done(op, &[]);
            }
            0x0406 => {
                s.sides[me].begun(op);
                s.end(data[2]);
            }
            0x1009 => {
                let a = s.sides[me].addr;
                s.sides[me].done(op, &a);
            }
            0x2002 => s.sides[me].done(op, &[251, 0, 4]),
            0x2005 => {
                let poses = s.poses.filter(|_| who == Who::Peer);
                s.sides[me].addr = poses.unwrap_or(data[..6].try_into().unwrap());
                s.sides[me].done(op, &[]);
            }
            0x2008 => {
                s.sides[me].tells = data[1..1 + usize::from(data[0])].to_vec();
                s.sides[me].done(op, &[]);
            }
            0x200a => {
                s.sides[me].heard = data[0] != 0;
                s.sides[me].done(op, &[]);
                s.meet();
            }
            0x200b => {
                let only = (data[6] & 1 != 0).then(|| s.sides[me].accepts.clone());
                s.sides[me].only = only;
                s.sides[me].done(op, &[]);
            }
            0x2010 => {
                s.sides[me].accepts.clear();
                s.sides[me].done(op, &[]);
            }
            0x2011 => {
                s.sides[me].accepts.push(data[1..7].try_into().unwrap());
                s.sides[me].done(op, &[]);
            }
            0x200c => {
                s.sides[me].scans = data[0] != 0;
                s.sides[me].done(op, &[]);
                s.meet();
            }
            0x200d => {
                s.sides[me].calls = Some(data[6..12].try_into().unwrap());
                s.sides[me].begun(op);
                s.meet();
            }
            0x200e => {
                s.sides[me].done(op, &[]);
                if s.sides[me].calls.take().is_some() {
                    // Cancelled: an event for a connection that is none.
                    let mut e = [0; 19];
                    (e[0], e[1]) = (1, 0x02);
                    s.sides[me].event(0x3e, &e);
                }
            }
            0x200f => s.sides[me].done(op, &[8]),
            0x2013 => {
                s.sides[me].begun(op);
                let mut e = vec![3, 0, HANDLE as u8, 0];
                e.extend_from_slice(&data[4..10]);
                s.sides.iter_mut().for_each(|x| x.event(0x3e, &e));
            }
            0x2018 => {
                // Knuth's, enough for a test.
                s.dice = s.dice.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                let d = s.dice.to_le_bytes();
                s.sides[me].done(op, &d);
            }
            0x2019 if !s.linked => s.sides[me].begun(op),
            0x2019 if s.hang_ups > 0 => {
                s.hang_ups -= 1;
                s.sides[me].begun(op);
                s.sides[me].event(0x08, &[0x13, HANDLE as u8, 0, 0]);
                s.end(0x13);
            }
            0x2019 => {
                s.sides[me].begun(op);
                s.sides[me].key = Some(data[12..28].try_into().unwrap());
                let mut e = vec![5, HANDLE as u8, 0];
                e.extend_from_slice(&data[2..12]);
                s.sides[who.other() as usize].event(0x3e, &e);
            }
            0x201a => {
                s.sides[me].done(op, &data[..2]);
                let key: [u8; 16] = data[2..18].try_into().unwrap();
                if s.sides[who.other() as usize].key == Some(key) {
                    s.secure(true);
                } else {
                    // Nobody understands what is encrypted with another key.
                    s.end(0x3d);
                }
            }
            0x201b => {
                s.sides[me].done(op, &data[..2]);
                s.secure(false);
            }
            _ => s.sides[me].done(op, &[]),
        }
    }

    /// Of a peer without a host: the key that the central gave its controller.
    pub fn key_of_central(&self) -> Option<[u8; 16]> {
        self.0.borrow().sides[0].key
    }

    /// Of a peer without a host: answers the wish for encryption.
    pub fn secure(&self, good: bool) {
        self.0.borrow_mut().secure(good);
    }
}

impl State {
    /// The controller has waited for an answer for a while.
    fn notice(&mut self, who: Who) {
        if who == Who::Central && core::mem::take(&mut self.missed) {
            self.sides[0].event(0x05, &[0, HANDLE as u8, 0, 0x3e]);
        }
    }

    /// Whoever looks hears whoever tells, and whoever calls gets it.
    fn meet(&mut self) {
        for i in 0..2 {
            let other = 1 - i;
            if !self.sides[other].heard || self.linked {
                continue;
            }
            let (addr, tells) = (self.sides[other].addr, self.sides[other].tells.clone());
            if self.sides[i].scans && self.sides[i].only.as_ref().is_none_or(|o| o.contains(&addr)) {
                let mut e = vec![2, 1, 0, 1];
                e.extend_from_slice(&addr);
                e.push(tells.len() as u8);
                e.extend_from_slice(&tells);
                e.push(0xc4);
                self.sides[i].event(0x3e, &e);
            }
            if self.sides[i].calls == Some(addr) {
                self.sides[i].calls = None;
                if self.misses > 0 {
                    self.misses -= 1;
                    self.links += 1;
                    let mut e = vec![1, 0, HANDLE as u8, 0, 0, 1];
                    e.extend_from_slice(&addr);
                    e.extend_from_slice(&[24, 0, 0, 0, 200, 0, 0]);
                    self.sides[i].event(0x3e, &e);
                    self.missed = true;
                    continue;
                }
                self.sides[other].heard = false;
                (self.linked, self.encrypted) = (true, false);
                self.links += 1;
                for (side, role, peer) in [(i, 0, addr), (other, 1, self.sides[i].addr)] {
                    let own = self.sides[side].addr;
                    let is_private = |a: [u8; 6]| a[5] >> 6 == 1;
                    let new = is_private(own) || is_private(peer);
                    let mut e = vec![if new { 10 } else { 1 }, 0, HANDLE as u8, 0, role, 1];
                    e.extend_from_slice(&peer);
                    // The newer event also tells which addresses were made up.
                    if new {
                        e.extend_from_slice(&if is_private(own) { own } else { [0; 6] });
                        e.extend_from_slice(&[0; 6]);
                    }
                    e.extend_from_slice(&[24, 0, 0, 0, 200, 0, 0]);
                    self.sides[side].event(0x3e, &e);
                }
            }
        }
    }

    fn secure(&mut self, good: bool) {
        self.encrypted = good;
        let e = [if good { 0 } else { 0x06 }, HANDLE as u8, 0, good.into()];
        let sides = if good { 0..2 } else { 0..1 };
        self.sides[sides].iter_mut().for_each(|s| s.event(0x08, &e));
    }

    fn end(&mut self, why: u8) {
        if core::mem::take(&mut self.linked) {
            self.encrypted = false;
            for s in &mut self.sides {
                s.key = None;
                // What did not arrive yet is lost.
                s.out.retain(|p| p[0] != PacketKind::AclData as u8);
                s.event(0x05, &[0, HANDLE as u8, 0, why]);
            }
        }
    }
}

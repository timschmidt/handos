//! Two sides, and a clock that a test moves.
#![allow(dead_code, reason = "each test file uses some of it")]

use hand_wg::tunnel::{BEFORE, Stamps, around};
use hand_wg::{Conf, Endpoint, Heard, Net, Tunnel, public_key};

pub const A: Endpoint = Endpoint { ip: [192, 0, 2, 1], port: 1000 };
pub const B: Endpoint = Endpoint { ip: [192, 0, 2, 2], port: 51820 };
pub const IP_A: [u8; 4] = [10, 9, 0, 2];
pub const IP_B: [u8; 4] = [10, 9, 0, 1];

/// Random enough for a test, and the same each time.
pub struct Dice(pub u64);

impl Dice {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 16
    }
    pub fn fill(&mut self, b: &mut [u8]) {
        b.iter_mut().for_each(|b| *b = self.next() as u8);
    }
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

pub fn conf(private: [u8; 32], peer: [u8; 32], shared: [u8; 32], ip: [u8; 4], other: [u8; 4]) -> Conf {
    let mut c = Conf::default();
    (c.private, c.peer, c.shared, c.port) = (private, public_key(&peer), shared, 51820);
    c.address = Net { ip, bits: 24 };
    assert!(c.set_host("vpn.example.org") && c.add_net(Net { ip: other, bits: 32 }));
    c
}

/// An IPv4 packet with `n` bytes behind its head.
pub fn packet(from: [u8; 4], to: [u8; 4], n: usize) -> Vec<u8> {
    let mut p = vec![0x45, 0, 0, 0, 0, 0, 0, 0, 64, 17, 0, 0];
    p.extend(from);
    p.extend(to);
    p.extend((0..n).map(|i| i as u8));
    let len = p.len() as u16;
    p[2..4].copy_from_slice(&len.to_be_bytes());
    p
}

pub struct Side {
    pub t: Tunnel,
    pub at: Endpoint,
    pub dice: Dice,
    pub got: Vec<Vec<u8>>,
}

impl Side {
    pub fn new(c: &Conf, at: Endpoint, to: Option<Endpoint>, seed: u64) -> Self {
        let mut t = Tunnel::new(c, Stamps::new(1_800_000_000, 0)).unwrap();
        if let Some(to) = to {
            t.moved(0, to);
        }
        Self { t, at, dice: Dice(seed), got: Vec::new() }
    }

    /// All that is due now.
    pub fn out(&mut self, now: u64) -> Vec<Vec<u8>> {
        let mut all = Vec::new();
        let mut buf = [0; 200];
        let dice = &mut self.dice;
        while let Some(n) = self.t.poll(now, &mut buf, &mut |b| dice.fill(b)) {
            all.push(buf[..n].to_vec());
            assert!(all.len() < 5, "it goes on and on");
        }
        all
    }

    pub fn send(&mut self, now: u64, p: &[u8]) -> Option<Vec<u8>> {
        let mut buf = vec![0xee; around(p.len())];
        buf[BEFORE..BEFORE + p.len()].copy_from_slice(p);
        let n = self.t.send(now, &mut buf, p.len())?;
        buf.truncate(n);
        Some(buf)
    }

    /// The answer, if there is one at once. A packet goes to `got`.
    pub fn take(&mut self, now: u64, from: Endpoint, m: &[u8]) -> Option<Vec<u8>> {
        let (mut m, mut out) = (m.to_vec(), [0; 200]);
        let dice = &mut self.dice;
        match self.t.receive(now, from, &mut m, &mut out, &mut |b| dice.fill(b)) {
            Heard::Nothing => None,
            Heard::Reply(n) => Some(out[..n].to_vec()),
            Heard::Packet(n) => {
                self.got.push(m[..n].to_vec());
                None
            }
        }
    }
}

/// `a` begins, `b` only answers.
pub fn pair(shared: [u8; 32]) -> (Side, Side) {
    let (a, b) = ([1; 32], [2; 32]);
    let a = Side::new(&conf(a, b, shared, IP_A, IP_B), A, Some(B), 1);
    let b = Side::new(&conf([2; 32], [1; 32], shared, IP_B, IP_A), B, None, 2);
    (a, b)
}

/// Carries everything both ways until nobody has anything more to say.
pub fn talk(now: u64, a: &mut Side, b: &mut Side) -> usize {
    let mut count = 0;
    loop {
        let before = count;
        for m in a.out(now) {
            count += 1;
            if let Some(r) = b.take(now, a.at, &m) {
                count += 1;
                if let Some(r) = a.take(now, b.at, &r) {
                    count += 1;
                    b.take(now, a.at, &r);
                }
            }
        }
        for m in b.out(now) {
            count += 1;
            if let Some(r) = a.take(now, b.at, &m) {
                count += 1;
                if let Some(r) = b.take(now, a.at, &r) {
                    count += 1;
                    a.take(now, b.at, &r);
                }
            }
        }
        if count == before {
            return count;
        }
        assert!(count < 50, "they never end");
    }
}

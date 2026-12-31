//! Against the WireGuard of the Linux kernel, in a network namespace of the
//! test's own. The kernel answers pings inside the tunnel, so nothing else is
//! needed behind it.

mod common;
use common::{Dice, conf};
use hand_testkit::netns::{is_outside, kernel_wg};
use hand_wg::conf::write_key;
use hand_wg::tunnel::{BEFORE, Stamps, State, around};
use hand_wg::{Conf, Endpoint, Heard, Tunnel, public_key};
use std::net::UdpSocket;
use std::time::{Duration, Instant};

const OURS: [u8; 4] = [10, 9, 0, 2];
const THEIRS: [u8; 4] = [10, 9, 0, 1];
const PORT: u16 = 51820;

struct Us {
    t: Tunnel,
    socket: UdpSocket,
    dice: Dice,
    start: Instant,
    got: Vec<Vec<u8>>,
}

fn key(k: [u8; 32]) -> String {
    String::from_utf8(write_key(&k).to_vec()).unwrap()
}

/// The kernel as the other side, and we with a tunnel to it.
fn both(shared: [u8; 32], stamps: Stamps) -> Us {
    let (ours, theirs) = ([0x41; 32], [0x42; 32]);
    let secret = if shared == [0; 32] { String::new() } else { key(shared) };
    let peer = key(public_key(&ours));
    kernel_wg(&["set", "wg0", &key(theirs), "51820", &peer, &secret, "10.9.0.2/32", "10.9.0.1/24"]);
    Us::new(&conf(ours, theirs, shared, OURS, THEIRS), stamps)
}

impl Us {
    fn new(c: &Conf, stamps: Stamps) -> Self {
        let mut t = Tunnel::new(c, stamps).unwrap();
        t.moved(0, Endpoint { ip: [127, 0, 0, 1], port: PORT });
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
        Self { t, socket: Self::socket(), dice: Dice(seed.into()), start: Instant::now(), got: Vec::new() }
    }

    fn socket() -> UdpSocket {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        s.set_read_timeout(Some(Duration::from_millis(2))).unwrap();
        s
    }

    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    fn put(&self, m: &[u8]) {
        self.put_to(self.t.endpoint().unwrap(), m);
    }

    fn put_to(&self, to: Endpoint, m: &[u8]) {
        self.socket.send_to(m, (std::net::Ipv4Addr::from(to.ip), to.port)).unwrap();
    }

    /// One round: what is due goes out, and what is there comes in.
    fn step(&mut self) {
        let (now, mut out) = (self.now(), [0; 200]);
        while let Some(n) = self.t.poll(now, &mut out, &mut |b| self.dice.fill(b)) {
            self.put(&out[..n]);
        }
        let mut m = [0; 2000];
        let Ok((n, from)) = self.socket.recv_from(&mut m) else { return };
        let std::net::SocketAddr::V4(from) = from else { panic!() };
        let from = Endpoint { ip: from.ip().octets(), port: from.port() };
        match self.t.receive(now, from, &mut m[..n], &mut out, &mut |b| self.dice.fill(b)) {
            Heard::Nothing => {}
            Heard::Reply(n) => self.put_to(from, &out[..n]),
            Heard::Packet(n) => self.got.push(m[..n].to_vec()),
        }
    }

    fn until(&mut self, ms: u64, mut done: impl FnMut(&Self) -> bool) -> bool {
        let end = self.now() + ms;
        while self.now() < end {
            self.step();
            if done(self) {
                return true;
            }
        }
        false
    }

    /// Seals a ping with `n` bytes in it.
    fn sealed_ping(&mut self, nr: u16, n: usize) -> Option<Vec<u8>> {
        let p = ping(nr, n);
        let mut m = vec![0; around(p.len())];
        m[BEFORE..BEFORE + p.len()].copy_from_slice(&p);
        let n = self.t.send(self.now(), &mut m, p.len())?;
        m.truncate(n);
        Some(m)
    }

    /// The kernel answers it.
    fn pings(&mut self, nr: u16, n: usize) -> bool {
        self.got.clear();
        let Some(m) = self.sealed_ping(nr, n) else { return false };
        self.put(&m);
        self.until(2_000, |u| u.got.iter().any(|p| is_answer(p, nr, n)))
    }
}

fn sum(b: &[u8]) -> [u8; 2] {
    let mut s: u32 = b.chunks(2).map(|c| u32::from(u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]))).sum();
    while s > 0xffff {
        s = (s >> 16) + (s & 0xffff);
    }
    (!(s as u16)).to_be_bytes()
}

fn ping(nr: u16, n: usize) -> Vec<u8> {
    let mut p = common::packet(OURS, THEIRS, 8 + n);
    p[9] = 1;
    let head = sum(&p[..20]);
    p[10..12].copy_from_slice(&head);
    p[20..28].copy_from_slice(&[8, 0, 0, 0, 7, 7, (nr >> 8) as u8, nr as u8]);
    let body = sum(&p[20..]);
    p[22..24].copy_from_slice(&body);
    p
}

fn is_answer(p: &[u8], nr: u16, n: usize) -> bool {
    p.len() == 28 + n && p[20] == 0 && p[26..28] == nr.to_be_bytes() && p[28..] == ping(nr, n)[28..]
}

#[test]
#[cfg_attr(not(feature = "tools"), ignore = "needs unshare and the kernel's WireGuard: --features tools")]
fn it_talks_to_the_kernel() {
    if is_outside("it_talks_to_the_kernel") {
        return;
    }
    let mut us = both([0; 32], Stamps::new(1_800_000_000, 0));
    assert!(us.until(3_000, |u| u.t.is_ready(u.now())), "no handshake");
    for (nr, n) in [0, 1, 3, 4, 5, 100, 1000, 1391, 1392].into_iter().enumerate() {
        assert!(us.pings(nr as u16, n), "{n} bytes");
    }
    // The same datagram again gets no second answer; nor does a damaged one.
    let m = us.sealed_ping(100, 9).unwrap();
    us.got.clear();
    us.put(&m);
    us.put(&m);
    let mut bad = us.sealed_ping(101, 9).unwrap();
    bad[20] ^= 1;
    us.put(&bad);
    us.until(500, |_| false);
    assert_eq!(us.got.len(), 1);
    // A thousand, as fast as they go, and in the wrong order by eights.
    let all: Vec<_> = (0..1000).map(|i| us.sealed_ping(1000 + i, 64).unwrap()).collect();
    us.got.clear();
    for eight in all.chunks(8) {
        eight.iter().rev().for_each(|m| us.put(m));
        eight.iter().for_each(|_| us.step());
    }
    us.until(1_000, |u| u.got.len() == 1000);
    assert_eq!(us.got.len(), 1000);
    // Our address changes, and the kernel follows without a handshake.
    us.socket = Us::socket();
    assert!(us.pings(5_000, 20));
    let port = us.socket.local_addr().unwrap().port();
    let shown = kernel_wg(&["show", "wg0"]);
    assert!(shown.contains(&format!("endpoint=127.0.0.1:{port} ")), "{shown}");
}

/// With the preshared key, and with the kernel as the one that begins.
#[test]
#[cfg_attr(not(feature = "tools"), ignore = "needs unshare and the kernel's WireGuard: --features tools")]
fn the_kernel_begins() {
    if is_outside("the_kernel_begins") {
        return;
    }
    let mut us = both([0x55; 32], Stamps::new(1_800_000_000, 0));
    // We are there, but silent.
    us.t.lost();
    let at = us.socket.local_addr().unwrap().to_string();
    kernel_wg(&["want", "wg0", &key(public_key(&[0x41; 32])), &at]);
    let mut pinging = std::process::Command::new("ping");
    let mut pinging = pinging.args(["-c", "3", "-i", "0.3", "10.9.0.2"]).spawn().unwrap();
    assert!(us.until(5_000, |u| u.t.agreed().is_some()), "it did not begin");
    us.until(300, |_| false);
    // Its pings came out, and now we have a session to send with as well.
    assert!(us.got.iter().any(|p| p[20] == 8));
    us.t.moved(us.now(), Endpoint { ip: [127, 0, 0, 1], port: PORT });
    assert!(us.pings(1, 50));
    _ = pinging.wait();
}

/// Its receiver forgets nothing: after a restart with a wrong clock only a time
/// behind the last one helps.
#[test]
#[cfg_attr(not(feature = "tools"), ignore = "needs unshare and the kernel's WireGuard: --features tools")]
fn the_kernel_after_a_restart() {
    if is_outside("the_kernel_after_a_restart") {
        return;
    }
    let first = Stamps::new(1_800_000_000, 0);
    let mut us = both([7; 32], first);
    assert!(us.until(3_000, |u| u.t.is_ready(u.now())));
    let c = conf([0x41; 32], [0x42; 32], [7; 32], OURS, THEIRS);
    let mut lost = Us::new(&c, Stamps::new(60, 0));
    assert!(!lost.until(1_500, |u| u.t.is_ready(u.now())), "an old time was taken");
    let mut again = Us::new(&c, Stamps::new(60, first.end()));
    assert!(again.until(3_000, |u| u.t.is_ready(u.now())), "a later time was refused");
    assert!(again.pings(1, 8));
}

/// Seven minutes, in which the keys change three times. By hand:
/// `cargo test -p hand-wg --features tools --test kernel -- --ignored seven`
#[test]
#[ignore = "takes seven minutes"]
fn seven_minutes_with_the_kernel() {
    if is_outside("seven_minutes_with_the_kernel") {
        return;
    }
    let mut us = both([7; 32], Stamps::new(1_800_000_000, 0));
    assert!(us.until(3_000, |u| u.t.is_ready(u.now())));
    let (mut agreed, mut changes, mut lost) = (us.t.agreed(), 0, 0);
    for nr in 0..840 {
        lost += u32::from(!us.pings(nr, 100));
        us.until(500, |_| false);
        if us.t.agreed() != agreed {
            (agreed, changes) = (us.t.agreed(), changes + 1);
        }
        assert_eq!(us.t.state(us.now()), State::Up);
    }
    println!("{changes} changes of keys, {lost} pings lost");
    assert!((3..=4).contains(&changes) && lost == 0);
}

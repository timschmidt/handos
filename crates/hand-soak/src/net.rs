//! What comes over the network: HTTP, time, lists, addresses, saved networks, and SSH.
use crate::Target;
use crate::damage::Dice;
use crate::samples::files;
use embassy_futures::block_on;
use embedded_io_async::{ErrorKind, ErrorType, Read, Write};
use embedded_nal_async::{AddrType, ConnectedUdp, Dns, TcpConnect};
use hand_net::http::{Buffers, Client, Get};
use hand_net::tiles::Purpose::Keep;
use hand_net::{maps, portal, sntp, tiles, tls, url, wifi};
use hand_ssh::key::PrivateKey;
use hand_ssh::known::{self, KnownHost};
use hand_ssh::{Client as Ssh, Config, Event, Memory, Open};
use std::cell::{Cell, RefCell};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

pub fn targets() -> Vec<Target> {
    const HTTP: &[&[u8]] = &[
        b"\r\n",
        b"\r\n\r\n",
        b"HTTP/1.1 200 OK\r\n",
        b"HTTP/1.1 206 P\r\n",
        b"HTTP/1.1 302 F\r\n",
        b"Content-Length: ",
        b"Content-Length: 18446744073709551615\r\n",
        b"Content-Range: bytes 0-15/16\r\n",
        b"Transfer-Encoding: chunked\r\n",
        b"Location: ",
        b"ffffffffffffffff\r\n",
        b"Cache-Control: max-age=99999999999\r\n",
        b"ETag: \"",
        b"0\r\n\r\n",
    ];
    vec![
        Target { name: "net-http", samples: answers, most: 32 << 10, words: HTTP, run: http },
        Target {
            name: "net-tls",
            samples: records,
            most: 40 << 10,
            words: &[b"\x16\x03\x03", b"\x15\x03\x03", b"\x14\x03\x03\0\x01\x01", b"\x02\0\0"],
            run: https,
        },
        Target { name: "net-time", samples: times, most: 200, words: &[], run: time },
        Target {
            name: "net-text",
            samples: texts,
            most: 4 << 10,
            words: &[
                b"http://",
                b"https://",
                b"..",
                b"//",
                b"%",
                b"[::1]",
                b":99999",
                b"{z}",
                b"{x}",
                b".hmap",
                b".pmtiles",
                b"\n",
            ],
            run: text,
        },
        Target { name: "net-wifi", samples: networks, most: 1 << 10, words: &[], run: network },
        Target {
            name: "ssh-files",
            samples: || {
                files(&[
                    "hand-ssh/tests/data/plain",
                    "hand-ssh/tests/data/ecdsa",
                    "hand-ssh/tests/data/key.pub",
                    "hand-ssh/tests/data/known_hosts",
                    "hand-ssh/tests/data/hashed_hosts",
                ])
            },
            most: 8 << 10,
            words: &[b"|1|", b"ssh-ed25519 ", b"AAAA", b"=", b"\n", b"*", b"[", b"]:", b"@revoked ", b"-----"],
            run: ssh_files,
        },
        Target {
            name: "ssh-start",
            samples: greetings,
            most: 16 << 10,
            words: &[b"SSH-2.0-", b"\r\n", b",", b"ssh-ed25519", b"kex-strict-s-v00@openssh.com"],
            run: ssh_start,
        },
        Target {
            name: "ssh-packets",
            samples: packets,
            most: 4 << 10,
            words: &[
                b"\0\0\0\x07session",
                b"\0\0\0\x0bexit-status",
                b"\0\0\0\x0bexit-signal",
                b"\xff\xff\xff\xff",
                b"\0\0\0\0",
            ],
            run: ssh_packet,
        },
    ]
}

// -- A connection on which everything has arrived already

/// Gives its bytes in pieces, then the end. Takes everything.
struct Script<'d> {
    rest: &'d [u8],
    piece: usize,
    sent: Option<&'d RefCell<Vec<u8>>>,
}

impl ErrorType for Script<'_> {
    type Error = ErrorKind;
}

impl Read for Script<'_> {
    async fn read(&mut self, out: &mut [u8]) -> Result<usize, ErrorKind> {
        let n = out.len().min(self.rest.len()).min(self.piece);
        let (now, later) = self.rest.split_at(n);
        out[..n].copy_from_slice(now);
        self.rest = later;
        Ok(n)
    }
}

impl Write for Script<'_> {
    async fn write(&mut self, data: &[u8]) -> Result<usize, ErrorKind> {
        if let Some(s) = self.sent {
            s.borrow_mut().extend_from_slice(data);
        }
        Ok(data.len())
    }
    async fn flush(&mut self) -> Result<(), ErrorKind> {
        Ok(())
    }
}

/// Every name is one machine, and every connection to it gives the next third of the data.
struct Net<'d>(&'d [u8], Cell<usize>);

impl TcpConnect for Net<'_> {
    type Error = ErrorKind;
    type Connection<'a>
        = Script<'a>
    where
        Self: 'a;

    async fn connect<'a>(&'a self, _: SocketAddr) -> Result<Script<'a>, ErrorKind> {
        let n = self.1.replace(self.1.get() + 1);
        if n > 5 {
            return Err(ErrorKind::ConnectionRefused);
        }
        let from = if n == 0 { 0 } else { self.0.len() * (n % 3) / 3 };
        Ok(Script { rest: &self.0[from..], piece: 1 + self.0.len() % 700, sent: None })
    }
}

impl Dns for Net<'_> {
    type Error = ErrorKind;

    async fn get_host_by_name(&self, _: &str, _: AddrType) -> Result<IpAddr, ErrorKind> {
        Ok(Ipv4Addr::LOCALHOST.into())
    }
    async fn get_host_by_address(&self, _: IpAddr, _: &mut [u8]) -> Result<usize, ErrorKind> {
        Err(ErrorKind::Unsupported)
    }
}

// -- HTTP

const LIST: &str = "1234 e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855 Ridge.hmap\n77 - World map.pmtiles\nnonsense\n";

fn answers() -> Vec<Vec<u8>> {
    let chunked = "HTTP/1.1 206 Partial\r\nETag: \"abc\"\r\nCache-Control: public, max-age=60\r\n\
        Content-Range: bytes 0-15/16\r\nTransfer-Encoding: chunked\r\n\r\n8\r\n01234567\r\n8;x=y\r\n89abcdef\r\n0\r\nA: b\r\n\r\n";
    let list = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{LIST}", LIST.len());
    let away = "HTTP/1.1 302 Found\r\nLocation: /b/../c?d\r\nContent-Length: 4\r\n\r\ngone";
    let early = "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.0 200 OK\r\nETag: W/\"x\"\r\nConnection: close\r\n\r\nto the end";
    let all = [away, &list, chunked].concat();
    [chunked, &list, away, early, &all].map(|s| s.as_bytes().to_vec()).into()
}

fn http(data: &[u8]) {
    let net = Net(data, Cell::new(0));
    let mut buffers = Box::new(Buffers::new());
    let mut c = Client::plain(&net, &net, &mut buffers);
    let mut out = [0; 64];
    block_on(async {
        for (most, get) in [
            (usize::MAX, Get::new("http://a.example/x", Keep)),
            (16, Get::new("http://a.example/x", Keep).range(0, Some(16))),
            (usize::MAX, Get::post("http://a.example/x", "{}", Keep).stay()),
        ] {
            // It never gives more than was asked for.
            if let Ok(mut r) = c.get(&get).await {
                let mut all = 0;
                while let Ok(n @ 1..) = r.read(&mut out).await {
                    all += n;
                }
                assert!(all <= most.min(data.len()), "{all}");
            }
            if let Ok(mut r) = c.send(&get).await {
                _ = (r.answer.leads_to().map(str::len), r.answer.tag.as_str().len());
                _ = r.read_all(&mut out).await;
            }
        }
        let mut n = 0;
        _ = maps::list(&mut c, "http://a.example/maps/", |r| {
            n += 1;
            _ = r.url("http://a.example/maps/");
            true
        })
        .await;
        assert!(n <= data.len());
        _ = portal::check(&mut c, &portal::Probe { url: "http://a.example/", page: b"" }).await;
    });
}

struct Fixed;

impl tls::Entropy for Fixed {
    fn fill(&self, out: &mut [u8]) -> Result<(), hand_vault::NoRandom> {
        out.fill(0x42);
        Ok(())
    }
}

impl tls::Clock for Fixed {
    fn unix(&self) -> Option<u64> {
        // In the year 2027.
        Some(1_811_808_000)
    }
}

fn records() -> Vec<Vec<u8>> {
    let record = |kind: u8, body: &[u8]| [&[kind, 3, 3, (body.len() >> 8) as u8, body.len() as u8], body].concat();
    // An answer that chooses TLS 1.3 with ChaCha20 and X25519; its key is any point.
    let hello = |version: u8| {
        let mut more = vec![0, 0x2b, 0, 2, 3, version, 0, 0x33, 0, 36, 0, 0x1d, 0, 32];
        more.extend([9; 32]);
        let mut b = vec![3, 3];
        b.extend([7; 32]);
        // The session's number is the client's, which the fixed random numbers make.
        b.push(32);
        b.extend([0x42; 32]);
        b.extend([0x13, 0x03, 0, 0, more.len() as u8]);
        b.extend(more);
        [&[2, 0, 0, b.len() as u8], &b[..]].concat()
    };
    let start = record(22, &hello(4));
    vec![
        start.clone(),
        [start, record(20, &[1]), record(23, &[5; 300])].concat(),
        record(22, &hello(3)),
        record(21, &[2, 40]),
        record(23, &[0; 1000]),
    ]
}

fn https(data: &[u8]) {
    static CRYPTO: tls::Crypto = tls::Crypto::new(&Fixed);
    static TLS: std::sync::LazyLock<tls::Tls> =
        std::sync::LazyLock::new(|| tls::Tls::new(&CRYPTO, &Fixed, &[]).expect("the settings of TLS"));
    let net = Net(data, Cell::new(0));
    let mut buffers = Box::new(Buffers::new());
    let mut c = Client::new(&net, &net, &TLS, &mut buffers);
    // Nobody can sign for a name without a known root, so nothing may ever be accepted.
    assert!(block_on(c.get(&Get::new("https://a.example/x", Keep))).is_err());
}

// -- Time, addresses, networks

struct Udp<'d>(Option<&'d [u8]>);

impl ConnectedUdp for Udp<'_> {
    type Error = ErrorKind;

    async fn send(&mut self, _: &[u8]) -> Result<(), ErrorKind> {
        Ok(())
    }
    async fn receive_into(&mut self, out: &mut [u8]) -> Result<usize, ErrorKind> {
        let d = self.0.take().ok_or(ErrorKind::ConnectionReset)?;
        let n = d.len().min(out.len());
        out[..n].copy_from_slice(&d[..n]);
        // A longer one says so.
        Ok(d.len())
    }
}

/// The random numbers of the question come back in the sound answers.
struct Same;

impl hand_vault::Random for Same {
    fn fill(&mut self, out: &mut [u8]) -> Result<(), hand_vault::NoRandom> {
        out.fill(0x5a);
        Ok(())
    }
}

fn times() -> Vec<Vec<u8>> {
    let mut b = vec![0; 48];
    (b[0], b[1]) = (4 << 3 | 4, 2);
    b[24..32].fill(0x5a);
    // Received and sent in the year 2026.
    for at in [32, 40] {
        b[at..at + 4].copy_from_slice(&3_991_000_000u32.to_be_bytes());
    }
    let mut kiss = b.clone();
    kiss[1] = 0;
    kiss[12..16].copy_from_slice(b"RATE");
    vec![b, kiss]
}

fn time(data: &[u8]) {
    let mut all = Vec::new();
    for part in [data, data.get(8..).unwrap_or(&[]), data] {
        if let Ok(t) = block_on(sntp::ask(&mut Udp(Some(part)), &mut Same)) {
            _ = (t.now(), t.doubt_now());
            all.push(t);
        }
        _ = sntp::agree(&all);
    }
}

fn texts() -> Vec<Vec<u8>> {
    let t = [
        "http://a.example:8080/b/c?d=e#f",
        "https://[2001:db8::1]/x",
        "../up/%41?q",
        "https://tile.example.org/{z}/{x}/{y}.png",
        LIST,
    ];
    t.map(|t| t.as_bytes().to_vec()).into()
}

fn text(data: &[u8]) {
    let text = String::from_utf8_lossy(data);
    let base = url::Url::parse("http://a.example/b/c?d").expect("an address");
    for t in [&*text, text.lines().next().unwrap_or("")] {
        if let Ok(u) = url::Url::parse(t) {
            // Nothing in it may start a line of its own.
            assert!(!u.host.is_empty() && !u.path.contains(['\r', '\n', ' ']) && !u.host.contains(['\r', '\n', '/']));
            _ = (u.ip().map(url::is_nearby), u.usual_port(), u.same_server(&base), tiles::check(&u, Keep));
            _ = url::join(&u, "x/../y");
        }
        if let Ok(j) = url::join(&base, t) {
            assert!(url::Url::parse(j.as_str()).is_ok(), "{}", j.as_str());
        }
        _ = (
            tiles::may_keep(t, true),
            portal::judge(&portal::Probe { url: "http://a.example/", page: b"ok" }, 302, Some(t), data),
        );
    }
    for l in text.lines() {
        if let Some(r) = maps::Region::parse(l) {
            assert!(!r.name.as_str().contains(['/', '\\', ':']) && !r.name.as_str().starts_with('.'));
            _ = r.url("http://a.example/maps/");
        }
    }
}

fn networks() -> Vec<Vec<u8>> {
    let mut b = vec![0; wifi::RECORD];
    (b[0], b[1], b[2], b[4]) = (1, 1, 1, 4);
    b[13..17].copy_from_slice(b"Home");
    let mut dice = Dice::new(1);
    let mut wild = b.clone();
    dice.fill(&mut wild[17..]);
    vec![b, wild]
}

fn network(data: &[u8]) {
    let mut b = [0; wifi::RECORD];
    let n = data.len().min(b.len());
    b[..n].copy_from_slice(&data[..n]);
    _ = wifi::Network::decode(data);
    let mut saved = wifi::Saved::new();
    if let Ok(n) = wifi::Network::decode(&b) {
        assert!(!n.ssid.bytes().is_empty() && wifi::Network::decode(&n.encode()) == Ok(n));
        _ = format!("{n:?}");
    }
    _ = (saved.restore(0, &b), saved.restore(usize::MAX, &b), saved.to_call().count());
    _ = saved.choose(&[], None, 5);
}

// -- SSH

fn ssh_files(data: &[u8]) {
    let text = String::from_utf8_lossy(data);
    // Without a passphrase: the work that one costs is chosen by the file, and belongs to its own test.
    if let Ok(k) = PrivateKey::from_openssh(&text, None) {
        assert!(!k.comment().contains('\n'));
        _ = k.write_public(&mut String::new());
    }
    _ = hand_ssh::PublicKey::from_openssh(&text).map(|k| k.fingerprint());
    for l in text.lines() {
        if let Ok(k) = KnownHost::from_line(l) {
            _ = (k.is_for("plain.example", 22), k.key());
            let mut out = String::new();
            // What is written is read as the same.
            if k.write_line(&mut out).is_ok() {
                assert_eq!(KnownHost::from_line(out.trim_end()).as_ref(), Ok(&k), "{l}");
            }
            let key = hand_ssh::PublicKey([7; 32]);
            _ = known::check("plain.example", 22, &key, [k]);
        }
    }
}

pub struct Clock(pub Cell<u64>);

impl hand_ssh::Time for &Clock {
    fn now(&self) -> u64 {
        self.0.get()
    }
    /// Whoever waits here has nothing left to read.
    async fn sleep(&self, ms: u64) {
        self.0.set(self.0.get() + ms.max(1));
    }
}

pub struct Numbers(pub Dice);

impl hand_ssh::Random for Numbers {
    fn fill(&mut self, out: &mut [u8]) -> Result<(), hand_ssh::RandomError> {
        self.0.fill(out);
        Ok(())
    }
}

/// A client against a server that says `data`. Returns what the client said.
fn ssh(data: &[u8]) -> Vec<u8> {
    let sent = RefCell::new(Vec::new());
    let clock = Clock(Cell::new(0));
    let piece = 1 + data.len() % 900;
    let ends = (Script { rest: data, piece, sent: None }, Script { rest: &[], piece, sent: Some(&sent) });
    let (mut input, mut output, mut window) = (vec![0; 8192], vec![0; 4096], vec![0; 4096]);
    let memory = Memory { input: &mut input, output: &mut output, window: &mut window };
    let mut random = Numbers(Dice::new(5));
    let cfg = Config::new("a.example", 22, "me");
    let mut c = Ssh::new(ends, &clock, &mut random, memory, cfg).expect("buffers of the right size");
    block_on(async {
        for _ in 0..100 {
            match c.next().await {
                Ok(Event::HostKey) => {
                    _ = c.check_host_key([] as [KnownHost; 0]);
                    if c.trust_new_host().is_err() {
                        break;
                    }
                }
                Ok(Event::LoggedIn) => panic!("nobody has logged in"),
                Ok(Event::Key | Event::Password | Event::Questions) => _ = c.skip(),
                Ok(_) => _ = c.open(Open::Command("x")).await,
                Err(_) => break,
            }
        }
    });
    _ = c.last_words().len();
    drop(c);
    sent.into_inner()
}

fn greetings() -> Vec<Vec<u8>> {
    // Both sides offer the same list, so what the client says will do for the server.
    let mut hello = ssh(b"SSH-2.0-x\r\n");
    let field = |b: &[u8]| [&(b.len() as u32).to_be_bytes()[..], b].concat();
    let key = [field(b"ssh-ed25519"), field(&[9; 32])].concat();
    let signature = [field(b"ssh-ed25519"), field(&[8; 64])].concat();
    let reply = [vec![31], field(&key), field(&[7; 32]), field(&signature)].concat();
    let frame = |body: &[u8]| {
        let pad = 8 - (body.len() + 5) % 8 + 8;
        let len = (body.len() + 1 + pad) as u32;
        [&len.to_be_bytes()[..], &[pad as u8], body, &vec![0; pad]].concat()
    };
    let start = hello.clone();
    hello.extend(frame(&reply));
    hello.extend(frame(&[21]));
    let bye = [&[1, 0, 0, 0, 2][..], &field(b"Too many connections"), &field(b"")].concat();
    vec![
        start,
        hello,
        [b"Welcome\r\nSSH-2.0-y\r\n".to_vec(), frame(&bye)].concat(),
        b"HTTP/1.1 400 Bad Request\r\n\r\n".into(),
    ]
}

fn ssh_start(data: &[u8]) {
    ssh(data);
}

/// Sound packets that a server sends, before and after the login.
fn packets() -> Vec<Vec<u8>> {
    let s = |b: &[u8]| [&(b.len() as u32).to_be_bytes()[..], b].concat();
    let n = |v: u32| v.to_be_bytes().to_vec();
    vec![
        [vec![1], n(2), s(b"bye"), s(b"")].concat(),
        [vec![4, 1], s(b"text"), s(b"en")].concat(),
        [vec![7], n(1), s(b"server-sig-algs"), s(b"ssh-ed25519,rsa-sha2-256")].concat(),
        [vec![51], s(b"publickey,password"), vec![0]].concat(),
        [vec![53], s(b"Welcome"), s(b"")].concat(),
        [vec![60], s(b"Title"), s(b"Read this"), s(b""), n(2), s(b"Name:"), vec![1], s(b"Code:"), vec![0]].concat(),
        [vec![80], s(b"hostkeys-00@openssh.com"), vec![0], s(&[s(b"ssh-ed25519"), s(&[9; 32])].concat())].concat(),
        [vec![91], n(0), n(1), n(2_097_152), n(32_768)].concat(),
        [vec![92], n(0), n(1), s(b"no"), s(b"")].concat(),
        [vec![93], n(0), n(1000)].concat(),
        [vec![94], n(0), s(b"output of a program")].concat(),
        [vec![95], n(0), n(1), s(b"errors")].concat(),
        [vec![98], n(0), s(b"exit-status"), vec![0], n(3)].concat(),
        [vec![98], n(0), s(b"exit-signal"), vec![0], s(b"KILL"), vec![0], s(b"gone"), s(b"")].concat(),
        [vec![97], n(0)].concat(),
        vec![99, 0, 0, 0, 0],
    ]
}

fn ssh_packet(data: &[u8]) {
    // Text for the log is made of every packet that is refused.
    if let Ok(p) = sunset::sshwire::packet_from_bytes(data, &sunset::packets::ParseContext::new()) {
        _ = (p.message_num(), format!("{p:?}").len());
    }
}

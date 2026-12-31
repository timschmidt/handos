//! `.conf` files as they are found in the world, and what may leave beside the
//! tunnel.

mod common;
use common::{Dice, packet};
use hand_wg::conf::{Conf, Error, RECORD, read_key, write_key};
use hand_wg::{Endpoint, Net, guard::Rule, public_key};

const KEY: &str = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=";
const PEER: &str = "AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI=";

fn file(ours: &str, theirs: &str) -> String {
    format!("[Interface]\nPrivateKey = {KEY}\n{ours}\n\n[Peer]\nPublicKey = {PEER}\n{theirs}\n")
}

#[test]
fn an_ordinary_file() {
    let text = format!(
        "\u{feff}# my own\r\n[interface]\r\nprivatekey={KEY}\r\nAddress = 10.9.0.2/24, fd00::2/64 # both\r\n\
         DNS = 10.9.0.1, fd00::1, 10.9.0.3, home.example\r\nMTU = 1380\r\nPostUp = iptables -A x = y\r\n\r\n\
         [Peer]\r\nPublicKey = {PEER}\r\nPresharedKey = {KEY}\r\nAllowedIPs = 0.0.0.0/0, ::/0\r\n\
         Endpoint = vpn.example.org:51820\r\nPersistentKeepalive = 25\r\n"
    );
    let c = Conf::read(&text).unwrap();
    assert_eq!((c.private, c.peer, c.shared), ([1; 32], [2; 32], [1; 32]));
    assert_eq!((c.address, c.dns), (Net { ip: [10, 9, 0, 2], bits: 24 }, [[10, 9, 0, 1], [10, 9, 0, 3]]));
    assert_eq!((c.mtu, c.host(), c.port, c.keepalive), (1380, "vpn.example.org", 51820, 25));
    assert!(c.is_all() && c.leads_to([8, 8, 8, 8]));
}

#[test]
fn some_networks_only() {
    let c = Conf::read(&file(
        "Address = 10.9.0.2",
        "AllowedIPs = 10.9.0.0/24\nAllowedIPs = 192.168.7.0/25,\nEndpoint = 192.0.2.2:1",
    ))
    .unwrap();
    assert!(!c.is_all() && c.leads_to([192, 168, 7, 127]) && !c.leads_to([192, 168, 7, 128]) && !c.leads_to([8; 4]));
    assert_eq!(c.nets().count(), 2);
    let halves = file("Address = 10.9.0.2", "AllowedIPs = 0.0.0.0/1, 128.0.0.0/1\nEndpoint = a:1");
    assert!(Conf::read(&halves).unwrap().is_all());
}

#[test]
fn what_is_wrong_with_a_file() {
    let good = "AllowedIPs = 10.9.0.0/24\nEndpoint = vpn.example.org:1";
    let ours = "Address = 10.9.0.2/24";
    assert!(Conf::read(&file(ours, good)).is_ok());
    let wrong = |a: &str, b: &str| Conf::read(&file(a, b)).unwrap_err();
    assert_eq!(wrong("", good), Error::NoAddress);
    assert_eq!(wrong("Address = fd00::2/64", good), Error::NoAddress);
    assert_eq!(wrong("Address = 10.9.0/24", good), Error::Line(3));
    assert_eq!(wrong("Address = 10.9.0.2/33", good), Error::Line(3));
    // A protocol that is another one, though its files look alike.
    assert_eq!(wrong("Address = 10.9.0.2/24\nJc = 4", good), Error::Line(4));
    assert_eq!(wrong(ours, "Endpoint = a:1"), Error::NoNets);
    assert_eq!(wrong(ours, "AllowedIPs = ::/0\nEndpoint = a:1"), Error::NoNets);
    assert_eq!(wrong(ours, "AllowedIPs = 10.9.0.0/24"), Error::NoEndpoint);
    assert_eq!(wrong(ours, "Endpoint = [2001:db8::1]:51820"), Error::Six(7));
    for e in ["a", "a:0", "a:70000", ":1", "a b:1", "a..b:1", "2001:db8::1:51820"] {
        assert_eq!(wrong(ours, &format!("Endpoint = {e}")), Error::Line(7), "{e}");
    }
    assert_eq!(wrong(ours, &format!("{good}\n[Peer]\nPublicKey = {PEER}")), Error::Peers(9));
    let many: String = (0..33).map(|i| format!("AllowedIPs = 10.0.{i}.0/24\n")).collect();
    assert_eq!(wrong(ours, &many), Error::TooMany(39));
    assert_eq!(Conf::read(""), Err(Error::NoPrivateKey));
    assert_eq!(Conf::read("some letter\n"), Err(Error::Line(1)));
    assert_eq!(Conf::read("[Interface]\nPrivateKey = AAAA"), Err(Error::Line(2)));
}

#[test]
fn keys_as_text() {
    let mut dice = Dice(3);
    for _ in 0..500 {
        let mut key = [0; 32];
        dice.fill(&mut key);
        let text = write_key(&key);
        assert_eq!(read_key(core::str::from_utf8(&text).unwrap()).as_deref(), Some(&key));
    }
    assert_eq!(core::str::from_utf8(&write_key(&[1; 32])).unwrap(), KEY);
    // One letter too many, no end, and bits where none may be.
    for bad in [&KEY[1..], &KEY.replace('=', "A"), &KEY.replace("QE=", "QF="), &KEY.replace("AQEB", "AQ-B"), ""] {
        assert!(read_key(bad).is_none(), "{bad}");
    }
    // RFC 7748, 6.1.
    let private = "dwdtCnMYpX08FsFyUbJmRd9ML4frwJkqsXf7pR25LCo=";
    let public = public_key(&read_key(private).unwrap());
    assert_eq!(core::str::from_utf8(&write_key(&public)).unwrap(), "hSDwCYkwp1R0i33ctD73Wg2/Og0mOBr066SpjqqbTmo=");
}

#[test]
fn records() {
    let c = Conf::read(&file(
        "Address = 10.9.0.2/24\nDNS = 10.9.0.1",
        "AllowedIPs = 0.0.0.0/0\nAllowedIPs=10.0.0.0/8\nEndpoint = vpn.example.org:7\nPersistentKeepalive = 9",
    ))
    .unwrap();
    let mut b = [0; RECORD];
    let n = c.write(&mut b);
    assert_eq!(Conf::from_record(&b[..n]), Some(c));
    let mut dice = Dice(8);
    for i in 0..n {
        assert!(Conf::from_record(&b[..i]).is_none());
        let mut b = b;
        b[i] = dice.next() as u8;
        _ = Conf::from_record(&b[..n]);
    }
    // The longest of all.
    let mut c = Conf::default();
    (c.private, c.peer, c.port, c.address.ip) = ([1; 32], [2; 32], 1, [10; 4]);
    assert!(c.set_host(&format!("{}.b", "a".repeat(62))));
    (0..32).for_each(|i| assert!(c.add_net(Net { ip: [i, 1, 1, 1], bits: 32 })));
    assert_eq!(c.write(&mut b), RECORD);
    assert_eq!(Conf::from_record(&b), Some(c));
}

fn frame(kind: [u8; 2], body: &[u8]) -> Vec<u8> {
    [&[2; 6][..], &[4; 6], &kind, body].concat()
}

fn udp(to: [u8; 4], source: u16, port: u16, text: &[u8]) -> Vec<u8> {
    let mut p = packet([192, 168, 1, 7], to, 8 + text.len());
    p[20..22].copy_from_slice(&source.to_be_bytes());
    p[22..24].copy_from_slice(&port.to_be_bytes());
    p[28..].copy_from_slice(text);
    frame([8, 0], &p)
}

fn question(name: &str) -> Vec<u8> {
    let mut q = vec![7, 7, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for part in name.split('.') {
        q.push(part.len() as u8);
        q.extend(part.bytes());
    }
    q.extend([0, 0, 1, 0, 1]);
    q
}

#[test]
fn what_may_leave() {
    const SERVER: [u8; 4] = [192, 0, 2, 2];
    const BEHIND: [u8; 4] = [10, 9, 0, 1];
    let c = Conf::read(&file("Address = 10.9.0.2/24", "AllowedIPs = 10.9.0.0/24\nEndpoint = vpn.example.org:51820"))
        .unwrap();
    let (mut all, mut some) = (Rule::new(&c, true), Rule::new(&c, false));
    for r in [&mut all, &mut some] {
        r.set_tunnel(Some((Endpoint { ip: SERVER, port: 51820 }, 1234)));
    }
    assert!(all.is_shut() && !some.is_shut() && Rule::FREE.is_free());
    let mut tcp = packet([192, 168, 1, 7], [8; 4], 20);
    tcp[9] = 6;
    let mut to_net = tcp.clone();
    to_net[16..20].copy_from_slice(&BEHIND);
    let mut part = udp(SERVER, 1234, 51820, b"x");
    part[14 + 7] = 5;
    let mut two = question("vpn.example.org");
    two[5] = 2;
    let mut more = question("vpn.example.org");
    more.extend(b"secret");
    // The frame; with everything through the tunnel; with some networks only.
    let cases = [
        ("ARP", frame([8, 6], &[0; 28]), true, true),
        ("DHCP", udp([255; 4], 68, 67, &[0; 300]), true, true),
        ("the tunnel", udp(SERVER, 1234, 51820, b"x"), true, true),
        ("from another port", udp(SERVER, 1235, 51820, b"x"), false, true),
        ("to another port", udp(SERVER, 1234, 51821, b"x"), false, true),
        ("a part of a packet", part, false, true),
        ("its name", udp([192, 168, 1, 1], 5000, 53, &question("VPN.example.org")), true, true),
        ("another name", udp([192, 168, 1, 1], 5000, 53, &question("www.example.org")), false, true),
        ("a longer name", udp([192, 168, 1, 1], 5000, 53, &question("a.vpn.example.org")), false, true),
        ("a shorter name", udp([192, 168, 1, 1], 5000, 53, &question("vpn.example")), false, true),
        ("two questions", udp([192, 168, 1, 1], 5000, 53, &two), false, true),
        ("words behind it", udp([192, 168, 1, 1], 5000, 53, &more), false, true),
        ("the time", udp([192, 0, 2, 50], 5000, 123, &[0x23; 48]), false, true),
        ("a connection", frame([8, 0], &tcp), false, true),
        ("a connection to behind", frame([8, 0], &to_net), false, false),
        ("IPv6", frame([0x86, 0xdd], &[0x60; 60]), false, false),
        ("nothing", Vec::new(), false, false),
        ("cut off", frame([8, 0], &[0x45; 12]), false, false),
    ];
    for (what, f, shut, beside) in cases {
        assert!(Rule::FREE.lets(&f), "{what}");
        assert_eq!((all.lets(&f), some.lets(&f)), (shut, beside), "{what}");
    }
    // Before the first unlocking nobody knows the other side.
    assert!(!Rule::SHUT.lets(&udp(SERVER, 1234, 51820, b"x")));
    assert!(!Rule::SHUT.lets(&udp([192, 168, 1, 1], 5000, 53, &question("vpn.example.org"))));
    assert!(Rule::SHUT.lets(&frame([8, 6], &[0; 28])));
    // A file that gives it everything needs no switch.
    let c = Conf::read(&file("Address = 10.9.0.2/24", "AllowedIPs = 0.0.0.0/0\nEndpoint = 192.0.2.2:1")).unwrap();
    assert!(Rule::new(&c, false).is_shut());
}

/// Against a sum that is reckoned anew.
#[test]
fn a_smaller_tunnel_says_so() {
    let sum = |p: &[u8]| {
        let mut b = [&p[12..20], &[0, 6], &((p.len() - 20) as u16).to_be_bytes(), &p[20..]].concat();
        b.resize(b.len().next_multiple_of(2), 0);
        let mut s: u32 = b.chunks(2).map(|c| u32::from(u16::from_be_bytes([c[0], c[1]]))).sum();
        while s > 0xffff {
            s = (s >> 16) + (s & 0xffff);
        }
        s
    };
    let syn = |flags: u8, options: &[u8]| {
        let mut p = packet([10, 9, 0, 2], [10, 9, 0, 1], 20 + options.len());
        p[9] = 6;
        (p[32], p[33]) = (((20 + options.len()) / 4 * 16) as u8, flags);
        p[36..38].fill(0);
        p[40..].copy_from_slice(options);
        let s = !(sum(&p) as u16);
        p[36..38].copy_from_slice(&s.to_be_bytes());
        p
    };
    let size = |p: &[u8], at: usize| u16::from_be_bytes([p[at], p[at + 1]]);
    for old in [1380_u16, 1241, 65535, 1460] {
        let [a, b] = old.to_be_bytes();
        for (options, at) in [
            (vec![2, 4, a, b], 42),
            (vec![1, 1, 2, 4, a, b, 0, 0], 44),
            // On an odd place.
            (vec![1, 2, 4, a, b, 0, 0, 0], 43),
            (vec![3, 3, 7, 2, 4, a, b, 1], 45),
        ] {
            let mut p = syn(0x12, &options);
            assert_eq!(sum(&p), 0xffff);
            hand_wg::clamp(&mut p, 1280);
            assert_eq!((size(&p, at), sum(&p)), (1240, 0xffff), "{options:?}");
            // Small enough, or not the beginning.
            let before = p.clone();
            hand_wg::clamp(&mut p, 1280);
            assert_eq!(p, before);
            let mut p = syn(0x10, &options);
            let before = p.clone();
            hand_wg::clamp(&mut p, 1280);
            assert_eq!(p, before);
        }
    }
    // Options that lie about their length.
    let mut dice = Dice(4);
    for _ in 0..50_000 {
        let mut o = [0; 16];
        dice.fill(&mut o);
        o.iter_mut().for_each(|b| *b %= 6);
        let mut p = syn(2, &o);
        p[32] = dice.next() as u8;
        hand_wg::clamp(&mut p, 600);
    }
}

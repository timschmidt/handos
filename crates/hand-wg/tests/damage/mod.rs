//! What anybody can send or lay on the card, for this crate's tests and for
//! `hand-soak`. The first byte says what the rest is.

use hand_wg::conf::{RECORD, read_net};
use hand_wg::guard::Rule;
use hand_wg::tunnel::{ROOM, Stamps};
use hand_wg::{Conf, Endpoint, Heard, Tunnel, addresses, clamp, public_key};

const THERE: Endpoint = Endpoint { ip: [192, 0, 2, 2], port: 51820 };
const TEXT: &str = "[Interface]\nPrivateKey = yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=\nAddress = 10.9.0.2/24, fd00::2/64\n\
    DNS = 10.9.0.1\nMTU = 1400\n\n[Peer]\nPublicKey = xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=\n\
    PresharedKey = AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=\nEndpoint = vpn.example.org:51820\n\
    AllowedIPs = 0.0.0.0/0, ::/0\nPersistentKeepalive = 25\n";
pub const WORDS: &[&[u8]] =
    &[b"[Peer]\n", b"[Interface]\n", b"AllowedIPs = ", b"Endpoint = ", b"[::1]:", b"/33", b"=", b"#", b"\0", b"65536"];

fn conf() -> Conf {
    Conf::read(TEXT).expect("the sample is right")
}

fn begin() -> Tunnel {
    let mut t = Tunnel::new(&conf(), Stamps::new(1_800_000_000, 0)).expect("so are its keys");
    t.moved(0, THERE);
    t
}

pub fn samples() -> Vec<Vec<u8>> {
    let mut record = [0; RECORD];
    let n = conf().write(&mut record);
    let mut first = [0; ROOM];
    let n1 = begin().poll(0, &mut first, &mut |b| b.fill(7)).expect("it is due");
    let udp = |to: [u8; 4], ports: [u8; 4], text: &[u8]| {
        let len = (28 + text.len()) as u16;
        let mut f = vec![2, 0, 0, 0, 0, 1, 2, 0, 0, 0, 0, 2, 8, 0, 0x45, 0];
        f.extend(len.to_be_bytes());
        f.extend([0, 0, 0, 0, 64, 17, 0, 0, 192, 0, 2, 1]);
        f.extend(to);
        f.extend(ports);
        f.extend((len - 20).to_be_bytes());
        f.extend([0, 0]);
        f.extend(text);
        f
    };
    let question = b"\0\x07\x01\0\0\x01\0\0\0\0\0\0\x03vpn\x07example\x03org\0\0\x01\0\x01";
    let mut syn =
        udp([10, 9, 0, 1], [1, 0, 0, 22], &[0, 0, 0, 0, 0x60, 2, 9, 9, 0, 0, 0, 0, 2, 4, 5, 0x8c]).split_off(14);
    syn[9] = 6;
    let of = |kind: u8, b: &[u8]| [&[kind], b].concat();
    vec![
        of(0, TEXT.as_bytes()),
        of(1, &record[..n]),
        of(2, &first[..n1]),
        of(2, &[&[2, 0, 0, 0], &[1; 88][..]].concat()),
        of(2, &[&[3, 0, 0, 0], &[1; 60][..]].concat()),
        of(2, &[&[4, 0, 0, 0], &[0; 28][..]].concat()),
        of(3, &udp([192, 0, 2, 3], [0x30, 0, 0, 53], question)),
        of(3, &udp([255; 4], [0, 68, 0, 67], &[1; 240])),
        of(3, &udp(THERE.ip, [4, 0, 0xca, 0x6c], &first)),
        of(4, &syn),
    ]
}

pub fn run(data: &[u8]) {
    let Some((kind, data)) = data.split_first() else { return };
    match kind % 5 {
        0 => {
            let text = String::from_utf8_lossy(data);
            text.lines().for_each(|l| _ = read_net(l));
            if let Ok(c) = Conf::read(&text) {
                assert!(c.check().is_ok());
                keeps(&c);
            }
        }
        1 => _ = Conf::from_record(data).map(|c| keeps(&c)),
        2 => datagrams(data),
        3 => {
            let mut rule = Rule::new(&conf(), true);
            rule.set_tunnel(Some((THERE, 1024)));
            let lets = rule.lets(data);
            assert!(!lets || !Rule::SHUT.lets(data) || data.len() < 42 || data[12..14] == [8, 6] || is_dhcp(data));
            assert!(Rule::FREE.lets(data));
            _ = Rule::new(&conf(), false).lets(data);
        }
        _ => {
            let mut p = data.to_vec();
            clamp(&mut p, 1280);
            assert_eq!(addresses(&p), addresses(data));
            assert!(addresses(&p).is_none_or(|(.., n)| n <= p.len()));
        }
    }
}

fn is_dhcp(frame: &[u8]) -> bool {
    frame[23] == 17 && frame.windows(4).take(80).any(|w| w == [0, 68, 0, 67])
}

/// What was understood is the same after it was kept.
fn keeps(c: &Conf) {
    let (mut one, mut two) = ([0; RECORD], [0; RECORD]);
    let n = c.write(&mut one);
    let again = Conf::from_record(&one[..n]).expect("we wrote it");
    let m = again.write(&mut two);
    assert_eq!(one[..n], two[..m]);
}

/// Several in a row, to the side that is asked and to the one that has begun.
fn datagrams(data: &[u8]) {
    let mut out = [0; ROOM];
    let mut tunnels = [begin(), begin()];
    tunnels[1].poll(0, &mut out, &mut |b| b.fill(7));
    // A number at the end says into how many parts.
    let parts = usize::from(data.last().copied().unwrap_or(0) % 4) + 1;
    for t in &mut tunnels {
        for (i, m) in data.chunks(data.len().div_ceil(parts).max(1)).enumerate() {
            let heard = t.receive(i as u64, THERE, &mut m.to_vec(), &mut out, &mut |b| b.fill(9));
            assert!(!matches!(heard, Heard::Packet(_)), "nobody has the keys");
        }
        assert_ne!(t.endpoint().map(|e| e.port), Some(0));
        assert_eq!(t.agreed(), None);
    }
    _ = public_key(&[1; 32]);
}

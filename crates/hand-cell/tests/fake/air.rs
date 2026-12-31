//! Messages as the network makes and reads them, 3GPP TS 23.040, written as rows of bits: slow, short, and in another
//! way than the driver does it.

use super::Sent;

/// 23.038, 6.2.1, by columns of 16.
const ALPHABET: &str = "@£$¥èéùìòÇ\nØø\rÅåΔ_ΦΓΛΩΠΨΣΘΞ\u{1b}ÆæßÉ !\"#¤%&'()*+,-./0123456789:;<=>?¡ABCDEFGHIJKLMNO\
PQRSTUVWXYZÄÖÑÜ§¿abcdefghijklmnopqrstuvwxyzäöñüà";
/// 6.2.1.1: where the extra letters are.
const EXTENSION: &str = "^\u{14}{\u{28}}\u{29}\\\u{2f}[\u{3c}~\u{3d}]\u{3e}|\u{40}€\u{65}";

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02X}")).collect()
}

pub fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

/// The codes of a letter, if this alphabet has it.
fn codes(c: char) -> Option<Vec<u8>> {
    if let Some(i) = ALPHABET.chars().position(|a| a == c) {
        return Some(vec![i as u8]);
    }
    let e: Vec<char> = EXTENSION.chars().collect();
    e.chunks(2).find(|p| p[0] == c).map(|p| vec![0x1b, p[1] as u8])
}

/// Septets to a row of bits, the lowest first, behind so many octets of header.
fn pack(septets: &[u8], header: &[u8]) -> Vec<u8> {
    let mut bits: Vec<bool> = header.iter().flat_map(|b| (0..8).map(move |i| b >> i & 1 != 0)).collect();
    while !bits.len().is_multiple_of(7) {
        bits.push(false);
    }
    bits.extend(septets.iter().flat_map(|b| (0..7).map(move |i| b >> i & 1 != 0)));
    bits.chunks(8).map(|c| c.iter().enumerate().map(|(i, b)| u8::from(*b) << i).sum()).collect()
}

fn unpack(octets: &[u8], n: usize) -> Vec<u8> {
    let bits: Vec<bool> = octets.iter().flat_map(|b| (0..8).map(move |i| b >> i & 1 != 0)).collect();
    bits.chunks(7).take(n).map(|c| c.iter().enumerate().map(|(i, b)| u8::from(*b) << i).sum()).collect()
}

fn read(septets: &[u8]) -> String {
    let (table, e): (Vec<char>, Vec<char>) = (ALPHABET.chars().collect(), EXTENSION.chars().collect());
    let mut s = septets.iter();
    let mut out = String::new();
    while let Some(c) = s.next() {
        out.push(match c {
            0x1b => {
                let x = *s.next().expect("an escape is never the last one of a part");
                e.chunks(2).find(|p| p[1] as u8 == x).expect("in the table")[0]
            }
            c => table[usize::from(*c)],
        });
    }
    out
}

/// 9.1.2.5: digits, or a name.
fn address(who: &str) -> Vec<u8> {
    let digits = who.trim_start_matches('+');
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        let septets: Vec<u8> = who.chars().flat_map(|c| codes(c).unwrap()).collect();
        let octets = pack(&septets, &[]);
        let mut out = vec![(septets.len() * 7).div_ceil(4) as u8, 0xD0];
        out.extend(octets);
        return out;
    }
    let mut out = vec![digits.len() as u8, if who.starts_with('+') { 0x91 } else { 0x81 }];
    let mut d: Vec<u8> = digits.bytes().map(|b| b - b'0').collect();
    if d.len() % 2 == 1 {
        d.push(15);
    }
    out.extend(d.chunks(2).map(|p| p[1] << 4 | p[0]));
    out
}

fn number(b: &[u8]) -> (String, usize) {
    let n = usize::from(b[0]);
    let mut s = String::from(if b[1] == 0x91 { "+" } else { "" });
    let octets = n.div_ceil(2);
    for i in 0..n {
        let d = if i % 2 == 0 { b[2 + i / 2] & 15 } else { b[2 + i / 2] >> 4 };
        assert!(d < 10, "a digit");
        s.push(char::from(b'0' + d));
    }
    assert!(n % 2 == 0 || b[1 + octets] >> 4 == 15, "filled up with ones");
    (s, 2 + octets)
}

/// SMS-DELIVER, 9.2.2.1: the parts of a text, each with a service centre in front.
pub fn deliver(from: &str, text: &str, at: [u8; 7], reference: u8) -> Vec<Vec<u8>> {
    let gsm: Option<Vec<Vec<u8>>> = text.chars().map(codes).collect();
    let mut bodies: Vec<(u8, u8, Vec<u8>)> = Vec::new();
    match gsm {
        Some(letters) => {
            let all: usize = letters.iter().map(Vec::len).sum();
            let room = if all > 160 { 153 } else { 160 };
            let mut parts: Vec<Vec<u8>> = vec![Vec::new()];
            for l in letters {
                if parts.last().unwrap().len() + l.len() > room {
                    parts.push(Vec::new());
                }
                parts.last_mut().unwrap().extend(l);
            }
            let of = parts.len() as u8;
            for (i, p) in parts.iter().enumerate() {
                let head: &[u8] = if of > 1 { &[5, 0, 3, reference, of, i as u8 + 1] } else { &[] };
                bodies.push((0, (p.len() + (head.len() * 8).div_ceil(7)) as u8, pack(p, head)));
            }
        }
        None => {
            let units: Vec<u16> = text.encode_utf16().collect();
            let room = if units.len() > 70 { 67 } else { 70 };
            // As many phones do: two halves of a letter may be in two parts.
            let of = units.len().div_ceil(room) as u8;
            for (i, p) in units.chunks(room).enumerate() {
                let mut b = if of > 1 { vec![5, 0, 3, reference, of, i as u8 + 1] } else { vec![] };
                b.extend(p.iter().flat_map(|u| u.to_be_bytes()));
                bodies.push((8, b.len() as u8, b));
            }
        }
    }
    let headed = bodies.len() > 1;
    let one = |(dcs, n, b): (u8, u8, Vec<u8>)| {
        // A service centre with the number +490000000.
        let mut m = vec![6, 0x91, 0x94, 0, 0, 0, 0xF0, if headed { 0x44 } else { 0x04 }];
        m.extend(address(from));
        m.extend([0, dcs]);
        m.extend(at);
        m.push(n);
        m.extend(b);
        m
    };
    bodies.into_iter().map(one).collect()
}

/// Reads an SMS-SUBMIT, 9.2.2.2, and is strict about it.
pub fn submit(m: &[u8], reference: u8, at: u64) -> Sent {
    assert_eq!(m[0], 0, "the service centre of the SIM");
    let first = m[1];
    assert_eq!(first & 3, 1, "a message to send");
    assert_eq!(first >> 3 & 3, 2, "a relative validity");
    let (to, n) = number(&m[3..]);
    let rest = &m[3 + n..];
    let (dcs, len, data) = (rest[1], usize::from(rest[3]), &rest[4..]);
    assert_eq!(rest[0], 0);
    let head = if first & 0x40 != 0 { usize::from(data[0]) + 1 } else { 0 };
    let part = (head > 0).then(|| {
        assert_eq!(data[..3], [5, 0, 3]);
        (data[3], data[4], data[5])
    });
    let text = match dcs {
        0 => {
            assert!(len <= 160 && data.len() == (len * 7).div_ceil(8));
            read(&unpack(data, len)[(head * 8).div_ceil(7)..])
        }
        8 => {
            assert!(len <= 140 && data.len() == len);
            let units: Vec<u16> = data[head..].chunks(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
            String::from_utf16(&units).expect("no letter is cut in two")
        }
        d => panic!("another alphabet: {d}"),
    };
    Sent { at, to, text, reference, report: first & 0x20 != 0, part }
}

/// SMS-STATUS-REPORT, 9.2.2.3.
pub fn report(s: &Sent, status: u8) -> Vec<u8> {
    let mut m = vec![0, 6, s.reference];
    m.extend(address(&s.to));
    m.extend(NOON);
    m.extend(NOON);
    m.push(status);
    m
}

/// 31 December 2026, 12:00:00, one hour east of Greenwich: 9.2.3.11.
pub const NOON: [u8; 7] = [0x62, 0x21, 0x13, 0x21, 0x00, 0x00, 0x40];
